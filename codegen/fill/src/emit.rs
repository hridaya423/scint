//! A filled unit becomes an object file: machine code for each function, then symbols, variables and relocations.
//!
//! The optimizer, debug conversion and symbol handling are shared by every target. A target supplies
//! the machine code generator and the object writer (`x86_64` for ELF, `arm64_macho` for Darwin).
use form::{Body, Const, Kind as Operand, Op, Ref};
use machine::compile::{Frame, LIB, RegisterRange};
use object::{Block, Call, Change, Global, Line, Place as Where, Reach, Routine, Space, Type, Variable};
use rustc_data_structures::fx::FxHashMap;
use rustc_hir::attrs::Linkage;
use rustc_middle::mono::Visibility;
use rustc_session::config::OptLevel;
use std::sync::Arc;

use crate::Unit;
use crate::cx::{Kind, Place, Scope, Watched};

/// Fixup kinds the machine code generators can leave for the object writer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Fix {
    X86Rel,
    X86Call,
    X86Got,
    X86TpOff,
    X86GotTpOff,
    X86TlsGd,
    ArmBranch26,
    ArmPage21,
    ArmPageOff12,
    ArmGotPage21,
    ArmGotPageOff12,
    ArmTlvPage21,
    ArmTlvPageOff12,
    Abs64,
}

/// What an undefined symbol is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum OutKind {
    Function,
    Data,
    Thread,
}

pub(crate) struct RelocParts {
    pub at: u32,
    pub sym: u32,
    pub add: i64,
    pub fix: Fix,
}

pub(crate) struct RowOut {
    pub start: u32,
    pub end: u32,
    pub pad: Option<(u32, bool)>,
}

/// One finished function, as the architecture's machine code generator leaves it.
pub(crate) struct Compiled<Rel> {
    pub begin: u32,
    pub code: Box<[u8]>,
    pub relocs: Box<[Rel]>,
    pub rows: Box<[RowOut]>,
    pub frame: Box<[(u32, Frame)]>,
    pub lines: Box<[(u32, u32)]>,
    pub registers: Box<[RegisterRange]>,
    pub slots: Box<[u32]>,
    pub debug_size: Option<u32>,
    pub prologue: Option<u32>,
}

pub(crate) struct DebugOut<'a> {
    pub routine: Option<u32>,
    pub lines: &'a [Line],
    pub blocks: &'a [Block],
    pub variables: &'a [Variable],
    pub pieces: &'a [(u32, u32)],
    pub places: &'a [u8],
}

/// What an architecture's object writer must provide.
pub(crate) trait Writer {
    type Sym: Copy;
    type OutReloc: Copy;
    type Section;

    fn new(debug: Option<(u8, [&str; 3])>) -> Result<Self, String>
    where Self: Sized;
    #[cfg(all(feature = "native-only", target_arch = "x86_64"))]
    fn split(&mut self, output: Arc<object::Split>);
    #[cfg(feature = "native-only")]
    fn embed(&mut self, bytes: &[u8]);
    #[cfg(windows)]
    fn set_checksums(&mut self, checksums: object::Checksums);
    fn set_personality(&mut self, sym: Self::Sym, name: &str) -> Result<(), String>;
    fn symbol(&mut self, name: &str, reach: Reach, kind: OutKind) -> Result<Self::Sym, String>;
    fn thread_symbol(&mut self, name: &str, reach: Reach) -> Result<Self::Sym, String>;
    fn function_symbol(&mut self, reach: Reach) -> Result<Self::Sym, String>;
    fn another_name(&mut self, name: &str, reach: Reach, of: Self::Sym) -> Result<(), String>;
    fn data(&mut self, sym: Self::Sym, name: &str, place: Where, align: u32, bytes: &[u8], size: u64, rels: &[Self::OutReloc]) -> Result<Self::Section, String>;
    fn data_in(&mut self, sym: Self::Sym, name: &str, section: &str, writable: bool, align: u32, bytes: &[u8], rels: &[Self::OutReloc]) -> Result<Self::Section, String>;
    #[cfg(feature = "native-only")]
    fn coverage(&mut self, sym: Self::Sym, name: &str, section: &str, bytes: &[u8], rels: &mut [Self::OutReloc]) -> Result<Self::Section, String>;
    fn keep(&mut self, section: Self::Section) -> Result<(), String>;
    fn function(&mut self, sym: Self::Sym, name: &str, section: Option<&str>, align: u32, code: &[u8], rels: &[Self::OutReloc], calls: &[Call], frame: &[(u32, Change)], debug: Option<DebugOut<'_>>) -> Result<(), String>;
    fn reloc(&self, at: u32, sym: Self::Sym, add: i64, fix: Fix, code: &[u8]) -> Result<Self::OutReloc, String>;
    fn file(&mut self, path: &str) -> u32;
    fn routine(&mut self, r: &Arc<Routine>) -> u32;
    fn global(&mut self, g: Global, sym: Self::Sym) -> Result<(), String>;
    fn scripts(&mut self, bytes: &[u8]) -> Result<(), String>;
    fn error(&self) -> Option<String> {
        None
    }
    fn finish(self, types: &[(u32, Arc<Type>)], spaces: &[(u32, Arc<Space>)]) -> Result<Vec<u8>, String>;
}

/// What an architecture backend provides to the shared emitter.
pub(crate) trait Backend: Default {
    type Reloc: Copy + Send + Sync;
    type Out: Writer;

    fn configure(&mut self, step: u32, checks: Checks);
    fn compile(&mut self, body: &Body, near: &[bool], name: &str) -> Result<Compiled<Self::Reloc>, String>;
    fn plain(&mut self, body: &Body, near: &[bool]) -> Result<Compiled<Self::Reloc>, String>;
    fn reloc_parts(r: &Self::Reloc) -> RelocParts;
    fn libs() -> &'static [&'static str; 5];
}

struct Symbols<'a, W: Writer> {
    unit: &'a Unit,
    hidden: bool,
    defined: Vec<bool>,
    made: Vec<Option<W::Sym>>,
    library: FxHashMap<&'static str, W::Sym>,
    /// Which function stands for each, or empty.
    same: Vec<u32>,
}
impl<W: Writer> Symbols<'_, W> {
    fn reach(&self, s: u32) -> Result<Reach, String> {
        let n = &self.unit.symbols[s as usize];
        if !self.defined[s as usize] {
            return Ok(if n.weak { Reach::Weak } else { Reach::Global });
        }
        let Some((linkage, visibility)) = n.linkage else { return Err(format!("{} is defined without a linkage", n.name)) };
        let weak = match linkage {
            Linkage::Internal => return Ok(Reach::Local),
            Linkage::External => false,
            Linkage::LinkOnceAny | Linkage::LinkOnceODR | Linkage::WeakAny | Linkage::WeakODR => true,
            _ => return Err("an unusual linkage".into()),
        };
        Ok(match visibility {
            _ if self.hidden && weak => Reach::WeakHidden,
            _ if self.hidden => Reach::Hidden,
            Visibility::Hidden if weak => Reach::WeakHidden,
            Visibility::Hidden => Reach::Hidden,
            Visibility::Default if weak => Reach::Weak,
            Visibility::Default => Reach::Global,
            Visibility::Protected if weak => Reach::WeakProtected,
            Visibility::Protected => Reach::Protected,
        })
    }
    /// Whether the address can be reached without a table.
    fn is_near(&self, s: u32) -> bool {
        self.defined[s as usize] && matches!(self.reach(s), Ok(Reach::Local | Reach::Hidden | Reach::WeakHidden))
    }
    fn get(&mut self, o: &mut W, s: u32) -> Result<W::Sym, String> {
        let s = self.same.get(s as usize).copied().unwrap_or(s);
        if let Some(m) = self.made[s as usize] {
            return Ok(m);
        }
        let reach = self.reach(s)?;
        let n = &self.unit.symbols[s as usize];
        let name = plain_name(&n.name);
        let kind = match n.kind {
            Kind::Function => OutKind::Function,
            Kind::Data => OutKind::Data,
            Kind::Thread => OutKind::Thread,
        };
        let m = if self.defined[s as usize] {
            o.function_symbol(reach)?
        } else if n.kind == Kind::Thread {
            o.thread_symbol(name, reach)?
        } else {
            o.symbol(name, reach, kind)?
        };
        self.made[s as usize] = Some(m);
        Ok(m)
    }
    /// A function that the machine code calls by itself.
    fn library(&mut self, o: &mut W, name: &'static str) -> Result<W::Sym, String> {
        if let Some(&s) = self.library.get(name) {
            return Ok(s);
        }
        let s = match self.unit.symbols.iter().position(|n| n.name == name) {
            Some(s) => self.get(o, s as u32)?,
            None => o.symbol(name, Reach::Global, OutKind::Function)?,
        };
        self.library.insert(name, s);
        Ok(s)
    }
}
/// A name that must not be changed starts with this byte in LLVM.
fn plain_name(n: &str) -> &str {
    n.strip_prefix('\u{1}').unwrap_or(n)
}

#[derive(Clone, Copy, PartialEq, Default)]
pub(crate) enum Checks {
    #[default]
    None,
    Cheap,
    All,
}

/// At level 2 and above or under a size profile, equal functions share code.
/// `OPT=0` leaves the optimizer out, 2 runs it; without the variable `level` decides, as a debugger wants every variable where it was put.
/// `alone`: LLVM cannot take over any more, so a function that the code generator refuses gets the simple one.
pub fn object(unit: Unit, hidden: bool, level: OptLevel, alone: bool, cost: Option<&mut crate::cost::Cost>) -> Result<Vec<u8>, String> {
    let merge = matches!(level, OptLevel::More | OptLevel::Aggressive | OptLevel::Size | OptLevel::SizeMin);
    #[cfg(all(feature = "native-only", target_arch = "aarch64"))]
    if unit.assembly.count != 0 {
        return Err("global assembly on Apple Silicon".into());
    }
    #[cfg(all(feature = "native-only", target_arch = "x86_64"))]
    if unit.assembly.count != 0 {
        let mut unit = unit;
        let assembly = std::mem::take(&mut unit.assembly);
        let code = object_with::<crate::x86_64::X86>(unit, hidden, level, merge, alone, cost)?;
        return assembly.combine(&code).map_err(|e| format!("global assembly: {e}"));
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    let result = crate::arm64_macho::object(unit, hidden, level, merge, alone, cost);
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    let result = object_with::<crate::x86_64::X86>(unit, hidden, level, merge, alone, cost);
    result
}

pub(crate) fn object_with<B: Backend>(mut unit: Unit, hidden: bool, level: OptLevel, merge: bool, alone: bool, mut cost: Option<&mut crate::cost::Cost>) -> Result<Vec<u8>, String> {
    let optimize = level != OptLevel::No;
    if let Some(why) = &unit.refused {
        return Err(why.clone());
    }
    if unit.assembly.count > 0 {
        return Err("assembly outside of functions".into());
    }
    #[cfg(target_os = "windows")]
    {
        if !unit.raw.is_empty() {
            return Err("assembly on Windows".into());
        }
        for n in &unit.symbols {
            if n.kind == Kind::Thread {
                return Err("thread-local data on Windows".into());
            }
            if n.weak && n.linkage.is_none() {
                return Err("an undefined weak reference on Windows".into());
            }
            if let Some(d) = &n.data {
                if d.section.is_some() {
                    return Err("a variable in a named section on Windows".into());
                }
                if d.kept {
                    return Err("a kept variable on Windows".into());
                }
                if d.align > 8192 {
                    return Err("an alignment above 8192 bytes on Windows".into());
                }
            }
        }
    }
    if let Some(why) = unit.functions.iter().find_map(|f| f.body.as_ref().err()) {
        return Err(why.clone());
    }
    // OPT_SHOW=PART:FILE appends functions whose symbol has PART in it, before and after.
    let shown = form::switch("OPT_SHOW").ok().and_then(|v| v.split_once(':').map(|(a, b)| (a.to_string(), b.to_string())));
    let mut funcs: Vec<opt::unit::Func> = (unit.functions.iter_mut())
        .map(|f| {
            let l = unit.symbols[f.sym as usize].linkage.map(|l| l.0);
            let hidden = l == Some(Linkage::Internal);
            let mut body = Body::default();
            match f.body.as_mut().unwrap() {
                b if shown.is_some() => body.clone_from(b),
                b => std::mem::swap(b, &mut body),
            }
            opt::unit::Func { sym: f.sym, body, wish: f.wish, exact: hidden || l == Some(Linkage::External), hidden, own: Default::default() }
        })
        .collect();
    let table = Table { places: std::mem::take(&mut unit.places), watched: std::mem::take(&mut unit.watched) };
    #[cfg(windows)]
    let checksums = std::mem::take(&mut unit.checksums);
    #[cfg(all(feature = "native-only", target_arch = "x86_64"))]
    let dwarf = unit.dwarf.take();
    let unit = &unit;
    let mut s = Symbols::<B::Out> { unit, hidden, defined: unit.symbols.iter().map(|n| n.data.is_some()).collect(), made: vec![None; unit.symbols.len()], library: Default::default(), same: vec![] };
    for sym in unit.functions.iter().map(|f| f.sym).chain(unit.raw.iter().map(|r| r.sym)) {
        s.defined[sym as usize] = true;
    }
    let dbg_opt = unit.debug.as_ref().map(|(v, d)| (*v, [d[0].as_str(), d[1].as_str(), d[2].as_str()]));
    let mut o = <B::Out as Writer>::new(dbg_opt)?;
    #[cfg(feature = "native-only")]
    if let Some(bytes) = &unit.embedded {
        o.embed(bytes);
    }
    #[cfg(all(feature = "native-only", target_arch = "x86_64"))]
    if let Some(output) = dwarf {
        o.split(output);
    }
    #[cfg(windows)]
    o.set_checksums(checksums);
    let mut debug = Debug {
        unit, table,
        files: vec![None; unit.scopes.len()],
        lines: Vec::new(), nodes: Vec::new(), count: 0, pieces: Vec::new(),
        node_of: Default::default(), scope_node: vec![None; unit.scopes.len()],
        touched_scopes: Vec::new(), found: Vec::new(),
        rank: vec![u32::MAX; unit.variables.len()], rank_touched: Vec::new(),
        open: Vec::new(), scratch: Vec::new(), parts: Vec::new(), places: Vec::new(),
    };

    if let Some(p) = unit.symbols.iter().position(|n| n.name == "rust_eh_personality") {
        let name = plain_name(&unit.symbols[p].name).to_string();
        let p = s.get(&mut o, p as u32)?;
        o.set_personality(p, &name)?;
    }
    let ours = form::switch("FILL_CODE").map_or(true, |v| v != "plain");
    // FILL_PLAIN=FROM-TO: functions whose number (a hash of the name) lies in that half-open range of 0..65536 are plain. `find.sh` halves it.
    let range = form::switch("FILL_PLAIN").ok().and_then(|v| v.split_once('-').and_then(|(a, b)| Some(a.parse::<u32>().ok()?..b.parse().ok()?)));
    let show = form::switch("FILL_SHOW").ok();
    let step: u32 = form::switch("OPT").ok().and_then(|v| v.parse().ok()).unwrap_or(if optimize { 2 } else { 0 });
    let mut opt = opt::Opt::default();
    if step >= 2 {
        let data = std::sync::Arc::make_mut(&mut opt.walk.data);
        for (k, n) in unit.symbols.iter().enumerate() {
            if let Some(d) = &n.data
                && !d.mutable
                && matches!(n.kind, Kind::Data)
                && n.linkage.is_some_and(|l| matches!(l.0, Linkage::Internal | Linkage::External))
            {
                data.add(k as u32, &d.bytes, &d.places, d.align);
            }
            if n.weak {
                data.weak(k as u32);
            }
            if matches!(n.name.as_str(), "memcmp" | "bcmp") && n.linkage.is_none() {
                data.compares(k as u32);
            }
            if let Some(w) = opt::round::Way::of(&n.name).filter(|_| n.linkage.is_none()) {
                data.rounds(k as u32, w);
            }
        }
    }
    let mut spent = [std::time::Duration::ZERO; 3];
    let mut size = [0usize; 3];
    size[0] = funcs.iter().map(|f| f.body.insts.len()).sum();
    let mut crew = crate::crew::Crew::new(if step >= 2 { size[0] } else { 0 });
    if let Some(c) = &mut cost {
        c.lap(2);
    }
    let t = std::time::Instant::now();
    // Without `FILL_CHECK` what is cheap: the form once at the end, and the code after merging against that before. 1: all, 0: nothing.
    let checks = match std::env::var("FILL_CHECK").as_deref() {
        Ok("0") => Checks::None,
        Ok("1") => Checks::All,
        _ if step >= 2 => Checks::Cheap,
        _ => Checks::None,
    };
    if checks == Checks::All {
        for f in &funcs {
            form::verify::verify(&f.body).map_err(|e| format!("a wrong form after filling {}: {e}", unit.symbols[f.sym as usize].name))?;
        }
    }
    let mut alive = vec![true; funcs.len()];
    let mut count = opt::unit::Count::default();
    let pinned = || -> Vec<u32> { unit.symbols.iter().filter_map(|n| n.data.as_ref()).flat_map(|d| d.places.iter().map(|p| p.1)).collect() };
    // ALWAYS=0 leaves every call. With debug info the frames of inlined code would have to be checked first.
    if step < 2 && unit.debug.is_none() && form::switch("ALWAYS").as_deref() != Ok("0") {
        alive = opt::quiet::catch(|| opt::unit::always(&mut opt, &mut funcs, unit.symbols.len(), &pinned(), Default::default()).0).map_err(|why| format!("a panic in the inliner: {why}"))?;
    }
    let broken = crate::wrecks("form", unit);
    opt::quiet::catch(|| match step {
        0 => {}
        1 => funcs.iter_mut().for_each(|f| opt.slots.run(&mut f.body, &mut Body::default())),
        _ => {
            let places: Vec<u32> = debug.table.places.iter().map(|p| p.inlined_at).collect();
            let watched: Vec<u32> = debug.table.watched.iter().map(|w| w.inlined_at).collect();
            let mut limits = opt::unit::Limits {
                start: unit.symbols.iter().position(|n| n.name == "main").map_or(u32::MAX, |k| k as u32),
                alone: alone && checks != Checks::None,
                checked: checks != Checks::None,
                broken,
                ..Default::default()
            };
            #[cfg(feature = "native-only")]
            if level == OptLevel::Aggressive {
                limits.aggressive();
            }
            if matches!(level, OptLevel::Size | OptLevel::SizeMin) {
                (limits.plain, limits.hint) = if level == OptLevel::SizeMin { (0, 0) } else { (9, 15) };
                limits.cold = 0;
                limits.vector = 0;
                limits.one = 0;
            }
            (alive, count) = opt::unit::run(&mut opt, &mut funcs, unit.symbols.len(), &pinned(), &limits, &mut crew, opt::origin::Known { places: &places, watched: &watched });
        }
    })
    .map_err(|why| format!("a panic in the optimizer: {why}"))?;
    if count.failed > 0 {
        if !alone {
            return Err(format!("a panic in the optimizer: {}", count.why));
        }
        crate::log("lto", count.failed, &format!("{}: {}", if count.left > 0 { "not optimized" } else { "made again" }, count.why));
    }
    let known = (debug.table.places.len() as u32, debug.table.watched.len() as u32);
    funcs.iter_mut().zip(&alive).filter(|x| *x.1).for_each(|(f, _)| debug.table.add(known, &f.own, &mut f.body));
    spent[0] = t.elapsed();
    // Names that lead to another function's code.
    let mut names_left: Vec<u32> = vec![];
    if merge && form::switch("SAME").as_deref() != Ok("0") {
        let any = |f: &opt::unit::Func| matches!(unit.symbols[f.sym as usize].linkage, Some((Linkage::LinkOnceAny | Linkage::WeakAny, _)));
        let all: Vec<_> = (funcs.iter().zip(&alive).zip(&unit.functions))
            .map(|((n, &alive), f)| {
                // Mach-O has no alias emitter. Keep every name that can be referenced by another unit.
                let candidate = alive && f.section.is_none() && !any(n) && (!cfg!(target_os = "macos") || n.hidden);
                crate::same::One { sym: f.sym, align: f.align, body: candidate.then_some(&n.body), shown: !n.hidden, name: &unit.symbols[f.sym as usize].name }
            })
            .collect();
        s.same = crate::same::same(&all, unit.symbols.len());
        names_left.extend(all.iter().filter(|f| f.shown && s.same[f.sym as usize] != f.sym).map(|f| f.sym));
        alive.iter_mut().zip(&all).for_each(|(a, f)| *a &= s.same[f.sym as usize] == f.sym);
    }
    // By symbol. What the callers of an equal function know has to stay true as well.
    let mut told = vec![false; unit.symbols.len()];
    for f in funcs.iter().filter(|f| f.own.told) {
        told[s.same.get(f.sym as usize).copied().unwrap_or(f.sym) as usize] = true;
    }
    let near: Vec<bool> = (0..unit.symbols.len() as u32).map(|k| s.is_near(s.same.get(k as usize).copied().unwrap_or(k))).collect();
    if let Some(c) = &mut cost {
        c.lap(3);
    }
    let t = std::time::Instant::now();
    let mut jobs: Vec<usize> = (0..funcs.len()).filter(|&k| alive[k]).collect();
    // Large ones first, so that no thread is left with one at the end.
    if crew.parallel() {
        jobs.sort_by_key(|&k| std::cmp::Reverse(funcs[k].body.insts.len()));
    }
    let bodies: Vec<_> = jobs.iter().map(|&k| std::sync::Mutex::new(std::mem::take(&mut funcs[k].body))).collect();
    drop(funcs);
    let codes: Vec<std::sync::OnceLock<Result<Code<B::Reloc>, String>>> = unit.functions.iter().map(|_| Default::default()).collect();
    let variables = !cfg!(windows) && unit.debug.is_some() && !debug.table.watched.is_empty();
    let _checked = opt::team::each(&mut crew, jobs.len(), |next| {
        #[cfg(feature = "check")]
        let mut passed = 0usize;
        let (mut lanes, mut bundle, mut sides, mut sink, mut down, mut alike) = (opt::lanes::Lanes::default(), opt::bundle::Bundle::default(), opt::sides::Sides::default(), opt::sink::Sink::default(), opt::down::Down::default(), opt::alike::Alike::default());
        let off = form::switch("OFF").unwrap_or_default();
        let on = |n: &str| !off.split(',').any(|x| x == n);
        let (mut spare, mut wide, mut late, mut vectors) = (Body::default(), opt::wide::Wide::default(), opt::Opt::default(), form::late::Late::new(crate::vectors::V256));
        late.walk.data = opt.walk.data.clone();
        // Each worker keeps its assembler and register allocation buffers across functions.
        let mut machine = B::default();
        machine.configure(step, checks);
        while let Some(j) = next() {
            let f = &unit.functions[jobs[j]];
            let mut body = std::mem::take(&mut *bodies[j].lock().unwrap());
            let mut tables = vec![];
            let before = alone.then(|| body.clone());
            macro_rules! passes {
                ($b:expr) => {{
                    if step >= 2 {
                        if count.deferred[jobs[j]] {
                            late.run($b);
                        }
                        if on("lanes") { lanes.run(&mut *$b, &mut spare, &late.walk.data); opt::check_late("lanes", $b); }
                        if on("bundle") { bundle.run(&mut *$b, &mut spare); opt::check_late("bundle", $b); }
                        if on("sides") { sides.run(&mut *$b, &mut spare); opt::check_late("sides", $b); }
                        if on("halves") { opt::halves::halves(&mut *$b, &mut spare); opt::check_late("halves", $b); }
                        late.join(&mut *$b, &mut spare, told[f.sym as usize]); opt::check_late("join", $b);
                        opt::peek::peeks(&mut *$b, &mut spare, &opt.walk.data); opt::check_late("peek", $b);
                        opt::pick::picks(&mut *$b, &mut spare); opt::check_late("pick", $b);
                        wide.run(&mut *$b, &mut spare); opt::check_late("wide", $b);
                        if on("rest") { opt::rest::rests(&mut *$b, &mut spare); opt::check_late("rest", $b); }
                        if on("carry") { opt::carry::carries(&mut *$b, &mut spare); opt::check_late("carry", $b); }
                    }
                    vectors.run(&mut *$b, &mut spare); opt::check_late("vectors", $b);
                    opt::share::share($b); opt::check_late("share", $b);
                    if step >= 2 {
                        opt::table::tables(&mut *$b, &mut spare, near.len() as u64, &mut tables); opt::check_late("table", $b);
                        if on("alike") { alike.run(&mut *$b, &mut spare); opt::check_late("alike", $b); }
                        if on("down") { down.run(&mut *$b, &mut spare); opt::check_late("down", $b); }
                        if on("sink") { sink.run(&mut *$b, &mut spare); opt::check_late("sink", $b); }
                        opt::near::nears(&mut *$b, &mut spare); opt::check_late("near", $b);
                        opt::fold::sums($b); opt::check("sums", $b);
                    }
                }};
            }
            // The machine code, with the checks that this build asks for.
            macro_rules! checked {
                () => {{
                    #[cfg(feature = "check")]
                    if checks != Checks::None && let Err(e) = opt::verify(&body) {
                        panic!("a wrong form at the end: {e}");
                    }
                    let made = machine.compile(&body, &near, &unit.symbols[f.sym as usize].name);
                    #[cfg(feature = "check")]
                    if checks != Checks::None && made.is_ok() {
                        passed += 1;
                    }
                    made
                }};
            }
            macro_rules! simple {
                () => {{ machine.plain(&body, &near) }};
            }
            opt::WRECK.set(if broken.0 == f.sym { broken.1 } else { "" });
            let made = opt::quiet::catch(|| {
                crate::breaks(false, &unit.symbols[f.sym as usize].name);
                opt::LOST.set(false);
                let b = &mut body;
                passes!(b);
                if shown.is_some() {
                    show_both(unit, f, &body);
                }
                // FILL_SHOW=NUMBER:FILE appends the name and the form of the functions with that number.
                if let Some((n, to)) = show.as_ref().and_then(|v| v.split_once(':'))
                    && n.parse() == Ok(number(unit, f))
                {
                    append(to, &format!("; {}\n{}{}\n", unit.symbols[f.sym as usize].name, names(unit, &body), form::text::write(&body)));
                }
                if ours && !range.as_ref().is_some_and(|r| r.contains(&number(unit, f))) {
                    checked!()
                } else {
                    simple!()
                }
            });
            let mut made = made.unwrap_or_else(|why| Err(format!("a panic in the code generator: {why}")));
            let failed = made.is_err();
            // LLVM cannot take over: first without the pass that failed, then without any, then the simple generator.
            for (n, way) in ["without what failed", "without the late passes", "with the simple generator"].iter().enumerate() {
                let (Err(why), Some(before)) = (&made, &before) else { break };
                let why = why.clone();
                body.clone_from(before);
                tables.clear();
                (lanes, bundle, sides, sink, down, alike) = Default::default();
                (wide, vectors) = (Default::default(), form::late::Late::new(crate::vectors::V256));
                late = opt::Opt::default();
                late.walk.data = opt.walk.data.clone();
                machine = B::default();
                machine.configure(step, checks);
                let mut dropped = vec![];
                let again = match n {
                    0 => opt::carefully(&mut body, |b| passes!(b)).and_then(|d| {
                        dropped = d;
                        opt::quiet::catch(|| checked!())
                    }),
                    1 => opt::quiet::catch(|| {
                        opt::LOST.set(false);
                        vectors.run(&mut body, &mut spare);
                        checked!()
                    }),
                    _ => opt::quiet::catch(|| {
                        vectors.run(&mut body, &mut spare);
                        simple!()
                    }),
                };
                made = again.unwrap_or_else(Err).map_err(|more: String| format!("{why}; {way}: {more}"));
                if made.is_ok() {
                    crate::log("lto", 1, &format!("made again {way}{}: {why}", dropped.first().map_or(String::new(), |d| format!(" ({d})"))));
                }
            }
            opt::WRECK.set("");
            if failed {
                machine = B::default();
                machine.configure(step, checks);
            }
            let made = made.map(|c| {
                // Line tables omit functions with no inlined calls so backtraces use their full symbol names.
                let scope = f.scope.filter(|&s| cfg!(windows) || unit.debug.is_none()
                    || !matches!(&unit.scopes[s as usize], Scope::Function(r) if r.line == 0)
                    || body.place.iter().any(|&p| p != 0 && debug.table.places[p as usize].inlined_at != 0));
                Code {
                    scope, insts: body.insts.len(), body: variables.then(|| Box::new(body)), tables,
                    begin: c.begin, code: c.code, relocs: c.relocs, rows: c.rows, frame: c.frame, lines: c.lines,
                    registers: c.registers, slots: c.slots, debug_size: c.debug_size, prologue: c.prologue,
                }
            });
            let _ = codes[jobs[j]].set(made);
        }
        #[cfg(feature = "check")]
        { passed }
    });
    drop(crew);
    #[cfg(feature = "check")]
    if checks != Checks::None {
        let mut counts = crate::CHECKED.get();
        counts[(checks == Checks::Cheap) as usize] += _checked.into_iter().sum::<usize>();
        crate::CHECKED.set(counts);
    }
    spent[1] = t.elapsed();
    if let Some(c) = &mut cost {
        c.lap(1);
    }
    let t = std::time::Instant::now();
    let mut own: Vec<<B::Out as Writer>::Sym> = Vec::new();
    let mut rels_buf: Vec<<B::Out as Writer>::OutReloc> = Vec::new();
    let mut calls_buf: Vec<Call> = Vec::new();
    let mut frame_buf: Vec<(u32, Change)> = Vec::new();
    let mut blocks_buf: Vec<Block> = Vec::new();
    let mut variables_buf: Vec<Variable> = Vec::new();
    for (f, code) in unit.functions.iter().zip(codes) {
        let Some(made) = code.into_inner() else { continue };
        // The function starts at `begin`; rows and frame count from there, relocations do not.
        let Code { scope, insts, begin, code, relocs, rows, frame, lines, registers, slots, debug_size, prologue: prologue_opt, body, tables } = made?;
        // Tables that the optimizer made have the numbers behind the unit's symbols.
        own.clear();
        for (k, t) in tables.iter().enumerate() {
            let sym = o.function_symbol(Reach::Local)?;
            rels_buf.clear();
            for &(at, to) in &t.places {
                let sym = s.get(&mut o, to as u32)?;
                rels_buf.push(o.reloc(at, sym, 0, Fix::Abs64, &[])?);
            }
            let name = format!("switch.table.{}.{k}", plain_name(&unit.symbols[f.sym as usize].name));
            o.data(sym, &name, if rels_buf.is_empty() { Where::ReadOnly } else { Where::ReadOnlyAfterLoad }, 8, &t.bytes, t.bytes.len() as u64, &rels_buf)?;
            own.push(sym);
        }
        size[1] += insts;
        size[2] += code.len() - begin as usize;
        let fn_code = &code[begin as usize..];
        rels_buf.clear();
        for r in relocs.iter() {
            let p = B::reloc_parts(r);
            #[cfg(target_os = "windows")]
            if matches!(p.fix, Fix::X86Got | Fix::X86TpOff | Fix::X86GotTpOff | Fix::X86TlsGd) {
                return Err("a GOT or TLS relocation on Windows".into());
            }
            let sym = if p.sym >= LIB { s.library(&mut o, B::libs()[(p.sym - LIB) as usize])? } else if let Some(&t) = (p.sym as usize).checked_sub(unit.symbols.len()).and_then(|k| own.get(k)) { t } else { s.get(&mut o, p.sym)? };
            rels_buf.push(o.reloc(p.at - begin, sym, p.add, p.fix, fn_code)?);
        }
        let call = |r: &RowOut| Call {
            start: r.start,
            end: r.end,
            pad: match r.pad {
                None => object::Pad::None,
                Some((p, false)) => object::Pad::Cleanup(p),
                Some((p, true)) => object::Pad::Handler(p),
            },
        };
        let change = |&(at, f): &(u32, Frame)| {
            let f = match f {
                Frame::Size(n) => Change::Size(n),
                Frame::Base(r, n) => Change::BaseAndSize(r, n),
                Frame::Saved(r, n) => Change::Saved(r, n),
                Frame::Remember => Change::Remember,
                Frame::Restore => Change::Restore,
            };
            (at, f)
        };
        let size = debug_size.unwrap_or_else(|| frame.iter().map(|&(_, f)| if let Frame::Size(n) | Frame::Base(_, n) = f { n } else { 0 }).max().unwrap_or(8));
        // The prologue ends where the frame has its size for the first time.
        let mut prologue = 0;
        for w in frame.iter().take_while(|(_, f)| matches!(f, Frame::Size(_) | Frame::Base(..) | Frame::Saved(..))).scan(0, |before, &(at, f)| match f {
            Frame::Size(n) | Frame::Base(_, n) if n < std::mem::replace(before, n) => None,
            _ => Some(at),
        }) {
            prologue = w;
        }
        let prologue = prologue_opt.unwrap_or(prologue);
        calls_buf.clear();
        calls_buf.extend(rows.iter().map(call));
        frame_buf.clear();
        frame_buf.extend(frame.iter().map(change));
        let sym = s.get(&mut o, f.sym)?;
        let name = plain_name(&unit.symbols[f.sym as usize].name);
        let code = fn_code;
        let mut routine = None;
        if unit.debug.is_some() {
            debug.trace(&mut o, f.scope, &lines, prologue, code.len() as u32);
            if !cfg!(windows) {
                if let Some(b) = body.as_deref() {
                    debug.variables(&mut o, b, size, &slots, &registers);
                }
                debug.blocks(&mut o, &mut blocks_buf, &mut variables_buf);
            }
            routine = debug.routine(&mut o, scope);
        }
        let debug_out = unit.debug.is_some().then(|| DebugOut { routine, lines: &debug.lines, blocks: &blocks_buf, variables: &variables_buf, pieces: &debug.pieces, places: &debug.places });
        o.function(sym, name, f.section.as_deref(), f.align, code, &rels_buf, &calls_buf, &frame_buf, debug_out)?;
    }
    for sym in names_left {
        let (of, reach) = (s.get(&mut o, sym)?, s.reach(sym)?);
        o.another_name(plain_name(&unit.symbols[sym as usize].name), reach, of)?;
    }
    for r in &unit.raw {
        let sym = s.get(&mut o, r.sym)?;
        frame_buf.clear();
        frame_buf.extend(r.frame.iter().map(|&(at, n)| (at, Change::Size(n))));
        o.function(sym, &unit.symbols[r.sym as usize].name, None, 16, &r.code, &[], &[], &frame_buf, None)?;
    }
    for (sym, g) in &unit.globals {
        let sym = s.get(&mut o, *sym)?;
        o.global(g.clone(), sym)?;
    }
    if !unit.scripts.is_empty() {
        o.scripts(&unit.scripts)?;
    }
    if let Some(e) = o.error() {
        return Err(e);
    }
    spent[2] = t.elapsed();
    if let Ok(p) = form::switch("OPT_LOG") {
        use std::io::Write;
        let line = format!("{} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}\n", unit.functions.len(), size[0], size[1], size[2], spent[0].as_nanos(), spent[1].as_nanos(), count.inlined, count.dropped, count.inline_ns, count.slots_ns, count.scan_ns, count.walk_ns, count.chain_ns, count.longest_ns, spent[2].as_nanos(), count.threads);
        std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap().write_all(line.as_bytes()).unwrap();
    }
    for (k, n) in unit.symbols.iter().enumerate() {
        let Some(d) = &n.data else { continue };
        let sym = s.get(&mut o, k as u32)?;
        rels_buf.clear();
        for &(at, to, add) in &d.places {
            let sym = s.get(&mut o, to)?;
            rels_buf.push(o.reloc(at, sym, add, Fix::Abs64, &[])?);
        }
        let align = u32::try_from(d.align).map_err(|_| "an unusual alignment")?;
        let name = plain_name(&n.name);
        let zero = rels_buf.is_empty() && d.bytes.iter().all(|&b| b == 0);
        let to = match n.kind {
            Kind::Thread if zero => Where::ThreadLocalZero,
            Kind::Thread => Where::ThreadLocal,
            _ if d.mutable && zero => Where::Zero,
            _ if d.mutable => Where::Writable,
            _ if rels_buf.is_empty() => Where::ReadOnly,
            _ => Where::ReadOnlyAfterLoad,
        };
        let at = match d.section.as_deref() {
            Some(_) if n.kind == Kind::Thread => return Err("a thread-local variable in a section of its own".into()),
            #[cfg(feature = "native-only")]
            Some(t) if d.coverage => o.coverage(sym, name, t, &d.bytes, &mut rels_buf)?,
            Some(t) => o.data_in(sym, name, t, d.mutable || !rels_buf.is_empty(), align, &d.bytes, &rels_buf)?,
            None => o.data(sym, name, to, align, &d.bytes, d.bytes.len() as u64, &rels_buf)?,
        };
        if d.kept {
            o.keep(at)?;
        }
    }
    o.finish(&unit.types, &unit.spaces)
}

/// Machine code and any inputs still needed by the debug writer.
struct Code<Rel> {
    begin: u32,
    code: Box<[u8]>,
    relocs: Box<[Rel]>,
    rows: Box<[RowOut]>,
    frame: Box<[(u32, Frame)]>,
    lines: Box<[(u32, u32)]>,
    registers: Box<[RegisterRange]>,
    slots: Box<[u32]>,
    debug_size: Option<u32>,
    prologue: Option<u32>,
    scope: Option<u32>,
    insts: usize,
    body: Option<Box<Body>>,
    tables: Vec<opt::table::Table>,
}

fn names(unit: &Unit, b: &Body) -> String {
    b.syms.iter().filter_map(|s| if let form::Sym::Global(g) = s { unit.symbols.get(*g as usize).map(|y| format!("; global {g} = {}\n", y.name)) } else { None }).collect()
}
fn append(to: &str, text: &str) {
    let _ = std::fs::OpenOptions::new().append(true).create(true).open(to).and_then(|mut o| std::io::Write::write_all(&mut o, text.as_bytes()));
}
/// `OPT_SHOW=PART:FILE` appends functions whose symbol has PART in it, before and after.
fn show_both(unit: &Unit, f: &crate::cx::Function, b: &Body) {
    if let Some((part, to)) = form::switch("OPT_SHOW").ok().as_deref().and_then(|v| v.split_once(':'))
        && unit.symbols[f.sym as usize].name.contains(part)
    {
        let old = f.body.as_ref().unwrap();
        append(to, &format!("; {}\n; BEFORE\n{}{}\n; AFTER\n{}{}\n", unit.symbols[f.sym as usize].name, names(unit, old), form::text::write(old), names(unit, b), form::text::write(b)));
    }
}

fn number(unit: &Unit, f: &crate::cx::Function) -> u32 {
    unit.symbols[f.sym as usize].name.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193)) >> 16
}

/// A block or an inlined call while its pieces are collected.
struct Node {
    /// The node around it, or `u32::MAX`. It has a smaller number.
    parent: u32,
    /// For a call: index of its place, and the scope of the function that was inlined.
    call: Option<(u32, u32)>,
    ranges: Vec<(u32, u32)>,
    /// The first node inside, and the next one beside it, or `u32::MAX`.
    inside: u32,
    next: u32,
}
/// The places and watches of a unit, and behind them those that the optimizer made for inlined code, function after function.
#[derive(Default)]
struct Table {
    places: Vec<Place>,
    watched: Vec<Watched>,
}
impl Table {
    /// Takes the new ones of a function and gives them their numbers in the unit.
    fn add(&mut self, known: (u32, u32), own: &opt::origin::Own, b: &mut Body) {
        let (p, w) = (self.places.len() as u32 - known.0, self.watched.len() as u32 - known.1);
        let up = |n: u32| if n < known.0 { n } else { n + p };
        for &(first, at) in &own.places {
            self.places.push(Place { inlined_at: up(at), ..self.places[first as usize] });
        }
        for &(first, at) in &own.watched {
            self.watched.push(Watched { inlined_at: up(at), ..self.watched[first as usize].clone() });
        }
        if !own.places.is_empty() && p > 0 {
            b.place.iter_mut().for_each(|n| *n = up(*n));
        }
        if !own.watched.is_empty() && w > 0 {
            b.insts.iter_mut().filter(|i| i.op == Op::Watch && i.c >= known.1).for_each(|i| i.c += w);
        }
    }
}

/// One variable, or a part of it: its node, number and bytes, then the range of `places` with its expression, empty if unknown.
type Found = (u32, u32, Option<(u64, u64)>, (u32, u32), Option<RegisterRange>);

/// Turns places of the form into lines, blocks and inlined calls, and `Op::Watch` into places of variables, one function at a time.
struct Debug<'a> {
    unit: &'a Unit,
    table: Table,
    files: Vec<Option<u32>>,
    lines: Vec<Line>,
    /// Only the first `count` are in use; the others keep their memory.
    nodes: Vec<Node>,
    count: usize,
    pieces: Vec<(u32, u32)>,
    /// The node of a scope inside of an inlined call.
    node_of: FxHashMap<(u32, u32), u32>,
    /// The node of a scope that is not inside an inlined call.
    scope_node: Vec<Option<u32>>,
    touched_scopes: Vec<u32>,
    found: Vec<Found>,
    /// By variable: when it was first seen.
    rank: Vec<u32>,
    rank_touched: Vec<u32>,
    open: Vec<(u32, u32)>,
    scratch: Vec<u8>,
    parts: Vec<(Option<(u64, u64)>, (u32, u32))>,
    places: Vec<u8>,
}
impl<'a> Debug<'a> {
    /// The file that a scope is in.
    fn file<W: Writer>(&mut self, o: &mut W, scope: u32) -> u32 {
        if let Some(f) = self.files[scope as usize] {
            return f;
        }
        let f = match &self.unit.scopes[scope as usize] {
            Scope::Block { parent, .. } => self.file(o, *parent),
            Scope::Function(r) => o.file(&r.file),
            Scope::File { file, .. } => o.file(file),
        };
        self.files[scope as usize] = Some(f);
        f
    }
    fn routine<W: Writer>(&self, o: &mut W, scope: Option<u32>) -> Option<u32> {
        match &self.unit.scopes[scope? as usize] {
            Scope::Function(r) => Some(o.routine(r)),
            _ => None,
        }
    }
    fn node(&mut self, scope: u32, inlined_at: u32) -> u32 {
        if inlined_at == 0 {
            if let Some(n) = self.scope_node[scope as usize] {
                return n;
            }
        } else if let Some(&n) = self.node_of.get(&(scope, inlined_at)) {
            return n;
        }
        let unit = self.unit;
        let (parent, call) = match &unit.scopes[scope as usize] {
            Scope::File { parent, .. } => (self.node(*parent, inlined_at), None),
            Scope::Block { parent, .. } => (self.node(*parent, inlined_at), None),
            Scope::Function(_) if inlined_at == 0 => (u32::MAX, None),
            Scope::Function(_) => {
                let p = self.table.places[inlined_at as usize];
                (self.node(p.scope, p.inlined_at), Some((inlined_at, scope)))
            }
        };
        let n = match &unit.scopes[scope as usize] {
            Scope::Block { .. } => self.count as u32,
            Scope::Function(_) if inlined_at != 0 => self.count as u32,
            _ => parent,
        };
        if n as usize == self.count {
            if self.count == self.nodes.len() {
                self.nodes.push(Node { parent, call, ranges: Vec::new(), inside: 0, next: 0 });
            }
            let new = &mut self.nodes[self.count];
            (new.parent, new.call) = (parent, call);
            new.ranges.clear();
            self.count += 1;
        }
        if inlined_at == 0 {
            self.touched_scopes.push(scope);
            self.scope_node[scope as usize] = Some(n);
        } else {
            self.node_of.insert((scope, inlined_at), n);
        }
        n
    }
    fn trace<W: Writer>(&mut self, o: &mut W, scope: Option<u32>, places: &[(u32, u32)], prologue: u32, end: u32) {
        self.lines.clear();
        self.count = 0;
        self.node_of.clear();
        for s in self.touched_scopes.drain(..) {
            self.scope_node[s as usize] = None;
        }
        for (k, &(at, p)) in places.iter().enumerate() {
            let until = places.get(k + 1).map_or(end, |n| n.0);
            if p == 0 || until <= at {
                continue;
            }
            let place = self.table.places[p as usize];
            let line = Line { at: at.max(prologue), file: self.file(o, place.scope), line: place.line, column: place.column };
            if self.lines.last().is_none_or(|l| (l.file, l.line, l.column) != (line.file, line.line, line.column)) {
                self.lines.push(line);
            }
            let n = self.node(place.scope, place.inlined_at);
            if n != u32::MAX {
                self.nodes[n as usize].ranges.push((at, until));
            }
        }
        // What stands before the first line belongs to the declaration, as in stock also when it is nothing.
        if let Some(s) = scope
            && !self.lines.is_empty()
            && let Scope::Function(r) = &self.unit.scopes[s as usize]
        {
            let file = self.file(o, s);
            self.lines.insert(0, Line { at: 0, file, line: r.line, column: 0 });
        }
        // What is inside of a node also belongs to it.
        for k in (0..self.count).rev() {
            let (before, here) = self.nodes.split_at_mut(k);
            let n = &mut here[0];
            n.ranges.sort_unstable();
            n.ranges.dedup_by(|b, a| {
                let joined = b.0 <= a.1;
                if joined {
                    a.1 = a.1.max(b.1);
                }
                joined
            });
            if n.parent != u32::MAX {
                before[n.parent as usize].ranges.extend_from_slice(&n.ranges);
            }
        }
    }
    /// Finds the variables of a body. `size` is the frame's, from the return address on; `slots` count from its other end.
    fn variables<W: Writer>(&mut self, o: &mut W, b: &Body, size: u32, slots: &[u32], registers: &[RegisterRange]) {
        self.found.clear();
        self.places.clear();
        if self.table.watched.is_empty() {
            return;
        }
        let watched = std::mem::take(&mut self.table.watched);
        let mut registers = registers.iter().peekable();
        for (k, i) in b.insts.iter().enumerate().filter(|(_, i)| i.op == Op::Watch) {
            let register = registers.next_if(|r| r.watch as usize == k).copied();
            let unit = self.unit;
            let w = &watched[i.c as usize];
            let v = &unit.variables[w.variable as usize];
            let node = if w.inlined_at == 0 {
                match self.scope_node[v.scope as usize] {
                    Some(n) => n,
                    None if matches!(unit.scopes[v.scope as usize], Scope::Function(_)) => u32::MAX,
                    None => continue,
                }
            } else {
                let Some(&n) = self.node_of.get(&(v.scope, w.inlined_at)) else { continue };
                n
            };
            if v.name.text.is_empty() && v.argument == 0 {
                continue;
            }
            self.file(o, v.scope);
            let start = self.places.len();
            if (if i.aux == 1 { address(&mut self.places, b, i.a, size, slots, w) } else { constant(&mut self.places, b, i.a) }).is_none() {
                self.places.truncate(start);
            }
            self.found.push((node, w.variable, w.part, (start as u32, self.places.len() as u32), register));
        }
        // Blocks in order, parameters before the rest and in their own order; the rest as they appear, since of two with one name
        // in one block gdb shows the first.
        self.table.watched = watched;
        let all = &self.unit.variables;
        for v in self.rank_touched.drain(..) {
            self.rank[v as usize] = u32::MAX;
        }
        for (k, f) in self.found.iter().enumerate() {
            let v = f.1 as usize;
            if self.rank[v] == u32::MAX {
                self.rank[v] = k as u32;
                self.rank_touched.push(f.1);
            }
        }
        self.found.sort_by_key(|f| {
            let v = &all[f.1 as usize];
            (f.0.wrapping_add(1), v.argument == 0, v.argument, self.rank[f.1 as usize], f.2)
        });
    }
    /// The blocks and calls found by `trace`, each before those inside it, with their variables.
    fn blocks<W: Writer>(&mut self, o: &mut W, blocks: &mut Vec<Block>, variables: &mut Vec<Variable>) {
        let unit = self.unit;
        let mut first = u32::MAX;
        self.pieces.clear();
        blocks.clear();
        variables.clear();
        blocks.reserve(self.count);
        variables.reserve(self.found.len());
        self.nodes[..self.count].iter_mut().for_each(|n| n.inside = u32::MAX);
        for k in (0..self.count).rev() {
            if self.nodes[k].ranges.is_empty() {
                continue;
            }
            let parent = self.nodes[k].parent;
            let list = if parent == u32::MAX { &mut first } else { &mut self.nodes[parent as usize].inside };
            let next = std::mem::replace(list, k as u32);
            self.nodes[k].next = next;
        }
        self.variables_of(u32::MAX, u32::MAX, variables);
        self.open.clear();
        self.open.push((first, 0));
        while let Some((k, depth)) = self.open.pop() {
            if k == u32::MAX {
                continue;
            }
            let n = &self.nodes[k as usize];
            self.open.extend([(n.next, depth), (n.inside, depth + 1)]);
            let start = self.pieces.len() as u32;
            self.pieces.extend_from_slice(&n.ranges);
            let mut block = Block { routine: None, depth, call: (0, 0, 0), ranges: (start, self.pieces.len() as u32) };
            if let Some((call, function)) = n.call {
                let Scope::Function(r) = &unit.scopes[function as usize] else { continue };
                let at = self.table.places[call as usize];
                (block.routine, block.call) = (Some(o.routine(r)), (self.file(o, at.scope), at.line, at.column));
            }
            blocks.push(block);
            self.variables_of(k, blocks.len() as u32 - 1, variables);
        }
    }
    fn variables_of(&mut self, node: u32, block: u32, out: &mut Vec<Variable>) {
        let from = self.found.partition_point(|f| f.0.wrapping_add(1) < node.wrapping_add(1));
        let to = self.found.partition_point(|f| f.0.wrapping_add(1) <= node.wrapping_add(1));
        let mut k = from;
        while k < to {
            let n = self.found[k].1;
            let next = k + self.found[k..to].iter().take_while(|f| f.1 == n).count();
            let v = &self.unit.variables[n as usize];
            let mut place = self.place(k, next);
            let mut range = None;
            if let (1, (_, _, None, _, Some(r))) = (next - k, self.found[k]) {
                let at = self.places.len() as u32;
                self.places.push(0x50 + r.register);
                place = (at, at + 1);
                range = Some((r.start, r.end));
            }
            out.push(Variable { name: v.name, ty: v.ty, argument: v.argument != 0, file: self.files[v.scope as usize].unwrap_or(0), line: v.line, place, range, block });
            k = next;
        }
    }
    /// The place of a variable from everything that is said about it. If that is not the same everywhere, nothing is known.
    fn place(&mut self, from: usize, to: usize) -> (u32, u32) {
        if let (1, (_, _, None, place, _)) = (to - from, self.found[from]) {
            return place;
        }
        self.parts.clear();
        for k in from..to {
            let (_, _, part, r, _) = self.found[k];
            let e = &self.places[r.0 as usize..r.1 as usize];
            if e.is_empty() {
                return (0, 0);
            }
            match self.parts.last() {
                Some((p, before)) if *p == part => {
                    let before = &self.places[before.0 as usize..before.1 as usize];
                    if before != e {
                        return (0, 0);
                    }
                }
                _ => self.parts.push((part, r)),
            }
        }
        if let [(None, _)] = &self.parts[..] {
            return self.found[from].3;
        }
        self.scratch.clear();
        let mut at = 0;
        let piece = |o: &mut Vec<u8>, n: u64| {
            o.push(0x93);
            uleb(o, n);
        };
        for &(part, r) in &self.parts {
            let Some((a, b)) = part.filter(|p| p.0 >= at) else {
                return (0, 0);
            };
            if a > at {
                piece(&mut self.scratch, a - at);
            }
            self.scratch.extend_from_slice(&self.places[r.0 as usize..r.1 as usize]);
            piece(&mut self.scratch, b - a);
            at = b;
        }
        let start = self.places.len() as u32;
        self.places.extend_from_slice(&self.scratch);
        (start, self.places.len() as u32)
    }
}

/// DWARF's expression for an address that is counted from a slot.
fn address(o: &mut Vec<u8>, b: &Body, a: Ref, size: u32, slots: &[u32], w: &Watched) -> Option<()> {
    let Operand::Value(n) = a.kind() else { return None };
    let i = &b.insts[n as usize];
    let (Op::SlotAddr, Some(&at)) = (i.op, slots.get(i.c as usize)) else { return None };
    let Const::Bits(align) = b.slots[i.c as usize].align else { return None };
    let add = |o: &mut Vec<u8>, n: i64| match n {
        0 => {}
        1.. => {
            o.push(0x23);
            uleb(o, n as u64);
        }
        _ => {
            o.push(0x11);
            sleb(o, n);
            o.push(0x22);
        }
    };
    o.push(0x91);
    if align <= 16 {
        sleb(o, at as i64 - size as i64 + w.offset);
    } else {
        // The frame is a multiple of 16 only, and the slot begins at the next multiple of its own alignment.
        sleb(o, at as i64 - size as i64 + align as i64 - 16);
        o.push(0x11);
        sleb(o, -(align as i64));
        o.push(0x1a);
        add(o, w.offset);
    }
    for &m in &w.more {
        o.push(0x06);
        add(o, m as i64);
    }
    Some(())
}
fn constant(o: &mut Vec<u8>, b: &Body, a: Ref) -> Option<()> {
    if a == Ref::NONE {
        return None;
    }
    let v = match a.kind() {
        Operand::Int(v) => v as i64,
        Operand::Const(k) => match b.consts[k as usize] {
            Const::Bits(v) => v as i64,
            _ => return None,
        },
        _ => return None,
    };
    o.push(0x11);
    sleb(o, v);
    o.push(0x9f);
    Some(())
}
fn uleb(o: &mut Vec<u8>, mut v: u64) {
    while v >= 128 {
        o.push(v as u8 | 128);
        v >>= 7;
    }
    o.push(v as u8);
}
fn sleb(o: &mut Vec<u8>, mut v: i64) {
    while !(-64..64).contains(&v) {
        o.push(v as u8 | 128);
        v >>= 7;
    }
    o.push(v as u8 & 127);
}
