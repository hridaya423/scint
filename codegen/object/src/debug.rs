//! DWARF 4 or 5: one unit with a line table; the tree of namespaces, types and declarations; then an entry for each
//! function with its blocks, inlined calls and variables. The functions refer to their declaration in the tree, which gdb needs before them.
use crate::*;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;

#[path = "dwo.rs"]
mod split;
pub use split::Split;

/// Where `Tables` writes its sections and relocations.
pub(crate) trait Sink {
    fn section(&mut self, name: &'static str, data: &[u8], rels: &[Rel]) -> Sym;

    fn parts(&mut self, name: &'static str, data: &[&[u8]], rels: impl Iterator<Item = Rel>) -> Sym {
        self.section(name, &data.concat(), &rels.collect::<Vec<_>>())
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) struct ElfSink<'a>(pub(crate) &'a mut Object);
#[cfg(not(target_os = "windows"))]
impl Sink for ElfSink<'_> {
    fn section(&mut self, name: &'static str, data: &[u8], rels: &[Rel]) -> Sym {
        self.parts(name, &[data], rels.iter().copied())
    }
    fn parts(&mut self, name: &'static str, data: &[&[u8]], rels: impl Iterator<Item = Rel>) -> Sym {
        let n = self.0.name(&[".rela", name]);
        let s = self.0.section_of(n, PROGBITS, if name == ".debug_str" { 0x30 } else { 0 }, 1, data, rels);
        if name == ".debug_str" {
            self.0.heads[s as usize].entry = 1;
        }
        self.0.section_symbol(s)
    }
}

/// Names come from the compiler, not from outside, so a fast hash is enough: multiply and rotate, eight bytes at a time.
#[derive(Default)]
pub(crate) struct Quick(u64);
impl Hasher for Quick {
    fn write(&mut self, b: &[u8]) {
        let mut take = |n: u64| self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut words = b.chunks_exact(8);
        words.by_ref().for_each(|w| take(u64::from_le_bytes(w.try_into().unwrap())));
        let rest = words.remainder();
        let last = match b.last_chunk::<8>() {
            _ if rest.is_empty() => 0,
            Some(word) => u64::from_le_bytes(*word) >> (8 * (8 - rest.len())),
            None => rest.iter().rev().fold(0, |n, &x| n << 8 | u64::from(x)),
        };
        take(last ^ (b.len() as u64) << 56);
    }
    fn write_usize(&mut self, n: usize) {
        self.0 = (n as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    fn finish(&self) -> u64 {
        // The table wants good bits at both ends.
        self.0 ^ self.0 >> 32
    }
}
pub(crate) type QuickMap<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<Quick>>;
type HashMap<K, V> = QuickMap<K, V>;

/// A name for the debugger, stored once per thread and kept until the program ends. Equal names of one thread have equal numbers.
#[derive(Clone, Copy, Debug)]
pub struct Name {
    id: u32,
    pub text: &'static str,
}
#[derive(Default)]
struct Names {
    of: HashMap<&'static str, u32>,
    /// What is left of the last piece of memory.
    free: &'static mut [u8],
}
thread_local! {
    static NAMES: std::cell::RefCell<Names> = std::cell::RefCell::default();
}
impl Names {
    fn keep(&mut self, s: &str) -> &'static str {
        if self.free.len() < s.len() {
            self.free = Vec::leak(vec![0; s.len().max(1 << 16)]);
        }
        let (now, free) = std::mem::take(&mut self.free).split_at_mut(s.len());
        self.free = free;
        now.copy_from_slice(s.as_bytes());
        // SAFETY: a copy of text.
        unsafe { std::str::from_utf8_unchecked(now) }
    }
}
/// A copy that lives until the program ends, for text that does not occur twice.
pub fn keep(s: &str) -> &'static str {
    NAMES.with_borrow_mut(|n| n.keep(s))
}
impl From<&str> for Name {
    fn from(s: &str) -> Name {
        NAMES.with_borrow_mut(|n| {
            if let Some((&text, &id)) = n.of.get_key_value(s) {
                return Name { id, text };
            }
            if n.of.is_empty() {
                n.of.reserve(4096);
            }
            let (text, id) = (n.keep(s), n.of.len() as u32);
            n.of.insert(text, id);
            Name { id, text }
        })
    }
}
/// What an entry stands in.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub enum Within {
    #[default]
    Unit,
    Space(u32),
    Type(u32),
}
#[derive(Clone, Debug)]
pub struct Space {
    pub name: Name,
    pub within: Within,
}
/// Types refer to each other by the numbers in the list that `Object::finish` gets.
#[derive(Clone, Debug)]
pub struct Type {
    pub name: Name,
    pub within: Within,
    pub kind: TypeKind,
}
#[derive(Clone, Debug)]
pub enum TypeKind {
    /// With one of DWARF's `DW_ATE` numbers.
    Base { encoding: u8, size: u8 },
    Pointer(u32),
    Routine { result: Option<u32>, arguments: Vec<u32> },
    Array { of: u32, count: Option<u64> },
    Fields { union: bool, size: u64, members: Vec<Member>, params: Vec<(Name, u32)>, variants: Option<Variants> },
    /// Names with values, which are cut to the size and, if signed, extended.
    Enumeration { of: u32, size: u64, signed: bool, names: Vec<(Name, u128)> },
    /// The methods of a trait object, and the type behind it, which debuggers find through this.
    Table { of: u32, size: u64, members: Vec<Member> },
}
#[derive(Clone, Debug)]
pub struct Member {
    pub name: Name,
    pub ty: u32,
    pub at: u64,
}
#[derive(Clone, Debug)]
pub struct Variants {
    pub tag: Option<Member>,
    pub signed: bool,
    /// Name, value of the tag (none: every other one), type with the fields.
    pub all: Vec<(Name, Option<u128>, u32)>,
}
impl Type {
    /// The types that its description names, in a fixed order.
    pub fn refers(&self, mut f: impl FnMut(u32)) {
        if let Within::Type(n) = self.within {
            f(n);
        }
        match &self.kind {
            TypeKind::Base { .. } => {}
            TypeKind::Pointer(n) | TypeKind::Array { of: n, .. } | TypeKind::Enumeration { of: n, .. } => f(*n),
            TypeKind::Routine { result, arguments } => result.iter().chain(arguments).for_each(|n| f(*n)),
            TypeKind::Fields { members, params, variants, .. } => {
                members.iter().map(|m| m.ty).chain(params.iter().map(|p| p.1)).for_each(&mut f);
                variants.iter().for_each(|v| v.tag.iter().map(|m| m.ty).chain(v.all.iter().map(|a| a.2)).for_each(&mut f));
            }
            TypeKind::Table { of, members, .. } => std::iter::once(*of).chain(members.iter().map(|m| m.ty)).for_each(f),
        }
    }
    /// Gives each of these types another number, in the same order.
    pub fn renumber(&mut self, mut f: impl FnMut(u32) -> u32) {
        let mut f = |n: &mut u32| *n = f(*n);
        if let Within::Type(n) = &mut self.within {
            f(n);
        }
        match &mut self.kind {
            TypeKind::Base { .. } => {}
            TypeKind::Pointer(n) | TypeKind::Array { of: n, .. } | TypeKind::Enumeration { of: n, .. } => f(n),
            TypeKind::Routine { result, arguments } => result.iter_mut().chain(arguments).for_each(f),
            TypeKind::Fields { members, params, variants, .. } => {
                members.iter_mut().map(|m| &mut m.ty).chain(params.iter_mut().map(|p| &mut p.1)).for_each(&mut f);
                variants.iter_mut().for_each(|v| v.tag.iter_mut().map(|m| &mut m.ty).chain(v.all.iter_mut().map(|a| &mut a.2)).for_each(&mut f));
            }
            TypeKind::Table { of, members, .. } => std::iter::once(of).chain(members.iter_mut().map(|m| &mut m.ty)).for_each(f),
        }
    }
}
/// A function as the source declares it.
#[derive(Clone, Debug)]
pub struct Routine {
    /// The symbol's name, and the one in the source.
    pub name: &'static str,
    pub short: Name,
    pub file: Arc<str>,
    /// 0: with line tables only, a function has nothing but its short name.
    pub line: u32,
    pub within: Within,
    pub result: Option<u32>,
    pub params: Vec<(Name, u32)>,
    /// The program's `main`, where backtraces end.
    pub main: bool,
    /// Whether other crates may name it.
    pub external: bool,
}
/// A static variable, or the table of a trait object, which has only a short name and a type.
#[derive(Clone, Debug)]
pub struct Global {
    pub name: &'static str,
    pub short: Name,
    pub file: Arc<str>,
    pub line: u32,
    pub within: Within,
    pub ty: u32,
    pub thread: bool,
    pub external: bool,
}
/// A parameter or local variable.
#[derive(Clone, Debug)]
pub struct Variable {
    pub name: Name,
    pub ty: u32,
    pub argument: bool,
    pub file: u32,
    pub line: u32,
    /// DWARF's expression for its address, a range of `Function::places`. Empty: nobody knows.
    pub place: (u32, u32),
    /// The PC range relative to the start of the function where `place` is valid.
    pub range: Option<(u32, u32)>,
    /// The block that it stands in, or `u32::MAX` for the function itself.
    pub block: u32,
}

#[derive(Clone, Copy)]
enum Entry {
    Space(u32),
    Type(u32),
    Routine(u32),
    Global(u32),
    /// The function as something that is inlined.
    Inline(u32),
}

pub struct Tables {
    version: u8,
    split: Option<Box<split::State>>,
    line: Vec<u8>,
    line_rels: Vec<Rel>,
    info: Vec<u8>,
    info_rels: Vec<Rel>,
    ranges: Vec<u8>,
    range_rels: Vec<Rel>,
    index: Vec<u8>,
    index_rels: Vec<Rel>,
    strings: Vec<u8>,
    /// By a name's number: 1 more than its place in `strings`.
    string_of: Vec<u32>,
    head: [u32; 3],
    files: Vec<String>,
    /// Most recent file number by path length. The compilation directory occupies files[0].
    recent: [u32; 128],
    file_of: HashMap<String, u32>,
    /// Places in `info` that point into `.debug_str`.
    string_at: Vec<(u32, u32)>,
    routines: Vec<(Arc<Routine>, u32)>,
    /// By address, which `routines` keeps alive; then whether it is inlined somewhere.
    routine_of: HashMap<usize, u32>,
    inlined: Vec<bool>,
    globals: Vec<(Global, u32, Sym)>,
    /// Places in `info` that point to another entry of the unit.
    entry_at: Vec<(u32, Entry)>,
    /// Lists of the pieces of blocks and inlined calls, and the places in `info` that point into them.
    pieces: Vec<u8>,
    piece_rels: Vec<Rel>,
    pieces_at: Vec<(u32, u32)>,
    locations: Vec<u8>,
    location_rels: Vec<Rel>,
    locations_at: Vec<(u32, u32)>,
}

/// Up to this length a name stands in its entry: 4 bytes of a reference, its relocation of 24 in the object and the linker's search
/// for equal strings cost more.
const INLINE: usize = 7;
const BASE: i64 = -5;
const RANGE: i64 = 14;
const FIRST_SPECIAL: i64 = 13;

/// What stands in the unit, in each namespace and in each type: lists through `next`, by the numbers of the entries.
struct Inside<'a> {
    unit: List,
    spaces: Vec<List>,
    types: Vec<List>,
    /// Entries, each with the number of the next one in its list. Entry 0 is none.
    all: Vec<(Entry, u32)>,
    described: &'a [(u32, Arc<Type>)],
    named: &'a [(u32, Arc<Space>)],
}
/// The first and the last entry.
type List = [u32; 2];
impl Inside<'_> {
    fn put(&mut self, w: Within, e: Entry) {
        let l = match w {
            Within::Unit => &mut self.unit,
            Within::Space(n) => &mut self.spaces[n as usize],
            Within::Type(n) => &mut self.types[n as usize],
        };
        let n = self.all.len() as u32;
        self.all.push((e, 0));
        if l[0] == 0 { l[0] = n } else { self.all[l[1] as usize].1 = n }
        l[1] = n;
    }
}
/// Where each entry begins, and the places in `info` that name the entry right behind them.
struct Places {
    types: Vec<u32>,
    routines: Vec<u32>,
    inlines: Vec<u32>,
}

impl Tables {
    pub fn new(version: u8, producer: &str, name: &str, directory: &str) -> Tables {
        let mut t = Tables {
            version,
            split: None,
            line: Vec::new(), line_rels: Vec::new(), info: Vec::new(), info_rels: Vec::new(), ranges: Vec::new(), range_rels: Vec::new(),
            index: Vec::new(), index_rels: Vec::new(), strings: Vec::new(), string_of: Vec::new(), head: [0; 3], files: Vec::new(), recent: [0; 128], file_of: HashMap::default(),
            string_at: Vec::new(), routines: Vec::new(), routine_of: HashMap::default(), inlined: Vec::new(), globals: Vec::new(),
            entry_at: Vec::new(), pieces: Vec::new(), piece_rels: Vec::new(), pieces_at: Vec::new(),
            locations: Vec::new(), location_rels: Vec::new(), locations_at: Vec::new(),
        };
        t.head = [producer, name, directory].map(|s| t.string(s));
        t.files.push(directory.into());
        t.file(name);
        t
    }
    #[cfg(target_os = "linux")]
    pub fn split(&mut self, output: Arc<Split>) {
        let at = self.string(&output.name);
        let mut state = Box::new(split::State::new(output, self.head, self.version));
        state.string(at);
        self.split = Some(state);
    }
    /// A string that does not occur twice.
    fn string(&mut self, s: &str) -> u32 {
        let at = self.strings.len() as u32;
        self.strings.extend_from_slice(s.as_bytes());
        self.strings.push(0);
        if let Some(split) = &mut self.split { split.string(at) } else { at }
    }
    /// Number of a source file; 0 is the main one.
    pub fn file(&mut self, path: &str) -> u32 {
        let slot = path.len() % self.recent.len();
        let last = &mut self.recent[slot];
        if self.files.get(*last as usize + 1).is_some_and(|s| s == path) {
            return *last;
        }
        if let Some(&n) = self.file_of.get(path) {
            *last = n;
            return n;
        }
        let n = self.file_of.len() as u32;
        self.file_of.insert(path.into(), n);
        self.files.push(path.into());
        *last = n;
        n
    }

    fn long_name(&mut self, s: &str) {
        let n = self.string(s);
        self.string_ref(n);
    }
    fn string_ref(&mut self, n: u32) {
        if self.split.is_some() {
            return self.number(n as u64);
        }
        self.string_at.push((self.info.len() as u32, n));
        self.info.extend_from_slice(&[0; 4]);
    }
    /// Begins an entry that has a name: `code` if it stands in `.debug_str`, or `short` if it is so short that it stands in the entry itself.
    fn named(&mut self, code: u8, short: u8, n: Name) {
        if n.text.len() > INLINE {
            self.info.push(code);
            return self.name(n);
        }
        self.info.extend([short].into_iter().chain(n.text.bytes()).chain([0]));
    }
    fn name(&mut self, n: Name) {
        let k = n.id as usize;
        if k >= self.string_of.len() {
            self.string_of.resize((k + 1).next_power_of_two(), 0);
        }
        if self.string_of[k] == 0 {
            self.string_of[k] = self.string(n.text) + 1;
        }
        self.string_ref(self.string_of[k] - 1);
    }
    fn number(&mut self, n: u64) {
        uleb(&mut self.info, n);
    }
    fn refer(&mut self, to: Entry) {
        self.entry_at.push((self.info.len() as u32, to));
        self.info.extend_from_slice(&[0; 4]);
    }
    fn address(&mut self, sym: Sym, add: u32) {
        if let Some(split) = &mut self.split {
            let idx = split.address(sym, add, Kind::Abs64);
            return self.number(idx);
        }
        self.info_rels.push(Rel { at: self.info.len() as u32, kind: Kind::Abs64, sym, add: add as i64 });
        self.info.extend_from_slice(&[0; 8]);
    }

    pub fn routine(&mut self, r: &Arc<Routine>) -> u32 {
        if let Some(&n) = self.routine_of.get(&(Arc::as_ptr(r) as usize)) {
            return n;
        }
        let n = self.routines.len() as u32;
        self.routine_of.insert(Arc::as_ptr(r) as usize, n);
        let file = self.file(&r.file);
        self.routines.push((r.clone(), file));
        self.inlined.push(false);
        n
    }
    pub fn global(&mut self, g: Global, sym: Sym) {
        let file = if g.name.is_empty() { 0 } else { self.file(&g.file) };
        self.globals.push((g, file, sym));
    }

    /// Start and length, or a list of pieces.
    fn extent(&mut self, start: Sym, ranges: &[(u32, u32)]) {
        if let &[(a, b)] = ranges {
            self.address(start, a);
            self.info.extend_from_slice(&(b - a).to_le_bytes());
            return;
        }
        if let Some(split) = &mut self.split && self.version >= 5 {
            let idx = split.ranges(start, ranges);
            return self.number(idx);
        }
        self.pieces_at.push((self.info.len() as u32, self.pieces.len() as u32));
        self.info.extend_from_slice(&[0; 4]);
        if self.version < 5 {
            list4(&mut self.pieces, &mut self.piece_rels, start, ranges);
            self.pieces.extend_from_slice(&[0; 16]);
            return;
        }
        self.pieces.push(5);
        self.piece_rels.push(Rel { at: self.pieces.len() as u32, kind: Kind::Abs64, sym: start, add: 0 });
        self.pieces.extend_from_slice(&[0; 8]);
        for &(a, b) in ranges {
            self.pieces.push(4);
            uleb(&mut self.pieces, a as u64);
            uleb(&mut self.pieces, b as u64);
        }
        self.pieces.push(0);
    }
    fn variable(&mut self, start: Sym, v: &Variable, places: &[u8]) {
        let place = &places[v.place.0 as usize..v.place.1 as usize];
        if v.range.is_some() {
            if v.name.text.is_empty() {
                self.info.push(63);
            } else {
                let k = u8::from(!v.argument);
                self.named(59 + k, 61 + k, v.name);
            }
        } else if v.name.text.is_empty() {
            self.info.push(50 + place.is_empty() as u8);
        } else {
            let k = 2 * !v.argument as u8 + place.is_empty() as u8;
            self.named(41 + k, 55 + k, v.name);
        }
        self.number(v.file as u64);
        self.number(v.line as u64);
        self.refer(Entry::Type(v.ty));
        if let Some((a, b)) = v.range {
            if let Some(split) = &mut self.split {
                return split.location(&mut self.info, start, a, b, place);
            }
            let out = &mut self.locations;
            self.locations_at.push((self.info.len() as u32, out.len() as u32));
            self.info.extend_from_slice(&[0; 4]);
            if self.version < 5 {
                list4(out, &mut self.location_rels, start, &[(a, b)]);
                out.extend_from_slice(&u16::try_from(place.len()).unwrap().to_le_bytes());
                out.extend_from_slice(place);
                out.extend_from_slice(&[0; 16]);
            } else {
                out.push(0x08); // DW_LLE_start_length
                self.location_rels.push(Rel { at: out.len() as u32, kind: Kind::Abs64, sym: start, add: a as i64 });
                out.extend_from_slice(&[0; 8]);
                uleb(out, (b - a) as u64);
                uleb(out, place.len() as u64);
                out.extend_from_slice(place);
                out.push(0);
            }
        } else if !place.is_empty() {
            self.number(place.len() as u64);
            self.info.extend_from_slice(place);
        }
    }
    fn blocks(&mut self, start: Sym, f: &Function) {
        let mut rest = f.variables;
        let mut take = |t: &mut Tables, block: u32| {
            while let Some((v, tail)) = rest.split_first() && v.block == block {
                t.variable(start, v, f.places);
                rest = tail;
            }
        };
        take(self, u32::MAX);
        let mut open = 0;
        for (k, b) in f.blocks.iter().enumerate() {
            // Each entry with others inside it ends with a zero.
            (b.depth..open).for_each(|_| self.info.push(0));
            let ranges = &f.pieces[b.ranges.0 as usize..b.ranges.1 as usize];
            let several = (ranges.len() != 1) as u8;
            if let Some(r) = b.routine {
                self.info.push(5 + several);
                self.inlined[r as usize] = true;
                self.refer(Entry::Inline(r));
                self.extent(start, ranges);
                [b.call.0, b.call.1, b.call.2].iter().for_each(|&n| self.number(n as u64));
            } else {
                self.info.push(39 + several);
                self.extent(start, ranges);
            }
            open = b.depth + 1;
            take(self, k as u32);
        }
        (0..open).for_each(|_| self.info.push(0));
    }

    pub fn function(&mut self, start: Sym, f: &Function) {
        let size = f.code.len() as u32;
        if let Some(r) = f.routine {
            let inside = !f.variables.is_empty() || !f.blocks.is_empty();
            self.info.push(if self.routines[r as usize].0.main { 46 } else { 2 } + inside as u8);
            self.refer(Entry::Routine(r));
            self.address(start, 0);
            self.info.extend_from_slice(&size.to_le_bytes());
            // Variables count from the place that the unwind tables know.
            self.info.extend_from_slice(&[1, 0x9c]);
            if inside {
                self.blocks(start, f);
                self.info.push(0);
            }
        }
        // Range: start and end, both as relocations. When the linker drops the function they become equal, and the range empty.
        if self.version >= 5 {
            self.ranges.push(6);
        }
        for add in [0, size as i64] {
            self.range_rels.push(Rel { at: self.ranges.len() as u32, kind: Kind::Abs64, sym: start, add });
            self.ranges.extend_from_slice(&[0; 8]);
        }
        self.index_rels.push(Rel { at: self.index.len() as u32, kind: Kind::Abs64, sym: start, add: 0 });
        self.index.extend_from_slice(&[0; 8]);
        self.index.extend_from_slice(&(size as u64).to_le_bytes());

        if f.lines.is_empty() {
            return;
        }
        let o = &mut self.line;
        o.extend_from_slice(&[0, 9, 2]);
        self.line_rels.push(Rel { at: o.len() as u32, kind: Kind::Abs64, sym: start, add: 0 });
        o.extend_from_slice(&[0; 8]);
        let (mut at, mut file, mut line, mut column) = (0, 1, 1, 0);
        for (k, l) in f.lines.iter().enumerate() {
            if l.file != file {
                o.push(4);
                uleb(o, l.file as u64);
                file = l.file;
            }
            if l.column != column {
                o.push(5);
                uleb(o, l.column as u64);
                column = l.column;
            }
            if k == 1 {
                // The first place after the prologue, where a debugger stops.
                o.push(10);
            }
            let (mut d, by) = (l.line as i64 - line as i64, (l.at - at) as i64);
            if !(BASE..BASE + RANGE).contains(&d) {
                o.push(3);
                sleb(o, d);
                d = 0;
            }
            let special = |by: i64| d - BASE + RANGE * by + FIRST_SPECIAL;
            if special(by) > 255 {
                o.push(2);
                uleb(o, by as u64);
                o.push(special(0) as u8);
            } else {
                o.push(special(by) as u8);
            }
            (at, line) = (l.at, l.line);
        }
        o.push(2);
        uleb(o, (size - at) as u64);
        o.extend_from_slice(&[0, 1, 1]);
    }

    fn members(&mut self, all: &[Member]) {
        for m in all {
            self.named(26, 53, m.name);
            self.refer(Entry::Type(m.ty));
            self.number(m.at);
        }
    }
    fn params(&mut self, all: &[(Name, u32)]) {
        for (name, ty) in all {
            self.named(14, 54, *name);
            self.refer(Entry::Type(*ty));
        }
    }
    /// A value of a tag or enumerator: `code` with an unsigned number, the next one signed, the one after that with 16 bytes.
    fn value(&mut self, code: u8, name: Option<Name>, v: u128, signed: bool) {
        let wide = if signed { i64::try_from(v as i128).is_err() } else { u64::try_from(v).is_err() };
        self.info.push(code + if wide { 2 } else { signed as u8 });
        if let Some(n) = name {
            self.name(n);
        }
        match (wide, signed) {
            (true, _) => {
                if self.version < 5 {
                    self.info.push(16);
                }
                self.info.extend_from_slice(&v.to_le_bytes());
            }
            (_, true) => sleb(&mut self.info, v as i64),
            _ => uleb(&mut self.info, v as u64),
        }
    }
    fn ty(&mut self, t: &Type, inside: List, all: &Inside, places: &mut Places) {
        match &t.kind {
            TypeKind::Base { encoding, size } => {
                self.info.push(15);
                self.name(t.name);
                self.info.extend_from_slice(&[*encoding, *size]);
            }
            TypeKind::Pointer(to) => {
                self.info.push(16 + t.name.text.is_empty() as u8);
                if !t.name.text.is_empty() {
                    self.name(t.name);
                }
                self.refer(Entry::Type(*to));
            }
            TypeKind::Routine { result, arguments } => {
                self.info.push(18 + result.is_some() as u8);
                if let Some(r) = result {
                    self.refer(Entry::Type(*r));
                }
                for a in arguments {
                    self.info.push(20);
                    self.refer(Entry::Type(*a));
                }
                self.info.push(0);
            }
            TypeKind::Array { of, count } => {
                self.info.push(21);
                self.refer(Entry::Type(*of));
                self.info.extend_from_slice(&[22 + count.is_none() as u8, 0]);
                if let Some(n) = count {
                    self.number(*n);
                }
                self.info.push(0);
            }
            TypeKind::Fields { union, size, members, params, variants } => {
                self.info.push(24 + *union as u8);
                self.name(t.name);
                self.number(*size);
                self.members(members);
                self.params(params);
                if let Some(v) = variants {
                    self.info.push(27 + v.tag.is_some() as u8);
                    if let Some(m) = &v.tag {
                        // The tag's entry follows at once.
                        let n = self.info.len() as u32 + 4;
                        self.info.extend_from_slice(&n.to_le_bytes());
                        self.info.push(29 + !m.name.text.is_empty() as u8);
                        if !m.name.text.is_empty() {
                            self.name(m.name);
                        }
                        self.refer(Entry::Type(m.ty));
                        self.number(m.at);
                    }
                    for (name, value, ty) in &v.all {
                        match value {
                            Some(n) => self.value(31, None, *n, v.signed),
                            None => self.info.push(34),
                        }
                        self.members(&[Member { name: *name, ty: *ty, at: 0 }]);
                        self.info.push(0);
                    }
                    self.info.push(0);
                }
                self.entries(inside, all, places);
                self.info.push(0);
            }
            TypeKind::Table { of, size, members } => {
                self.info.push(49);
                self.refer(Entry::Type(*of));
                self.name(t.name);
                self.number(*size);
                self.members(members);
                self.info.push(0);
            }
            TypeKind::Enumeration { of, size, signed, names } => {
                self.info.push(35);
                self.name(t.name);
                self.refer(Entry::Type(*of));
                self.number(*size);
                names.iter().for_each(|(n, v)| self.value(36, Some(*n), *v, *signed));
                self.entries(inside, all, places);
                self.info.push(0);
            }
        }
    }
    fn entries(&mut self, list: List, all: &Inside, places: &mut Places) {
        let mut next = list[0];
        while next != 0 {
            let e;
            (e, next) = all.all[next as usize];
            let at = self.info.len() as u32;
            match e {
                Entry::Space(n) => {
                    self.info.push(9);
                    let (n, s) = &all.named[n as usize];
                    self.name(s.name);
                    self.entries(all.spaces[*n as usize], all, places);
                    self.info.push(0);
                }
                Entry::Type(n) => {
                    let (n, t) = &all.described[n as usize];
                    places.types[*n as usize] = at;
                    self.ty(t, all.types[*n as usize], all, places);
                }
                Entry::Routine(n) => {
                    places.routines[n as usize] = at;
                    let (r, file) = self.routines[n as usize].clone();
                    if r.line == 0 {
                        self.info.push(52);
                        self.name(r.short);
                        continue;
                    }
                    self.info.push(10 + r.result.is_some() as u8 + 2 * !r.params.is_empty() as u8);
                    self.long_name(r.name);
                    self.name(r.short);
                    self.number(file as u64);
                    self.number(r.line as u64);
                    self.info.push(r.external as u8);
                    if let Some(t) = r.result {
                        self.refer(Entry::Type(t));
                    }
                    if !r.params.is_empty() {
                        self.params(&r.params);
                        self.info.push(0);
                    }
                }
                Entry::Global(n) => {
                    let (g, file, sym) = self.globals[n as usize].clone();
                    if g.name.is_empty() {
                        self.info.push(48);
                        self.name(g.short);
                    } else {
                        self.info.push(45);
                        self.long_name(g.name);
                        self.name(g.short);
                        self.number(file as u64);
                        self.number(g.line as u64);
                        self.info.push(g.external as u8);
                    }
                    self.refer(Entry::Type(g.ty));
                    if let Some(split) = &mut self.split {
                        split.global(&mut self.info, sym, g.thread);
                    } else if g.thread && cfg!(target_os = "macos") {
                        // Mach-O uses the TLV descriptor address with DW_OP_form_tls_address.
                        self.info.extend_from_slice(&[10, 0x0e]);
                        self.address(sym, 0);
                        self.info.push(0x9b);
                    } else if g.thread {
                        // The offset in the thread's block, then the operation that finds the block.
                        self.info.extend_from_slice(&[10, 0x0e]);
                        self.info_rels.push(Rel { at: self.info.len() as u32, kind: Kind::DtpOff64, sym, add: 0 });
                        self.info.extend_from_slice(&[0; 8]);
                        self.info.push(0xe0);
                    } else {
                        self.info.extend_from_slice(&[9, 3]);
                        self.address(sym, 0);
                    }
                }
                Entry::Inline(n) => {
                    places.inlines[n as usize] = at;
                    self.info.push(4);
                    self.refer(Entry::Routine(n));
                    self.info.push(1);
                }
            }
        }
    }
    /// Everything that is not a function's own code, put behind what `info` has. Afterwards all entries have their place.
    fn tree(&mut self, described: &[(u32, Arc<Type>)], named: &[(u32, Arc<Space>)]) -> Places {
        let types = described.iter().map(|t| t.0 as usize + 1).max().unwrap_or(0);
        let spaces = named.iter().map(|t| t.0 as usize + 1).max().unwrap_or(0);
        let mut all = Inside { unit: [0; 2], spaces: vec![[0; 2]; spaces], types: vec![[0; 2]; types], all: Vec::with_capacity(described.len() + named.len() + self.routines.len() * 2 + self.globals.len() + 1), described, named };
        all.all.push((Entry::Space(0), 0));
        for (n, (_, s)) in named.iter().enumerate() {
            all.put(s.within, Entry::Space(n as u32));
        }
        for (n, (_, t)) in described.iter().enumerate() {
            all.put(t.within, Entry::Type(n as u32));
        }
        for (n, (r, _)) in self.routines.iter().enumerate() {
            all.put(r.within, Entry::Routine(n as u32));
            if self.inlined[n] {
                all.put(Within::Unit, Entry::Inline(n as u32));
            }
        }
        for (n, (g, ..)) in self.globals.iter().enumerate() {
            all.put(g.within, Entry::Global(n as u32));
        }
        let mut places = Places { types: vec![0; types], routines: vec![0; self.routines.len()], inlines: vec![0; self.routines.len()] };
        self.entries(all.unit, &all, &mut places);
        places
    }

    #[cfg(not(target_os = "windows"))]
    pub fn finish(self, o: &mut Object, types: &[(u32, Arc<Type>)], spaces: &[(u32, Arc<Space>)]) {
        self.finish_into(&mut ElfSink(o), types, spaces);
    }

    pub(crate) fn finish_into<S: Sink>(mut self, sink: &mut S, types: &[(u32, Arc<Type>)], spaces: &[(u32, Arc<Space>)]) {
        // The functions' entries go behind the unit's own and the tree, which are made now.
        let (mut own, own_rels, own_strings, own_entries) =
            (std::mem::take(&mut self.info), std::mem::take(&mut self.info_rels), std::mem::take(&mut self.string_at), std::mem::take(&mut self.entry_at));
        let mut words = 0;
        if let Some(split) = &self.split {
            self.info = split.header();
        } else {
            self.info = if self.version < 5 { vec![0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 8, 1] } else { vec![0, 0, 0, 0, 5, 0, 1, 8, 0, 0, 0, 0, 1] };
            words = self.info.len() as u32;
            // Producer, language (Rust), name, line table, directory, address, ranges.
            self.info.extend_from_slice(&[0; 4]);
            self.info.extend_from_slice(&[0x1c, 0]);
            self.info.extend_from_slice(&[0; 24]);
        }
        let places = self.tree(types, spaces);
        let n = self.info.len() as u32;
        let wide = if self.version < 5 { 0x0a } else { 0x1e };
        let abbreviations: &[u8] = &[
            1, 0x11, 1, 0x25, 0x0e, 0x13, 5, 3, 0x0e, 0x10, 0x17, 0x1b, 0x0e, 0x11, 1, 0x55, 0x17, 0, 0, // unit
            2, 0x2e, 0, 0x47, 0x13, 0x11, 1, 0x12, 6, 0x40, 0x18, 0, 0, // function: declaration, place, base of its variables
            3, 0x2e, 1, 0x47, 0x13, 0x11, 1, 0x12, 6, 0x40, 0x18, 0, 0, // with something inside
            4, 0x2e, 0, 0x47, 0x13, 0x20, 0x0b, 0, 0, // function that is inlined
            5, 0x1d, 1, 0x31, 0x13, 0x11, 1, 0x12, 6, 0x58, 0x0f, 0x59, 0x0f, 0x57, 0x0f, 0, 0, // inlined call: one piece
            6, 0x1d, 1, 0x31, 0x13, 0x55, 0x17, 0x58, 0x0f, 0x59, 0x0f, 0x57, 0x0f, 0, 0, // several pieces
            9, 0x39, 1, 3, 0x0e, 0, 0, // namespace
            // Declaration of a function: plain, with a result, with type parameters, with both.
            10, 0x2e, 0, 0x6e, 0x0e, 3, 0x0e, 0x3a, 0x0f, 0x3b, 0x0f, 0x3f, 0x0c, 0x3c, 0x19, 0, 0,
            11, 0x2e, 0, 0x6e, 0x0e, 3, 0x0e, 0x3a, 0x0f, 0x3b, 0x0f, 0x3f, 0x0c, 0x49, 0x13, 0x3c, 0x19, 0, 0,
            12, 0x2e, 1, 0x6e, 0x0e, 3, 0x0e, 0x3a, 0x0f, 0x3b, 0x0f, 0x3f, 0x0c, 0x3c, 0x19, 0, 0,
            13, 0x2e, 1, 0x6e, 0x0e, 3, 0x0e, 0x3a, 0x0f, 0x3b, 0x0f, 0x3f, 0x0c, 0x49, 0x13, 0x3c, 0x19, 0, 0,
            14, 0x2f, 0, 3, 0x0e, 0x49, 0x13, 0, 0, // type parameter
            15, 0x24, 0, 3, 0x0e, 0x3e, 0x0b, 0x0b, 0x0b, 0, 0, // basic type
            16, 0x0f, 0, 3, 0x0e, 0x49, 0x13, 0, 0, // pointer
            17, 0x0f, 0, 0x49, 0x13, 0, 0, // pointer without a name
            18, 0x15, 1, 0x27, 0x19, 0, 0, // type of a function
            19, 0x15, 1, 0x49, 0x13, 0x27, 0x19, 0, 0, // with a result
            20, 5, 0, 0x49, 0x13, 0, 0, // its parameter
            21, 1, 1, 0x49, 0x13, 0, 0, // array
            22, 0x21, 0, 0x22, 0x0b, 0x37, 0x0f, 0, 0, // its length
            23, 0x21, 0, 0x22, 0x0b, 0, 0,
            24, 0x13, 1, 3, 0x0e, 0x0b, 0x0f, 0, 0, // structure
            25, 0x17, 1, 3, 0x0e, 0x0b, 0x0f, 0, 0, // union
            26, 0x0d, 0, 3, 0x0e, 0x49, 0x13, 0x38, 0x0f, 0, 0, // member
            27, 0x33, 1, 0, 0, // variants without a tag
            28, 0x33, 1, 0x15, 0x13, 0, 0, // with a tag
            29, 0x0d, 0, 0x49, 0x13, 0x38, 0x0f, 0x34, 0x19, 0, 0, // tag
            30, 0x0d, 0, 3, 0x0e, 0x49, 0x13, 0x38, 0x0f, 0x34, 0x19, 0, 0,
            31, 0x19, 1, 0x16, 0x0f, 0, 0, // variant: value unsigned, signed, 16 bytes, none
            32, 0x19, 1, 0x16, 0x0d, 0, 0,
            33, 0x19, 1, 0x16, wide, 0, 0,
            34, 0x19, 1, 0, 0,
            35, 4, 1, 3, 0x0e, 0x49, 0x13, 0x0b, 0x0f, 0x6d, 0x19, 0, 0, // enumeration
            36, 0x28, 0, 3, 0x0e, 0x1c, 0x0f, 0, 0, // its names, as with variants
            37, 0x28, 0, 3, 0x0e, 0x1c, 0x0d, 0, 0,
            38, 0x28, 0, 3, 0x0e, 0x1c, wide, 0, 0,
            39, 0x0b, 1, 0x11, 1, 0x12, 6, 0, 0, // block: one piece, several
            40, 0x0b, 1, 0x55, 0x17, 0, 0,
            41, 5, 0, 3, 0x0e, 0x3a, 0x0f, 0x3b, 0x0f, 0x49, 0x13, 2, 0x18, 0, 0, // parameter, with and without a place
            42, 5, 0, 3, 0x0e, 0x3a, 0x0f, 0x3b, 0x0f, 0x49, 0x13, 0, 0,
            43, 0x34, 0, 3, 0x0e, 0x3a, 0x0f, 0x3b, 0x0f, 0x49, 0x13, 2, 0x18, 0, 0, // variable, likewise
            44, 0x34, 0, 3, 0x0e, 0x3a, 0x0f, 0x3b, 0x0f, 0x49, 0x13, 0, 0,
            45, 0x34, 0, 0x6e, 0x0e, 3, 0x0e, 0x3a, 0x0f, 0x3b, 0x0f, 0x3f, 0x0c, 0x49, 0x13, 2, 0x18, 0, 0, // static variable
            46, 0x2e, 0, 0x47, 0x13, 0x11, 1, 0x12, 6, 0x40, 0x18, 0x6a, 0x19, 0, 0, // the function `main`, as 2 and 3
            47, 0x2e, 1, 0x47, 0x13, 0x11, 1, 0x12, 6, 0x40, 0x18, 0x6a, 0x19, 0, 0,
            48, 0x34, 0, 3, 0x0e, 0x49, 0x13, 2, 0x18, 0, 0, // table of a trait object
            49, 0x13, 1, 0x1d, 0x13, 3, 0x0e, 0x0b, 0x0f, 0, 0, // its type
            50, 5, 0, 0x3a, 0x0f, 0x3b, 0x0f, 0x49, 0x13, 2, 0x18, 0, 0, // parameter without a name, as 41 and 42
            51, 5, 0, 0x3a, 0x0f, 0x3b, 0x0f, 0x49, 0x13, 0, 0,
            52, 0x2e, 0, 3, 0x0e, 0, 0, // function with line tables only
            53, 0x0d, 0, 3, 8, 0x49, 0x13, 0x38, 0x0f, 0, 0, // 26, 14 and 41 to 44 with the name in the entry
            54, 0x2f, 0, 3, 8, 0x49, 0x13, 0, 0,
            55, 5, 0, 3, 8, 0x3a, 0x0f, 0x3b, 0x0f, 0x49, 0x13, 2, 0x18, 0, 0,
            56, 5, 0, 3, 8, 0x3a, 0x0f, 0x3b, 0x0f, 0x49, 0x13, 0, 0,
            57, 0x34, 0, 3, 8, 0x3a, 0x0f, 0x3b, 0x0f, 0x49, 0x13, 2, 0x18, 0, 0,
            58, 0x34, 0, 3, 8, 0x3a, 0x0f, 0x3b, 0x0f, 0x49, 0x13, 0, 0,
            0,
        ];
        let scoped: &[u8] = &[
            59, 5, 0, 3, 0x0e, 0x3a, 0x0f, 0x3b, 0x0f, 0x49, 0x13, 2, 0x17, 0, 0,
            60, 0x34, 0, 3, 0x0e, 0x3a, 0x0f, 0x3b, 0x0f, 0x49, 0x13, 2, 0x17, 0, 0,
            61, 5, 0, 3, 8, 0x3a, 0x0f, 0x3b, 0x0f, 0x49, 0x13, 2, 0x17, 0, 0,
            62, 0x34, 0, 3, 8, 0x3a, 0x0f, 0x3b, 0x0f, 0x49, 0x13, 2, 0x17, 0, 0,
            63, 5, 0, 0x3a, 0x0f, 0x3b, 0x0f, 0x49, 0x13, 2, 0x17, 0, 0,
            0,
        ];
        let ordinary = if self.split.is_none() {
            let abbrev = if self.locations.is_empty() {
                sink.section(".debug_abbrev", abbreviations, &[])
            } else {
                sink.parts(".debug_abbrev", &[&abbreviations[..abbreviations.len() - 1], scoped], std::iter::empty())
            };
            Some((abbrev, sink.section(".debug_str", &self.strings, &[])))
        } else {
            None
        };

        let mut h = Vec::new();
        // Shortest instruction 1, one operation each, statements by default, line base, range, first special opcode.
        h.extend_from_slice(&[1, 1, 1, BASE as u8, RANGE as u8, FIRST_SPECIAL as u8, 0, 1, 1, 1, 1, 0, 0, 0, 1, 0, 0, 1]);
        let mut line = vec![0; 4];
        if self.version < 5 {
            // No directories but the unit's own; files count from 1 and have a directory, a time and a size.
            h.push(0);
            for f in &self.files[2..] {
                h.extend_from_slice(f.as_bytes());
                h.extend_from_slice(&[0, 0, 0, 0]);
            }
            h.push(0);
            line.extend_from_slice(&[4, 0]);
        } else {
            // Directories and files: a list of formats, then the entries.
            h.extend_from_slice(&[1, 1, 8, 1]);
            h.extend_from_slice(self.files[0].as_bytes());
            h.extend_from_slice(&[0, 2, 1, 8, 2, 0x0b]);
            uleb(&mut h, self.files.len() as u64 - 1);
            for f in &self.files[1..] {
                h.extend_from_slice(f.as_bytes());
                h.extend_from_slice(&[0, 0]);
            }
            line.extend_from_slice(&[5, 0, 8, 0]);
        }
        line.extend_from_slice(&(h.len() as u32).to_le_bytes());
        line.extend_from_slice(&h);
        close(&mut line, self.line.len());
        let lines = sink.parts(".debug_line", &[&line, &self.line], shifted(&self.line_rels, line.len() as u32));

        let mut ranges = if self.version < 5 { vec![] } else { vec![0, 0, 0, 0, 5, 0, 8, 0, 0, 0, 0, 0] };
        let first_range = ranges.len();
        let end = &[0; 16][..if self.version < 5 { 16 } else { 1 }];
        let first_piece = first_range + self.ranges.len() + end.len();
        if self.version >= 5 {
            close(&mut ranges, first_piece - first_range + self.pieces.len());
        }
        let ranges_name = if self.version < 5 { ".debug_ranges" } else { ".debug_rnglists" };
        let range_rels = shifted(&self.range_rels, first_range as u32).chain(shifted(&self.piece_rels, first_piece as u32));
        let ranges = sink.parts(ranges_name, &[&ranges, &self.ranges, end, &self.pieces], range_rels);

        let start_of = |to| match to {
            Entry::Type(k) => places.types[k as usize],
            Entry::Routine(k) => places.routines[k as usize],
            Entry::Inline(k) => places.inlines[k as usize],
            Entry::Space(_) | Entry::Global(_) => unreachable!(),
        };
        for (info, all) in [(&mut self.info, &self.entry_at), (&mut own, &own_entries)] {
            all.iter().for_each(|&(at, to)| info[at as usize..][..4].copy_from_slice(&start_of(to).to_le_bytes()));
        }
        close(&mut self.info, own.len() + 1);
        if let Some(split) = self.split.take() {
            for &(at, offset) in &self.pieces_at {
                own[at as usize..][..4].copy_from_slice(&(first_piece as u32 + offset).to_le_bytes());
            }
            debug_assert!(self.info_rels.is_empty() && own_rels.is_empty() && own_strings.is_empty() && self.string_at.is_empty());
            let info = split.finish(sink, &mut self.info, &own, &self.strings, &self.files[0], abbreviations, scoped, lines, ranges);
            self.aranges(sink, info);
            return;
        }
        let (abbreviations, strings) = ordinary.unwrap();
        let word = |at: u32, sym: Sym, add: usize| Rel { at, kind: Kind::Abs32, sym, add: add as i64 };
        if !self.locations.is_empty() {
            let mut header = [0, 0, 0, 0, 5, 0, 8, 0, 0, 0, 0, 0];
            close(&mut header, self.locations.len());
            let (name, h) = if self.version < 5 { (".debug_loc", &header[..0]) } else { (".debug_loclists", &header[..]) };
            let loc = sink.parts(name, &[h, &self.locations], shifted(&self.location_rels, h.len() as u32));
            self.info_rels.extend(self.locations_at.iter().map(|&(at, p)| word(at + n, loc, h.len() + p as usize)));
        }
        let head = [
            word(if self.version < 5 { 6 } else { 8 }, abbreviations, 0),
            word(words, strings, self.head[0] as usize),
            word(words + 6, strings, self.head[1] as usize),
            word(words + 10, lines, 0),
            word(words + 14, strings, self.head[2] as usize),
            word(words + 26, ranges, first_range),
        ];
        let info_rels = head.into_iter()
            .chain(std::mem::take(&mut self.info_rels))
            .chain(shifted(&own_rels, n))
            .chain(self.string_at.iter().map(|&(at, s)| word(at, strings, s as usize)))
            .chain(own_strings.iter().map(|&(at, s)| word(at + n, strings, s as usize)))
            .chain(self.pieces_at.iter().map(|&(at, p)| word(at + n, ranges, first_piece + p as usize)));
        let info = sink.parts(".debug_info", &[&self.info, &own, &[0]], info_rels);
        self.aranges(sink, info);
    }

    fn aranges<S: Sink>(&self, sink: &mut S, info: Sym) {
        let unit = Rel { at: 6, kind: Kind::Abs32, sym: info, add: 0 };
        let mut index = [0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 8, 0, 0, 0, 0, 0];
        close(&mut index, self.index.len() + 16);
        let index_rels = shifted(&self.index_rels, 16).chain([unit]);
        sink.parts(".debug_aranges", &[&index, &self.index, &[0; 16]], index_rels);
    }
}

fn shifted(rels: &[Rel], by: u32) -> impl Iterator<Item = Rel> {
    rels.iter().map(move |r| Rel { at: r.at + by, ..*r })
}

/// Pieces for DWARF 4: a mark with the address that they count from, then start and end of each. The end is 16 zeros.
fn list4(o: &mut Vec<u8>, rels: &mut Vec<Rel>, start: Sym, ranges: &[(u32, u32)]) {
    o.extend_from_slice(&[0xff; 8]);
    rels.push(Rel { at: o.len() as u32, kind: Kind::Abs64, sym: start, add: 0 });
    o.extend_from_slice(&[0; 8]);
    for &(a, b) in ranges {
        o.extend_from_slice(&(a as u64).to_le_bytes());
        o.extend_from_slice(&(b as u64).to_le_bytes());
    }
}
/// Writes the length of a part of which `more` bytes follow elsewhere.
fn close(o: &mut [u8], more: usize) {
    let n = (o.len() + more) as u32 - 4;
    o[..4].copy_from_slice(&n.to_le_bytes());
}
