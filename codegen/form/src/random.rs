//! Random valid bodies for tests and timing.
use crate::vector::{LIST, Needs, Shape, number};
use crate::*;

const N: Ref = Ref::NONE;

pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// About `size` instructions: a chain of blocks with branches that meet again, loops, calls that can unwind, templates if asked.
pub fn body(r: &mut Rng, size: usize, template: bool, b: &mut Body) {
    b.clear();
    let i = |op, ty, aux, a, b, c| Inst { op, ty, aux, a, b, c };
    let slot = |r: &mut Rng| if template && r.next(2) == 0 { Slot { size: Const::SizeOf(0), align: Const::AlignOf(0) } } else { Slot { size: Const::Bits(16), align: Const::Bits(8) } };
    let s = slot(r);
    b.slots.push(s);
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
    let (int1, ptr1) = (arg(Ty::I64), arg(Ty::Ptr));
    b.add_sig(Conv::Rust, 0, &[int1, ptr1], &[int1]);
    let sig = b.add_sig(Conv::C, VARIADIC, &[int1, ptr1], &[int1]);
    let sig_drop = b.add_sig(Conv::Rust, NO_UNWIND, &[ptr1], &[]);
    let sig_may = b.add_sig(Conv::Rust, 0, &[int1], &[int1]);
    b.begin(false, false);
    let mut int = vec![b.push(i(Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0), 1)];
    let mut ptr = vec![b.push(i(Op::Param, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 1), 1)];
    b.know(ptr[0].0, Fact { lo: 0, hi: 0, flags: NOT_NULL | ALONE });
    let mut place = 1;
    while b.insts.len() < size {
        for _ in 0..2 + r.next(8) {
            place += 1;
            let (x, y, p) = (int[r.next(int.len())], int[r.next(int.len())], ptr[r.next(ptr.len())]);
            match r.next(if template { 14 } else { 12 }) {
                0 => int.push(b.push(i(Op::Load, Ty::I64, 0, p, Ref::NONE, 8 * r.next(9) as u32), place)),
                1 => drop(b.push(i(Op::Store, Ty::I64, 0, p, x, 8 * r.next(9) as u32), place)),
                2 => ptr.push(b.push(i(Op::Offset, Ty::Ptr, 0, p, x, 0), place)),
                3 => {
                    let v = b.push(i(Op::AddO, Ty::I64, 0, x, y, 0), place);
                    b.push(i(Op::Second, Ty::I8, 0, v, Ref::NONE, 0), place);
                    int.push(v);
                }
                4 => {
                    let f = if template && r.next(2) == 0 { Sym::Method(0, 1) } else { Sym::Global(r.next(5) as u64) };
                    let (f, l) = (b.sym(f), b.add_list(&[x.0, p.0]));
                    int.push(b.push(i(Op::Call, Ty::I64, 0, f, sig, l), place));
                }
                5 => {
                    let n = if template { b.constant(Const::SizeOf(0)) } else { b.int(1 << 40) };
                    let q = b.push(i(Op::SlotAddr, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 0), place);
                    b.push(i(Op::Copy, Ty::None, 0, q, p, n.0), place);
                }
                9 => {
                    let how = order::ACQ_REL | (r.next(Change::ALL.len()) as u16) << Atomic::CHANGE;
                    int.push(b.push(i(Op::Rmw, Ty::I64, how, p, x, 0), place));
                    let v = b.push(i(Op::CmpXchg, Ty::I64, order::SEQ_CST | order::RELAXED << Atomic::FAILURE, p, x, y.0), place);
                    b.push(i(Op::Second, Ty::I8, 0, v, Ref::NONE, 0), place);
                    b.push(i(Op::Fence, Ty::None, order::ACQUIRE, Ref::NONE, Ref::NONE, 0), place);
                }
                10 => {
                    let s = b.sym(Sym::Global(77));
                    let t = b.push(i(Op::ThreadAddr, Ty::Ptr, 0, s, Ref::NONE, 0), place);
                    b.push(i(Op::Load, Ty::I64, order::ACQUIRE, t, Ref::NONE, 0), place);
                    b.push(i(Op::Set, Ty::None, 0, p, Ref::int(0).unwrap(), Ref::int(64).unwrap().0), place);
                }
                11 => {
                    b.push(i(Op::Watch, Ty::None, 0, x, Ref::NONE, r.next(9) as u32), place);
                    b.push(i(Op::Watch, Ty::None, 1, p, Ref::NONE, 9), place);
                }
                12 => {
                    let t = b.add_type(Type::Param(0));
                    int.push(b.push(i(Op::TagOf, Ty::I64, 0, p, Ref::NONE, t), place));
                    b.push(i(Op::SetTag, Ty::None, 0, p, Ref::int(1).unwrap(), t), place);
                }
                13 => {
                    let t = b.add_type(Type::Param(0));
                    let q = b.push(i(Op::SlotAddr, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 0), place);
                    b.push(i(Op::Move, Ty::None, 0, q, p, t), place);
                    b.push(i(Op::DropVal, Ty::None, 0, q, Ref::NONE, t), place);
                }
                _ => {
                    let op = [Op::Add, Op::Sub, Op::Mul, Op::And, Op::Xor][r.next(5)];
                    let y = if r.next(2) == 0 { b.int(r.next(100) as i64 - 50) } else { y };
                    let v = b.push(i(op, Ty::I64, 0, x, y, 0), place);
                    b.know(v.0, if r.next(4) == 0 { Fact { lo: 0, hi: 99, flags: RANGE } } else { Fact::default() });
                    int.push(v);
                }
            }
        }
        let (x, p, next) = (int[r.next(int.len())], ptr[r.next(ptr.len())], b.blocks.len() as u32);
        let (ni, np) = (int.len(), ptr.len());
        match r.next(3) {
            0 => {
                // One arm, then both ways meet with a parameter.
                let c = b.push(i(Op::Cmp, Ty::I64, 0, x, Ref::int(7).unwrap(), 0), place);
                let l = b.add_list(&[next, 0, next + 1, 1, x.0]);
                b.push(i(Op::Branch, Ty::None, 0, c, Ref::NONE, l), place);
                b.end();
                b.begin(r.next(4) == 0, false);
                let v = b.push(i(Op::Mul, Ty::I64, 0, x, Ref::int(3).unwrap(), 0), place);
                let l = b.add_list(&[next + 1, 1, v.0]);
                b.push(i(Op::Jump, Ty::None, 0, Ref::NONE, Ref::NONE, l), place);
                b.end();
                b.begin(false, false);
                int.push(b.push(i(Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0), place));
            }
            1 => {
                // A loop of one block.
                let l = b.add_list(&[next, 1, x.0]);
                b.push(i(Op::Jump, Ty::None, 0, Ref::NONE, Ref::NONE, l), place);
                b.end();
                b.begin(false, false);
                let n = b.push(i(Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0), place);
                let m = b.push(i(Op::Sub, Ty::I64, 0, n, Ref::int(1).unwrap(), 0), place);
                let c = b.push(i(Op::Cmp, Ty::I64, 1, m, Ref::int(0).unwrap(), 0), place);
                let l = b.add_list(&[next, 1, m.0, next + 1, 0]);
                b.push(i(Op::Branch, Ty::None, 0, c, Ref::NONE, l), place);
                b.end();
                b.begin(false, false);
                int.push(n);
            }
            _ => {
                let f = b.sym(Sym::Global(9));
                let l = b.add_list(&[1, x.0, next + 1, 1, x.0, next, 1, p.0]);
                b.push(i(Op::Invoke, Ty::None, 1, f, sig_may, l), place);
                b.end();
                b.begin(true, true);
                let e = b.push(i(Op::Param, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 0), place);
                let q = b.push(i(Op::Param, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 1), place);
                let d = b.sym(if template { Sym::Drop(0) } else { Sym::Global(8) });
                let l = b.add_list(&[q.0]);
                b.push(i(Op::Call, Ty::None, 0, d, sig_drop, l), place);
                b.push(i(Op::Resume, Ty::None, 0, e, Ref::NONE, 0), place);
                b.end();
                b.begin(false, false);
                int.push(b.push(i(Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0), place));
                int.push(b.push(i(Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 1), place));
            }
        }
        debug_assert!(ni <= int.len() && np == ptr.len());
    }
    let l = b.add_list(&[int[int.len() - 1].0]);
    b.push(i(Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l), place);
    b.end();
    let n = b.insts.len();
    b.fact_of.resize(n, 0);
}

/// `fn(i64, *mut [u8; 256]) -> i64` that can run, with vectors of 32 bytes written as halves, as the filling does, some shifts by lanes,
/// a loop, and here and there a half that is used alone. It needs AVX2.
pub fn halves(r: &mut Rng, size: usize, b: &mut Body) {
    b.clear();
    b.needs = (1 << 8) - 1 & !(1 << 0);
    let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
    let out = b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
    let mut g = Gen { b, r, int: Default::default(), float: Vec::new(), ptr: Vec::new(), out, end: 0 };
    g.b.begin(false, false);
    let x = g.put(Op::Param, Ty::I64, 0, N, N, 0);
    let p = g.put(Op::Param, Ty::Ptr, 0, N, N, 1);
    let mut all: Vec<[Ref; 2]> = vec![];
    let mut sum = x;
    let load = |g: &mut Gen, all: &mut Vec<[Ref; 2]>| {
        let at = g.r.next(224) as u32;
        let v = [0, 16].map(|k| in_pieces_load(g, p, at + k));
        all.push(v);
    };
    (0..3).for_each(|_| load(&mut g, &mut all));
    let mut lone = all[0][0];
    let steps = |g: &mut Gen, all: &mut Vec<[Ref; 2]>, lone: &mut Ref, sum: &mut Ref, n: usize| {
        for _ in 0..n {
            let (v, w) = (all[all.len() - 1 - g.r.next(all.len().min(4))], all[g.r.next(all.len())]);
            match g.r.next(16) {
                0 | 1 => load(g, all),
                2 | 3 => {
                    let at = g.r.next(224) as u32;
                    let _ = [0, 1].map(|k| in_pieces_store(g, p, v[k], at + 16 * k as u32));
                }
                4 => {
                    let v = if g.r.next(3) == 0 {
                        let zero = g.put(Op::Splat, Ty::V128, 0, Ref::int(0).unwrap(), N, Ty::I8 as u32);
                        v.map(|v| g.put(Op::LaneCmp, Ty::V128, Cond::SGt as u16, zero, v, Ty::I8 as u32))
                    } else { v };
                    let m = v.map(|v| g.put(Op::Tops, Ty::I32, 0, v, N, 0));
                    let long = g.r.next(2) == 0;
                    let (t, m) = if long { (Ty::I64, m.map(|m| g.put(Op::ZExt, Ty::I64, 0, m, N, Ty::I32 as u32))) } else { (Ty::I32, m) };
                    let h = g.put(Op::Shl, t, 0, m[1], Ref::int(16).unwrap(), 0);
                    let m = g.put(Op::Or, t, 0, m[0], h, 0);
                    let m = if long { m } else { g.put(Op::ZExt, Ty::I64, 0, m, N, Ty::I32 as u32) };
                    *sum = g.put(Op::Add, Ty::I64, 0, *sum, m, 0);
                }
                5 => {
                    let k = g.r.next(2);
                    *lone = g.put(Op::Xor, Ty::V128, 0, *lone, v[k], 0);
                    let h = g.put(Op::Half, Ty::I64, g.r.0 as u16 & 1, *lone, N, 0);
                    *sum = g.put(Op::Mul, Ty::I64, 0, *sum, h, 0);
                }
                6 => {
                    // The halves in another order.
                    let k = g.r.next(4);
                    all.push([[v[1], v[0]], [v[1], w[0]], [v[0], w[0]], [v[1], w[1]]][k]);
                }
                7 => {
                    let lane = g.r.next(4);
                    let x = if g.r.next(2) == 0 { g.small(200) } else if lane == 3 { *sum } else { g.put(Op::Trunc, INT[lane], 0, *sum, N, Ty::I64 as u32) };
                    let one = g.put(Op::Splat, Ty::V128, 0, x, N, INT[lane] as u32);
                    all.push([one; 2]);
                }
                8 => {
                    let c = [0, 1].map(|_| {
                        let (x, y) = (g.r.next(usize::MAX) as i64, g.r.next(usize::MAX) as i64);
                        let (x, y) = (g.b.int(x), g.b.int(y));
                        g.put(Op::Join, Ty::V128, 0, x, y, 0)
                    });
                    all.push(c);
                }
                9 => {
                    let c = g.put(Op::Cmp, Ty::I64, Cond::SGt as u16, *sum, x, 0);
                    all.push([0, 1].map(|k| g.put(Op::Select, Ty::V128, 0, c, v[k], w[k].0)));
                }
                10 => {
                    // Lane by lane, with distances that the lanes allow: one for all, each its own, or constants.
                    let w = [2u32, 4, 8][g.r.next(3)];
                    let mask = g.b.int(8 * w as i64 - 1);
                    let lane = [Ty::I16, Ty::I32, Ty::I64][w.ilog2() as usize - 1];
                    let mask = g.put(Op::Splat, Ty::V128, 0, mask, N, lane as u32);
                    let mut by = all[g.r.next(all.len())];
                    if g.r.next(3) == 0 {
                        let s = if w == 8 { *sum } else { g.put(Op::Trunc, lane, 0, *sum, N, Ty::I64 as u32) };
                        let k = g.b.int(8 * w as i64 - 1);
                        let s = if g.r.next(2) == 0 { g.small(8 * w as usize) } else { g.put(Op::And, lane, 0, s, k, 0) };
                        by = [g.put(Op::Splat, Ty::V128, 0, s, N, lane as u32); 2];
                    } else {
                        by = by.map(|b| g.put(Op::And, Ty::V128, 0, b, mask, 0));
                    }
                    let k = number("lshl16") + 3 * g.r.next(3) as u16 + w.ilog2() as u16 - 1;
                    all.push([0, 1].map(|h| g.put(Op::Vec, Ty::V128, k, v[h], by[h], 0)));
                }
                11 => {
                    let (lane, op) = (g.r.next(3), [Cond::Eq, Cond::SGt][g.r.next(2)] as u16);
                    all.push([0, 1].map(|k| g.put(Op::LaneCmp, Ty::V128, op, v[k], w[k], INT[lane] as u32)));
                }
                12 => {
                    let op = [Op::And, Op::Or, Op::Xor][g.r.next(3)];
                    all.push([0, 1].map(|k| g.put(op, Ty::V128, 0, v[k], w[k], 0)));
                }
                _ => {
                    let k = g.r.next(LIST.len());
                    let i = &LIST[k];
                    if i.is_float() || i.map == 0 || i.is_neon() || i.needs >= Needs::Avx {
                        continue;
                    }
                    let c = if i.number { g.r.next(256) as u32 } else { 0 };
                    let c = if i.name == "shufpd" { c & 3 } else { c };
                    match i.shape {
                        Shape::Two => all.push([0, 1].map(|h| g.put(Op::Vec, Ty::V128, k as u16, v[h], w[h], c))),
                        Shape::Shift => all.push([0, 1].map(|h| g.put(Op::Vec, Ty::V128, k as u16, v[h], w[0], c))),
                        Shape::One | Shape::ShiftBy(_) | Shape::Widen => all.push([0, 1].map(|h| g.put(Op::Vec, Ty::V128, k as u16, v[h], v[h], c))),
                        _ => {}
                    }
                }
            }
        }
    };
    steps(&mut g, &mut all, &mut lone, &mut sum, size / 4);
    // A loop that carries pairs, one lone half and a number.
    let carried = 1 + g.r.next(3);
    // Whether as halves in integers.
    let cut = g.r.next(2) == 0;
    let each = if cut { 4 } else { 2 };
    let pass = |g: &mut Gen, v: [Ref; 2]| -> Vec<u32> {
        if !cut { return v.map(|v| v.0).to_vec(); }
        v.iter().flat_map(|&v| [0, 1].map(|h| g.put(Op::Half, Ty::I64, h, v, N, 0).0)).collect()
    };
    let start: Vec<u32> = (0..carried).flat_map(|_| { let v = all[g.r.next(all.len())]; pass(&mut g, v) }).collect();
    let mut l = vec![1, 3 + each * carried as u32, Ref::int(1 + g.r.next(6) as i64).unwrap().0, sum.0, lone.0];
    l.extend(start);
    let l = g.b.add_list(&l);
    g.put(Op::Jump, Ty::None, 0, N, N, l);
    g.b.end();
    g.b.begin(false, false);
    let left = g.put(Op::Param, Ty::I64, 0, N, N, 0);
    sum = g.put(Op::Param, Ty::I64, 0, N, N, 1);
    lone = g.put(Op::Param, Ty::V128, 0, N, N, 2);
    let first = all.len();
    let mut pieces = vec![];
    for k in 0..carried as u32 {
        if !cut {
            let v = [0, 1].map(|h| g.put(Op::Param, Ty::V128, 0, N, N, 3 + 2 * k + h));
            all.push(v);
        } else {
            (0..4).for_each(|h| { pieces.push(g.put(Op::Param, Ty::I64, 0, N, N, 3 + 4 * k + h)); });
        }
    }
    for v in pieces.chunks(4) {
        all.push([0, 2].map(|h| g.put(Op::Join, Ty::V128, 0, v[h], v[h + 1], 0)));
        if g.r.next(4) == 0 {
            let one = v[g.r.next(4)];
            sum = g.put(Op::Add, Ty::I64, 0, sum, one, 0);
        }
    }
    steps(&mut g, &mut all, &mut lone, &mut sum, size / 2);
    let left = g.put(Op::Sub, Ty::I64, 0, left, Ref::int(1).unwrap(), 0);
    let next: Vec<u32> = (0..carried).flat_map(|_| { let v = all[first + g.r.next(all.len() - first)]; pass(&mut g, v) }).collect();
    let c = g.put(Op::Cmp, Ty::I64, Cond::Ne as u16, left, Ref::int(0).unwrap(), 0);
    let mut l = vec![1, 3 + each * carried as u32, left.0, sum.0, lone.0];
    l.extend(next);
    l.extend([2, 0]);
    let l = g.b.add_list(&l);
    g.put(Op::Branch, Ty::None, 0, c, N, l);
    g.b.end();
    g.b.begin(false, false);
    steps(&mut g, &mut all, &mut lone, &mut sum, size / 4);
    let v = all[all.len() - 1];
    let _ = [0, 1].map(|k| g.put(Op::Store, Ty::V128, 0, p, v[k], 16 * k as u32));
    g.put(Op::Store, Ty::V128, 0, p, lone, 64);
    let l = g.b.add_list(&[sum.0]);
    g.put(Op::Return, Ty::None, 0, N, N, l);
    g.b.end();
}

/// 16 bytes, often as the optimizer leaves them: two loads of 8, now and then with a write between them.
fn in_pieces_load(g: &mut Gen, p: Ref, at: u32) -> Ref {
    if g.r.next(3) == 0 {
        return g.put(Op::Load, Ty::V128, 0, p, Ref::NONE, at);
    }
    let l = g.put(Op::Load, Ty::I64, 0, p, Ref::NONE, at);
    if g.r.next(24) == 0 {
        let to = g.r.next(248) as u32;
        g.put(Op::Store, Ty::I64, 0, p, l, to);
    }
    let h = g.put(Op::Load, Ty::I64, 0, p, Ref::NONE, at + 8);
    if g.r.next(24) == 0 {
        let to = g.r.next(248) as u32;
        g.put(Op::Store, Ty::I64, 0, p, h, to);
    }
    g.put(Op::Join, Ty::V128, 0, l, h, 0)
}
fn in_pieces_store(g: &mut Gen, p: Ref, v: Ref, at: u32) {
    if g.r.next(3) == 0 {
        g.put(Op::Store, Ty::V128, 0, p, v, at);
        return;
    }
    let [l, h] = [0, 1].map(|h| g.put(Op::Half, Ty::I64, h, v, Ref::NONE, 0));
    g.put(Op::Store, Ty::I64, 0, p, l, at);
    if g.r.next(24) == 0 {
        let from = g.r.next(248) as u32;
        let x = g.put(Op::Load, Ty::I64, 0, p, Ref::NONE, from);
        g.put(Op::Store, Ty::I64, 0, p, x, 248);
    }
    g.put(Op::Store, Ty::I64, 0, p, h, at + 8);
}

/// A function that can run: `fn(i64, *mut [u8; 256]) -> i64`. Only defined operations, loops of at most 8 rounds. It calls the outside
/// functions 0 to 3 with (i64, i32) and gets an i64; number 3 may throw. No address reaches a result, the memory or a call.
/// The memory is 256 initialized bytes.
pub fn runnable(r: &mut Rng, size: usize, b: &mut Body) {
    runnable_with(r, size, b, 0);
}
/// The same with vector instructions, if `needs` is not 0: only those that it allows. Without 256 bits unless AVX2 is among them. None
/// of them is on floats, because processors differ in the bits of what is no number.
pub fn runnable_with(r: &mut Rng, size: usize, b: &mut Body, needs: u32) {
    b.clear();
    b.needs = needs;
    let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
    let out = b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::I32)], &[arg(Ty::I64)]);
    let mut g = Gen { b, r, int: Default::default(), float: Vec::new(), ptr: Vec::new(), out, end: 0 };
    g.b.begin(false, false);
    let x = g.put(Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0);
    let p = g.put(Op::Param, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 1);
    g.ptr.push(p);
    g.int[3].push(x);
    for t in [Ty::I8, Ty::I16, Ty::I32] {
        let v = g.put(Op::Trunc, t, 0, x, Ref::NONE, Ty::I64 as u32);
        g.int[t as usize - 1].push(v);
    }
    let f = g.put(Op::IToF, Ty::F64, 1, x, Ref::NONE, Ty::I64 as u32);
    g.float.push(f);
    for k in 0..2 {
        g.b.slots.push(Slot { size: Const::Bits(256), align: Const::Bits(16) });
        let s = g.put(Op::SlotAddr, Ty::Ptr, 0, Ref::NONE, Ref::NONE, k);
        let (byte, n) = (g.small(256), Ref::int(256).unwrap());
        g.put(Op::Set, Ty::None, 0, s, byte, n.0);
        g.ptr.push(s);
    }
    g.end = size;
    g.region(3);
    // Everything that is still known goes into the result.
    let mut sum = g.int[3][g.int[3].len() - 1];
    for k in 0..3 {
        let v = g.pick(k);
        let v = g.put(Op::ZExt, Ty::I64, 0, v, Ref::NONE, INT[k] as u32);
        let m = g.put(Op::Mul, Ty::I64, 0, sum, Ref::int(31).unwrap(), 0);
        sum = g.put(Op::Xor, Ty::I64, 0, m, v, 0);
    }
    let f = g.float[g.r.next(g.float.len())];
    let f = g.put(Op::FToI, Ty::I64, 1, f, Ref::NONE, Ty::F64 as u32);
    let s = g.put(Op::Add, Ty::I64, 0, sum, f, 0);
    let l = g.b.add_list(&[s.0]);
    g.put(Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
    g.b.end();
}

struct Gen<'a> {
    b: &'a mut Body,
    r: &'a mut Rng,
    /// Values that are known here, by width.
    int: [Vec<Ref>; 4],
    float: Vec<Ref>,
    ptr: Vec<Ref>,
    out: Ref,
    end: usize,
}
const INT: [Ty; 4] = [Ty::I8, Ty::I16, Ty::I32, Ty::I64];

impl Gen<'_> {
    /// Changes the three vectors with some of the instructions of `vector::LIST`, also at 256 bits.
    fn vectors(&mut self, v: &mut [Ref; 3]) {
        if self.r.next(2) == 0 {
            let lane = self.r.next(4);
            let x = self.operand(lane);
            v[self.r.next(3)] = self.put(Op::Splat, Ty::V128, 0, x, Ref::NONE, INT[lane] as u32);
        }
        let wide = self.b.needs & Needs::Avx2.bit() != 0;
        let mut w = Vec::new();
        if wide {
            for k in 0..2 {
                let x = self.address();
                let x = self.put(Op::Load, Ty::V256, 0, x, Ref::NONE, 8 * k);
                w.push(self.put(Op::Vec, Ty::V256, number("vinserti128"), x, v[k as usize], k & 1));
                w.push(self.put(Op::Join, Ty::V256, 0, v[k as usize], v[2], 0));
            }
        }
        for _ in 0..1 + self.r.next(6) {
            let k = self.r.next(LIST.len());
            let x = &LIST[k];
            let ty = match x.shape {
                Shape::Test(_) => Ty::I32,
                Shape::Take | Shape::Shrink => Ty::V128,
                Shape::Put | Shape::Cross => Ty::V256,
                _ if x.is_neon() => Ty::V128,
                _ if wide && !matches!(x.needs, Needs::Aes | Needs::Clmul) && self.r.next(2) == 0 => Ty::V256,
                _ => Ty::V128,
            };
            let mut c = if x.number { [0, 1, 5, 10, 15, 16, 0x31, 0x4e, 0xe4][self.r.next(9)] } else { 0 };
            if x.is_neon() && x.number {
                c = self.r.next(x.max_immediate() as usize + 1) as u32;
            }
            if x.name == "shufpd" {
                c = 5 * (c & 3);
            }
            if ty == Ty::I32 && wide {
                c = Ty::V256 as u32;
            }
            let bits = x.bits(ty, c);
            if x.is_float() || x.map == 0 || bits & self.b.needs != bits {
                continue;
            }
            let (one, two) = x.operands(ty, c);
            let mut take = |t: Ty| if t == Ty::V256 { w[self.r.next(w.len())] } else { v[self.r.next(3)] };
            let a = take(one);
            let b = if two == Ty::None { a } else { take(two) };
            let r = self.put(Op::Vec, ty, k as u16, a, b, c);
            match ty {
                Ty::I32 => self.int[2].push(r),
                Ty::V256 => w.push(r),
                _ => v[self.r.next(3)] = r,
            }
        }
        if let [.., x, y] = w[..] {
            let lane = self.r.next(4);
            let c = [Cond::Eq, Cond::SGt][self.r.next(2)] as u16;
            let q = self.put(Op::LaneCmp, Ty::V256, c, x, y, INT[lane] as u32);
            let op = [Op::And, Op::Or, Op::Xor][self.r.next(3)];
            let q = self.put(op, Ty::V256, 0, q, x, 0);
            let s = self.operand(lane);
            let s = self.put(Op::Splat, Ty::V256, 0, s, Ref::NONE, INT[lane] as u32);
            let c = self.cond();
            let q = self.put(Op::Select, Ty::V256, 0, c, q, s.0);
            let (p, at) = (self.address(), self.r.next(88) as u32);
            self.put(Op::Store, Ty::V256, 0, p, q, at);
            let m = self.put(Op::Tops, Ty::I32, 0, q, Ref::NONE, 0);
            self.int[2].push(m);
            v[0] = self.put(Op::Vec, Ty::V128, number("vextracti128"), y, y, 1);
        }
    }
    fn put(&mut self, op: Op, ty: Ty, aux: u16, a: Ref, b: Ref, c: u32) -> Ref {
        let place = 1 + self.b.insts.len() as u32 / 5;
        self.b.push(Inst { op, ty, aux, a, b, c }, place)
    }
    fn small(&mut self, n: usize) -> Ref {
        Ref::int(self.r.next(n) as i64).unwrap()
    }
    fn pick(&mut self, w: usize) -> Ref {
        // Mostly recent ones, so that chains get long.
        let n = self.int[w].len();
        let k = if self.r.next(3) > 0 { n - 1 - self.r.next(n.min(4)) } else { self.r.next(n) };
        self.int[w][k]
    }
    fn operand(&mut self, w: usize) -> Ref {
        match self.r.next(8) {
            0 => self.small(200),
            1 => Ref::int(-(self.r.next(300) as i64)).unwrap(),
            2 => {
                // Every other one at the edge of a width: these fit an instruction, or a register's lower half, only just or not quite.
                let v = if self.r.next(2) == 0 {
                    let v = (1i64 << [7, 8, 15, 16, 31, 32, 63][self.r.next(7)]).wrapping_add(self.r.next(3) as i64 - 1);
                    if self.r.next(2) == 0 { v } else { v.wrapping_neg() }
                } else {
                    self.r.next(usize::MAX) as i64
                };
                self.b.int(v)
            }
            _ => self.pick(w),
        }
    }
    /// A condition: at least one side is a value.
    fn cond(&mut self) -> Ref {
        if self.r.next(6) == 0 {
            let (x, y) = (self.float[self.r.next(self.float.len())], self.float[self.r.next(self.float.len())]);
            let c = Cond::OEq as usize + self.r.next(14);
            return self.put(Op::Cmp, Ty::F64, c as u16, x, y, 0);
        }
        let w = self.r.next(4);
        let (x, y, c) = (self.pick(w), self.operand(w), self.r.next(10) as u16);
        self.put(Op::Cmp, INT[w], c, x, y, 0)
    }
    /// An address with room for 8 bytes at offsets below 120.
    fn address(&mut self) -> Ref {
        let p = self.ptr[self.r.next(self.ptr.len())];
        if self.r.next(2) == 0 {
            return p;
        }
        let i = self.pick(3);
        let i = self.put(Op::And, Ty::I64, 0, i, Ref::int(15).unwrap(), 0);
        let scale = self.r.next(4) as u16;
        // Not added to `ptr`, so offsets never pile up.
        self.put(Op::Offset, Ty::Ptr, scale, p, i, 0)
    }

    fn step(&mut self) {
        let w = self.r.next(4);
        let t = INT[w];
        let bits = t.bytes() as i64 * 8;
        let v = match self.r.next(26) {
            0..=5 => {
                let op = [Op::Add, Op::Sub, Op::Mul, Op::And, Op::Or, Op::Xor][self.r.next(6)];
                let (x, y) = (self.operand(w), self.operand(w));
                self.put(op, t, 0, x, y, 0)
            }
            6 => {
                let (x, y) = (self.operand(w), self.pick(w));
                let y = self.put(Op::And, t, 0, y, Ref::int(bits - 1).unwrap(), 0);
                {
                        let op = [Op::Shl, Op::LShr, Op::AShr][self.r.next(3)];
                        self.put(op, t, 0, x, y, 0)
                    }
            }
            7 => {
                let (x, y) = (self.operand(w), self.pick(w));
                // 1 to 8: neither 0 nor -1.
                let y = self.put(Op::And, t, 0, y, Ref::int(7).unwrap(), 0);
                let y = self.put(Op::Add, t, 0, y, Ref::int(1).unwrap(), 0);
                {
                        let op = [Op::UDiv, Op::SDiv, Op::URem, Op::SRem, Op::DivRem][self.r.next(5)];
                        let aux = if op == Op::DivRem { self.r.next(2) as u16 } else { 0 };
                        let v = self.put(op, t, aux, x, y, 0);
                        if op == Op::DivRem {
                            let s = self.put(Op::Second, t, 0, v, Ref::NONE, 0);
                            self.int[w].push(s);
                        }
                        v
                    }
            }
            8 | 9 => {
                let op = [Op::AddO, Op::SubO, Op::MulO, Op::MulWide][self.r.next(4)];
                let (x, y, signed) = (self.pick(w), self.operand(w), self.r.next(2) as u16);
                let v = self.put(op, t, signed, x, y, 0);
                let u = if op == Op::MulWide { w } else { 0 };
                let s = self.put(Op::Second, INT[u], 0, v, Ref::NONE, 0);
                self.int[u].push(s);
                v
            }
            10 => {
                let (x, y) = (self.pick(w), self.operand(w));
                let c = self.cond();
                let v = {
                        let op = [Op::AddC, Op::SubB][self.r.next(2)];
                        self.put(op, t, 0, x, y, c.0)
                    };
                let s = self.put(Op::Second, Ty::I8, 0, v, Ref::NONE, 0);
                self.int[0].push(s);
                v
            }
            11 => {
                let c = self.cond();
                self.int[0].push(c);
                let (x, y) = (self.operand(w), self.operand(w));
                self.put(Op::Select, t, 0, c, x, y.0)
            }
            22 => {
                let op = [Op::Clz, Op::Ctz, Op::Pop, Op::Swap][self.r.next(4)];
                let x = self.operand(w);
                self.put(op, t, 0, x, Ref::NONE, 0)
            }
            23 => {
                let op = [Op::RotL, Op::RotR][self.r.next(2)];
                let (x, u) = (self.operand(w), self.r.next(4));
                let y = self.operand(u);
                self.put(op, t, 0, x, y, 0)
            }
            24 | 25 => {
                let lane = self.r.next(3);
                let mut v = [Ref::NONE; 3];
                for v in &mut v {
                    *v = match self.r.next(3) {
                        0 => {
                            let (p, at) = (self.address(), self.r.next(104) as u32);
                            self.put(Op::Load, Ty::V128, 0, p, Ref::NONE, at)
                        }
                        1 => {
                            let x = self.operand(lane);
                            self.put(Op::Splat, Ty::V128, 0, x, Ref::NONE, INT[lane] as u32)
                        }
                        _ => {
                            let (x, y) = (self.operand(3), self.operand(3));
                            self.put(Op::Join, Ty::V128, 0, x, y, 0)
                        }
                    };
                }
                if self.b.needs != 0 {
                    self.vectors(&mut v);
                }
                let c = [Cond::Eq, Cond::SGt][self.r.next(2)] as u16;
                let q = self.put(Op::LaneCmp, Ty::V128, c, v[0], v[1], INT[lane] as u32);
                let op = [Op::And, Op::Or, Op::Xor][self.r.next(3)];
                let q = self.put(op, Ty::V128, 0, q, v[2], 0);
                let c = self.cond();
                let q = self.put(Op::Select, Ty::V128, 0, c, q, v[0].0);
                let (p, at) = (self.address(), self.r.next(104) as u32);
                self.put(Op::Store, Ty::V128, 0, p, q, at);
                let m = self.put(Op::Tops, Ty::I32, 0, q, Ref::NONE, 0);
                self.int[2].push(m);
                let half = self.r.next(2) as u16;
                let h = self.put(Op::Half, Ty::I64, half, q, Ref::NONE, 0);
                self.int[3].push(h);
                return;
            }
            12 => {
                let from = self.r.next(4);
                let x = self.pick(from);
                match from.cmp(&w) {
                    std::cmp::Ordering::Less => {
                        let op = [Op::ZExt, Op::SExt][self.r.next(2)];
                        self.put(op, t, 0, x, Ref::NONE, INT[from] as u32)
                    },
                    std::cmp::Ordering::Equal => return,
                    std::cmp::Ordering::Greater => self.put(Op::Trunc, t, 0, x, Ref::NONE, INT[from] as u32),
                }
            }
            13 | 14 => {
                let (p, at) = (self.address(), self.r.next(112) as u32);
                self.put(Op::Load, t, 0, p, Ref::NONE, at)
            }
            15 | 16 => {
                let (p, x, at) = (self.address(), self.operand(w), self.r.next(112) as u32);
                self.put(Op::Store, t, 0, p, x, at);
                return;
            }
            17 => {
                let (p, q) = (self.address(), self.address());
                let (x, n) = (self.pick(0), self.small(120));
                match self.r.next(3) {
                    0 => self.put(Op::Set, Ty::None, 0, p, x, n.0),
                    _ => self.put(Op::Copy, Ty::None, Mem::OVERLAP, p, q, n.0),
                };
                return;
            }
            18 => {
                let (x, y) = (self.float[self.r.next(self.float.len())], self.float[self.r.next(self.float.len())]);
                let f = match self.r.next(6) {
                    0 => self.put(Op::FNeg, Ty::F64, 0, x, Ref::NONE, 0),
                    1 => {
                        let i = self.pick(w);
                        let signed = self.r.next(2) as u16;
                        self.put(Op::IToF, Ty::F64, signed, i, Ref::NONE, t as u32)
                    }
                    2 => {
                        let s = self.put(Op::FTrunc, Ty::F32, 0, x, Ref::NONE, Ty::F64 as u32);
                        self.put(Op::FExt, Ty::F64, 0, s, Ref::NONE, Ty::F32 as u32)
                    }
                    k => {
                        let op = [Op::FAdd, Op::FSub, Op::FMul, Op::FDiv][(k + self.r.next(2)) % 4];
                        self.put(op, Ty::F64, 0, x, y, 0)
                    },
                };
                self.float.push(f);
                let signed = self.r.next(2) as u16;
                self.put(Op::FToI, t, signed, f, Ref::NONE, Ty::F64 as u32)
            }
            19 => {
                let p = self.ptr[self.r.next(self.ptr.len())];
                let (x, y, at) = (self.operand(w), self.operand(w), 8 * self.r.next(16) as i64);
                let p = self.put(Op::Offset, Ty::Ptr, 0, p, Ref::int(at).unwrap(), 0);
                if self.r.next(2) == 0 {
                    let how = order::SEQ_CST | (self.r.next(Change::ALL.len()) as u16) << Atomic::CHANGE;
                    self.put(Op::Rmw, t, how, p, x, 0)
                } else {
                    let v = self.put(Op::CmpXchg, t, order::SEQ_CST | order::SEQ_CST << Atomic::FAILURE, p, x, y.0);
                    let s = self.put(Op::Second, Ty::I8, 0, v, Ref::NONE, 0);
                    self.int[0].push(s);
                    v
                }
            }
            _ => {
                let (f, x, y) = (self.r.next(3) as u64, self.operand(3), self.operand(2));
                let f = self.b.sym(Sym::Global(f));
                let l = self.b.add_list(&[x.0, y.0]);
                let out = self.out;
                let v = self.put(Op::Call, Ty::I64, 0, f, out, l);
                self.int[3].push(v);
                return;
            }
        };
        self.int[w].push(v);
    }

    /// Steps and control flow; what a branch made is forgotten after it, except through parameters.
    fn region(&mut self, depth: usize) {
        for _ in 0..1 + self.r.next(4) {
            let before = self.known().0;
            for _ in 0..2 + self.r.next(9) {
                self.step();
            }
            self.keep(before);
            if depth == 0 || self.b.insts.len() >= self.end {
                return;
            }
            let known = self.known();
            match self.r.next(4) {
                0 => self.choice(depth, known),
                1 => self.switch(depth, known),
                2 => self.turns(depth, known),
                _ => self.throwing(),
            }
        }
    }
    /// Mixes the values made since `before` into one word of the memory, so that a wrong one shows.
    fn keep(&mut self, before: [usize; 4]) {
        let at = 8 * self.r.next(31) as u32;
        let p = self.ptr[0];
        let mut sum = self.put(Op::Load, Ty::I64, 0, p, Ref::NONE, at);
        for w in 0..4 {
            for k in before[w]..self.int[w].len() {
                let v = self.int[w][k];
                let v = if w == 3 { v } else { self.put(Op::ZExt, Ty::I64, 0, v, Ref::NONE, INT[w] as u32) };
                let m = self.put(Op::Mul, Ty::I64, 0, sum, Ref::int(31).unwrap(), 0);
                sum = self.put(Op::Add, Ty::I64, 0, m, v, 0);
            }
        }
        self.put(Op::Store, Ty::I64, 0, p, sum, at);
    }
    fn known(&self) -> ([usize; 4], usize) {
        (std::array::from_fn(|k| self.int[k].len()), self.float.len())
    }
    fn forget(&mut self, k: ([usize; 4], usize)) {
        self.int.iter_mut().zip(k.0).for_each(|(v, n)| v.truncate(n));
        self.float.truncate(k.1);
    }
    /// Ends a block whose jumps are filled in later: the list is written when the targets are known.
    fn close(&mut self, op: Op, ty: Ty, a: Ref) -> usize {
        self.put(op, ty, 0, a, Ref::NONE, 0);
        self.b.end();
        self.b.insts.len() - 1
    }
    fn patch(&mut self, at: usize, words: &[u32]) {
        self.b.insts[at].c = self.b.add_list(words);
    }
    fn open(&mut self) -> u32 {
        self.b.begin(false, false)
    }
    fn join(&mut self, w: usize) {
        for ty in [INT[w], Ty::I64] {
            let c = (ty == Ty::I64) as u32;
            let v = self.put(Op::Param, ty, 0, Ref::NONE, Ref::NONE, c);
            self.int[ty as usize - 1].push(v);
        }
    }
    fn choice(&mut self, depth: usize, known: ([usize; 4], usize)) {
        let (c, w) = (self.cond(), self.r.next(4));
        let head = self.close(Op::Branch, Ty::None, c);
        let mut arms = Vec::new();
        for _ in 0..2 {
            let start = self.open();
            self.region(depth - 1);
            let args = [self.operand(w).0, self.operand(3).0];
            arms.push((start, self.close(Op::Jump, Ty::None, Ref::NONE), args));
            self.forget(known);
        }
        self.patch(head, &[arms[0].0, 0, arms[1].0, 0]);
        let end = self.open();
        arms.iter().for_each(|a| self.patch(a.1, &[end, 2, a.2[0], a.2[1]]));
        self.join(w);
    }
    fn switch(&mut self, depth: usize, known: ([usize; 4], usize)) {
        let w = self.r.next(4);
        let x = self.pick(w);
        let x = if self.r.next(3) > 0 { self.put(Op::And, INT[w], 0, x, Ref::int(7).unwrap(), 0) } else { x };
        let head = self.close(Op::Switch, INT[w], x);
        let mut arms = Vec::new();
        for _ in 0..2 + self.r.next(4) {
            let start = self.open();
            self.region(depth - 1);
            let args = [self.operand(w).0, self.operand(3).0];
            arms.push((start, self.close(Op::Jump, Ty::None, Ref::NONE), args));
            self.forget(known);
        }
        let mut l = vec![arms[0].0, 0];
        let far = self.r.next(2) == 0;
        for (k, a) in arms.iter().enumerate().skip(1) {
            // Neighbours, or far apart and negative.
            let v = if far { (k as i64 * 0x0123_4567_89ab) * [1, -1][k % 2] } else { k as i64 };
            l.extend([self.b.int(v & (u64::MAX >> (64 - INT[w].bytes() * 8)) as i64).0, a.0, 0]);
        }
        self.patch(head, &l);
        let end = self.open();
        arms.iter().for_each(|a| self.patch(a.1, &[end, 2, a.2[0], a.2[1]]));
        self.join(w);
    }
    /// A loop with a counter and two values that go around.
    fn turns(&mut self, depth: usize, known: ([usize; 4], usize)) {
        let (w, n) = (self.r.next(4), 1 + self.r.next(8) as i64);
        let first = [self.operand(w).0, self.operand(3).0];
        let enter = self.close(Op::Jump, Ty::None, Ref::NONE);
        let top = self.open();
        self.patch(enter, &[top, 3, first[0], first[1], Ref::int(n).unwrap().0]);
        self.join(w);
        let count = self.put(Op::Param, Ty::I32, 0, Ref::NONE, Ref::NONE, 2);
        self.region(depth - 1);
        let args = [self.operand(w).0, self.operand(3).0];
        let less = self.put(Op::Sub, Ty::I32, 0, count, Ref::int(1).unwrap(), 0);
        let more = self.put(Op::Cmp, Ty::I32, Cond::Ne as u16, less, Ref::int(0).unwrap(), 0);
        let back = self.close(Op::Branch, Ty::None, more);
        self.forget(known);
        let end = self.open();
        self.patch(back, &[top, 3, args[0], args[1], less.0, end, 2, args[0], args[1]]);
        self.join(w);
    }
    /// A call that may throw. The landing block does something visible, then goes on throwing or joins the normal way.
    fn throwing(&mut self) {
        let (x, y) = (self.operand(3), self.operand(2));
        let f = self.b.sym(Sym::Global(3));
        let (kept, out) = (self.pick(3), self.out);
        let call = self.b.push(Inst { op: Op::Invoke, ty: Ty::None, aux: 1, a: f, b: out, c: 0 }, 1).0 as usize;
        self.b.end();
        let normal = self.open();
        let v = self.put(Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0);
        let on = self.close(Op::Jump, Ty::None, Ref::NONE);
        let landing = self.b.begin(true, true);
        // Half of them catch, which only tables and texts can tell.
        self.b.blocks[landing as usize].landing = 1 + (landing & 1) as u8;
        let e = self.put(Op::Param, Ty::Ptr, 0, Ref::NONE, Ref::NONE, 0);
        let k = self.put(Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 1);
        let p = self.ptr[0];
        self.put(Op::Store, Ty::I64, 0, p, k, 248);
        let goes_on = self.r.next(2) == 0;
        let last = self.close(if goes_on { Op::Resume } else { Op::Jump }, Ty::None, if goes_on { e } else { Ref::NONE });
        let end = self.open();
        self.patch(call, &[2, x.0, y.0, normal, 0, landing, 1, kept.0]);
        self.patch(on, &[end, 1, v.0]);
        if !goes_on {
            self.patch(last, &[end, 1, k.0]);
        }
        let v = self.put(Op::Param, Ty::I64, 0, Ref::NONE, Ref::NONE, 0);
        self.int[3].push(v);
    }
}
