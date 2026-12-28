//! What a unit's form says to a debugger: places, scopes, declarations, types and variables, written for LTO, and those of all units with one numbering.
//! Only this file knows the format. Numbers are LEB128; a text that occurs again is the number of its first occurrence.
use std::sync::Arc;

use object::{Global, Member, Name, Routine, Space, Type, TypeKind, Variants, Within};
use rustc_data_structures::fx::FxHashMap;

use crate::Unit;
use crate::cx::{Place, Scope, Variable, Watched};
use form::{Body, Op};
use rustc_span::Symbol;

#[derive(Default)]
struct Out<'a> {
    bytes: Vec<u8>,
    texts: FxHashMap<&'a str, u64>,
}
impl<'a> Out<'a> {
    fn number(&mut self, mut n: u64) {
        while n >= 128 {
            self.bytes.push(n as u8 | 128);
            n >>= 7;
        }
        self.bytes.push(n as u8);
    }
    fn count(&mut self, n: usize) {
        self.number(n as u64);
    }
    /// 0 before a new one, which follows.
    fn text(&mut self, s: &'a str) {
        let next = self.texts.len() as u64 + 1;
        let n = *self.texts.entry(s).or_insert(next);
        if n < next {
            return self.number(n);
        }
        self.number(0);
        self.count(s.len());
        self.bytes.extend_from_slice(s.as_bytes());
    }
    /// 0, or one more.
    fn maybe(&mut self, n: Option<u64>) {
        self.number(n.map_or(0, |n| n + 1));
    }
    fn big(&mut self, n: u128) {
        self.number(n as u64);
        self.number((n >> 64) as u64);
    }
    fn members(&mut self, all: &'a [Member]) {
        self.count(all.len());
        all.iter().for_each(|m| self.member(m));
    }
    fn member(&mut self, m: &'a Member) {
        self.text(m.name.text);
        self.number(m.ty as u64);
        self.number(m.at);
    }
    fn kind(&mut self, t: &'a Type) {
        self.text(t.name.text);
        self.within(t.within);
        match &t.kind {
            TypeKind::Base { encoding, size } => [0, *encoding as u64, *size as u64].iter().for_each(|n| self.number(*n)),
            TypeKind::Pointer(n) => [1, *n as u64].iter().for_each(|n| self.number(*n)),
            TypeKind::Routine { result, arguments } => {
                self.number(2);
                self.maybe(result.map(|n| n as u64));
                self.count(arguments.len());
                arguments.iter().for_each(|n| self.number(*n as u64));
            }
            TypeKind::Array { of, count } => {
                self.number(3);
                self.number(*of as u64);
                self.maybe(count.map(|_| 0));
                count.iter().for_each(|n| self.number(*n));
            }
            TypeKind::Fields { union, size, members, params, variants } => {
                [4, *union as u64, *size].iter().for_each(|n| self.number(*n));
                self.members(members);
                self.count(params.len());
                for (name, ty) in params {
                    self.text(name.text);
                    self.number(*ty as u64);
                }
                let Some(v) = variants else { return self.number(0) };
                self.number(1 + v.signed as u64 + 2 * v.tag.is_some() as u64);
                v.tag.iter().for_each(|m| self.member(m));
                self.count(v.all.len());
                for (name, value, ty) in &v.all {
                    self.text(name.text);
                    self.maybe(value.map(|_| 0));
                    value.iter().for_each(|n| self.big(*n));
                    self.number(*ty as u64);
                }
            }
            TypeKind::Enumeration { of, size, signed, names } => {
                [5, *of as u64, *size, *signed as u64].iter().for_each(|n| self.number(*n));
                self.count(names.len());
                for (name, value) in names {
                    self.text(name.text);
                    self.big(*value);
                }
            }
            TypeKind::Table { of, size, members } => {
                [6, *of as u64, *size].iter().for_each(|n| self.number(*n));
                self.members(members);
            }
        }
    }
    fn within(&mut self, w: Within) {
        self.number(match w {
            Within::Unit => 0,
            Within::Space(n) => 1 + 2 * n as u64,
            Within::Type(n) => 2 + 2 * n as u64,
        });
    }
}

/// Nothing for a unit without debug info.
pub fn write(unit: &Unit) -> Result<Vec<u8>, String> {
    let Some((version, [producer, name, directory])) = &unit.debug else { return Ok(vec![]) };
    // After `--remap-path-prefix` or trim-paths: stock's reader puts the directory of the unit that inlined a file before that of the file,
    // and the one unit of a joined program cannot say both.
    if !directory.starts_with('/') {
        return Err("lines with a relative directory in a form for LTO".into());
    }
    let names: FxHashMap<Symbol, String> = unit.variables.iter().map(|v| (v.name, v.name.as_str().to_string())).collect();
    let scripts = std::str::from_utf8(&unit.scripts).map_err(|_| "a script for the debugger that is no text")?;
    let mut o = Out::default();
    o.number(*version as u64);
    [producer, name, directory].into_iter().for_each(|s| o.text(s));
    o.count(unit.spaces.len());
    for (n, s) in &unit.spaces {
        o.number(*n as u64);
        o.text(s.name.text);
        o.within(s.within);
    }
    o.count(unit.types.len());
    for (n, t) in &unit.types {
        o.number(*n as u64);
        o.kind(t);
    }
    o.count(unit.scopes.len());
    for s in &unit.scopes {
        match s {
            Scope::Function(r) => {
                o.number(r.main as u64 * 2 + r.external as u64 * 4);
                [r.name, r.short.text, &r.file].into_iter().for_each(|s| o.text(s));
                o.number(r.line as u64);
                o.within(r.within);
                o.maybe(r.result.map(|n| n as u64));
                o.count(r.params.len());
                for (name, ty) in &r.params {
                    o.text(name.text);
                    o.number(*ty as u64);
                }
            }
            Scope::Block { parent } => {
                o.number(1);
                o.number(*parent as u64);
            }
            Scope::File { parent, file } => {
                o.number(3);
                o.number(*parent as u64);
                o.text(file);
            }
        }
    }
    // Entry 0 is no place.
    o.count(unit.places.len());
    for p in unit.places.iter().skip(1) {
        [p.scope, p.inlined_at, p.line, p.column].iter().for_each(|n| o.number(*n as u64));
    }
    let known = || unit.functions.iter().filter_map(|f| Some((f.sym, f.scope?)));
    o.count(known().count());
    for (sym, scope) in known() {
        o.number(sym as u64);
        o.number(scope as u64);
    }
    o.count(unit.variables.len());
    for v in &unit.variables {
        o.text(names.get(&v.name).unwrap());
        [v.ty, v.scope, v.argument, v.line].iter().for_each(|n| o.number(*n as u64));
    }
    o.count(unit.watched.len());
    for w in &unit.watched {
        [w.variable as u64, w.inlined_at as u64, w.offset as u64].iter().for_each(|n| o.number(*n));
        o.count(w.more.len());
        w.more.iter().for_each(|n| o.number(*n));
        o.maybe(w.part.map(|p| p.0));
        w.part.iter().for_each(|p| o.number(p.1));
    }
    o.count(unit.globals.len());
    for (sym, g) in &unit.globals {
        o.number(*sym as u64);
        [g.name, g.short.text, &g.file].into_iter().for_each(|s| o.text(s));
        o.number(g.line as u64);
        o.within(g.within);
        [g.ty as u64, g.thread as u64 + 2 * g.external as u64].iter().for_each(|n| o.number(*n));
    }
    o.text(scripts);
    Ok(o.bytes)
}

struct In<'a> {
    rest: &'a [u8],
    texts: Vec<&'a str>,
}
impl<'a> In<'a> {
    fn number(&mut self) -> Result<u64, String> {
        let (mut n, mut shift) = (0u64, 0);
        loop {
            let (&b, rest) = self.rest.split_first().ok_or("debug info of a unit ends early")?;
            self.rest = rest;
            n |= ((b & 127) as u64).checked_shl(shift).ok_or("debug info of a unit has a wrong number")?;
            shift += 7;
            if b < 128 {
                return Ok(n);
            }
        }
    }
    fn word(&mut self) -> Result<u32, String> {
        self.number()?.try_into().map_err(|_| "debug info of a unit has a wrong number".into())
    }
    /// The number of something that `n` of are known.
    fn one_of(&mut self, n: usize) -> Result<u32, String> {
        self.word().and_then(|k| if (k as usize) < n { Ok(k) } else { Err("debug info of a unit names what it does not have".into()) })
    }
    fn text(&mut self) -> Result<&'a str, String> {
        let k = self.number()? as usize;
        if k > 0 {
            return self.texts.get(k - 1).copied().ok_or_else(|| "debug info of a unit names a text that it does not have".into());
        }
        let n = self.number()? as usize;
        let (s, rest) = self.rest.split_at_checked(n).ok_or("debug info of a unit ends early")?;
        self.rest = rest;
        let s = std::str::from_utf8(s).map_err(|e| e.to_string())?;
        self.texts.push(s);
        Ok(s)
    }
    fn within(&mut self) -> Result<Within, String> {
        Ok(match self.word()? {
            0 => Within::Unit,
            n if n % 2 == 1 => Within::Space(n / 2),
            n => Within::Type(n / 2 - 1),
        })
    }
    fn maybe(&mut self) -> Result<Option<u64>, String> {
        Ok(self.number()?.checked_sub(1))
    }
    fn big(&mut self) -> Result<u128, String> {
        Ok(self.number()? as u128 | (self.number()? as u128) << 64)
    }
    fn many<T>(&mut self, mut one: impl FnMut(&mut Self) -> Result<T, String>) -> Result<Vec<T>, String> {
        (0..self.number()?).map(|_| one(self)).collect()
    }
    fn name(&mut self) -> Result<Name, String> {
        self.text().map(Name::from)
    }
    fn member(&mut self) -> Result<Member, String> {
        Ok(Member { name: self.name()?, ty: self.word()?, at: self.number()? })
    }
    fn kind(&mut self) -> Result<Type, String> {
        let (name, within) = (self.name()?, self.within()?);
        let kind = match self.number()? {
            0 => TypeKind::Base { encoding: self.word()? as u8, size: self.word()? as u8 },
            1 => TypeKind::Pointer(self.word()?),
            2 => TypeKind::Routine { result: self.maybe()?.map(|n| n as u32), arguments: self.many(|i| i.word())? },
            3 => TypeKind::Array { of: self.word()?, count: if self.maybe()?.is_some() { Some(self.number()?) } else { None } },
            4 => {
                let (union, size) = (self.number()? != 0, self.number()?);
                let members = self.many(|i| i.member())?;
                let params = self.many(|i| Ok((i.name()?, i.word()?)))?;
                let how = self.number()?;
                let variants = if how == 0 { None } else {
                    let tag = if how > 2 { Some(self.member()?) } else { None };
                    Some(Variants { tag, signed: how % 2 == 0, all: self.many(|i| Ok((i.name()?, if i.maybe()?.is_some() { Some(i.big()?) } else { None }, i.word()?)))? })
                };
                TypeKind::Fields { union, size, members, params, variants }
            }
            5 => TypeKind::Enumeration { of: self.word()?, size: self.number()?, signed: self.number()? != 0, names: self.many(|i| Ok((i.name()?, i.big()?)))? },
            6 => TypeKind::Table { of: self.word()?, size: self.number()?, members: self.many(|i| i.member())? },
            _ => return Err("debug info of a unit has a type of no kind".into()),
        };
        Ok(Type { name, within, kind })
    }
}

/// Types that say the same become one, the first of them. Types name each other, also in circles, so they start as one where all but the
/// names of others is equal, and part as long as something that they name has parted.
fn merge(types: &[Type]) -> Vec<u32> {
    let mut number: FxHashMap<Vec<u8>, u32> = Default::default();
    let mut class: Vec<u32> = Vec::with_capacity(types.len());
    for t in types {
        let mut bare = t.clone();
        bare.renumber(|_| 0);
        let mut o = Out::default();
        o.kind(&bare);
        let next = number.len() as u32;
        class.push(*number.entry(o.bytes).or_insert(next));
    }
    let mut classes = number.len();
    loop {
        let mut number: FxHashMap<Vec<u32>, u32> = Default::default();
        let new: Vec<u32> = types.iter().zip(&class).map(|(t, &c)| {
            let mut key = vec![c];
            t.refers(|n| key.push(class[n as usize]));
            let next = number.len() as u32;
            *number.entry(key).or_insert(next)
        }).collect();
        class = new;
        if number.len() == classes {
            return class;
        }
        classes = number.len();
    }
}

/// How the numbers of one unit became those of the program.
#[derive(Default)]
pub struct Told {
    /// Added to a place that is not 0, and how many there are.
    place: (u32, u32),
    /// By symbol, sorted.
    scopes: Vec<(u32, u32)>,
    /// As `place`, for what `Op::Watch` names.
    watched: (u32, u32),
    /// Static variables, by the unit's symbols.
    pub globals: Vec<(u32, Global)>,
}
impl Told {
    /// Gives a body the program's places. The scope of its function.
    pub fn place(&self, sym: u32, b: &mut Body) -> Result<Option<u32>, String> {
        for p in b.place.iter_mut().filter(|p| **p != 0) {
            if *p >= self.place.1 {
                return Err("a body has a place that its unit does not have".into());
            }
            *p += self.place.0;
        }
        for i in b.insts.iter_mut().filter(|i| i.op == Op::Watch) {
            if i.c >= self.watched.1 {
                return Err("a body names a variable that its unit does not have".into());
            }
            i.c += self.watched.0;
        }
        Ok(self.scopes.binary_search_by_key(&sym, |s| s.0).ok().map(|k| self.scopes[k].1))
    }
}

/// Joins what the units say. Each crate was compiled in its own directory, and there is one for the program: the last unit's, which is of the
/// crate that is linked. The files of the others get their directory in front.
pub fn read(units: &[&[u8]], u: &mut Unit) -> Result<Vec<Told>, String> {
    let mut heads = vec![];
    for bytes in units {
        let mut i = In { rest: bytes, texts: vec![] };
        heads.push(if bytes.is_empty() { None } else { Some((i.word()? as u8, [i.text()?, i.text()?, i.text()?], i)) });
    }
    let Some((version, [producer, name, own])) = heads.iter().rev().flatten().next().map(|h| (h.0, h.1)) else { return Ok(units.iter().map(|_| Told::default()).collect()) };
    u.debug = Some((version, [producer.to_string(), name.to_string(), own.to_string()]));
    u.places.push(Place { scope: 0, inlined_at: 0, line: 0, column: 0 });
    let mut files: FxHashMap<(&str, &str), Arc<str>> = Default::default();
    let mut routines: FxHashMap<_, Arc<Routine>> = Default::default();
    let mut spaces: FxHashMap<(&str, Within), u32> = Default::default();
    // Namespaces and types of all units first: a type is known only when all are. For each unit how its numbers became those in `types`.
    let (mut types, mut maps) = (vec![], vec![]);
    for (_, _, i) in heads.iter_mut().flatten() {
        let mut named = FxHashMap::default();
        for _ in 0..i.number()? {
            named.insert(i.word()?, (i.text()?, i.within()?));
        }
        // A namespace is the same in every unit. One stands in another, never in itself.
        let mut order: Vec<u32> = named.keys().copied().collect();
        order.sort_unstable();
        let mut space_of: FxHashMap<u32, u32> = Default::default();
        while !order.is_empty() {
            let before = order.len();
            order.retain(|n| {
                let (name, within) = named[n];
                let within = match within {
                    Within::Space(n) => match space_of.get(&n) { Some(n) => Within::Space(*n), None => return true },
                    Within::Type(_) => return true,
                    Within::Unit => within,
                };
                let new = *spaces.entry((name, within)).or_insert_with(|| {
                    u.spaces.push((u.spaces.len() as u32, Arc::new(Space { name: Name::from(name), within })));
                    u.spaces.len() as u32 - 1
                });
                space_of.insert(*n, new);
                false
            });
            if order.len() == before {
                return Err("a namespace of a unit stands nowhere".into());
            }
        }
        let (first, mut type_of) = (types.len(), FxHashMap::default());
        for _ in 0..i.number()? {
            type_of.insert(i.word()?, types.len() as u32);
            types.push(i.kind()?);
        }
        let mut known = true;
        for t in &mut types[first..] {
            if let Within::Space(n) = t.within {
                t.within = Within::Space(space_of.get(&n).copied().unwrap_or_else(|| { known = false; 0 }));
            }
            t.renumber(|n| type_of.get(&n).copied().unwrap_or_else(|| { known = false; 0 }));
        }
        if !known {
            return Err("a type of a unit names what the unit does not have".into());
        }
        maps.push((space_of, type_of));
    }
    let class = merge(&types);
    for (mut t, &c) in types.into_iter().zip(&class) {
        if c as usize == u.types.len() {
            t.renumber(|n| class[n as usize]);
            u.types.push((c, Arc::new(t)));
        }
    }
    let mut maps = maps.into_iter();
    let mut all = vec![];
    for h in heads {
        let Some((_, [_, _, directory], mut i)) = h else {
            all.push(Told::default());
            continue;
        };
        let (space_of, type_of) = maps.next().unwrap();
        let ty = |n: u32| type_of.get(&n).map(|n| class[*n as usize]).ok_or_else(|| String::from("a unit names a type that it does not have"));
        let inside = |w: Within| Ok::<_, String>(match w {
            Within::Unit => w,
            Within::Space(n) => Within::Space(*space_of.get(&n).ok_or("a unit names a namespace that it does not have")?),
            Within::Type(n) => Within::Type(ty(n)?),
        });
        let mut file = |path| files.entry((directory, path)).or_insert_with(|| below(own, directory, path).into()).clone();
        let (first, count) = (u.scopes.len() as u32, i.number()? as usize);
        for _ in 0..count {
            let s = match i.number()? {
                1 => Scope::Block { parent: i.one_of(count)? + first },
                3 => Scope::File { parent: i.one_of(count)? + first, file: file(i.text()?) },
                kind => {
                    let (name, short, file, line, within) = (i.text()?, i.text()?, file(i.text()?), i.word()?, inside(i.within()?)?);
                    let result = i.maybe()?.map(|n| ty(n as u32)).transpose()?;
                    let params = i.many(|i| Ok((i.name()?, ty(i.word()?)?)))?;
                    let key = (name, short, file.as_ptr(), line, kind, within, result, params.iter().map(|p| (p.0.text, p.1)).collect::<Vec<_>>());
                    let new = || Arc::new(Routine { name: object::keep(name), short: Name::from(short), file: file.clone(), line, within, result, params, main: kind & 2 != 0, external: kind & 4 != 0 });
                    Scope::Function(routines.entry(key).or_insert_with(new).clone())
                }
            };
            u.scopes.push(s);
        }
        // Entry 0 is there already, so place 1 of this unit gets the number of the next one.
        let (before, n) = (u.places.len() as u32 - 1, i.number()? as usize);
        let up = |p: u32| if p == 0 { 0 } else { p + before };
        for _ in 1..n {
            let (scope, inlined_at) = (i.one_of(count)? + first, up(i.one_of(n)?));
            u.places.push(Place { scope, inlined_at, line: i.word()?, column: i.word()? });
        }
        let mut scopes = i.many(|i| Ok((i.word()?, i.one_of(count)? + first)))?;
        scopes.sort_unstable();
        let own_variables = u.variables.len() as u32;
        let new = i.many(|i| Ok(Variable { name: Symbol::intern(i.text()?), ty: ty(i.word()?)?, scope: i.one_of(count)? + first, argument: i.word()?, line: i.word()? }))?;
        let variables = new.len();
        u.variables.extend(new);
        let start = u.watched.len() as u32;
        let new = i.many(|i| {
            let (variable, inlined_at, offset) = (i.one_of(variables)? + own_variables, up(i.one_of(n)?), i.number()? as i64);
            let more = i.many(|i| i.number())?;
            Ok(Watched { variable, inlined_at, offset, more, part: if let Some(at) = i.maybe()? { Some((at, i.number()?)) } else { None } })
        })?;
        let watched = (start, new.len() as u32);
        u.watched.extend(new);
        let globals = i.many(|i| {
            let (sym, name, short, file, line, within, ty, how) = (i.word()?, i.text()?, i.name()?, file(i.text()?), i.word()?, inside(i.within()?)?, ty(i.word()?)?, i.number()?);
            Ok((sym, Global { name: object::keep(name), short, file, line, within, ty, thread: how & 1 != 0, external: how & 2 != 0 }))
        })?;
        // Only a crate that is linked by itself has any.
        let scripts = i.text()?;
        if !scripts.is_empty() {
            u.scripts = scripts.into();
        }
        all.push(Told { place: (before, n as u32), scopes, watched, globals });
    }
    Ok(all)
}

/// A path of a crate whose directory is `from`, for a program whose directory is `to`.
fn below(to: &str, from: &str, path: &str) -> String {
    // Names such as `<anon>` are no paths, but stock's reader joins them all the same.
    if from == to || from.is_empty() || path.starts_with('/') { path.into() } else { format!("{}/{path}", from.trim_end_matches('/')) }
}
