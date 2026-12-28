//! The look at the first bytes before `memcmp`, against the interpreter.
use form::random::Rng;
use form::run::{Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
struct Compare(usize);
impl Around for Compare {
    fn symbol(&mut self, _: u64) -> Result<u64, String> {
        Err("no address".into())
    }
    fn call(&mut self, m: &mut Memory, _: Callee, a: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        self.0 += 1;
        if a[2] == 0 {
            return Ok(Ok([0; 2]));
        }
        let [x, y] = [a[0], a[1]].map(|p| m.at(p, a[2]).map(|b| b.iter().map(|b| b.unwrap()).collect::<Vec<u8>>()));
        let r = x?.iter().zip(&y?).find(|(a, b)| a != b).map_or(0, |(a, b)| *a as i32 - *b as i32);
        Ok(Ok([r as u32 as u64, 0]))
    }
}
fn int(v: i64) -> Ref {
    Ref::int(v).unwrap()
}
fn put(b: &mut Body, op: Op, ty: Ty, aux: u16, a: Ref, x: Ref, c: u32) -> Ref {
    b.push(Inst { op, ty, aux, a, b: x, c }, 1)
}
/// `fn(p, q, n)`: 64 bytes at each. With a length of 0 the addresses are often wrong.
fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    let types = [Ty::Ptr, Ty::Ptr, Ty::I64];
    b.add_sig(Conv::Rust, 0, &types.map(arg), &[arg(Ty::I64)]);
    let sig = b.add_sig(Conv::C, NO_UNWIND, &[arg(Ty::Ptr), arg(Ty::Ptr), arg(Ty::I64)], &[arg(Ty::I32)]);
    b.begin(false, false);
    let a: Vec<Ref> = types.iter().enumerate().map(|(k, &ty)| put(&mut b, Op::Param, ty, 0, NONE, NONE, k as u32)).collect();
    let memcmp = b.sym(Sym::Global(1));
    let mut sum = int(1);
    for _ in 0..1 + r.next(4) {
        let n = put(&mut b, Op::Add, Ty::I64, 0, a[2], int(r.next(3) as i64), 0);
        let n = put(&mut b, Op::And, Ty::I64, 0, n, int([3, 7, 15][r.next(3)]), 0);
        let none = put(&mut b, Op::Cmp, Ty::I64, Cond::Eq as u16, n, int(0), 0);
        let fixed = r.next(6) == 0;
        let far = put(&mut b, Op::Select, Ty::I64, 0, none, int(if fixed { 0 } else { [0, 1 << 20][r.next(2)] }), int(r.next(4) as i64).0);
        let x = put(&mut b, Op::Offset, Ty::Ptr, 0, a[0], far, 0);
        let y = put(&mut b, Op::Offset, Ty::Ptr, 0, a[r.next(2)], int(0), r.next(4) as u32);
        let n = if fixed { int(3) } else { n };
        let l = b.add_list(&[x.0, y.0, n.0]);
        let v = put(&mut b, Op::Call, Ty::I32, 0, memcmp, sig, l);
        let c = [Cond::Eq, Cond::Ne][r.next(2)] as u16;
        let kind = r.next(6);
        let c = put(&mut b, Op::Cmp, Ty::I32, if kind == 5 { Cond::SLt as u16 } else { c }, v, int(0), 0);
        let got = match kind {
            0..=2 => {
                // To where both meet, straight or through a block; now and then the answer is used there once more.
                let through = [r.next(2) == 0, r.next(2) == 0];
                let at = b.blocks.len() as u32;
                let meet = at + through[0] as u32 + through[1] as u32;
                let mut next = at;
                let mut l = vec![];
                for (w, &t) in through.iter().enumerate() {
                    if t {
                        l.extend([next, 0]);
                        next += 1;
                    } else {
                        l.extend([meet, 1, [sum, int(5)][w].0]);
                    }
                }
                let l = b.add_list(&l);
                put(&mut b, Op::Branch, Ty::None, 0, c, NONE, l);
                b.end();
                for (w, _) in through.iter().enumerate().filter(|t| *t.1) {
                    b.begin(r.next(4) == 0, false);
                    let v = put(&mut b, Op::Mul, Ty::I64, 0, sum, int(w as i64 + 7), 0);
                    let l = b.add_list(&[meet, 1, v.0]);
                    put(&mut b, Op::Jump, Ty::None, 0, NONE, NONE, l);
                    b.end();
                }
                b.begin(false, false);
                let p = put(&mut b, Op::Param, Ty::I64, 0, NONE, NONE, 0);
                if kind == 2 {
                    let c = put(&mut b, Op::Cmp, Ty::I32, Cond::Eq as u16, v, int(0), 0);
                    let c = put(&mut b, Op::ZExt, Ty::I64, 0, c, NONE, Ty::I8 as u32);
                    put(&mut b, Op::Add, Ty::I64, 0, p, c, 0)
                } else {
                    p
                }
            }
            _ => put(&mut b, Op::ZExt, Ty::I64, 0, c, NONE, Ty::I8 as u32),
        };
        let m = put(&mut b, Op::Mul, Ty::I64, 0, sum, int(31), 0);
        sum = put(&mut b, Op::Add, Ty::I64, 0, m, got, 0);
    }
    let l = b.add_list(&[sum.0]);
    put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
    b
}
fn observe(b: &Body, bytes: &[Vec<u8>; 2], n: u64) -> Result<(End, usize), String> {
    let mut m = Memory::default();
    let [p, q] = [0, 1].map(|k| m.add(bytes[k].iter().map(|&x| Some(x)).collect()));
    let mut c = Compare(0);
    Ok((run_in(b, &[p, q, n], &mut m, &mut c, &mut 10_000)?, c.0))
}
fn all() {
    let mut data = opt::data::Data::default();
    data.compares(1);
    let (mut changed, mut before, mut after) = (0, 0, 0);
    for s in 0..30_000u64 {
        let mut r = Rng(s * 0x9e37_79b9 + 5);
        let b = body(&mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let (mut c, mut out) = (b.clone(), Body::default());
        changed += opt::peek::peeks(&mut c, &mut out, &data) as u32;
        verify_final(&c).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
        let most = [2, 10][r.next(2)];
        let bytes = [0, 1].map(|_| (0..64).map(|_| (r.next(most) == 0) as u8 * 200).collect::<Vec<u8>>());
        for n in [0, 1, 2, 3, 6, 7, 14] {
            let want = observe(&b, &bytes, n).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
            let have = observe(&c, &bytes, n).unwrap_or_else(|e| panic!("seed {s}, {n}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
            assert_eq!(have.0, want.0, "seed {s}, {n}\n{}\n=====\n{}", write(&b), write(&c));
            (before, after) = (before + want.1, after + have.1);
        }
    }
    println!("{changed} of 30000 bodies changed, calls {before} -> {after}");
    assert!(changed > 15_000 && after < before);
}

static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn a_look_changes_nothing() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    all();
}
#[cfg(feature = "plant")]
#[test]
fn planted_mistakes_are_found() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let set = |k| opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
    for k in 26..=27 {
        set(k);
        let found = std::panic::catch_unwind(all).is_err();
        set(0);
        assert!(found, "missed {k}");
    }
}
