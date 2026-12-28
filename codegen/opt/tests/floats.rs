//! Arithmetic and comparisons with constants of every special kind. Which NaN comes out may differ, and nothing else.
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
fn constant_floats_do_the_same() {
    let r = std::panic::catch_unwind(all);
    r.unwrap();
    #[cfg(feature = "plant")]
    {
        opt::tidy::PLANT.store(73, std::sync::atomic::Ordering::Relaxed);
        assert!(std::panic::catch_unwind(all).is_err(), "planted mistake 73 survives");
    }
}

fn all() {
    let some: Vec<f64> = vec![0.0, -0.0, 1.0, -1.0, 0.1, 3.5, 1e-40, 5e-324, 1e300, -1e300, 3.4e38, f64::INFINITY, f64::NEG_INFINITY, f64::NAN, 16777217.0, 0.33333334];
    let mut o = opt::Opt::default();
    for ty in [Ty::F32, Ty::F64] {
        let bits = |x: f64| if ty == Ty::F32 { (x as f32).to_bits() as u64 } else { x.to_bits() };
        let ops = [Op::FAdd, Op::FSub, Op::FMul, Op::FDiv].map(|op| (op, 0)).into_iter();
        let ops: Vec<_> = ops.chain((Cond::OEq as u16..Cond::ALL.len() as u16).map(|c| (Op::Cmp, c))).collect();
        for (op, aux) in ops {
            for (&x, &y) in some.iter().flat_map(|x| some.iter().map(move |y| (x, y))) {
                for constant in [[true, true], [true, false], [false, true]] {
                    let mut b = Body::default();
                    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
                    let out = if op == Op::Cmp { Ty::I8 } else { ty };
                    b.add_sig(Conv::Rust, 0, &[arg(ty), arg(ty)], &[arg(out)]);
                    b.begin(false, false);
                    let mut push = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 0);
                    let given = [0, 1].map(|k| push(&mut b, Op::Param, ty, 0, Ref::NONE, Ref::NONE, k));
                    let v = [0, 1].map(|k| if constant[k] { b.int([bits(x), bits(y)][k] as i64) } else { given[k] });
                    let r = push(&mut b, op, ty, aux, v[0], v[1], 0);
                    let l = b.add_list(&[r.0]);
                    push(&mut b, Op::Return, Ty::None, 0, Ref::NONE, Ref::NONE, l);
                    b.end();
                    let mut now = b.clone();
                    o.run(&mut now);
                    let [p, q] = [&b, &now].map(|b| match run_in(b, &[bits(x), bits(y)], &mut Memory::default(), &mut Nobody, &mut 100) {
                        Ok(End::Returns(r)) => r[0] & if out == Ty::I8 { 0xff } else { u64::MAX >> (64 - 8 * ty.bytes()) },
                        e => panic!("{e:?}"),
                    });
                    let nan = |v: u64| op != Op::Cmp && if ty == Ty::F32 { f32::from_bits(v as u32).is_nan() } else { f64::from_bits(v).is_nan() };
                    assert!(p == q || nan(p) && nan(q), "{op:?} {aux} {ty:?} {x} {y} {constant:?}: {p:x} {q:x}");
                }
            }
        }
    }
}
