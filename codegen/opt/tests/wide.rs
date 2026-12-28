//! Words that are copied one by one and constants beside each other: two at a time they must leave the same memory.
use form::random::Rng;
use form::run::{Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
struct Bump(u64);
impl Around for Bump {
    fn symbol(&mut self, _: u64) -> Result<u64, String> {
        Ok(0x7000_0000)
    }
    fn call(&mut self, m: &mut Memory, _: Callee, _: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        let v = m.read(self.0, 8)?;
        m.write(self.0, 8, v.wrapping_mul(31).wrapping_add(1))?;
        Ok(Ok([0; 2]))
    }
}
fn int(v: i64) -> Ref {
    Ref::int(v).unwrap()
}
/// `fn(p, q, r)`: 128 bytes at each, of which the last two may be the same or overlap; a slot of 128 bytes that is returned in `p`.
fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let arg = |flags| Arg { ty: Ty::Ptr, how: How::Plain, align: 0, size: 0, flags };
    b.add_sig(Conv::Rust, 0, &[arg(0), arg(0), arg(0)], &[Arg { ty: Ty::I64, how: How::Plain, align: 0, size: 0, flags: 0 }]);
    let sig = b.add_sig(Conv::C, NO_UNWIND, &[], &[]);
    let slot = b.slots.len() as u32;
    b.slots.push(Slot { size: Const::Bits(128), align: Const::Bits(16) });
    b.begin(false, false);
    let mut put = |b: &mut Body, op, ty, aux, a, x, c| b.push(Inst { op, ty, aux, a, b: x, c }, 1);
    let mut ptrs: Vec<(Ref, i64)> = (0..3).map(|k| (put(&mut b, Op::Param, Ty::Ptr, 0, NONE, NONE, k), 0)).collect();
    let own = put(&mut b, Op::SlotAddr, Ty::Ptr, 0, NONE, NONE, slot);
    put(&mut b, Op::Set, Ty::None, 0, own, int(5), int(128).0);
    ptrs.push((own, 0));
    let mut sum = int(3);
    let mut live: Vec<(Ref, Ty, i64)> = vec![];
    let types = [Ty::I8, Ty::I16, Ty::I32, Ty::I64, Ty::F64, Ty::Ptr];
    for _ in 0..2 + r.next(5) {
        // A run of words beside each other, in any order, loads first or in turn.
        let (from, to) = (ptrs[r.next(ptrs.len())], ptrs[r.next(ptrs.len())]);
        let ty = types[r.next(types.len())];
        let size = ty.bytes() as i64;
        let (x, y) = (size * r.next(4) as i64, size * r.next(4) as i64);
        let count = 2 + r.next(5);
        let mut order: Vec<i64> = (0..count as i64).collect();
        if r.next(3) == 0 {
            for k in 0..count {
                order.swap(k, r.next(count));
            }
        }
        let (constant, turns, zero) = (r.next(3) == 0, r.next(2) == 0, r.next(2) == 0);
        for &k in &order {
            let k = k * size;
            let at = |p: (Ref, i64), k: i64| (p.0, (k - p.1) as i32 as u32);
            let v = if constant {
                int(if zero { 0 } else { r.next(300) as i64 - 150 })
            } else {
                let (p, c) = at(from, x + k);
                put(&mut b, Op::Load, ty, 0, p, NONE, c)
            };
            if turns || constant {
                let (p, c) = at(to, y + k);
                put(&mut b, Op::Store, ty, 0, p, v, c);
            } else {
                live.push((v, ty, k));
            }
            match r.next(30) {
                0 => {
                    let callee = b.sym(Sym::Global(1));
                    let l = b.add_list(&[]);
                    put(&mut b, Op::Call, Ty::None, 0, callee, sig, l);
                }
                1 | 2 => {
                    let p = ptrs[r.next(ptrs.len())];
                    let (p, c) = at(p, r.next(56) as i64);
                    let w = put(&mut b, Op::Load, Ty::I64, 0, p, NONE, c);
                    let m = put(&mut b, Op::Mul, Ty::I64, 0, sum, int(31), 0);
                    sum = put(&mut b, Op::Add, Ty::I64, 0, m, w, 0);
                }
                3 | 4 => {
                    let p = ptrs[r.next(ptrs.len())];
                    let (p, c) = at(p, r.next(56) as i64);
                    put(&mut b, Op::Store, Ty::I64, 0, p, sum, c);
                }
                5 => {
                    // Another pointer to the same place.
                    let p = ptrs[r.next(ptrs.len())];
                    let o = r.next(40) as i64 - 8;
                    let q = put(&mut b, Op::Offset, Ty::Ptr, 0, p.0, int(0), o as i32 as u32);
                    ptrs.push((q, p.1 + o));
                }
                6 if !constant && turns && ty == Ty::I64 => sum = put(&mut b, Op::Xor, Ty::I64, 0, sum, v, 0),
                _ => {}
            }
        }
        for (v, ty, k) in live.drain(..) {
            put(&mut b, Op::Store, ty, 0, to.0, v, (y + k - to.1) as i32 as u32);
        }
    }
    put(&mut b, Op::Copy, Ty::None, Mem::OVERLAP, ptrs[0].0, own, int(128).0);
    let l = b.add_list(&[sum.0]);
    put(&mut b, Op::Return, Ty::None, 0, NONE, NONE, l);
    b.end();
    b
}
fn observe(b: &Body, shift: u64) -> Result<(End, Vec<Option<u8>>), String> {
    let mut m = Memory::default();
    let one = m.add((0..512u32).map(|k| Some((k * 7 + k / 9) as u8)).collect());
    let mut around = Bump(one + 256 + 16);
    let e = run_in(b, &[one + 32, one + 256, one + 256 + shift], &mut m, &mut around, &mut 10_000)?;
    Ok((e, m.piece(one)?.clone()))
}
fn all() {
    let (mut gone, mut vectors, mut sets, mut wide) = (0, 0, 0, opt::wide::Wide::default());
    let count = |b: &Body, f: fn(&Inst) -> bool| b.insts.iter().filter(|i| f(i)).count();
    for s in 0..60_000u64 {
        let mut r = Rng(s * 0x9e37_79b9 + 7);
        let b = body(&mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let (mut c, mut out) = (b.clone(), Body::default());
        gone += wide.run(&mut c, &mut out);
        vectors += count(&c, |i| i.op == Op::Store && i.ty == Ty::V128);
        sets += count(&c, |i| i.op == Op::Set) - 1;
        verify_final(&c).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
        for shift in [0, 1, 4, 8, 24, 128] {
            let want = observe(&b, shift).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
            let have = observe(&c, shift).unwrap_or_else(|e| panic!("seed {s}, {shift}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
            assert!(have == want, "seed {s}, {shift}\n{}\n=====\n{}", write(&b), write(&c));
        }
    }
    println!("{gone} instructions went, {vectors} copies of 16 bytes, {sets} runs of zeros");
    assert!(gone > 100_000 && vectors > 5_000 && sets > 5_000);
}

static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn two_at_a_time_is_the_same() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    all();
}
#[cfg(feature = "plant")]
#[test]
fn planted_mistakes_are_found() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for k in 38..=39 {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        let found = std::panic::catch_unwind(all).is_err();
        opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(found, "missed {k}");
    }
}
