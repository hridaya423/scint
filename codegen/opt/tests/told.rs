//! What a loop's own test says about every round, and what an access says about its pointer.
use form::run::{ARGUMENT, run};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;

fn put(b: &mut Body, op: Op, ty: Ty, aux: u16, x: Ref, y: Ref, c: u32) -> Ref {
    b.push(Inst { op, ty, aux, a: x, b: y, c }, 0)
}
fn start(b: &mut Body, args: &[Ty], back: Ty) {
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &args.iter().map(|&t| arg(t)).collect::<Vec<_>>(), &[arg(back)]);
}
fn see(b: &mut Body, x: Ref) {
    let arg = Arg { ty: Ty::I8, how: How::Plain, align: 0, size: 0, flags: 0 };
    let sig = b.add_sig(Conv::Rust, NO_UNWIND, &[arg], &[]);
    let (s, l) = (b.sym(Sym::Global(7)), b.add_list(&[x.0]));
    b.push(Inst { op: Op::Call, ty: Ty::None, aux: 0, a: s, b: sig, c: l }, 0);
}
fn finish(b: &mut Body, x: Ref) {
    let l = b.add_list(&[x.0]);
    put(b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
}

/// `x = from; if x GUARD end { loop { see(x ASKED end); x += step; if !(x COND end) { break } } }`
fn counter(guard: Cond, asked: Cond, cond: Cond, step: i64, from: Option<i64>, turned: bool) -> Body {
    let mut b = Body::default();
    start(&mut b, &[Ty::I8, Ty::I8], Ty::I8);
    let int = |v: i64| Ref::int(v).unwrap();
    b.begin(false, false);
    let first = put(&mut b, Op::Param, Ty::I8, 0, NONE, NONE, 0);
    let end = put(&mut b, Op::Param, Ty::I8, 0, NONE, NONE, 1);
    let first = from.map_or(first, int);
    let g = put(&mut b, Op::Cmp, Ty::I8, guard as u16, first, end, 0);
    let l = b.add_list(&[1, 1, first.0, 2, 0]);
    put(&mut b, Op::Branch, Ty::None, 0, g, NONE, l);
    b.end();
    b.begin(false, false);
    let x = put(&mut b, Op::Param, Ty::I8, 0, NONE, NONE, 0);
    let a = put(&mut b, Op::Cmp, Ty::I8, asked as u16, x, end, 0);
    see(&mut b, a);
    let n = put(&mut b, Op::Add, Ty::I8, 0, x, int(step), 0);
    let c = if turned { put(&mut b, Op::Cmp, Ty::I8, opt::fold::swapped(cond) as u16, end, n, 0) } else { put(&mut b, Op::Cmp, Ty::I8, cond as u16, n, end, 0) };
    let l = b.add_list(&[1, 1, n.0, 2, 0]);
    put(&mut b, Op::Branch, Ty::None, 0, c, NONE, l);
    b.end();
    b.begin(false, false);
    finish(&mut b, int(5));
    b
}
/// `if way { read(p) } see(p == 0)`, with the question also behind a merge with the address of something else.
fn pointer(inside: bool, merged: bool) -> Body {
    let mut b = Body::default();
    start(&mut b, &[Ty::Ptr, Ty::I8, Ty::Ptr], Ty::I8);
    b.begin(false, false);
    let [p, way, q] = [(Ty::Ptr, 0), (Ty::I8, 1), (Ty::Ptr, 2)].map(|(t, n)| put(&mut b, Op::Param, t, 0, NONE, NONE, n));
    let l = b.add_list(&[1, 0, 2, 1, q.0]);
    let c = put(&mut b, Op::Cmp, Ty::I8, Cond::Ne as u16, way, Ref::int(0).unwrap(), 0);
    put(&mut b, Op::Branch, Ty::None, 0, c, NONE, l);
    b.end();
    let ask = |b: &mut Body, p: Ref| {
        let c = put(b, Op::Cmp, Ty::Ptr, Cond::Eq as u16, p, Ref::int(0).unwrap(), 0);
        see(b, c);
    };
    b.begin(false, false);
    let x = put(&mut b, Op::Load, Ty::I8, 0, p, NONE, 0);
    see(&mut b, x);
    if inside {
        ask(&mut b, p);
    }
    let l = b.add_list(&[2, 1, p.0]);
    put(&mut b, Op::Jump, Ty::None, 0, NONE, NONE, l);
    b.end();
    b.begin(false, false);
    let m = put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, 0);
    ask(&mut b, if merged { m } else { p });
    finish(&mut b, Ref::int(1).unwrap());
    b
}
/// How many comparisons are gone.
fn check(b: &Body, inputs: &[Vec<u64>]) -> usize {
    verify_final(b).unwrap();
    let mut now = b.clone();
    opt::Opt::default().run(&mut now);
    verify_final(&now).unwrap();
    for args in inputs {
        let ends = [b, &now].map(|b| {
            let mut calls = vec![];
            let mut memory = vec![9u8; 64];
            let end = run(b, args, &mut memory, &mut |f, a| { calls.push((f, a.to_vec())); Ok([0, 0]) }, 5_000);
            (end.is_ok(), if end.is_ok() { calls } else { vec![] })
        });
        assert!(ends[0] == ends[1], "{args:?}\n{}\n=====\n{}", write(b), write(&now));
    }
    let count = |b: &Body| b.insts.iter().filter(|i| i.op == Op::Cmp).count();
    count(b) - count(&now).min(count(b))
}
fn all() {
    let ways: Vec<Vec<u64>> = [0, 1, 2, 3, 100, 127, 128, 129, 200, 254, 255].iter().flat_map(|&x| [0, 1, 2, 3, 100, 127, 128, 129, 200, 254, 255].map(|y| vec![x, y])).collect();
    let mut gone = 0;
    for guard in &Cond::ALL[..10] {
        for asked in &Cond::ALL[..10] {
            for cond in &Cond::ALL[..10] {
                for step in [1, -1, 3] {
                    for (from, turned) in [(None, false), (None, true), (Some(0), false)] {
                        gone += (check(&counter(*guard, *asked, *cond, step, from, turned), &ways) > 0) as usize;
                    }
                }
            }
        }
    }
    println!("{gone} of 9000 loops lost a comparison");
    assert!(gone > 500);
    let places: Vec<Vec<u64>> = [(ARGUMENT, 1, ARGUMENT), (0, 0, ARGUMENT), (ARGUMENT, 0, 0), (ARGUMENT, 1, 0), (0, 0, 0)].map(|(p, w, q)| vec![p, w, q]).to_vec();
    assert_eq!([(true, false), (true, true), (false, false), (false, true)].map(|(i, m)| check(&pointer(i, m), &places) > 0), [true, true, false, false]);
}
static ONE: std::sync::RwLock<()> = std::sync::RwLock::new(());
#[test]
fn every_round_is_told_the_truth() {
    let _one = ONE.read().unwrap_or_else(|e| e.into_inner());
    all();
}
#[cfg(feature = "plant")]
#[test]
fn planted_mistakes_are_found() {
    let _one = ONE.write().unwrap_or_else(|e| e.into_inner());
    for p in [128, 129, 160] {
        opt::tidy::PLANT.store(p, std::sync::atomic::Ordering::Relaxed);
        let found = std::panic::catch_unwind(all).is_err();
        opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(found, "plant {p}");
    }
}
