//! Floats side by side in the parameters of loops: as vectors they must return the same bits and leave the same memory.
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
fn put(b: &mut Body, op: Op, ty: Ty, aux: u16, a: Ref, x: Ref, c: u32) -> Ref {
    b.push(Inst { op, ty, aux, a, b: x, c }, 1)
}
fn jump(b: &mut Body, to: u32, args: &[Ref]) {
    let mut l = vec![to, args.len() as u32];
    l.extend(args.iter().map(|r| r.0));
    let l = b.add_list(&l);
    put(b, Op::Jump, Ty::None, 0, NONE, NONE, l);
    b.end();
}
fn branch(b: &mut Body, c: Ref, yes: (u32, &[Ref]), no: (u32, &[Ref])) {
    let mut l = vec![];
    for (to, args) in [yes, no] {
        l.extend([to, args.len() as u32]);
        l.extend(args.iter().map(|r| r.0));
    }
    let l = b.add_list(&l);
    put(b, Op::Branch, Ty::None, 0, c, NONE, l);
    b.end();
}
/// Bytes as floats: loaded alone or taken from a wider number, with some constants between.
fn bytes(b: &mut Body, r: &mut Rng, p: Ref, n: usize) -> Vec<Ref> {
    let wide = [Ty::I8, Ty::I16, Ty::I32, Ty::I64][r.next(4)];
    let sign = (r.next(6) == 0) as u16;
    let size = wide.bytes() as usize;
    let mut x = NONE;
    let mut all = vec![];
    for k in 0..n {
        if k % size == 0 {
            x = put(b, Op::Load, wide, 0, p, NONE, k as u32 + 1);
        }
        if r.next(5) == 0 {
            let most = if r.next(3) == 0 { 6 } else { 3 };
            let c = [255.0f32, 0.0, 3.0, -0.0, 1.5, 256.0][r.next(most)];
            all.push(b.constant(Const::Bits(c.to_bits() as u64)));
            continue;
        }
        let by = if r.next(12) == 0 { 8 * r.next(size) } else { 8 * (k % size) };
        let mut y = x;
        if by > 0 {
            y = put(b, Op::LShr, wide, 0, y, int(by as i64), 0);
        }
        if size > 1 {
            y = put(b, Op::Trunc, Ty::I8, 0, y, NONE, wide as u32);
        }
        all.push(put(b, Op::IToF, Ty::F32, sign, y, NONE, Ty::I8 as u32));
    }
    all
}
/// Some rounds of formulas over the lanes: mostly the same for all.
fn step(b: &mut Body, r: &mut Rng, ty: Ty, old: &[Ref], ptrs: &[Ref], single: &[Ref]) -> Vec<Ref> {
    let size = ty.bytes() as i64;
    let mut new = old.to_vec();
    for _ in 0..1 + r.next(3) {
        let (op, what, turn) = (r.next(5), r.next(if ty == Ty::F32 { 10 } else { 7 }), r.next(4) == 0);
        let (p, at, one) = (ptrs[r.next(3)], size * r.next(5) as i64, single[r.next(2)]);
        let odd = if r.next(4) == 0 { r.next(old.len()) } else { 99 };
        let store = if r.next(4) == 0 { (r.next(old.len()), ptrs[r.next(3)], r.next(40)) } else { (99, p, 0) };
        let ops = [Op::FAdd, Op::FMul, Op::FSub, Op::FDiv, Op::FMul];
        let near = r.next(old.len());
        let small = if what > 6 { bytes(b, r, p, old.len()) } else { vec![] };
        for k in 0..old.len() {
            let w = match what {
                0..=2 => put(b, Op::Load, ty, 0, p, NONE, (at + k as i64 * size) as u32),
                3 => one,
                4 => b.constant(Const::Bits(if ty == Ty::F32 { (1.5f32 * k as f32).to_bits() as u64 } else { (0.5 * k as f64).to_bits() })),
                5 => old[near],
                6 => old[k],
                _ => small[k],
            };
            let op = if k == odd { ops[(op + 1) % 5] } else { ops[op] };
            new[k] = if turn { put(b, op, ty, 0, w, new[k], 0) } else { put(b, op, ty, 0, new[k], w, 0) };
            if k == store.0 {
                put(b, Op::Store, ty, 0, store.1, new[k], store.2 as u32);
            }
        }
    }
    if r.next(8) == 0 {
        let (x, y) = (r.next(new.len()), r.next(new.len()));
        new.swap(x, y);
    }
    new
}
/// `fn(p, q, r, n, m, f: f64)`. Blocks: entry, head, rest of the round, way out, meeting point; or with a loop inside.
fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    let types = [Ty::Ptr, Ty::Ptr, Ty::Ptr, Ty::I64, Ty::I64, Ty::F64];
    b.add_sig(Conv::Rust, 0, &types.map(arg), &[arg(Ty::I64)]);
    b.begin(false, false);
    let ps: Vec<Ref> = types.iter().enumerate().map(|(k, &t)| put(&mut b, Op::Param, t, 0, NONE, NONE, k as u32)).collect();
    let ty = [Ty::F32, Ty::F64][r.next(2)];
    let n = [2, 4, 4, 5, 8, 9][r.next(6)];
    let one = if ty == Ty::F32 { put(&mut b, Op::FTrunc, ty, 0, ps[5], NONE, Ty::F64 as u32) } else { ps[5] };
    let two = put(&mut b, Op::Load, ty, 0, ps[2], NONE, 8);
    let single = [one, two];
    let from = r.next(5);
    let start: Vec<Ref> = (0..n).map(|k| match from {
        0 => int(0),
        1 => one,
        2 => put(&mut b, Op::Load, ty, 0, ps[1], NONE, k as u32 * ty.bytes()),
        3 => single[k % 2],
        _ => put(&mut b, Op::FMul, ty, 0, if k == 0 { one } else { two }, one, 0),
    }).collect();
    // The other parameters stand before or behind the floats.
    let front = r.next(2) == 0;
    let list = |i: Ref, f: &[Ref]| if front { [&[i], f].concat() } else { [f, &[i]].concat() };
    let head = |b: &mut Body| {
        let i = front.then(|| put(b, Op::Param, Ty::I64, 0, NONE, NONE, 0));
        let f: Vec<Ref> = (0..n).map(|_| put(b, Op::Param, ty, 0, NONE, NONE, 0)).collect();
        (i.unwrap_or_else(|| put(b, Op::Param, Ty::I64, 0, NONE, NONE, 0)), f)
    };
    let (nested, split, direct, early) = (r.next(3) == 0, r.next(2) == 0, r.next(3) == 0, r.next(3) == 0);
    // Tested before the loop, or not at all.
    let guard = r.next(2) == 0;
    // Block numbers: 1 head, [2 inner head], [rest], out, end.
    let mut next = 2;
    let inner = if nested { next += 1; next - 1 } else { 0 };
    let rest = if split || nested { next += 1; next - 1 } else { 0 };
    let (out, end) = (next, next + 1);
    if guard {
        let c = put(&mut b, Op::Cmp, Ty::I64, Cond::Eq as u16, ps[3], int(0), 0);
        branch(&mut b, c, (end, &start), (1, &list(int(0), &start)));
    } else {
        jump(&mut b, 1, &list(int(0), &start));
    }
    b.begin(false, false);
    let (i, f) = head(&mut b);
    let shift = ty.bytes().trailing_zeros() as u16;
    let moved = put(&mut b, Op::Offset, Ty::Ptr, shift, ps[1], i, 0);
    let ptrs = [ps[0], moved, ps[2]];
    let mut now = if r.next(3) > 0 || !(split || nested) { step(&mut b, r, ty, &f, &ptrs, &single) } else { f.clone() };
    if nested {
        jump(&mut b, inner, &list(int(0), &now));
        b.begin(false, false);
        let (j, g) = head(&mut b);
        now = step(&mut b, r, ty, &g, &ptrs, &single);
        let j = put(&mut b, Op::Add, Ty::I64, 0, j, int(1), 0);
        let c = put(&mut b, Op::Cmp, Ty::I64, Cond::ULt as u16, j, ps[4], 0);
        branch(&mut b, c, (inner, &list(j, &now)), (rest, &[]));
        b.begin(false, false);
        if early {
            for &x in &now {
                put(&mut b, Op::Watch, Ty::None, 0, x, NONE, 0);
            }
        }
    } else if split {
        // Leaves with what it has when a number in memory is met.
        if early {
            let v = put(&mut b, Op::Load, Ty::I8, 0, ptrs[1], NONE, 0);
            let c = put(&mut b, Op::Cmp, Ty::I8, Cond::Eq as u16, v, int(7), 0);
            let some = if r.next(2) == 0 { &f } else { &now };
            branch(&mut b, c, (end, some), (rest, &[]));
        } else {
            jump(&mut b, rest, &[]);
        }
        b.begin(false, false);
    }
    if nested || split && r.next(3) > 0 {
        if r.next(2) == 0 { now = step(&mut b, r, ty, &now, &ptrs, &single) }
    }
    let i = put(&mut b, Op::Add, Ty::I64, 0, i, int(1), 0);
    let c = put(&mut b, Op::Cmp, Ty::I64, Cond::ULt as u16, i, ps[3], 0);
    branch(&mut b, c, (1, &list(i, &now)), (out, if direct { &[] } else { &now }));
    b.begin(false, false);
    let last: Vec<Ref> = if direct { now } else { (0..n).map(|_| put(&mut b, Op::Param, ty, 0, NONE, NONE, 0)).collect() };
    if r.next(3) == 0 {
        put(&mut b, Op::Store, ty, 0, ps[0], last[r.next(n)], 4);
    }
    jump(&mut b, end, &last);
    b.begin(false, false);
    let last: Vec<Ref> = (0..n).map(|_| put(&mut b, Op::Param, ty, 0, NONE, NONE, 0)).collect();
    let mut sum = int(1);
    let store = r.next(2) == 0;
    for (k, &x) in last.iter().enumerate() {
        if store {
            put(&mut b, Op::Store, ty, 0, ps[0], x, k as u32 * ty.bytes());
        } else {
            let y = if ty == Ty::F32 {
                let y = put(&mut b, Op::Bits, Ty::I32, 0, x, NONE, Ty::F32 as u32);
                put(&mut b, Op::ZExt, Ty::I64, 0, y, NONE, Ty::I32 as u32)
            } else {
                put(&mut b, Op::Bits, Ty::I64, 0, x, NONE, Ty::F64 as u32)
            };
            let m = put(&mut b, Op::Mul, Ty::I64, 0, sum, int(31), 0);
            sum = put(&mut b, Op::Add, Ty::I64, 0, m, y, 0);
        }
    }
    let l = b.add_list(&[sum.0]);
    put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
    b
}
fn observe(b: &Body, args: &[u64], text: u64) -> Result<(End, Vec<Option<u8>>), String> {
    let mut m = Memory::default();
    // Numbers of a middle size, so that a changed order or operand shows.
    let mut r = Rng(text);
    let bytes: Vec<Option<u8>> = (0..256).flat_map(|_| ((r.next(2000) as f32 - 900.0) / 7.0).to_le_bytes()).map(Some).collect();
    let one = m.add(bytes);
    let args: Vec<u64> = args.iter().enumerate().map(|(k, &a)| if k < 3 { one + a } else { a }).collect();
    let e = run_in(b, &args, &mut m, &mut Alone, &mut 20_000)?;
    Ok((e, m.piece(one)?.clone()))
}
/// Loops changed, and those whose floats all went.
fn all(count: u64) -> (usize, usize) {
    let (mut made, mut whole, mut bundle, mut sides) = (0, 0, opt::bundle::Bundle::default(), opt::sides::Sides::default());
    for s in 0..count {
        let mut r = Rng(s * 0x9e37_79b9 + 11);
        r.next(2);
        r.next(2);
        let mut old = body(&mut r);
        if verify_final(&old).is_err() {
            panic!("seed {s}: the test itself: {:?}\n{}", verify_final(&old), write(&old));
        }
        let (mut out, mut uses) = (Body::default(), vec![]);
        old.copy_into(&mut out, &mut vec![], &mut uses, |_, i| i);
        old = out.clone();
        let mut b = old.clone();
        let n = bundle.run(&mut b, &mut out);
        if n == 0 {
            continue;
        }
        made += n;
        if b.insts.iter().any(|i| i.op == Op::Vec && i.aux == form::vector::number("cvtdq2ps")) {
            BYTES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        whole += !b.insts.iter().any(|i| matches!(i.op, Op::FAdd | Op::FMul | Op::FSub | Op::FDiv)) as usize;
        if s % 2 == 0 {
            sides.run(&mut b, &mut out);
        }
        verify_final(&b).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n{}", write(&old), write(&b)));
        for _ in 0..8 {
            let mut near = || 4 * r.next(24) as u64;
            let args = [near(), near(), near(), r.next(6) as u64, r.next(4) as u64, (r.next(100) as f64 / 7.0 - 3.0).to_bits()];
            let text = r.next(1 << 30) as u64;
            let Ok(want) = observe(&old, &args, text) else { continue };
            let got = observe(&b, &args, text);
            if got.as_ref() != Ok(&want) {
                panic!("seed {s}, {args:?}: {:?} and not {:?}\n{}\n{}", got.map(|x| x.0), want.0, write(&old), write(&b));
            }
        }
    }
    (made, whole)
}
static BYTES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn replaced_lane_is_counted_once() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // Seed 0 uses an inner loop's quotient on the back edge and in a removable subtraction.
    assert!(all(1).0 > 0);
}

#[test]
fn same() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let n = std::env::var("COUNT").map_or(40_000, |c| c.parse().unwrap());
    let (made, whole) = all(n);
    println!("{made} loops changed in {n} bodies, {whole} without a single float operation left, {} with bytes", BYTES.load(std::sync::atomic::Ordering::Relaxed));
    assert!(BYTES.load(std::sync::atomic::Ordering::Relaxed) as u64 > n / 200);
    assert!(made as u64 > n / 10 && whole as u64 > n / 100);
}
#[cfg(feature = "plant")]
#[test]
fn planted() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    std::panic::set_hook(Box::new(|_| {}));
    let mut missed = vec![];
    for k in [130, 131, 132, 151, 152] {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        if std::panic::catch_unwind(|| all(40_000)).is_ok() {
            missed.push(k);
        }
    }
    opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
    if !missed.is_empty() { eprintln!("not found: {missed:?}") }
    assert!(missed.is_empty(), "not found: {missed:?}");
}
