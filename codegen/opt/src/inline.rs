//! Calls become the bodies that they call. One walk over the caller writes the new body; the callee's blocks land where the call stood.
//! Source: our own. The starting limits are the documented defaults of LLVM's options (-inline-threshold=225, -inlinehint-threshold=325,
//! -inline-cold-callsite-threshold=45, 5 per instruction), to be replaced by measurements.
use crate::origin::{Known, Map, Own};
use crate::tidy::{Out, plant};
use form::*;

/// What a unit knows about a function that it can call.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Wish {
    #[default]
    None,
    Hint,
    Always,
    Never,
}

/// Numbers about a finished body, from one scan.
#[derive(Clone, Default, Debug)]
pub struct Card {
    pub weight: u32,
    /// Instructions on vectors among them.
    pub vectors: u32,
    pub returns: u32,
    /// The only return stands in the last block.
    pub ends: bool,
    /// An exception can leave it.
    pub throws: bool,
    resumes: bool,
    /// By parameter: instructions that go if it is a constant, and if it is the address of the caller's slot.
    gains: Vec<(u16, u16)>,
    unmarked: Vec<u32>,
    pub usable: bool,
}

/// A call and what it makes the caller save, beside its arguments. LLVM documents 25 for the call and 5 for each instruction.
pub(crate) const CALL: u32 = 6;
/// Instructions without a cost of their own. An address is part of the access that uses it, and the upper half of a register is there or
/// zero after nearly every instruction.
pub(crate) fn free(i: &Inst) -> bool {
    i.op == Op::Offset || i.op == Op::Trunc && i.ty.is_int() || i.op == Op::ZExt && i.from().bytes() == 4 || matches!(i.op, Op::Param | Op::Second | Op::Same | Op::Live | Op::Dead | Op::Watch | Op::SlotAddr | Op::Never | Op::Return)
}
pub fn unwinds(b: &Body, i: &Inst, quiet: &dyn Fn(u64) -> bool) -> bool {
    b.sig(i).flags & NO_UNWIND == 0 && !direct(b, i).is_some_and(quiet)
}
pub fn direct(b: &Body, i: &Inst) -> Option<u64> {
    match i.a.kind() {
        Kind::Sym(s) => match b.syms[s as usize] {
            Sym::Global(g) => Some(g),
            _ => None,
        },
        _ => None,
    }
}

impl Card {
    pub fn of(b: &Body, quiet: &dyn Fn(u64) -> bool) -> Card {
        let own = &b.sigs[0];
        let mut c = Card { gains: vec![(0, 0); own.args as usize], usable: own.flags & VARIADIC == 0 && !b.is_template(), ..Default::default() };
        let mut marked = vec![false; b.slots.len()];
        let mut used = vec![false; b.slots.len()];
        for (k, q) in b.blocks.iter().enumerate() {
            for i in &b.insts[q.start as usize..q.end as usize] {
                let param = |r: Ref| matches!(r.kind(), Kind::Value(v) if v < own.args as u32).then_some(r.0 as usize);
                c.vectors += i.ty.bytes().ge(&16) as u32;
                match i.op {
                    Op::Live => marked[i.c as usize] = true,
                    Op::SlotAddr => used[i.c as usize] = true,
                    Op::Return => {
                        c.returns += 1;
                        c.ends = k + 1 == b.blocks.len();
                    }
                    Op::Resume => (c.throws, c.resumes) = (true, true),
                    Op::Call => c.throws |= unwinds(b, i, quiet),
                    Op::Load | Op::Store => {
                        if let Some(p) = param(i.a) {
                            c.gains[p].1 += 1;
                        }
                    }
                    Op::Copy => {
                        for p in [i.a, i.b].into_iter().filter_map(param) {
                            c.gains[p].1 += 2;
                        }
                    }
                    Op::Cmp | Op::Select => {
                        if let Some(p) = param(i.a) {
                            c.gains[p].0 += 2;
                        }
                    }
                    Op::Branch | Op::Switch => {
                        if let Some(p) = param(i.a) {
                            c.gains[p].0 += 6;
                        }
                    }
                    _ => {}
                }
                if matches!(i.op, Op::Call | Op::Invoke) {
                    if let Some(p) = param(i.a) {
                        c.gains[p].0 += 30;
                    }
                    c.weight += CALL + b.sig(i).args as u32;
                } else if !free(i) {
                    c.weight += 1;
                }
            }
        }
        c.ends &= c.returns == 1;
        c.unmarked = (0..b.slots.len() as u32).filter(|&s| used[s as usize] && !marked[s as usize]).collect();
        c
    }
    /// What is left of it at this call, in instructions; below zero if the program gets smaller.
    pub fn price(&self, b: &Body, call: &Inst, args: &[u32]) -> i32 {
        let mut n = self.weight as i32 - CALL as i32 - args.len() as i32;
        for (&a, g) in args.iter().zip(&self.gains) {
            n -= match Ref(a).kind() {
                Kind::Value(v) => match b.insts[v as usize].op {
                    Op::SlotAddr => g.1 as i32,
                    _ => 0,
                },
                _ => g.0 as i32,
            };
        }
        let _ = call;
        n
    }
}

pub fn args_of<'a>(b: &'a Body, i: &Inst) -> &'a [u32] {
    let l = b.list(i.c);
    if i.op == Op::Call { l } else { &l[1..1 + l[0] as usize] }
}

#[derive(Clone, Copy, Default)]
struct Base {
    consts: u32,
    syms: u32,
    slots: u32,
    types: u32,
    sigs: u32,
    facts: u32,
    labels: u32,
}
impl Base {
    fn add(&self, r: Ref) -> Ref {
        match r.kind() {
            Kind::Const(c) => Ref::constant(c + self.consts),
            Kind::Sym(s) => Ref::sym(s + self.syms),
            _ => r,
        }
    }
}

/// Where an exception goes that leaves the callee.
#[derive(Clone)]
struct Landing {
    block: u32,
    args: Vec<u32>,
    kind: u8,
}

#[derive(Default)]
pub struct Inline {
    origin: Map,
    map: Vec<Ref>,
    inner: Vec<Ref>,
    /// Number of the block that a label became. Labels 0.. are the caller's blocks.
    labels: Vec<u32>,
    /// Words of `lists` that hold a label.
    fix: Vec<u32>,
    split: Vec<u32>,
}

fn take(_b: &Body, base: &Base, map: &[Ref], r: Ref) -> Ref {
    match r.kind() {
        Kind::Value(v) if r != Ref::NONE => {
            
            map[v as usize]
        }
        _ if r == Ref::NONE => r,
        _ => base.add(r),
    }
}

impl Inline {
    fn label(&mut self) -> u32 {
        self.labels.push(u32::MAX);
        self.labels.len() as u32 - 1
    }
    fn begin(&mut self, out: &mut Body, label: u32, cold: bool, landing: u8) {
        self.labels[label as usize] = out.begin(cold, false);
        out.blocks.last_mut().unwrap().landing = landing;
    }
    /// A copy of `i` with operands, tables and labels of the new body.
    fn copy(&mut self, b: &Body, i: &Inst, base: &Base, inner: bool, out: &mut Body) -> Inst {
        let map = if inner { &self.inner } else { &self.map };
        let mut i = *i;
        let [x, y, z] = i.op.operands();
        if x {
            i.a = take(b, base, map, i.a);
        }
        if y {
            i.b = take(b, base, map, i.b);
        }
        if z {
            i.c = take(b, base, map, Ref(i.c)).0;
        }
        match i.op {
            Op::SlotAddr | Op::Live | Op::Dead => i.c += base.slots,
            Op::Call | Op::Invoke => i.b = Ref::int((i.b.0 & 0x3fff_ffff) as i64 + base.sigs as i64).unwrap(),
            op if op.typed() => i.c += base.types,
            _ => {}
        }
        if i.op.has_list() {
            let l = b.list(i.c);
            let at = out.lists.len() as u32;
            out.lists.push(l.len() as u32);
            out.lists.extend_from_slice(l);
            b.list_operands(&i, |k| out.lists[at as usize + 1 + k] = take(b, base, map, Ref(l[k])).0);
            b.list_blocks(&i, |k| {
                out.lists[at as usize + 1 + k] = l[k] + base.labels;
                self.fix.push(at + 1 + k as u32);
            });
            i.c = at;
        }
        i
    }
    fn jump(&mut self, out: &mut Body, label: u32, first: &[Ref], rest: &[u32], place: u32) {
        let at = out.lists.len() as u32;
        out.lists.extend([2 + first.len() as u32 + rest.len() as u32, label, (first.len() + rest.len()) as u32]);
        out.lists.extend(first.iter().map(|r| r.0));
        out.lists.extend_from_slice(rest);
        self.fix.push(at + 1);
        out.push(Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c: at }, place);
        out.end();
    }
    fn params(&mut self, out: &mut Body, types: impl Iterator<Item = Ty>, place: u32) -> [Ref; 2] {
        let mut r = [Ref::NONE; 2];
        for (k, ty) in types.enumerate() {
            r[k] = out.push(Inst { op: Op::Param, ty, aux: 0, a: Ref::NONE, b: Ref::NONE, c: k as u32 }, place);
        }
        r
    }

    /// `pick` says what stands instead of the call number n. `quiet` are functions that never throw.
    /// Returns how many calls it replaced; if none, `out` is worthless.
    pub fn run<'a>(&mut self, b: &Body, out: &mut Body, pick: &mut dyn FnMut(&Body, u32, bool) -> Option<(&'a Body, &'a Card, &'a Own)>, quiet: &dyn Fn(u64) -> bool, known: Known, own: &mut Own) -> usize {
        let mut sites: Vec<(u32, &Body, &Card, &Own)> = vec![];
        let mut calm = false;
        for q in &b.blocks {
            let end = &b.insts[q.end as usize - 1];
            let cold = q.cold != 0 || q.landing != 0 || matches!(end.op, Op::Never | Op::Resume | Op::Trap);
            for v in q.start..q.end {
                let i = &b.insts[v as usize];
                if !matches!(i.op, Op::Call | Op::Invoke) {
                    continue;
                }
                match pick(b, v, cold) {
                    // AVX in a function that runs without the test for it stops the program on old processors.
                    Some((c, card, from)) if fits(b, i, c) && card.usable && (c.needs & !b.needs == 0 || plant(44)) => sites.push((v, c, card, from)),
                    _ => calm |= i.op == Op::Invoke && direct(b, i).is_some_and(quiet),
                }
            }
        }
        if sites.is_empty() && !calm {
            return 0;
        }
        crate::pick::tables(b, out);
        if out.facts.is_empty() {
            out.facts.push(Fact::default());
        }
        self.map.clear();
        self.map.resize(b.insts.len(), Ref::NONE);
        self.labels.clear();
        self.labels.resize(b.blocks.len(), u32::MAX);
        self.fix.clear();
        self.split.clear();
        self.split.resize(b.blocks.len(), u32::MAX);
        for (v, _, card, _) in &sites {
            let i = &b.insts[*v as usize];
            if i.op == Op::Invoke && card.resumes {
                let l = landing_of(b, i).0 as usize;
                if self.split[l] == u32::MAX {
                    self.split[l] = self.label();
                }
            }
        }
        let base = Base::default();
        let mut next = sites.iter().peekable();
        for (k, q) in b.blocks.iter().enumerate() {
            self.begin(out, k as u32, q.cold != 0, q.landing);
            let split = self.split[k];
            if split != u32::MAX {
                let types: Vec<(Ty, u32)> = (q.start..q.start + q.params as u32).map(|v| (b.insts[v as usize].ty, v)).collect();
                let all: Vec<u32> = types.iter().map(|&(ty, v)| out.push(Inst { op: Op::Param, ty, ..b.insts[v as usize] }, b.place[v as usize]).0).collect();
                self.jump(out, split, &[], &all, b.place[q.start as usize]);
                self.begin(out, split, q.cold != 0, 0);
            }
            let mut v = q.start;
            while v < q.end {
                let i = b.insts[v as usize];
                let place = b.place[v as usize];
                if i.op == Op::Same {
                    self.map[v as usize] = take(b, &base, &self.map, i.a);
                    v += 1;
                    continue;
                }
                if let Some(&(_, c, card, from)) = next.next_if(|s| s.0 == v) {
                    let r = self.graft(b, &i, c, card, q.cold != 0, out, place, quiet, known, from, own);
                    self.map[v as usize] = r[0];
                    if i.op == Op::Call && v + 1 < q.end && b.insts[v as usize + 1].op == Op::Second {
                        self.map[v as usize + 1] = r[1];
                        v += 1;
                    }
                    v += 1;
                    continue;
                }
                if i.op == Op::Invoke && direct(b, &i).is_some_and(quiet) {
                    // It cannot throw: an ordinary call, then a jump.
                    let args: Vec<u32> = args_of(b, &i).iter().map(|&a| take(b, &base, &self.map, Ref(a)).0).collect();
                    let l = out.add_list(&args);
                    let s = *b.sig(&i);
                    let types: Vec<Ty> = b.sig_results(&s).iter().map(|a| a.ty).collect();
                    let callee = take(b, &base, &self.map, i.a);
                    let x = out.push(Inst { op: Op::Call, ty: types.first().map_or(Ty::None, |t| *t), aux: 0, a: callee, b: i.b, c: l }, place);
                    let mut r = vec![x; types.len().min(1)];
                    if types.len() == 2 {
                        r.push(out.push(Inst { op: Op::Second, ty: types[1], aux: 0, a: x, b: Ref::NONE, c: 0 }, place));
                    }
                    let (to, rest) = self.normal(b, &i);
                    self.jump(out, to, &r, &rest, place);
                    v += 1;
                    continue;
                }
                let n = self.copy(b, &i, &base, false, out);
                let new = out.push(n, place);
                self.map[v as usize] = new;
                if let Some(&f) = b.fact_of.get(v as usize) && f != 0 {
                    out.fact_of.resize(new.0 as usize, 0);
                    out.fact_of.push(f);
                }
                v += 1;
            }
            if out.blocks.last().unwrap().end <= out.blocks.last().unwrap().start {
                out.end();
            }
        }
        for &w in &self.fix {
            let l = &mut out.lists[w as usize];
            *l = self.labels[*l as usize];
        }
        if out.fact_of.is_empty() {
            out.facts.clear();
        } else {
            out.fact_of.resize(out.insts.len(), 0);
        }
        sites.len().max(1)
    }
    /// The normal edge of an invoke of the caller, with its arguments in the new body.
    fn normal(&self, b: &Body, i: &Inst) -> (u32, Vec<u32>) {
        let l = b.list(i.c);
        let k = 1 + l[0] as usize;
        (l[k], l[k + 2..][..l[k + 1] as usize].iter().map(|&a| take(b, &Base::default(), &self.map, Ref(a)).0).collect())
    }

    fn graft(&mut self, b: &Body, site: &Inst, c: &Body, card: &Card, cold: bool, out: &mut Body, place: u32, quiet: &dyn Fn(u64) -> bool, known: Known, from: &Own, list: &mut Own) -> [Ref; 2] {
        let base = Base {
            consts: out.consts.len() as u32,
            syms: out.syms.len() as u32,
            slots: out.slots.len() as u32,
            types: out.types.len() as u32,
            sigs: out.sigs.len() as u32,
            facts: out.facts.len() as u32,
            labels: self.labels.len() as u32,
        };
        out.consts.extend_from_slice(&c.consts);
        out.syms.extend_from_slice(&c.syms);
        out.slots.extend_from_slice(&c.slots);
        out.types.extend_from_slice(&c.types);
        let first = out.args.len() as u32;
        out.args.extend_from_slice(&c.args);
        out.sigs.extend(c.sigs.iter().map(|s| Sig { first: s.first + first, ..*s }));
        out.facts.extend_from_slice(&c.facts);
        self.labels.resize(self.labels.len() + c.blocks.len(), u32::MAX);

        let own = c.sigs[0];
        self.inner.clear();
        self.inner.resize(c.insts.len(), Ref::NONE);
        for (k, (&a, want)) in args_of(b, site).iter().zip(c.sig_args(&own)).enumerate() {
            let mut a = take(b, &Base::default(), &self.map, Ref(a));
            if want.how == How::Stack {
                // The callee owns the copy that a real call would have made.
                let s = out.slots.len() as u32;
                out.slots.push(Slot { size: Const::Bits(want.size as u64), align: Const::Bits(1 << want.align) });
                let mut o = Out { body: out, place };
                o.push(Op::Live, Ty::None, 0, Ref::NONE, Ref::NONE, s);
                let to = o.push(Op::SlotAddr, Ty::Ptr, 0, Ref::NONE, Ref::NONE, s);
                let n = o.int(want.size as u64, 8);
                o.push(Op::Copy, Ty::None, 0, to, a, n.0);
                a = to;
            } else if want.ty == Ty::Ptr {
                a = Out { body: out, place }.address(a);
            }
            self.inner[k] = a;
        }
        for &s in &card.unmarked {
            out.push(Inst { op: Op::Live, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c: s + base.slots }, place);
        }
        let landing = (site.op == Op::Invoke).then(|| {
            let (block, args) = landing_of(b, site);
            Landing { block, args: args.iter().map(|&a| take(b, &Base::default(), &self.map, Ref(a)).0).collect(), kind: b.blocks[block as usize].landing }
        });
        let normal = (site.op == Op::Invoke).then(|| self.normal(b, site));
        let results: Vec<Ty> = c.sig_results(&own).iter().map(|a| a.ty).collect();
        // Where the caller goes on, unless it simply continues in the last block.
        let after = if normal.is_none() && !card.ends { Some(self.label()) } else { None };
        let mut answer = [Ref::NONE; 2];
        let mut origin = std::mem::take(&mut self.origin);
        origin.clear();
        let mut last = (0, place);
        for (k, q) in c.blocks.iter().enumerate() {
            if k > 0 {
                // The search for a handler must stop where the way out of the callee leads to one.
                let kind = match &landing {
                    Some(l) if q.landing != 0 => q.landing.max(l.kind),
                    _ => q.landing,
                };
                self.begin(out, base.labels + k as u32, cold || q.cold != 0, kind);
            }
            let mut v = q.start + if k == 0 { q.params as u32 } else { 0 };
            while v < q.end {
                let i = c.insts[v as usize];
                if c.place[v as usize] != last.0 {
                    last = (c.place[v as usize], origin.place(known, from, list, c.place[v as usize], place));
                }
                let at = last.1;
                let one = v;
                v += 1;
                match i.op {
                    Op::Same => {
                        self.inner[one as usize] = take(c, &base, &self.inner, i.a);
                        continue;
                    }
                    Op::Return => {
                        for &s in &card.unmarked {
                            out.push(Inst { op: Op::Dead, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c: s + base.slots }, at);
                        }
                        let mut r: Vec<Ref> = c.list(i.c).iter().map(|&r| take(c, &base, &self.inner, Ref(r))).collect();
                        if let Some((to, rest)) = &normal {
                            self.jump(out, *to, &r, rest, at);
                        } else if card.returns == 1 {
                            for (x, &ty) in r.iter_mut().zip(&results) {
                                if ty == Ty::Ptr {
                                    *x = Out { body: out, place: at }.address(*x);
                                }
                            }
                            answer[..r.len()].copy_from_slice(&r);
                            if let Some(l) = after {
                                self.jump(out, l, &[], &[], at);
                            }
                        } else {
                            self.jump(out, after.unwrap(), &r, &[], at);
                        }
                        continue;
                    }
                    Op::Resume if landing.is_some() => {
                        let l = landing.as_ref().unwrap();
                        let x = take(c, &base, &self.inner, i.a);
                        let to = self.split[l.block as usize];
                        self.jump(out, to, &[x], &l.args, at);
                        continue;
                    }
                    Op::Call if landing.is_some() && unwinds(c, &i, quiet) => {
                        let l = landing.as_ref().unwrap();
                        let next = self.label();
                        let args = c.list(i.c);
                        let at_list = out.lists.len() as u32;
                        out.lists.extend([1 + args.len() as u32 + 4 + l.args.len() as u32, args.len() as u32]);
                        out.lists.extend(args.iter().map(|&a| take(c, &base, &self.inner, Ref(a)).0));
                        self.fix.push(out.lists.len() as u32);
                        out.lists.extend([next, 0]);
                        self.fix.push(out.lists.len() as u32);
                        out.lists.extend([l.block, l.args.len() as u32]);
                        out.lists.extend_from_slice(&l.args);
                        let types: Vec<Ty> = c.sig_results(c.sig(&i)).iter().map(|a| a.ty).collect();
                        let sig = Ref::int((i.b.0 & 0x3fff_ffff) as i64 + base.sigs as i64).unwrap();
                        let callee = take(c, &base, &self.inner, i.a);
                        out.push(Inst { op: Op::Invoke, ty: Ty::None, aux: types.len() as u16, a: callee, b: sig, c: at_list }, at);
                        out.end();
                        self.begin(out, next, cold || q.cold != 0, 0);
                        let r = self.params(out, types.into_iter(), at);
                        self.inner[one as usize] = r[0];
                        if v < q.end && c.insts[v as usize].op == Op::Second {
                            self.inner[v as usize] = r[1];
                            v += 1;
                        }
                        continue;
                    }
                    _ => {}
                }
                let mut n = self.copy(c, &i, &base, true, out);
                if i.op == Op::Watch {
                    n.c = origin.watch(known, from, list, i.c, place);
                }
                let new = out.push(n, at);
                self.inner[one as usize] = new;
                if let Some(&f) = c.fact_of.get(one as usize) && f != 0 {
                    out.fact_of.resize(new.0 as usize, 0);
                    out.fact_of.push(f + base.facts);
                }
                if i.op.ends_block() {
                    out.end();
                }
            }
        }
        if let Some(l) = after {
            self.begin(out, l, cold, 0);
            if card.returns != 1 {
                answer = self.params(out, results.into_iter(), place);
            }
        }
        self.origin = origin;
        answer
    }
}

fn landing_of<'a>(b: &'a Body, i: &Inst) -> (u32, &'a [u32]) {
    let l = b.list(i.c);
    let k = 1 + l[0] as usize;
    let k = k + 2 + l[k + 1] as usize;
    (l[k], &l[k + 2..][..l[k + 1] as usize])
}

/// Both sides must agree about every machine value; a call through a changed type may not.
fn fits(b: &Body, i: &Inst, c: &Body) -> bool {
    let (s, t) = (b.sig(i), &c.sigs[0]);
    let same = |x: &[Arg], y: &[Arg]| x.len() == y.len() && x.iter().zip(y).all(|(x, y)| (x.ty, x.how, x.size) == (y.ty, y.how, y.size));
    s.conv == t.conv && same(b.sig_args(s), c.sig_args(t)) && same(b.sig_results(s), c.sig_results(t))
}
