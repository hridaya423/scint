//! Loops over an array that end at an address, a step from the array's start: written out, they must do the same. And a long run of
//! zeros is written from its start, not from a step on top of a step. `planted` needs `--features plant`.
use form::random::Rng;
use form::run::{ARGUMENT, End, run};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
fn int(v: i64) -> Ref {
    Ref::int(v).unwrap()
}
fn put(b: &mut Body, op: Op, ty: Ty, aux: u16, a: Ref, x: Ref, c: u32) -> Ref {
    b.push(Inst { op, ty, aux, a, b: x, c }, 1)
}
/// `fn(i64, p) -> i64`: from `p + from` in steps to `p + from + steps * by`, over the argument or a slot.
fn body(r: &mut Rng) -> (Body, u64) {
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
    b.slots.push(Slot { size: Const::Bits(256), align: Const::Bits(16) });
    b.begin(false, false);
    let x = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 0);
    let p = put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, 1);
    let s = put(&mut b, Op::SlotAddr, Ty::Ptr, 0, NONE, NONE, 0);
    put(&mut b, Op::Set, Ty::None, 0, s, int(5), int(256).0);
    let base = [p, s][r.next(2)];
    let (from, by, steps) = (8 * r.next(6) as u32, 8 * (1 + r.next(3)) as u32, 1 + r.next(8) as u32);
    let step = |b: &mut Body, a: Ref, n: u32, r: &mut Rng| if r.next(3) == 0 && n % 8 == 0 { put(b, Op::Offset, Ty::Ptr, 3, a, int(n as i64 / 8), 0) } else { put(b, Op::Offset, Ty::Ptr, 0, a, int(0), n) };
    let first = if from == 0 { base } else { step(&mut b, base, from, r) };
    let end = if r.next(2) == 0 { step(&mut b, first, steps * by, r) } else { step(&mut b, base, from + steps * by, r) };
    let l = b.add_list(&[1, 2, first.0, x.0]);
    put(&mut b, Op::Jump, Ty::None, 0, NONE, NONE, l);
    b.end();
    b.begin(false, false);
    let at = put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, 0);
    let sum = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 1);
    let y = put(&mut b, Op::Load, Ty::I64, 0, at, NONE, 0);
    let z = put(&mut b, Op::Mul, Ty::I64, 0, sum, int(1_000_003), 0);
    let z = put(&mut b, Op::Add, Ty::I64, 0, z, y, 0);
    put(&mut b, Op::Store, Ty::I64, 0, at, z, 0);
    let next = put(&mut b, Op::Offset, Ty::Ptr, 0, at, int(0), by);
    let (cond, out) = if r.next(2) == 0 { (Cond::Eq, true) } else { (Cond::Ne, false) };
    let c = put(&mut b, Op::Cmp, Ty::Ptr, cond as u16, next, end, 0);
    let (leave, again) = (vec![2, 1, z.0], vec![1, 2, next.0, z.0]);
    let l = b.add_list(&if out { [leave, again].concat() } else { [again, leave].concat() });
    put(&mut b, Op::Branch, Ty::None, 0, c, NONE, l);
    b.end();
    b.begin(false, false);
    let mut sum = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 0);
    for k in 0..32 {
        let y = put(&mut b, Op::Load, Ty::I64, 0, s, NONE, 8 * k);
        let z = put(&mut b, Op::Mul, Ty::I64, 0, sum, int(31), 0);
        sum = put(&mut b, Op::Add, Ty::I64, 0, z, y, 0);
    }
    let l = b.add_list(&[sum.0]);
    put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
    (b, steps as u64)
}
fn observe(b: &Body, x: u64) -> (Result<End, String>, Vec<u8>) {
    let mut m: Vec<u8> = (0..512u64).map(|k| (k * 37 + x) as u8).collect();
    let end = run(b, &[x, ARGUMENT], &mut m, &mut |_, _| Ok([0; 2]), 10_000);
    (end, m)
}
fn all() -> [u32; 2] {
    let (mut o, mut n) = (opt::Opt::default(), [0; 2]);
    for s in 0..20_000u64 {
        let (old, _) = body(&mut Rng(s * 0x9e37_79b9 + 3));
        verify_final(&old).unwrap_or_else(|e| panic!("seed {s}: the test itself: {e}\n{}", write(&old)));
        let mut b = old.clone();
        o.run(&mut b);
        verify_final(&b).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n{}", write(&old), write(&b)));
        n[0] += 1;
        n[1] += (b.blocks.len() == 1) as u32;
        for x in [0, 1, s << 20 | 77] {
            let (want, got) = (observe(&old, x), observe(&b, x));
            assert!(want.0.is_ok(), "seed {s}: the test itself: {:?}", want.0);
            assert!(want == got, "seed {s}, {x}: {:?} and not {:?}\n{}\n{}", got.0, want.0, write(&old), write(&b));
        }
    }
    n
}
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn same() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let [ran, straight] = all();
    println!("{straight} of {ran} loops written out");
    assert!(straight > ran * 9 / 10);
}
#[test]
fn zeros_start_from_the_start() {
    for from in [0, 16] {
        let mut b = Body::default();
        let arg = Arg { ty: Ty::Ptr, how: How::Plain, align: 0, size: 0, flags: 0 };
        b.add_sig(Conv::Rust, 0, &[arg], &[]);
        b.begin(false, false);
        let p = put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, 0);
        for k in 0..16 {
            put(&mut b, Op::Store, Ty::I64, 0, p, int(0), from + 8 * k);
        }
        let l = b.add_list(&[]);
        put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
        b.end();
        opt::wide::Wide::default().run(&mut b, &mut Body::default());
        verify_final(&b).unwrap();
        let count = |op| b.insts.iter().filter(|i| i.op == op).count();
        assert_eq!((count(Op::Set), count(Op::Store), count(Op::Offset)), (1, 0, (from > 0) as usize), "{}", write(&b));
    }
}
#[cfg(feature = "plant")]
#[test]
fn planted() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    opt::tidy::PLANT.store(169, std::sync::atomic::Ordering::Relaxed);
    let found = std::panic::catch_unwind(all).is_err();
    opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
    assert!(found);
}
