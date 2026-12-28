//! Values made of several comparisons of one pair, remainders beside what they were divided by, and comparisons of widened numbers.
use form::random::Rng;
use form::run::{End, run};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
const EDGES: [u64; 12] = [0, 1, 2, 5, 9, 127, 128, 255, 0x7fff_ffff, 0x8000_0000, i64::MAX as u64, u64::MAX];

fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let ty = [Ty::I8, Ty::I16, Ty::I32, Ty::I64][r.next(4)];
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(ty); 3], &[arg(Ty::I8)]);
    b.begin(false, false);
    let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 0);
    let mut number: Vec<Ref> = (0..3).map(|c| put(&mut b, Op::Param, ty, 0, NONE, NONE, c)).collect();
    let mut bits = vec![];
    let three = [-1, 0, 1, 0, 1, -1].map(|v| Ref::int(v).unwrap());
    if r.next(3) == 0 {
        let m = Ref::int([3, 5, 7, 100][r.next(4)]).unwrap();
        // 1 at least, because a division by 0 ends the program.
        let one = put(&mut b, Op::Or, ty, 0, number[2], Ref::int(1).unwrap(), 0);
        let (op, by) = ([Op::URem, Op::URem, Op::UDiv, Op::And][r.next(4)], [m, one][r.next(2)]);
        let x = put(&mut b, op, ty, 0, number[0], by, 0);
        number = vec![x, if r.next(4) == 0 { number[1] } else { by }, [m, Ref::int(4).unwrap(), Ref::int(2).unwrap()][r.next(3)]];
    }
    let sign = r.next(2) == 0;
    let mixed = r.next(6) == 0;
    for _ in 0..2 + r.next(8) {
        let any = |r: &mut Rng, v: &[Ref]| if v.is_empty() || r.next(3) == 0 { three[r.next(6)] } else { v[v.len() - 1 - r.next(v.len().min(4))] };
        let new = match r.next(8) {
            0..=2 => {
                let c = Cond::ALL[[0, 1, 2, 3, 4, 5, 6, 7, 8, 9][r.next(10)]];
                let c = if mixed || matches!(c, Cond::Eq | Cond::Ne) || sign == matches!(c, Cond::SLt | Cond::SLe | Cond::SGt | Cond::SGe) { c } else { Cond::Ne };
                let (x, y) = if r.next(6) == 0 { (0, 2) } else if r.next(3) == 0 { (1, 0) } else { (0, 1) };
                let (mut x, mut y, mut t) = (number[x], number[y], ty);
                if ty != Ty::I64 && matches!((x.kind(), y.kind()), (Kind::Value(_), Kind::Value(_))) && r.next(3) == 0 {
                    let op = [Op::ZExt, Op::SExt][r.next(2)];
                    (x, y, t) = (put(&mut b, op, Ty::I64, 0, x, NONE, ty as u32), put(&mut b, op, Ty::I64, 0, y, NONE, ty as u32), Ty::I64);
                }
                put(&mut b, Op::Cmp, t, c as u16, x, y, 0)
            }
            3 | 4 => {
                let (c, x, y) = (any(r, &bits), any(r, &bits), any(r, &bits));
                let c = put(&mut b, Op::Cmp, Ty::I8, Cond::Ne as u16, c, three[1], 0);
                put(&mut b, Op::Select, Ty::I8, 0, c, x, y.0)
            }
            5 | 6 => {
                let (x, k) = (any(r, &bits), three[r.next(3)]);
                put(&mut b, Op::Cmp, Ty::I8, r.next(10) as u16, x, k, 0)
            }
            _ => {
                let (x, y) = (any(r, &bits), any(r, &bits));
                put(&mut b, [Op::And, Op::Or, Op::Xor][r.next(3)], Ty::I8, 0, x, y, 0)
            }
        };
        bits.push(new);
    }
    let l = b.add_list(&[bits[bits.len() - 1].0]);
    put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
    b
}
fn all(n: u64) -> [usize; 2] {
    let (mut o, mut seen) = (opt::Opt::default(), [0; 2]);
    for s in 1..=n {
        let mut r = Rng(s * 0x9e37_79b9 + 5);
        r.next(2);
        let b = body(&mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let mut now = b.clone();
        o.run(&mut now);
        verify_final(&now).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}", write(&now)));
        let count = |b: &Body| b.insts.iter().filter(|i| i.op != Op::Param).count();
        seen[0] += count(&b);
        seen[1] += count(&now);
        for k in 0..24 {
            let x = EDGES[r.next(12)];
            let y = if k % 3 == 0 { x } else { EDGES[r.next(12)].wrapping_add(r.next(3) as u64) };
            let m = u64::MAX >> (64 - 8 * b.insts[0].ty.bytes());
            let args = [x & m, y & m, r.next(300) as u64 & m];
            let see = |b: &Body| -> End { run(b, &args, &mut [], &mut |_, _| Ok([0, 0]), 1000).unwrap() };
            assert!(see(&b) == see(&now), "seed {s} {args:?}: {:?} and not {:?}\n{}\n=====\n{}", see(&now), see(&b), write(&b), write(&now));
        }
    }
    seen
}

#[test]
fn orders_are_the_same() {
    let n = std::env::var("COUNT").map_or(300_000, |c| c.parse().unwrap());
    let seen = all(n);
    println!("{} to {} instructions", seen[0], seen[1]);
    #[cfg(feature = "plant")]
    {
        std::panic::set_hook(Box::new(|_| {}));
        let missed: Vec<u32> = (100..=103)
            .filter(|&k| {
                opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
                std::panic::catch_unwind(|| all(100_000)).is_ok()
            })
            .collect();
        assert!(missed.is_empty(), "not found: {missed:?}");
    }
}
