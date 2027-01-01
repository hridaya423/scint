//! What a library keeps of itself for LTO, and the program made of several of them. See `../LTO.md`.
//!
//! A unit is one block of little-endian words that is read in place: an index of symbols, then bodies and data, each decoded only when
//! asked for. Nothing in it depends on where it lies, not even on alignment.
use crate::*;
use std::collections::HashMap;

const MAGIC: u32 = u32::from_le_bytes(*b"SFU3");
/// Magic, stamp, options, symbols, then (start, length) for names, debug data and a native object.
const HEAD: usize = 12;
/// Name start and length, kind and home and flags, alignment, content start and length, section length.
const ENTRY: usize = 7;

names! {
    What { Function = "function", Data = "data", Thread = "thread" }
}
names! {
    /// Where the definition is.
    Home {
        /// In this unit, as a form.
        Form = "form",
        /// In an object of the same library, made by LLVM. It cannot be inlined.
        Object = "object",
        /// In another unit, library or object.
        Elsewhere = "elsewhere",
    }
}

/// Flags of a symbol.
pub const GLOBAL: u16 = 1;
/// Gives way to a definition that is not weak.
pub const WEAK: u16 = 2;
/// Not global, but the same name in a unit with the same options means the same content, and no one can tell the copies apart.
pub const MERGE: u16 = 4;
/// Stays even if nothing reaches it.
pub const USED: u16 = 8;
/// Of data: the program may write to it.
pub const MUTABLE: u16 = 16;
/// From `#[inline]`, `#[inline(always)]`, `#[inline(never)]`, `#[cold]`, `#[optimize(none)]`.
pub const INLINE: u16 = 32;
pub const ALWAYS: u16 = 64;
pub const NEVER: u16 = 128;
pub const COLD: u16 = 256;
pub const AS_IS: u16 = 512;
/// From a `#![no_builtins]` crate: no pass may turn its loops into calls of `memcpy` and the like.
pub const NO_BUILTINS: u16 = 1024;
/// Of a function: its content is `Data`, finished machine code.
pub const RAW: u16 = 2048;
/// Referenced by this unit's assembly. Local again once the objects have been combined.
pub const ASM_LOCAL: u16 = 4096;
/// A compiler-generated profile or coverage section, including counter-relative references.
pub const COVERAGE: u16 = 8192;
/// A protected ELF definition binds locally but is still visible outside the library.
pub const PROTECTED: u16 = 1 << 14;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Symbol<'a> {
    pub name: &'a str,
    pub what: What,
    pub home: Home,
    pub flags: u16,
    /// In bytes; 0 means the usual.
    pub align: u32,
    pub section: Option<&'a str>,
}

/// The content of a static or constant.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct Data {
    pub bytes: Vec<u8>,
    /// Offset, symbol, what to add.
    pub places: Vec<(u32, u32, i64)>,
    pub section: String,
}

pub struct Writer {
    stamp: u64,
    options: u64,
    entries: Vec<u32>,
    names: Vec<u8>,
    words: Vec<u32>,
}

impl Writer {
    /// `stamp`: compiler and version of this format; a reader refuses any other. `options`: everything that can make two copies of one
    /// function differ, such as overflow checks, debug assertions, panic strategy and level.
    pub fn new(stamp: u64, options: u64) -> Writer {
        Writer { stamp, options, entries: vec![], names: vec![], words: vec![] }
    }
    /// Symbols are numbered in the order of these calls. Bodies and data refer to those numbers.
    pub fn symbol(&mut self, s: &Symbol) -> u32 {
        let at = self.names.len() as u32;
        self.names.extend_from_slice(s.name.as_bytes());
        let section = s.section.unwrap_or_default();
        self.names.extend_from_slice(section.as_bytes());
        self.entries.extend([at, s.name.len() as u32, s.what as u32 | (s.home as u32) << 8 | (s.flags as u32) << 16, s.align, 0, 0, section.len() as u32]);
        (self.entries.len() / ENTRY) as u32 - 1
    }
    fn content(&mut self, sym: u32, from: usize) {
        let e = &mut self.entries[sym as usize * ENTRY..][..ENTRY];
        e[4] = from as u32;
        e[5] = (self.words.len() - from) as u32;
    }
    /// The body must be final: no question about a type parameter left.
    pub fn body(&mut self, sym: u32, b: &Body) {
        assert!(!b.is_template(), "a template cannot be stored");
        let (from, w) = (self.words.len(), &mut self.words);
        let bits = |c: Const| match c {
            Const::Bits(v) => [v as u32, (v >> 32) as u32],
            _ => unreachable!(),
        };
        // The symbols come first, so that `uses` reads nothing else.
        w.extend([b.syms.len(), b.insts.len(), b.blocks.len(), b.lists.len(), b.consts.len(), b.slots.len()].map(|n| n as u32));
        w.extend([b.types.len(), b.sigs.len(), b.args.len(), b.fact_of.len(), b.facts.len(), b.place.len()].map(|n| n as u32));
        w.push(b.needs);
        w.extend(b.syms.iter().map(|s| match s {
            Sym::Global(g) => *g as u32,
            _ => unreachable!(),
        }));
        b.insts.iter().for_each(|i| w.extend([i.op as u32 | (i.ty as u32) << 8 | (i.aux as u32) << 16, i.a.0, i.b.0, i.c]));
        b.blocks.iter().for_each(|k| w.extend([k.start, k.end, k.params as u32 | (k.cold as u32) << 16 | (k.landing as u32) << 24]));
        w.extend_from_slice(&b.lists);
        b.consts.iter().for_each(|c| w.extend(bits(*c)));
        b.slots.iter().for_each(|s| w.extend(bits(s.size).into_iter().chain(bits(s.align))));
        b.types.iter().for_each(|t| match t {
            Type::Known(k) => w.extend([*k as u32, (*k >> 32) as u32]),
            Type::Param(_) => unreachable!(),
        });
        b.sigs.iter().for_each(|s| w.extend([s.conv as u32 | (s.flags as u32) << 8, s.args as u32 | (s.results as u32) << 16, s.first]));
        b.args.iter().for_each(|a| w.extend([a.ty as u32 | (a.how as u32) << 8 | (a.align as u32) << 16 | (a.flags as u32) << 24, a.size]));
        w.extend_from_slice(&b.fact_of);
        b.facts.iter().for_each(|f| w.extend([f.lo as u32, (f.lo >> 32) as u32, f.hi as u32, (f.hi >> 32) as u32, f.flags]));
        w.extend_from_slice(&b.place);
        self.content(sym, from);
    }
    pub fn data(&mut self, sym: u32, d: &Data) {
        let (from, w) = (self.words.len(), &mut self.words);
        w.extend([d.places.len() as u32, d.bytes.len() as u32, d.section.len() as u32]);
        w.extend(d.places.iter().map(|p| p.1));
        d.places.iter().for_each(|p| w.extend([p.0, p.2 as u32, (p.2 >> 32) as u32]));
        for text in [&d.bytes[..], d.section.as_bytes()] {
            w.extend(text.chunks(4).map(|c| {
                let mut four = [0; 4];
                four[..c.len()].copy_from_slice(c);
                u32::from_le_bytes(four)
            }));
        }
        self.content(sym, from);
    }
    /// `debug`: scopes, places, variables and types; only the maker of debug info knows its content.
    pub fn finish(self, debug: &[u8]) -> Vec<u8> {
        self.finish_with_object(debug, &[])
    }
    pub fn finish_with_object(mut self, debug: &[u8], object: &[u8]) -> Vec<u8> {
        let base = HEAD + self.entries.len();
        self.entries.chunks_mut(ENTRY).filter(|e| e[5] != 0).for_each(|e| e[4] += base as u32);
        let names = (base + self.words.len()) * 4;
        let two = |v: u64| [v as u32, (v >> 32) as u32];
        let ([s, t], [o, p]) = (two(self.stamp), two(self.options));
        let count = (self.entries.len() / ENTRY) as u32;
        let at = names + self.names.len() + debug.len();
        assert!(at + object.len() <= u32::MAX as usize, "a unit of more than 4 GB");
        let start = if object.is_empty() { 0 } else { at as u32 };
        let head = [MAGIC, s, t, o, p, count, names as u32, self.names.len() as u32, (names + self.names.len()) as u32, debug.len() as u32, start, object.len() as u32];
        let mut out = Vec::with_capacity(at + object.len());
        head.iter().chain(&self.entries).chain(&self.words).for_each(|w| out.extend(w.to_le_bytes()));
        out.extend(self.names);
        out.extend(debug);
        out.extend(object);
        out
    }
}

/// Words of a unit, read from its front.
struct Words<'a>(&'a [u8]);
impl<'a> Words<'a> {
    fn take(&mut self, n: usize) -> Result<impl Iterator<Item = u32> + use<'a>, String> {
        let bytes = n.checked_mul(4).filter(|n| *n <= self.0.len()).ok_or("a unit ends early")?;
        let (now, rest) = self.0.split_at(bytes);
        self.0 = rest;
        Ok(now.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)))
    }
    fn some<const N: usize>(&mut self) -> Result<[u32; N], String> {
        let mut l = self.take(N)?;
        Ok(std::array::from_fn(|_| l.next().unwrap()))
    }
    fn groups<const N: usize>(&mut self, n: u32) -> Result<impl Iterator<Item = [u32; N]> + use<'a, N>, String> {
        let mut l = self.take(n as usize * N)?;
        Ok((0..n).map(move |_| std::array::from_fn(|_| l.next().unwrap())))
    }
}
fn one<T: Copy>(all: &[T], n: u32) -> Result<T, String> {
    all.get(n as usize).copied().ok_or_else(|| "a unit has an unknown code".into())
}
fn long(a: u32, b: u32) -> u64 {
    a as u64 | (b as u64) << 32
}

#[derive(Clone, Copy)]
pub struct Reader<'a> {
    all: &'a [u8],
    pub options: u64,
    pub len: u32,
    names: &'a str,
    pub debug: &'a [u8],
    pub object: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(all: &'a [u8], stamp: u64) -> Result<Reader<'a>, String> {
        let [magic, s, t, o, p, len, names, n, debug, d, object, size] = Words(all).some::<HEAD>()?;
        if magic != MAGIC || long(s, t) != stamp {
            return Err("a unit of another version".into());
        }
        let part = |at: u32, n: u32| all.get(at as usize..at as usize + n as usize).ok_or("a unit ends early");
        let names = std::str::from_utf8(part(names, n)?).map_err(|e| e.to_string())?;
        let _ = Words(all.get(HEAD * 4..).unwrap_or(&[])).take(len as usize * ENTRY)?;
        Ok(Reader { all, options: long(o, p), len, names, debug: part(debug, d)?, object: part(object, size)? })
    }
    fn entry(&self, sym: u32) -> Result<[u32; ENTRY], String> {
        if sym >= self.len {
            return Err("a unit names a symbol that it does not have".into());
        }
        Words(&self.all[(HEAD + sym as usize * ENTRY) * 4..]).some()
    }
    pub fn symbol(&self, sym: u32) -> Result<Symbol<'a>, String> {
        let [at, n, bits, align, _, _, size] = self.entry(sym)?;
        let end = at as usize + n as usize;
        let name = self.names.get(at as usize..end).ok_or("a unit has a wrong name")?;
        let section = if size == 0 { None } else { Some(self.names.get(end..end + size as usize).ok_or("invalid section name")?) };
        Ok(Symbol { name, what: one(What::ALL, bits & 255)?, home: one(Home::ALL, bits >> 8 & 255)?, flags: (bits >> 16) as u16, align, section })
    }
    fn content(&self, sym: u32) -> Result<Words<'a>, String> {
        let [_, _, _, _, at, n, ..] = self.entry(sym)?;
        let from = at as usize * 4;
        self.all.get(from..from + n as usize * 4).filter(|_| n > 0).map(Words).ok_or_else(|| "a symbol without content".into())
    }
    /// The symbols that a function or data refers to, without decoding it.
    pub fn uses(&self, sym: u32) -> Result<impl Iterator<Item = u32> + use<'a>, String> {
        let symbol = self.symbol(sym)?;
        let function = symbol.what == What::Function && symbol.flags & RAW == 0;
        let mut w = self.content(sym)?;
        let [n] = w.some()?;
        let _ = w.take(if function { 12 } else { 2 })?;
        w.take(n as usize)
    }
    pub fn body(&self, sym: u32, b: &mut Body) -> Result<(), String> {
        b.clear();
        let mut w = self.content(sym)?;
        let [syms, insts, blocks, lists, consts, slots, types, sigs, args, fact_of, facts, place, needs] = w.some()?;
        b.needs = needs;
        b.syms.extend(w.take(syms as usize)?.map(|s| Sym::Global(s as u64)));
        b.insts.reserve(insts as usize);
        for [k, a, x, c] in w.groups(insts)? {
            b.insts.push(Inst { op: one(Op::ALL, k & 255)?, ty: one(Ty::ALL, k >> 8 & 255)?, aux: (k >> 16) as u16, a: Ref(a), b: Ref(x), c });
        }
        b.blocks.extend(w.groups(blocks)?.map(|[start, end, k]| Block { start, end, params: k as u16, cold: (k >> 16) as u8, landing: (k >> 24) as u8 }));
        b.lists.extend(w.take(lists as usize)?);
        b.consts.extend(w.groups(consts)?.map(|[l, h]| Const::Bits(long(l, h))));
        b.slots.extend(w.groups(slots)?.map(|[l, h, m, i]| Slot { size: Const::Bits(long(l, h)), align: Const::Bits(long(m, i)) }));
        b.types.extend(w.groups(types)?.map(|[l, h]| Type::Known(long(l, h))));
        for [k, n, first] in w.groups(sigs)? {
            b.sigs.push(Sig { conv: one(Conv::ALL, k & 255)?, flags: (k >> 8) as u8, args: n as u16, results: (n >> 16) as u16, first });
        }
        for [k, size] in w.groups(args)? {
            b.args.push(Arg { ty: one(Ty::ALL, k & 255)?, how: one(How::ALL, k >> 8 & 255)?, align: (k >> 16) as u8, flags: (k >> 24) as u8, size });
        }
        b.fact_of.extend(w.take(fact_of as usize)?);
        b.facts.extend(w.groups(facts)?.map(|[l, h, m, i, flags]| Fact { lo: long(l, h), hi: long(m, i), flags }));
        b.place.extend(w.take(place as usize)?);
        Ok(())
    }
    pub fn data(&self, sym: u32) -> Result<Data, String> {
        let mut w = self.content(sym)?;
        let [places, bytes, section] = w.some()?;
        let to = w.take(places as usize)?;
        let places = to.zip(w.groups(places)?).map(|(to, [at, l, h])| (at, to, long(l, h) as i64)).collect();
        let mut text = |n: u32| {
            let mut v: Vec<u8> = w.take(n.div_ceil(4) as usize)?.flat_map(u32::to_le_bytes).collect();
            v.truncate(n as usize);
            Ok::<_, String>(v)
        };
        let bytes = text(bytes)?;
        Ok(Data { bytes, places, section: String::from_utf8(text(section)?).map_err(|e| e.to_string())? })
    }
}

/// Every unit of a program with one number per symbol. Reading is safe from many threads at once.
pub struct Program<'a> {
    pub units: Vec<Reader<'a>>,
    /// Per unit: the program's number of each of its symbols.
    ids: Vec<Vec<u32>>,
    /// Per number: the unit and symbol that define it, or that only name it.
    from: Vec<(u32, u32)>,
    by_name: HashMap<&'a str, u32>,
}

impl<'a> Program<'a> {
    /// Fails if two units define the same global symbol and neither is weak.
    pub fn new(units: Vec<Reader<'a>>) -> Result<Program<'a>, String> {
        let mut p = Program { ids: vec![], from: vec![], by_name: HashMap::new(), units };
        let mut merged: HashMap<(&str, u64), u32> = HashMap::new();
        for (u, r) in p.units.iter().enumerate() {
            let mut ids = Vec::with_capacity(r.len as usize);
            for k in 0..r.len {
                let s = r.symbol(k)?;
                let new = p.from.len() as u32;
                let known = if s.flags & GLOBAL != 0 || s.home == Home::Elsewhere {
                    *p.by_name.entry(s.name).or_insert(new)
                } else if s.flags & MERGE != 0 {
                    *merged.entry((s.name, r.options)).or_insert(new)
                } else {
                    new
                };
                ids.push(known);
                if known == new {
                    p.from.push((u as u32, k));
                } else if s.flags & GLOBAL != 0 && s.home != Home::Elsewhere {
                    let (v, l) = p.from[known as usize];
                    let old = p.units[v as usize].symbol(l)?;
                    match (old.home == Home::Elsewhere, old.flags & WEAK != 0, s.flags & WEAK != 0) {
                        (true, ..) | (_, true, false) => p.from[known as usize] = (u as u32, k),
                        (_, _, true) => {}
                        _ => return Err(format!("{} is defined twice", s.name)),
                    }
                }
            }
            p.ids.push(ids);
        }
        Ok(p)
    }
    pub fn len(&self) -> usize {
        self.from.len()
    }
    pub fn is_empty(&self) -> bool {
        self.from.is_empty()
    }
    /// Only global names.
    pub fn find(&self, name: &str) -> Option<u32> {
        self.by_name.get(name).copied()
    }
    /// The unit of the definition, for its debug part and options.
    pub fn unit(&self, id: u32) -> u32 {
        self.from[id as usize].0
    }
    /// The number that the unit of the definition gives it.
    pub fn number_in_unit(&self, id: u32) -> u32 {
        self.from[id as usize].1
    }
    pub fn symbol(&self, id: u32) -> Result<Symbol<'a>, String> {
        let (u, k) = self.from[id as usize];
        self.units[u as usize].symbol(k)
    }
    /// The body with the program's numbers in `Sym::Global`. Its places are still those of `unit(id)`.
    pub fn body(&self, id: u32, b: &mut Body) -> Result<(), String> {
        let (u, k) = self.from[id as usize];
        self.units[u as usize].body(k, b)?;
        for s in &mut b.syms {
            if let Sym::Global(g) = s {
                *g = self.number(u, *g as u32)? as u64;
            }
        }
        Ok(())
    }
    /// Whether a function's content is `Data`: machine code that nobody looks into.
    pub fn is_data(&self, id: u32) -> Result<bool, String> {
        Ok(self.symbol(id)?.flags & RAW != 0)
    }
    pub fn data(&self, id: u32) -> Result<Data, String> {
        let (u, k) = self.from[id as usize];
        let mut d = self.units[u as usize].data(k)?;
        for p in &mut d.places {
            p.1 = self.number(u, p.1)?;
        }
        Ok(d)
    }
    /// The program's number for what the unit calls `sym`.
    pub fn number(&self, unit: u32, sym: u32) -> Result<u32, String> {
        self.ids[unit as usize].get(sym as usize).copied().ok_or_else(|| "a unit names a symbol that it does not have".into())
    }
    /// What `roots` and everything marked `USED` need, before inlining, in ascending order. What stays `Elsewhere` or `Object` is included.
    pub fn reached(&self, roots: impl IntoIterator<Item = u32>) -> Result<Vec<u32>, String> {
        let mut seen = vec![false; self.from.len()];
        let mut open: Vec<u32> = roots.into_iter().collect();
        for id in 0..self.from.len() as u32 {
            let s = self.symbol(id)?;
            if s.flags & USED != 0 && s.home != Home::Elsewhere {
                open.push(id);
            }
        }
        while let Some(id) = open.pop() {
            if std::mem::replace(&mut seen[id as usize], true) || self.symbol(id)?.home != Home::Form {
                continue;
            }
            let (u, k) = self.from[id as usize];
            for s in self.units[u as usize].uses(k)? {
                open.push(self.number(u, s)?);
            }
        }
        Ok((0..seen.len() as u32).filter(|i| seen[*i as usize]).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::{Rng, runnable};

    fn sym<'a>(name: &'a str, what: What, home: Home, flags: u16) -> Symbol<'a> {
        Symbol { name, what, home, flags, align: 0, section: (what == What::Function).then_some(".text.test") }
    }
    fn calls(to: &[u32]) -> Body {
        Body { syms: to.iter().map(|s| Sym::Global(*s as u64)).collect(), ..Body::default() }
    }

    #[test]
    fn embedded_object_is_bounded_and_optional() {
        let bytes = Writer::new(9, 0).finish_with_object(b"lines", b"object");
        let unit = Reader::new(&bytes, 9).unwrap();
        assert_eq!(unit.debug, b"lines");
        assert_eq!(unit.object, b"object");
        assert!(Reader::new(&bytes[..bytes.len() - 1], 9).is_err());
        assert!(Reader::new(&Writer::new(9, 0).finish(b"lines"), 9).unwrap().object.is_empty());
    }

    #[test]
    fn inline_assembly_has_data_layout_even_when_callable() {
        let mut w = Writer::new(1, 0);
        let k = w.symbol(&sym(".Lasm.0", What::Function, Home::Form, RAW));
        let code = Data { bytes: vec![0xc0, 0x03, 0x5f, 0xd6], places: vec![], section: String::new() };
        w.data(k, &code);
        let bytes = w.finish(&[]);
        let u = Reader::new(&bytes, 1).unwrap();
        assert_eq!(u.uses(k).unwrap().next(), None);
        assert_eq!(u.data(k).unwrap(), code);
    }

    #[test]
    fn bodies_and_data_come_back() {
        let mut r = Rng(7);
        let mut w = Writer::new(1, 2);
        let mut bodies = vec![];
        for n in 0..500 {
            let mut b = Body::default();
            runnable(&mut r, 5 + n % 200, &mut b);
            // Whatever the generator names, the unit must have.
            b.syms.iter_mut().for_each(|s| *s = Sym::Global(3));
            let k = w.symbol(&sym(&format!("f{n}"), What::Function, Home::Form, GLOBAL | COLD));
            w.body(k, &b);
            bodies.push(b);
        }
        let d = Data { bytes: vec![1, 2, 3, 4, 5], places: vec![(0, 7, -3), (8, 9, 1 << 40)], section: ".x".into() };
        let k = w.symbol(&sym("d", What::Data, Home::Form, MERGE));
        w.data(k, &d);
        let mut bytes = vec![0];
        bytes.extend(w.finish(b"debug"));
        // One byte off: alignment must not matter.
        let u = Reader::new(&bytes[1..], 1).unwrap();
        assert!(Reader::new(&bytes[1..], 2).is_err());
        assert_eq!((u.debug, u.options, u.len), (&b"debug"[..], 2, 501));
        let mut b = Body::default();
        for (n, want) in bodies.iter().enumerate() {
            u.body(n as u32, &mut b).unwrap();
            assert_eq!(b, *want);
            assert_eq!(u.symbol(n as u32).unwrap(), sym(&format!("f{n}"), What::Function, Home::Form, GLOBAL | COLD));
        }
        assert_eq!(u.data(k).unwrap(), d);
        assert_eq!(u.uses(k).unwrap().collect::<Vec<_>>(), [7, 9]);
        // A damaged unit may be refused or give something else, but it must not panic here.
        for _ in 0..3000 {
            let mut bad = bytes[1..].to_vec();
            let at = r.next(bad.len());
            bad[at] ^= 1 << r.next(8);
            bad.truncate(if r.next(2) == 0 { bad.len() } else { r.next(bad.len()) });
            if let Ok(u) = Reader::new(&bad, 1) {
                let k = r.next(501) as u32;
                let _ = (u.body(k, &mut b), u.data(k), u.uses(k).map(|l| l.count()));
            }
        }
    }

    #[test]
    fn a_program_is_joined() {
        use {Home::*, What::*};
        let unit = |options, list: &[(&str, What, Home, u16, &[u32])]| {
            let mut w = Writer::new(0, options);
            for (n, what, home, flags, _) in list {
                w.symbol(&sym(n, *what, *home, *flags));
            }
            for (k, (_, what, home, _, to)) in list.iter().enumerate() {
                match (home, what) {
                    (Form, Function) => w.body(k as u32, &calls(to)),
                    (Form, _) => w.data(k as u32, &super::Data { places: to.iter().map(|t| (0, *t, 0)).collect(), ..Default::default() }),
                    _ => {}
                }
            }
            w.finish(&[])
        };
        let a = unit(1, &[
            ("main", Function, Form, GLOBAL, &[1, 2, 3]),
            ("lib", Function, Elsewhere, 0, &[]),
            ("copy", Function, Form, MERGE, &[]),
            ("vtable.0", Data, Form, 0, &[4]),
            ("weak", Function, Form, GLOBAL | WEAK, &[]),
        ]);
        let b = unit(1, &[
            ("copy", Function, Form, MERGE, &[]),
            ("lib", Function, Form, GLOBAL, &[0, 3]),
            ("weak", Function, Form, GLOBAL, &[]),
            ("vtable.0", Data, Form, 0, &[5]),
            ("dead", Function, Form, GLOBAL, &[6]),
            ("puts", Function, Elsewhere, 0, &[]),
            ("dead2", Function, Object, GLOBAL, &[]),
            ("kept", Data, Form, USED, &[]),
        ]);
        let c = unit(2, &[("copy", Function, Form, MERGE, &[]), ("asm", Function, Object, GLOBAL, &[])]);
        let [a, b, c] = [a, b, c].map(|x| &*x.leak());
        let read = |l: &[&'static [u8]]| l.iter().map(|x| Reader::new(x, 0).unwrap()).collect::<Vec<_>>();
        let p = Program::new(read(&[a, b, c])).unwrap();
        let got: Vec<_> = p.reached([p.find("main").unwrap()]).unwrap().into_iter().map(|i| (p.symbol(i).unwrap().name, p.unit(i))).collect();
        assert_eq!(got, [("main", 0), ("lib", 1), ("copy", 0), ("vtable.0", 0), ("weak", 1), ("vtable.0", 1), ("puts", 1), ("kept", 1)]);
        let mut body = Body::default();
        p.body(p.find("lib").unwrap(), &mut body).unwrap();
        assert_eq!(body.syms[0], Sym::Global(2), "the copy of the first unit");
        assert!(Program::new(read(&[a, a])).is_err_and(|e| e == "main is defined twice"));
    }
}
