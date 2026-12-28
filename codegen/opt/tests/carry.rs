//! Sums and differences of numbers of several words, written with comparisons, against the interpreter.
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
fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let ty = [Ty::I64, Ty::I32][r.next(2)];
    let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(ty); 4], &[arg(ty)]);
    b.begin(false, false);
    let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 0);
    let mut v: Vec<Ref> = (0..4).map(|k| put(&mut b, Op::Param, ty, 0, NONE, NONE, k)).collect();
    b.know(v[0].0, Fact::default());
    for _ in 0..1 + r.next(5) {
        let any = |r: &mut Rng, v: &[Ref]| if r.next(6) == 0 { Ref::int(r.next(3) as i64).unwrap() } else { v[v.len() - 1 - r.next(v.len().min(5))] };
        let (x, y, mut w) = (any(r, &v), any(r, &v), any(r, &v));
        let op = [Op::Add, Op::Sub][r.next(2)];
        let early = op == Op::Sub && r.next(2) == 0;
        let less = |b: &mut Body, r: &mut Rng, p: Ref, q: Ref| {
            let c = if r.next(8) == 0 { Cond::ALL[r.next(10)] } else { Cond::ULt };
            if r.next(3) == 0 && c == Cond::ULt { put(b, Op::Cmp, ty, Cond::UGt as u16, q, p, 0) } else { put(b, Op::Cmp, ty, c as u16, p, q, 0) }
        };
        let mut c = if early { less(&mut b, r, x, y) } else { NONE };
        let s = put(&mut b, op, ty, 0, x, y, 0);
        if r.next(4) == 0 {
            let z = put(&mut b, Op::Xor, ty, 0, w, s, 0);
            v.push(z);
            if r.next(2) == 0 {
                w = z;
            }
        }
        if !early {
            c = if op == Op::Sub { less(&mut b, r, x, y) } else { let q = [x, y, w][[0, 1, 0, 1, 0, 1, 2][r.next(7)]]; less(&mut b, r, s, q) };
        }
        let z = put(&mut b, Op::ZExt, ty, 0, c, NONE, Ty::I8 as u32);
        let t = if r.next(8) == 0 { w = s; op } else { op };
        let t = if r.next(3) == 0 { put(&mut b, t, ty, 0, z, w, 0) } else { put(&mut b, t, ty, 0, w, z, 0) };
        v.extend([s, t]);
        if r.next(6) == 0 {
            v.push(z);
        }
    }
    let mut sum = Ref::int(1).unwrap();
    for x in v {
        let m = put(&mut b, Op::Mul, ty, 0, sum, Ref::int(31).unwrap(), 0);
        sum = put(&mut b, Op::Xor, ty, 0, m, x, 0);
    }
    let l = b.add_list(&[sum.0]);
    put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
    b.fact_of.resize(b.insts.len(), 0);
    b
}
fn all() -> usize {
    let mut out = Body::default();
    let mut n = 0;
    for s in 0..60_000u64 {
        let mut r = Rng(s * 0x9e37_79b9 + 13);
        let b = body(&mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let mut c = b.clone();
        if !opt::carry::carries(&mut c, &mut out) {
            continue;
        }
        verify_final(&c).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
        n += c.insts.iter().filter(|i| matches!(i.op, Op::AddC | Op::SubB)).count();
        for _ in 0..8 {
            let a: [u64; 4] = std::array::from_fn(|_| [0, 1, u64::MAX, u64::MAX - 1, 1 << 63, 1 << 31, 0xffff_ffff, r.next(9) as u64][r.next(8)] & if b.insts[0].ty == Ty::I32 { 0xffff_ffff } else { u64::MAX });
            let see = |b: &Body| -> End { run_in(b, &a, &mut Memory::default(), &mut Nobody, &mut 1000).unwrap() };
            assert_eq!(see(&c), see(&b), "seed {s}, {a:x?}\n{}\n=====\n{}", write(&b), write(&c));
        }
    }
    println!("{n} carries");
    n
}

static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn same() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    assert!(all() > 30_000);
}
#[cfg(feature = "plant")]
#[test]
fn planted() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for k in 80..=82 {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        let found = std::panic::catch_unwind(all).is_err();
        opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(found, "missed {k}");
    }
}
