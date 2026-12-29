//! Where each byte of an integer comes from. Small structs travel in one register, and what is put together there with shifts and masks
//! is soon taken apart again. A value whose bytes all come from elsewhere is made from there, if that takes no more instructions. Bytes that
//! were loaded beside each other are one load, bytes of one value that are stored beside each other are one store, in either order.
//! What is stored in pieces, read back and stored elsewhere in the same place is written once, as it is in the end.
//! Source: our own; every rule is the definition of the operation on whole bytes.
use crate::tidy::{Out, known, plant};
use form::*;

const NONE: Ref = Ref::NONE;
/// One byte: `value << 3 | number of the byte`, or `KNOWN | the byte`.
type Byte = u32;
const KNOWN: u32 = 1 << 31;
const ZERO: Byte = KNOWN;

#[derive(Default)]
pub struct Bytes {
    of: Vec<[Byte; 8]>,
    uses: Vec<u32>,
    plan: Vec<(u32, Way)>,
    /// The load behind which a wider one goes, and the wider one.
    loads: Vec<(u32, Inst)>,
    /// Stores that become one with a later one, or that one with what it stores.
    stores: Vec<(u32, Option<New>)>,
    held: Held,
    /// Loads whose bytes were all stored before, in the same block.
    back: Vec<u32>,
}
/// What the block has stored behind one address: by offset from it. Sorted.
#[derive(Default)]
struct Held {
    at: Option<Ref>,
    bytes: Vec<(i32, Byte)>,
}
impl Held {
    fn clear(&mut self) {
        self.at = None;
        self.bytes.clear();
    }
    fn get(&self, c: i32) -> Option<Byte> {
        self.bytes.binary_search_by_key(&c, |x| x.0).ok().map(|k| self.bytes[k].1)
    }
    fn set(&mut self, c: i32, x: Byte) {
        match self.bytes.binary_search_by_key(&c, |x| x.0) {
            Ok(k) => self.bytes[k].1 = x,
            Err(k) => self.bytes.insert(k, (c, x)),
        }
    }
}
/// Bytes of one value: which, how many of its bytes stand below them, and whether the last one comes first. Or a number.
#[derive(Clone, Copy)]
enum Part {
    Of(u32, u32, bool),
    Number(u64),
}
/// A new store, with the upper half of 16 bytes.
#[derive(Clone, Copy)]
struct New {
    store: Inst,
    part: Part,
    upper: Option<Part>,
}
/// A store may be as it is in the source, but nobody else may see it.
fn quiet(i: &Inst) -> bool {
    i.aux & (Mem::ORDER | Mem::VOLATILE) == 0 && (i.c as i32).checked_add(32).is_some()
}
/// How a value is made.
#[derive(Clone, Copy)]
enum Way {
    Bytes([Byte; 8]),
    /// The bytes of another value, the last one first, after a shift to the right by so many bytes.
    Turned(u32, u32),
    /// A number in `loads`, and whether the last byte comes first.
    Load(u32, bool),
}
/// So many instructions apart the first and the last of several loads or stores may be.
const FAR: u32 = 64;
/// The same for what is read back and stored again, which takes more of them.
const LONG: u32 = 256;

fn value(r: Ref) -> Option<u32> {
    (r.0 < 1 << 30).then_some(r.0)
}
/// A store whose bytes are known one by one.
fn piece(b: &Body, i: &Inst) -> bool {
    i.op == Op::Store && quiet(i) && i.ty.is_int() && (value(i.b).is_some() || known(b, i.b).is_some())
}
/// Operations that may do no more than move bytes.
fn moves(i: &Inst) -> bool {
    i.ty.is_int() && (matches!(i.op, Op::And | Op::Or | Op::Xor | Op::Add | Op::Shl | Op::LShr | Op::ZExt | Op::Trunc) || matches!(i.op, Op::RotL | Op::RotR | Op::Swap))
}
const fn int_of(bytes: usize) -> Ty {
    match bytes { 1 => Ty::I8, 2 => Ty::I16, 4 => Ty::I32, _ => Ty::I64 }
}
/// Neighbours from one value: where they go, the value, where they stand in it, how many.
type Run = (usize, u32, usize, usize);

/// The bytes as runs, and the known ones as a number.
fn runs(o: &[Byte; 8]) -> (Vec<Run>, u64) {
    let (mut to, mut fixed) = (vec![], 0u64);
    for (k, &x) in o.iter().enumerate() {
        if x & KNOWN != 0 {
            fixed |= ((x & 0xff) as u64) << (8 * k);
            continue;
        }
        let (v, at) = (x >> 3, (x & 7) as usize);
        match to.last_mut() {
            Some((d, w, j, n)) if (*w, *j + *n, *d + *n) == (v, at, k) => *n += 1,
            _ => to.push((k, v, at, 1)),
        }
    }
    (to, fixed)
}

impl Bytes {
    fn from(&self, b: &Body, r: Ref) -> [Byte; 8] {
        match (value(r), known(b, r)) {
            (Some(v), _) => self.of[v as usize],
            (_, Some(x)) => std::array::from_fn(|k| KNOWN | (x >> (8 * k)) as u8 as u32),
            _ => [ZERO; 8],
        }
    }

    /// Returns how many values are made another way. Their old ways are still there, without a use.
    pub fn run(&mut self, b: &mut Body, out: &mut Body) -> usize {
        let quick = |i: &Inst| i.op == Op::Swap || matches!(i.op, Op::Shl | Op::LShr) && i.ty.is_int() && known(b, i.b).is_some_and(|k| k % 8 == 0);
        if !b.insts.iter().any(quick) || b.insts.len() >= 1 << 28 {
            return 0;
        }
        self.of.clear();
        self.plan.clear();
        self.loads.clear();
        self.stores.clear();
        self.back.clear();
        self.held.clear();
        let mut ends = b.blocks.iter().map(|q| q.end).peekable();
        for (v, i) in b.insts.iter().enumerate() {
            if ends.next_if(|&e| e as usize == v).is_some() {
                self.held.clear();
            }
            let own: [Byte; 8] = std::array::from_fn(|k| if (k as u32) < i.result().bytes().min(8) { (v as u32) << 3 | k as u32 } else { ZERO });
            if !moves(i) {
                self.of.push(own);
                self.follow(b, v as u32);
                continue;
            }
            let size = i.ty.bytes() as usize;
            let x = self.from(b, i.a);
            let mut o = own;
            let shift = known(b, i.b).filter(|k| *k < 8 * size as u64);
            match i.op {
                Op::ZExt | Op::Trunc => {
                    let from = i.from().bytes() as usize;
                    o = std::array::from_fn(|k| if k < size.min(from) { x[k] } else { ZERO });
                }
                Op::Swap => o = std::array::from_fn(|k| if k < size { x[size - 1 - k] } else { ZERO }),
                Op::Shl | Op::LShr => {
                    if let Some(k) = shift {
                        let n = k as usize / 8;
                        for (j, o) in o.iter_mut().enumerate().take(size) {
                            let from = if i.op == Op::Shl { j.checked_sub(n) } else { Some(j + n).filter(|f| *f < size) };
                            match from {
                                None => *o = ZERO,
                                Some(f) if k % 8 == 0 => *o = x[f],
                                _ => {}
                            }
                        }
                    }
                }
                Op::RotL | Op::RotR => {
                    if let Some(k) = shift.filter(|k| k % 8 == 0) {
                        let n = k as usize / 8;
                        o = std::array::from_fn(|j| if j >= size { ZERO } else { x[if i.op == Op::RotL { j + size - n } else { j + n } % size] });
                    }
                }
                _ => {
                    let y = self.from(b, i.b);
                    // A sum is only that of the bytes if nothing is carried.
                    let apart = i.op != Op::Add || plant(62) || (0..size).all(|k| x[k] == ZERO || y[k] == ZERO);
                    for (k, o) in o.iter_mut().enumerate().take(size) {
                        let one = |x: Byte, y: Byte| match i.op {
                            Op::And if x == ZERO => Some(ZERO),
                            Op::And if x == KNOWN | 0xff => Some(y),
                            Op::Or | Op::Xor | Op::Add if x == ZERO => Some(y),
                            Op::Or if x == KNOWN | 0xff => Some(x),
                            _ => None,
                        };
                        if x[k] & y[k] & KNOWN != 0 && i.op != Op::Add {
                            *o = KNOWN | match i.op { Op::And => x[k] & y[k], Op::Or => x[k] | y[k], _ => x[k] ^ y[k] } & 0xff;
                        } else if apart && let Some(s) = one(x[k], y[k]).or(one(y[k], x[k])) {
                            *o = s;
                        } else if i.op == Op::And && x[k] == y[k] {
                            *o = x[k];
                        }
                    }
                }
            }
            self.of.push(o);
        }
        b.count_uses(&mut self.uses);
        self.find_again(b);
        self.find_stores(b);
        let mut k = b.blocks.len();
        for v in (0..b.insts.len() as u32).rev() {
            while k > 0 && b.blocks[k - 1].end > v {
                k -= 1;
            }
            let i = &b.insts[v as usize];
            if !moves(i) || self.uses[v as usize] == 0 {
                continue;
            }
            let o = self.of[v as usize];
            let size = i.ty.bytes() as usize;
            if o[..size].iter().any(|x| x >> 3 == v) {
                continue;
            }
            if let Some((wide, turned)) = self.load(b, &o, b.blocks[k].start) {
                // One that is there already serves all.
                let n = self.loads.iter().position(|l| (l.0, l.1.ty, l.1.c) == (wide.0, wide.1.ty, wide.1.c)).unwrap_or(self.loads.len());
                if n == self.loads.len() {
                    self.loads.push(wide);
                }
                self.plan.push((v, Way::Load(n as u32, turned)));
                self.free(b, v);
                continue;
            }
            let (r, fixed) = runs(&o);
            // The same as it is now says nothing new.
            let (mut own, mut near) = (0, vec![]);
            self.alone(b, v, &mut own, &mut near, 0);
            if let Some((w, at)) = turned(b, &o, size) && (at > 0) as u32 + (b.insts[w as usize].result() != i.ty) as u32 + 1 < own {
                self.plan.push((v, Way::Turned(w, at)));
                self.free(b, v);
                continue;
            }
            let cost = cost(b, i.ty, &r, fixed);
            let new = r.iter().any(|x| !near.contains(&x.1)) || r.is_empty();
            if cost < own || cost == own && new {
                self.plan.push((v, Way::Bytes(o)));
                self.free(b, v);
            }
        }
        if self.plan.is_empty() && self.stores.is_empty() {
            return 0;
        }
        self.plan.sort_by_key(|p| p.0);
        self.stores.sort_by_key(|s| s.0);
        let mut order: Vec<u32> = (0..self.loads.len() as u32).collect();
        order.sort_by_key(|&n| self.loads[n as usize].0);
        let mut wide = vec![NONE; self.loads.len()];
        let (mut next, mut load, mut store) = (0, 0, 0);
        let (plan, loads, stores) = (&self.plan, &self.loads, &self.stores);
        rewrite(b, out, &mut |v, out, get| {
            let i = &b.insts[v as usize];
            let mut o = Out { body: out, place: b.place[v as usize] };
            while let Some(&n) = order.get(load).filter(|&&n| loads[n as usize].0 == v) {
                let l = loads[n as usize].1;
                wide[n as usize] = o.push(l.op, l.ty, l.aux, get(l.a), NONE, l.c);
                load += 1;
            }
            let mut gone = false;
            while let Some(s) = stores.get(store).filter(|s| s.0 == v) {
                store += 1;
                gone = true;
                let Some(New { store: s, part, upper }) = s.1 else { continue };
                let ty = if upper.is_some() { Ty::I64 } else { s.ty };
                let mut make = |p: Part| match p {
                    Part::Number(n) => o.int(n, ty.bytes()),
                    Part::Of(w, at, turned) => {
                        let x = shifted(b, &mut o, ty, Ref::value(w), at, get);
                        if turned && !plant(104) { o.push(Op::Swap, ty, 0, x, NONE, 0) } else { x }
                    }
                };
                let mut x = make(part);
                if let Some(y) = upper.map(make) {
                    let (x1, y1) = if plant(164) { (y, x) } else { (x, y) };
                    x = o.push(Op::Join, Ty::V128, 0, x1, y1, 0);
                }
                o.push(s.op, s.ty, s.aux, get(s.a), x, s.c);
            }
            if gone {
                return Some(NONE);
            }
            let p = plan.get(next).filter(|p| p.0 == v)?;
            next += 1;
            Some(match p.1 {
                Way::Bytes(p) => build(b, &mut o, i.ty, &p, get),
                Way::Turned(w, at) => {
                    let x = shifted(b, &mut o, i.ty, Ref::value(w), at, get);
                    o.push(Op::Swap, i.ty, 0, x, NONE, 0)
                }
                Way::Load(n, turned) => {
                    let ty = loads[n as usize].1.ty;
                    let mut x = wide[n as usize];
                    if turned {
                        x = o.push(Op::Swap, ty, 0, x, NONE, 0);
                    }
                    if ty == i.ty { x } else { o.push(Op::ZExt, i.ty, 0, x, NONE, ty as u32) }
                }
            })
        });
        std::mem::swap(b, out);
        self.plan.len() + self.stores.len()
    }

    /// The load of all bytes of `o`, if at least two loads bring them from places beside each other and nothing is written in between.
    /// It goes to the last of those loads.
    fn load(&self, b: &Body, o: &[Byte; 8], start: u32) -> Option<((u32, Inst), bool)> {
        let n = o.iter().position(|&x| x == ZERO).unwrap_or(8);
        if !matches!(n, 2 | 4 | 8) || o[n..].iter().any(|&x| x != ZERO) {
            return None;
        }
        let place = |x: Byte| {
            let i = (x & KNOWN == 0).then(|| &b.insts[(x >> 3) as usize])?;
            (x >> 3 >= start && i.op == Op::Load && i.aux & (Mem::ORDER | Mem::VOLATILE) == 0 && i.ty.is_int()).then_some((i.a, (i.c as i32).checked_add((x & 7) as i32)?))
        };
        let (a, c) = place(o[0])?;
        let turned = place(o[1])?.1 < c;
        if o[..n].iter().enumerate().any(|(k, &x)| place(x) != Some((a, if turned { c - k as i32 } else { c + k as i32 }))) {
            return None;
        }
        let (first, last) = o[..n].iter().fold((u32::MAX, 0), |(f, l), x| (f.min(x >> 3), l.max(x >> 3)));
        // A slot was perhaps just written by bytes, and then the processor waits.
        if first == last || last - first > FAR || crate::fold::def(b, a).is_some_and(|d| d.op == Op::SlotAddr) {
            return None;
        }
        if b.insts[first as usize..last as usize].iter().any(|i| i.op.acts()) && !plant(105) {
            return None;
        }
        let low = &b.insts[(o[if turned { n - 1 } else { 0 }] >> 3) as usize];
        let all = o[..n].iter().all(|x| b.insts[(x >> 3) as usize].aux & Mem::CONSTANT != 0);
        // What is known of the alignment holds for the place where the lowest load begins.
        let begins = low.c as i32 == if turned { c - n as i32 + 1 } else { c };
        let aux = if begins { low.aux & (15 << Mem::ALIGN) } else { 0 } | if all { Mem::CONSTANT } else { 0 };
        let at = if turned && !plant(106) { c - n as i32 + 1 } else { c };
        Some(((last, Inst { op: Op::Load, ty: int_of(n), aux, a, b: NONE, c: at as u32 }), turned))
    }

    /// Keeps what stands in memory behind the latest address that was written to.
    fn follow(&mut self, b: &Body, v: u32) {
        let i = &b.insts[v as usize];
        let c = i.c as i32;
        match i.op {
            Op::Load if quiet(i) && i.ty.is_int() && self.held.at == Some(i.a) => {
                let mut o = [ZERO; 8];
                for (k, o) in o.iter_mut().enumerate().take(i.ty.bytes() as usize) {
                    let Some(x) = self.held.get(c + k as i32) else { return };
                    *o = x;
                }
                self.of[v as usize] = o;
                self.back.push(v);
            }
            Op::Store if piece(b, i) => {
                if self.held.at != Some(i.a) && !plant(165) {
                    self.held.clear();
                }
                self.held.at = Some(i.a);
                let x = self.from(b, i.b);
                (0..i.ty.bytes() as usize).for_each(|k| self.held.set(c + k as i32, x[k]));
            }
            Op::Watch => {}
            _ if i.op.acts() && !plant(166) => self.held.clear(),
            _ => {}
        }
    }

    /// Stores behind one address of which some are read back in between, or are stored over: only what stands there in the end is
    /// written, by the last of them.
    fn find_again(&mut self, b: &Body) {
        if self.back.is_empty() {
            return;
        }
        let back = std::mem::take(&mut self.back);
        let mut next = 0;
        for q in &b.blocks {
            while next < back.len() && back[next] < q.end {
                // The first store that is still there for this load.
                let (l, at) = (back[next], b.insts[back[next] as usize].a);
                let reads = |i: &Inst, v: u32| i.op == Op::Load && (i.a != at || back.binary_search(&v).is_err());
                let (mut open, mut from) = (vec![], l);
                while from > q.start && l - from < LONG {
                    let i = &b.insts[from as usize - 1];
                    let store = piece(b, i) && i.a == at;
                    if i.op.acts() && !store && i.op != Op::Watch || reads(i, from - 1) {
                        break;
                    }
                    from -= 1;
                    if store {
                        open.push(from);
                    }
                }
                open.reverse();
                let mut to = l;
                while to < q.end && to - from < LONG {
                    let i = &b.insts[to as usize];
                    let store = piece(b, i) && i.a == at;
                    if i.op.acts() && !store && i.op != Op::Watch && !(plant(168) && i.op == Op::Copy) || reads(i, to) && !plant(167) {
                        break;
                    }
                    if store {
                        open.push(to);
                    }
                    to += 1;
                }
                let first = next;
                next += back[next..].iter().take_while(|&&v| v < to.max(l + 1)).count();
                if let Some(&last) = open.last() {
                    self.settle(b, &open, &back[first..next], last);
                }
            }
        }
        self.stores.sort_by_key(|s| s.0);
        self.back = back;
    }
    fn settle(&mut self, b: &Body, open: &[u32], back: &[u32], last: u32) {
        // A load whose bytes were stored before the first of these stores reads what is there in any case.
        let mut held = Held::default();
        for &v in open {
            let i = &b.insts[v as usize];
            let x = self.from(b, i.b);
            (0..i.ty.bytes() as usize).for_each(|k| held.set(i.c as i32 + k as i32, x[k]));
        }
        let part = |all: &[Byte; 8], n: usize| -> Option<Part> {
            let (r, fixed) = runs(all);
            let fits = |w: u32| b.insts[w as usize].result().is_int() && b.insts[w as usize].result().bytes() >= n as u32;
            match (&r[..], turned(b, all, n)) {
                ([], _) => Some(Part::Number(fixed)),
                (_, Some((w, at))) if fits(w) => Some(Part::Of(w, at, true)),
                (&[(0, w, at, len)], _) if len == n && fits(w) => Some(Part::Of(w, at as u32, false)),
                _ => None,
            }
        };
        let at = b.insts[last as usize].a;
        let align = |c: i32| open.iter().map(|&v| &b.insts[v as usize]).find(|i| i.c as i32 == c).map_or(0, |i| i.aux & (15 << Mem::ALIGN));
        let mut new: Vec<New> = vec![];
        let mut k = 0;
        while k < held.bytes.len() {
            let c = held.bytes[k].0;
            let found = [8, 4, 2, 1].into_iter().find_map(|n| {
                let l = held.bytes.get(k..k + n).filter(|l| l[n - 1].0 == c + n as i32 - 1)?;
                let mut all = [ZERO; 8];
                l.iter().zip(&mut all).for_each(|(x, a)| *a = x.1);
                Some((n, part(&all, n)?))
            });
            let Some((n, part)) = found else { return };
            k += n;
            let store = Inst { op: Op::Store, ty: int_of(n), aux: align(c), a: at, b: NONE, c: c as u32 };
            // Whoever reads 16 bytes waits for two stores of 8.
            if n == 8
                && let Part::Of(_, _, true) = part
                && let Some(p) = new.last_mut().filter(|p| p.store.ty == Ty::I64 && p.store.c as i32 + 8 == c && matches!(p.part, Part::Of(_, _, true)))
            {
                p.store.ty = Ty::V128;
                p.upper = Some(part);
                continue;
            }
            new.push(New { store, part, upper: None });
        }
        if new.len() * 2 > open.len() {
            return;
        }
        let back: Vec<u32> = back.iter().copied().filter(|&v| v > open[0] && v < last).collect();
        let dear = |&v: &u32| {
            let (r, fixed) = runs(&self.of[v as usize]);
            cost(b, b.insts[v as usize].ty, &r, fixed) > 6
        };
        if back.iter().any(dear) {
            return;
        }
        self.plan.extend(back.iter().map(|&v| (v, Way::Bytes(self.of[v as usize]))));
        self.stores.extend(open.iter().map(|&v| (v, None)));
        self.stores.extend(new.into_iter().map(|n| (last, Some(n))));
    }

    /// Stores beside each other, with nothing between them that reads or writes elsewhere, of bytes that stand beside each other in
    /// one value.
    fn find_stores(&mut self, b: &Body) {
        let mut open: Vec<u32> = vec![];
        let again = self.stores.len();
        for q in &b.blocks {
            for v in q.start..q.end {
                let i = &b.insts[v as usize];
                let small = i.op == Op::Store && i.aux & (Mem::ORDER | Mem::VOLATILE) == 0 && i.ty.is_int() && i.ty != Ty::I64 && self.stores[..again].binary_search_by_key(&v, |s| s.0).is_err();
                if let Some(&f) = open.first() {
                    let first = &b.insts[f as usize];
                    let meets = |w: &u32| {
                        let (x, y) = (&b.insts[*w as usize], i);
                        let (p, q) = (x.c as i32 as i64, y.c as i32 as i64);
                        p < q + y.ty.bytes() as i64 && q < p + x.ty.bytes() as i64
                    };
                    let ends = i.op.acts() && !small || i.op == Op::Load && !plant(107) || small && (i.a != first.a || v - f > FAR || open.iter().any(meets));
                    if ends {
                        self.close(b, &mut open);
                    }
                }
                if small {
                    open.push(v);
                }
            }
            debug_assert!(open.is_empty());
        }
    }
    fn close(&mut self, b: &Body, open: &mut Vec<u32>) {
        let at = |v: u32| b.insts[v as usize].c as i32 as i64;
        open.sort_by_key(|&v| at(v));
        let mut k = 0;
        'next: while k + 1 < open.len() {
            for n in [8, 4, 2] {
                // The bytes from here on, as long as they stand beside each other.
                let (mut all, mut have, mut m) = ([ZERO; 8], 0, k);
                while have < n && m < open.len() && at(open[m]) == at(open[k]) + have as i64 {
                    let i = &b.insts[open[m] as usize];
                    let (x, size) = (self.from(b, i.b), i.ty.bytes() as usize);
                    if have + size > n {
                        break;
                    }
                    all[have..have + size].copy_from_slice(&x[..size]);
                    (have, m) = (have + size, m + 1);
                }
                if have != n || m - k < 2 || all[..n].iter().any(|x| x & KNOWN != 0) {
                    continue;
                }
                let (r, _) = runs(&all);
                let turned = turned(b, &all, n);
                let (w, from, turn) = match (&r[..], turned) {
                    (&[(0, w, from, _)], _) => (w, from as u32, false),
                    (_, Some((w, from))) => (w, from, true),
                    _ => continue,
                };
                if !b.insts[w as usize].result().is_int() || b.insts[w as usize].result().bytes() < n as u32 {
                    continue;
                }
                let last = *open[k..m].iter().max().unwrap();
                let i = &b.insts[open[k] as usize];
                let wide = Inst { op: Op::Store, ty: int_of(n), aux: i.aux & (15 << Mem::ALIGN), a: i.a, b: Ref::value(w), c: i.c };
                for &v in &open[k..m] {
                    self.stores.push((v, (v == last).then_some(New { store: wide, part: Part::Of(w, from, turn), upper: None })));
                }
                k = m;
                continue 'next;
            }
            k += 1;
        }
        open.clear();
    }

    /// How many instructions only `v` needs to move its bytes, and what they start from.
    fn alone(&self, b: &Body, v: u32, own: &mut u32, near: &mut Vec<u32>, depth: u32) {
        *own += 1;
        let i = &b.insts[v as usize];
        for r in [i.a, i.b].into_iter().take(1 + i.op.operands()[1] as usize) {
            let Some(w) = value(r) else { continue };
            if self.uses[w as usize] == 1 && moves(&b.insts[w as usize]) && depth < 24 {
                self.alone(b, w, own, near, depth + 1);
            } else {
                near.push(w);
            }
        }
    }
    /// `v` no longer needs its operands.
    fn free(&mut self, b: &Body, v: u32) {
        let i = b.insts[v as usize];
        for r in [i.a, i.b].into_iter().take(1 + i.op.operands()[1] as usize) {
            if let Some(w) = value(r) {
                self.uses[w as usize] -= 1;
                if self.uses[w as usize] == 0 && moves(&b.insts[w as usize]) {
                    self.free(b, w);
                }
            }
        }
    }
}

/// All bytes are those of one integer, the last one first: which, and how many bytes of it stand below.
fn turned(b: &Body, o: &[Byte; 8], n: usize) -> Option<(u32, u32)> {
    let (w, at) = (o[0] >> 3, o[0] & 7);
    let all = n > 1 && o[0] & KNOWN == 0 && at as usize >= n - 1 && (0..n).all(|k| o[k] == o[0].wrapping_sub(k as u32));
    (all && b.insts[w as usize].result().is_int()).then(|| (w, at + 1 - n as u32))
}

#[test]
fn short_prefix_cannot_be_a_reversed_integer() {
    for n in [2, 4, 8] {
        assert_eq!(turned(&Body::default(), &[ZERO; 8], n), None);
    }
}

/// `x` without its lowest `at` bytes, as `ty`, which is not longer than what is left.
fn shifted(b: &Body, o: &mut Out, ty: Ty, x: Ref, at: u32, get: &dyn Fn(Ref) -> Ref) -> Ref {
    let from = b.insts[x.0 as usize].result();
    let mut x = get(x);
    if at > 0 {
        x = o.push(Op::LShr, from, 0, x, Ref::int(8 * at as i64).unwrap(), 0);
    }
    if from == ty { x } else { o.push(Op::Trunc, ty, 0, x, NONE, from as u32) }
}

/// The number of instructions that `build` makes.
fn cost(b: &Body, ty: Ty, r: &[Run], fixed: u64) -> u32 {
    let size = ty.bytes() as usize;
    let mut n = r.len() as u32 + (fixed != 0) as u32;
    n = n.saturating_sub(1);
    for &(to, v, at, len) in r {
        let from = b.insts[v as usize].result();
        if !from.is_int() {
            return u32::MAX;
        }
        let have = from.bytes() as usize;
        n += (at > 0) as u32;
        // What stands above the run must go, unless it falls out at the top.
        let above = at + len < have && to + len < size;
        if above && !matches!(len, 1 | 2 | 4) {
            return u32::MAX;
        }
        n += above as u32 + ((if above { len } else { have }) != size) as u32 + (to > 0) as u32;
    }
    n
}
fn build(b: &Body, o: &mut Out, ty: Ty, bytes: &[Byte; 8], get: &dyn Fn(Ref) -> Ref) -> Ref {
    let (r, fixed) = runs(bytes);
    let size = ty.bytes() as usize;
    let mut all: Option<Ref> = None;
    for (to, v, at, len) in r {
        let mut from = b.insts[v as usize].result();
        let mut x = get(Ref::value(v));
        if at > 0 {
            x = o.push(Op::LShr, from, 0, x, Ref::int(8 * at as i64).unwrap(), 0);
        }
        if at + len < from.bytes() as usize && to + len < size && !plant(60) {
            x = o.push(Op::Trunc, int_of(len), 0, x, NONE, from as u32);
            from = int_of(len);
        }
        if from.bytes() != size as u32 {
            x = o.push(if from.bytes() > size as u32 { Op::Trunc } else { Op::ZExt }, ty, 0, x, NONE, from as u32);
        }
        if to > 0 {
            x = o.push(Op::Shl, ty, 0, x, Ref::int(8 * to as i64).unwrap(), 0);
        }
        all = Some(all.map_or(x, |a| o.push(Op::Or, ty, 0, a, x, 0)));
    }
    let k = o.int(fixed, ty.bytes());
    match all {
        None => k,
        Some(a) if fixed == 0 || plant(61) => a,
        Some(a) => o.push(Op::Or, ty, 0, a, k, 0),
    }
}

/// What stands for instruction `v`, if not a copy of it. The new body takes what is made for it.
type Instead<'a> = &'a mut dyn FnMut(u32, &mut Body, &dyn Fn(Ref) -> Ref) -> Option<Ref>;
/// Copies `b` with some instructions replaced.
pub(crate) fn rewrite(b: &Body, out: &mut Body, instead: Instead) {
    crate::pick::tables(b, out);
    let mut map = vec![NONE; b.insts.len()];
    for q in &b.blocks {
        out.begin(q.cold != 0, false);
        out.blocks.last_mut().unwrap().landing = q.landing;
        for v in q.start..q.end {
            let get = |r: Ref| value(r).map_or(r, |v| map[v as usize]);
            if let Some(r) = instead(v, out, &get) {
                map[v as usize] = r;
                continue;
            }
            let mut i = b.insts[v as usize];
            let [x, y, z] = i.op.operands();
            if x {
                i.a = get(i.a);
            }
            if y {
                i.b = get(i.b);
            }
            if z {
                i.c = get(Ref(i.c)).0;
            }
            if i.op.has_list() {
                let mut l = b.list(i.c).to_vec();
                b.list_operands(&i, |k| l[k] = get(Ref(l[k])).0);
                i.c = out.add_list(&l);
            }
            map[v as usize] = out.push(i, b.place[v as usize]);
            if let Some(&f) = b.fact_of.get(v as usize) && f != 0 {
                out.fact_of.resize(map[v as usize].0 as usize, 0);
                out.fact_of.push(f);
            }
        }
        out.end();
    }
    if !b.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
}
