//! Blocks that only ask what each way in has compared, differences that are only compared with zero, loops with a single round, and
//! pointers that meet as numbers.
use form::run::{End, run};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
fn put(b: &mut Body, op: Op, ty: Ty, aux: u16, x: Ref, y: Ref, c: u32) -> Ref {
    b.push(Inst { op, ty, aux, a: x, b: y, c }, 0)
}
fn end(b: &mut Body, op: Op, a: Ref, l: &[u32]) {
    let l = b.add_list(l);
    put(b, op, Ty::None, 0, a, NONE, l);
    b.end();
}
/// `(asked, v) = if x < y { (x ONE y, x) } else { (x BY y TWO far, y) }; if asked { v + 1 } else { v ^ 90 }`. `how`: how the last question is put.
fn body(one: Cond, two: Cond, by: Op, far: i64, how: usize) -> Body {
    let int = |v: i64| Ref::int(v).unwrap();
    let mut b = Body::default();
    let arg = Arg { ty: Ty::I8, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg, arg], &[arg]);
    b.begin(false, false);
    let [x, y] = [0, 1].map(|n| put(&mut b, Op::Param, Ty::I8, 0, NONE, NONE, n));
    let c = put(&mut b, Op::Cmp, Ty::I8, Cond::ULt as u16, x, y, 0);
    end(&mut b, Op::Branch, c, &[1, 0, 2, 0]);
    b.begin(false, false);
    let c = put(&mut b, Op::Cmp, Ty::I8, one as u16, x, y, 0);
    end(&mut b, Op::Jump, NONE, &[3, 2, c.0, x.0]);
    b.begin(false, false);
    let d = put(&mut b, by, Ty::I8, 0, x, y, 0);
    let c = put(&mut b, Op::Cmp, Ty::I8, two as u16, d, int(far), 0);
    end(&mut b, Op::Jump, NONE, &[3, 2, c.0, y.0]);
    b.begin(false, false);
    let [c, v] = [0, 1].map(|n| put(&mut b, Op::Param, Ty::I8, 0, NONE, NONE, n));
    let c = match how {
        0 => c,
        1 => put(&mut b, Op::Cmp, Ty::I8, Cond::Ne as u16, c, int(0), 0),
        _ => put(&mut b, Op::Cmp, Ty::I8, Cond::Eq as u16, c, int(0), 0),
    };
    end(&mut b, Op::Branch, c, &[4, 1, v.0, 5, 1, v.0]);
    for (op, by) in [(Op::Add, 1), (Op::Xor, 90)] {
        b.begin(false, false);
        let v = put(&mut b, Op::Param, Ty::I8, 0, NONE, NONE, 0);
        let v = put(&mut b, op, Ty::I8, 0, v, int(by), 0);
        end(&mut b, Op::Return, NONE, &[v.0]);
    }
    b
}
fn all() {
    let some = [0u64, 1, 2, 90, 127, 128, 129, 200, 254, 255];
    let mut alone = (0, 0);
    for one in &Cond::ALL[..10] {
        for two in &Cond::ALL[..10] {
            for (by, far, how) in [(Op::Sub, 0), (Op::Xor, 0), (Op::Sub, 1), (Op::Xor, 1)].into_iter().flat_map(|(o, f)| [0, 1, 2].map(|h| (o, f, h))) {
                let b = body(*one, *two, by, far, how);
                verify_final(&b).unwrap();
                let (mut ways, mut spare) = (b.clone(), Body::default());
                assert!(opt::thread::Thread::default().run(&mut ways, &mut spare));
                alone.0 += (ways.blocks.len() == 5) as usize;
                alone.1 += 1;
                let mut now = b.clone();
                opt::Opt::default().run(&mut now);
                for c in [&ways, &now] {
                    verify_final(c).unwrap_or_else(|e| panic!("{e}\n{}", write(c)));
                    for (x, y) in some.iter().flat_map(|&x| some.map(|y| (x, y))) {
                        let [was, is] = [&b, c].map(|b| match run(b, &[x, y], &mut [], &mut |_, _| Err(0), 100) {
                            Ok(End::Returns(r)) => r[0] & 0xff,
                            e => panic!("{e:?}"),
                        });
                        assert!(was == is, "{x} {y}: {was} {is}\n{}\n=====\n{}", write(&b), write(c));
                    }
                }
            }
        }
    }
    assert_eq!(alone.0, alone.1, "every question is asked where it is answered");
}
/// `i = from; loop { sum = sum * 3 + i; if inner { while sum & 1 { sum >>= 1 } } i += 1; if !(i COND to) { break } } sum`, with a second way
/// in that begins with `other`.
fn rounds(cond: Cond, from: i64, other: i64, to: i64, inner: bool) -> Body {
    let int = |v: i64| Ref::int(v).unwrap();
    let mut b = Body::default();
    let arg = Arg { ty: Ty::I64, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg, arg], &[arg]);
    b.begin(false, false);
    let [x, y] = [0, 1].map(|n| put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, n));
    let c = put(&mut b, Op::Cmp, Ty::I64, Cond::ULt as u16, x, y, 0);
    end(&mut b, Op::Branch, c, &[1, 0, 2, 0]);
    for i in [from, other] {
        b.begin(false, false);
        end(&mut b, Op::Jump, NONE, &[3, 2, int(i).0, x.0]);
    }
    b.begin(false, false);
    let [i, sum] = [0, 1].map(|n| put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, n));
    let sum = put(&mut b, Op::Mul, Ty::I64, 0, sum, int(3), 0);
    let mut sum = put(&mut b, Op::Add, Ty::I64, 0, sum, i, 0);
    let mut here = 3;
    if inner {
        end(&mut b, Op::Jump, NONE, &[4, 1, sum.0]);
        b.begin(false, false);
        let s = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 0);
        let c = put(&mut b, Op::Trunc, Ty::I8, 0, s, NONE, Ty::I64 as u32);
        let c = put(&mut b, Op::And, Ty::I8, 0, c, int(1), 0);
        sum = put(&mut b, Op::LShr, Ty::I64, 0, s, int(1), 0);
        end(&mut b, Op::Branch, c, &[4, 1, sum.0, 5, 0]);
        b.begin(false, false);
        here = 5;
    }
    let n = put(&mut b, Op::Add, Ty::I64, 0, i, int(1), 0);
    let c = put(&mut b, Op::Cmp, Ty::I64, cond as u16, n, int(to), 0);
    end(&mut b, Op::Branch, c, &[3, 2, n.0, sum.0, here + 1, 0]);
    b.begin(false, false);
    end(&mut b, Op::Return, NONE, &[sum.0]);
    b
}
/// `p = if way { a as usize } else { b as usize or 0 or a number }; if p != 0 { *(p as *const u8) } else { 7 }`
fn pointer(other: usize) -> Body {
    let int = |v: i64| Ref::int(v).unwrap();
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr), arg(Ty::Ptr)], &[arg(Ty::I8)]);
    b.begin(false, false);
    let [way, p, q] = [(Ty::I64, 0), (Ty::Ptr, 1), (Ty::Ptr, 2)].map(|(t, n)| put(&mut b, Op::Param, t, 0, NONE, NONE, n));
    let c = put(&mut b, Op::Cmp, Ty::I64, Cond::Eq as u16, way, int(0), 0);
    end(&mut b, Op::Branch, c, &[1, 0, 2, 0]);
    for k in 0..2 {
        b.begin(false, false);
        let x = match (k, other) {
            (0, _) => put(&mut b, Op::Bits, Ty::I64, 0, p, NONE, Ty::Ptr as u32),
            (_, 0) => put(&mut b, Op::Bits, Ty::I64, 0, q, NONE, Ty::Ptr as u32),
            (_, 1) => int(0),
            _ => way,
        };
        end(&mut b, Op::Jump, NONE, &[3, 1, x.0]);
    }
    b.begin(false, false);
    let n = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 0);
    let p = put(&mut b, Op::Bits, Ty::Ptr, 0, n, NONE, Ty::I64 as u32);
    let c = put(&mut b, Op::Cmp, Ty::I64, Cond::Eq as u16, n, int(0), 0);
    end(&mut b, Op::Branch, c, &[4, 0, 5, 0]);
    b.begin(false, false);
    end(&mut b, Op::Return, NONE, &[int(7).0]);
    b.begin(false, false);
    let x = put(&mut b, Op::Load, Ty::I8, 0, p, NONE, 0);
    end(&mut b, Op::Return, NONE, &[x.0]);
    b
}
fn same(b: &Body, args: &[&[u64]]) -> [Body; 2] {
    verify_final(b).unwrap_or_else(|e| panic!("{e}\n{}", write(b)));
    let (mut ways, mut now, mut spare) = (b.clone(), b.clone(), Body::default());
    opt::thread::Thread::default().run(&mut ways, &mut spare);
    opt::Opt::default().run(&mut now);
    for c in [&ways, &now] {
        verify_final(c).unwrap_or_else(|e| panic!("{e}\n{}\n=====\n{}", write(b), write(c)));
        for a in args {
            let [was, is] = [b, c].map(|b| match run(b, a, &mut [5, 6, 7, 8], &mut |_, _| Err(0), 1_000) {
                Ok(End::Returns(r)) => Some(r[0]),
                _ => None,
            });
            assert!(was.is_none() || was == is, "{a:?}: {was:?} {is:?}\n{}\n=====\n{}", write(b), write(c));
        }
    }
    [ways, now]
}
fn more() {
    let mut once = 0;
    for cond in &Cond::ALL[..10] {
        for (from, other, to) in (0..3).flat_map(|f| (0..3).flat_map(move |o| (0..5).map(move |t| (f, o, t)))) {
            for inner in [false, true] {
                let b = rounds(*cond, from, other, to, inner);
                let [c, _] = same(&b, &[&[1, 2], &[2, 1], &[77, 99], &[99, 77]]);
                once += c.blocks.iter().enumerate().all(|(k, q)| {
                    let mut back = false;
                    c.edges(&c.insts[q.end as usize - 1], |to, _, _, _| back |= to as usize <= k && !(inner && to as usize == k));
                    !back
                }) as usize;
            }
        }
    }
    assert_eq!(once, 150, "half of those that begin with one number");
    for other in 0..3 {
        use form::run::ARGUMENT as A;
        let [c, _] = same(&pointer(other), &[&[0, A, A + 1], &[1, A, A + 1], &[A + 2, A, A + 1]]);
        let numbers = c.insts.iter().filter(|i| i.op == Op::Param && i.ty == Ty::I64).count();
        assert_eq!(numbers, [1, 1, 2][other], "{}", write(&c));
    }
}
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn the_way_in_asks() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    all();
    more();
}
#[cfg(feature = "plant")]
#[test]
fn planted_mistakes_are_found() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for p in [161, 170] {
        opt::tidy::PLANT.store(p, std::sync::atomic::Ordering::Relaxed);
        let found = std::panic::catch_unwind(all).is_err();
        opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(found, "plant {p}");
    }
    for p in [172, 173] {
        opt::tidy::PLANT.store(p, std::sync::atomic::Ordering::Relaxed);
        let found = std::panic::catch_unwind(more).is_err();
        opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(found, "plant {p}");
    }
}
