//! Two shifts that are a rotation, against the interpreter.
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
/// `fn(x, y)`: a sum of joined shifts, most of them by amounts that make a rotation, and nearly so.
fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let ty = [Ty::I8, Ty::I16, Ty::I32, Ty::I64][r.next(4)];
    let bits = ty.bytes() as usize * 8;
    let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(ty); 2], &[arg(ty)]);
    b.begin(false, false);
    let mut put = |op: Op, a: Ref, x: Ref, c: u32| b.push(Inst { op, ty: if op == Op::Return { Ty::None } else { ty }, aux: 0, a, b: x, c }, 1);
    let x = [0, 1].map(|k| put(Op::Param, NONE, NONE, k));
    let mut sum = x[0];
    for _ in 0..3 {
        let by = 1 + r.next(bits - 1);
        let other = if r.next(4) == 0 { 1 + r.next(bits - 1) } else { bits - by };
        let p = x[r.next(2)];
        let q = if r.next(5) == 0 { x[r.next(2)] } else { p };
        let right = if r.next(6) == 0 { Op::AShr } else { Op::LShr };
        let mut two = [put(Op::Shl, p, Ref::int(by as i64).unwrap(), 0), put(right, q, Ref::int(other as i64).unwrap(), 0)];
        if r.next(2) == 0 {
            two.reverse();
        }
        let v = put([Op::Or, Op::Add, Op::Xor][r.next(3)], two[0], two[1], 0);
        let w = put(Op::Mul, sum, Ref::int(3).unwrap(), 0);
        sum = put(Op::Add, w, v, 0);
    }
    let l = b.add_list(&[sum.0]);
    b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: NONE, b: NONE, c: l }, 1);
    b.end();
    b
}
fn observe(b: &Body, args: [u64; 2]) -> Result<End, String> {
    run_in(b, &args, &mut Memory::default(), &mut Nobody, &mut 100_000)
}
fn all() -> u32 {
    let mut found = 0;
    let mut o = opt::Opt::default();
    for s in 0..20_000u64 {
        let mut r = Rng(s * 0x9e37_79b9 + 13);
        let b = body(&mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let mut c = b.clone();
        o.run(&mut c);
        verify_final(&c).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
        found += c.insts.iter().filter(|i| i.op == Op::RotL).count() as u32;
        let m = u64::MAX >> (64 - b.sig_args(&b.sigs[0])[0].ty.bytes() * 8);
        for a in [[1, 0], [0x8000_0000_8000_8081 & m, 3], [0x0123_4567_89ab_cdef & m, 0xfedc_ba98_7654_3210 & m], [m, m >> 1]] {
            let want = observe(&b, a).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
            let have = observe(&c, a).unwrap_or_else(|e| panic!("seed {s}, {a:?}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
            assert_eq!(have, want, "seed {s}, {a:?}\n{}\n=====\n{}", write(&b), write(&c));
        }
    }
    println!("{found} rotations in 20000 bodies");
    found
}

static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn rotations_are_right() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    assert!(all() > 20_000);
}
#[cfg(feature = "plant")]
#[test]
fn planted_mistake_is_found() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    opt::tidy::PLANT.store(43, std::sync::atomic::Ordering::Relaxed);
    let found = std::panic::catch_unwind(all).is_err();
    opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
    assert!(found);
}
