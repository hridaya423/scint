//! Random units of four functions that call each other. Inlining may not change what the first one does.
use form::random::{Rng, runnable_with};
use form::run::{ARGUMENT, End, run};
use form::text::write;
use form::vector::Needs;
use form::verify::verify_final;
use form::*;
use opt::inline::Wish;
use opt::unit::{Func, Limits};

const SOME: u32 = Needs::Ssse3.bit() | Needs::Sse41.bit();
const ALL: u32 = u32::MAX >> 1;
/// Functions 0 to 2 are the unit's callees; 3 may throw and is outside, like all from 10.
fn rename(b: &mut Body, me: usize) {
    for s in &mut b.syms {
        if let Sym::Global(g) = s && (*g as usize) < me && *g != 3 {
            *g += 10;
        }
    }
}
/// Some landing blocks throw on instead of going back.
fn throw_on(b: &mut Body, r: &mut Rng) {
    for k in 0..b.blocks.len() {
        let q = b.blocks[k];
        if q.landing != 0 && r.next(2) == 0 {
            b.insts[q.end as usize - 1] = Inst { op: Op::Resume, ty: Ty::None, aux: 0, a: Ref::value(q.start), b: Ref::NONE, c: 0 };
        }
    }
}
/// `fn(i64, *mut [u8; 256]) -> i64` becomes `fn(i64, i32) -> i64` with memory of its own.
fn callee(b: &Body) -> Body {
    let mut o = Body { blocks: b.blocks.clone(), consts: b.consts.clone(), syms: b.syms.clone(), slots: b.slots.clone(), needs: b.needs, sigs: b.sigs.clone(), args: b.args.clone(), ..Default::default() };
    o.args[b.sigs[0].first as usize + 1].ty = Ty::I32;
    let s = o.slots.len() as u32;
    o.slots.push(Slot { size: Const::Bits(256), align: Const::Bits(16) });
    let to = |r: Ref| match r.kind() {
        Kind::Value(1) => Ref::value(2),
        Kind::Value(v) if v > 1 => Ref::value(v + 2),
        _ => r,
    };
    let none = Ref::NONE;
    for (v, i) in b.insts.iter().enumerate() {
        let mut i = *i;
        if v == 1 {
            i.ty = Ty::I32;
        }
        let [x, y, z] = i.op.operands();
        if x {
            i.a = to(i.a);
        }
        if y {
            i.b = to(i.b);
        }
        if z {
            i.c = to(Ref(i.c)).0;
        }
        if i.op.has_list() {
            let mut l = b.list(i.c).to_vec();
            b.list_operands(&i, |k| l[k] = to(Ref(l[k])).0);
            i.c = o.add_list(&l);
        }
        o.push(i, 0);
        if v == 1 {
            o.push(Inst { op: Op::SlotAddr, ty: Ty::Ptr, aux: 0, a: none, b: none, c: s }, 0);
            o.push(Inst { op: Op::Set, ty: Ty::None, aux: 0, a: Ref::value(2), b: Ref::int(90).unwrap(), c: Ref::int(256).unwrap().0 }, 0);
        }
    }
    for (k, q) in o.blocks.iter_mut().enumerate() {
        q.start += if k > 0 { 2 } else { 0 };
        q.end += 2;
    }
    o
}

type Calls = Vec<(u64, Vec<u64>)>;
fn call(unit: &[Body], b: &Body, args: &[u64], memory: &mut [u8], calls: &mut Calls) -> Result<End, String> {
    let mut wrong = None;
    let mut outside = |f: u64, a: &[u64]| {
        if f < 3 {
            // A callee has no argument in memory; the interpreter needs some all the same.
            return match call(unit, &unit[f as usize], a, &mut [0; 8], calls) {
                Ok(End::Returns(r)) => Ok([r[0], 0]),
                Ok(End::Throws(x)) => Err(x),
                e => {
                    wrong.get_or_insert(format!("{e:?}"));
                    Ok([0, 0])
                }
            };
        }
        calls.push((f, a.iter().zip([u64::MAX, u32::MAX as u64]).map(|(a, m)| a & m).collect()));
        let h = calls.last().unwrap().1.iter().fold(f + calls.len() as u64, |h, &v| (h ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(23));
        if f == 3 && h % 3 == 0 { Err(h | 1) } else { Ok([h, 0]) }
    };
    let end = run(b, args, memory, &mut outside, 1 << 22)?;
    wrong.map_or(Ok(end), Err)
}

static ONE: std::sync::RwLock<()> = std::sync::RwLock::new(());
#[test]
fn random_units_do_the_same() {
    let _one = ONE.read().unwrap_or_else(|e| e.into_inner());
    units(false);
}
#[cfg(feature = "plant")]
#[test]
fn planted_mistakes_are_found() {
    let _one = ONE.write().unwrap_or_else(|e| e.into_inner());
    opt::tidy::PLANT.store(44, std::sync::atomic::Ordering::Relaxed);
    let found = std::panic::catch_unwind(|| units(false)).is_err();
    opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
    assert!(found);
}
/// A pass breaks a function somewhere, in join mode: nobody may take the broken form in, and what comes out is right.
#[test]
fn a_broken_form_does_not_get_through() {
    let _one = ONE.read().unwrap_or_else(|e| e.into_inner());
    units(true);
}
fn units(broken: bool) {
    let (mut failed, mut left) = (0, 0);
    let mut o = opt::Opt::default();
    let (mut always, mut inlined, mut ran, mut thrown, mut merged) = (0, 0, 0, 0, 0);
    let from = std::env::var("FROM").map_or(1, |v| v.parse().unwrap());
    for s in from..from + 10_000u64 {
        let mut r = Rng(s * 0x517c_c1b7 + 9);
        let mut unit: Vec<Body> = (0..4)
            .map(|k| {
                let mut b = Body::default();
                let size = 15 + r.next(120);
                // Often a callee needs a feature that its caller has not tested for; the verifier says so if it gets there.
                let needs = if r.next(3) == 0 { [0, SOME, ALL][r.next(3)] } else { 0 };
                runnable_with(&mut r, size, &mut b, needs);
                // The last one is the caller of all; 0 calls 1 and 2, 1 calls 2, 2 only the outside.
                rename(&mut b, if k == 3 { 0 } else { k + 1 });
                throw_on(&mut b, &mut r);
                if k == 3 { b } else { callee(&b) }
            })
            .collect();
        let before = unit.clone();
        let mut what_broke = (0u32, "");
        for b in &unit {
            verify_final(b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(b)));
        }
        let mut funcs: Vec<Func> = unit
            .iter_mut()
            .enumerate()
            .map(|(k, b)| Func { sym: if k == 3 { 50 } else { k as u32 }, body: std::mem::take(b), wish: [Wish::None, Wish::Always, Wish::Always, Wish::Never][r.next(4)], exact: true, hidden: k != 3, own: Default::default() })
            .collect();
        // Every fourth unit as in a build without optimization.
        if s % 4 == 3 && !broken {
            let (alive, n) = opt::unit::always(&mut o, &mut funcs, 100, &[], Default::default());
            always += n;
            for (k, f) in funcs.iter().enumerate() {
                let calls = |g: u64| before[k].insts.iter().any(|i| matches!(i.op, Op::Call | Op::Invoke) && opt::inline::direct(&before[k], i) == Some(g));
                assert!(f.body == before[k] || (0..3).any(|g| funcs[g].wish == Wish::Always && calls(g as u64)), "seed {s}: function {k} was changed");
                assert!(alive[k] || f.wish == Wish::Always);
            }
        } else {
            let mut limits = Limits::default();
            if broken {
                const PASSES: [&str; 14] = ["inline", "slots", "walk", "meet", "match", "ask", "ways", "loops", "idle", "hoist", "bytes", "close", "walk", "all"];
                limits.alone = true;
                limits.broken = what_broke_set(&mut what_broke, ([0, 1, 2, 50][r.next(4)], format!("{}@{}", PASSES[r.next(14)], r.next(60)).leak()));
            }
            let (_, n) = opt::unit::run(&mut o, &mut funcs, 100, &[], &limits, &mut opt::team::Fixed::new(s as usize % 3), Default::default());
            (failed, left) = (failed + n.failed, left + n.left);
            funcs.iter_mut().for_each(|f| opt::share::share(&mut f.body));
            inlined += n.inlined;
        }
        for f in &funcs {
            if let Err(e) = verify_final(&f.body) { println!("BADFORM {what_broke:?} {s} {e}"); }
        }
        merged += before[3].blocks.len();
        for input in 0..4u64 {
            let mut all = vec![];
            for (what, main) in [(&before[..], &before[3]), (&[][..], &funcs[3].body)] {
                let after: Vec<Body>;
                let unit = if what.is_empty() {
                    after = funcs.iter().map(|f| f.body.clone()).collect();
                    &after[..]
                } else {
                    what
                };
                let mut m: Vec<u8> = (0..256u64).map(|k| (k * 37 + s * input) as u8).collect();
                let mut calls = vec![];
                let end = call(unit, main, &[s.wrapping_mul(input * 0x1234_5679).wrapping_sub(input), ARGUMENT], &mut m, &mut calls);
                all.push((end, m, calls));
            }
            assert!(all[0].0.is_ok(), "the test's own seed {s}: {:?}", all[0].0);
            ran += 1;
            thrown += matches!(all[0].0, Ok(End::Throws(_))) as u32;
            if broken && all[0] != all[1] { println!("THROUGH {what_broke:?} seed {s} input {input} {:?} {:?}", all[0].0, all[1].0); break; }
            assert!(all[0] == all[1], "seed {s} input {input}: {:?}\nnow {:?}\n{}\n=====\n{}", (&all[0].0, &all[0].2), (&all[1].0, &all[1].2), before.iter().map(write).collect::<Vec<_>>().join("\n--\n"), write(&funcs[3].body));
        }
    }
    println!("{inlined} calls inlined, {always} by the mode for no optimization, {ran} runs, {thrown} ended by an exception");
    println!("{failed} functions made again, {left} of them left as they were");
    assert!(broken == (failed > 1000));
    assert!(inlined > 9_000 && (always > 1000 || broken) && thrown > 1000 && merged > 0);
}

/// A function that calls itself three times, or two that call each other, behind two wrappers: every round took them in again, and
/// three calls became 9, 27 and 81.
#[test]
fn circles_do_not_grow() {
    let _one = ONE.read().unwrap_or_else(|e| e.into_inner());
    let none = Ref::NONE;
    let i = |op, ty, aux, a, b, c| Inst { op, ty, aux, a, b, c };
    let int = |v: i64| Ref::int(v).unwrap();
    // `fn(i64) -> i64`: returns at 0, else adds up what the callees say about one less.
    let body = |to: &[u64], ends: bool| {
        let mut b = Body::default();
        let arg = Arg { ty: Ty::I64, how: How::Plain, align: 0, size: 0, flags: 0 };
        let sig = b.add_sig(Conv::Rust, NO_UNWIND, &[arg], &[arg]);
        b.begin(false, false);
        let x = b.push(i(Op::Param, Ty::I64, 0, none, none, 0), 0);
        if ends {
            let c = b.push(i(Op::Cmp, Ty::I64, Cond::Eq as u16, x, int(0), 0), 0);
            let l = b.add_list(&[1, 0, 2, 0]);
            b.push(i(Op::Branch, Ty::None, 0, c, none, l), 0);
            b.end();
            b.begin(false, false);
            let l = b.add_list(&[int(1).0]);
            b.push(i(Op::Return, Ty::None, 0, none, none, l), 0);
            b.end();
            b.begin(false, false);
        }
        let y = b.push(i(Op::Add, Ty::I64, 0, x, int(-1), 0), 0);
        let mut sum = x;
        for &g in to {
            let (s, l) = (b.sym(Sym::Global(g)), b.add_list(&[if ends { y.0 } else { x.0 }]));
            let r = b.push(i(Op::Call, Ty::I64, 0, s, sig, l), 0);
            sum = b.push(i(Op::Add, Ty::I64, 0, sum, r, 0), 0);
        }
        let l = b.add_list(&[sum.0]);
        b.push(i(Op::Return, Ty::None, 0, none, none, l), 0);
        b.end();
        verify_final(&b).unwrap();
        b
    };
    for circle in [vec![body(&[0, 0, 0], true)], vec![body(&[1, 1], true), body(&[0, 0], true)]] {
        let n = circle.len() as u64;
        let mut all = circle.clone();
        all.extend([body(&[0, 0], false), body(&[n, n], false), body(&[n + 1, n + 1], false)]);
        let before: usize = all.iter().map(|b| b.insts.len()).sum();
        let mut sizes = vec![];
        for rounds in [1, 4, 8] {
            let mut funcs: Vec<Func> = all.iter().enumerate().map(|(k, b)| Func { sym: k as u32, body: b.clone(), wish: Wish::Hint, exact: true, hidden: k + 1 < all.len(), own: Default::default() }).collect();
            opt::unit::run(&mut opt::Opt::default(), &mut funcs, all.len(), &[], &Limits { rounds, start: if rounds % 2 == 0 { 0 } else { u32::MAX }, ..Limits::default() }, &mut opt::team::Fixed::new(0), Default::default());
            funcs.iter().for_each(|f| verify_final(&f.body).unwrap());
            sizes.push(funcs.iter().map(|f| f.body.insts.len()).sum::<usize>());
        }
        println!("{before} instructions, after 1, 4 and 8 rounds {sizes:?}");
        assert!(sizes[2] == sizes[1] && sizes[1] < before * 8, "{before} {sizes:?}");
    }
}

/// `a` calls `b` twice, `b` calls `c`, and `c` has a place that rustc had inlined before. Every place must tell the whole way.
#[test]
fn limit_repeated_inlining_outside_loops() {
    let _one = ONE.read().unwrap_or_else(|e| e.into_inner());
    let body = |calls: &[u64], cycle: bool| {
        let mut b = Body::default();
        let sig = b.add_sig(Conv::Rust, NO_UNWIND, &[], &[]);
        let end = |b: &mut Body| {
            let c = b.add_list(if cycle { &[1, 0] } else { &[] });
            b.push(Inst { op: if cycle { Op::Jump } else { Op::Return }, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c }, 0);
            b.end();
        };
        b.begin(false, false);
        if cycle {
            end(&mut b);
            b.begin(false, false);
        }
        for &to in calls {
            let (a, c) = (b.sym(Sym::Global(to)), b.add_list(&[]));
            b.push(Inst { op: Op::Call, ty: Ty::None, aux: 0, a, b: sig, c }, 0);
        }
        end(&mut b);
        verify_final(&b).unwrap();
        b
    };
    let count = |calls: &[u64], cycle: bool, wish, hidden| {
        let mut funcs = [
            Func { sym: 0, body: body(calls, cycle), wish: Wish::None, exact: true, hidden: false, own: Default::default() },
            Func { sym: 1, body: body(&[2; 12], false), wish, exact: true, hidden, own: Default::default() },
        ];
        let mut limits = Limits::default();
        limits.aggressive();
        let (_, n) = opt::unit::run(&mut opt::Opt::default(), &mut funcs, 3, &[], &limits, &mut opt::team::Fixed::new(0), Default::default());
        assert_eq!(n.failed, 0);
        verify_final(&funcs[0].body).unwrap();
        n.inlined
    };
    assert_eq!(count(&[1; 12], false, Wish::Hint, false), 0);
    assert_eq!(count(&[1; 12], true, Wish::Hint, false), 12);
    assert_eq!(count(&[1; 12], false, Wish::Always, false), 12);
    assert_eq!(count(&[1; 12], true, Wish::Never, false), 0);
    assert_eq!(count(&[1; 11], false, Wish::Hint, false), 11);
    let mut large = [2; 512];
    large[0] = 1;
    assert_eq!(count(&large, false, Wish::None, false), 0);
    assert_eq!(count(&large, false, Wish::None, true), 1);
}

#[test]
fn inlined_code_knows_its_callers() {
    let _one = ONE.read().unwrap_or_else(|e| e.into_inner());
    // Known places: 0 unknown, 1 and 2 calls in `a`, 3 a call in `b`, 4 in `c`, 5 inlined at 4.
    let places = [0, 0, 0, 0, 0, 4];
    let body = |calls: &[(u64, u32)]| {
        let mut b = Body::default();
        let sig = b.add_sig(Conv::Rust, 0, &[], &[]);
        b.begin(false, false);
        for &(to, at) in calls {
            let (s, l) = (b.sym(Sym::Global(to)), b.add_list(&[]));
            b.push(Inst { op: Op::Call, ty: Ty::None, aux: 0, a: s, b: sig, c: l }, at);
        }
        let l = b.add_list(&[]);
        b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c: l }, 0);
        b.end();
        verify_final(&b).unwrap();
        b
    };
    for threads in 0..4 {
        // Number 9 is a function of somebody else.
        let all = [body(&[(1, 1), (1, 2)]), body(&[(2, 3)]), body(&[(9, 4), (9, 5)])];
        let mut funcs: Vec<Func> = all.into_iter().enumerate().map(|(k, body)| Func { sym: k as u32, body, wish: Wish::Always, exact: true, hidden: false, own: Default::default() }).collect();
        let known = opt::origin::Known { places: &places, watched: &[] };
        if threads == 3 {
            opt::unit::always(&mut opt::Opt::default(), &mut funcs, 10, &[], known);
        } else {
            opt::unit::run(&mut opt::Opt::default(), &mut funcs, 10, &[], &Limits::default(), &mut opt::team::Fixed::new(threads), known);
        }
        let a = &funcs[0];
        let way = |mut p: u32| {
            let mut way = vec![];
            while p != 0 {
                let (first, up) = if p < 6 { (p, places[p as usize]) } else { a.own.places[p as usize - 6] };
                way.push(first);
                p = up;
            }
            way
        };
        let ways: Vec<Vec<u32>> = a.body.insts.iter().zip(&a.body.place).filter(|x| x.0.op == Op::Call).map(|x| way(*x.1)).collect();
        assert_eq!(ways, [vec![4, 3, 1], vec![5, 4, 3, 1], vec![4, 3, 2], vec![5, 4, 3, 2]]);
    }
}

fn calls_body(calls: &[u64]) -> Body {
    let mut b = Body::default();
    let sig = b.add_sig(Conv::Rust, 0, &[], &[]);
    b.begin(false, false);
    for &to in calls {
        let (s, l) = (b.sym(Sym::Global(to)), b.add_list(&[]));
        b.push(Inst { op: Op::Call, ty: Ty::None, aux: 0, a: s, b: sig, c: l }, 0);
    }
    let l = b.add_list(&[]);
    b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c: l }, 0);
    b.end();
    b
}

#[test]
fn only_private_single_calls_can_wait_for_their_caller() {
    let _one = ONE.read().unwrap_or_else(|e| e.into_inner());
    for threads in [0, 3] {
        let mut funcs: Vec<Func> = (0..7).map(|sym| {
            let calls: &[u64] = match sym {
                0 => &[1, 2, 3, 4, 5, 5, 6],
                6 => &[6],
                _ => &[7],
            };
            Func { sym, body: calls_body(calls), wish: if sym == 3 { Wish::Never } else { Wish::Hint }, exact: true, hidden: sym != 0, own: Default::default() }
        }).collect();
        // The caller cannot use this function's extra CPU features, so the call survives.
        funcs[2].body.needs = SOME;
        let (alive, count) = opt::unit::run(&mut opt::Opt::default(), &mut funcs, 8, &[4], &Limits::default(), &mut opt::team::Fixed::new(threads), Default::default());
        assert_eq!(count.deferred, [false, true, false, false, false, false, false]);
        assert!(!alive[1] && alive[2] && alive[3] && alive[4]);
        assert_eq!(funcs[0].body.needs, 0);
        assert_eq!(count.failed, 0);
        for f in &funcs {
            verify_final(&f.body).unwrap();
        }
    }
}

#[test]
fn a_private_callee_can_wait_if_its_caller_supports_its_cpu_features() {
    let _one = ONE.read().unwrap_or_else(|e| e.into_inner());
    for (needs, defer) in [(0, false), (Needs::Ssse3.bit(), false), (SOME, true), (ALL, true)] {
        let mut funcs = [
            Func { sym: 0, body: calls_body(&[1]), wish: Wish::None, exact: true, hidden: false, own: Default::default() },
            Func { sym: 1, body: calls_body(&[2]), wish: Wish::Hint, exact: true, hidden: true, own: Default::default() },
        ];
        funcs[0].body.needs = needs;
        funcs[1].body.needs = SOME;
        let (alive, count) = opt::unit::run(&mut opt::Opt::default(), &mut funcs, 3, &[], &Limits::default(), &mut opt::team::Fixed::new(0), Default::default());
        assert_eq!(count.deferred[1], defer);
        assert_eq!(alive[1], !defer);
        assert_eq!(count.failed, 0);
        verify_final(&funcs[0].body).unwrap();
    }
}

#[test]
fn a_large_callee_only_inlines_when_required() {
    let _one = ONE.read().unwrap_or_else(|e| e.into_inner());
    for (wish, keep) in [(Wish::Hint, true), (Wish::Always, false)] {
        let mut funcs = [
            Func { sym: 0, body: calls_body(&[1]), wish: Wish::None, exact: true, hidden: false, own: Default::default() },
            Func { sym: 1, body: calls_body(&[2; 1200]), wish, exact: true, hidden: true, own: Default::default() },
        ];
        let (alive, count) = opt::unit::run(&mut opt::Opt::default(), &mut funcs, 3, &[], &Limits::default(), &mut opt::team::Fixed::new(0), Default::default());
        assert_eq!(count.failed, 0);
        assert_eq!(alive[1], keep, "{wish:?}");
        let calls = funcs[0].body.insts.iter().filter(|i| i.op == Op::Call).count();
        assert_eq!(calls, if keep { 1 } else { 1200 });
        verify_final(&funcs[0].body).unwrap();
    }
}

/// Without optimization a call goes only if the function asks for it. One that calls itself stays, also if the others of its circle made it
/// so: the first of the unit goes into the second, as in LLVM.
#[test]
fn always_takes_what_llvm_takes() {
    let _one = ONE.read().unwrap_or_else(|e| e.into_inner());
    let (yes, no) = (Wish::Always, Wish::Hint);
    // Number 9 is a function of somebody else.
    let cases: [(&[(Wish, &[u64])], &[Option<&[u64]>]); 5] = [
        // Nobody calls number 1, but it stays, and with it what it calls.
        (&[(no, &[9]), (no, &[2]), (yes, &[2, 9])], &[Some(&[9]), Some(&[2]), Some(&[2, 9])]),
        (&[(no, &[1, 2]), (yes, &[9]), (no, &[9, 9])], &[Some(&[9, 2]), None, Some(&[9, 9])]),
        (&[(no, &[1]), (yes, &[1, 9])], &[Some(&[1]), Some(&[1, 9])]),
        (&[(no, &[1]), (yes, &[2, 9]), (yes, &[1])], &[Some(&[2, 9]), None, Some(&[2, 9])]),
        (&[(no, &[2]), (yes, &[2, 9]), (yes, &[1])], &[Some(&[2]), None, Some(&[2, 9])]),
    ];
    for (n, (unit, want)) in cases.iter().enumerate() {
        let mut funcs: Vec<Func> = unit.iter().enumerate().map(|(k, (wish, calls))| Func { sym: k as u32, body: calls_body(calls), wish: *wish, exact: true, hidden: k > 0, own: Default::default() }).collect();
        let (alive, _) = opt::unit::always(&mut opt::Opt::default(), &mut funcs, 10, &[], Default::default());
        let left = |b: &Body| b.insts.iter().filter(|i| i.op == Op::Call).map(|i| opt::inline::direct(b, i).unwrap()).collect::<Vec<_>>();
        let got: Vec<Option<Vec<u64>>> = funcs.iter().zip(&alive).map(|(f, a)| a.then(|| left(&f.body))).collect();
        assert!(got.iter().map(|g| g.as_deref()).eq(want.iter().copied()), "case {n}: {got:?}");
    }
}

fn what_broke_set(w: &mut (u32, &'static str), x: (u32, &'static str)) -> (u32, &'static str) { *w = x; x }
