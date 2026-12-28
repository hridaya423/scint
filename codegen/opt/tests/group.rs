//! Vectors that are loaded by halves, with stores in between, and the top bits of comparisons with 0.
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

/// `fn(p: 64 bytes, x: i64) -> i64`
fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(Ty::Ptr), arg(Ty::I64)], &[arg(Ty::I64)]);
    b.begin(false, false);
    let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 0);
    let p = put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, 0);
    let x = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 1);
    let int = |v| Ref::int(v).unwrap();
    let zero = put(&mut b, Op::Join, Ty::V128, 0, int(0), int(0), 0);
    let (mut words, mut vectors, mut sum) = (vec![(x, 0), (x, 8)], vec![zero], x);
    for _ in 0..6 + r.next(14) {
        match r.next(7) {
            0 | 1 => {
                let at = [0, 8, 16, 24][r.next(4)] + if r.next(4) == 0 { 3 } else { 0 };
                let second = r.next(4) > 0;
                for k in 0..1 + second as u32 {
                    let l = put(&mut b, Op::Load, Ty::I64, 0, p, NONE, at + 8 * k);
                    words.push((l, at + 8 * k));
                    if r.next(6) == 0 {
                        put(&mut b, Op::Store, Ty::I64, 0, p, sum, at + 4);
                    }
                }
            }
            2 | 3 => {
                let k = words.len() - 2;
                let (l, h) = if r.next(5) == 0 { (words[r.next(words.len())].0, words[r.next(words.len())].0) } else { (words[k].0, words[k + 1].0) };
                vectors.push(put(&mut b, Op::Join, Ty::V128, 0, l, h, 0));
            }
            4 => {
                let k = r.next(4) as u32;
                put(&mut b, Op::Store, Ty::I64, 0, p, sum, 8 * k);
            }
            _ => {
                let mut v = vectors[vectors.len() - 1];
                if r.next(4) > 0 {
                    let other = [zero, vectors[r.next(vectors.len())]][r.next(2)];
                    let (x, y) = if r.next(3) > 0 { (other, v) } else { (v, other) };
                    let lane = [Ty::I8, Ty::I8, Ty::I16, Ty::I32][r.next(4)];
                    v = put(&mut b, Op::LaneCmp, Ty::V128, [Cond::SGt, Cond::SGt, Cond::Eq][r.next(3)] as u16, x, y, lane as u32);
                }
                let t = put(&mut b, Op::Tops, Ty::I32, 0, v, NONE, 0);
                let t = put(&mut b, Op::ZExt, Ty::I64, 0, t, NONE, Ty::I32 as u32);
                let m = put(&mut b, Op::Mul, Ty::I64, 0, sum, int(31), 0);
                sum = put(&mut b, Op::Add, Ty::I64, 0, m, t, 0);
            }
        }
    }
    let l = b.add_list(&[sum.0]);
    put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
    b
}
fn seeds(from: u64, n: u64) -> (Option<String>, u64) {
    let (mut o, mut fewer) = (opt::Opt::default(), 0);
    for s in from..from + n {
        let mut r = Rng(s * 0x9e37_79b9 + 81);
        let b = body(&mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let mut now = b.clone();
        o.run(&mut now);
        verify_final(&now).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}", write(&now)));
        let count = |b: &Body| b.insts.iter().filter(|i| i.op == Op::Load && i.ty == Ty::V128).count() as u64;
        fewer += count(&now);
        let memory: Vec<_> = (0..64).map(|_| Some(r.next(256) as u8)).collect();
        let see = |b: &Body| -> Result<(End, _), String> {
            let mut m = Memory::default();
            let p = m.add(memory.clone());
            let end = run_in(b, &[p, s.wrapping_mul(0x9e37_79b9_7f4a_7c15)], &mut m, &mut Nobody, &mut 1000)?;
            Ok((end, m.piece(p)?.clone()))
        };
        let (before, after) = (see(&b), see(&now));
        assert!(before.is_ok(), "{before:?}");
        if before != after {
            return (Some(format!("seed {s}: {before:?}\nnow {after:?}\n{}\n=====\n{}", write(&b), write(&now))), fewer);
        }
    }
    (None, fewer)
}

#[test]
fn groups_do_the_same() {
    let (wrong, loads) = seeds(1, 200_000);
    if let Some(w) = wrong {
        panic!("{w}");
    }
    println!("{loads} loads of whole vectors");
    assert!(loads > 20_000, "{loads}");
    #[cfg(feature = "plant")]
    for k in [74, 75] {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        assert!(seeds(1, 100_000).0.is_some(), "planted mistake {k} survives");
    }
}
