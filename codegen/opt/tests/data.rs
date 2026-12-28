//! Constant data and `memcmp`, against the interpreter.
use form::random::Rng;
use form::run::{ARGUMENT, Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
/// Symbols: 0 is data, 1 `memcmp`, 2 data that is changed, 3 a function, 5 a weak one that nobody defines.
struct Around1 {
    at: [u64; 2],
    calls: Vec<u64>,
}
impl Around for Around1 {
    fn symbol(&mut self, s: u64) -> Result<u64, String> {
        Ok(match s {
            0 => self.at[0],
            2 => self.at[1],
            5 => return Err("the address of a function that is not there".into()),
            s => 0x7000_0000 + s,
        })
    }
    fn call(&mut self, m: &mut Memory, to: Callee, a: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        Ok(Ok(match to {
            Callee::Symbol(1) => {
                let n = a[2] as usize;
                let mut get = |x: u64| -> Result<Vec<u8>, String> { m.at(x, n as u64)?.iter().map(|b| b.ok_or("garbage".to_string())).collect() };
                let (x, y) = if n == 0 { (vec![], vec![]) } else { (get(a[0])?, get(a[1])?) };
                let r = x.iter().zip(&y).find(|(a, b)| a != b).map_or(0, |(a, b)| *a as i32 - *b as i32);
                self.calls.push(1);
                [r as u32 as u64, 0]
            }
            Callee::Symbol(s) => {
                self.calls.push(s);
                [s, 0]
            }
            Callee::Address(x) => {
                self.calls.push(x - 0x7000_0000);
                [x - 0x7000_0000, 0]
            }
        }))
    }
}
const PLACES: [(u32, u32, i64); 4] = [(16, 3, 0), (40, 0, 8), (48, 2, -4), (56, 5, 0)];

fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
    let compare = b.add_sig(Conv::C, NO_UNWIND, &[arg(Ty::Ptr), arg(Ty::Ptr), arg(Ty::I64)], &[arg(Ty::I32)]);
    let plain = b.add_sig(Conv::Rust, NO_UNWIND, &[], &[arg(Ty::I64)]);
    let i = |op, ty, aux, a, b, c| Inst { op, ty, aux, a, b, c };
    let int = |v: i64| Ref::int(v).unwrap();
    b.begin(false, false);
    let x = b.push(i(Op::Param, Ty::I64, 0, NONE, NONE, 0), 0);
    let p = b.push(i(Op::Param, Ty::Ptr, 0, NONE, NONE, 1), 0);
    let (data, other, memcmp) = (b.sym(Sym::Global(0)), b.sym(Sym::Global(2)), b.sym(Sym::Global(1)));
    // Two arrays on the stack: copies of data, now and then written once more or handed out.
    b.slots.extend([Slot { size: Const::Bits(32), align: Const::Bits(8) }; 2]);
    let slots = [0, 1].map(|s| b.push(i(Op::SlotAddr, Ty::Ptr, 0, NONE, NONE, s), 0));
    let froms = [0, 1].map(|_| 8 * r.next(11) as i64);
    for (k, &s) in slots.iter().enumerate() {
        let from = if r.next(6) == 0 { p } else { data };
        let a = b.push(i(Op::Offset, Ty::Ptr, 0, from, int(0), froms[k] as u32), 0);
        b.push(i(Op::Copy, Ty::None, 0, s, a, int(32).0), 0);
    }
    let mut sum = x;
    for _ in 0..2 + r.next(7) {
        let (from, at) = ([data, data, other, p][r.next(4)], r.next(20) as i64);
        let v = match r.next(9) {
            6 | 7 => {
                // A place that depends on the sum.
                let k = b.push(i(Op::And, Ty::I64, 0, sum, int(3), 0), 0);
                let a = b.push(i(Op::Offset, Ty::Ptr, 3, slots[r.next(2)], k, 0), 0);
                b.push(i(Op::Load, Ty::I64, 0, a, NONE, 0), 0)
            }
            8 => {
                let s = r.next(2);
                match r.next(6) {
                    4 | 5 => {
                        // Read, or written, and then copied; the rest may read either place again.
                        let ty = [Ty::I8, Ty::I16, Ty::I32, Ty::I64][r.next(4)];
                        let at = 8 * r.next(3) as u32;
                        let mut place = |b: &mut Body, r: &mut Rng| if r.next(2) == 0 { b.push(i(Op::Offset, Ty::Ptr, 0, p, int(0), at), 0) } else { b.push(i(Op::Offset, Ty::Ptr, 0, slots[s], int(0), at), 0) };
                        let (x, y) = (place(&mut b, r), place(&mut b, r));
                        let y = b.push(i(Op::Offset, Ty::Ptr, 0, y, int(0), 8), 0);
                        let v = if r.next(3) == 0 {
                            let v = if ty == Ty::I64 { sum } else { b.push(i(Op::Trunc, ty, 0, sum, NONE, Ty::I64 as u32), 0) };
                            b.push(i(Op::Store, ty, 0, x, v, 0), 0);
                            sum
                        } else {
                            let v = b.push(i(Op::Load, ty, 0, x, NONE, 0), 0);
                            if ty == Ty::I64 { v } else { b.push(i(Op::ZExt, Ty::I64, 0, v, NONE, ty as u32), 0) }
                        };
                        b.push(i(Op::Copy, Ty::None, 0, y, x, int(ty.bytes() as i64).0), 0);
                        sum = b.push(i(Op::Add, Ty::I64, 0, sum, v, 0), 0);
                    }
                    0 => {
                        b.push(i(Op::Store, Ty::I64, 0, slots[s], sum, 8 * r.next(4) as u32), 0);
                    }
                    1 => {
                        // The same bytes again, or others.
                        let from = if r.next(2) == 0 { froms[s] } else { 8 * r.next(11) as i64 };
                        let a = b.push(i(Op::Offset, Ty::Ptr, 0, data, int(0), from as u32), 0);
                        b.push(i(Op::Copy, Ty::None, 0, slots[s], a, int(32).0), 0);
                    }
                    2 => {
                        // Half of it from one step further on.
                        let to = b.push(i(Op::Offset, Ty::Ptr, 0, slots[s], int(0), 8), 0);
                        let a = b.push(i(Op::Offset, Ty::Ptr, 0, data, int(0), froms[s] as u32 + 8 * r.next(2) as u32), 0);
                        b.push(i(Op::Copy, Ty::None, 0, to, a, int(16).0), 0);
                    }
                    _ => {
                        b.push(i(Op::Copy, Ty::None, Mem::OVERLAP, p, slots[s], int(32).0), 0);
                    }
                }
                continue;
            }
            0 | 1 => {
                let ty = [Ty::I8, Ty::I16, Ty::I32, Ty::I64, Ty::Ptr][r.next(5)];
                // Mostly not across an address.
                let at = if ty == Ty::Ptr { [16, 40, 0, 56][r.next(4)] } else { at.min(16 - ty.bytes() as i64) + 32 * r.next(2) as i64 * (ty == Ty::I8) as i64 };
                let at = if ty != Ty::Ptr && (16..24).contains(&at) { 0 } else { at };
                let v = b.push(i(Op::Load, ty, 0, from, NONE, at as u32), 0);
                match ty {
                    Ty::Ptr if from == data && at == 16 => {
                        let l = b.add_list(&[]);
                        b.push(i(Op::Call, Ty::I64, 0, v, plain, l), 0)
                    }
                    Ty::Ptr if from == data && at == 40 => b.push(i(Op::Load, Ty::I64, 0, v, NONE, 0), 0),
                    Ty::I64 => v,
                    Ty::Ptr => b.push(i(Op::Bits, Ty::I64, 0, v, NONE, Ty::Ptr as u32), 0),
                    _ => b.push(i(Op::ZExt, Ty::I64, 0, v, NONE, ty as u32), 0),
                }
            }
            2 => {
                let to = [other, p][r.next(2)];
                b.push(i(Op::Store, [Ty::I8, Ty::I64][r.next(2)], 0, to, int(at), at as u32), 0);
                continue;
            }
            _ => {
                let n = r.next(41) as i64;
                let from2 = [data, other, p, p][r.next(4)];
                let a = b.push(i(Op::Offset, Ty::Ptr, 0, from, int(0), at as u32 + 60), 0);
                let c = b.push(i(Op::Offset, Ty::Ptr, 0, from2, int(r.next(3) as i64), 60 + r.next(20) as u32), 0);
                let l = b.add_list(&[a.0, c.0, int(n).0]);
                let v = b.push(i(Op::Call, Ty::I32, 0, memcmp, compare, l), 0);
                if r.next(4) == 0 {
                    // The order counts.
                    let v = b.push(i(Op::Cmp, Ty::I32, Cond::SLt as u16, v, int(0), 0), 0);
                    b.push(i(Op::ZExt, Ty::I64, 0, v, NONE, Ty::I8 as u32), 0)
                } else {
                    let v = b.push(i(Op::Cmp, Ty::I32, [Cond::Eq, Cond::Ne][r.next(2)] as u16, v, int(0), 0), 0);
                    b.push(i(Op::ZExt, Ty::I64, 0, v, NONE, Ty::I8 as u32), 0)
                }
            }
        };
        let m = b.push(i(Op::Mul, Ty::I64, 0, sum, int(31), 0), 0);
        sum = b.push(i(Op::Add, Ty::I64, 0, m, v, 0), 0);
    }
    let l = b.add_list(&[sum.0]);
    b.push(i(Op::Return, Ty::None, 0, NONE, NONE, l), 0);
    b.end();
    b
}
fn observe(b: &Body, bytes: &[u8], other: &[u8], mine: &[u8]) -> Result<(End, Vec<u8>, usize), String> {
    let mut m = Memory::default();
    let at = m.add(mine.iter().map(|&x| Some(x)).collect());
    assert_eq!(at, ARGUMENT);
    let d = m.add(bytes.iter().map(|&x| Some(x)).collect());
    let o = m.add(other.iter().map(|&x| Some(x)).collect());
    for (k, s, add) in PLACES {
        let to = match s { 5 => 0, 0 => d, 2 => o, s => 0x7000_0000 + s as u64 };
        m.write(d + k as u64, 8, to.wrapping_add(add as u64))?;
    }
    let mut a = Around1 { at: [d, o], calls: vec![] };
    let end = run_in(b, &[7, at], &mut m, &mut a, &mut 10_000)?;
    let mut all: Vec<u8> = m.at(at, 128)?.iter().map(|x| x.unwrap()).collect();
    all.extend(m.at(o, 128)?.iter().map(|x| x.unwrap()));
    Ok((end, all, a.calls.iter().filter(|&&c| c == 1).count()))
}

static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn constants_and_comparisons_do_the_same() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    all();
}
#[cfg(feature = "plant")]
#[test]
fn planted_mistakes_are_found() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let set = |k| opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
    for k in [15, 16, 17, 30, 171] {
        set(k);
        let found = std::panic::catch_unwind(all).is_err();
        set(0);
        assert!(found, "missed {k}");
    }
}
fn all() {
    let (mut before, mut after, mut ran) = (0, 0, 0);
    for s in 0..60_000u64 {
        let mut r = Rng(s * 0x9e37_79b9 + 11);
        let b = body(&mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        // Few different bytes, so that pieces are often equal.
        let mut fill = |same: u64| -> Vec<u8> { (0..128u64).map(|k| if r.next(60) as u64 == same { 1 } else { (k % 2) as u8 * 200 }).collect() };
        let (bytes, other, mine) = (fill(1), fill(2), fill(3));
        let Ok(want) = observe(&b, &bytes, &other, &mine) else { continue };
        let mut o = opt::Opt::default();
        let mut known = bytes.clone();
        PLACES.iter().for_each(|p| known[p.0 as usize..][..8].fill(0));
        let data = std::sync::Arc::make_mut(&mut o.walk.data);
        data.add(0, &known, &PLACES, 8);
        data.compares(1);
        data.weak(5);
        let mut c = b.clone();
        o.run(&mut c);
        verify_final(&c).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
        let have = observe(&c, &bytes, &other, &mine).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
        assert_eq!((&have.0, &have.1), (&want.0, &want.1), "seed {s}\n{}\n=====\n{}", write(&b), write(&c));
        (before, after, ran) = (before + want.2, after + have.2, ran + 1);
    }
    println!("{ran} bodies, calls of memcmp {before} -> {after}");
    assert!(ran > 50_000 && after * 2 < before);
}
