//! Integers put together and taken apart by bytes: made from their sources they must be the same.
use form::random::Rng;
use form::run::{Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
struct Alone;
impl Around for Alone {
    fn symbol(&mut self, _: u64) -> Result<u64, String> {
        Err("no symbols".into())
    }
    fn call(&mut self, _: &mut Memory, _: Callee, _: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        Err("no calls".into())
    }
}
const INTS: [Ty; 4] = [Ty::I8, Ty::I16, Ty::I32, Ty::I64];
fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &INTS.map(arg), &[arg(Ty::I64)]);
    b.begin(false, false);
    let put = |b: &mut Body, op, ty, aux, a, x, c| b.push(Inst { op, ty, aux, a, b: x, c }, 1);
    let mut all: Vec<(Ref, Ty)> = INTS.iter().enumerate().map(|(k, &t)| (put(&mut b, Op::Param, t, 0, NONE, NONE, k as u32), t)).collect();
    for _ in 0..4 + r.next(24) {
        let near = all.len().min(6);
        let (x, t) = if r.next(3) == 0 { all[r.next(all.len())] } else { all[all.len() - 1 - r.next(near)] };
        let bits = 8 * t.bytes() as usize;
        let same: Vec<Ref> = all.iter().filter(|y| y.1 == t).map(|y| y.0).collect();
        let y = same[same.len() - 1 - r.next(same.len().min(3))];
        let by = Ref::int(if r.next(8) == 0 { r.next(bits) } else { 8 * r.next(bits / 8) } as i64).unwrap();
        let mask = (0..8).fold(0u64, |m, _| m << 8 | [0, 0, 0xff, 0xff, 0xff, 0x0f][r.next(6)]) as i64;
        let mask = b.int(mask << (64 - bits) >> (64 - bits));
        let to = INTS[r.next(4)];
        let new = match r.next(12) {
            0 | 1 => (put(&mut b, Op::Or, t, 0, x, y, 0), t),
            2 => (put(&mut b, [Op::And, Op::Xor, Op::Add, Op::Sub][r.next(4)], t, 0, x, y, 0), t),
            3 | 4 => (put(&mut b, Op::And, t, 0, x, mask, 0), t),
            5 => (put(&mut b, [Op::Or, Op::Xor, Op::Add][r.next(3)], t, 0, x, mask, 0), t),
            6 => (put(&mut b, Op::Shl, t, 0, x, by, 0), t),
            7 | 8 => (put(&mut b, Op::LShr, t, 0, x, by, 0), t),
            9 => (put(&mut b, [Op::RotL, Op::RotR][r.next(2)], t, 0, x, by, 0), t),
            _ if to.bytes() < t.bytes() => (put(&mut b, Op::Trunc, to, 0, x, NONE, t as u32), to),
            _ if to.bytes() > t.bytes() => (put(&mut b, Op::ZExt, to, 0, x, NONE, t as u32), to),
            _ => continue,
        };
        all.push(new);
    }
    let mut sum = Ref::int(1).unwrap();
    for _ in 0..1 + r.next(4) {
        let (x, t) = all[all.len() - 1 - r.next(all.len().min(5))];
        let x = if t == Ty::I64 { x } else { put(&mut b, Op::ZExt, Ty::I64, 0, x, NONE, t as u32) };
        let m = put(&mut b, Op::Mul, Ty::I64, 0, sum, Ref::int(1_000_003).unwrap(), 0);
        sum = put(&mut b, Op::Add, Ty::I64, 0, m, x, 0);
    }
    let l = b.add_list(&[sum.0]);
    put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
    b
}
fn observe(b: &Body, args: &[u64]) -> Result<End, String> {
    run_in(b, args, &mut Memory::default(), &mut Alone, &mut 10_000)
}
fn clean(b: &Body) -> Body {
    let mut out = Body::default();
    b.copy_into(&mut out, &mut vec![], &mut vec![], |_, i| i);
    out
}
fn all(count: u64) -> [usize; 3] {
    let (mut made, mut before, mut after, mut bytes) = (0, 0, 0, opt::bytes::Bytes::default());
    for s in 0..count {
        let mut r = Rng(s * 0x9e37_79b9 + 7);
        r.next(2);
        r.next(2);
        let old = clean(&body(&mut r));
        verify_final(&old).unwrap_or_else(|e| panic!("seed {s}: the test itself: {e}\n{}", write(&old)));
        let (mut b, mut out) = (old.clone(), Body::default());
        let n = bytes.run(&mut b, &mut out);
        if n == 0 {
            continue;
        }
        made += n;
        let b = clean(&b);
        verify_final(&b).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n{}", write(&old), write(&b)));
        before += old.insts.len();
        after += b.insts.len();
        for _ in 0..8 {
            let x = r.next(usize::MAX) as u64;
            let args = [x & 0xff, x >> 8 & 0xffff, x >> 24 & 0xffff_ffff, x.wrapping_mul(0x9e37_79b9_7f4a_7c15)];
            let (want, got) = (observe(&old, &args), observe(&b, &args));
            if want != got {
                panic!("seed {s}, {args:?}: {got:?} and not {want:?}\n{}\n{}", write(&old), write(&b));
            }
        }
    }
    [made, before, after]
}
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn same() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let n = std::env::var("COUNT").map_or(100_000, |c| c.parse().unwrap());
    let [made, before, after] = all(n);
    println!("{made} values in {n} bodies, {before} to {after} instructions");
    assert!(made as u64 > n / 10 && after < before);
}
#[cfg(feature = "plant")]
#[test]
fn planted() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    std::panic::set_hook(Box::new(|_| {}));
    let mut missed = vec![];
    for k in 60..=62 {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        if std::panic::catch_unwind(|| all(100_000)).is_ok() {
            missed.push(k);
        }
    }
    opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
    assert!(missed.is_empty(), "not found: {missed:?}");
}
