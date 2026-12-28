//! What comparisons say about the size of a value in the blocks behind them. `i < n` leaves room for `i + 1`, whatever `n` is.
//! Source: arithmetic; the comparisons come from the walk.
use crate::fold::{compare, def, most};
use crate::tidy::{known, low, plant};
use form::*;

const NO: u32 = u32::MAX;

/// Lowest and highest, seen as unsigned and as signed.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Span {
    pub u: (u64, u64),
    pub s: (i64, i64),
}
fn signed(v: u64, bytes: u32) -> i64 {
    let s = 64 - 8 * bytes;
    (v << s) as i64 >> s
}
impl Span {
    pub fn all(ty: Ty) -> Span {
        let m = low(ty.bytes());
        Span { u: (0, m), s: (-((m / 2) as i64) - 1, (m / 2) as i64) }
    }
    fn exact(v: u64, ty: Ty) -> Span {
        let (u, s) = (v & low(ty.bytes()), signed(v, ty.bytes()));
        Span { u: (u, u), s: (s, s) }
    }
    /// Each view narrows the other where both count the same way. None: no such value, so nothing comes here.
    fn settle(mut self, ty: Ty) -> Option<Span> {
        let top = low(ty.bytes()) / 2;
        for _ in 0..2 {
            if self.u.1 <= top {
                self.s = (self.s.0.max(self.u.0 as i64), self.s.1.min(self.u.1 as i64));
            }
            if self.s.0 >= 0 {
                self.u = (self.u.0.max(self.s.0 as u64), self.u.1.min(self.s.1.max(0) as u64));
            }
        }
        (self.u.0 <= self.u.1 && self.s.0 <= self.s.1).then_some(self)
    }
}

#[derive(Default)]
pub struct Spans {
    /// By value: its last entry.
    of: Vec<u32>,
    /// The block below which it holds, and the entry before it.
    all: Vec<(u32, Span, u32)>,
}
impl Spans {
    pub fn clear(&mut self) {
        self.of.clear();
        self.all.clear();
    }
    /// `over`: whether a block stands above the one that asks.
    pub fn get(&self, b: &Body, r: Ref, ty: Ty, over: &dyn Fn(u32) -> bool) -> Span {
        if let Some(v) = known(b, r) {
            return Span::exact(v, ty);
        }
        let mut s = Span::all(ty);
        if let Kind::Value(v) = r.kind() {
            let mut at = self.of.get(v as usize).copied().unwrap_or(NO);
            while at != NO {
                let (k, x, before) = self.all[at as usize];
                if over(k) || plant(112) {
                    return x;
                }
                at = before;
            }
            s.u.1 = most(b, r, ty, 2);
            let f = b.fact(v);
            if f.flags & RANGE != 0 && f.lo <= f.hi && f.hi <= low(ty.bytes()) {
                s.u = (f.lo.min(s.u.1), f.hi.min(s.u.1));
            }
        }
        s.settle(ty).unwrap_or(Span::all(ty))
    }
    pub fn set(&mut self, r: Ref, s: Span, ty: Ty, k: u32) {
        let (Kind::Value(v), Some(s)) = (r.kind(), s.settle(ty)) else { return };
        if self.of.len() <= v as usize {
            self.of.resize(v as usize + 1, NO);
        }
        self.all.push((k, s, self.of[v as usize]));
        self.of[v as usize] = self.all.len() as u32 - 1;
    }
    /// `i` is a comparison of integers that holds with condition `c` in block `k` and below.
    pub fn learn(&mut self, b: &Body, i: &Inst, c: Cond, k: u32, over: &dyn Fn(u32) -> bool) {
        if !i.ty.is_int() || i.ty.bytes() > 8 {
            return;
        }
        let old = [self.get(b, i.a, i.ty, over), self.get(b, i.b, i.ty, over)];
        let [mut x, mut y] = old;
        let one = plant(113) as u64;
        // x < y, or x <= y.
        fn less<T: Copy + Ord>(x: &mut (T, T), y: &mut (T, T), up: impl Fn(T) -> Option<T>, down: impl Fn(T) -> Option<T>) {
            if let Some(t) = down(y.1) {
                x.1 = x.1.min(t);
            }
            if let Some(t) = up(x.0) {
                y.0 = y.0.max(t);
            }
        }
        let (up, down) = (|v: u64| v.checked_add(1), |v: u64| v.checked_sub(1 + one));
        let (sup, sdown) = (|v: i64| v.checked_add(1), |v: i64| v.checked_sub(1));
        match c {
            Cond::ULt => less(&mut x.u, &mut y.u, up, down),
            Cond::UGt => less(&mut y.u, &mut x.u, up, down),
            Cond::ULe => less(&mut x.u, &mut y.u, Some, Some),
            Cond::UGe => less(&mut y.u, &mut x.u, Some, Some),
            Cond::SLt => less(&mut x.s, &mut y.s, sup, sdown),
            Cond::SGt => less(&mut y.s, &mut x.s, sup, sdown),
            Cond::SLe => less(&mut x.s, &mut y.s, Some, Some),
            Cond::SGe => less(&mut y.s, &mut x.s, Some, Some),
            Cond::Ne if y.u.0 == y.u.1 => {
                let n = y.u.0;
                x.u = if x.u.0 == n && x.u.1 > n { (n + 1, x.u.1) } else if x.u.1 == n && x.u.0 < n { (x.u.0, n - 1) } else { x.u };
            }
            _ => {}
        }
        for (r, old, new) in [(i.a, old[0], x), (i.b, old[1], y)] {
            if old != new {
                self.set(r, new, i.ty, k);
            }
        }
    }
    /// Whether anything is known about the value beyond how it is made.
    fn some(&self, b: &Body, r: Ref) -> bool {
        matches!(r.kind(), Kind::Value(v) if r != Ref::NONE && (self.of.get(v as usize).is_some_and(|&e| e != NO) || b.fact(v).flags & RANGE != 0))
    }
    /// The comparison `i`, if all values say the same.
    pub fn decide(&self, b: &Body, i: &Inst, over: &dyn Fn(u32) -> bool) -> Option<bool> {
        if !i.ty.is_int() || i.ty.bytes() > 8 || !self.some(b, i.a) && !self.some(b, i.b) {
            return None;
        }
        let c = Cond::ALL[i.aux as usize];
        let (x, y) = (self.get(b, i.a, i.ty, over), self.get(b, i.b, i.ty, over));
        let ends = |x: (u64, u64), y: (u64, u64)| {
            let (p, q) = (compare(c, x.0, y.1, 8), compare(c, x.1, y.0, 8));
            (p == q).then_some(p)
        };
        match c {
            Cond::Eq | Cond::Ne => (x.u.1 < y.u.0 || y.u.1 < x.u.0 || x.s.1 < y.s.0 || y.s.1 < x.s.0).then_some(c == Cond::Ne),
            Cond::ULt | Cond::ULe | Cond::UGt | Cond::UGe => ends(x.u, y.u),
            _ => ends((x.s.0 as u64, x.s.1 as u64), (y.s.0 as u64, y.s.1 as u64)),
        }
    }
    /// Whether the exact result of an `AddO`, `SubO` or `MulO` always has room.
    pub fn fits(&self, b: &Body, i: &Inst, over: &dyn Fn(u32) -> bool) -> bool {
        if i.ty.bytes() > 8 {
            return false;
        }
        let (x, y) = (self.get(b, i.a, i.ty, over), self.get(b, i.b, i.ty, over));
        let all = Span::all(i.ty);
        let wide = |s: &Span| if i.aux & 1 != 0 { [s.s.0 as i128, s.s.1 as i128] } else { [s.u.0 as i128, s.u.1 as i128] };
        let (x, y, all) = (wide(&x), wide(&y), wide(&all));
        let ends = match i.op {
            Op::AddO => [x[0] + y[0], x[1] + y[1], 0, 0],
            Op::SubO => [x[0] - y[1], x[1] - y[0], 0, 0],
            _ => {
                let mul = |p: i128, q: i128| p.checked_mul(q).unwrap_or(i128::MAX);
                [mul(x[0], y[0]), mul(x[0], y[1]), mul(x[1], y[0]), mul(x[1], y[1])]
            }
        };
        ends.iter().all(|&e| e >= all[0] && e <= all[1])
    }
    pub fn not_zero(&self, b: &Body, r: Ref, ty: Ty, over: &dyn Fn(u32) -> bool) -> bool {
        if self.get(b, r, ty, over).u.0 > 0 {
            return true;
        }
        def(b, r).is_some_and(|d| match d.op {
            Op::ZExt | Op::SExt => self.get(b, d.a, d.from(), over).u.0 > 0,
            Op::Trunc => {
                let s = self.get(b, d.a, d.from(), over);
                s.u.0 > 0 && (s.u.1 <= low(ty.bytes()) || plant(114))
            }
            _ => false,
        })
    }
}
