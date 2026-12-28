//! Loops with a counter and a pointer that goes along with it, or nearly; and the number of elements between two pointers.
use form::random::Rng;
use form::run::{Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;
use opt::real::{AHEAD, INSIDE};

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
fn put(b: &mut Body, op: Op, ty: Ty, aux: u16, x: Ref, y: Ref, c: u32) -> Ref {
    b.push(Inst { op, ty, aux, a: x, b: y, c }, 0)
}
fn int(v: i64) -> Ref {
    Ref::int(v).unwrap()
}
fn mix(b: &mut Body, sum: Ref, x: Ref) -> Ref {
    let m = put(b, Op::Mul, Ty::I64, 0, sum, int(1_000_003), 0);
    put(b, Op::Add, Ty::I64, 0, m, x, 0)
}

/// `fn(p: 256 bytes, n: 0 to 7, wild: i64, n - 1) -> i64`
fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(Ty::Ptr), arg(Ty::I64), arg(Ty::I64), arg(Ty::I64)], &[arg(Ty::I64)]);
    b.begin(false, false);
    let p = put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, 0);
    let n = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 1);
    let wild = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 2);
    let less = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 3);
    let mut sum = n;
    for _ in 0..r.next(3) {
        // How many elements lie between two pointers: the promise holds for `n`, and for `wild` nobody gives it.
        let (tame, size) = (r.next(2) == 0, [1i64, 2, 4, 8, 16, 24][r.next(6)]);
        let mut x = if tame { n } else { wild };
        let back = tame && size <= 8 && r.next(4) == 0;
        let log = size.trailing_zeros() as u16;
        let mut from = p;
        if back {
            // One element back and then one more: the way is `n - 1` elements from `p`, and nobody promises that this is not negative.
            from = put(&mut b, Op::Offset, Ty::Ptr, 0, p, int(0), -size as i32 as u32);
            x = put(&mut b, Op::Add, Ty::I64, 0, less, int(1), 0);
        }
        let mut index = x;
        if size > 8 {
            index = put(&mut b, Op::Mul, Ty::I64, 0, x, int(size), 0);
        }
        let e = put(&mut b, Op::Offset, Ty::Ptr, if size > 8 { 0 } else { log }, from, index, 0);
        if tame {
            if size > 8 {
                b.know(index.0, Fact { flags: AHEAD, ..Fact::default() });
            }
            b.know(e.0, Fact { flags: AHEAD | INSIDE, ..Fact::default() });
        }
        if r.next(2) == 0 {
            let c = put(&mut b, Op::Cmp, Ty::Ptr, r.next(2) as u16, e, p, 0);
            let c = put(&mut b, Op::ZExt, Ty::I64, 0, c, NONE, Ty::I8 as u32);
            sum = mix(&mut b, sum, c);
        } else {
            let (x, y) = (put(&mut b, Op::Bits, Ty::I64, 0, e, NONE, Ty::Ptr as u32), put(&mut b, Op::Bits, Ty::I64, 0, p, NONE, Ty::Ptr as u32));
            let d = put(&mut b, Op::Sub, Ty::I64, 0, x, y, 0);
            let wrong = r.next(5) == 0;
            let d = if size == 24 || r.next(2) == 0 { put(&mut b, Op::UDiv, Ty::I64, 0, d, int(if wrong { size * 2 } else { size }), 0) } else { put(&mut b, Op::LShr, Ty::I64, 0, d, int(log as i64 + wrong as i64), 0) };
            sum = mix(&mut b, sum, d);
        }
    }
    let log = r.next(4) as u16;
    let (start, first) = (r.next(3) as i64, r.next(3) as i64 * 4);
    let step = if r.next(4) == 0 { 2 } else { 1 };
    let q = if first == 0 { p } else { put(&mut b, Op::Offset, Ty::Ptr, 0, p, int(0), first as u32) };
    let end = put(&mut b, Op::And, Ty::I64, 0, wild, int(7), 0);
    let end = put(&mut b, Op::Add, Ty::I64, 0, end, int(1), 0);
    let end = put(&mut b, Op::Mul, Ty::I64, 0, end, int(step), 0);
    let end = put(&mut b, Op::Add, Ty::I64, 0, end, int(start), 0);
    let l = b.add_list(&[1, 3, sum.0, q.0, int(start).0]);
    put(&mut b, Op::Jump, Ty::None, 0, NONE, NONE, l);
    b.end();
    b.begin(false, false);
    let sum = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 0);
    let at = put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, 0);
    let i = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 0);
    let ty = [Ty::I8, Ty::I16, Ty::I32, Ty::I64][r.next(4)];
    let mut x = put(&mut b, Op::Load, ty, 0, at, NONE, r.next(3) as u32);
    if ty != Ty::I64 {
        x = put(&mut b, Op::ZExt, Ty::I64, 0, x, NONE, ty as u32);
    }
    let mut new = mix(&mut b, sum, x);
    if r.next(3) == 0 {
        new = mix(&mut b, new, i);
    }
    let next = put(&mut b, Op::Add, Ty::I64, 0, i, int(step), 0);
    let by = (step << log) + if r.next(4) == 0 { 1 } else { 0 };
    let to = match r.next(3) {
        0 if q == p => put(&mut b, Op::Offset, Ty::Ptr, log, p, i, (by - if r.next(4) == 0 { 0 } else { start << log }) as u32),
        1 => put(&mut b, Op::Offset, Ty::Ptr, 0, at, int(by), 0),
        _ => put(&mut b, Op::Offset, Ty::Ptr, 0, at, int(0), by as u32),
    };
    if r.next(2) == 0 {
        b.know(to.0, Fact { flags: INSIDE, ..Fact::default() });
    }
    let c = put(&mut b, Op::Cmp, Ty::I64, Cond::Ne as u16, next, end, 0);
    let l = b.add_list(&[1, 3, new.0, to.0, next.0, 2, 2, new.0, to.0]);
    put(&mut b, Op::Branch, Ty::None, 0, c, NONE, l);
    b.end();
    b.begin(false, false);
    let sum = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 0);
    let at = put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, 0);
    let (x, y) = (put(&mut b, Op::Bits, Ty::I64, 0, at, NONE, Ty::Ptr as u32), put(&mut b, Op::Bits, Ty::I64, 0, p, NONE, Ty::Ptr as u32));
    let d = put(&mut b, Op::Sub, Ty::I64, 0, x, y, 0);
    let sum = mix(&mut b, sum, d);
    let l = b.add_list(&[sum.0]);
    put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
    if !b.fact_of.is_empty() {
        b.fact_of.resize(b.insts.len(), 0);
    }
    b
}
/// Pointers that loops carry, before and after.
fn all(from: u64, n: u64) -> [usize; 2] {
    let (mut o, mut seen) = (opt::Opt::default(), [0; 2]);
    for s in from..from + n {
        let mut r = Rng(s * 0x9e37_79b9 + 7);
        r.next(2);
        let b = body(&mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let mut now = b.clone();
        o.run(&mut now);
        verify_final(&now).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}", write(&now)));
        let count = |b: &Body| b.blocks[1..].iter().map(|q| b.insts[q.start as usize..][..q.params as usize].iter().filter(|i| i.ty == Ty::Ptr).count()).sum::<usize>();
        seen[0] += count(&b);
        seen[1] += count(&now);
        let memory: Vec<_> = (0..256).map(|_| Some(r.next(256) as u8)).collect();
        for n in [0, 1 + r.next(7) as u64] {
            let wild = [1 << 61, 1 << 63, u64::MAX, 5, 1 << 60, 3 << 62][r.next(6)];
            let see = |b: &Body| -> Result<End, String> {
                let mut m = Memory::default();
                let p = m.add(memory.clone());
                run_in(b, &[p, n, wild, n.wrapping_sub(1)], &mut m, &mut Nobody, &mut 10_000)
            };
            let (before, after) = (see(&b), see(&now));
            assert!(before.is_ok(), "seed {s}: {before:?}\n{}", write(&b));
            assert!(before == after, "seed {s}: {before:?}\nnow {after:?}\n{}\n=====\n{}", write(&b), write(&now));
        }
    }
    seen
}

#[test]
fn a_pointer_beside_its_counter() {
    let n = std::env::var("COUNT").map_or(100_000, |c| c.parse().unwrap());
    let seen = all(1, n);
    println!("{} pointers in loops, {} left", seen[0], seen[1]);
    assert!(seen[1] * 2 < seen[0], "{seen:?}");
    #[cfg(feature = "plant")]
    {
        std::panic::set_hook(Box::new(|_| {}));
        let missed: Vec<u32> = (120..=124)
            .filter(|&k| {
                opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
                std::panic::catch_unwind(|| all(1, 100_000)).is_ok()
            })
            .collect();
        drop(std::panic::take_hook());
        assert!(missed.is_empty(), "not found: {missed:?}");
    }
}
