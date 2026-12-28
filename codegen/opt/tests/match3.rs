//! Switches on `a.cmp(&b)` and branches that ask for one pair twice.
use form::random::Rng;
use form::run::{End, run};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;

fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let ty = [Ty::I8, Ty::I32, Ty::I64][r.next(3)];
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(ty), arg(ty), arg(Ty::I32)], &[arg(Ty::I32)]);
    let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 0);
    let int = |v: usize| Ref::int(v as i64).unwrap();
    b.begin(false, false);
    let [x, y, z] = [ty, ty, Ty::I32].map(|t| {
        let c = b.insts.len() as u32;
        put(&mut b, Op::Param, t, 0, NONE, NONE, c)
    });
    let signed = r.next(2) == 0;
    let (lt, gt) = if signed { (Cond::SLt, Cond::SGt) } else { (Cond::ULt, Cond::UGt) };
    // Three steps, each a match or two tests. All of them may leave to the last block.
    let steps = 1 + r.next(3) as u32;
    let last = 4 * steps;
    let mut old = z;
    let mut same = NONE;
    for s in 0..steps {
        let next = |r: &mut Rng, old: Ref, same: Ref| -> Vec<u32> {
            let v = [int(r.next(4)), int(r.next(4)), old, same][r.next(if same == NONE { 3 } else { 4 })];
            let to = if r.next(3) == 0 { last } else { 4 * s + 4 };
            if to == last { vec![to, 1, v.0] } else { vec![to, 2, v.0, int(r.next(2)).0] }
        };
        let (a, c) = if r.next(3) == 0 { (y, x) } else { (x, y) };
        let conds = [Cond::Eq, Cond::Ne, lt, gt, not(gt), not(lt)];
        let edge = |to: u32| vec![to, 0];
        let direct = r.next(2) == 0;
        let mut ends: Vec<Vec<u32>> = (0..4).map(|_| next(r, old, same)).collect();
        if r.next(2) == 0 {
            ends[1] = ends[0].clone();
        }
        if r.next(2) == 0 {
            ends[2] = ends[r.next(2)].clone();
        }
        let out = |k: usize| if direct { ends[k].clone() } else { edge(4 * s + 1 + k as u32 % 3) };
        let l = if r.next(2) == 0 {
            let p = put(&mut b, Op::Cmp, ty, lt as u16, a, c, 0);
            let q = put(&mut b, Op::Cmp, ty, [gt, Cond::Ne][r.next(2)] as u16, a, c, 0);
            let v = put(&mut b, Op::Select, Ty::I8, 0, p, Ref::int(-1).unwrap(), q.0);
            let mut l = out(0);
            for (n, k) in [-1, 0, 1].into_iter().enumerate().skip(r.next(2)) {
                l.push(Ref::int(k).unwrap().0);
                l.extend(out(n));
            }
            let l = b.add_list(&l);
            put(&mut b, Op::Switch, Ty::I8, 0, v, NONE, l);
            None
        } else {
            let p = put(&mut b, Op::Cmp, ty, conds[r.next(6)] as u16, a, c, 0);
            let mut l = out(0);
            let at = if r.next(2) == 0 { 0 } else { l.len() };
            l.splice(at..at, edge(4 * s + 1));
            let l = b.add_list(&l);
            put(&mut b, Op::Branch, Ty::None, 0, p, NONE, l);
            Some(())
        };
        b.end();
        for k in 0..3 {
            b.begin(false, false);
            if k == 0 && l.is_some() {
                let q = put(&mut b, Op::Cmp, ty, conds[r.next(6)] as u16, a, c, 0);
                let (one, two) = (ends[0].clone(), ends[1].clone());
                let l = b.add_list(&if r.next(2) == 0 { [one, two] } else { [two, one] }.concat());
                put(&mut b, Op::Branch, Ty::None, 0, q, NONE, l);
            } else {
                let l = b.add_list(&ends[k]);
                put(&mut b, Op::Jump, Ty::None, 0, NONE, NONE, l);
            }
            b.end();
        }
        b.begin(false, false);
        let v = put(&mut b, Op::Param, Ty::I32, 0, NONE, NONE, 0);
        if s + 1 < steps {
            same = put(&mut b, Op::Param, Ty::I32, 0, NONE, NONE, 0);
            let m = put(&mut b, Op::Mul, Ty::I32, 0, v, int(7), 0);
            old = put(&mut b, Op::Add, Ty::I32, 0, m, same, 0);
        } else {
            if r.next(4) == 0 {
                put(&mut b, Op::Cmp, Ty::I32, r.next(10) as u16, v, int(r.next(4)), 0);
            }
            let v = if r.next(2) == 0 {
                let c = put(&mut b, Op::Cmp, Ty::I32, r.next(10) as u16, v, int(r.next(4)), 0);
                put(&mut b, Op::ZExt, Ty::I32, 0, c, NONE, Ty::I8 as u32)
            } else {
                v
            };
            let l = b.add_list(&[v.0]);
            put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
            b.end();
        }
    }
    b
}
fn not(c: Cond) -> Cond {
    opt::fold::not(c)
}
fn all(n: u64) -> [usize; 3] {
    let (mut o, mut seen) = (opt::Opt::default(), [0; 3]);
    for s in 1..=n {
        let mut r = Rng(s * 0x9e37_79b9 + 3);
        r.next(2);
        let b = body(&mut r);
        // Blocks without a way in, and some that stand too early.
        let mut tidy = Body::default();
        opt::thread::layout(&b, &mut tidy);
        let b = tidy;
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let (mut asked, mut out) = (b.clone(), Body::default());
        if opt::match3::asks(&mut asked, &mut out) {
            verify_final(&asked).unwrap_or_else(|e| panic!("seed {s}, asks alone: {e}\n{}", write(&asked)));
        }
        let mut now = b.clone();
        o.run(&mut now);
        verify_final(&now).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}", write(&now)));
        let count = |b: &Body, op: Op| b.insts.iter().filter(|i| i.op == op).count();
        seen[0] += count(&b, Op::Switch);
        seen[1] += count(&now, Op::Switch);
        seen[2] += (count(&b, Op::Branch) + count(&b, Op::Switch)).saturating_sub(count(&now, Op::Branch));
        for (x, y) in [(1, 1), (0, 1), (1, 0), (255, 1), (1, 255), (127, 128), (128, 127)] {
            let up = |x: u64| if x > 127 { x | u64::MAX << 8 } else { x } & u64::MAX >> (64 - 8 * b.insts[0].ty.bytes());
            let see = |b: &Body| -> End { run(b, &[up(x), up(y), s & 0xff], &mut [], &mut |_, _| Ok([0, 0]), 1000).unwrap() };
            assert!(see(&b) == see(&asked), "seed {s} {x} {y}, asks alone\n{}\n=====\n{}", write(&b), write(&asked));
            assert!(see(&b) == see(&now), "seed {s} {x} {y}: {:?} and not {:?}\n{}\n=====\n{}", see(&now), see(&b), write(&b), write(&now));
        }
    }
    seen
}

#[test]
fn matches_are_the_same() {
    let n = std::env::var("COUNT").map_or(300_000, |c| c.parse().unwrap());
    let seen = all(n);
    println!("{} to {} switches, {} branches gone", seen[0], seen[1], seen[2]);
    assert!(seen[1] * 100 < seen[0], "{seen:?}");
    #[cfg(feature = "plant")]
    {
        std::panic::set_hook(Box::new(|_| {}));
        let missed: Vec<u32> = (108..=111)
            .filter(|&k| {
                opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
                std::panic::catch_unwind(|| all(100_000)).is_ok()
            })
            .collect();
        assert!(missed.is_empty(), "not found: {missed:?}");
    }
}
