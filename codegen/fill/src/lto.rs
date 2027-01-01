//! Scint LTO reads forms from libraries and joins them before emitting one program object.
//! The hybrid backend can also ask LLVM to compile bitcode-only inputs.
use std::path::PathBuf;

use form::store::{Program, Reader};
use rustc_session::config::{LtoCli, OptLevel, Options};
use rustc_structures::CrateType;

#[cfg(not(feature = "native-only"))]
use {
    crate::{Unit, cx::{Function, Kind, Named}},
    form::{Arg, Body, Cond, Conv, FRESH, Fact, How, Inst, Kind as Operand, NO_UNWIND, Op, Ref, Sym, Ty},
    opt::inline::Wish,
    rustc_codegen_ssa::{CompiledModule, back::write::{BitcodeSection, CodegenContext, EmitObj, ModuleConfig}},
    rustc_hir::attrs::Linkage,
    rustc_middle::{mono::Visibility, ty::TyCtxt},
    rustc_session::config::Lto,
    std::{mem::ManuallyDrop, sync::{Mutex, OnceLock}},
};

#[cfg(not(target_os = "macos"))]
pub const SECTION: &str = ".scint.form";

/// rustc defaults to dual-use rlibs. Cargo normally asks for code or LTO input alone.
pub fn embed(o: &Options, types: &[CrateType]) -> bool {
    cfg!(feature = "native-only") && types == [CrateType::Rlib]
        && o.cg.embed_bitcode && !o.cg.linker_plugin_lto.enabled()
}

/// Whether this compile could take part: a library that only LTO will read, or a program whose own compile does LTO.
pub fn wanted(o: &Options, types: &[CrateType]) -> bool {
    if cfg!(target_os = "windows") || (o.target_triple.tuple() == "aarch64-apple-darwin" && !cfg!(all(target_os = "macos", feature = "native-only"))) {
        return false;
    }
    let library = matches!(types, [CrateType::Rlib]);
    #[cfg(feature = "native-only")]
    if matches!(o.cg.linker_plugin_lto, rustc_session::config::LinkerPluginLto::LinkerPlugin(_))
        || (!library && o.cg.linker_plugin_lto.enabled())
    {
        return false;
    }
    let whole = matches!(o.cg.lto, LtoCli::Yes | LtoCli::NoParam | LtoCli::Fat | LtoCli::Thin);
    (form::SHIPPED || form::switch("FILL_LTO").as_deref() == Ok("1")) && o.incremental.is_none() && if library { o.cg.linker_plugin_lto.enabled() } else { whole }
}
#[cfg(not(feature = "native-only"))]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Part {
    None,
    Library,
    /// `llvm`: the program's own crate is LLVM's.
    Program { llvm: bool },
}
#[cfg(not(feature = "native-only"))]
static PART: OnceLock<Part> = OnceLock::new();
/// What `choose` found for this compile.
#[cfg(not(feature = "native-only"))]
pub fn part() -> Part {
    PART.get().copied().unwrap_or(Part::None)
}
/// Called once, before any code is made.
#[cfg(not(feature = "native-only"))]
pub fn choose(tcx: TyCtxt<'_>) -> Part {
    let (o, types) = (&tcx.sess.opts, tcx.crate_types());
    let llvm = crate::all_llvm(o, types).is_some();
    let forms = || {
        tcx.used_crates(()).iter().filter_map(|c| tcx.used_crate_source(*c).rlib.clone()).any(|p| {
            std::fs::read(p).ok().is_some_and(|all| members(&all).is_ok_and(|m| m.into_iter().any(|o| matches!(object(o), Some(Found::Form(_))))))
        })
    };
    *PART.get_or_init(|| match (wanted(o, types), matches!(types, [CrateType::Rlib])) {
        (false, _) => Part::None,
        (true, true) => if llvm { Part::None } else { Part::Library },
        (true, false) => if llvm && !forms() { Part::None } else { Part::Program { llvm } },
    })
}

/// The same, but fat LTO, which thin LTO becomes here.
#[cfg(not(feature = "native-only"))]
pub fn fat<R>(cgcx: &CodegenContext, f: impl FnOnce(&CodegenContext) -> R) -> R {
    // SAFETY: as in `alone`.
    let mut c = unsafe { ManuallyDrop::new(std::ptr::read(cgcx)) };
    c.lto = Lto::Fat;
    f(&c)
}
/// LLVM's part as if there were no LTO: optimized to the end, machine code and no bitcode.
#[cfg(not(feature = "native-only"))]
pub fn alone<R>(cgcx: &CodegenContext, config: &ModuleConfig, f: impl FnOnce(&CodegenContext, &ModuleConfig) -> R) -> R {
    // SAFETY: neither has a public way to be copied. The copies are only lent, and never dropped; the fields that change own nothing.
    let (mut c, mut m) = unsafe { (ManuallyDrop::new(std::ptr::read(cgcx)), ManuallyDrop::new(std::ptr::read(config))) };
    (c.lto, c.use_linker_plugin_lto, m.emit_pre_lto_bc) = (Lto::No, false, false);
    m.emit_obj = EmitObj::ObjectCode(BitcodeSection::None);
    f(&c, &m)
}

/// Different for each compiler and each generator. `build.sh` gives the hash of all sources; the variables that change the code are in `FILL_SO`.
pub fn stamp(version: &str) -> u64 {
    let so = form::switch("FILL_SO").unwrap_or_default();
    version.bytes().chain(env!("FILL_HASH").bytes()).chain(so.bytes()).fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

#[cfg(target_os = "macos")]
pub fn wrap(form: &[u8]) -> Result<Vec<u8>, String> {
    let mut obj = object::macho::MachO::new();
    obj.set_form(form);
    obj.finish()
}

/// An object file with nothing but the form, which a linker drops.
#[cfg(not(target_os = "macos"))]
pub fn wrap(form: &[u8]) -> Result<Vec<u8>, String> {
    let names = format!("\0{SECTION}\0.shstrtab\0");
    let mut o = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0\x01\0\x3e\0\x01\0\0\0".to_vec();
    o.resize(64, 0);
    o.extend(form);
    let at = o.len();
    o.extend(names.as_bytes());
    o.resize(o.len().next_multiple_of(8), 0);
    let table = o.len() as u64;
    o[40..48].copy_from_slice(&table.to_le_bytes());
    for (k, v) in [(52, 64u16), (58, 64), (60, 3), (62, 2)] {
        o[k..k + 2].copy_from_slice(&v.to_le_bytes());
    }
    let mut section = |name: u32, kind: u32, flags: u64, at: usize, size: usize| {
        o.extend(name.to_le_bytes().into_iter().chain(kind.to_le_bytes()));
        [flags, 0, at as u64, size as u64, 0, 1, 0].iter().for_each(|v| o.extend(v.to_le_bytes()));
    };
    section(0, 0, 0, 0, 0);
    const EXCLUDE: u64 = 0x8000_0000;
    section(1, 1, EXCLUDE, 64, form.len());
    section(SECTION.len() as u32 + 2, 3, 0, at, names.len());
    Ok(o)
}

enum Found<'a> {
    Form(&'a [u8]),
    /// Machine code, with the names that it leaves open.
    Code(Vec<&'a str>),
    Bitcode,
}
#[cfg(target_os = "macos")]
fn object(o: &[u8]) -> Option<Found<'_>> {
    use object::macho::{LinkInput, link_input};
    if o.starts_with(BITCODE) || o.starts_with(b"\xde\xc0\x17\x0b") {
        return Some(Found::Bitcode);
    }
    Some(match link_input(o)? {
        LinkInput::Form(f) => Found::Form(f),
        LinkInput::Native(symbols) => Found::Code(symbols),
    })
}

#[cfg(not(target_os = "macos"))]
fn object(o: &[u8]) -> Option<Found<'_>> {
    if o.starts_with(BITCODE) {
        return Some(Found::Bitcode);
    }
    let word = |at: usize, n: usize| Some(o.get(at..at + n)?.iter().rev().fold(0usize, |v, b| v << 8 | *b as usize));
    let (table, count, last) = (word(40, 8)?, word(60, 2)?, word(62, 2)?);
    let (count, last) = (if count == 0 { word(table + 32, 8)? } else { count }, if last == 0xffff { word(table + 40, 4)? } else { last });
    let part = |k: usize| o.get(word(table + 64 * k + 24, 8)?..)?.get(..word(table + 64 * k + 32, 8)?);
    let text = |all: &'_ [u8], at: usize| -> Option<(usize, usize)> { Some((at, at + all.get(at..)?.iter().position(|b| *b == 0)?)) };
    let names = part(last)?;
    let mut open = vec![];
    for k in 1..count {
        let (a, b) = text(names, word(table + 64 * k, 4)?)?;
        if &names[a..b] == SECTION.as_bytes() {
            return Some(Found::Form(part(k)?));
        }
        // The table of symbols; its names are in the section that it links to.
        if word(table + 64 * k + 4, 4)? == 2 {
            let (all, strings) = (part(k)?, part(word(table + 64 * k + 40, 4)?)?);
            for s in all.chunks_exact(24).filter(|s| s[6] == 0 && s[7] == 0) {
                let (a, b) = text(strings, u32::from_le_bytes(s[..4].try_into().unwrap()) as usize)?;
                if a != b {
                    open.push(std::str::from_utf8(&strings[a..b]).ok()?);
                }
            }
        }
    }
    Some(Found::Code(open))
}
const BITCODE: &[u8] = b"BC\xc0\xde";
#[cfg(target_os = "macos")]
use object::macho::archive_objects as members;

/// The object files in an archive.
#[cfg(not(target_os = "macos"))]
fn members(all: &[u8]) -> Result<Vec<&[u8]>, String> {
    let bad = || "a damaged archive".to_string();
    let mut rest = all.strip_prefix(b"!<arch>\n").ok_or_else(bad)?;
    let mut out = vec![];
    while rest.len() >= 60 {
        let size: usize = std::str::from_utf8(&rest[48..58]).ok().and_then(|s| s.trim().parse().ok()).ok_or_else(bad)?;
        let body = rest.get(60..60 + size).ok_or_else(bad)?;
        // The metadata is an object as well, without anything that matters here.
        if body.starts_with(b"\x7fELF") || body.starts_with(BITCODE) {
            out.push(body);
        }
        rest = rest.get(60 + size.next_multiple_of(2)..).unwrap_or(&[]);
    }
    Ok(out)
}

/// Objects beside the program's own, for the linker.
#[cfg(not(feature = "native-only"))]
pub static BESIDE: Mutex<Vec<CompiledModule>> = Mutex::new(vec![]);
/// Libraries whose code went through stock's LTO, so the linker must not see their bitcode.
#[cfg(not(feature = "native-only"))]
pub static READ: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

/// The names of the allocator's functions with those that they call, if this target's std uses malloc for them.
#[cfg(not(feature = "native-only"))]
pub static ALLOCATOR: Mutex<Vec<(String, Option<String>)>> = Mutex::new(vec![]);

/// The functions between a program and std's default allocator, as forms, so that they go into their callers. As `sys/alloc/unix.rs` has
/// them: malloc keeps an alignment of 16, but not for sizes below the alignment; everything else is left to std's own function.
#[cfg(not(feature = "native-only"))]
fn allocator(u: &mut Unit) {
    let named = std::mem::take(&mut *ALLOCATOR.lock().unwrap());
    for (name, to) in named {
        let Some(sym) = u.symbols.iter().position(|n| n.name == name && n.linkage.is_none() && n.data.is_none()) else { continue };
        let mut outside = |name: &str| {
            u.symbols.iter().position(|n| n.name == name).unwrap_or_else(|| {
                u.symbols.push(Named { name: name.into(), kind: Kind::Function, linkage: None, weak: false, data: None });
                u.symbols.len() - 1
            }) as u64
        };
        let mut b = Body::default();
        let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
        let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 0);
        let (int, ptr) = (Ty::I64, Ty::Ptr);
        let which = to.as_deref().map(|t| ["alloc", "dealloc", "realloc", "alloc_zeroed"].iter().position(|w| t.ends_with(&format!("__rdl_{w}"))));
        let args: &[Ty] = match which {
            None => &[],
            Some(Some(0 | 3)) => &[int, int],
            Some(Some(1)) => &[ptr, int, int],
            Some(Some(2)) => &[ptr, int, int, int],
            _ => continue,
        };
        let back: &[Arg] = if matches!(which, None | Some(Some(1))) { &[] } else { &[arg(ptr)] };
        let all: Vec<Arg> = args.iter().map(|&t| arg(t)).collect();
        b.add_sig(Conv::Rust, NO_UNWIND, &all, back);
        b.begin(false, false);
        let given: Vec<Ref> = args.iter().enumerate().map(|(k, &t)| put(&mut b, Op::Param, t, 0, Ref::NONE, Ref::NONE, k as u32)).collect();
        let mut call = |b: &mut Body, name: &str, types: &[Ty], given: &[Ref], fresh: bool| {
            let sig = b.add_sig(Conv::C, NO_UNWIND, &types.iter().map(|&t| arg(t)).collect::<Vec<_>>(), back);
            let (f, l) = (b.sym(Sym::Global(outside(name))), b.add_list(&given.iter().map(|r| r.0).collect::<Vec<_>>()));
            let x = put(b, Op::Call, if back.is_empty() { Ty::None } else { ptr }, 0, f, sig, l);
            if fresh && let Operand::Value(v) = x.kind() {
                b.know(v, Fact { flags: FRESH, ..Fact::default() });
            }
            let l = b.add_list(if back.is_empty() { &[] } else { std::slice::from_ref(&x.0) });
            put(b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
            b.end();
        };
        match which {
            None => {
                let l = b.add_list(&[]);
                put(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
                b.end();
            }
            Some(Some(1)) => call(&mut b, "free", &[ptr], &given[..1], false),
            Some(Some(w)) => {
                let (size, align) = if w == 2 { (given[3], given[2]) } else { (given[0], given[1]) };
                let c = put(&mut b, Op::Cmp, int, Cond::ULe as u16, align, Ref::int(16).unwrap(), 0);
                let d = put(&mut b, Op::Cmp, int, Cond::ULe as u16, align, size, 0);
                let c = put(&mut b, Op::And, Ty::I8, 0, c, d, 0);
                let l = b.add_list(&[1, 0, 2, 0]);
                put(&mut b, Op::Branch, Ty::None, 0, c, Ref::NONE, l);
                b.end();
                b.begin(false, false);
                match w {
                    0 => call(&mut b, "malloc", &[int], &[size], true),
                    2 => call(&mut b, "realloc", &[ptr, int], &[given[0], size], false),
                    _ => call(&mut b, "calloc", &[int, int], &[size, Ref::int(1).unwrap()], true),
                }
                b.begin(true, false);
                call(&mut b, to.as_deref().unwrap(), args, &given, w != 2);
            }
            _ => unreachable!(),
        }
        if !b.fact_of.is_empty() {
            b.fact_of.resize(b.insts.len(), 0);
        }
        u.symbols[sym].linkage = Some((Linkage::Internal, Visibility::Default));
        u.functions.push(Function { sym: sym as u32, align: 16, section: None, scope: None, body: Ok(b), wish: Wish::None });
    }
}

/// The program's object. `own`: forms of the crate itself; `beside`: machine code of LLVM's part and the allocator's functions.
/// `stock` makes one object of the libraries with bitcode and keeps the names that it is given.
pub fn program(stamp: u64, exported: &[String], rlibs: &[PathBuf], own: Vec<Vec<u8>>, beside: &[Vec<u8>], level: OptLevel, #[cfg(feature = "native-only")] target: &crate::native::Target, #[cfg(not(feature = "native-only"))] stock: impl FnOnce(&[PathBuf], &[String]) -> Result<Option<Vec<u8>>, String>) -> Result<Vec<u8>, String> {
    let start = std::time::Instant::now();
    let files = rlibs.iter().map(|p| std::fs::read(p).map(|b| (p, b)).map_err(|e| format!("{}: {e}", p.display()))).collect::<Result<Vec<_>, _>>()?;
    let (mut forms, mut names, mut read_by_stock) = (vec![], vec!["main"], vec![]);
    // The unwind tables reference the personality after the reachability walk.
    #[cfg(feature = "native-only")]
    names.push("rust_eh_personality");
    names.extend(exported.iter().map(|n| &n[..]));
    let mut look = |from: &dyn std::fmt::Display, o| {
        match object(o).ok_or_else(|| format!("{from}: a damaged object"))? {
            Found::Form(f) => forms.push(Reader::new(f, stamp).map_err(|e| format!("{from}: {e}"))?),
            Found::Code(open) => names.extend(open),
            Found::Bitcode => return Ok(true),
        }
        Ok::<_, String>(false)
    };
    for (p, all) in &files {
        let mut bitcode = false;
        for o in members(all)? {
            bitcode |= look(&p.display(), o)?;
        }
        if bitcode {
            read_by_stock.push(p.to_path_buf());
        }
    }
    for o in beside {
        look(&"this crate", o)?;
    }
    for f in &own {
        forms.push(Reader::new(f, stamp)?);
    }
    #[cfg(feature = "native-only")]
    if let Some(file) = read_by_stock.first() {
        return Err(format!("cannot read LLVM bitcode from {}", file.display()));
    }
    let count = forms.len();
    #[cfg(not(feature = "native-only"))]
    if forms.iter().any(|u| !u.object.is_empty()) {
        return Err("a native assembly object in hybrid LTO".into());
    }
    #[cfg(feature = "native-only")]
    let assembly = {
        let mut objects = vec![];
        for bytes in forms.iter().map(|u| u.object).filter(|b| !b.is_empty()) {
            if !bytes.starts_with(b"\x7fELF\x02\x01\x01") || bytes.get(16..20) != Some(b"\x01\x00\x3e\x00") {
                return Err("expected an x86-64 relocatable assembly object in LTO".into());
            }
            let Some(Found::Code(open)) = object(bytes) else {
                return Err("a damaged assembly object in LTO".into());
            };
            names.extend(open);
            objects.push(bytes);
        }
        objects
    };
    let p = Program::new(forms)?;
    #[cfg(not(feature = "native-only"))]
    let more = {
        let mut kept: Vec<String> = exported.to_vec();
        kept.extend(names.iter().map(|n| n.to_string()));
        for id in 0..p.len() as u32 {
            let s = p.symbol(id)?;
            if s.home != form::store::Home::Form {
                kept.push(s.name.into());
            }
        }
        kept.sort_unstable();
        kept.dedup();
        let more = stock(&read_by_stock, &kept)?;
        READ.lock().unwrap().extend(read_by_stock);
        more
    };
    #[cfg(not(feature = "native-only"))]
    if let Some(Found::Code(open)) = more.as_deref().map(|o| object(o).ok_or("a damaged object of stock's LTO")).transpose()? {
        names.extend(open);
    }
    let mut roots: Vec<u32> = names.into_iter().filter_map(|n| p.find(n)).filter(|&id| p.symbol(id).is_ok_and(|s| s.home == form::store::Home::Form)).collect();
    roots.sort_unstable();
    roots.dedup();
    let unit = crate::keep::join(&p, &roots)?;
    #[cfg(feature = "native-only")]
    let unit = target.prepare(unit);
    #[cfg(not(feature = "native-only"))]
    let unit = {
        let mut unit = unit;
        allocator(&mut unit);
        unit
    };
    crate::log("lto", unit.functions.len(), "ours");
    let (functions, symbols, read) = (unit.functions.len(), p.len(), start.elapsed());
    #[cfg(not(feature = "native-only"))]
    let object = match crate::emit::object(unit, false, level, true, None) {
        // Each body as its library stored it, which is what the trials of that library accepted.
        Err(why) if level != OptLevel::No => {
            crate::log("lto", functions, &format!("not optimized: {why}"));
            crate::emit::object(crate::keep::join(&p, &roots)?, false, OptLevel::No, true, None)?
        }
        r => r?,
    };
    #[cfg(feature = "native-only")]
    let object = {
        let emit = || crate::emit::object(unit, false, level, true, None);
        if assembly.is_empty() {
            // Only global assembly and the hybrid retry still borrow the original archives.
            drop(p);
            drop(files);
            drop(own);
            emit()?
        } else {
            let mut local = vec![];
            for &id in &roots {
                let symbol = p.symbol(id)?;
                if symbol.flags & form::store::ASM_LOCAL != 0 {
                    local.push(symbol.name);
                }
            }
            crate::global::combine(&emit()?, &assembly, local.into_iter()).map_err(|e| format!("global assembly: {e}"))?
        }
    };
    crate::checked("lto");
    if form::switch_os("FILL_TIMES").is_some() {
        eprintln!("LTO: {count} units, {symbols} symbols, {} roots, {functions} functions; read {read:?}, made in {:?}", roots.len(), start.elapsed() - read);
    }
    Ok(object)
}
