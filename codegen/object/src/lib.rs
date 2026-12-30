//! Writes an ELF object for x86-64 Linux from finished functions, in one pass into one buffer: code, relocations, unwind tables,
//! exception tables, line tables and debug info.
mod debug;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod macho;
mod unwind;
#[cfg(target_os = "windows")]
mod coff;
#[cfg(target_os = "windows")]
pub use coff::{Checksums, Object};
pub use debug::{Global, Member, Name, Routine, Space, Type, TypeKind, Variable, Variants, Within, keep};
#[cfg(target_os = "linux")]
pub use debug::Split;
pub use unwind::{Call, Change, Pad};

/// Numbers of ELF's relocations for x86-64.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Kind {
    Abs64 = 1,
    Pc32 = 2,
    /// Thread-local: an offset in the block of the module, for debug info.
    DtpOff64 = 17,
    /// A call, through the PLT if the linker needs one.
    Plt32 = 4,
    /// Thread-local, general model: `lea rdi`, then a call of `__tls_get_addr`.
    TlsGd = 19,
    TlsLd = 20,
    DtpOff32 = 21,
    /// Thread-local, initial model: an offset from the GOT.
    GotTpOff = 22,
    /// Thread-local in the program itself: an offset from fs.
    TpOff32 = 23,
    #[cfg(target_os = "linux")]
    Pc64 = 24,
    Abs32 = 10,
    /// An address from the GOT that the linker may shorten; the second one for instructions with a REX prefix.
    GotPcRelX = 41,
    RexGotPcRelX = 42,
}

#[derive(Clone, Copy, Debug)]
pub struct Rel {
    pub at: u32,
    pub kind: Kind,
    pub sym: Sym,
    pub add: i64,
}

impl Rel {
    fn bytes(self) -> [u8; 24] {
        let mut e = [0; 24];
        e[..8].copy_from_slice(&(self.at as u64).to_le_bytes());
        e[8..16].copy_from_slice(&((self.sym.0 as u64) << 32 | self.kind as u64).to_le_bytes());
        e[16..].copy_from_slice(&self.add.to_le_bytes());
        e
    }
}

/// A symbol of the object. Local ones get their final number at once, the others when the number of local ones is known.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Sym(u32);
impl Sym {
    pub(crate) fn raw(self) -> u32 {
        self.0
    }
    pub(crate) fn from_raw(raw: u32) -> Sym {
        Sym(raw)
    }
}
#[cfg(not(target_os = "windows"))]
const GLOBAL: u32 = 1 << 31;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reach {
    Local,
    /// Visible to other objects, but not outside the linked file.
    Hidden,
    Global,
    /// Visible outside, but calls from inside always reach this one.
    Protected,
    /// Hidden, and one of several equal copies.
    WeakHidden,
    /// One of several equal copies; if it is defined nowhere, its address is 0.
    Weak,
    WeakProtected,
}

pub struct Section(u32);

/// Where a variable goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    ReadOnly,
    /// Constant after the dynamic linker has filled in addresses.
    ReadOnlyAfterLoad,
    Writable,
    Zero,
    ThreadLocal,
    ThreadLocalZero,
}

#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub at: u32,
    pub file: u32,
    pub line: u32,
    pub column: u32,
}

/// A finished function.
#[derive(Clone, Copy, Debug)]
pub struct Function<'a> {
    pub sym: Sym,
    /// The symbol's name; the section is named after it.
    pub name: &'a str,
    /// From `Object::routine`. None: the debugger knows only its symbol.
    pub routine: Option<u32>,
    pub code: &'a [u8],
    pub align: u32,
    pub rels: &'a [Rel],
    /// Every call in order, also those without a landing pad, if any call has one.
    pub calls: &'a [Call],
    pub frame: &'a [(u32, Change)],
    pub lines: &'a [Line],
    /// Blocks and inlined calls, each before those inside it.
    pub blocks: &'a [Block],
    /// In the order of their blocks, those of the function itself first.
    pub variables: &'a [Variable],
    /// Start and end of the pieces of `blocks`, from the start of the function.
    pub pieces: &'a [(u32, u32)],
    /// The expressions of `variables`.
    pub places: &'a [u8],
}

/// The code of a block with variables of its own, or of an inlined call.
#[derive(Clone, Debug, Default)]
pub struct Block {
    /// The function that was inlined, from `Object::routine`.
    pub routine: Option<u32>,
    /// 0: directly in the function.
    pub depth: u32,
    /// The call, if it is one: file, line, column.
    pub call: (u32, u32, u32),
    /// A range of `Function::pieces`.
    pub ranges: (u32, u32),
}

#[cfg(not(target_os = "windows"))]
#[derive(Clone, Copy, Default)]
struct Head {
    name: u32,
    kind: u32,
    flags: u64,
    at: u64,
    size: u64,
    link: u32,
    info: u32,
    align: u64,
    entry: u64,
}

#[cfg(not(target_os = "windows"))]
pub struct Object {
    out: Vec<u8>,
    heads: Vec<Head>,
    names: Vec<u8>,
    locals: Vec<u8>,
    globals: Vec<u8>,
    unwind: unwind::Tables,
    debug: Option<debug::Tables>,
    personality: Option<Sym>,
    known_personality: Option<Sym>,
    keeps: bool,
    /// Symbols in sections whose number does not fit a symbol's 16 bits.
    far: Vec<(Sym, u32)>,
}

#[cfg(not(target_os = "windows"))]
const ALLOC: u64 = 2;
#[cfg(not(target_os = "windows"))]
const WRITE: u64 = 1;
#[cfg(not(target_os = "windows"))]
const EXEC: u64 = 4;
#[cfg(not(target_os = "windows"))]
const TLS: u64 = 0x400;
#[cfg(not(target_os = "windows"))]
const GROUP: u64 = 0x200;
#[cfg(not(target_os = "windows"))]
const LINK_ORDER: u64 = 0x80;
#[cfg(not(target_os = "windows"))]
const RETAIN: u64 = 0x20_0000;
#[cfg(not(target_os = "windows"))]
const PROGBITS: u32 = 1;
#[cfg(not(target_os = "windows"))]
const NOBITS: u32 = 8;
#[cfg(not(target_os = "windows"))]
const RELA: u32 = 4;
#[cfg(not(target_os = "windows"))]
const TO_SYMTAB: u32 = u32::MAX;
/// Section numbers from here on stand elsewhere, and a field that is too small for them says so.
#[cfg(not(target_os = "windows"))]
const FIRST_FAR: u32 = 0xff00;
#[cfg(not(target_os = "windows"))]
const ELSEWHERE: u16 = 0xffff;

#[cfg(not(target_os = "windows"))]
impl Object {
    /// `debug`: DWARF's version (4 or 5), producer, name of the main source file, directory; none for no debug info.
    pub fn new(debug: Option<(u8, [&str; 3])>) -> Object {
        let mut o = Object {
            out: vec![0; 64],
            heads: vec![Head::default()],
            names: vec![0],
            locals: vec![0; 24],
            globals: Vec::new(),
            unwind: Default::default(),
            debug: debug.map(|(v, [p, n, d])| debug::Tables::new(v, p, n, d)),
            personality: None,
            known_personality: None,
            keeps: false,
            far: Vec::new(),
        };
        o.out.reserve(1 << 20);
        o
    }

    fn name(&mut self, s: &[&str]) -> u32 {
        let at = self.names.len() as u32;
        s.iter().for_each(|s| self.names.extend_from_slice(s.as_bytes()));
        self.names.push(0);
        at
    }
    fn add_symbol(&mut self, name: u32, local: bool, info: u8, other: u8) -> Sym {
        let t = if local { &mut self.locals } else { &mut self.globals };
        let n = t.len() as u32 / 24;
        let mut entry = [0; 24];
        entry[..4].copy_from_slice(&name.to_le_bytes());
        entry[4] = info;
        entry[5] = other;
        t.extend_from_slice(&entry);
        Sym(if local { n } else { n | GLOBAL })
    }
    /// A name that is defined elsewhere, or later here.
    pub fn symbol(&mut self, name: &str, reach: Reach) -> Sym {
        let n = self.name(&[name]);
        self.reach(n, reach)
    }
    /// GNU ld wants the type of a thread-local variable at every name of it, also where another file defines it.
    pub fn thread_symbol(&mut self, name: &str, reach: Reach) -> Sym {
        let s = self.symbol(name, reach);
        self.define(s, 6, 0, 0);
        s
    }
    fn reach(&mut self, n: u32, reach: Reach) -> Sym {
        match reach {
            Reach::Local => self.add_symbol(n, true, 0, 0),
            Reach::Hidden => self.add_symbol(n, false, 0x10, 2),
            Reach::Global => self.add_symbol(n, false, 0x10, 0),
            Reach::Protected => self.add_symbol(n, false, 0x10, 3),
            Reach::WeakHidden => self.add_symbol(n, false, 0x20, 2),
            Reach::Weak => self.add_symbol(n, false, 0x20, 0),
            Reach::WeakProtected => self.add_symbol(n, false, 0x20, 3),
        }
    }
    fn define(&mut self, s: Sym, kind: u8, section: u32, size: u64) {
        let t = if s.0 & GLOBAL == 0 { &mut self.locals } else { &mut self.globals };
        let e = &mut t[(s.0 & !GLOBAL) as usize * 24..][..24];
        e[4] = e[4] & 0xf0 | kind;
        e[6..8].copy_from_slice(&(if section < FIRST_FAR { section as u16 } else { ELSEWHERE }).to_le_bytes());
        e[16..24].copy_from_slice(&size.to_le_bytes());
        if section >= FIRST_FAR {
            self.far.push((s, section));
        }
    }
    fn section_symbol(&mut self, section: u32) -> Sym {
        let s = self.add_symbol(0, true, 3, 0);
        self.define(s, 3, section, 0);
        s
    }

    /// Adds a section with its relocations, which stand right behind it. `name` is that of the relocations, ".rela" and then its own.
    fn section(&mut self, name: u32, kind: u32, flags: u64, align: u64, data: &[u8], rels: &[Rel]) -> u32 {
        self.section_of(name, kind, flags, align, &[data], rels.iter().copied())
    }
    /// Adds several slices as one section and writes the relocations as they arrive.
    fn section_of(&mut self, name: u32, kind: u32, flags: u64, align: u64, data: &[&[u8]], rels: impl Iterator<Item = Rel>) -> u32 {
        self.out.resize(self.out.len().next_multiple_of(align.max(1) as usize), 0);
        let at = self.out.len() as u64;
        data.iter().for_each(|d| self.out.extend_from_slice(d));
        let size = self.out.len() as u64 - at;
        let n = self.heads.len() as u32;
        self.heads.push(Head { name: name + 5, kind, flags, at, size, align, ..Head::default() });
        let end = self.out.len();
        self.out.resize(end.next_multiple_of(8), 0);
        let at = self.out.len() as u64;
        let mut syms = 0;
        self.out.extend(rels.flat_map(|r| {
            syms |= r.sym.0;
            r.bytes()
        }));
        if self.out.len() as u64 == at {
            self.out.truncate(end);
        } else {
            // Local symbols already have their final numbers. Only mark sections that need renumbering.
            let link = if syms & GLOBAL != 0 { TO_SYMTAB } else { 0 };
            // INFO_LINK, and in the same group as the section.
            self.heads.push(Head { name, kind: RELA, flags: 0x40 | flags & GROUP, at, size: self.out.len() as u64 - at, link, info: n, align: 8, entry: 24 });
        }
        n
    }

    pub fn function(&mut self, f: &Function) {
        self.function_in(f, None)
    }
    pub fn function_in(&mut self, f: &Function, section: Option<&str>) {
        let (name, symbol) = if let Some(section) = section {
            (self.name(&[".rela", section]), self.name(&[f.name]))
        } else {
            let name = self.name(&[".rela.text.", f.name]);
            (name, name + 11)
        };
        self.share_name(f.sym, symbol);
        let text = self.section(name, PROGBITS, ALLOC | EXEC, f.align as u64, f.code, f.rels);
        self.define(f.sym, 2, text, f.code.len() as u64);
        let start = self.section_symbol(text);
        let table = f.calls.iter().any(|c| c.pad != Pad::None).then(|| {
            let mut t = std::mem::take(&mut self.unwind.scratch);
            unwind::exceptions(f.calls, &mut t);
            let name = *self.unwind.table_name.get_or_insert_with(|| {
                let at = self.names.len() as u32;
                self.names.extend_from_slice(b".rela.gcc_except_table\0");
                at
            });
            let n = self.section(name, PROGBITS, ALLOC | LINK_ORDER, 4, &t, &[]);
            self.heads[n as usize].link = text;
            self.unwind.scratch = t;
            self.section_symbol(n)
        });
        if table.is_some() && self.personality.is_none() {
            self.personality = Some(self.personality_word());
        }
        self.unwind.function(start, f, table, self.personality);
        if let Some(d) = &mut self.debug {
            d.function(start, f);
        }
    }
    /// One more name for a function that is here already.
    pub fn another_name(&mut self, name: &str, reach: Reach, of: Sym) {
        let s = self.symbol(name, reach);
        let from = if of.0 & GLOBAL == 0 { &self.locals } else { &self.globals };
        let e = &from[(of.0 & !GLOBAL) as usize * 24..][..24];
        let (section, size) = (u16::from_le_bytes([e[6], e[7]]), u64::from_le_bytes(e[16..24].try_into().unwrap()));
        let section = if section == ELSEWHERE { self.far.iter().find(|f| f.0.0 == of.0).unwrap().1 } else { section as u32 };
        self.define(s, 2, section, size);
    }
    /// A symbol made with `function_symbol` has no name of its own yet: it takes the end of its section's name.
    fn share_name(&mut self, s: Sym, name: u32) {
        let t = if s.0 & GLOBAL == 0 { &mut self.locals } else { &mut self.globals };
        let e = &mut t[(s.0 & !GLOBAL) as usize * 24..][..4];
        if *e == [0; 4] {
            e.copy_from_slice(&name.to_le_bytes());
        }
    }
    /// A function that `function` will define in this object. Its name is stored once, with the section.
    pub fn function_symbol(&mut self, reach: Reach) -> Sym {
        self.reach(0, reach)
    }

    /// The word through which the unwind tables reach `rust_eh_personality`, once per linked file.
    fn personality_word(&mut self) -> Sym {
        let target = self.known_personality.unwrap_or_else(|| self.symbol("rust_eh_personality", Reach::Global));
        let name = self.name(&[".rela.data.rel.local.DW.ref.rust_eh_personality"]);
        let word = self.reach(name + 21, Reach::WeakHidden);
        let group = self.name(&[".group"]);
        let n = self.heads.len() as u32;
        self.out.resize(self.out.len().next_multiple_of(4), 0);
        let at = self.out.len() as u64;
        [1, n + 1, n + 2].iter().for_each(|v| self.out.extend_from_slice(&u32::to_le_bytes(*v)));
        self.heads.push(Head { name: group, kind: 17, at, size: 12, link: TO_SYMTAB, info: word.0, align: 4, entry: 4, ..Head::default() });
        let s = self.section(name, PROGBITS, ALLOC | WRITE | GROUP, 8, &[0; 8], &[Rel { at: 0, kind: Kind::Abs64, sym: target, add: 0 }]);
        self.define(word, 1, s, 8);
        word
    }

    /// Number of a source file for `Line`; 0 is the main one.
    pub fn file(&mut self, path: &str) -> u32 {
        self.debug.as_mut().map_or(0, |d| d.file(path))
    }

    /// Send type and variable information to a separate DWARF object.
    #[cfg(target_os = "linux")]
    pub fn split(&mut self, output: std::sync::Arc<Split>) {
        self.debug.as_mut().unwrap().split(output);
    }
    /// The number of a function for `Function` and `Block`. Only with debug info.
    pub fn routine(&mut self, r: &std::sync::Arc<Routine>) -> u32 {
        self.debug.as_mut().map_or(0, |d| d.routine(r))
    }
    /// A static variable for the debugger.
    pub fn global(&mut self, g: Global, sym: Sym) {
        if let Some(d) = &mut self.debug {
            d.global(g, sym);
        }
    }
    /// What gdb runs when it loads the file: `.debug_gdb_scripts`.
    pub fn scripts(&mut self, bytes: &[u8]) {
        let n = self.name(&[".rela.debug_gdb_scripts"]);
        let n = self.section(n, PROGBITS, ALLOC, 1, bytes, &[]);
        self.keep(Section(n));
    }
    /// A variable or constant. For the zero places only the length of `bytes` counts.
    pub fn data(&mut self, sym: Sym, own: &str, place: Place, align: u32, bytes: &[u8], rels: &[Rel]) -> Section {
        let (prefix, flags) = match place {
            Place::ReadOnly => (".rela.rodata.", ALLOC),
            Place::ReadOnlyAfterLoad => (".rela.data.rel.ro.", ALLOC | WRITE),
            Place::Writable => (".rela.data.", ALLOC | WRITE),
            Place::Zero => (".rela.bss.", ALLOC | WRITE),
            Place::ThreadLocal => (".rela.tdata.", ALLOC | WRITE | TLS),
            Place::ThreadLocalZero => (".rela.tbss.", ALLOC | WRITE | TLS),
        };
        let name = self.name(&[prefix, own]);
        self.share_name(sym, name + prefix.len() as u32);
        let zero = matches!(place, Place::Zero | Place::ThreadLocalZero);
        let n = self.section(name, if zero { NOBITS } else { PROGBITS }, flags, align as u64, if zero { &[] } else { bytes }, rels);
        self.heads[n as usize].size = bytes.len() as u64;
        self.define(sym, if flags & TLS != 0 { 6 } else { 1 }, n, bytes.len() as u64);
        if sym.0 & GLOBAL == 0 && own.starts_with(".L") && flags & TLS == 0 {
            // A private name: the symbol is only the section's.
            let e = &mut self.locals[sym.0 as usize * 24..][..24];
            e[..5].copy_from_slice(&[0, 0, 0, 0, 3]);
            e[16..].fill(0);
        }
        Section(n)
    }

    /// A variable in a section that the source names. `writable` is also needed if the bytes contain addresses.
    pub fn data_in(&mut self, sym: Sym, name: &str, section: &str, writable: bool, align: u32, bytes: &[u8], rels: &[Rel]) -> Section {
        let kind = match section {
            s if s.starts_with(".init_array") => 14,
            s if s.starts_with(".fini_array") => 15,
            s if s.starts_with(".preinit_array") => 16,
            s if s.starts_with(".note") => 7,
            _ => PROGBITS,
        };
        let own = self.name(&[name]);
        self.share_name(sym, own);
        let n = self.name(&[".rela", section]);
        let n = self.section(n, kind, if writable { ALLOC | WRITE } else { ALLOC }, align as u64, bytes, rels);
        self.define(sym, 1, n, bytes.len() as u64);
        Section(n)
    }
    /// Keep compiler data in an rlib and tell the final linker to discard it.
    #[cfg(target_os = "linux")]
    pub fn excluded(&mut self, section: &str, bytes: &[u8]) {
        const SHF_EXCLUDE: u64 = 0x8000_0000;
        let name = self.name(&[".rela", section]);
        self.section(name, PROGBITS, SHF_EXCLUDE, 1, bytes, &[]);
    }
    /// Profile counters are writable. Source maps only need to exist in the file.
    #[cfg(target_os = "linux")]
    pub fn coverage(&mut self, sym: Sym, name: &str, section: &str, bytes: &[u8], rels: &mut [Rel]) -> Result<Section, String> {
        let (writable, align) = match section {
            "__llvm_prf_cnts" => (true, 8),
            "__llvm_prf_data" => {
                // Each address is relative to the start of its profile record.
                for r in rels.iter_mut() {
                    r.kind = Kind::Pc64;
                }
                (true, 8)
            }
            "__llvm_prf_names" => (false, 1),
            "__llvm_covmap" | "__llvm_covfun" => (false, 8),
            _ => return Err(format!("unknown profile section {section}")),
        };
        let s = self.data_in(sym, name, section, writable, align, bytes, rels);
        if matches!(section, "__llvm_covmap" | "__llvm_covfun") {
            self.heads[s.0 as usize].flags &= !ALLOC;
        }
        Ok(s)
    }
    /// The linker must not drop it even if nobody refers to it.
    pub fn keep(&mut self, s: Section) {
        self.heads[s.0 as usize].flags |= RETAIN;
        self.keeps = true;
    }
    /// The unwinder's function, if this object itself defines it.
    pub fn personality(&mut self, sym: Sym) {
        self.known_personality = Some(sym);
    }

    /// `types` and `spaces` are what the numbers in the debug info refer to.
    pub fn finish(mut self, types: &[(u32, std::sync::Arc<Type>)], spaces: &[(u32, std::sync::Arc<Space>)]) -> Vec<u8> {
        let u = std::mem::take(&mut self.unwind);
        if !u.frames.is_empty() {
            let n = self.name(&[".rela.eh_frame"]);
            self.section(n, PROGBITS, ALLOC, 8, &u.frames, &u.rels);
        }
        if let Some(d) = self.debug.take() {
            d.finish(&mut self, types, spaces);
        }
        let n = self.name(&[".note.GNU-stack"]);
        self.heads.push(Head { name: n, kind: PROGBITS, at: self.out.len() as u64, align: 1, ..Head::default() });
        let symtab = self.heads.len() as u32;
        let locals = self.locals.len() as u32 / 24;
        let number = |s: u32| if s & GLOBAL != 0 { (s & !GLOBAL) + locals } else { s };
        for h in &mut self.heads {
            if h.kind == RELA {
                if std::mem::replace(&mut h.link, symtab) != TO_SYMTAB {
                    continue;
                }
                for e in self.out[h.at as usize..][..h.size as usize].chunks_exact_mut(24) {
                    let s = number(u32::from_le_bytes(e[12..16].try_into().unwrap()));
                    e[12..16].copy_from_slice(&s.to_le_bytes());
                }
            } else if h.link == TO_SYMTAB {
                h.link = symtab;
                h.info = number(h.info);
            }
        }
        let (n, m) = (self.name(&[".symtab"]), self.name(&[".strtab"]));
        let far_name = if self.far.is_empty() { 0 } else { self.name(&[".symtab_shndx"]) };
        self.out.resize(self.out.len().next_multiple_of(8), 0);
        let at = self.out.len() as u64;
        self.out.extend_from_slice(&self.locals);
        self.out.extend_from_slice(&self.globals);
        let size = self.out.len() as u64 - at;
        self.heads.push(Head { name: n, kind: 2, at, size, link: symtab + 1, info: locals, align: 8, entry: 24, ..Head::default() });
        self.heads.push(Head { name: m, kind: 3, at: self.out.len() as u64, size: self.names.len() as u64, align: 1, ..Head::default() });
        self.out.extend_from_slice(&self.names);
        if !self.far.is_empty() {
            let mut all = vec![0u32; size as usize / 24];
            self.far.iter().for_each(|&(s, section)| all[number(s.0) as usize] = section);
            self.out.resize(self.out.len().next_multiple_of(4), 0);
            self.heads.push(Head { name: far_name, kind: 18, at: self.out.len() as u64, size: all.len() as u64 * 4, link: symtab, align: 4, entry: 4, ..Head::default() });
            all.iter().for_each(|n| self.out.extend_from_slice(&n.to_le_bytes()));
        }
        self.out.resize(self.out.len().next_multiple_of(8), 0);
        let count = self.heads.len() as u32;
        if count >= FIRST_FAR {
            (self.heads[0].size, self.heads[0].link) = (count as u64, symtab + 1);
        }
        let table = self.out.len() as u64;
        for h in &self.heads {
            let mut e = [0u8; 64];
            e[0..4].copy_from_slice(&h.name.to_le_bytes());
            e[4..8].copy_from_slice(&h.kind.to_le_bytes());
            e[8..16].copy_from_slice(&h.flags.to_le_bytes());
            e[24..32].copy_from_slice(&h.at.to_le_bytes());
            e[32..40].copy_from_slice(&h.size.to_le_bytes());
            e[40..44].copy_from_slice(&h.link.to_le_bytes());
            e[44..48].copy_from_slice(&h.info.to_le_bytes());
            e[48..56].copy_from_slice(&h.align.to_le_bytes());
            e[56..64].copy_from_slice(&h.entry.to_le_bytes());
            self.out.extend_from_slice(&e);
        }
        let h = &mut self.out[..64];
        h[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        // That flag is GNU's.
        h[7] = if self.keeps { 3 } else { 0 };
        h[16..24].copy_from_slice(&[1, 0, 62, 0, 1, 0, 0, 0]);
        h[40..48].copy_from_slice(&table.to_le_bytes());
        h[52] = 64;
        h[58] = 64;
        let (count, names) = if count < FIRST_FAR { (count as u16, symtab as u16 + 1) } else { (0, ELSEWHERE) };
        h[60..62].copy_from_slice(&count.to_le_bytes());
        h[62..64].copy_from_slice(&names.to_le_bytes());
        self.out
    }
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
