//! Two or three tests of one value with constants, one behind the other. Every value of a byte is tried, so a border that is off by one shows.
use form::random::Rng;
use form::run::{End, run};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;

fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(Ty::I8), arg(Ty::I64)], &[arg(Ty::I64)]);
    let tests = 2 + r.next(2) as u32;
    // Blocks 0.. test, then come two ends; now and then one with a parameter.
    let (hit, miss) = (tests, tests + 1);
    let with = r.next(2) as u32;
    for k in 0..tests {
        b.begin(false, false);
        if k == 0 {
            b.push(Inst { op: Op::Param, ty: Ty::I8, aux: 0, a: NONE, b: NONE, c: 0 }, 1);
            b.push(Inst { op: Op::Param, ty: Ty::I64, aux: 0, a: NONE, b: NONE, c: 1 }, 1);
        }
        let near = [0, 1, 2, 9, 13, 32, 126, 127, -128, -127, -1, -2][r.next(12)];
        let y = if r.next(4) == 0 { r.next(256) as i64 - 128 } else { near };
        let c = [Cond::Eq, Cond::Ne, Cond::ULt, Cond::ULe, Cond::UGt, Cond::UGe, Cond::SLt, Cond::SLe, Cond::SGt, Cond::SGe][r.next(10)];
        let c = b.push(Inst { op: Op::Cmp, ty: Ty::I8, aux: c as u16, a: Ref(0), b: Ref::int(y).unwrap(), c: 0 }, 1);
        let go = |to: u32| if to == hit && with == 1 { vec![to, 1, 1] } else { vec![to, 0] };
        let (mut l, m) = (go(hit), go(if k + 1 == tests { miss } else { k + 1 }));
        l = if r.next(2) == 0 { [l, m].concat() } else { [m, l].concat() };
        let l = b.add_list(&l);
        b.push(Inst { op: Op::Branch, ty: Ty::None, aux: 0, a: c, b: NONE, c: l }, 1);
        b.end();
    }
    for k in 0..2 {
        b.begin(false, false);
        let x = if k == 0 && with == 1 { b.push(Inst { op: Op::Param, ty: Ty::I64, aux: 0, a: NONE, b: NONE, c: 0 }, 1) } else { Ref::int(k).unwrap() };
        let l = b.add_list(&[x.0]);
        b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: NONE, b: NONE, c: l }, 1);
        b.end();
    }
    let mut out = Body::default();
    opt::thread::layout(&b, &mut out);
    out
}
/// Bodies that became shorter, and the first that went wrong.
fn search(count: u64) -> (u32, Option<String>) {
    let mut o = opt::Opt::default();
    let mut fewer = 0;
    for s in 0..count {
        let b = body(&mut Rng(s * 0x9e37_79b9 + 3));
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let mut c = b.clone();
        o.run(&mut c);
        opt::verify(&c).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}", write(&c)));
        let tests = |b: &Body| b.insts.iter().filter(|i| i.op == Op::Branch).count();
        fewer += (tests(&c) < tests(&b)) as u32;
        for x in 0..256u64 {
            let see = |b: &Body| -> End { run(b, &[x, 77], &mut [], &mut |_, _| Ok([0, 0]), 100).unwrap() };
            if see(&b) != see(&c) {
                return (fewer, Some(format!("seed {s}, value {x}\n{}\n{}", write(&b), write(&c))));
            }
        }
    }
    (fewer, None)
}

#[test]
fn every_byte_goes_the_same_way() {
    let (fewer, wrong) = search(60_000);
    assert!(wrong.is_none(), "{}", wrong.unwrap());
    println!("{fewer} of 60000 with fewer tests");
    assert!(fewer > 30_000);
    #[cfg(feature = "plant")]
    {
        opt::tidy::PLANT.store(37, std::sync::atomic::Ordering::Relaxed);
        assert!(search(60_000).1.is_some(), "the planted mistake was not found");
        opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Tests of two values nobody knows and of constants, with ways that meet again and comparisons that more than one block needs. None if a way
/// goes past a comparison that it needs.
fn pairs(r: &mut Rng) -> Option<Body> {
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(Ty::I8), arg(Ty::I8)], &[arg(Ty::I64)]);
    let tests = 3 + r.next(4) as u32;
    let mut made: Vec<Ref> = vec![];
    for k in 0..tests {
        b.begin(false, false);
        if k == 0 {
            for c in 0..2 {
                b.push(Inst { op: Op::Param, ty: Ty::I8, aux: 0, a: NONE, b: NONE, c }, 1);
            }
        }
        if k == 0 || r.next(3) > 0 {
            let c = [Cond::Eq, Cond::Ne, Cond::ULt, Cond::ULe, Cond::UGt, Cond::UGe, Cond::SLt, Cond::SLe, Cond::SGt, Cond::SGe][r.next(10)];
            let (x, y) = [(Ref(0), Ref(1)), (Ref(1), Ref(0)), (Ref(0), Ref(1)), (Ref(0), Ref::int(9).unwrap()), (Ref(0), Ref::int(2).unwrap())][r.next(5)];
            made.push(b.push(Inst { op: Op::Cmp, ty: Ty::I8, aux: c as u16, a: x, b: y, c: 0 }, 1));
        }
        let to = |r: &mut Rng| if r.next(2) == 0 { k + 1 } else { k + 1 + r.next((tests + 2 - k) as usize) as u32 };
        let l = [to(r), 0, to(r), 0];
        let (l, a) = (b.add_list(&l), made[made.len() - 1 - r.next(made.len().min(2))]);
        b.push(Inst { op: Op::Branch, ty: Ty::None, aux: 0, a, b: NONE, c: l }, 1);
        b.end();
    }
    for k in 0..3 {
        b.begin(false, false);
        let x = if k == 2 { b.push(Inst { op: Op::ZExt, ty: Ty::I64, aux: 0, a: made[r.next(made.len())], b: NONE, c: Ty::I8 as u32 }, 1) } else { Ref::int(k + 5).unwrap() };
        let l = b.add_list(&[x.0]);
        b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: NONE, b: NONE, c: l }, 1);
        b.end();
    }
    verify_final(&b).ok()?;
    let mut out = Body::default();
    opt::thread::layout(&b, &mut out);
    Some(out)
}
/// Bodies tried, bodies that became shorter, and the first that went wrong.
fn search_pairs(count: u64) -> (u32, u32, Option<String>) {
    let mut o = opt::Opt::default();
    let (mut tried, mut fewer) = (0, 0);
    for s in 0..count {
        let Some(b) = pairs(&mut Rng(s * 0x9e37_79b9 + 5)) else { continue };
        let mut c = b.clone();
        o.run(&mut c);
        if let Err(e) = opt::verify(&c) {
            return (tried, fewer, Some(format!("seed {s}: {e}\n{}\n{}", write(&b), write(&c))));
        }
        let tests = |b: &Body| b.insts.iter().filter(|i| i.op == Op::Branch).count();
        (tried, fewer) = (tried + 1, fewer + (tests(&c) < tests(&b)) as u32);
        const SOME: [u64; 11] = [0, 1, 2, 3, 8, 9, 10, 127, 128, 129, 255];
        for (x, y) in SOME.iter().flat_map(|x| SOME.iter().map(move |y| (*x, *y))) {
            let see = |b: &Body| -> End { run(b, &[x, y], &mut [], &mut |_, _| Ok([0, 0]), 100).unwrap() };
            if see(&b) != see(&c) {
                return (tried, fewer, Some(format!("seed {s}, values {x} {y}\n{}\n{}", write(&b), write(&c))));
            }
        }
    }
    (tried, fewer, None)
}

#[test]
fn a_comparison_that_others_need_stays() {
    let (tried, fewer, wrong) = search_pairs(200_000);
    assert!(wrong.is_none(), "{}", wrong.unwrap());
    println!("{tried} bodies, {fewer} with fewer tests");
    assert!(tried > 40_000 && fewer > 10_000);
    #[cfg(feature = "plant")]
    {
        opt::tidy::PLANT.store(185, std::sync::atomic::Ordering::Relaxed);
        std::panic::set_hook(Box::new(|_| {}));
        let found = std::panic::catch_unwind(|| search_pairs(200_000).2.is_some()).unwrap_or(true);
        opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(found, "the planted mistake was not found");
    }
}

/// Chains of tests of one pair whose answers are read again later, also in a loop. By 213.
fn chains(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(Ty::I8), arg(Ty::I8)], &[arg(Ty::I64)]);
    let put = |b: &mut Body, op, ty, aux, x: Ref, y: Ref, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 1);
    let tests = 2 + r.next(3) as u32;
    let (hit, miss) = (tests, tests + 1);
    let number = r.next(3) == 0;
    let mut said: Vec<Ref> = vec![];
    let end = |b: &mut Body, c: Ref, l: &[u32]| {
        let l = b.add_list(l);
        put(b, Op::Branch, Ty::None, 0, c, NONE, l);
        b.end();
    };
    for k in 0..tests {
        b.begin(false, false);
        if k == 0 {
            put(&mut b, Op::Param, Ty::I8, 0, NONE, NONE, 0);
            put(&mut b, Op::Param, Ty::I8, 0, NONE, NONE, 1);
        }
        let other = if number { Ref::int([0, 5, -1, 127][r.next(4)]).unwrap() } else { Ref(1) };
        let (x, y) = if r.next(2) == 0 { (Ref(0), other) } else { (other, Ref(0)) };
        let c = put(&mut b, Op::Cmp, Ty::I8, r.next(10) as u16, x, y, 0);
        let mut to = vec![if k + 1 == tests { hit } else { k + 1 }, 0];
        if to[0] == hit {
            to = vec![hit, 1, Ref::int(0).unwrap().0];
        }
        let out = [miss, 0];
        let l = if r.next(2) == 0 { [&to[..], &out].concat() } else { [&out, &to[..]].concat() };
        end(&mut b, c, &l);
        said.push(c);
    }
    // Two rounds, and the answers are read in the second as well.
    b.begin(false, false);
    let round = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 0);
    let mut sum = round;
    for &c in &said {
        if r.next(3) != 0 {
            continue;
        }
        let x = put(&mut b, Op::ZExt, Ty::I64, 0, c, NONE, Ty::I8 as u32);
        let x = put(&mut b, Op::Shl, Ty::I64, 0, x, Ref::int(4 + r.next(8) as i64).unwrap(), 0);
        sum = put(&mut b, Op::Add, Ty::I64, 0, sum, x, 0);
    }
    let next = put(&mut b, Op::Add, Ty::I64, 0, round, Ref::int(1).unwrap(), 0);
    let more = put(&mut b, Op::Cmp, Ty::I64, Cond::ULt as u16, next, Ref::int(1 + r.next(2) as i64).unwrap(), 0);
    end(&mut b, more, &[hit, 1, next.0, miss + 1, 0]);
    for k in 0..4 {
        b.begin(false, false);
        if k == 1 {
            let c = said[r.next(said.len())];
            end(&mut b, c, &[miss + 2, 0, miss + 3, 0]);
            continue;
        }
        let x = if k == 2 { sum } else { Ref::int(1000 + k).unwrap() };
        let l = b.add_list(&[x.0]);
        put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
        b.end();
    }
    let mut out = Body::default();
    opt::thread::layout(&b, &mut out);
    out
}
fn answers(count: u64) -> u32 {
    const SOME: [u64; 8] = [0, 1, 5, 6, 127, 128, 254, 255];
    let (mut o, mut walk, mut spare, mut fewer) = (opt::Opt::default(), opt::walk::Walk::default(), Body::default(), 0);
    for s in 0..count {
        let b = chains(&mut Rng(s * 0x9e37_79b9 + 7));
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let mut c = b.clone();
        if s % 2 == 0 { walk.run(&mut c, &mut spare) } else { o.run(&mut c) }
        opt::verify(&c).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
        fewer += (c.insts.len() < b.insts.len()) as u32;
        for (x, y) in SOME.into_iter().flat_map(|x| SOME.map(|y| (x, y))) {
            let see = |b: &Body| -> End { run(b, &[x, y], &mut [], &mut |_, _| Ok([0, 0]), 100).unwrap() };
            assert!(see(&b) == see(&c), "seed {s}, values {x} {y}\n{}\n=====\n{}", write(&b), write(&c));
        }
    }
    fewer
}
#[test]
fn an_answer_that_is_read_again_stays() {
    println!("{} of 60000 shorter", answers(60_000));
    #[cfg(feature = "plant")]
    {
        std::panic::set_hook(Box::new(|_| {}));
        for k in [185, 186] {
            opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
            let found = std::panic::catch_unwind(|| answers(60_000)).is_err();
            opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
            assert!(found, "the planted mistake {k} was not found");
        }
    }
}
