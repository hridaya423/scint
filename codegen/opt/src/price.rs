//! What a call costs the caller once the callee knows the arguments of this call: numbers and addresses that are known go through the
//! body, ways that cannot be taken are left out, and a call through a table of functions that is known becomes a direct one. Nothing is
//! built. Source: the idea of a cost at the call site is LLVM's (its manual on -inline-threshold); the walk is our own, an optimistic
//! constant propagation in one pass over blocks in reverse postorder, which takes what comes from a jump back as unknown.
use crate::data::{Data, Found};
use crate::fold::{compare, two};
use crate::inline::{CALL, args_of, free};
use crate::tidy::{known, low};
use form::*;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum Know {
    /// No way in has come yet.
    #[default]
    Never,
    Int(u64),
    /// A symbol's address and a distance.
    At(Sym2, i64),
    /// Inside a slot of the caller: number of the argument.
    Slot(u32),
    No,
}
type Sym2 = u64;

#[derive(Default)]
pub struct Price {
    is: Vec<Know>,
    live: Vec<bool>,
    looped: Vec<bool>,
    saved: Vec<i32>,
}

/// A direct call has a chance to go too. LLVM's manual gives a call through a pointer that becomes known 100 of the 225.
const DIRECT: i32 = 20;

impl Price {
    /// In instructions like `Card::price`, and whether only one block of it runs.
    pub fn of(&mut self, b: &Body, call: &Inst, c: &Body, data: &Data) -> (i32, bool) {
        let args = args_of(b, call);
        let n = c.blocks.len();
        self.is.clear();
        self.is.resize(c.insts.len(), Know::Never);
        self.live.clear();
        self.live.resize(n, false);
        self.looped.clear();
        self.looped.resize(n, false);
        self.saved.clear();
        self.saved.resize(args.len(), 0);
        for (k, q) in c.blocks.iter().enumerate() {
            let looped = &mut self.looped;
            c.edges(&c.insts[q.end as usize - 1], |to, _, _, _| looped[to as usize] |= to as usize <= k);
        }
        for (k, &a) in args.iter().enumerate() {
            self.is[k] = match Ref(a).kind() {
                Kind::Sym(s) => match b.syms[s as usize] {
                    Sym::Global(g) => Know::At(g, 0),
                    _ => Know::No,
                },
                Kind::Value(v) => match b.insts[v as usize].op {
                    Op::SlotAddr => Know::Slot(k as u32),
                    _ => Know::No,
                },
                _ => known(b, Ref(a)).map_or(Know::No, Know::Int),
            };
        }
        self.live[0] = true;
        let (mut price, mut ran) = (-(CALL as i32) - args.len() as i32, 0);
        for k in 0..n {
            if !self.live[k] {
                continue;
            }
            ran += 1;
            let q = c.blocks[k];
            for v in q.start + q.params as u32..q.end - 1 {
                price += self.step(c, v, data);
            }
            price += self.end(c, k);
        }
        price -= self.saved.iter().filter(|&&s| s > 0).sum::<i32>();
        (price, ran == 1)
    }
    fn get(&self, c: &Body, r: Ref) -> Know {
        match r.kind() {
            Kind::Value(v) => self.is[v as usize],
            Kind::Sym(s) => match c.syms[s as usize] {
                Sym::Global(g) => Know::At(g, 0),
                _ => Know::No,
            },
            _ => known(c, r).map_or(Know::No, Know::Int),
        }
    }
    /// The slot has an address that somebody else sees, so it stays memory.
    fn seen(&mut self, x: Know) {
        if let Know::Slot(k) = x {
            self.saved[k as usize] = i32::MIN / 2;
        }
    }
    fn step(&mut self, c: &Body, v: u32, data: &Data) -> i32 {
        let i = &c.insts[v as usize];
        // Debug info changes no code, and a value that is lost has no operand.
        if i.op == Op::Watch {
            return 0;
        }
        let (x, y) = {
            let [p, q, _] = i.op.operands();
            (if p { self.get(c, i.a) } else { Know::No }, if q { self.get(c, i.b) } else { Know::No })
        };
        let n = i.ty.bytes();
        let mut cost = !free(i) as i32;
        let is = match (i.op, x, y) {
            (Op::Load, Know::Slot(k), _) => {
                self.saved[k as usize] += 1;
                Know::No
            }
            (Op::Store, _, _) => {
                self.seen(y);
                if let Know::Slot(k) = x {
                    self.saved[k as usize] += 1;
                }
                Know::No
            }
            (Op::Copy | Op::Set, _, _) => {
                for x in [x, y] {
                    if let Know::Slot(k) = x {
                        self.saved[k as usize] += 2;
                    }
                }
                Know::No
            }
            (Op::Load, Know::At(g, at), _) if i.aux & Mem::VOLATILE == 0 => match data.read(Sym::Global(g), at + i.c as i32 as i64, i.ty) {
                Some(Found::Number(x)) => Know::Int(x),
                Some(Found::Address(s, at)) => Know::At(s as u64, at as i64),
                None => Know::No,
            },
            (Op::Offset, x, Know::Int(y)) => {
                let by = (y << i.aux).wrapping_add(i.c as i32 as i64 as u64) as i64;
                match x {
                    Know::At(g, at) => Know::At(g, at.wrapping_add(by)),
                    Know::Slot(_) => x,
                    _ => Know::No,
                }
            }
            (Op::Same, x, _) => x,
            (Op::Cmp, Know::Int(x), Know::Int(y)) if !i.ty.is_float() && n <= 8 => Know::Int(compare(Cond::ALL[i.aux as usize], x, y, n) as u64),
            // No symbol and no slot stands at null.
            (Op::Cmp, Know::Slot(_), Know::Int(0)) if i.aux == Cond::Eq as u16 || i.aux == Cond::Ne as u16 => Know::Int((i.aux == Cond::Ne as u16) as u64),
            (Op::Select, Know::Int(x), _) => {
                cost = 0;
                self.get(c, if x & 1 != 0 { i.b } else { Ref(i.c) })
            }
            (Op::ZExt, Know::Int(x), _) => Know::Int(x & low(i.from().bytes())),
            (Op::Trunc, Know::Int(x), _) => Know::Int(x & low(n)),
            (op, Know::Int(x), Know::Int(y)) if i.ty.is_int() && n <= 8 => two(op, x, if matches!(op, Op::Shl | Op::LShr | Op::AShr) { y & 0xff } else { y }, n).map_or(Know::No, Know::Int),
            (Op::And | Op::Mul, Know::Int(0), _) | (Op::And | Op::Mul, _, Know::Int(0)) if i.ty.is_int() => Know::Int(0),
            (Op::Call, _, _) => {
                cost = self.call(c, i, x);
                Know::No
            }
            _ => {
                let [p, q, z] = i.op.operands();
                if p && i.op != Op::Cmp && i.op != Op::Load {
                    self.seen(x);
                }
                if q {
                    self.seen(y);
                }
                if z {
                    let z = self.get(c, Ref(i.c));
                    self.seen(z);
                }
                Know::No
            }
        };
        self.is[v as usize] = is;
        match is {
            Know::Int(_) | Know::At(..) | Know::Slot(_) => 0,
            _ => cost,
        }
    }
    fn call(&mut self, c: &Body, i: &Inst, to: Know) -> i32 {
        for &a in args_of(c, i) {
            let x = self.get(c, Ref(a));
            self.seen(x);
        }
        let found = matches!(i.a.kind(), Kind::Value(_)) && matches!(to, Know::At(_, 0));
        (CALL + c.sig(i).args as u32) as i32 - if found { DIRECT } else { 0 }
    }
    fn end(&mut self, c: &Body, k: usize) -> i32 {
        let q = c.blocks[k];
        let i = &c.insts[q.end as usize - 1];
        let mut cost = !free(i) as i32;
        let mut only = None;
        match i.op {
            Op::Branch | Op::Switch => {
                if let Know::Int(x) = self.get(c, i.a) {
                    only = Some(x & low(if i.op == Op::Branch { 1 } else { i.ty.bytes() }));
                    cost = 0;
                }
            }
            Op::Invoke => {
                let to = self.get(c, i.a);
                cost = self.call(c, i, to);
            }
            Op::Jump => cost = 0,
            _ => {}
        }
        // The edges of a branch are its way for yes and its way for no, those of a switch the default and one for each number.
        let mut taken = None;
        if let Some(x) = only {
            let l = c.list(i.c);
            let (mut at, mut nth) = (0, 0);
            taken = Some((i.op == Op::Branch && x == 0) as usize);
            while i.op == Op::Switch && at < l.len() {
                if nth > 0 {
                    if known(c, Ref(l[at])).is_some_and(|y| y & low(i.ty.bytes()) == x) {
                        taken = Some(nth);
                        break;
                    }
                    at += 1;
                }
                at += 2 + l[at + 1] as usize;
                nth += 1;
            }
        }
        let mut nth = 0;
        c.edges(i, |to, args, before, _| {
            nth += 1;
            if taken.is_some_and(|t| t != nth - 1) {
                return;
            }
            self.live[to as usize] = true;
            let first = c.blocks[to as usize].start;
            for p in first..first + before {
                self.is[p as usize] = Know::No;
            }
            for (p, &a) in (first + before..).zip(args) {
                let x = self.get(c, Ref(a));
                let have = &mut self.is[p as usize];
                *have = match *have {
                    _ if self.looped[to as usize] => Know::No,
                    Know::Never => x,
                    y if y == x => x,
                    _ => Know::No,
                };
                if *have != x && let Know::Slot(k) = x {
                    self.saved[k as usize] = i32::MIN / 2;
                }
            }
        });
        cost
    }
}
