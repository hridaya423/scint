//! Whole numbers that are constants become the same floats as at run time.
use form::run::{Around, Callee, End, Memory, run_in};
use form::*;

struct Nobody;
impl Around for Nobody {
    fn symbol(&mut self, _: u64) -> Result<u64, String> {
        Err("no symbols here".into())
    }
    fn call(&mut self, _: &mut Memory, _: Callee, _: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        Err("nobody is called".into())
    }
}

#[test]
fn constant_numbers_become_the_same_floats() {
    all();
    #[cfg(feature = "plant")]
    for k in [149, 150] {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        assert!(std::panic::catch_unwind(all).is_err(), "planted mistake {k} survives");
    }
}

fn all() {
    let mut some: Vec<u64> = vec![0, 1, 2, 100, 127, 128, 200, 255];
    for k in 7..64u32 {
        for d in [0, 1, 2, 3] {
            some.extend([(1u64 << k) + d, (1u64 << k).wrapping_sub(d), (1u64 << k).wrapping_neg().wrapping_add(d)]);
            // Halfway between two f32 and one more or less: what is rounded twice goes wrong here.
            if k > 24 {
                some.extend([(1u64 << k) + (1 << (k - 24)) + d, (1u64 << k) + (3 << (k - 24)) - d]);
            }
        }
    }
    let mut o = opt::Opt::default();
    let mut gone = 0;
    for from in [Ty::I8, Ty::I16, Ty::I32, Ty::I64] {
        for (to, sign) in [(Ty::F32, 0), (Ty::F32, 1), (Ty::F64, 0), (Ty::F64, 1)] {
            for &x in &some {
                let mut b = Body::default();
                let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
                b.add_sig(Conv::Rust, 0, &[], &[arg(to)]);
                b.begin(false, false);
                let s = 64 - 8 * from.bytes();
                let c = b.int((x << s) as i64 >> s);
                let r = b.push(Inst { op: Op::IToF, ty: to, aux: sign, a: c, b: Ref::NONE, c: from as u32 }, 0);
                let l = b.add_list(&[r.0]);
                b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c: l }, 0);
                b.end();
                let mut now = b.clone();
                o.run(&mut now);
                gone += !now.insts.iter().any(|i| i.op == Op::IToF) as usize;
                let [p, q] = [&b, &now].map(|b| match run_in(b, &[], &mut Memory::default(), &mut Nobody, &mut 100) {
                    Ok(End::Returns(r)) => r[0] & (u64::MAX >> (64 - 8 * to.bytes())),
                    e => panic!("{e:?}"),
                });
                assert_eq!(p, q, "{x:x} {from:?} {to:?} {sign}");
            }
        }
    }
    assert_eq!(gone, 16 * some.len());
}
