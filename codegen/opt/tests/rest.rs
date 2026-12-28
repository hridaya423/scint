//! Quotients and remainders of the same numbers, in one block or in two of which one leads to the other or not, against the interpreter.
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
fn put(b: &mut Body, op: Op, ty: Ty, x: Ref, y: Ref, c: u32) -> Ref {
    b.push(Inst { op, ty, aux: 0, a: x, b: y, c }, 0)
}
/// Four numbers come in; the divisors are odd. Block 0 leads to 1 and 2, both to 3.
fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let ty = [Ty::I64, Ty::I32, Ty::I16, Ty::I8][r.next(4)];
    let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(ty); 4], &[arg(ty)]);
    let one = Ref::int(1).unwrap();
    let mut numbers = vec![];
    let mut divisors = vec![];
    let mut before = vec![];
    let mut sums = vec![];
    for k in 0..4u32 {
        b.begin(false, false);
        let mut sum = one;
        if k == 0 {
            numbers = (0..4).map(|k| put(&mut b, Op::Param, ty, NONE, NONE, k)).collect::<Vec<_>>();
            b.know(numbers[0].0, Fact::default());
            divisors = numbers[2..].iter().map(|v| put(&mut b, Op::Or, ty, *v, one, 0)).collect();
            divisors.extend([3, 7, 10, -10, 100, 1, 8, -1].map(|v| Ref::int(v).unwrap()));
        } else if k == 3 {
            sum = put(&mut b, Op::Param, ty, NONE, NONE, 0);
        } else {
            sum = before[0];
        }
        for _ in 0..r.next(5) {
            let (x, y) = (numbers[r.next(2)], divisors[if r.next(2) == 0 { r.next(2) } else { r.next(divisors.len()) }]);
            // The smallest number by -1 has no quotient.
            let wild = |y: Ref| divisors[..2].contains(&y) || y == *divisors.last().unwrap();
            let op = if wild(y) { [Op::UDiv, Op::URem][r.next(2)] } else { [Op::UDiv, Op::URem, Op::SDiv, Op::SRem][r.next(4)] };
            let v = put(&mut b, op, ty, x, y, 0);
            let m = put(&mut b, Op::Mul, ty, sum, Ref::int(31).unwrap(), 0);
            sum = put(&mut b, Op::Xor, ty, m, v, 0);
        }
        if k == 0 {
            before = vec![sum];
        }
        sums.push(sum);
        let (op, a, l) = match k {
            0 => (Op::Branch, put(&mut b, Op::Cmp, ty, numbers[0], numbers[1], 0), b.add_list(&[1, 0, 2, 0])),
            3 => (Op::Return, NONE, b.add_list(&[sum.0])),
            _ => (Op::Jump, NONE, b.add_list(&[3, 1, sum.0])),
        };
        put(&mut b, op, Ty::None, a, NONE, l);
        b.end();
    }
    b.fact_of.resize(b.insts.len(), 0);
    b
}
fn all() -> [usize; 2] {
    let (mut out, mut n) = (Body::default(), [0; 2]);
    for s in 0..60_000u64 {
        let mut r = Rng(s * 0x9e37_79b9 + 13);
        let b = body(&mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let mut c = b.clone();
        if s % 2 == 0 {
            opt::rest::meet(&mut c, &mut out);
        }
        let before = c.clone();
        if !opt::rest::rests(&mut c, &mut out) {
            assert_eq!(write(&before), write(&c));
            continue;
        }
        verify_final(&c).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
        n[0] += c.insts.iter().filter(|i| i.op == Op::DivRem).count();
        n[1] += c.insts.iter().filter(|i| i.op == Op::Sub).count();
        let mask = u64::MAX >> (64 - 8 * b.insts[0].ty.bytes());
        for _ in 0..8 {
            let a: [u64; 4] = std::array::from_fn(|_| [0, 1, u64::MAX, 1 << 63, mask / 2, mask / 2 + 1, r.next(300) as u64, r.next(usize::MAX) as u64][r.next(8)] & mask);
            let see = |b: &Body| -> End { run_in(b, &a, &mut Memory::default(), &mut Nobody, &mut 1000).unwrap() };
            assert_eq!(see(&c), see(&b), "seed {s}, {a:x?}\n{}\n=====\n{}", write(&b), write(&c));
        }
    }
    println!("{n:?} divisions with both results, remainders from quotients");
    n
}

static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn same() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let [both, rests] = all();
    assert!(both > 20_000 && rests > 1_000);
}
#[cfg(feature = "plant")]
#[test]
fn planted() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for k in 170..=174 {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        let found = std::panic::catch_unwind(all).is_err();
        opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(found, "missed {k}");
    }
}
