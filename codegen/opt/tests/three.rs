//! `a.cmp(&b)` compared with a constant: every condition, every order of the operands, and shapes that only look like it.
use form::run::{End, run};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
const VALUES: [u64; 12] = [0, 1, 2, 3, 64, 126, 127, 128, 129, 200, 254, 255];

/// `other`: the second comparison is of a third value.
fn body(less: Cond, turn: [bool; 2], c: Cond, k: i64, other: bool) -> Body {
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(Ty::I8), arg(Ty::I8), arg(Ty::I8)], &[arg(Ty::I8)]);
    b.begin(false, false);
    for c in 0..3 {
        b.push(Inst { op: Op::Param, ty: Ty::I8, aux: 0, a: NONE, b: NONE, c }, 1);
    }
    let mut cmp = |c: Cond, x, y| b.push(Inst { op: Op::Cmp, ty: Ty::I8, aux: c as u16, a: x, b: y, c: 0 }, 1);
    let (x, y) = if turn[0] { (Ref(1), Ref(0)) } else { (Ref(0), Ref(1)) };
    let p = cmp(less, x, y);
    let z = Ref(if other { 2 } else { 1 });
    let q = if turn[1] { cmp(Cond::Ne, z, Ref(0)) } else { cmp(Cond::Ne, Ref(0), z) };
    let v = b.push(Inst { op: Op::Select, ty: Ty::I8, aux: 0, a: p, b: Ref::int(-1).unwrap(), c: q.0 }, 1);
    let r = b.push(Inst { op: Op::Cmp, ty: Ty::I8, aux: c as u16, a: v, b: Ref::int(k).unwrap(), c: 0 }, 1);
    let l = b.add_list(&[r.0]);
    b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: NONE, b: NONE, c: l }, 1);
    b.end();
    b
}
/// Whether the answer still needs the select. A dead one may stay behind; the machine code leaves it out.
fn uses_select(b: &Body) -> bool {
    let r = Ref(b.list(b.insts.last().unwrap().c)[0]);
    let Kind::Value(v) = r.kind() else { return false };
    let i = b.insts[v as usize];
    [i.a, i.b].iter().any(|r| matches!(r.kind(), Kind::Value(v) if *r != NONE && b.insts[v as usize].op == Op::Select))
}
fn search() -> (u32, Option<String>) {
    let mut o = opt::Opt::default();
    let mut left = 0;
    for less in [Cond::ULt, Cond::SLt, Cond::UGt, Cond::SGt, Cond::ULe, Cond::SGe] {
        for n in 0..8 {
            let (turn, other) = ([n & 1 != 0, n & 2 != 0], n & 4 != 0);
            for c in Cond::ALL.iter().take(10) {
                for k in [-128, -2, -1, 0, 1, 2, 127] {
                    let b = body(less, turn, *c, k, other);
                    verify_final(&b).unwrap();
                    let mut d = b.clone();
                    o.run(&mut d);
                    verify_final(&d).unwrap_or_else(|e| panic!("{e}\n{}", write(&d)));
                    let real = !other && !matches!(less, Cond::ULe | Cond::SGe);
                    left += (real && uses_select(&d)) as u32;
                    for x in VALUES.iter().flat_map(|x| VALUES.iter().map(move |y| [*x, *y, 7 ^ *y])) {
                        let see = |b: &Body| -> End { run(b, &x, &mut [], &mut |_, _| Ok([0, 0]), 100).unwrap() };
                        if see(&b) != see(&d) {
                            return (left, Some(format!("{x:?}\n{}\n{}", write(&b), write(&d))));
                        }
                    }
                }
            }
        }
    }
    (left, None)
}

#[test]
fn an_order_compared_with_a_constant_is_one_comparison() {
    let (left, wrong) = search();
    assert!(wrong.is_none(), "{}", wrong.unwrap());
    assert_eq!(left, 0, "bodies that still make -1, 0 or 1");
    #[cfg(feature = "plant")]
    {
        opt::tidy::PLANT.store(25, std::sync::atomic::Ordering::Relaxed);
        assert!(search().1.is_some(), "the planted mistake was not found");
        opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
    }
}
