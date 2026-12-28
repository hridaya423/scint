//! Pairs of loads that become one of 16 bytes, between stores, against the interpreter.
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
    let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(Ty::Ptr), arg(Ty::Ptr)], &[arg(Ty::I64)]);
    b.begin(false, false);
    let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 0);
    let p: Vec<Ref> = (0..2).map(|k| put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, k)).collect();
    b.know(p[0].0, Fact::default());
    let mut v = vec![Ref::int(5).unwrap()];
    for _ in 0..1 + r.next(4) {
        let (q, at) = (p[r.next(2)], 8 * r.next(4) as u32);
        let turned = r.next(4) == 0;
        let mut l = [NONE; 2];
        for k in if turned { [1, 0] } else { [0, 1] } {
            let (q, at) = if r.next(12) == 0 { (p[r.next(2)], 8 * r.next(4) as u32) } else { (q, at + 8 * k as u32) };
            l[k] = put(&mut b, Op::Load, Ty::I64, if r.next(12) == 0 { Mem::VOLATILE } else { 0 }, q, NONE, at);
            if r.next(4) == 0 {
                let x = v[r.next(v.len())];
                put(&mut b, Op::Store, Ty::I64, 0, p[r.next(2)], x, 8 * r.next(5) as u32);
            }
        }
        if r.next(10) == 0 {
            v.push(l[r.next(2)]);
        }
        let j = put(&mut b, Op::Join, Ty::V128, 0, l[0], l[1], 0);
        for k in 0..2 {
            let h = put(&mut b, Op::Half, Ty::I64, k, j, NONE, 0);
            v.push(h);
        }
    }
    let mut sum = Ref::int(1).unwrap();
    for x in v {
        let m = put(&mut b, Op::Mul, Ty::I64, 0, sum, Ref::int(31).unwrap(), 0);
        sum = put(&mut b, Op::Xor, Ty::I64, 0, m, x, 0);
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
        if !opt::halves::halves(&mut c, &mut out) {
            continue;
        }
        verify_final(&c).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
        n += c.insts.iter().filter(|i| i.op == Op::Load && i.ty == Ty::V128).count();
        for _ in 0..8 {
            let bytes: Vec<Option<u8>> = (0..96).map(|_| Some(r.next(256) as u8)).collect();
            let far = 8 * r.next(6) as u64;
            let see = |b: &Body| {
                let mut m = Memory::default();
                let at = m.add(bytes.clone());
                let end: End = run_in(b, &[at, at + far], &mut m, &mut Nobody, &mut 1000).unwrap();
                (end, m.at(at, 96).unwrap().to_vec())
            };
            let a = far;
            assert_eq!(see(&c), see(&b), "seed {s}, {a:x?}\n{}\n=====\n{}", write(&b), write(&c));
        }
    }
    println!("{n} whole loads");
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
    for k in 83..=84 {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        let found = std::panic::catch_unwind(all).is_err();
        opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(found, "missed {k}");
    }
}
