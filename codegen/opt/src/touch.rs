//! Can two accesses to memory touch each other, and what may a call do to memory? Answers from what rustc promises about pointers and
//! from the finished bodies of callees. "No" is a promise, "yes" means not proved. Sources: provenance as in the documentation of
//! `std::ptr` (a comparison of addresses gives nobody access); one root per pointer and where it goes, as in Andersen's thesis (1994)
//! cut down to one scan in block order; the rest is our own.
use crate::tidy::plant;
use form::touch::{Place, places};
use form::*;

/// Somebody whom this scan does not follow may read the object, or write it.
const READ: u8 = 1;
const WRITE: u8 = 2;
const BOTH: u8 = READ | WRITE;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Root {
    /// A constant as an address: null, or that of something without a size.
    Nothing,
    Slot(u32),
    /// What an allocator just returned.
    Fresh(u32),
    /// A parameter of the function that nothing else points to (rustc's `noalias`).
    Alone(u32),
    /// Any other parameter of the function.
    Param(u32),
    Sym(u32),
    /// Loaded, returned, joined or computed. Merging two unknowns gives no new information.
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Object {
    Slot(u32),
    Alone(u32),
}
fn object(r: Root) -> Option<Object> {
    match r {
        Root::Slot(s) => Some(Object::Slot(s)),
        Root::Alone(v) => Some(Object::Alone(v)),
        _ => None,
    }
}

/// One scan of a body answers any number of questions about it. After a change, scan again.
#[derive(Default)]
pub struct Touch {
    /// Of an integer: the object whose address it was made from.
    root: Vec<Root>,
    /// The nearest pointer from which only constant offsets lead here, and their sum.
    near: Vec<(u32, i64)>,
    /// By slot, and by value for the others: what may be done through copies of the address that this scan does not follow?
    slot_out: Vec<u8>,
    out: Vec<u8>,
    slot_value: Vec<u32>,
    /// What a call may do to an object that it gets, by number of the call.
    given: Vec<(Root, u8)>,
    ends: Vec<usize>,
    /// By parameter of a block: what the ways in so far agree on.
    joins: Vec<Option<Root>>,
    /// What is passed to a parameter of a block: value, parameter, and the end of the block that does it.
    passed: Vec<(u32, u32, u32)>,
    /// Parameters of loops that did not keep what the way in had promised.
    broken: Vec<bool>,
    own: u32,
    back: Vec<(u32, u32)>,
    /// Where a slot's address gets to somebody whom this scan does not follow: slot, the instruction that has it, and the one that does it.
    pub leaks: Vec<(u32, u32, u32)>,
    here: u32,
    at: u32,
    /// By slot: no instruction in front of this one runs after the address got out.
    known_from: Vec<u32>,
    /// The instruction that a question is about, or 0 for any.
    pub now: u32,
}

impl Touch {
    pub fn read(&mut self, b: &Body) {
        self.broken.clear();
        self.broken.resize(b.insts.len(), false);
        // The parameters of the first block are the function's, unless something jumps back to it.
        self.own = b.blocks.first().map_or(0, |q| q.params as u32);
        self.back.clear();
        if self.own != 0 || !b.slots.is_empty() {
            for (k, q) in b.blocks.iter().enumerate() {
                b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| {
                    if to == 0 {
                        self.own = 0;
                    }
                    if to as usize <= k {
                        self.back.push((q.end, b.blocks[to as usize].start));
                    }
                });
            }
        }
        // Each time at least one more parameter of a loop is given up; after a few times all are.
        let mut times = 0;
        while !self.scan(b, times > 3) {
            times += 1;
        }
        self.when(b);
    }
    /// Blocks stand in reverse postorder, so only a jump back leads from a leak to what stands in front of it.
    fn when(&mut self, b: &Body) {
        self.now = 0;
        self.known_from.clear();
        self.known_from.resize(b.slots.len(), u32::MAX);
        for &(s, v, _) in &self.leaks {
            let first = &mut self.known_from[s as usize];
            *first = (*first).min(v);
        }
        if self.leaks.is_empty() || self.back.is_empty() || plant(162) {
            return;
        }
        // From the last source on: a jump that starts behind the target of another one may be met later.
        for first in self.known_from.iter_mut().filter(|f| **f != u32::MAX) {
            while let Some(&(_, to)) = self.back.iter().find(|e| e.0 > *first && e.1 < *first) {
                *first = to;
            }
        }
    }
    fn scan(&mut self, b: &Body, careful: bool) -> bool {
        let n = b.insts.len();
        self.root.clear();
        self.root.reserve(n);
        self.near.clear();
        self.near.reserve(n);
        self.given.clear();
        self.ends.clear();
        self.ends.reserve(n + 1);
        self.ends.push(0);
        self.leaks.clear();
        self.passed.clear();
        self.out.clear();
        self.out.resize(n, 0);
        self.joins.clear();
        self.joins.resize(n, None);
        self.slot_out.clear();
        self.slot_out.resize(b.slots.len(), 0);
        self.slot_value.clear();
        self.slot_value.resize(b.slots.len(), u32::MAX);
        let mut good = true;
        for (k, q) in b.blocks.iter().enumerate() {
            for v in q.start..q.end {
                self.inst(b, v);
            }
            b.edges(&b.insts[q.end as usize - 1], |to, args, before, _| {
                let first = b.blocks[to as usize].start + before;
                for (p, &a) in (first..).zip(args) {
                    let r = match Ref(a).kind() {
                        Kind::Value(v) => {
                            if !matches!(self.root[v as usize], Root::Nothing | Root::Sym(_) | Root::Unknown) {
                                self.passed.push((v, p, q.end - 1));
                            }
                            self.root[v as usize]
                        }
                        Kind::Sym(s) => Root::Sym(s),
                        _ => Root::Unknown,
                    };
                    if to as usize > k {
                        self.joins[p as usize] = Some(self.joins[p as usize].map_or(r, |o| join(o, r)));
                    } else if join(self.root[p as usize], r) != self.root[p as usize] && !plant(31) {
                        good &= std::mem::replace(&mut self.broken[p as usize], true);
                    }
                }
                // Blocks stand in reverse postorder, so a jump back is met after its target.
                if careful && to as usize <= k {
                    (b.blocks[to as usize].start..b.blocks[to as usize].start + b.blocks[to as usize].params as u32).for_each(|p| self.broken[p as usize] = true);
                }
            });
        }
        if !good {
            return false;
        }
        for k in 0..self.passed.len() {
            let (v, p, end) = self.passed[k];
            if self.root[p as usize] != self.root[v as usize] && !plant(32) {
                (self.here, self.at) = (v, end);
                self.keep(Ref::value(v), BOTH);
            }
        }
        true
    }
    fn inst(&mut self, b: &Body, v: u32) {
        let i = &b.insts[v as usize];
        (self.here, self.at) = (v, v);
        let (mut root, mut near) = (Root::Unknown, (v, 0));
        let mut keep = [true; 3];
        match i.op {
            Op::SlotAddr => {
                let first = &mut self.slot_value[i.c as usize];
                if *first == u32::MAX {
                    *first = v;
                }
                (root, near) = (Root::Slot(i.c), (*first, 0));
            }
            Op::Param if v < self.own => root = if b.fact(v).flags & ALONE != 0 { Root::Alone(v) } else { Root::Param(v) },
            _ if b.fact(v).flags & FRESH != 0 => root = Root::Fresh(v),
            Op::Param if !self.broken[v as usize] => root = self.joins[v as usize].unwrap_or(root),
            Op::Same => {
                keep[0] = false;
                if let Kind::Value(a) = i.a.kind() {
                    (root, near) = (self.root[a as usize], self.near[a as usize]);
                }
            }
            Op::Bits => match i.a.kind() {
                Kind::Value(a) if i.from() == Ty::Ptr && i.ty == Ty::I64 => {
                    keep[0] = false;
                    root = self.root[a as usize];
                }
                Kind::Int(_) if i.ty == Ty::Ptr => root = Root::Nothing,
                _ => {}
            },
            Op::Offset => {
                keep[0] = false;
                root = self.from(i.a);
                if let (Kind::Value(a), Kind::Int(k)) = (i.a.kind(), i.b.kind()) {
                    let (w, o) = self.near[a as usize];
                    near = (w, o.wrapping_add((k as i64) << i.aux).wrapping_add(i.c as i32 as i64));
                }
            }
            Op::Select => {
                let (x, y) = (self.from(i.b), self.from(Ref(i.c)));
                root = join(x, y);
                keep = [true, x != root, y != root];
            }
            // An address compared, or the distance within one object, leads nobody to it.
            Op::Cmp => keep = [false; 3],
            Op::Sub if self.from(i.a) == self.from(i.b) => keep = [false; 3],
            Op::Add | Op::Sub | Op::And if matches!(i.b.kind(), Kind::Int(_)) => {
                keep[0] = false;
                root = self.from(i.a);
            }
            Op::Load | Op::Set | Op::Copy | Op::Watch => keep = [false; 3],
            Op::Store | Op::Rmw | Op::CmpXchg => keep[0] = false,
            _ => {}
        }
        self.root.push(root);
        self.near.push(near);
        let [x, y, z] = i.op.operands();
        if x && keep[0] {
            self.keep(i.a, BOTH);
        }
        if y && keep[1] {
            self.keep(i.b, BOTH);
        }
        if z && keep[2] {
            self.keep(Ref(i.c), BOTH);
        }
        match i.op {
            Op::Call | Op::Invoke => {
                let l = b.list(i.c);
                let l = if i.op == Op::Call { l } else { &l[1..][..l[0] as usize] };
                let args = b.sig_args(b.sig(i));
                for (k, &r) in l.iter().enumerate() {
                    let (now, later) = args.get(k).filter(|_| args.len() == l.len()).map_or((BOTH, BOTH), does);
                    let Kind::Value(a) = Ref(r).kind() else { continue };
                    if now != 0 {
                        self.given.push((self.root[a as usize], now));
                    }
                    if !plant(33) {
                        self.keep(Ref(r), later);
                    }
                }
            }
            Op::Return => b.list(i.c).iter().for_each(|&r| self.keep(Ref(r), BOTH)),
            _ => {}
        }
        self.ends.push(self.given.len());
    }
    fn from(&self, r: Ref) -> Root {
        match r.kind() {
            Kind::Value(v) => self.root[v as usize],
            Kind::Sym(s) => Root::Sym(s),
            _ => Root::Unknown,
        }
    }
    fn keep(&mut self, r: Ref, how: u8) {
        if let Kind::Value(v) = r.kind() {
            match self.root[v as usize] {
                Root::Slot(s) if how != 0 => {
                    self.slot_out[s as usize] |= how;
                    self.leaks.push((s, self.here, self.at));
                }
                Root::Fresh(v) | Root::Alone(v) | Root::Param(v) => self.out[v as usize] |= how,
                _ => {}
            }
        }
    }

    /// The pointer that both offsets start from, if it is the same for `a` and `b`, and the two offsets from it.
    fn same_start(&self, a: Place, b: Place) -> Option<(i64, i64)> {
        match (a.at.kind(), b.at.kind()) {
            (Kind::Value(v), Kind::Value(w)) => {
                let ((p, x), (q, y)) = (self.near[v as usize], self.near[w as usize]);
                (p == q).then(|| (x.wrapping_add(a.offset), y.wrapping_add(b.offset)))
            }
            (Kind::Sym(s), Kind::Sym(t)) if s == t => Some((a.offset, b.offset)),
            _ => None,
        }
    }
    /// The slot that `r` leads into, if it is one.
    pub fn slot(&self, r: Ref) -> Option<u32> {
        match self.from(r) {
            Root::Slot(s) => Some(s),
            _ => None,
        }
    }
    /// How far `r` leads into its slot, if only constant steps do.
    pub fn steps(&self, r: Ref) -> Option<i64> {
        let Kind::Value(v) = r.kind() else { return None };
        let (w, at) = self.near[v as usize];
        matches!(self.root[v as usize], Root::Slot(s) if self.slot_value[s as usize] == w).then_some(at)
    }
    /// The slot, or the parameter that nothing else points to, that `r` leads into.
    pub fn object(&self, r: Ref) -> Option<Object> {
        object(self.from(r))
    }
    fn effects(&self, v: u32) -> &[(Root, u8)] {
        let Some(&[start, end, ..]) = self.ends.get(v as usize..) else { return &[] };
        &self.given[start..end]
    }
    /// The same as `given`, for every `Object`.
    pub fn gets(&self, v: u32) -> impl Iterator<Item = (Object, u8)> {
        self.effects(v).iter().filter_map(|&(root, flags)| Some((object(root)?, flags)))
    }
    /// The same as `out`, for whatever `r` leads to.
    pub fn stray(&self, r: Ref) -> u8 {
        self.unseen(self.from(r))
    }
    /// What anybody may do to slot `s` through copies of its address that this scan does not follow: 1 reads, 2 writes.
    pub fn out(&self, s: u32) -> u8 {
        self.slot_out[s as usize]
    }
    /// The slots that call `v` gets, with what it may do to each.
    pub fn given(&self, v: u32) -> impl Iterator<Item = (u32, u8)> {
        self.effects(v).iter().filter_map(|&(root, flags)| if let Root::Slot(s) = root { Some((s, flags)) } else { None })
    }
    /// The instruction `v` has become `r` and `by`.
    pub fn offset(&mut self, v: u32, r: Ref, by: i64) {
        self.root[v as usize] = self.from(r);
        self.near[v as usize] = match r.kind() {
            Kind::Value(a) => (self.near[a as usize].0, self.near[a as usize].1.wrapping_add(by)),
            _ => (v, 0),
        };
    }
    /// `false`: no byte that `write` writes is one that `read` reads. Both are meant with the values of one moment, so this says
    /// nothing about two rounds of a loop. It says nothing about calls either.
    pub fn may(&self, write: Place, read: Place) -> bool {
        if let Some((x, y)) = self.same_start(write, read) {
            let apart = |x: i64, n: u64, y: i64| n != 0 && x as i128 + n as i128 <= y as i128;
            return !(apart(x, write.size, y) || apart(y, read.size, x));
        }
        let (p, q) = (self.from(write.at), self.from(read.at));
        // What is read through an unknown pointer can be an object that somebody may still read; written, one that somebody may write.
        p == q || !(self.apart(p, q, READ) || self.apart(q, p, if plant(34) { 0 } else { WRITE }))
    }
    /// For two different roots, from the side of `p`. The access through `q` does `what`.
    fn apart(&self, p: Root, q: Root, what: u8) -> bool {
        match (p, q) {
            (Root::Slot(_) | Root::Fresh(_) | Root::Alone(_), Root::Nothing) => true,
            // Not there when the function began, and nobody else's.
            (Root::Slot(_) | Root::Fresh(_), Root::Slot(_) | Root::Fresh(_) | Root::Alone(_) | Root::Param(_) | Root::Sym(_)) => true,
            (Root::Alone(_), Root::Alone(_) | Root::Param(_) | Root::Sym(_)) => true,
            // Anything unknown can only be a copy of an address that got out.
            (Root::Slot(_) | Root::Fresh(_) | Root::Alone(_), Root::Unknown) => self.unseen(p) & what == 0,
            _ => false,
        }
    }
    /// What may be done to an object through copies of its address that this scan does not follow.
    fn unseen(&self, r: Root) -> u8 {
        match r {
            Root::Slot(s) if self.now != 0 && self.now < self.known_from[s as usize] => 0,
            Root::Slot(s) => self.slot_out[s as usize],
            Root::Fresh(v) | Root::Alone(v) => self.out[v as usize],
            _ => BOTH,
        }
    }
    /// May another thread write what `r` leads to, or a callee that did not get it?
    pub fn exposed(&self, r: Ref) -> bool {
        self.unseen(self.from(r)) & WRITE != 0
    }
    /// May the call `v` write what `r` leads to?
    pub fn changes(&self, v: u32, r: Ref) -> bool {
        let r = self.from(r);
        if self.unseen(r) & WRITE != 0 {
            return true;
        }
        self.effects(v).iter().any(|&(root, flags)| root == r && flags & WRITE != 0 && !plant(35))
    }

    /// What this body, scanned last, promises about the memory behind each of its parameters, as in `Arg::flags`.
    pub fn promises(&self, b: &Body, out: &mut Vec<u8>) {
        out.clear();
        let args = b.sig_args(&b.sigs[0]);
        if self.own as usize != args.len() || b.sigs[0].flags & VARIADIC != 0 {
            return;
        }
        out.extend((0..self.own as usize).map(|v| if args[v].ty == Ty::Ptr { self.out[v] } else { BOTH }));
        // From here on by bits: 4 is a write by the body itself or by one of its callees.
        let mut wrote = |r: Root| {
            if let Root::Param(v) | Root::Alone(v) = r && !plant(36) {
                out[v as usize] |= 4;
            }
        };
        for i in &b.insts {
            places(i, |p, writes| {
                if writes {
                    wrote(self.from(p.at));
                }
            });
        }
        self.given.iter().filter(|g| g.1 & WRITE != 0).for_each(|g| wrote(g.0));
        for f in out {
            let kept = match *f & BOTH {
                0 => NOT_KEPT | KEPT_TO_READ,
                READ => KEPT_TO_READ,
                _ => 0,
            };
            *f = kept | if *f & (4 | WRITE) == 0 { READ_ONLY } else { 0 };
        }
    }
}

fn join(a: Root, b: Root) -> Root {
    match (a, b) {
        _ if a == b => a,
        (Root::Nothing, r) | (r, Root::Nothing) => r,
        _ => Root::Unknown,
    }
}
/// What a callee may do to the memory behind an argument, during the call and after it.
fn does(a: &Arg) -> (u8, u8) {
    // The callee gets a copy.
    if a.how == How::Stack {
        return (READ, 0);
    }
    let now = if a.flags & READ_ONLY != 0 { READ } else { BOTH };
    let later = if a.flags & NOT_KEPT != 0 {
        0
    } else if a.flags & KEPT_TO_READ != 0 {
        READ
    } else {
        BOTH
    };
    (now, later)
}

#[test]
fn loaded_pointers_can_alias_without_restarting_the_loop() {
    let mut b = Body::default();
    let arg = Arg { ty: Ty::Ptr, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, NO_UNWIND, &[arg], &[]);
    let mut step = || {
        b.begin(false, false);
        let p = b.push(Inst { op: Op::Param, ty: Ty::Ptr, aux: 0, a: Ref::NONE, b: Ref::NONE, c: 0 }, 0);
        let next = b.push(Inst { op: Op::Load, ty: Ty::Ptr, aux: 0, a: p, b: Ref::NONE, c: 0 }, 0);
        let c = b.add_list(&[1, 1, next.0]);
        b.push(Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c }, 0);
        b.end();
        Place { at: next, offset: 0, size: 8 }
    };
    let (first, next) = (step(), step());
    form::verify::verify_final(&b).unwrap();
    let mut touch = Touch::default();
    touch.read(&b);
    assert!(touch.may(first, next));
    assert!(!touch.broken[b.blocks[1].start as usize]);
}
