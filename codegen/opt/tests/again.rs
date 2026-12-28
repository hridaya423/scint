//! Memory that is written in pieces, read back and written again: with only its last content written, everybody must read the same.
//! `planted` needs `--features plant`.
use form::random::Rng;
use form::run::{ARGUMENT, End, run};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
const INTS: [Ty; 4] = [Ty::I8, Ty::I16, Ty::I32, Ty::I64];

/// `fn(i64, p, q) -> i64`, where `p` and `q` may overlap, and a slot of its own. The calls see all of the memory.
fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[Ty::I64, Ty::Ptr, Ty::Ptr].map(arg), &[arg(Ty::I64)]);
    let see = b.add_sig(Conv::Rust, NO_UNWIND, &[arg(Ty::I64)], &[]);
    b.slots.push(Slot { size: Const::Bits(48), align: Const::Bits(16) });
    b.begin(false, false);
    let put = |b: &mut Body, op, ty, aux, a, x, c| b.push(Inst { op, ty, aux, a, b: x, c }, 1);
    let first = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 0);
    let mut at: Vec<Ref> = (1..3).map(|k| put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, k)).collect();
    at.push(put(&mut b, Op::SlotAddr, Ty::Ptr, 0, NONE, NONE, 0));
    put(&mut b, Op::Set, Ty::None, 0, at[2], Ref::int(7).unwrap(), Ref::int(48).unwrap().0);
    let mut all = vec![(first, Ty::I64)];
    let mut sum = first;
    let add = |b: &mut Body, sum: &mut Ref, x: Ref, t: Ty| {
        let x = match t {
            Ty::I64 => x,
            Ty::V128 => {
                let (l, h) = (put(b, Op::Half, Ty::I64, 0, x, NONE, 0), put(b, Op::Half, Ty::I64, 1, x, NONE, 0));
                put(b, Op::Sub, Ty::I64, 0, l, h, 0)
            }
            _ => put(b, Op::ZExt, Ty::I64, 0, x, NONE, t as u32),
        };
        let m = put(b, Op::Mul, Ty::I64, 0, *sum, Ref::int(1_000_003).unwrap(), 0);
        *sum = put(b, Op::Add, Ty::I64, 0, m, x, 0);
    };
    for _ in 0..1 + r.next(3) {
        let p = at[r.next(3)];
        let c = r.next(12) as u32;
        let n = [2, 4, 8, 16][r.next(4)] as u32;
        // First as a whole, then turned in place, as `reverse` of an array does it.
        for k in 0..n.div_ceil(8) {
            let t = INTS[n.min(8).ilog2() as usize];
            let x = put(&mut b, Op::Load, t, 0, at[r.next(3)], NONE, r.next(20) as u32);
            put(&mut b, Op::Store, t, 0, p, x, c + 8 * k);
            all.push((x, t));
        }
        let (whole, odd) = (r.next(3) > 0, r.next(4) == 0);
        for k in 0..n / 2 {
            if odd && r.next(6) == 0 {
                match r.next(8) {
                    0 => {
                        let l = b.add_list(&[sum.0]);
                        let f = b.sym(Sym::Global(1));
                        put(&mut b, Op::Call, Ty::None, 0, f, see, l);
                    }
                    1 => {
                        let t = INTS[r.next(4)];
                        let x = put(&mut b, Op::Load, t, 0, at[r.next(3)], NONE, r.next(24) as u32);
                        add(&mut b, &mut sum, x, t);
                    }
                    2 => {
                        let (x, t) = all[r.next(all.len())];
                        put(&mut b, Op::Store, t, 0, at[r.next(3)], x, r.next(24) as u32);
                    }
                    3 => {
                        let n = Ref::int(1 + r.next(5) as i64).unwrap().0;
                        put(&mut b, Op::Set, Ty::None, 0, p, Ref::int(r.next(99) as i64).unwrap(), n);
                    }
                    4 => {
                        // Slot and arguments never overlap, so neither do these.
                        let (to, from) = if p == at[2] { (at[0], p) } else { (at[2], p) };
                        let x = put(&mut b, Op::Offset, Ty::Ptr, 0, from, NONE, c);
                        b.insts.last_mut().unwrap().b = Ref::int(0).unwrap();
                        put(&mut b, Op::Copy, Ty::None, 0, to, x, Ref::int(8).unwrap().0);
                        put(&mut b, Op::Store, Ty::I8, 0, p, Ref::int(9).unwrap(), c + r.next(8) as u32);
                    }
                    5 => {
                        let x = put(&mut b, Op::Load, Ty::V128, 0, at[r.next(3)], NONE, r.next(16) as u32);
                        put(&mut b, Op::Store, Ty::V128, 0, p, x, c);
                    }
                    6 => {
                        let x = b.int(r.next(1 << 16) as i64 * 0x1_0001);
                        put(&mut b, Op::Store, INTS[r.next(4)], 0, p, x, c + r.next(8) as u32);
                    }
                    _ => {
                        let x = put(&mut b, Op::Load, Ty::I8, 0, p, NONE, c + k);
                        let x = put(&mut b, Op::Add, Ty::I8, 0, x, Ref::int(3).unwrap(), 0);
                        put(&mut b, Op::Store, Ty::I8, 0, p, x, c + k);
                    }
                }
            }
            if !whole && r.next(4) == 0 {
                continue;
            }
            let x = put(&mut b, Op::Load, Ty::I8, 0, p, NONE, c + k);
            let y = put(&mut b, Op::Load, Ty::I8, 0, p, NONE, c + n - 1 - k);
            put(&mut b, Op::Store, Ty::I8, 0, p, y, c + k);
            put(&mut b, Op::Store, Ty::I8, 0, p, x, c + n - 1 - k);
        }
        let t = [Ty::V128, Ty::I64, Ty::I32][r.next(3)];
        let x = put(&mut b, Op::Load, t, 0, at[r.next(3)], NONE, r.next(20) as u32);
        add(&mut b, &mut sum, x, t);
        // The pass begins only where bytes are moved at all.
        let z = put(&mut b, Op::LShr, Ty::I64, 0, sum, Ref::int(8).unwrap(), 0);
        add(&mut b, &mut sum, z, Ty::I64);
    }
    for k in 0..6 {
        let x = put(&mut b, Op::Load, Ty::I64, 0, at[2], NONE, 8 * k);
        add(&mut b, &mut sum, x, Ty::I64);
    }
    let l = b.add_list(&[sum.0]);
    put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
    b
}
fn observe(b: &Body, args: &[u64]) -> (Result<End, String>, Vec<u8>, Vec<u64>) {
    let mut m: Vec<u8> = (0..96u64).map(|k| (k * 37 + args[0]) as u8).collect();
    let mut calls = vec![];
    let end = run(b, args, &mut m, &mut |_, a| { calls.push(a[0]); Ok([0; 2]) }, 10_000);
    (end, m, calls)
}
fn all(count: u64) -> [usize; 5] {
    let (mut o, mut bytes) = (opt::Opt::default(), opt::bytes::Bytes::default());
    let stores = |b: &Body| b.insts.iter().filter(|i| i.op == Op::Store).count();
    let mut n = [0; 5];
    for s in 0..count {
        let old = body(&mut Rng(s * 0x9e37_79b9 + 11));
        verify_final(&old).unwrap_or_else(|e| panic!("seed {s}: the test itself: {e}\n{}", write(&old)));
        let mut out = Body::default();
        // As it comes, and as the walk leaves it.
        for walked in [false, true] {
            let mut b = old.clone();
            if walked {
                o.walk.run(&mut b, &mut out);
            }
            let before = stores(&b);
            if bytes.run(&mut b, &mut out) == 0 {
                continue;
            }
            verify_final(&b).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n{}", write(&old), write(&b)));
            n[0] += 1;
            n[1] += before;
            n[2] += stores(&b);
            n[3] += b.insts.iter().filter(|i| i.op == Op::Store && i.ty == Ty::V128).count();
            for x in 0..4u64 {
                // `q` stands before, on, behind and far from `p`.
                let args = [s.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(x as u32), ARGUMENT + 8, ARGUMENT + [0, 8, 11, 48][x as usize]];
                let (want, got) = (observe(&old, &args), observe(&b, &args));
                assert!(want.0.is_ok(), "seed {s}: the test itself: {:?}\n{}", want.0, write(&old));
                assert!(want == got, "seed {s}, {x}: {got:?} and not {want:?}\n{}\n{}", write(&old), write(&b));
                n[4] += 1;
            }
        }
    }
    n
}
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn same() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let n = std::env::var("COUNT").map_or(50_000, |c| c.parse().unwrap());
    let [made, before, after, wide, ran] = all(n);
    println!("{made} of {} bodies changed, {before} to {after} stores, {wide} of 16 bytes, {ran} runs", 2 * n);
    assert!(made as u64 > n && after < before * 3 / 4 && wide > made / 20, "{made} {before} {after} {wide}");
}
#[cfg(feature = "plant")]
#[test]
fn planted() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    std::panic::set_hook(Box::new(|_| {}));
    let mut missed = vec![];
    for k in 164..=168 {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        if std::panic::catch_unwind(|| all(50_000)).is_ok() {
            missed.push(k);
        }
    }
    opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
    drop(std::panic::take_hook());
    assert!(missed.is_empty(), "not found: {missed:?}");
}
