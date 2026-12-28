//! What comparisons and promises say about the size of values: overflow checks, further comparisons and `ctz` behind them.
use form::random::Rng;
use form::run::{End, run};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
fn put(b: &mut Body, op: Op, ty: Ty, aux: u16, x: Ref, y: Ref, c: u32) -> Ref {
    b.push(Inst { op, ty, aux, a: x, b: y, c }, 0)
}
fn int(v: i64) -> Ref {
    Ref::int(v).unwrap()
}
/// Checked sums and the like, all of which end up in the result.
fn some(b: &mut Body, r: &mut Rng, all: &mut Vec<Ref>, mut sum: Ref, ty: Ty) -> Ref {
    for _ in 0..1 + r.next(3) {
        let x = all[r.next(all.len())];
        let y = if r.next(3) == 0 { all[r.next(3)] } else { int(1 + r.next(3) as i64 * r.next(8) as i64) };
        let (v, t) = match r.next(8) {
            0..=3 => {
                let v = put(b, [Op::AddO, Op::AddO, Op::SubO, Op::MulO][r.next(4)], ty, r.next(2) as u16, x, y, 0);
                let o = put(b, Op::Second, Ty::I8, 0, v, NONE, 0);
                let o = put(b, Op::ZExt, Ty::I64, 0, o, NONE, Ty::I8 as u32);
                sum = put(b, Op::Mul, Ty::I64, 0, sum, int(5), 0);
                sum = put(b, Op::Add, Ty::I64, 0, sum, o, 0);
                all.push(v);
                (v, ty)
            }
            4 | 5 => {
                let small = [Ty::I8, Ty::I16][r.next(2)];
                let (x, t) = if small.bytes() < ty.bytes() && r.next(2) == 0 { (put(b, Op::Trunc, small, 0, x, NONE, ty as u32), small) } else { (x, ty) };
                (put(b, [Op::Ctz, Op::Clz][r.next(2)], t, 0, x, NONE, 0), t)
            }
            _ => (put(b, Op::Cmp, ty, r.next(10) as u16, x, y, 0), Ty::I8),
        };
        let v = if t == Ty::I64 { v } else { put(b, Op::ZExt, Ty::I64, 0, v, NONE, t as u32) };
        sum = put(b, Op::Mul, Ty::I64, 0, sum, int(31), 0);
        sum = put(b, Op::Add, Ty::I64, 0, sum, v, 0);
    }
    sum
}
/// A row of tests. Something is computed behind each of them, on both sides.
fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let ty = [Ty::I8, Ty::I16, Ty::I32, Ty::I64][r.next(4)];
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(ty); 3], &[arg(Ty::I64)]);
    b.begin(false, false);
    let mut all: Vec<Ref> = (0..3).map(|c| put(&mut b, Op::Param, ty, 0, NONE, NONE, c)).collect();
    let steps = 1 + r.next(5) as u32;
    let last = 2 * steps + 1;
    let (mut sum, mut off) = (int(1), vec![]);
    for s in 0..steps {
        let x = all[r.next(all.len())];
        let y = if r.next(2) == 0 { all[r.next(3)] } else { int([0, 1, 2, 5, 60, 100, 126, 127, -1, -2, -128][r.next(11)]) };
        let c = put(&mut b, Op::Cmp, ty, r.next(10) as u16, x, y, 0);
        let (yes, no) = ([s + 1, 0], [steps + 1 + s, 0]);
        let l = b.add_list(&if r.next(2) == 0 { [yes, no] } else { [no, yes] }.concat());
        put(&mut b, Op::Branch, Ty::None, 0, c, NONE, l);
        b.end();
        off.push((all.clone(), sum));
        b.begin(false, false);
        sum = some(&mut b, r, &mut all, sum, ty);
    }
    let which = r.next(3);
    let leave = |b: &mut Body, x: Ref, y: Ref| {
        let l = b.add_list(&[last, 2, x.0, y.0]);
        put(b, Op::Jump, Ty::None, 0, NONE, NONE, l);
        b.end();
    };
    let pick = |r: &mut Rng, all: &[Ref]| if r.next(2) == 0 || which == 0 { int(1 + r.next(90) as i64) } else { all[r.next(all.len())] };
    let y = pick(r, &all);
    leave(&mut b, sum, y);
    for (mut all, sum) in off {
        b.begin(false, false);
        let sum = some(&mut b, r, &mut all, sum, ty);
        let y = pick(r, &all);
        let y = if known(y) { y } else { put(&mut b, Op::And, ty, 0, y, int(63), 0) };
        leave(&mut b, sum, y);
    }
    b.begin(false, false);
    let v = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 0);
    let y = put(&mut b, Op::Param, ty, 0, NONE, NONE, 0);
    let v = some(&mut b, r, &mut vec![y, y, y], v, ty);
    let l = b.add_list(&[v.0]);
    put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
    b
}
fn known(r: Ref) -> bool {
    matches!(r.kind(), Kind::Int(_))
}
/// Overflow checks before and after.
fn all(n: u64) -> [usize; 3] {
    let (mut o, mut seen) = (opt::Opt::default(), [0; 3]);
    for s in 1..=n {
        let mut r = Rng(s * 0x9e37_79b9 + 17);
        r.next(2);
        let b = body(&mut r);
        let mut tidy = Body::default();
        opt::thread::layout(&b, &mut tidy);
        let b = tidy;
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let mut now = b.clone();
        o.run(&mut now);
        verify_final(&now).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}", write(&now)));
        let count = |b: &Body| b.insts.iter().filter(|i| matches!(i.op, Op::AddO | Op::SubO | Op::MulO)).count();
        seen[0] += count(&b);
        seen[1] += count(&now);
        seen[2] += now.insts.iter().filter(|i| matches!(i.op, Op::Ctz | Op::Clz) && i.aux == 1).count();
        let bytes = b.insts[0].ty.bytes();
        for _ in 0..12 {
            let args = [0; 3].map(|_| {
                let near = [0u64, 1, 2, 5, 60, 100, 126, 127, 128, 254, 255, 1 << (8 * bytes - 1), u64::MAX, u64::MAX / 2][r.next(14)];
                near.wrapping_add(r.next(3) as u64).wrapping_sub(1) & u64::MAX >> (64 - 8 * bytes)
            });
            let see = |b: &Body| run(b, &args, &mut [], &mut |_, _| Ok([0, 0]), 1000);
            let (before, after): (Result<End, String>, _) = (see(&b), see(&now));
            assert!(before.is_ok() && before == after, "seed {s} {args:?}: {after:?} and not {before:?}\n{}\n=====\n{}", write(&b), write(&now));
        }
    }
    seen
}

#[test]
fn spans_hold() {
    let n = std::env::var("COUNT").map_or(300_000, |c| c.parse().unwrap());
    let seen = all(n);
    println!("{} to {} overflow checks, {} times known not to be 0", seen[0], seen[1], seen[2]);
    #[cfg(feature = "plant")]
    {
        std::panic::set_hook(Box::new(|_| {}));
        let missed: Vec<u32> = (112..=115)
            .filter(|&k| {
                opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
                std::panic::catch_unwind(|| all(100_000)).is_ok()
            })
            .collect();
        assert!(missed.is_empty(), "not found: {missed:?}");
    }
}
/// An address inside an object at an address that is not null is not null; without the promise nobody knows.
#[test]
fn inside_is_not_null() {
    let _ = opt::real::INSIDE;
    for (base, step, sure) in [(true, true, true), (false, true, false), (true, false, false)] {
        let mut b = Body::default();
        let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::Ptr), arg(Ty::I64)], &[arg(Ty::I8)]);
        b.begin(false, false);
        let p = put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, 0);
        let i = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 1);
        let q = put(&mut b, Op::Offset, Ty::Ptr, 3, p, i, -8i32 as u32);
        if base {
            b.know(p.0, Fact { flags: NOT_NULL, ..Fact::default() });
        }
        if step {
            b.know(q.0, Fact { flags: opt::real::INSIDE, ..Fact::default() });
        }
        let c = put(&mut b, Op::Cmp, Ty::Ptr, Cond::Eq as u16, q, int(0), 0);
        let l = b.add_list(&[c.0]);
        put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
        b.end();
        b.fact_of.resize(b.insts.len(), 0);
        verify_final(&b).unwrap();
        opt::Opt::default().run(&mut b);
        let end = b.insts.last().unwrap();
        assert_eq!(Ref(b.list(end.c)[0]) == int(0), sure, "{}", write(&b));
    }
}
/// A way that brings null to where it is read at once is never taken; one that is asked first, or comes behind a call, may be.
#[test]
fn null_that_is_read_never_comes() {
    for (kind, gone) in [(0, true), (1, false), (2, false)] {
        let mut b = Body::default();
        let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
        b.add_sig(Conv::Rust, 0, &[arg(Ty::Ptr), arg(Ty::I64)], &[arg(Ty::I64)]);
        b.begin(false, false);
        let p = put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, 0);
        let i = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 1);
        let null = put(&mut b, Op::Bits, Ty::Ptr, 0, int(0), NONE, Ty::I64 as u32);
        let c = put(&mut b, Op::Cmp, Ty::I64, 0, i, int(7), 0);
        let l = b.add_list(&[1, 1, null.0, 1, 1, p.0]);
        put(&mut b, Op::Branch, Ty::None, 0, c, NONE, l);
        b.end();
        b.begin(false, false);
        let q = put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, 0);
        match kind {
            0 => {}
            1 => {
                put(&mut b, Op::Fence, Ty::None, order::SEQ_CST, NONE, NONE, 0);
            }
            _ => {
                let c = put(&mut b, Op::Cmp, Ty::Ptr, 0, q, int(0), 0);
                let l = b.add_list(&[3, 0, 2, 0]);
                put(&mut b, Op::Branch, Ty::None, 0, c, NONE, l);
                b.end();
                b.begin(false, false);
            }
        }
        let x = put(&mut b, Op::Load, Ty::I64, 0, q, NONE, 8);
        let l = b.add_list(&[x.0]);
        put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
        b.end();
        if kind == 2 {
            b.begin(false, false);
            let l = b.add_list(&[int(5).0]);
            put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
            b.end();
        }
        verify_final(&b).unwrap();
        opt::Opt::default().run(&mut b);
        assert_eq!(b.blocks.len() == 1, gone, "{}", write(&b));
    }
}
