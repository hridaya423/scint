//! What vectors need after the optimizer and before the machine code. `whole` puts vectors together again that went through integer
//! registers in halves, because the optimizer moves memory in pieces of 8 bytes. `shifts` turns the shifts with a distance for each lane, which few
//! processors have, into those that all have. `pairs` makes one instruction on 32 bytes of two that do the same to 16 each, in functions
//! with AVX2: the filling writes every wide vector as halves. Source: our own; the idea of joining equal neighbours is the common one.
use crate::vector::{LIST, Needs, Shape, number};
use crate::*;

const N: Ref = Ref::NONE;
const NO: u32 = u32::MAX;

fn value(r: Ref) -> Option<usize> {
    (r.0 < 1 << 30).then_some(r.0 as usize)
}
fn bits(b: &Body, r: Ref) -> Option<u64> {
    if r == N {
        return None;
    }
    match r.kind() {
        Kind::Int(v) => Some(v as i64 as u64),
        Kind::Const(c) => if let Const::Bits(v) = b.consts[c as usize] { Some(v) } else { None },
        _ => None,
    }
}
/// The 16 bytes of a constant vector.
fn constant(b: &Body, r: Ref) -> Option<u128> {
    let i = b.insts[value(r)?];
    match i.op {
        Op::Join if i.ty == Ty::V128 => Some(bits(b, i.a)? as u128 | (bits(b, i.b)? as u128) << 64),
        Op::Splat if i.ty == Ty::V128 => {
            let (v, w) = (bits(b, i.a)? as u128, i.from().bytes() * 8);
            Some((0..128 / w).fold(0, |all, k| all | (v & ((1 << w) - 1)) << (k * w)))
        }
        _ => None,
    }
}

struct Out<'a> {
    b: &'a mut Body,
    place: u32,
}
impl Out<'_> {
    fn put(&mut self, op: Op, ty: Ty, aux: u16, a: Ref, b: Ref, c: u32) -> Ref {
        self.b.push(Inst { op, ty, aux, a, b, c }, self.place)
    }
    fn two(&mut self, name: &str, a: Ref, b: Ref, c: u32) -> Ref {
        self.put(Op::Vec, Ty::V128, number(name), a, b, c)
    }
    fn one(&mut self, name: &str, a: Ref, c: u32) -> Ref {
        self.two(name, a, a, c)
    }
    fn whole(&mut self, v: u128) -> Ref {
        let (lo, hi) = (self.b.int(v as u64 as i64), self.b.int((v >> 64) as u64 as i64));
        self.put(Op::Join, Ty::V128, 0, lo, hi, 0)
    }
    /// The shift `kind` ("psll", "psrl", "psra") of lanes of `w` bytes by the lanes of `by`. A distance that is too large gives anything.
    fn shift(&mut self, kind: &str, w: u32, x: Ref, by: Ref) -> Ref {
        if (kind, w) == ("psra", 8) {
            // No processor before AVX-512 has it. Zeros come in; then the sign, wherever it is now, is spread.
            let top = self.whole(1 << 63 | 1 << 127);
            let (v, sign) = (self.shift("psrl", 8, x, by), self.shift("psrl", 8, top, by));
            let v = self.put(Op::Xor, Ty::V128, 0, v, sign, 0);
            return self.two("psubq", v, sign, 0);
        }
        let letter = match w { 2 => "w", 4 => "d", _ => "q" };
        let name = format!("{kind}{letter}");
        let any = format!("{name}_v");
        if let Some(c) = constant(self.b, by) {
            let one = c & ((1 << (8 * w)) - 1);
            if (0..16 / w).all(|k| c >> (8 * w * k) & ((1 << (8 * w)) - 1) == one) {
                return self.one(&name, x, one.min(8 * w as u128 - 1) as u32);
            }
        }
        let d = value(by).map(|v| self.b.insts[v]);
        if let Some(d) = d.filter(|d| d.op == Op::Splat && d.from().bytes() == w || d.op == Op::Join && d.ty == Ty::V128 && d.a == d.b && w == 8) {
            let n = if w == 8 { d.a } else { self.put(Op::ZExt, Ty::I64, 0, d.a, N, d.c) };
            let zero = self.b.int(0);
            let n = self.put(Op::Join, Ty::V128, 0, n, zero, 0);
            return self.two(&any, x, n, 0);
        }
        match w {
            8 => {
                let low = self.two(&any, x, by, 0);
                let next = self.two("punpckhqdq", by, by, 0);
                let high = self.two(&any, x, next, 0);
                self.two("shufpd", low, high, 2)
            }
            4 => {
                let mask = self.whole(0xffff_ffff);
                let high = self.two("punpckhqdq", by, by, 0);
                let n = [self.put(Op::And, Ty::V128, 0, by, mask, 0), self.one("psrlq", by, 32), self.put(Op::And, Ty::V128, 0, high, mask, 0), self.one("psrldq", by, 12)];
                // The distance is the whole low half, so the second one needs its upper half gone, which `psrlq` has done.
                let r = n.map(|n| self.two(&any, x, n, 0));
                let (even, odd) = (self.two("shufpd", r[0], r[2], 2), self.two("shufpd", r[1], r[3], 2));
                let v = self.two("shufps", even, odd, 0xd8);
                self.one("pshufd", v, 0xd8)
            }
            _ => {
                let zero = self.whole(0);
                let [low, high] = ["punpcklwd", "punpckhwd"].map(|unpack| {
                    let n = self.two(unpack, by, zero, 0);
                    let v = if kind == "psra" {
                        let v = self.two(unpack, x, x, 0);
                        self.one("psrad", v, 16)
                    } else {
                        self.two(unpack, x, zero, 0)
                    };
                    let v = self.shift(kind, 4, v, n);
                    // What `packssdw` takes for the lower half is that half as a signed number.
                    let v = self.one("pslld", v, 16);
                    self.one("psrad", v, 16)
                });
                self.two("packssdw", low, high, 0)
            }
        }
    }
}

/// Room that is kept from one function to the next.
#[derive(Default)]
pub struct Late {
    pairs: bool,
    map: Vec<Ref>,
    uses: Vec<u32>,
    twin: Vec<u32>,
    is_high: Vec<bool>,
}

/// Whether `i` is a shift with a distance for each lane.
fn each_lane(i: &Inst) -> bool {
    i.op == Op::Vec && LIST[i.aux as usize].map == 0
}

impl Late {
    /// `pairs`: whether the machine part has vectors of 32 bytes.
    pub fn new(pairs: bool) -> Late {
        Late { pairs, ..Late::default() }
    }
    /// Returns whether it changed anything.
    pub fn run(&mut self, b: &mut Body, spare: &mut Body) -> bool {
        if !b.insts.iter().any(|i| matches!(i.ty, Ty::V128 | Ty::V256)) {
            return false;
        }
        let mut changed = self.whole(b);
        if changed {
            b.copy_into(spare, &mut self.map, &mut self.uses, |_, i| i);
            std::mem::swap(b, spare);
        }
        if self.carried(b) {
            Pairing::new(b, spare, self, false).run();
            std::mem::swap(b, spare);
            changed = true;
        }
        // SHRN keeps the same low half after signed and unsigned right shifts.
        #[cfg(target_arch = "aarch64")]
        for k in 0..b.insts.len() {
            let i = b.insts[k];
            if i.op != Op::Vec || i.c != 0 { continue; }
            let (bits, unsigned, signed) = match LIST[i.aux as usize].name {
                "xtn16" => (16, "lshr16", "lsar16"),
                "xtn32" => (32, "lshr32", "lsar32"),
                "xtn64" => (64, "lshr64", "lsar64"),
                _ => continue,
            };
            let Some(at) = value(i.a) else { continue };
            let shift = b.insts[at];
            if shift.op != Op::Vec || ![unsigned, signed].contains(&LIST[shift.aux as usize].name) {
                continue;
            }
            let Some(by) = constant(b, shift.b) else { continue };
            let mask = (1u128 << bits) - 1;
            let amount = by & mask;
            if (1..=bits / 2).contains(&amount)
                && by == u128::MAX / mask * amount
            {
                b.insts[k] = Inst { a: shift.a, b: shift.a, c: amount as u32, ..i };
                changed = true;
            }
        }
        let avx2 = self.pairs && b.needs & Needs::Avx2.bit() != 0;
        if (avx2 || !cfg!(target_arch = "aarch64")) && b.insts.iter().any(each_lane) {
            b.copy_into(spare, &mut self.map, &mut self.uses, |out, i| {
                if !each_lane(&i) {
                    return i;
                }
                let (name, w) = LIST[i.aux as usize].name.split_at(4);
                let kind = match name { "lshl" => "psll", "lshr" => "psrl", _ => "psra" };
                let place = out.place.last().copied().unwrap_or(0);
                let r = Out { b: out, place }.shift(kind, w.parse::<u32>().unwrap() / 8, i.a, i.b);
                Inst { op: Op::Same, ty: i.ty, aux: 0, a: r, b: N, c: 0 }
            });
            std::mem::swap(b, spare);
            changed = true;
        }
        if avx2 && b.insts.iter().filter(|i| i.ty == Ty::V128).count() > 1 && self.find(b) {
            Pairing::new(b, spare, self, true).run();
            std::mem::swap(b, spare);
            changed = true;
        }
        if changed {
            self.sweep(b, spare);
        }
        changed
    }

    /// Leaves out what nobody needs, also what only such things need.
    fn sweep(&mut self, b: &mut Body, spare: &mut Body) {
        loop {
            b.count_uses(&mut self.uses);
            let gone = |(k, i): (usize, &Inst)| self.uses[k] == 0 && !i.op.acts() && !(i.op == Op::Load && i.aux & (Mem::ORDER | Mem::VOLATILE) != 0);
            if !b.insts.iter().enumerate().any(gone) {
                return;
            }
            b.copy_into(spare, &mut self.map, &mut self.uses, |_, i| i);
            std::mem::swap(b, spare);
        }
    }

    /// Two loads or stores of 8 bytes beside each other that are the halves of a vector become one. In place.
    fn whole(&mut self, b: &mut Body) -> bool {
        let plain = |i: &Inst| i.ty == Ty::I64 && i.aux & (Mem::ORDER | Mem::VOLATILE) == 0;
        let mut changed = false;
        for q in 0..b.blocks.len() {
            let start = b.blocks[q].start as usize;
            // The last instruction that may write, and the last one that may read or write.
            let (mut wrote, mut touched) = (0, 0);
            for n in start..b.blocks[q].end as usize {
                let i = b.insts[n];
                match i.op {
                    Op::And | Op::Or if matches!(i.ty, Ty::V128 | Ty::V256) => {
                        for (x, y) in [(i.a, i.b), (i.b, i.a)] {
                            if let Some(d) = value(x).map(|k| b.insts[k])
                                && d.op == i.op && (d.a == y || d.b == y)
                            {
                                b.insts[n] = Inst { op: Op::Same, a: x, b: N, ..i };
                                changed = true;
                                break;
                            }
                        }
                    }
                    Op::Join if i.ty == Ty::V128 => {
                        if let (Some(l), Some(h)) = (value(i.a), value(i.b)) {
                            let (x, y) = (b.insts[l], b.insts[h]);
                            if (x.op, x.aux, y.op, y.aux) == (Op::Half, 0, Op::Half, 1) && x.a == y.a {
                                b.insts[n] = Inst { op: Op::Same, ty: Ty::V128, aux: 0, a: x.a, b: N, c: 0 };
                                changed = true;
                            } else if x.op == Op::Load && y.op == Op::Load && plain(&x) && plain(&y) && x.a == y.a && x.c.wrapping_add(8) == y.c && l.min(h) >= start.max(wrote) {
                                b.insts[n] = Inst { op: Op::Load, ty: Ty::V128, ..x };
                                changed = true;
                            }
                        }
                    }
                    // A lane's top bit says whether it is less than 0.
                    Op::Tops => {
                        if let Some(v) = value(i.a) {
                            let d = b.insts[v];
                            if d.op == Op::LaneCmp && d.ty == Ty::V128 && d.from() == Ty::I8 && d.aux == Cond::SGt as u16 && constant(b, d.a) == Some(0) {
                                b.insts[n].a = d.b;
                                changed = true;
                            }
                        }
                    }
                    Op::Store if plain(&i) && touched > start => {
                        let (m, f) = (touched - 1, b.insts[touched - 1]);
                        if f.op == Op::Store && plain(&f) && f.a == i.a && f.c.wrapping_add(8) == i.c
                            && let (Some(l), Some(h)) = (value(f.b), value(i.b))
                        {
                            let (x, y) = (b.insts[l], b.insts[h]);
                            if (x.op, x.aux, y.op, y.aux) == (Op::Half, 0, Op::Half, 1) && x.a == y.a {
                                b.insts[n] = Inst { op: Op::Store, ty: Ty::V128, b: x.a, ..f };
                                b.insts[m] = Inst { op: Op::Same, ty: Ty::None, aux: 0, a: N, b: N, c: 0 };
                                changed = true;
                            }
                        }
                    }
                    _ => {}
                }
                if i.op.acts() && !matches!(i.op, Op::Watch | Op::Param) {
                    (wrote, touched) = (n + 1, n + 1);
                }
                if i.op == Op::Load || i.op == Op::Store && !plain(&i) {
                    touched = 0;
                }
            }
        }
        changed
    }
    /// Blocks whose parameters come otherwise than one by one from every way in.
    fn fixed(b: &Body) -> Vec<bool> {
        let mut fixed: Vec<bool> = b.blocks.iter().map(|k| k.landing != 0).collect();
        fixed[0] = true;
        for i in &b.insts {
            b.edges(i, |to, _, before, unwinds| fixed[to as usize] |= before > 0 || unwinds);
        }
        fixed
    }
    fn clear(&mut self, n: usize) {
        self.twin.clear();
        self.twin.resize(n, NO);
        self.is_high.clear();
        self.is_high.resize(n, false);
    }
    /// Pairs of parameters of 8 bytes that everybody inside joins and some way in has as the halves of a vector.
    fn carried(&mut self, b: &Body) -> bool {
        self.clear(b.insts.len());
        let param = |v: usize| b.insts[v].op == Op::Param && b.insts[v].ty == Ty::I64;
        let fixed = Self::fixed(b);
        let mut may = vec![false; b.insts.len()];
        for (k, _) in b.blocks.iter().zip(&fixed).filter(|(_, fixed)| !**fixed) {
            (k.start as usize..k.end as usize - 1).for_each(|l| may[l] = param(l) && param(l + 1));
        }
        // Joined with its neighbour here or further on, and here or before made of the halves of a vector.
        let (mut joined, mut halves) = (vec![false; b.insts.len()], vec![false; b.insts.len()]);
        for i in b.insts.iter().filter(|i| i.op == Op::Join && i.ty == Ty::V128) {
            if let (Some(l), Some(h)) = (value(i.a), value(i.b)) && h == l + 1 && may[l] {
                joined[l] = true;
            }
        }
        if !joined.contains(&true) {
            return false;
        }
        Self::each_use(b, |user, v| {
            let i = &b.insts[user];
            let passed = i.ends_block_with_edges() && !(0..3).any(|s| i.op.operands()[s] && Self::operands(i)[s].0 as usize == v);
            if param(v) && !passed && !(i.op == Op::Join && (i.a.0 as usize == v || i.b.0 as usize == v) && i.b.0 == i.a.0.wrapping_add(1)) {
                may[v] = false;
                if v > 0 {
                    may[v - 1] = false;
                }
            }
        });
        let mut ways = vec![];
        for i in &b.insts {
            b.edges(i, |to, args, before, _| {
                let start = (b.blocks[to as usize].start + before) as usize;
                for (j, w) in args.windows(2).enumerate().filter(|(j, _)| may[start + j]) {
                    if let (Some(l), Some(h)) = (value(Ref(w[0])), value(Ref(w[1]))) {
                        let (x, y) = (b.insts[l], b.insts[h]);
                        halves[start + j] |= (x.op, x.aux, y.op, y.aux) == (Op::Half, 0, Op::Half, 1) && x.a == y.a;
                        if h == l + 1 && may[l] {
                            ways.push((l, start + j));
                        }
                    }
                }
            });
        }
        loop {
            let mut more = false;
            for &(from, to) in &ways {
                more |= halves[from] && !halves[to] || joined[to] && !joined[from];
                halves[to] |= halves[from];
                joined[from] |= joined[to];
            }
            if !more {
                break;
            }
        }
        if self.pairs && b.needs & Needs::Avx2.bit() != 0 {
            // A sliding window only reads the upper 16 bytes of its predecessor.
            // Keep the lower half in the same vector instead of unpacking it on every edge.
            for q in b.blocks.iter().filter(|q| q.params >= 4) {
                for l in q.start as usize..(q.start + q.params as u32 - 3) as usize {
                    if may[l] && halves[l] && !joined[l + 1] && may[l + 2] && halves[l + 2] && joined[l + 2] {
                        joined[l] = true;
                    }
                }
            }
        }
        let mut found = false;
        for l in 0..b.insts.len() {
            if may[l] && joined[l] && halves[l] && self.twin[l] == NO && self.twin[l + 1] == NO {
                self.pair(l, l + 1);
                found = true;
            }
        }
        found
    }

    fn may_pair(i: &Inst) -> bool {
        if i.ty != Ty::V128 {
            return false;
        }
        match i.op {
            Op::Load | Op::Store => i.aux & (Mem::ORDER | Mem::VOLATILE) == 0,
            Op::And | Op::Or | Op::Xor | Op::Select | Op::LaneCmp | Op::Splat => true,
            Op::Vec => {
                let v = &LIST[i.aux as usize];
                matches!(v.shape, Shape::Two | Shape::One | Shape::ShiftBy(_) | Shape::Shift) && !matches!(v.needs, Needs::Aes | Needs::Clmul | Needs::Sha) && v.map != 0
            }
            _ => false,
        }
    }
    /// The operands that are vectors: which of a, b, c.
    fn vectors(i: &Inst) -> [bool; 3] {
        match i.op {
            Op::Store => [false, true, false],
            Op::And | Op::Or | Op::Xor | Op::LaneCmp => [true, true, false],
            Op::Select => [false, true, true],
            Op::Vec => [true, LIST[i.aux as usize].shape != Shape::Shift, false],
            _ => [false; 3],
        }
    }
    fn operands(i: &Inst) -> [Ref; 3] {
        [i.a, i.b, Ref(i.c)]
    }
    fn pair(&mut self, l: usize, h: usize) {
        self.twin[l] = h as u32;
        self.twin[h] = l as u32;
        self.is_high[h] = true;
    }
    fn part(&mut self, l: usize) {
        let h = std::mem::replace(&mut self.twin[l], NO) as usize;
        self.twin[h] = NO;
        self.is_high[h] = false;
    }
    /// The upper half that belongs to `x`, or nothing.
    fn upper(&self, x: Ref) -> Option<Ref> {
        value(x).filter(|&x| self.twin[x] != NO && !self.is_high[x]).map(|x| Ref(self.twin[x]))
    }

    /// Looks for halves; false if there are none that are worth it. `twin` and `is_high` say what belongs together.
    fn find(&mut self, b: &Body) -> bool {
        const ALIGN: u16 = number("palignr");
        let n = b.insts.len();
        self.clear(n);
        // Parameters may be paired if every way in names its arguments one by one.
        let fixed = Self::fixed(b);
        let mut block_of = vec![0u32; n];
        for (q, k) in b.blocks.iter().enumerate() {
            (k.start..k.end).for_each(|v| block_of[v as usize] = q as u32);
        }
        // The users of each value, by operand.
        let param = |v: usize| (b.insts[v].op == Op::Param && b.insts[v].ty == Ty::V128 && !fixed[block_of[v] as usize]).then_some(block_of[v]);
        for _ in 0..3 {
            let before = self.twin.iter().filter(|t| **t != NO).count();
            let mut users: Vec<Vec<u32>> = vec![vec![]; n];
            let mut loads: Vec<usize> = vec![];
            for (q, k) in b.blocks.iter().enumerate() {
                loads.clear();
                for h in k.start as usize..k.end as usize {
                    let i = &b.insts[h];
                    if !Self::may_pair(i) {
                        // Parameters whose values on some way in belong together.
                        if i.ends_block_with_edges() {
                            let mut found = vec![];
                            b.edges(i, |to, args, before, _| {
                                if before > 0 || fixed[to as usize] {
                                    return;
                                }
                                let start = b.blocks[to as usize].start as usize;
                                for (j, w) in args.windows(2).enumerate() {
                                    if self.upper(Ref(w[0])) == Some(Ref(w[1])) {
                                        found.push(start + j);
                                    }
                                }
                            });
                            for p in found {
                                if self.twin[p] == NO && self.twin[p + 1] == NO && param(p).is_some() && param(p + 1).is_some() {
                                    self.pair(p, p + 1);
                                }
                            }
                        }
                        continue;
                    }
                    let (o, v) = (Self::operands(i), Self::vectors(i));
                    if self.twin[h] == NO {
                        if i.op == Op::Load {
                            let same = |l: &&usize| { let j = &b.insts[**l]; j.a == i.a && j.c.wrapping_add(16) == i.c && self.twin[**l] == NO };
                            if let Some(&l) = loads.iter().rev().take(16).find(same) {
                                self.pair(l, h);
                            }
                        } else if let Some(l) = (0..3).filter(|&s| v[s]).find_map(|s| {
                            let x = value(o[s]).filter(|&x| self.is_high[x])?;
                            users[self.twin[x] as usize].iter().map(|&l| l as usize).find(|&l| {
                                let j = &b.insts[l];
                                let p = Self::operands(j);
                                let number = |i: &Inst| if i.op == Op::Select { 0 } else if i.op == Op::Store { i.c.wrapping_sub(16) } else { i.c };
                                let numbers = if i.op == Op::Store { j.c == number(i) } else { number(j) == number(i) };
                                l != h && block_of[l] as usize == q && self.twin[l] == NO && (j.op, j.ty) == (i.op, i.ty) && (j.aux == i.aux || i.op == Op::Store) && numbers
                                    && (0..3).all(|s| match (v[s], i.op.operands()[s]) {
                                        (_, false) => true,
                                        (false, _) => p[s] == o[s],
                                        // Sliding windows align the low half with its predecessor and the high half with the low.
                                        (true, _) if s == 1 && i.op == Op::Vec && i.aux == ALIGN && j.a == i.b => true,
                                        _ => self.upper(p[s]) == Some(o[s]) || p[s] == o[s] || constant(b, p[s]).is_some() && constant(b, o[s]).is_some()
                                            || value(p[s]).zip(value(o[s])).is_some_and(|(x, y)| self.twin[x] == NO && self.twin[y] == NO && x < y && param(x).is_some() && param(x) == param(y)),
                                    })
                            })
                        }) {
                            self.pair(l, h);
                            let p = Self::operands(&b.insts[l]);
                            for s in (0..3).filter(|&s| v[s] && p[s] != o[s]) {
                                if let (Some(x), Some(y)) = (value(p[s]), value(o[s]))
                                    && self.twin[x] == NO && self.twin[y] == NO && param(x).is_some() && param(x) == param(y) && y == x + 1
                                {
                                    self.pair(x, y);
                                }
                            }
                        }
                    }
                    if i.op == Op::Load {
                        loads.push(h);
                    }
                    for s in (0..3).filter(|&s| v[s]) {
                        if let Some(x) = value(o[s]) && users[x].last() != Some(&(h as u32)) {
                            users[x].push(h as u32);
                        }
                    }
                }
            }
            if self.twin.iter().filter(|t| **t != NO).count() == before {
                break;
            }
        }
        self.check(b, &block_of);
        self.weigh(b);
        self.twin.iter().any(|t| *t != NO)
    }

    /// Every use of a value: the user, and the value.
    fn each_use(b: &Body, mut f: impl FnMut(usize, usize)) {
        for (k, i) in b.insts.iter().enumerate() {
            let o = i.op.operands();
            let all = Self::operands(i);
            (0..3).filter(|&s| o[s] && !(i.op == Op::Watch)).filter_map(|s| value(all[s])).for_each(|v| f(k, v));
            if i.op.has_list() {
                let l = b.list(i.c);
                b.list_operands(i, |w| if let Some(v) = value(Ref(l[w])) { f(k, v) });
            }
        }
    }

    /// Takes apart what may not move: the lower half goes down to the place of the upper one.
    fn check(&mut self, b: &Body, block_of: &[u32]) {
        for l in 0..b.insts.len() {
            let i = &b.insts[l];
            if self.twin[l] == NO || self.is_high[l] || !matches!(i.op, Op::Load | Op::Store) {
                continue;
            }
            let between = &b.insts[l + 1..self.twin[l] as usize];
            let reads = i.op == Op::Store && between.iter().any(|j| j.op == Op::Load);
            if reads || between.iter().any(|j| j.op.acts() && j.op != Op::Watch && j.op != Op::Param) {
                self.part(l);
            }
        }
        loop {
            let mut wrong = vec![];
            Self::each_use(b, |user, v| {
                if self.twin[v] == NO || self.is_high[v] || b.insts[v].op == Op::Param {
                    return;
                }
                let h = self.twin[v] as usize;
                let at = if self.twin[user] != NO && !self.is_high[user] && b.insts[user].op != Op::Param { self.twin[user] as usize } else { user };
                if block_of[at] == block_of[h] && at <= h {
                    wrong.push(v);
                }
            });
            if wrong.is_empty() {
                return;
            }
            wrong.into_iter().for_each(|l| if self.twin[l] != NO { self.part(l) });
        }
    }

    /// Takes apart the groups in which moving halves around costs as much as the pairs save.
    fn weigh(&mut self, b: &Body) {
        let n = b.insts.len();
        let mut group: Vec<u32> = (0..n as u32).collect();
        fn root(g: &mut [u32], mut k: u32) -> u32 {
            while g[k as usize] != k {
                g[k as usize] = g[g[k as usize] as usize];
                k = g[k as usize];
            }
            k
        }
        let low = |s: &Self, v: usize| if s.is_high[v] { s.twin[v] } else { v as u32 };
        let mut links = vec![];
        Self::each_use(b, |user, v| {
            if self.twin[v] != NO && self.twin[user] != NO {
                links.push((low(self, user), low(self, v)));
            }
        });
        // The two sides of an edge: a paired parameter and what it gets.
        let mut costs: Vec<(u32, i32)> = vec![];
        for i in &b.insts {
            b.edges(i, |to, args, before, _| {
                let start = (b.blocks[to as usize].start + before) as usize;
                for (j, &a) in args.iter().enumerate() {
                    let p = start + j;
                    if self.twin[p] == NO || self.is_high[p] {
                        continue;
                    }
                    if self.upper(Ref(a)) == Some(Ref(args[j + 1])) { links.push((p as u32, a)) } else { costs.push((p as u32, 1)) }
                }
            });
        }
        for (x, y) in links {
            let (x, y) = (root(&mut group, x), root(&mut group, y));
            group[x as usize] = y;
        }
        // An upper half that somebody needs alone has to be taken out, once.
        let mut out = vec![false; n];
        for (k, i) in b.insts.iter().enumerate() {
            if self.twin[k] != NO && !self.is_high[k] {
                let j = &b.insts[self.twin[k] as usize];
                let (p, o, v) = (Self::operands(i), Self::operands(j), Self::vectors(i));
                if i.op != Op::Param {
                    let joins = (0..3).filter(|&s| v[s] && self.upper(p[s]) != Some(o[s])).count() as i32;
                    costs.push((k as u32, joins));
                }
                costs.push((k as u32, -1));
            }
        }
        Self::each_use(b, |user, v| {
            if self.is_high[v] && self.twin[user] == NO && !b.insts[user].op.ends_block() && !out[v] {
                out[v] = true;
                costs.push((self.twin[v], if b.insts[user].op == Op::Tops { -1 } else { 1 }));
            }
        });
        let mut sum = vec![0; n];
        for (k, c) in costs {
            sum[root(&mut group, k) as usize] += c;
        }
        for l in 0..n {
            if self.twin[l] != NO && !self.is_high[l] && sum[root(&mut group, l as u32) as usize] >= 0 {
                self.part(l);
            }
        }
    }
}

impl Inst {
    fn ends_block_with_edges(&self) -> bool {
        matches!(self.op, Op::Invoke | Op::Jump | Op::Branch | Op::Switch)
    }
}

/// Writes the body with the pairs that were found.
struct Pairing<'a> {
    b: &'a Body,
    out: &'a mut Body,
    map: Vec<Ref>,
    /// Of a lower half: the whole.
    wide: Vec<Ref>,
    /// Of a vector whose lanes are all the same: the one of 32 bytes. Made beside it, so that it stays outside of loops.
    both: Vec<Ref>,
    /// A half that was taken out, and the block where.
    half: Vec<(u32, Ref)>,
    twin: &'a [u32],
    is_high: &'a [bool],
    /// Whether it makes vectors of 32 bytes.
    whole: bool,
    block: u32,
}
impl<'a> Pairing<'a> {
    fn new(b: &'a Body, out: &'a mut Body, late: &'a Late, whole: bool) -> Self {
        let n = b.insts.len();
        Pairing { b, out, map: vec![N; n], wide: vec![N; n], both: vec![N; n], half: vec![(NO, N); n], twin: &late.twin, is_high: &late.is_high, whole, block: 0 }
    }
    fn put(&mut self, op: Op, ty: Ty, aux: u16, a: Ref, b: Ref, c: u32, place: u32) -> Ref {
        self.out.push(Inst { op, ty, aux, a, b, c }, place)
    }
    /// The new name of a value.
    fn one(&mut self, r: Ref, place: u32) -> Ref {
        let Some(v) = value(r) else { return r };
        if self.twin[v] == NO {
            return self.map[v];
        }
        if self.half[v].0 == self.block {
            return self.half[v].1;
        }
        let (l, c) = if self.is_high[v] { (self.twin[v] as usize, 1) } else { (v, 0) };
        let w = self.wide[l];
        let h = if self.b.insts[v].ty == Ty::I64 { self.put(Op::Half, Ty::I64, c as u16, w, N, 0, place) } else { self.put(Op::Vec, Ty::V128, number("vextracti128"), w, w, c, place) };
        self.half[v] = (self.block, h);
        h
    }
    /// Two halves as one value.
    fn two(&mut self, x: Ref, y: Ref, place: u32) -> Ref {
        let (Some(i), Some(j)) = (value(x), value(y)) else {
            let (x, y) = (self.one(x, place), self.one(y, place));
            return self.put(Op::Join, Ty::V128, 0, x, y, 0, place);
        };
        if self.twin[i] == y.0 && !self.is_high[i] {
            return self.wide[i];
        }
        let (d, e) = (self.b.insts[i], self.b.insts[j]);
        if d.ty == Ty::I64 {
            if (d.op, d.aux, e.op, e.aux) == (Op::Half, 0, Op::Half, 1) && d.a == e.a {
                return self.one(d.a, place);
            }
            let (x, y) = (self.one(x, place), self.one(y, place));
            return self.put(Op::Join, Ty::V128, 0, x, y, 0, place);
        }
        if self.both[i] != N && (x == y || constant(self.b, x).is_some_and(|k| constant(self.b, y) == Some(k))) {
            return self.both[i];
        }
        if self.twin[i] != NO && self.twin[j] != NO {
            let of = |v: usize| if self.is_high[v] { (self.wide[self.twin[v] as usize], 1) } else { (self.wide[v], 0) };
            let ((p, c), (q, e)) = (of(i), of(j));
            return self.put(Op::Vec, Ty::V256, number("vperm2i128"), p, q, c | (2 + e) << 4, place);
        }
        let (x, y) = (self.one(x, place), self.one(y, place));
        self.put(Op::Join, Ty::V256, 0, x, y, 0, place)
    }
    fn list(&mut self, i: &Inst, place: u32) -> u32 {
        let b = self.b;
        let l = b.list(i.c);
        let mut new: Vec<u32> = vec![];
        if !i.ends_block_with_edges() {
            new.extend_from_slice(l);
            let mut at = vec![];
            b.list_operands(i, |k| at.push(k));
            at.into_iter().for_each(|k| new[k] = self.one(Ref(l[k]), place).0);
            return self.out.add_list(&new);
        }
        let mut k = 0;
        if i.op == Op::Invoke {
            new.push(l[0]);
            k = 1 + l[0] as usize;
            for w in &l[1..k] {
                new.push(self.one(Ref(*w), place).0);
            }
        }
        let mut first = true;
        while k < l.len() {
            if i.op == Op::Switch && !first {
                new.push(l[k]);
                k += 1;
            }
            first = false;
            let (to, n) = (l[k], l[k + 1] as usize);
            new.extend([to, 0]);
            let at = new.len();
            // Only blocks that get all their parameters this way have pairs among them.
            let q = &b.blocks[to as usize];
            let mut j = 0;
            while j < n {
                let p = q.start as usize + j;
                let paired = b.insts[p].op == Op::Param && self.twin[p] != NO && !self.is_high[p];
                let v = if paired { self.two(Ref(l[k + 2 + j]), Ref(l[k + 3 + j]), place) } else { self.one(Ref(l[k + 2 + j]), place) };
                new.push(v.0);
                j += 1 + paired as usize;
            }
            new[at - 1] = (new.len() - at) as u32;
            k += 2 + n;
        }
        self.out.add_list(&new)
    }
    fn run(mut self) {
        let b = self.b;
        self.out.clear();
        b.copy_tables(self.out);
        for (q, k) in b.blocks.iter().enumerate() {
            self.block = q as u32;
            self.out.begin(k.cold != 0, false);
            self.out.blocks.last_mut().unwrap().landing = k.landing;
            let mut number_of = 0;
            for n in k.start as usize..k.end as usize {
                let (mut i, place) = (b.insts[n], b.place[n]);
                if i.op == Op::Param {
                    if self.is_high[n] {
                        continue;
                    }
                    if q > 0 {
                        i.c = number_of;
                    }
                    number_of += 1;
                    if self.twin[n] != NO {
                        i.ty = if i.ty == Ty::I64 { Ty::V128 } else { Ty::V256 };
                        self.wide[n] = self.out.push(i, place);
                        continue;
                    }
                } else if self.twin[n] != NO {
                    if self.is_high[n] {
                        let l = self.twin[n] as usize;
                        let j = b.insts[l];
                        let v = Late::vectors(&j);
                        let mut w = Inst { ty: Ty::V256, ..j };
                        let o = j.op.operands();
                        w.a = if v[0] { self.two(j.a, i.a, place) } else if o[0] { self.one(j.a, place) } else { j.a };
                        w.b = if v[1] { self.two(j.b, i.b, place) } else if o[1] { self.one(j.b, place) } else { j.b };
                        w.c = if v[2] { self.two(Ref(j.c), Ref(i.c), place).0 } else if o[2] { self.one(Ref(j.c), place).0 } else { j.c };
                        if w.op == Op::Vec {
                            let x = &LIST[w.aux as usize];
                            if !x.has_two() {
                                w.b = w.a;
                            }
                            if x.name == "shufpd" {
                                w.c = 5 * (w.c & 3);
                            }
                        }
                        self.wide[l] = self.out.push(w, place);
                    }
                    continue;
                }
                if i.op == Op::Same {
                    self.map[n] = self.one(i.a, place);
                    continue;
                }
                if i.op == Op::Join && let Some(l) = value(i.a) && self.twin[l] == i.b.0 && !self.is_high[l] && i.ty == Ty::V128 {
                    self.map[n] = self.wide[l];
                    continue;
                }
                if let Some((v, long)) = self.tops(n) {
                    let w = self.wide[v];
                    let mut r = self.put(Op::Tops, Ty::I32, 0, w, N, 0, place);
                    if long {
                        r = self.put(Op::ZExt, Ty::I64, 0, r, N, Ty::I32 as u32, place);
                    }
                    self.map[n] = r;
                    continue;
                }
                let o = i.op.operands();
                if i.op == Op::Watch && value(i.a).is_some_and(|v| self.twin[v] != NO) {
                    // Nobody takes a vector apart for a debugger.
                    i.a = N;
                } else if o[0] {
                    i.a = self.one(i.a, place);
                }
                if o[1] {
                    i.b = self.one(i.b, place);
                }
                if o[2] {
                    i.c = self.one(Ref(i.c), place).0;
                }
                if i.op.has_list() {
                    i.c = self.list(&i, place);
                }
                let new = self.out.push(i, place);
                self.map[n] = new;
                if self.whole && i.ty == Ty::V128 {
                    if i.op == Op::Splat {
                        self.both[n] = self.put(Op::Splat, Ty::V256, 0, i.a, N, i.c, place);
                    } else if i.op == Op::Join && i.a == i.b {
                        self.both[n] = self.put(Op::Splat, Ty::V256, 0, i.a, N, Ty::I64 as u32, place);
                    }
                }
                let f = b.fact(n as u32);
                if f != Fact::default() {
                    self.out.know(new.0, f);
                }
            }
            self.out.end();
        }
        if !self.out.fact_of.is_empty() {
            let n = self.out.insts.len();
            self.out.fact_of.resize(n, 0);
        }
    }
    /// The top bits of both halves of a pair put together: the lower half, and whether the result has 64 bits.
    fn tops(&self, n: usize) -> Option<(usize, bool)> {
        let b = self.b;
        let i = b.insts[n];
        if !matches!(i.op, Op::Or | Op::Add | Op::Xor) || !matches!(i.ty, Ty::I32 | Ty::I64) {
            return None;
        }
        let short = |r: Ref| -> Option<usize> {
            let d = b.insts[value(r)?];
            let d = if d.op == Op::ZExt && d.c == Ty::I32 as u32 { b.insts[value(d.a)?] } else { d };
            if d.op == Op::Tops { value(d.a) } else { None }
        };
        for (x, y) in [(i.a, i.b), (i.b, i.a)] {
            let Some(s) = value(y).map(|v| b.insts[v]) else { continue };
            if s.op == Op::Shl && bits(b, s.b) == Some(16)
                && let (Some(l), Some(h)) = (short(x), short(s.a))
                && self.twin[l] == h as u32 && !self.is_high[l]
            {
                return Some((l, i.ty == Ty::I64));
            }
        }
        None
    }
}
