//! Words that are loaded only to be stored elsewhere go two at a time, up to 16 bytes; constants beside each other are stored at once.
//! A struct that was taken apart and then had to be in memory after all is copied that way. Runs late: before, a word is worth more than
//! a pair, because it may turn out to be known. Source: our own; stock's code for the same copies uses 16 bytes too.
use crate::tidy::{known, low, plant};
use crate::touch::Touch;
use form::touch::{Place, places};
use form::*;

const NONE: Ref = Ref::NONE;
/// So many open words of a block are looked at for a neighbour, and so many instructions may stand between two that become one.
const OPEN: usize = 24;
const FAR: u32 = 96;
/// So far back a narrower store counts as recent.
const RECENT: u32 = 64;

#[derive(Clone, Copy)]
struct Word {
    /// The load, or NO for a constant.
    load: u32,
    store: u32,
    bytes: u32,
    from: (u32, i64),
    to: (u32, i64),
    /// A pointer that is there at the store, and what leads from it to the word.
    at: (Ref, i64),
    value: u64,
}
const NO: u32 = u32::MAX;

#[derive(Default)]
pub struct Wide {
    touch: Touch,
    uses: Vec<u32>,
    map: Vec<Ref>,
    open: Vec<Word>,
    /// `touch` is about this body.
    ready: bool,
}

fn plain(i: &Inst) -> bool {
    i.aux & (Mem::ORDER | Mem::VOLATILE) == 0
}
fn place(i: &Inst, bytes: u32) -> Place {
    Place { at: i.a, offset: i.c as i32 as i64, size: bytes as u64 }
}
/// Reads and writes only what `places` says.
fn quiet(i: &Inst) -> bool {
    matches!(i.op, Op::Load | Op::Store) && plain(i) || matches!(i.op, Op::Copy | Op::Set) && i.aux & Mem::VOLATILE == 0 || !i.op.acts() && i.op != Op::Load
}

/// What only constant offsets lead from to `r` and `offset`, and their sum; all addresses of a slot are the same.
fn start(b: &Body, mut r: Ref, mut offset: i64) -> Option<(u32, i64)> {
    loop {
        let Kind::Value(v) = r.kind() else { return None };
        let i = &b.insts[v as usize];
        match (i.op, i.b.kind()) {
            (Op::SlotAddr, _) => return Some((1 << 31 | i.c, offset)),
            (Op::Offset, Kind::Int(k)) => {
                offset = offset.wrapping_add((k as i64) << i.aux).wrapping_add(i.c as i32 as i64);
                r = i.a;
            }
            _ => return Some((v, offset)),
        }
    }
}

impl Wide {
    /// Returns how many instructions went.
    pub fn run(&mut self, b: &mut Body, out: &mut Body) -> usize {
        // Two stores at least, or there is nothing to do; most small bodies end here.
        if b.insts.iter().filter(|i| i.op == Op::Store).take(2).count() < 2 {
            return 0;
        }
        b.count_uses(&mut self.uses);
        self.ready = false;
        let mut gone = 0;
        for k in 0..b.blocks.len() {
            let q = b.blocks[k];
            self.open.clear();
            for s in q.start + q.params as u32..q.end {
                let i = b.insts[s as usize];
                if i.op != Op::Store || !plain(&i) || i.ty.bytes() > 8 {
                    continue;
                }
                let load = match i.b.kind() {
                    Kind::Value(l) if (q.start..s).contains(&l) && self.uses[l as usize] == 1 => {
                        let j = b.insts[l as usize];
                        if j.op != Op::Load || !plain(&j) || j.ty.bytes() != i.ty.bytes() || i.b == NONE {
                            continue;
                        }
                        l
                    }
                    _ if known(b, i.b).is_some() => NO,
                    _ => continue,
                };
                let Some(to) = start(b, i.a, i.c as i32 as i64) else { continue };
                let n = i.ty.bytes();
                let mut w = Word { load, store: s, bytes: n, from: (NO, 0), to, at: (i.a, i.c as i32 as i64), value: 0 };
                if load == NO {
                    w.value = known(b, i.b).unwrap() & low(n);
                } else {
                    let j = b.insts[load as usize];
                    let Some(from) = start(b, j.a, j.c as i32 as i64) else { continue };
                    w.from = from;
                }
                // Each pair is a word again, which may have a neighbour of its size.
                while let Some((k, new)) = (0..self.open.len()).rev().find_map(|k| Some((k, self.pair(b, self.open[k], w)?))) {
                    self.open.remove(k);
                    gone += 1 + (new.load != NO) as usize;
                    w = new;
                }
                if self.open.len() == OPEN {
                    self.open.remove(0);
                }
                self.open.push(w);
            }
        }
        if gone > 0 {
            b.copy_into(out, &mut self.map, &mut self.uses, |_, i| i);
            std::mem::swap(b, out);
        }
        gone
    }

    fn fresh(b: &Body, l: u32, from: (u32, i64), n: u32) -> bool {
        b.insts[l.saturating_sub(RECENT) as usize..l as usize].iter().any(|i| {
            i.op == Op::Store
                && i.ty.bytes() < n
                && start(b, i.a, i.c as i32 as i64).is_some_and(|w| w.0 == from.0 && w.1 < from.1 + n as i64 && from.1 < w.1 + i.ty.bytes() as i64)
        })
    }

    /// Makes one of `x` and the later `y`, if they are neighbours and nothing between them minds.
    fn pair(&mut self, b: &mut Body, x: Word, y: Word) -> Option<Word> {
        let (first, last) = if x.to.1 < y.to.1 { (x, y) } else { (y, x) };
        let zero = x.load == NO && x.value == 0 && y.value == 0 && x.bytes + y.bytes >= 16;
        if x.to.0 != y.to.0 || first.to.1 + first.bytes as i64 != last.to.1 || (x.load == NO) != (y.load == NO) || x.bytes != y.bytes && !zero {
            return None;
        }
        let n = x.bytes + y.bytes;
        if x.load != NO && (n > 16 || x.from.0 != y.from.0 || first.from.1 + first.bytes as i64 != last.from.1) || n > 128 {
            return None;
        }
        let mut value = 0;
        if x.load == NO && !zero {
            if n > 8 {
                return None;
            }
            value = first.value | last.value << (8 * first.bytes);
            // The processor stores 8 bytes at once only if they are 4 with a sign.
            if n == 8 && value as i64 != value as i32 as i64 {
                return None;
            }
        }
        let (s, t) = (x.store, y.store);
        // A load of what narrower stores have just written waits until they are in the cache.
        if x.load != NO && Self::fresh(b, x.load.min(y.load), first.from, n) {
            return None;
        }
        let begin = if x.load == NO { s } else { x.load.min(y.load) };
        if t - begin > FAR {
            return None;
        }
        if !self.ready {
            self.touch.read(b);
            self.ready = true;
        }
        // The store `s` goes down to `t`.
        let to = Place { at: x.at.0, offset: x.at.1, size: x.bytes as u64 };
        let mut free = true;
        for v in s + 1..t {
            let i = &b.insts[v as usize];
            free &= quiet(i);
            places(i, |p, writes| free &= !(self.touch.may(to, p) || writes && self.touch.may(p, to)) || plant(38));
        }
        let mut new = Word { load: NO, store: t, bytes: n, from: first.from, to: first.to, at: (y.at.0, y.at.1 + first.to.1 - y.to.1), value };
        if x.load != NO {
            // The later load goes up to the earlier one. A vector would not survive a call before it is stored.
            let (l, m) = (x.load.min(y.load), x.load.max(y.load));
            let late = if m == x.load { x } else { y };
            let from = place(&b.insts[m as usize], late.bytes);
            for v in l + 1..m {
                let i = &b.insts[v as usize];
                free &= quiet(i);
                places(i, |p, writes| free &= !(writes && self.touch.may(p, from)) || plant(39));
            }
            free &= b.insts[l as usize..t as usize].iter().all(|i| !matches!(i.op, Op::Call | Op::Rmw | Op::CmpXchg));
            new.load = l;
        }
        if !free {
            return None;
        }
        let same = Inst { op: Op::Same, ty: Ty::None, aux: 0, a: Ref::int(0).unwrap(), b: NONE, c: 0 };
        let ty = match n {
            2 => Ty::I16,
            4 => Ty::I32,
            8 => Ty::I64,
            _ => Ty::V128,
        };
        let short = |c: i64| i32::try_from(c).ok().map(|c| c as u32);
        let c = short(new.at.1)?;
        b.insts[t as usize] = if zero {
            // The address is made where the earlier store was, from what its own pointer starts from: a step on top of a step waits for it.
            let (mut at, mut from) = (x.at.0, x.at.1 + first.to.1 - x.to.1);
            while let Kind::Value(v) = at.kind()
                && let Inst { op: Op::Offset, a, b: Ref(0x4000_0000), c, .. } = b.insts[v as usize]
                && matches!(a.kind(), Kind::Value(_))
            {
                (at, from) = (a, from + c as i32 as i64);
            }
            if from == 0 && matches!(at.kind(), Kind::Value(_)) {
                b.insts[s as usize] = same;
                new.at = (at, 0);
            } else {
                let p = Inst { op: Op::Offset, ty: Ty::Ptr, aux: 0, a: at, b: Ref::int(0).unwrap(), c: short(from)? };
                b.insts[s as usize] = p;
                self.touch.offset(s, at, from);
                new.at = (Ref::value(s), 0);
            }
            Inst { op: Op::Set, ty: Ty::None, aux: 0, a: new.at.0, b: Ref::int(0).unwrap(), c: Ref::int(n as i64).unwrap().0 }
        } else if x.load == NO {
            b.insts[s as usize] = same;
            let up = 64 - 8 * n;
            Inst { op: Op::Store, ty, aux: 0, a: new.at.0, b: b.int((value << up) as i64 >> up), c }
        } else {
            // The load keeps the pointer of the earlier one, which is there at that moment.
            let l = new.load;
            let own = if l == x.load { x } else { y };
            let i = b.insts[l as usize];
            let d = short(i.c as i32 as i64 + first.from.1 - own.from.1)?;
            b.insts[s as usize] = same;
            b.insts[x.load.max(y.load) as usize] = same;
            b.insts[l as usize] = Inst { op: Op::Load, ty, aux: 0, a: i.a, b: NONE, c: d };
            if let Some(f) = b.fact_of.get_mut(l as usize) {
                *f = 0;
            }
            Inst { op: Op::Store, ty, aux: 0, a: new.at.0, b: Ref::value(l), c }
        };
        if let Some(f) = b.fact_of.get_mut(s as usize) {
            *f = 0;
        }
        Some(new)
    }
}
