//! Random loops over memory: with vectors they must return the same and leave the same memory, for every length and every overlap.
use form::random::Rng;
use form::run::{Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
const INSIDE: u32 = opt::real::INSIDE;
struct Alone;
impl Around for Alone {
    fn symbol(&mut self, _: u64) -> Result<u64, String> {
        Err("no address".into())
    }
    fn call(&mut self, _: &mut Memory, f: Callee, x: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        let Callee::Symbol(f) = f else { return Err("no address".into()) };
        let (s, d) = (f32::from_bits(x[0] as u32), f64::from_bits(x[0]));
        // The bits of a number that is none are open in Rust; the library changes one of them if it stands for a trap.
        if f < 5 && s.is_nan() || f >= 5 && d.is_nan() {
            return Ok(Ok([x[0], 0]));
        }
        Ok(Ok([match f {
            0 => s.round().to_bits() as u64,
            1 => s.trunc().to_bits() as u64,
            2 => s.floor().to_bits() as u64,
            3 => s.ceil().to_bits() as u64,
            4 => s.round_ties_even().to_bits() as u64,
            5 => d.round().to_bits(),
            6 => d.trunc().to_bits(),
            7 => d.floor().to_bits(),
            8 => d.ceil().to_bits(),
            _ => d.round_ties_even().to_bits(),
        }, 0]))
    }
}
fn int(v: i64) -> Ref {
    Ref::int(v).unwrap()
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    /// Index upwards, tested at the end with `ult`, or `ne`.
    Up(Cond),
    /// Tested at the start.
    First(Cond),
    /// A second number counts down to 0.
    Down,
    /// Pointers move, and one is compared with its end.
    Pointers,
    /// The length is known.
    Fixed(i64),
}
struct Made {
    body: Body,
    way: Way,
    alone: bool,
    size: u64,
}
/// `fn(p, q, r, n, k, x: i32, f: f64)`: a loop of `n` rounds that reads and writes at the three pointers.
fn body(r: &mut Rng) -> Made {
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    let types = [Ty::Ptr, Ty::Ptr, Ty::Ptr, Ty::I64, Ty::I64, Ty::I32, Ty::F64];
    b.add_sig(Conv::Rust, 0, &types.map(arg), &[arg(Ty::I64), arg(Ty::I64)]);
    b.syms = (0..10).map(Sym::Global).collect();
    let round = [Ty::F32, Ty::F64].map(|t| b.add_sig(Conv::C, 0, &[arg(t)], &[arg(t)]));
    b.begin(false, false);
    let put = |b: &mut Body, op, ty, aux, a, x, c| b.push(Inst { op, ty, aux, a, b: x, c }, 1);
    let ps: Vec<Ref> = types.iter().enumerate().map(|(k, &t)| put(&mut b, Op::Param, t, 0, NONE, NONE, k as u32)).collect();
    let alone = r.next(3) == 0;
    for p in &ps[..3] {
        b.know(p.0, Fact { lo: 0, hi: 0, flags: if alone { NOT_NULL | ALONE } else if r.next(2) == 0 { NOT_NULL } else { 0 } });
    }
    // All accesses of one loop usually have one size.
    let of = |size| match size { 1 => vec![Ty::I8], 2 => vec![Ty::I16], 4 => vec![Ty::I32, Ty::F32], _ => vec![Ty::I64, Ty::F64] };
    let size = 1u32 << r.next(4);
    let mixed = r.next(4) == 0;
    let conds = [Cond::ULt, Cond::Ne, Cond::SLt];
    let way = match r.next(8) {
        0..=2 => Way::Up(conds[r.next(3)]),
        3 | 4 => Way::First(conds[r.next(3)]),
        5 => Way::Down,
        6 if !mixed => Way::Pointers,
        6 => Way::Up(Cond::ULt),
        _ => Way::Fixed([1, 3, 8, 16, 32, 33, 48][r.next(7)]),
    };
    let (n, k) = (ps[3], ps[4]);
    let n = if let Way::Fixed(n) = way { int(n) } else { n };
    let end = put(&mut b, Op::Offset, Ty::Ptr, size.trailing_zeros() as u16, ps[0], n, 0);
    let byte = put(&mut b, Op::Trunc, Ty::I8, 0, k, NONE, Ty::I64 as u32);
    let word = put(&mut b, Op::Trunc, Ty::I16, 0, k, NONE, Ty::I64 as u32);
    let single = put(&mut b, Op::FTrunc, Ty::F32, 0, ps[6], NONE, Ty::F64 as u32);
    let outside: Vec<(Ref, Ty)> = vec![(byte, Ty::I8), (word, Ty::I16), (ps[5], Ty::I32), (single, Ty::F32), (k, Ty::I64), (ps[6], Ty::F64)];
    let sums: Vec<Ty> = (0..[0, 0, 1, 1, 2][r.next(5)]).map(|_| [Ty::I8, Ty::I16, Ty::I32, Ty::I64][r.next(4)]).collect();
    let pointers = way == Way::Pointers;
    let mut start = vec![1u32, 0];
    if pointers {
        start.extend(ps[..3].iter().map(|p| p.0));
    } else {
        start.push(int(0).0);
    }
    if way == Way::Down {
        start.push(n.0);
    }
    start.extend(sums.iter().map(|_| int(5).0));
    start[1] = start.len() as u32 - 2;
    let params = start[1];
    let l = b.add_list(&start);
    put(&mut b, Op::Jump, Ty::None, 0, NONE, NONE, l);
    b.end();

    // Blocks: 1 to `parts` the loop, then the way out, then the ways out of the tests between.
    let split = r.next(3);
    let first = matches!(way, Way::First(_));
    // The way back through a block of its own.
    // It stands in front of the way out or behind it.
    let tail = !first && r.next(3) == 0;
    let behind = tail && r.next(2) == 0;
    let parts = 1 + split as u32 + first as u32 + (tail && !behind) as u32;
    let (out, bad) = (1 + parts, 2 + parts + behind as u32);
    b.begin(false, false);
    let mut base: Vec<Ref> = vec![];
    let i = if pointers {
        base.extend((0..3).map(|k| put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, k)));
        int(0)
    } else {
        base.extend(&ps[..3]);
        put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 0)
    };
    let down = (way == Way::Down).then(|| put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 1));
    let mut accs: Vec<Ref> = sums.iter().map(|&t| put(&mut b, Op::Param, t, 0, NONE, NONE, 0)).collect();
    let mut at = 1u32;
    let turn = |b: &mut Body, c: Ref, stay: bool, to: Vec<u32>, at: &mut u32| {
        *at += 1;
        let mut l = vec![*at, 0];
        if stay { l.extend(to) } else { l.splice(0..0, to); }
        let l = b.add_list(&l);
        b.push(Inst { op: Op::Branch, ty: Ty::None, aux: 0, a: c, b: NONE, c: l }, 1);
        b.end();
        b.begin(false, false);
    };
    let escapes = r.next(4) == 0;
    if let Way::First(c) = way {
        let c = put(&mut b, Op::Cmp, Ty::I64, c as u16, i, n, 0);
        turn(&mut b, c, true, vec![out, 2, i.0, accs.first().unwrap_or(&int(9)).0], &mut at);
    }
    let next = if pointers { int(0) } else { put(&mut b, Op::Add, Ty::I64, 0, i, int(1), 0) };
    let live = &outside;
    let mut made: Vec<(Ref, Ty)> = vec![];
    // The next number is of use in the round too.
    if !pointers && r.next(4) == 0 {
        made.push((next, Ty::I64));
    }
    let addr = |b: &mut Body, r: &mut Rng, size: u32| {
        let p = base[r.next(3)];
        // Neighbours of the element too.
        let c = if r.next(3) == 0 { (r.next(5) as i64 - 2) * size as i64 } else { 0 };
        let a = b.push(Inst { op: Op::Offset, ty: Ty::Ptr, aux: size.trailing_zeros() as u16, a: p, b: i, c: c as i32 as u32 }, 1);
        b.know(a.0, Fact { lo: 0, hi: 0, flags: INSIDE });
        let c = if r.next(4) == 0 { size * r.next(3) as u32 } else { 0 };
        (a, c)
    };
    let mut again: Vec<(Ref, u32, Ty)> = vec![];
    // Read again in each round from the same place, as a length behind a reference is.
    for _ in 0..[0, 0, 1, 2][r.next(4)] {
        let t = [Ty::I8, Ty::I16, Ty::I32, Ty::F32, Ty::I64, Ty::F64][r.next(6)];
        let at = if r.next(2) == 0 { ps[r.next(3)] } else { put(&mut b, Op::Offset, Ty::Ptr, 0, ps[r.next(3)], int(0), 8) };
        let c = 8 * r.next(12) as u32;
        made.push((put(&mut b, Op::Load, t, 0, at, NONE, c), t));
        again.push((at, c, t));
    }
    let steps = 3 + r.next(10);
    let mut cuts: Vec<usize> = (0..split).map(|_| r.next(steps)).collect();
    cuts.sort_unstable();
    for s in 0..steps {
        let find = |b: &mut Body, r: &mut Rng, ty: Ty| {
            // Rather something new than something from outside.
            let mut f: Vec<Ref> = made.iter().filter(|x| x.1 == ty).map(|x| x.0).collect();
            if f.is_empty() || r.next(5) == 0 {
                f = live.iter().filter(|x| x.1 == ty).map(|x| x.0).collect();
            }
            if r.next(6) == 0 {
                return if ty.is_float() { b.constant(Const::Bits(if ty == Ty::F32 { 1.5f32.to_bits() as u64 } else { (-2.25f64).to_bits() })) } else { int([0, 1, 7, -1, 100, -128][r.next(6)]) };
            }
            f[r.next(f.len())]
        };
        for _ in cuts.iter().filter(|&&c| c == s) {
            // A way out that does not depend on the round, or a pointer that is never null.
            let (c, stay) = if r.next(2) == 0 {
                (put(&mut b, Op::Cmp, Ty::I64, [Cond::ULt, Cond::SGe][r.next(2)] as u16, k, int([0, 3, 90][r.next(3)]), 0), r.next(2) == 0)
            } else {
                let (a, _) = addr(&mut b, r, size);
                let stay = r.next(2) == 0;
                (put(&mut b, Op::Cmp, Ty::Ptr, if stay { Cond::Ne } else { Cond::Eq } as u16, a, int(0), 0), stay)
            };
            let v = if escapes && !made.is_empty() { let v = made[r.next(made.len())]; if v.1 == Ty::I64 { v.0 } else { i } } else { i };
            turn(&mut b, c, stay, vec![bad, 1, v.0], &mut at);
        }
        let access = if mixed { 1 << r.next(4) } else { size };
        let ty = |r: &mut Rng, size| { let t = of(size); t[r.next(t.len())] };
        if s < 2 || r.next(5) == 0 {
            let t = ty(r, access);
            let (a, c) = addr(&mut b, r, access);
            made.push((put(&mut b, Op::Load, t, 0, a, NONE, c), t));
            continue;
        }
        if !again.is_empty() && r.next(5) == 0 {
            let (at, c, t) = again[r.next(again.len())];
            made.push((put(&mut b, Op::Load, t, 0, at, NONE, c), t));
            continue;
        }
        if r.next(4) == 0 || s + 1 == steps && sums.is_empty() {
            let t = ty(r, access);
            let v = find(&mut b, r, t);
            let (a, c) = addr(&mut b, r, access);
            put(&mut b, Op::Store, t, 0, a, v, c);
            continue;
        }
        if !sums.is_empty() && r.next(4) == 0 {
            let k = r.next(sums.len());
            let t = sums[k];
            let mut v = find(&mut b, r, t);
            if t != Ty::I8 && r.next(2) == 0 {
                let x = find(&mut b, r, Ty::I8);
                v = put(&mut b, Op::ZExt, t, 0, x, NONE, Ty::I8 as u32);
            }
            let op = [Op::Add, Op::Add, Op::Sub, Op::Xor, Op::And, Op::Or][r.next(6)];
            let op = match op { Op::Add if r.next(3) == 0 => Op::AddO, Op::Sub if r.next(3) == 0 => Op::SubO, op => op };
            accs[k] = put(&mut b, op, t, 0, accs[k], v, 0);
            if op == Op::AddO && t == Ty::I8 && r.next(2) == 0 {
                made.push((put(&mut b, Op::Second, Ty::I8, 0, accs[k], NONE, 0), Ty::I8));
            }
            continue;
        }
        let (_, t) = if made.is_empty() || r.next(8) == 0 { live[r.next(live.len())] } else { made[r.next(made.len())] };
        let (x, y) = (find(&mut b, r, t), find(&mut b, r, t));
        let bits = 8 * t.bytes() as usize;
        let new = if t.is_float() {
            match r.next(10) {
                9 => {
                    let l = b.add_list(&[x.0]);
                    let wide = (t == Ty::F64) as u32;
                    (put(&mut b, Op::Call, t, 0, Ref::sym(5 * wide + r.next(5) as u32), round[wide as usize], l), t)
                }
                0..=3 => (put(&mut b, [Op::FAdd, Op::FSub, Op::FMul, Op::FDiv][r.next(4)], t, 0, x, y, 0), t),
                4 => (put(&mut b, [Op::Sqrt, Op::FNeg][r.next(2)], t, 0, x, NONE, 0), t),
                5 if t == Ty::F32 => (put(&mut b, Op::FExt, Ty::F64, 0, x, NONE, t as u32), Ty::F64),
                5 => (put(&mut b, Op::FTrunc, Ty::F32, 0, x, NONE, t as u32), Ty::F32),
                6 => {
                    let to = [Ty::I8, Ty::I16, Ty::I32][r.next(3)];
                    (put(&mut b, Op::FToI, to, r.next(2) as u16, x, NONE, t as u32), to)
                }
                7 => {
                    let to = if t == Ty::F32 { Ty::I32 } else { Ty::I64 };
                    (put(&mut b, Op::Bits, to, 0, x, NONE, t as u32), to)
                }
                _ => {
                    let c = put(&mut b, Op::Cmp, t, Cond::OEq as u16 + r.next(14) as u16, x, y, 0);
                    if r.next(2) == 0 { (c, Ty::I8) } else { (put(&mut b, Op::Select, t, 0, c, x, y.0), t) }
                }
            }
        } else {
            match r.next(12) {
                0 => (put(&mut b, Op::Mul, t, 0, x, int([3, 5, 6, 7, 12, 31, 33, 96, 127, 1, 2, 11][r.next(12)]), 0), t),
                1 | 2 => (put(&mut b, [Op::Add, Op::Sub, Op::Mul][r.next(3)], t, 0, x, y, 0), t),
                3 => (put(&mut b, [Op::And, Op::Or, Op::Xor][r.next(3)], t, 0, x, y, 0), t),
                4 | 5 => {
                    if r.next(4) == 0 {
                        (put(&mut b, Op::SDiv, t, 0, x, int(1 << r.next(bits.min(29) - 1)), 0), t)
                    } else {
                        let op = [Op::Shl, Op::LShr, Op::AShr, Op::RotL, Op::RotR][r.next(5)];
                        (put(&mut b, op, t, 0, x, int(r.next(bits) as i64), 0), t)
                    }
                }
                6 | 7 => {
                    let to = [Ty::I8, Ty::I16, Ty::I32, Ty::I64][r.next(4)];
                    match to.bytes().cmp(&t.bytes()) {
                        std::cmp::Ordering::Less => (put(&mut b, Op::Trunc, to, 0, x, NONE, t as u32), to),
                        std::cmp::Ordering::Greater => (put(&mut b, [Op::ZExt, Op::SExt][r.next(2)], to, 0, x, NONE, t as u32), to),
                        _ => (x, t),
                    }
                }
                8 => {
                    let to = [Ty::F32, Ty::F64][r.next(2)];
                    (put(&mut b, Op::IToF, to, r.next(2) as u16, x, NONE, t as u32), to)
                }
                9 => {
                    let c = put(&mut b, Op::Cmp, t, r.next(10) as u16, x, y, 0);
                    let d = find(&mut b, r, Ty::I8);
                    let c = if r.next(3) == 0 { put(&mut b, [Op::And, Op::Or, Op::Xor][r.next(3)], Ty::I8, 0, c, d, 0) } else { c };
                    (c, Ty::I8)
                }
                _ => {
                    let c = if r.next(3) == 0 { find(&mut b, r, Ty::I8) } else { put(&mut b, Op::Cmp, t, r.next(10) as u16, x, y, 0) };
                    // Behind a way out it may be asked early, and then only 0 and 1 are truth values.
                    let c = if split > 0 && !(value(c) && b.insts[c.0 as usize].op == Op::Cmp) { put(&mut b, Op::Cmp, Ty::I8, Cond::Ne as u16, c, int(0), 0) } else { c };
                    let mut z = find(&mut b, r, t);
                    let (mut x, mut c) = (x, c);
                    match r.next(6) {
                        0 | 1 if value(c) && b.insts[c.0 as usize].op == Op::Cmp && b.insts[c.0 as usize].ty == t => {
                            // The smaller or the larger.
                            z = b.insts[c.0 as usize].b;
                            x = b.insts[c.0 as usize].a;
                            if r.next(2) == 0 { (x, z) = (z, x) }
                        }
                        2 => {
                            // Without its sign.
                            let less = r.next(2) == 0;
                            let n = put(&mut b, Op::Sub, t, 0, int(0), x, 0);
                            c = put(&mut b, Op::Cmp, t, [if less { Cond::SLt } else { Cond::SGt }, if less { Cond::SLe } else { Cond::SGe }][r.next(2)] as u16, x, int(0), 0);
                            (x, z) = if less { (n, x) } else { (x, n) };
                        }
                        _ => {}
                    }
                    (put(&mut b, Op::Select, t, 0, c, x, z.0), t)
                }
            }
        };
        if value(new.0) { made.push(new) }
    }
    // The end of the round.
    let mut back = vec![1, params];
    if pointers {
        for p in &base {
            let q = put(&mut b, Op::Offset, Ty::Ptr, 0, *p, int(0), size);
            b.know(q.0, Fact { lo: 0, hi: 0, flags: INSIDE });
            back.push(q.0);
        }
    } else {
        back.push(next.0);
    }
    let left = down.map(|d| put(&mut b, Op::Add, Ty::I64, 0, d, int(-1), 0));
    back.extend(left.map(|l| l.0));
    back.extend(accs.iter().map(|a| a.0));
    let result = accs.first().copied().unwrap_or(int(9));
    let show = |v: Ref| if escapes { made.iter().rev().find(|x| x.1 == Ty::I64 && value(x.0)).map_or(v, |x| x.0) } else { v };
    let again = |b: &mut Body, r: &mut Rng, back: &mut Vec<u32>| {
        if sums.first() == Some(&Ty::I64) && r.next(2) == 0 {
            let w = 2 + params as usize - sums.len();
            back[w] = put(b, Op::Add, Ty::I64, 0, accs[0], k, 0).0;
        }
        let l = b.add_list(back);
        put(b, Op::Jump, Ty::None, 0, NONE, NONE, l);
    };
    // What the way out reads without being given it: both, the first, or none.
    let mut direct: Option<(Ref, Ref, usize)> = None;
    if first {
        let l = b.add_list(&back);
        put(&mut b, Op::Jump, Ty::None, 0, NONE, NONE, l);
    } else {
        let c = match way {
            Way::Up(c) => put(&mut b, Op::Cmp, Ty::I64, c as u16, next, n, 0),
            Way::Down => put(&mut b, Op::Cmp, Ty::I64, Cond::Ne as u16, left.unwrap(), int(0), 0),
            Way::Pointers => put(&mut b, Op::Cmp, Ty::Ptr, Cond::Ne as u16, Ref(back[2]), end, 0),
            // The old number is asked, as iterators do.
            Way::Fixed(n) if r.next(2) == 0 => put(&mut b, Op::Cmp, Ty::I64, Cond::Ne as u16, i, int(n - 1), 0),
            _ => put(&mut b, Op::Cmp, Ty::I64, Cond::Ne as u16, next, n, 0),
        };
        let (x, y) = (show(if pointers { int(4) } else { next }), result);
        if split == 0 && r.next(2) == 0 {
            direct = Some((x, y, r.next(3)));
        }
        let args = match direct { Some((_, _, 0)) => vec![], Some((_, y, 1)) => vec![y.0], _ => vec![x.0, y.0] };
        let mut l = if tail { vec![at + 1 + behind as u32, 0] } else { back.clone() };
        l.extend([out, args.len() as u32]);
        l.extend(args);
        let l = b.add_list(&l);
        put(&mut b, Op::Branch, Ty::None, 0, c, NONE, l);
        if tail && !behind {
            b.end();
            b.begin(false, false);
            again(&mut b, r, &mut back);
        }
    }
    b.end();
    b.begin(false, false);
    let t = sums.first().copied().unwrap_or(Ty::I64);
    let (x, y) = match direct {
        Some((x, y, 0)) => (x, y),
        Some((x, _, 1)) => (x, put(&mut b, Op::Param, t, 0, NONE, NONE, 0)),
        _ => (put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 0), put(&mut b, Op::Param, t, 0, NONE, NONE, 1)),
    };
    let y = if t == Ty::I64 { y } else { put(&mut b, Op::ZExt, Ty::I64, 0, y, NONE, t as u32) };
    let l = b.add_list(&[x.0, y.0]);
    put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
    if behind {
        b.begin(false, false);
        back.truncate(2 + params as usize);
        again(&mut b, r, &mut back);
        b.end();
    }
    if split > 0 {
        assert_eq!(b.blocks.len() as u32, bad);
        b.begin(false, false);
        let x = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 0);
        let l = b.add_list(&[x.0, int(-1).0]);
        put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
        b.end();
    }
    if !b.fact_of.is_empty() {
        b.fact_of.resize(b.insts.len(), 0);
    }
    Made { body: b, way, alone, size: size as u64 }
}
/// The same loop with some of its selects as branches; the ways between may compute something of their own.
fn branches(b: &Body, r: &mut Rng) -> Body {
    let mut out = Body { syms: b.syms.clone(), consts: b.consts.clone(), sigs: b.sigs.clone(), args: b.args.clone(), facts: b.facts.clone(), ..Body::default() };
    let mut map = vec![NONE; b.insts.len()];
    let (mut first, mut fix) = (vec![], vec![]);
    for q in &b.blocks {
        first.push(out.begin(false, false));
        for v in q.start as usize..q.end as usize {
            let mut i = b.insts[v];
            let get = |r: Ref| if value(r) { map[r.0 as usize] } else { r };
            let [x, y, z] = i.op.operands();
            if x { i.a = get(i.a) }
            if y { i.b = get(i.b) }
            if z { i.c = get(Ref(i.c)).0 }
            // Only 0 and 1 are truth values, also where the question is now asked in vain.
            if i.op == Op::Select && (!value(i.a) || out.insts[i.a.0 as usize].op != Op::Cmp) {
                i.a = out.push(Inst { op: Op::Cmp, ty: Ty::I8, aux: Cond::Ne as u16, a: i.a, b: int(0), c: 0 }, 1);
            }
            if i.op == Op::Select && r.next(4) > 0 {
                let at = out.blocks.len() as u32;
                if r.next(4) == 0 {
                    // The second question is only asked after the first, and both lead to the same other way.
                    let turned = |r: &mut Rng, x: &[u32], y: &[u32]| if r.next(2) == 0 { [x, y].concat() } else { [y, x].concat() };
                    let l = turned(r, &[at, 0], &[at + 1, 0]);
                    let l = out.add_list(&l);
                    out.push(Inst { op: Op::Branch, ty: Ty::None, aux: 0, a: i.a, b: NONE, c: l }, 1);
                    out.end();
                    out.begin(false, false);
                    let c = if i.ty.is_float() { Cond::OLt } else { [Cond::ULt, Cond::SGt, Cond::Eq][r.next(3)] };
                    let c = out.push(Inst { op: Op::Cmp, ty: i.ty, aux: c as u16, a: i.b, b: Ref(i.c), c: 0 }, 1);
                    let l = turned(r, &[at + 2, 1, i.b.0], &[at + 1, 0]);
                    let l = out.add_list(&l);
                    out.push(Inst { op: Op::Branch, ty: Ty::None, aux: 0, a: c, b: NONE, c: l }, 1);
                    out.end();
                    out.begin(false, false);
                    let l = out.add_list(&[at + 2, 1, i.c]);
                    out.push(Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: NONE, b: NONE, c: l }, 1);
                    out.end();
                    out.begin(false, false);
                    map[v] = out.push(Inst { op: Op::Param, ty: i.ty, aux: 0, a: NONE, b: NONE, c: 0 }, 1);
                    continue;
                }
                let short = r.next(3);
                let to = at + if short == 0 { 2 } else { 1 };
                // Branch, one or two ways, and where they meet.
                let l = match short {
                    0 => vec![at, 0, at + 1, 0],
                    1 => vec![at, 0, to, 1, i.c],
                    _ => vec![to, 1, i.b.0, at, 0],
                };
                let l = out.add_list(&l);
                out.push(Inst { op: Op::Branch, ty: Ty::None, aux: 0, a: i.a, b: NONE, c: l }, 1);
                out.end();
                let ways = match short { 0 => vec![i.b, Ref(i.c)], 1 => vec![i.b], _ => vec![Ref(i.c)] };
                for mut w in ways {
                    out.begin(false, false);
                    for _ in 0..r.next(3) {
                        let float = i.ty.is_float();
                        let op = if float { [Op::FAdd, Op::FMul, Op::FSub][r.next(3)] } else { [Op::Add, Op::Sub, Op::Xor, Op::And, Op::Mul][r.next(5)] };
                        let k = if float { w } else { int([1, 5, 0x55, -1][r.next(4)]) };
                        w = out.push(Inst { op, ty: i.ty, aux: 0, a: w, b: k, c: 0 }, 1);
                    }
                    let l = out.add_list(&[to, 1, w.0]);
                    out.push(Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: NONE, b: NONE, c: l }, 1);
                    out.end();
                }
                out.begin(false, false);
                map[v] = out.push(Inst { op: Op::Param, ty: i.ty, aux: 0, a: NONE, b: NONE, c: 0 }, 1);
                continue;
            }
            if i.op.has_list() {
                let mut l = b.list(i.c).to_vec();
                b.list_operands(&i, |k| l[k] = get(Ref(l[k])).0);
                let n = out.add_list(&l);
                b.list_blocks(&i, |x| fix.push(n as usize + 1 + x));
                i.c = n;
            }
            map[v] = out.push(i, 1);
            if let Some(&f) = b.fact_of.get(v) && f != 0 {
                out.fact_of.resize(map[v].0 as usize, 0);
                out.fact_of.push(f);
            }
        }
        out.end();
    }
    for f in fix {
        out.lists[f] = first[out.lists[f] as usize];
    }
    if !out.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
    out
}
fn value(r: Ref) -> bool {
    r.0 < 1 << 30
}
fn observe(b: &Body, args: &[u64], from: &[u8]) -> Result<(End, Vec<Option<u8>>), String> {
    let mut m = Memory::default();
    let one = m.add(from.iter().map(|&x| Some(x)).collect());
    let args: Vec<u64> = args.iter().enumerate().map(|(k, &a)| if k < 3 { one + a } else { a }).collect();
    let e = run_in(b, &args, &mut m, &mut Alone, &mut 100_000)?;
    Ok((e, m.piece(one)?.clone()))
}
type Used = std::sync::Mutex<std::collections::BTreeMap<&'static str, usize>>;
fn all(from: u64, count: u64, used: Option<&Used>) -> [usize; 3] {
    let mut data = opt::data::Data::default();
    for (k, n) in ["roundf", "truncf", "floorf", "ceilf", "rintf", "round", "trunc", "floor", "ceil", "rint"].iter().enumerate() {
        data.rounds(k as u32, opt::round::Way::of(n).unwrap());
    }
    let (mut changed, mut whole, mut ran, mut lanes) = (0, 0, 0, opt::lanes::Lanes::default());
    for s in from..from + count {
        let mut r = Rng(s * 0x9e37_79b9 + 7);
        for _ in 0..3 {
            r.next(2);
        }
        let mut m = body(&mut r);
        let branchy = s % 2 == 0 && {
            let blocks = m.body.blocks.len();
            m.body = branches(&m.body, &mut r);
            m.body.blocks.len() > blocks
        };
        verify_final(&m.body).unwrap_or_else(|e| panic!("seed {s}: the test itself: {e}\n{}", write(&m.body)));
        let (mut b, mut out) = (m.body.clone(), Body::default());
        let n = lanes.run(&mut b, &mut out, &data);
        if n == 0 {
            continue;
        }
        changed += 1;
        PARTED.fetch_add(branchy as usize, std::sync::atomic::Ordering::Relaxed);
        if let Some(u) = used {
            let mut u = u.lock().unwrap();
            b.insts.iter().filter(|i| i.op == Op::Vec).for_each(|i| *u.entry(vector::LIST[i.aux as usize].name).or_insert(0) += 1);
        }
        verify_final(&b).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n{}", write(&m.body), write(&b)));
        // Floats of all kinds among the bytes.
        let mut from: Vec<u8> = (0..4096).map(|_| r.next(256) as u8).collect();
        for k in (0..4096).step_by(8) {
            match r.next(6) {
                0 => from[k..k + 8].copy_from_slice(&[f64::NAN, 1e300, -3.5, f64::INFINITY][r.next(4)].to_le_bytes()),
                1 => from[k..k + 4].copy_from_slice(&[f32::NAN, 1e20, -70000.5, 300.0, -0.0, 2147483648.0][r.next(6)].to_le_bytes()),
                2 => from[k..k + 4].copy_from_slice(&(r.next(1000) as f32 - 500.0).to_le_bytes()),
                _ => {}
            }
        }
        for t in 0..24 {
            let n = if t == 0 { 0 } else { r.next(71) as u64 };
            let near = |r: &mut Rng| 1500 + if r.next(2) == 0 { r.next(80) as u64 } else { m.size * r.next(80) as u64 };
            let ps = if m.alone { [600, 1900 + r.next(16) as u64, 3200] } else { [1500, near(&mut r), near(&mut r)] };
            let args = [ps[0], ps[1], ps[2], n, [0, 3, 95, u64::MAX, 1 << 40][r.next(5)], r.next(1 << 32) as u64, [1.0f64, -7.75, 1e10][r.next(3)].to_bits()];
            let Ok(want) = observe(&m.body, &args, &from) else { continue };
            let got = observe(&b, &args, &from);
            if got.as_ref() != Ok(&want) {
                panic!("seed {s}, {:?}, {args:?}: {:?} and not {:?}\n{}\n{}", m.way, got.map(|x| x.0), want.0, write(&m.body), write(&b));
            }
            ran += 1;
            whole += (n >= 16) as usize;
        }
    }
    [changed, ran, whole]
}
/// The number of the element comes from a sum with an overflow check, so an instruction with two results is the last to use the counter.
fn checked(b: &mut Body) -> Body {
    if !b.fact_of.is_empty() {
        b.fact_of.resize(b.insts.len(), 0);
    }
    let mut out = Body::default();
    b.copy_into(&mut out, &mut vec![], &mut vec![], |out, mut i| {
        if i.op == Op::Offset && matches!(i.b.kind(), Kind::Value(_)) {
            let x = out.push(Inst { op: Op::AddO, ty: Ty::I64, aux: 0, a: i.b, b: int(0), c: 0 }, 1);
            out.push(Inst { op: Op::Second, ty: Ty::I8, aux: 0, a: x, b: NONE, c: 0 }, 1);
            i.b = x;
        }
        i
    });
    if !out.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
    out
}
/// Steps behind the last use of what they step from.
fn sunk(from: u64, count: u64) -> usize {
    let (mut moved, mut sink) = (0, opt::sink::Sink::default());
    for s in from..from + count {
        let mut r = Rng(s * 0x9e37_79b9 + 7);
        let mut m = body(&mut r);
        if s % 2 == 0 {
            m.body = branches(&m.body, &mut r);
        }
        if s % 3 == 0 {
            m.body = checked(&mut m.body);
        }
        let (mut b, mut out) = (m.body.clone(), Body::default());
        let n = sink.run(&mut b, &mut out);
        if n == 0 {
            assert!(write(&b) == write(&m.body), "seed {s}: changed without a word");
            continue;
        }
        moved += n;
        verify_final(&b).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n{}", write(&m.body), write(&b)));
        let from: Vec<u8> = (0..4096).map(|_| r.next(256) as u8).collect();
        for _ in 0..6 {
            let args = [600, 1900, 3200, r.next(20) as u64, [0, 3, 95][r.next(3)], r.next(1 << 32) as u64, 1.5f64.to_bits()];
            let Ok(want) = observe(&m.body, &args, &from) else { continue };
            let got = observe(&b, &args, &from);
            assert!(got.as_ref() == Ok(&want), "seed {s}, {args:?}: {:?} and not {:?}\n{}\n{}", got.map(|x| x.0), want.0, write(&m.body), write(&b));
        }
    }
    moved
}
#[test]
fn sinks() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let n: u64 = std::env::var("COUNT").map_or(30_000, |c| c.parse().unwrap());
    let moved: usize = std::thread::scope(|s| (0..8).map(|k| s.spawn(move || sunk(k * (n / 8), n / 8))).collect::<Vec<_>>().into_iter().map(|t| t.join().unwrap()).sum());
    println!("{moved} steps moved in {n} loops");
    assert!(moved as u64 > n / 4);
}
#[cfg(feature = "plant")]
#[test]
fn sinks_planted() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    std::panic::set_hook(Box::new(|_| {}));
    for k in [96, 97] {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        let found = std::panic::catch_unwind(|| sunk(0, 30_000)).is_err();
        opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(found, "not found: {k}");
    }
}
/// Changed loops that had branches inside.
static PARTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// A planted mistake is seen by all threads.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn same() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let n: u64 = std::env::var("COUNT").map_or(30_000, |c| c.parse().unwrap());
    let used = Used::default();
    let part = n / 8;
    let all: Vec<[usize; 3]> = std::thread::scope(|s| {
        let t: Vec<_> = (0..8).map(|k| (k, &used)).map(|(k, u)| s.spawn(move || all(k * part, part, Some(u)))).collect();
        t.into_iter().map(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
    });
    let [changed, ran, whole] = [0, 1, 2].map(|k| all.iter().map(|a| a[k]).sum::<usize>());
    println!("{} with branches", PARTED.load(std::sync::atomic::Ordering::Relaxed));
    println!("{changed} of {n} loops changed, {ran} runs, {whole} long\n{:?}", used.lock().unwrap());
    assert!(changed as u64 > n / 20 && whole > 0);
}
#[cfg(feature = "plant")]
#[test]
fn planted() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    std::panic::set_hook(Box::new(|_| {}));
    let mut missed = vec![];
    for k in (50..=56).chain([63, 64, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 146, 147, 148]) {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        if std::panic::catch_unwind(|| all(0, 30_000, None)).is_ok() {
            missed.push(k);
        }
    }
    opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
    assert!(missed.is_empty(), "not found: {missed:?}");
}
