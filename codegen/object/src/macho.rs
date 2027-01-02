//! Writes an ARM64 Mach-O object for Apple silicon from finished functions and data:
//! AArch64 relocations, `__LD,__compact_unwind`, `__TEXT,__gcc_except_tab` exception
//! tables, and `__thread_vars`/TLS data. Uses the `object` crate for the container.
use crate::debug::{QuickMap, Sink, Tables};
use crate::unwind::exceptions;
use crate::{Block, Call, Global, Line, Place, Reach, Rel, Routine, Space, Sym, Type, Variable};
use object_writer::macho::PLATFORM_MACOS;
use std::sync::Arc;
use object_writer::write::{
    MachOBuildVersion, Mangling, Object as WObject, Relocation, RelocationFlags, Symbol as WSymbol, SymbolId,
    SymbolKind, SymbolScope, SymbolSection,
};

/// ARM64 Mach-O relocation kinds used by the code generator.
const FORM: &str = "__scint_form";

/// Cargo passes BSD archives with variable length names, including files
/// with no code. Let the archive reader strip the embedded member names.
pub fn archive_objects(archive: &[u8]) -> Result<Vec<&[u8]>, String> {
    use object_writer::read::archive::ArchiveFile;
    let file = ArchiveFile::parse(archive).map_err(|e| e.to_string())?;
    let mut objects = Vec::new();
    for member in file.members() {
        let member = member.map_err(|e| e.to_string())?;
        let data = member.data(archive).map_err(|e| e.to_string())?;
        if data.starts_with(b"\xcf\xfa\xed\xfe") || data.starts_with(b"BC\xc0\xde") || data.starts_with(b"\xde\xc0\x17\x0b") {
            objects.push(data);
        }
    }
    Ok(objects)
}

/// A Scint module or the unresolved imports of an ordinary machine-code object.
pub enum LinkInput<'a> {
    Form(&'a [u8]),
    Native(Vec<&'a str>),
}

pub fn link_input(bytes: &[u8]) -> Option<LinkInput<'_>> {
    use object_writer::read::{Object, ObjectSection, ObjectSymbol, macho::MachOFile64};
    let file = MachOFile64::<object_writer::LittleEndian>::parse(bytes).ok()?;
    if let Some(section) = file.section_by_name(FORM) {
        return Some(LinkInput::Form(section.data().ok()?));
    }
    let mut imports = Vec::new();
    for sym in file.symbols().filter(|s| s.is_undefined()) {
        let name = sym.name().ok()?;
        imports.push(name.strip_prefix('_').unwrap_or(name));
    }
    Some(LinkInput::Native(imports))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fix {
    Branch26,
    Page21,
    PageOff12,
    GotPage21,
    GotPageOff12,
    TlvPage21,
    TlvPageOff12,
    Abs64,
}

impl Fix {
    fn flags(self) -> RelocationFlags {
        use object_writer::macho::*;
        let (r_type, r_pcrel, r_length) = match self {
            Fix::Branch26 => (ARM64_RELOC_BRANCH26, true, 2),
            Fix::Page21 => (ARM64_RELOC_PAGE21, true, 2),
            Fix::PageOff12 => (ARM64_RELOC_PAGEOFF12, false, 2),
            Fix::GotPage21 => (ARM64_RELOC_GOT_LOAD_PAGE21, true, 2),
            Fix::GotPageOff12 => (ARM64_RELOC_GOT_LOAD_PAGEOFF12, false, 2),
            Fix::TlvPage21 => (ARM64_RELOC_TLVP_LOAD_PAGE21, true, 2),
            Fix::TlvPageOff12 => (ARM64_RELOC_TLVP_LOAD_PAGEOFF12, false, 2),
            Fix::Abs64 => (ARM64_RELOC_UNSIGNED, false, 3),
        };
        RelocationFlags::MachO { r_type, r_pcrel, r_length }
    }
}

/// A relocation in code or data. `sym` is a caller symbol key below `LIB`, or `LIB + i` for library `i`.
#[derive(Clone, Copy, Debug)]
pub struct Reloc {
    pub at: u32,
    pub sym: u32,
    pub add: i64,
    pub fix: Fix,
}

/// A library symbol index marker, matching the code generator's `LIB`.
pub const LIB: u32 = 0xffff_ff00;
/// Names the code generator's `LIBS` table gives library indices. Mach-O's leading underscore
/// is added by the object writer, so names here are the C/linker names without it.
pub const LIBS: [&str; 5] = ["memcpy", "memmove", "memset", "_Unwind_Resume", "_tlv_bootstrap"];

/// What an undefined symbol is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SymKind {
    Function,
    Data,
    Tls,
}

#[derive(Clone, Debug)]
struct Extern {
    name: String,
    kind: SymKind,
}

#[derive(Clone, Debug)]
struct Function {
    key: u32,
    name: String,
    reach: Reach,
    align: u32,
    code: Vec<u8>,
    relocs: Vec<Reloc>,
    calls: Vec<Call>,
    unwind: u32,
    debug: Option<FunctionDebug>,
}

/// DWARF data for one function, passed to [`MachO::set_function_debug`].
#[derive(Clone, Debug, Default)]
pub struct FunctionDebug {
    pub routine: Option<u32>,
    pub lines: Vec<Line>,
    pub blocks: Vec<Block>,
    pub variables: Vec<Variable>,
    pub pieces: Vec<(u32, u32)>,
    pub places: Vec<u8>,
}

#[derive(Clone, Debug)]
struct Data {
    key: u32,
    name: String,
    reach: Reach,
    place: Place,
    align: u32,
    bytes: Vec<u8>,
    size: u64,
    keep: bool,
    initializer: bool,
    relocs: Vec<Reloc>,
}

/// Collects functions, symbols and data, then writes one ARM64 Mach-O object.
pub struct MachO {
    funcs: Vec<Function>,
    data: Vec<Data>,
    form: Vec<u8>,
    externs: QuickMap<u32, Extern>,
    /// Defined symbol keys, with their function index for code symbols.
    defined: QuickMap<u32, Option<usize>>,
    personality: String,
    debug: Option<Tables>,
}

impl Default for MachO {
    fn default() -> Self {
        Self::new()
    }
}

impl MachO {
    pub fn new() -> Self {
        MachO { funcs: vec![], data: vec![], form: vec![], externs: QuickMap::default(), defined: QuickMap::default(), personality: "rust_eh_personality".into(), debug: None }
    }

    /// Symbol that `__compact_unwind` names for functions with an exception table.
    pub fn set_personality(&mut self, name: &str) {
        self.personality = name.to_string();
    }

    /// Enables DWARF version 4 or 5 debug info for functions added afterwards (or already added).
    pub fn set_debug(&mut self, version: u8, producer: &str, name: &str, directory: &str) -> Result<(), String> {
        if version != 4 && version != 5 {
            return Err(format!("unsupported DWARF version {version}"));
        }
        self.debug = Some(Tables::new(version, producer, name, directory));
        Ok(())
    }

    /// Number of a source file for [`Line`]; 0 is the main file.
    pub fn file(&mut self, path: &str) -> u32 {
        self.debug.as_mut().map_or(0, |d| d.file(path))
    }

    /// Number of a function for [`FunctionDebug::routine`].
    pub fn routine(&mut self, r: &Arc<Routine>) -> u32 {
        self.debug.as_mut().map_or(0, |d| d.routine(r))
    }

    /// A static variable for the debugger. `key` is the symbol key already given to `data` or `extern_symbol`.
    pub fn global(&mut self, g: Global, key: u32) -> Result<(), String> {
        if key >= LIB {
            return Err(format!("symbol key {key:#x} is in the library range"));
        }
        if let Some(d) = &mut self.debug {
            d.global(g, Sym::from_raw(key));
        }
        Ok(())
    }

    /// An undefined external symbol, named without Mach-O's leading underscore.
    pub fn extern_symbol(&mut self, key: u32, name: &str, kind: SymKind) {
        self.externs.insert(key, Extern { name: name.to_string(), kind });
    }

    fn claim(&mut self, key: u32, function: Option<usize>) -> Result<(), String> {
        if key >= LIB {
            return Err(format!("symbol key {key:#x} is in the library range"));
        }
        if self.externs.contains_key(&key) || self.defined.contains_key(&key) {
            return Err(format!("symbol key {key} is defined twice"));
        }
        self.defined.insert(key, function);
        Ok(())
    }

    pub fn function(&mut self, key: u32, name: &str, reach: Reach, align: u32, code: &[u8], relocs: &[Reloc], calls: &[Call]) -> Result<(), String> {
        self.claim(key, Some(self.funcs.len()))?;
        self.funcs.push(Function { key, name: name.to_string(), reach, align, code: code.to_vec(), relocs: relocs.to_vec(), calls: calls.to_vec(), unwind: 0x0400_0000, debug: None });
        Ok(())
    }

    /// Contiguous pairs saved below x29, starting with x19 and x20.
    pub fn saved_integers(&mut self, key: u32, count: usize) -> Result<(), String> {
        if count > 10 || count % 2 != 0 {
            return Err("invalid Darwin saved register count".into());
        }
        let index = self.defined.get(&key).and_then(|&i| i).ok_or_else(|| format!("unknown function key {key}"))?;
        self.funcs[index].unwind = 0x0400_0000 | ((1 << (count / 2)) - 1);
        Ok(())
    }

    /// A leaf with its return address in LR and no saved register pairs.
    pub fn frameless(&mut self, key: u32, size: u32) -> Result<(), String> {
        let index = self.defined.get(&key).and_then(|&i| i).ok_or_else(|| format!("unknown function key {key}"))?;
        if !self.funcs[index].calls.is_empty() || size % 16 != 0 || size / 16 > 0xfff {
            return Err("invalid frameless Darwin function".into());
        }
        self.funcs[index].unwind = 0x0200_0000 | ((size / 16) << 12);
        Ok(())
    }

    /// Attaches DWARF data to a function already added with [`MachO::function`].
    pub fn set_function_debug(&mut self, key: u32, debug: FunctionDebug) -> Result<(), String> {
        let index = self.defined.get(&key).and_then(|&i| i).ok_or_else(|| format!("unknown function key {key}"))?;
        self.funcs[index].debug = Some(debug);
        Ok(())
    }

    /// A data symbol. For zero places `bytes` may be empty and `size` is its size.
    pub fn data(&mut self, key: u32, name: &str, reach: Reach, place: Place, align: u32, bytes: &[u8], size: u64, relocs: &[Reloc]) -> Result<(), String> {
        self.claim(key, None)?;
        let size = if matches!(place, Place::Zero | Place::ThreadLocalZero) { size } else { bytes.len() as u64 };
        self.data.push(Data { key, keep: false, initializer: false, name: name.to_string(), reach, place, align, bytes: bytes.to_vec(), size, relocs: relocs.to_vec() });
        Ok(())
    }

    /// Store constructor pointers in dyld's initialization table.
    pub fn initializer(&mut self, key: u32, name: &str, reach: Reach, align: u32, bytes: &[u8], relocs: &[Reloc]) -> Result<(), String> {
        if align != 8 || bytes.is_empty() || bytes.len() % 8 != 0 {
            return Err("Mach-O constructors must be aligned pointers".into());
        }
        self.data(key, name, reach, Place::Writable, align, bytes, bytes.len() as u64, relocs)?;
        self.data.last_mut().unwrap().initializer = true;
        Ok(())
    }

    pub fn keep(&mut self, key: u32) -> Result<(), String> {
        let data = self.data.last_mut().filter(|d| d.key == key).ok_or("missing retained Mach-O data")?;
        data.keep = true;
        Ok(())
    }

    pub fn set_form(&mut self, form: &[u8]) {
        self.form = form.to_vec();
    }

    pub fn finish(self) -> Result<Vec<u8>, String> {
        self.finish_with(&[], &[])
    }

    /// Writes the object, including DWARF debug info when [`MachO::set_debug`] was called.
    pub fn finish_with(mut self, types: &[(u32, Arc<Type>)], spaces: &[(u32, Arc<Space>)]) -> Result<Vec<u8>, String> {
        let debug = self.debug.take();
        let mut o = WObject::new(object_writer::BinaryFormat::MachO, object_writer::Architecture::Aarch64, object_writer::Endianness::Little);
        o.set_mangling(Mangling::MachO);
        o.set_subsections_via_symbols();
        let mut version = MachOBuildVersion::default();
        version.platform = PLATFORM_MACOS;
        version.minos = 0x000b_0000;
        version.sdk = 0x000e_0000;
        o.set_macho_build_version(version);

        let data_section = |d: &Data| match d.place {
            Place::ReadOnly => if d.relocs.is_empty() { object_writer::write::StandardSection::ReadOnlyData } else { object_writer::write::StandardSection::ReadOnlyDataWithRel },
            Place::ReadOnlyAfterLoad => object_writer::write::StandardSection::ReadOnlyDataWithRel,
            Place::Writable => object_writer::write::StandardSection::Data,
            Place::Zero => object_writer::write::StandardSection::UninitializedData,
            Place::ThreadLocal => object_writer::write::StandardSection::Tls,
            Place::ThreadLocalZero => object_writer::write::StandardSection::UninitializedTls,
        };
        let has_text = !self.funcs.is_empty();
        let has_lsda = self.funcs.iter().any(|f| f.calls.iter().any(|c| c.pad != crate::Pad::None));
        let (mut need_ro, mut need_ro_rel, mut need_data, mut need_zero, mut need_tls, mut need_tls_zero) = (false, false, false, false, false, false);
        let mut need_init = false;
        for d in &self.data {
            if d.initializer {
                need_init = true;
                continue;
            }
            match d.place {
                Place::ReadOnly if d.relocs.is_empty() => need_ro = true,
                Place::ReadOnly | Place::ReadOnlyAfterLoad => need_ro_rel = true,
                Place::Writable => need_data = true,
                Place::Zero => need_zero = true,
                Place::ThreadLocal => need_tls = true,
                Place::ThreadLocalZero => need_tls_zero = true,
            }
        }
        // Create sections in Mach-O segment order before symbols, because a TLS helper creates `__thread_vars` on demand.
        // Compact unwind and DWARF use local relocations that store object
        // addresses. Keep text at address zero, even in rlibs with a form section.
        let text_id = has_text.then(|| o.section_id(object_writer::write::StandardSection::Text));
        if need_ro {
            o.section_id(object_writer::write::StandardSection::ReadOnlyData);
        }
        if need_ro_rel {
            o.section_id(object_writer::write::StandardSection::ReadOnlyDataWithRel);
        }
        if need_data {
            o.section_id(object_writer::write::StandardSection::Data);
        }
        let initializers = need_init.then(|| {
            let sec = o.add_section(b"__DATA".to_vec(), b"__mod_init_func".to_vec(), object_writer::SectionKind::Data);
            o.section_mut(sec).flags = object_writer::SectionFlags::MachO {
                flags: object_writer::macho::S_MOD_INIT_FUNC_POINTERS,
            };
            sec
        });
        if need_zero {
            o.section_id(object_writer::write::StandardSection::UninitializedData);
        }
        if need_tls {
            o.section_id(object_writer::write::StandardSection::Tls);
        }
        if need_tls_zero {
            o.section_id(object_writer::write::StandardSection::UninitializedTls);
        }
        if need_tls || need_tls_zero {
            o.section_id(object_writer::write::StandardSection::TlsVariables);
        }
        let gcc_id = has_lsda.then(|| o.add_section(b"__TEXT".to_vec(), b"__gcc_except_tab".to_vec(), object_writer::write::SectionKind::Other));
        let compact_id = has_text.then(|| o.add_section(b"__LD".to_vec(), b"__compact_unwind".to_vec(), object_writer::write::SectionKind::Debug));

        let scope = |r: Reach| match r {
            Reach::Local => SymbolScope::Compilation,
            Reach::Hidden | Reach::WeakHidden => SymbolScope::Linkage,
            Reach::Global | Reach::Protected | Reach::Weak | Reach::WeakProtected => SymbolScope::Dynamic,
        };
        let weak = |r: Reach| matches!(r, Reach::Weak | Reach::WeakHidden | Reach::WeakProtected);

        let symbols = self.defined.len() + self.externs.len();
        let mut ids = QuickMap::with_capacity_and_hasher(symbols, Default::default());
        let mut by_name = QuickMap::with_capacity_and_hasher(symbols + LIBS.len(), Default::default());
        for (&key, e) in &self.externs {
            ids.insert(key, add_undefined(&mut o, &mut by_name, &e.name, e.kind));
        }
        // Create defined symbols and append their section data.
        let mut func_offsets = Vec::with_capacity(self.funcs.len());
        let mut defined = QuickMap::with_capacity_and_hasher(self.defined.len(), Default::default());
        for f in &self.funcs {
            let sym = o.add_symbol(WSymbol {
                name: f.name.as_bytes().to_vec(),
                value: 0,
                size: f.code.len() as u64,
                kind: SymbolKind::Text,
                scope: scope(f.reach),
                weak: weak(f.reach),
                section: SymbolSection::Undefined,
                flags: object_writer::write::SymbolFlags::None,
            });
            let text = text_id.unwrap();
            let off = o.append_section_data(text, &f.code, f.align.max(1) as u64);
            {
                let s = o.symbol_mut(sym);
                s.section = SymbolSection::Section(text);
                s.value = off;
                s.size = f.code.len() as u64;
            }
            ids.insert(f.key, sym);
            by_name.insert(f.name.as_str(), sym);
            defined.insert(f.key, (text, off));
            func_offsets.push(off);
        }
        let mut data_offsets = Vec::with_capacity(self.data.len());
        for d in &self.data {
            let sec = if d.initializer { initializers.unwrap() } else { o.section_id(data_section(d)) };
            let kind = if matches!(d.place, Place::ThreadLocal | Place::ThreadLocalZero) { SymbolKind::Tls } else { SymbolKind::Data };
            let sym = o.add_symbol(WSymbol {
                name: d.name.as_bytes().to_vec(),
                value: 0,
                size: d.size,
                kind,
                scope: scope(d.reach),
                weak: weak(d.reach),
                section: SymbolSection::Undefined,
                flags: if d.keep {
                    let mut n_desc = object_writer::macho::N_NO_DEAD_STRIP;
                    if weak(d.reach) {
                        n_desc |= object_writer::macho::N_WEAK_DEF;
                    }
                    object_writer::write::SymbolFlags::MachO { n_desc }
                } else {
                    object_writer::write::SymbolFlags::None
                },
            });
            let off = if matches!(d.place, Place::Zero | Place::ThreadLocalZero) {
                o.add_symbol_bss(sym, sec, d.size, d.align.max(1) as u64)
            } else {
                o.add_symbol_data(sym, sec, &d.bytes, d.align.max(1) as u64)
            };
            ids.insert(d.key, sym);
            by_name.insert(d.name.as_str(), sym);
            defined.insert(d.key, (sec, off));
            data_offsets.push(off);
        }
        // Function relocations.
        for (f, &off) in self.funcs.iter().zip(&func_offsets) {
            let text = text_id.unwrap();
            for r in &f.relocs {
                let symbol = resolve(r.sym, &ids, &mut o, &mut by_name)?;
                o.add_relocation(text, Relocation { offset: off + r.at as u64, symbol, addend: r.add, flags: r.fix.flags() }).map_err(|e| e.to_string())?;
            }
        }
        // Data relocations.
        for (d, &off) in self.data.iter().zip(&data_offsets) {
            if d.relocs.is_empty() {
                continue;
            }
            let sec = defined[&d.key].0;
            for r in &d.relocs {
                let symbol = resolve(r.sym, &ids, &mut o, &mut by_name)?;
                o.add_relocation(sec, Relocation { offset: off + r.at as u64, symbol, addend: r.add, flags: Fix::Abs64.flags() }).map_err(|e| e.to_string())?;
            }
        }
        // Exception tables and compact unwind. Every function needs a compact unwind row so
        // the unwinder can step through objects that contain no exception table of their own.
        let mut spans = vec![None; self.funcs.len()];
        if let Some(gcc) = gcc_id {
            let mut table = Vec::new();
            let mut one = Vec::new();
            for (k, f) in self.funcs.iter().enumerate() {
                let has = f.calls.iter().any(|c| c.pad != crate::Pad::None);
                if has {
                    exceptions(&f.calls, &mut one);
                    let at = table.len() as u64;
                    table.extend_from_slice(&one);
                    spans[k] = Some(at);
                }
            }
            o.append_section_data(gcc, &table, 4);
        }
        if let Some(compact) = compact_id {
            let mut rows = vec![0u8; self.funcs.len() * 32];
            for (k, f) in self.funcs.iter().enumerate() {
                let at = k * 32;
                rows[at + 8..at + 12].copy_from_slice(&(f.code.len() as u32).to_le_bytes());
                let encoding: u32 = f.unwind | if spans[k].is_some() { 0x4000_0000 } else { 0 };
                rows[at + 12..at + 16].copy_from_slice(&encoding.to_le_bytes());
            }
            let compact_off = o.append_section_data(compact, &rows, 8);
            let text_sec_sym = o.section_symbol(text_id.unwrap());
            // A section-relative ARM64_RELOC_UNSIGNED field holds the target section's
            // address plus the addend; use a local symbol at each LSDA so the linker
            // computes that address rather than us guessing section layout.
            let lsda_syms: Vec<Option<SymbolId>> = match gcc_id {
                Some(gcc) => spans.iter().enumerate().map(|(k, lsda)| {
                    lsda.map(|at| o.add_symbol(WSymbol {
                        name: format!("l_lsda{k}").into_bytes(),
                        value: at,
                        size: 0,
                        kind: SymbolKind::Data,
                        scope: SymbolScope::Compilation,
                        weak: false,
                        section: SymbolSection::Section(gcc),
                        flags: object_writer::write::SymbolFlags::None,
                    }))
                }).collect(),
                None => vec![None; self.funcs.len()],
            };
            let pers = spans.iter().any(Option::is_some).then(|| match by_name.get(self.personality.as_str()).copied() {
                Some(id) => id,
                None => {
                    let id = o.add_symbol(WSymbol {
                        name: self.personality.as_bytes().to_vec(),
                        value: 0,
                        size: 0,
                        kind: SymbolKind::Text,
                        scope: SymbolScope::Dynamic,
                        weak: false,
                        section: SymbolSection::Undefined,
                        flags: object_writer::write::SymbolFlags::None,
                    });
                    by_name.insert(self.personality.as_str(), id);
                    id
                }
            });
            for k in 0..self.funcs.len() {
                let row = compact_off + (k * 32) as u64;
                o.add_relocation(compact, Relocation {
                    offset: row,
                    symbol: text_sec_sym,
                    addend: func_offsets[k] as i64,
                    flags: Fix::Abs64.flags(),
                }).map_err(|e| e.to_string())?;
                if let (Some(pers), Some(lsda_sym)) = (pers, lsda_syms[k]) {
                    o.add_relocation(compact, Relocation {
                        offset: row + 16,
                        symbol: pers,
                        addend: 0,
                        flags: Fix::Abs64.flags(),
                    }).map_err(|e| e.to_string())?;
                    o.add_relocation(compact, Relocation {
                        offset: row + 24,
                        symbol: lsda_sym,
                        addend: 0,
                        flags: Fix::Abs64.flags(),
                    }).map_err(|e| e.to_string())?;
                }
            }
        }
        let mut debug_data = false;
        if let Some(mut d) = debug {
            let empty = FunctionDebug::default();
            for f in &self.funcs {
                let fd = f.debug.as_ref().unwrap_or(&empty);
                let fun = crate::Function {
                    sym: Sym::from_raw(f.key),
                    name: &f.name,
                    routine: fd.routine,
                    code: &f.code,
                    align: f.align,
                    rels: &[],
                    calls: &[],
                    frame: &[],
                    lines: &fd.lines,
                    blocks: &fd.blocks,
                    variables: &fd.variables,
                    pieces: &fd.pieces,
                    places: &fd.places,
                };
                d.function(Sym::from_raw(f.key), &fun);
            }
            let mut sink = RawSink::default();
            d.finish_into(&mut sink, types, spaces);
            let RawSink { mut sections } = sink;
            let raw_count = sections.len() as u32;
            let mut debug_ids = Vec::with_capacity(sections.len());
            for s in &mut sections {
                let mut rels = std::mem::take(&mut s.rels);
                let mut keep = 0;
                for i in 0..rels.len() {
                    let r = rels[i];
                    if u32::MAX - r.sym.raw() < raw_count {
                        match r.kind {
                            crate::Kind::Abs32 => {
                                let at = r.at as usize;
                                if at + 4 > s.data.len() {
                                    return Err(format!("debug relocation past end of {}", s.name));
                                }
                                s.data[at..at + 4].copy_from_slice(&(r.add as u32).to_le_bytes());
                            }
                            _ => return Err(format!("unsupported debug section relocation {:?} in {}", r.kind, s.name)),
                        }
                    } else {
                        if r.kind != crate::Kind::Abs64 {
                            return Err(format!("unsupported debug relocation {:?} in {}", r.kind, s.name));
                        }
                        rels[keep] = r;
                        keep += 1;
                    }
                }
                rels.truncate(keep);
                s.rels = rels;
                let name = format!("__{}", s.name.trim_start_matches('.'));
                if name.len() > 16 {
                    return Err(format!("Mach-O debug section name too long: {name}"));
                }
                let sec = o.add_section(b"__DWARF".to_vec(), name.into_bytes(), object_writer::write::SectionKind::Debug);
                o.set_section_data(sec, std::mem::take(&mut s.data), 1);
                debug_ids.push(sec);
            }
            for (s, sec) in sections.iter().zip(debug_ids) {
                for r in &s.rels {
                    // dsymutil maps object addresses through the debug map. Keep the local
                    // section relocations that clang uses, including for static data.
                    let (symbol, addend) = match defined.get(&r.sym.raw()).copied() {
                        Some((ref_id, off)) => {
                            debug_data |= Some(ref_id) != text_id;
                            (o.section_symbol(ref_id), off as i64 + r.add)
                        }
                        None => (resolve(r.sym.raw(), &ids, &mut o, &mut by_name)?, r.add),
                    };
                    o.add_relocation(sec, Relocation { offset: r.at as u64, symbol, addend, flags: Fix::Abs64.flags() }).map_err(|e| e.to_string())?;
                }
            }
        }
        if !self.form.is_empty() {
            let section = o.add_section(b"__DWARF".to_vec(), FORM.as_bytes().to_vec(), object_writer::SectionKind::Debug);
            o.set_section_data(section, self.form, 1);
        }
        let mut bytes = o.write().map_err(|e| e.to_string())?;
        if debug_data {
            relocate_debug_data(&mut bytes).map_err(|e| e.to_string())?;
        }
        Ok(bytes)
    }
}

// Mach-O local relocations store an object address. Text starts at zero, but
// only the finished layout tells us where data (especially zero-fill) starts.
fn relocate_debug_data(bytes: &mut [u8]) -> Result<(), object_writer::read::Error> {
    use object_writer::read::{Object, ObjectSection, RelocationTarget, macho::MachOFile64};
    let file = MachOFile64::<object_writer::LittleEndian>::parse(&*bytes)?;
    let mut fixes = Vec::new();
    for section in file.sections() {
        if section.segment_name()? != Some("__DWARF") {
            continue;
        }
        let Some((base, _)) = section.file_range() else { continue };
        for (at, r) in section.relocations() {
            let RelocationTarget::Section(id) = r.target() else { continue };
            let start = file.section_by_index(id)?.address();
            if start != 0 {
                debug_assert_eq!(r.size(), 64);
                fixes.push(((base + at) as usize, start));
            }
        }
    }
    for (at, start) in fixes {
        let slot: &mut [u8; 8] = (&mut bytes[at..at + 8]).try_into().unwrap();
        *slot = u64::from_le_bytes(*slot).wrapping_add(start).to_le_bytes();
    }
    Ok(())
}

#[derive(Default)]
struct RawSink {
    sections: Vec<RawSection>,
}

struct RawSection {
    name: &'static str,
    data: Vec<u8>,
    rels: Vec<Rel>,
}

impl Sink for RawSink {
    fn section(&mut self, name: &'static str, data: &[u8], rels: &[Rel]) -> Sym {
        let idx = self.sections.len();
        let raw = u32::MAX - idx as u32;
        self.sections.push(RawSection { name, data: data.to_vec(), rels: rels.to_vec() });
        Sym::from_raw(raw)
    }
}

fn add_undefined<'a>(o: &mut WObject, by_name: &mut QuickMap<&'a str, SymbolId>, name: &'a str, kind: SymKind) -> SymbolId {
    if let Some(&id) = by_name.get(name) {
        return id;
    }
    let id = o.add_symbol(WSymbol {
        name: name.as_bytes().to_vec(),
        value: 0,
        size: 0,
        kind: match kind { SymKind::Function => SymbolKind::Text, SymKind::Data => SymbolKind::Data, SymKind::Tls => SymbolKind::Tls },
        scope: SymbolScope::Dynamic,
        weak: false,
        section: SymbolSection::Undefined,
        flags: object_writer::write::SymbolFlags::None,
    });
    by_name.insert(name, id);
    id
}

#[inline]
fn resolve<'a>(key: u32, ids: &QuickMap<u32, SymbolId>, o: &mut WObject, by_name: &mut QuickMap<&'a str, SymbolId>) -> Result<SymbolId, String> {
    if key >= LIB {
        let i = (key - LIB) as usize;
        let name = *LIBS.get(i).ok_or_else(|| format!("library index {i}"))?;
        return Ok(add_undefined(o, by_name, name, SymKind::Function));
    }
    ids.get(&key).copied().ok_or_else(|| format!("unknown symbol key {key}"))
}
