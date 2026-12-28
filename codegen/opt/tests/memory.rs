//! Integers read and written by bytes, in both orders and with other accesses in between.
use form::random::Rng;
use form::run::{Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
struct Nobody;
impl Around for Nobody {
    fn symbol(&mut self, _: u64) -> Result<u64, String> {
        Err("no symbols here".into())
    }
    fn call(&mut self, _: &mut Memory, _: Callee, _: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        Err("nobody is called".into())
    }
}
const INTS: [Ty; 4] = [Ty::I8, Ty::I16, Ty::I32, Ty::I64];

/// `fn(p: 64 bytes, q: 64 bytes, x: i64) -> i64`. Now and then `q` is `p` moved a little.
fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(Ty::Ptr), arg(Ty::Ptr), arg(Ty::I64)], &[arg(Ty::I64)]);
    b.begin(false, false);
    let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 0);
    let int = |v: usize| Ref::int(v as i64).unwrap();
    let p = [put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, 0), put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, 1)];
    let x = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 2);
    let mut values = vec![x];
    let mut sum = x;
    for _ in 0..2 + r.next(5) {
        if r.next(4) == 0 {
            // One of two elements that were just compared goes somewhere else.
            let ty = INTS[r.next(4)];
            let at = [0; 2].map(|_| (p[r.next(2)], r.next(6) * 8));
            let l = at.map(|(p, c)| put(&mut b, Op::Load, ty, 0, p, NONE, c as u32));
            let c = put(&mut b, Op::Cmp, ty, r.next(10) as u16, l[0], l[1], 0);
            let q = at.map(|(p, c)| if c == 0 { p } else { put(&mut b, Op::Offset, Ty::Ptr, 0, p, int(0), c as u32) });
            if r.next(4) == 0 {
                put(&mut b, Op::Store, Ty::I8, 0, p[r.next(2)], int(77), r.next(48) as u32);
            }
            let q = put(&mut b, Op::Select, Ty::Ptr, 0, c, q[0], q[r.next(4).min(1)].0);
            if r.next(2) == 0 {
                put(&mut b, Op::Copy, Ty::None, Mem::OVERLAP, p[r.next(2)], q, int(ty.bytes() as i64 as usize).0);
            } else {
                let x = put(&mut b, Op::Load, ty, 0, q, NONE, 0);
                let x = if ty == Ty::I64 { x } else { put(&mut b, Op::ZExt, Ty::I64, 0, x, NONE, ty as u32) };
                values.push(x);
                // Pieces with and without bits in common.
                let m = put(&mut b, Op::And, Ty::I64, 0, x, int([1, 6, 0x33, 0x55, 0xf0][r.next(5)]), 0);
                let s = put(&mut b, Op::Shl, Ty::I64, 0, m, int(r.next(4)), 0);
                let n = put(&mut b, Op::And, Ty::I64, 0, sum, int([1, 2, 7, 0x33, 0xaa][r.next(5)]), 0);
                let o = put(&mut b, Op::Or, Ty::I64, 0, s, n, 0);
                let o = put(&mut b, Op::And, Ty::I64, 0, o, int([0xfe, 0xff, 3, 0x100][r.next(4)]), 0);
                let m = put(&mut b, Op::Mul, Ty::I64, 0, sum, int(1_000_003), 0);
                sum = put(&mut b, Op::Add, Ty::I64, 0, m, o, 0);
            }
            continue;
        }
        let (at, p) = (r.next(5) * 8 + if r.next(4) == 0 { r.next(8) } else { 0 }, p[r.next(2)]);
        let t = 1 + r.next(3);
        let (ty, n) = (INTS[t], INTS[t].bytes() as usize);
        let piece = if n > 2 && r.next(4) == 0 { 2 } else { 1 };
        let turned = piece == 1 && r.next(2) == 0;
        let odd = r.next(5) == 0;
        let (reads, late) = (r.next(5) > 1, r.next(2) == 0);
        let v = values[values.len() - 1 - r.next(values.len().min(3))];
        let mut parts = vec![];
        for k in 0..n / piece {
            let wrong = if odd && r.next(4) == 0 { r.next(3) } else { 0 };
            let bits = Ref::int(8 * piece as i64 * if turned { n / piece - 1 - k } else { k } as i64).unwrap();
            let c = (at + k * piece + wrong) as u32;
            if reads {
                let l = put(&mut b, Op::Load, INTS[piece - 1], 0, p, NONE, c);
                parts.push((l, bits));
            } else {
                let s = put(&mut b, Op::LShr, Ty::I64, 0, v, if wrong > 1 { int(8 * wrong) } else { bits }, 0);
                let s = put(&mut b, Op::Trunc, INTS[piece - 1], 0, s, NONE, Ty::I64 as u32);
                put(&mut b, Op::Store, INTS[piece - 1], 0, p, s, c);
            }
            if r.next(16) == 0 {
                if r.next(2) == 0 {
                    put(&mut b, Op::Store, Ty::I16, 0, p, int(r.next(9)), (at + r.next(8)) as u32);
                } else {
                    let l = put(&mut b, Op::Load, Ty::I64, 0, p, NONE, at as u32);
                    sum = put(&mut b, Op::Xor, Ty::I64, 0, sum, l, 0);
                }
            }
        }
        if late && reads {
            put(&mut b, Op::Store, Ty::I32, 0, p, int(r.next(99)), at as u32);
        }
        if !parts.is_empty() {
            let mut all = None;
            for (l, bits) in parts {
                let l = put(&mut b, Op::ZExt, ty, 0, l, NONE, INTS[piece - 1] as u32);
                let l = put(&mut b, Op::Shl, ty, 0, l, bits, 0);
                all = Some(all.map_or(l, |a| put(&mut b, Op::Or, ty, 0, a, l, 0)));
            }
            let mut v = all.unwrap();
            if r.next(3) == 0 {
                v = put(&mut b, Op::Swap, ty, 0, v, NONE, 0);
            }
            if ty != Ty::I64 {
                v = put(&mut b, Op::ZExt, Ty::I64, 0, v, NONE, ty as u32);
            }
            let m = put(&mut b, Op::Mul, Ty::I64, 0, sum, int(1_000_003), 0);
            sum = put(&mut b, Op::Add, Ty::I64, 0, m, v, 0);
            values.push(if r.next(2) == 0 { sum } else { v });
        }
    }
    let l = b.add_list(&[sum.0]);
    put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
    b
}
/// Swaps, and loads and stores before and after.
fn all(from: u64, n: u64) -> [usize; 4] {
    let (mut o, mut seen) = (opt::Opt::default(), [0; 4]);
    for s in from..from + n {
        let mut r = Rng(s * 0x9e37_79b9 + 11);
        r.next(2);
        let b = body(&mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let mut now = b.clone();
        o.run(&mut now);
        seen[3] += opt::fold::sums(&mut now);
        verify_final(&now).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}", write(&now)));
        let count = |b: &Body, f: &dyn Fn(Op) -> bool| b.insts.iter().filter(|i| f(i.op)).count();
        seen[0] += count(&now, &|o| o == Op::Swap);
        seen[1] += count(&b, &|o| matches!(o, Op::Load | Op::Store));
        seen[2] += count(&now, &|o| matches!(o, Op::Load | Op::Store));
        let memory: Vec<_> = (0..128).map(|_| Some(r.next(256) as u8)).collect();
        let near = r.next(3) == 0;
        let see = |b: &Body| -> Result<(End, _), String> {
            let mut m = Memory::default();
            let p = m.add(memory.clone());
            let q = p + if near { 1 + s % 9 } else { 64 };
            let end = run_in(b, &[p, q, s.wrapping_mul(0x9e37_79b9_7f4a_7c15)], &mut m, &mut Nobody, &mut 10_000)?;
            Ok((end, m.piece(p)?.clone()))
        };
        let (before, after) = (see(&b), see(&now));
        assert!(before.is_ok(), "{before:?}");
        assert!(before == after, "seed {s}: {before:?}\nnow {after:?}\n{}\n=====\n{}", write(&b), write(&now));
    }
    seen
}

#[test]
fn bytes_in_memory_are_the_same() {
    let n = std::env::var("COUNT").map_or(200_000, |c| c.parse().unwrap());
    let seen = all(1, n);
    println!("{} swaps, {} to {} accesses, {} sums", seen[0], seen[1], seen[2], seen[3]);
    assert!(seen[2] * 3 < seen[1] * 2, "{seen:?}");
    #[cfg(feature = "plant")]
    {
        std::panic::set_hook(Box::new(|_| {}));
        let missed: Vec<u32> = [104, 105, 106, 107, 116, 117, 118].into_iter()
            .filter(|&k| {
                opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
                std::panic::catch_unwind(|| all(1, 100_000)).is_ok()
            })
            .collect();
        assert!(missed.is_empty(), "not found: {missed:?}");
    }
}
