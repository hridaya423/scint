//! Neighbours that are made alike: side by side they must leave the same memory.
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
fn int(v: i64) -> Ref {
    Ref::int(v).unwrap()
}
/// `fn(p, q, r, i, x: i64)`: some fields after `p`, `q`, `r` or `p + i` are made by one formula each, in some order, with a few other accesses between.
fn body(r: &mut Rng) -> (Body, bool) {
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    let types = [Ty::Ptr, Ty::Ptr, Ty::Ptr, Ty::I64, Ty::I64];
    b.add_sig(Conv::Rust, 0, &types.map(arg), &[arg(Ty::I64)]);
    b.begin(false, false);
    let put = |b: &mut Body, op, ty, aux, a, x, c| b.push(Inst { op, ty, aux, a, b: x, c }, 1);
    let ps: Vec<Ref> = types.iter().enumerate().map(|(k, &t)| put(&mut b, Op::Param, t, 0, NONE, NONE, k as u32)).collect();
    let alone = r.next(3) == 0;
    if alone {
        ps[..3].iter().for_each(|p| b.know(p.0, Fact { lo: 0, hi: 0, flags: NOT_NULL | ALONE }));
    }
    let mut ptrs = ps[..3].to_vec();
    ptrs.push(put(&mut b, Op::Offset, Ty::Ptr, 3, ps[0], ps[3], 0));
    let mut kept = int(3);
    for _ in 0..1 + r.next(3) {
        let ty = [Ty::F64, Ty::F32, Ty::I32, Ty::I64, Ty::I8, Ty::I16][r.next(6)];
        let size = ty.bytes() as i64;
        let same = match ty {
            Ty::F64 => put(&mut b, Op::Bits, ty, 0, ps[4], NONE, Ty::I64 as u32),
            Ty::F32 => put(&mut b, Op::IToF, ty, 1, ps[4], NONE, Ty::I64 as u32),
            Ty::I64 => ps[4],
            _ => put(&mut b, Op::Trunc, ty, 0, ps[4], NONE, Ty::I64 as u32),
        };
        let (to, from, other) = (ptrs[r.next(4)], ptrs[r.next(4)], ptrs[r.next(4)]);
        let (x, y, z) = (size * r.next(3) as i64, size * r.next(3) as i64, size * r.next(3) as i64);
        let count = 16 / size as usize * (1 + r.next(2)) + r.next(3);
        let steps: Vec<(usize, usize)> = (0..1 + r.next(4)).map(|_| (r.next(5), r.next(4))).collect();
        let odd = if r.next(3) == 0 { r.next(count) } else { NO };
        let late = r.next(2) == 0;
        let mut order: Vec<i64> = (0..count as i64).collect();
        if r.next(3) == 0 {
            (0..count).for_each(|k| order.swap(k, r.next(count)));
        }
        let mut wait = vec![];
        for &k in &order {
            let mut v = put(&mut b, Op::Load, ty, 0, from, NONE, (y + k * size) as u32);
            for &(op, what) in &steps {
                let w = match what {
                    0 => put(&mut b, Op::Load, ty, 0, other, NONE, (z + k * size) as u32),
                    1 => same,
                    2 if ty.is_float() => b.constant(Const::Bits(if ty == Ty::F32 { (1.5f32 * k as f32).to_bits() as u64 } else { (0.5 * k as f64).to_bits() })),
                    2 => int(k * 3 - 7),
                    _ => v,
                };
                let ops = if ty.is_float() { [Op::FAdd, Op::FMul, Op::FSub, Op::FDiv, Op::FMul] } else { [Op::Add, Op::Sub, Op::Xor, Op::And, Op::Or] };
                let op = if k as usize == odd { ops[0] } else { ops[op] };
                v = put(&mut b, op, ty, 0, v, w, 0);
            }
            if late { wait.push((v, k)) } else { drop(put(&mut b, Op::Store, ty, 0, to, v, (x + k * size) as u32)) }
            match r.next(24) {
                0 => {
                    let p = ptrs[r.next(4)];
                    put(&mut b, Op::Store, Ty::I64, 0, p, kept, r.next(40) as u32);
                }
                1 => {
                    let p = ptrs[r.next(4)];
                    let l = put(&mut b, Op::Load, Ty::I64, 0, p, NONE, r.next(40) as u32);
                    let m = put(&mut b, Op::Mul, Ty::I64, 0, kept, int(31), 0);
                    kept = put(&mut b, Op::Add, Ty::I64, 0, m, l, 0);
                }
                2 if ty == Ty::I64 => kept = put(&mut b, Op::Xor, ty, 0, kept, v, 0),
                _ => {}
            }
        }
        for (v, k) in wait {
            put(&mut b, Op::Store, ty, 0, to, v, (x + k * size) as u32);
        }
    }
    let l = b.add_list(&[kept.0]);
    put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
    if alone {
        b.fact_of.resize(b.insts.len(), 0);
    }
    (b, alone)
}
const NO: usize = usize::MAX;
fn observe(b: &Body, args: &[u64]) -> Result<(End, Vec<Option<u8>>), String> {
    let mut m = Memory::default();
    let one = m.add((0..1024u32).map(|k| Some((k * 7 + k / 9) as u8)).collect());
    let args: Vec<u64> = args.iter().enumerate().map(|(k, &a)| if k < 3 { one + a } else { a }).collect();
    let e = run_in(b, &args, &mut m, &mut Alone, &mut 10_000)?;
    Ok((e, m.piece(one)?.clone()))
}
fn all(count: u64) -> usize {
    let (mut made, mut sides) = (0, opt::sides::Sides::default());
    for s in 0..count {
        let mut r = Rng(s * 0x9e37_79b9 + 7);
        r.next(2);
        r.next(2);
        let (old, alone) = body(&mut r);
        verify_final(&old).unwrap_or_else(|e| panic!("seed {s}: the test itself: {e}\n{}", write(&old)));
        let (mut b, mut out) = (old.clone(), Body::default());
        let n = sides.run(&mut b, &mut out);
        if n == 0 {
            continue;
        }
        made += n;
        verify_final(&b).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n{}", write(&old), write(&b)));
        for _ in 0..12 {
            let mut near = || if r.next(3) == 0 { 8 * r.next(12) as u64 } else { r.next(100) as u64 };
            let ps = if alone { [0, 300 + near(), 600 + near()] } else { [near(), near(), near()] };
            let args = [ps[0], ps[1], ps[2], r.next(if alone { 8 } else { 12 }) as u64, r.next(1 << 40) as u64];
            let Ok(want) = observe(&old, &args) else { continue };
            let got = observe(&b, &args);
            if got.as_ref() != Ok(&want) {
                panic!("seed {s}, {args:?}: {:?} and not {:?}\n{}\n{}", got.map(|x| x.0), want.0, write(&old), write(&b));
            }
        }
    }
    made
}
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn same() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let n = std::env::var("COUNT").map_or(40_000, |c| c.parse().unwrap());
    let made = all(n);
    println!("{made} groups in {n} bodies");
    assert!(made as u64 > n / 10);
}
#[cfg(feature = "plant")]
#[test]
fn planted() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    std::panic::set_hook(Box::new(|_| {}));
    let mut missed = vec![];
    for k in [57, 58, 59, 85] {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        if std::panic::catch_unwind(|| all(40_000)).is_ok() {
            missed.push(k);
        }
    }
    opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
    assert!(missed.is_empty(), "not found: {missed:?}");
}
