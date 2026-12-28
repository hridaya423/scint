//! Loops that only count: gone if they end, kept if they may not or if somebody looks.
use form::run::run;
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;

/// `x = start; loop { x += step; if x COND end { again } }`, and what comes back: a fixed number or the counter.
fn body(ty: Ty, cond: Cond, step: i64, turned: bool, old: bool, seen: bool) -> Body {
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(ty), arg(ty)], &[arg(ty)]);
    let put = |b: &mut Body, op, ty, aux, x, y, c| b.push(Inst { op, ty, aux, a: x, b: y, c }, 0);
    let int = |v: i64| Ref::int(v).unwrap();
    b.begin(false, false);
    let from = put(&mut b, Op::Param, ty, 0, NONE, NONE, 0);
    let end = put(&mut b, Op::Param, ty, 0, NONE, NONE, 1);
    let l = b.add_list(&[1, 1, from.0]);
    put(&mut b, Op::Jump, Ty::None, 0, NONE, NONE, l);
    b.end();
    b.begin(false, false);
    let x = put(&mut b, Op::Param, ty, 0, NONE, NONE, 0);
    let n = put(&mut b, Op::Add, ty, 0, x, int(step), 0);
    let t = if old { x } else { n };
    let (c, p, q) = if turned { (opt::fold::swapped(cond), end, t) } else { (cond, t, end) };
    let c = put(&mut b, Op::Cmp, ty, c as u16, p, q, 0);
    let l = b.add_list(&[1, 1, n.0, 2, 0]);
    put(&mut b, Op::Branch, Ty::None, 0, c, NONE, l);
    b.end();
    b.begin(false, false);
    let l = b.add_list(&[if seen { n.0 } else { int(5).0 }]);
    put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
    b
}
/// How many loops are gone, or a wrong one.
fn all() -> Result<u32, String> {
    let mut gone = 0;
    for ty in [Ty::I8] {
        for cond in &Cond::ALL[..10] {
            for step in [1, -1, 2, 3, -3, 4] {
                for n in 0..8 {
                    let (turned, old, seen) = (n & 1 != 0, n & 2 != 0, n & 4 != 0);
                    let b = body(ty, *cond, step, turned, old, seen);
                    verify_final(&b).unwrap();
                    let mut now = b.clone();
                    opt::Opt::default().run(&mut now);
                    verify_final(&now).unwrap();
                    let stays = now.blocks.iter().enumerate().any(|(k, q)| {
                        let mut back = false;
                        now.edges(&now.insts[q.end as usize - 1], |to, _, _, _| back |= to as usize <= k);
                        back
                    });
                    gone += !stays as u32;
                    for args in [[0, 0], [0, 1], [1, 0], [3, 250], [250, 3], [127, 128], [128, 127], [255, 255], [0, 255]] {
                        // Longer than any way through all numbers.
                        let see = |b: &Body| run(b, &args, &mut [], &mut |_, _| Ok([0, 0]), 10_000);
                        let (x, y) = (see(&b), see(&now));
                        if x.is_ok() != y.is_ok() || x.is_ok() && x != y {
                            return Err(format!("{args:?}: {y:?} and not {x:?}\n{}\n{}", write(&b), write(&now)));
                        }
                    }
                }
            }
        }
    }
    Ok(gone)
}
#[test]
fn counting_for_nothing() {
    let gone = all().unwrap_or_else(|e| panic!("{e}"));
    println!("{gone} loops gone");
    assert!(gone >= 32);
    #[cfg(feature = "plant")]
    {
        opt::tidy::PLANT.store(119, std::sync::atomic::Ordering::Relaxed);
        assert!(all().is_err());
    }
}
