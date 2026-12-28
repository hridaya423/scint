//! Switches between constants, against the interpreter.
use form::random::Rng;
use form::run::{Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
struct Tables(Vec<u64>);
impl Around for Tables {
    fn symbol(&mut self, s: u64) -> Result<u64, String> {
        Ok(if s >= 100 { self.0[s as usize - 100] } else { 0x7000_0000 + s * 16 })
    }
    fn call(&mut self, _: &mut Memory, _: Callee, _: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        Err("nobody is called".into())
    }
}
fn i(op: Op, ty: Ty, aux: u16, a: Ref, b: Ref, c: u32) -> Inst {
    Inst { op, ty, aux, a, b, c }
}

/// `fn(x, y)`: one or two switches on `x`, whose ways return constants or go on with them. Gives the values of `x` worth a try.
fn body(r: &mut Rng) -> (Body, Vec<u64>) {
    let mut b = Body::default();
    let ty = [Ty::I8, Ty::I16, Ty::I32, Ty::I64][r.next(4)];
    let kinds = [Ty::I8, Ty::I16, Ty::I32, Ty::I64, Ty::Ptr, Ty::F32, Ty::F64];
    let types = [kinds[r.next(7)], kinds[r.next(7)]];
    let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(ty), arg(types[1])], &types.map(arg));
    let low = if ty == Ty::I64 { u64::MAX } else { (1 << (8 * ty.bytes())) - 1 };
    let returns = r.next(3) == 0;
    let first = [0, 1, r.next(9) as u64, 0u64.wrapping_sub(3), low / 2 - 2, r.next(1 << 20) as u64][r.next(6)] & low;
    let shapes = [0, 1].map(|_| r.next(6));
    let base = r.next(1000) as u64;
    // What a way chooses for column `c`.
    let value = |b: &mut Body, r: &mut Rng, c: usize, k: u64| -> u32 {
        let ty = types[c];
        let v = match shapes[c] {
            0 => base,
            1 => base + k,
            2 => r.next(2) as u64,
            3 => r.next(200) as u64,
            _ if ty == Ty::Ptr => return b.sym(Sym::Global(r.next(5) as u64)).0,
            4 => r.next(1 << 17) as u64,
            _ => (r.next(1 << 20) as u64) << 40 | 7,
        };
        match ty {
            Ty::F64 => b.constant(Const::Bits((v as f64).to_bits())).0,
            Ty::F32 => b.constant(Const::Bits((v as f32).to_bits() as u64)).0,
            _ => {
                let s = 64 - 8 * ty.bytes();
                b.int((v << s) as i64 >> s).0
            }
        }
    };
    let mut cases = vec![];
    let mut k = 0;
    let gaps = r.next(3) == 0;
    for _ in 0..3 + r.next(40) {
        cases.push(k);
        k += 1 + if gaps { r.next(3) as u64 } else { 0 };
    }
    let cases: Vec<u64> = cases.into_iter().filter(|k| *k <= low).collect();
    // Blocks: 0 the switch, 1 where all meet, 2 for all others, then one per way if they return.
    let other = r.next(4);
    b.begin(false, false);
    let x = b.push(i(Op::Param, ty, 0, NONE, NONE, 0), 0);
    let y = b.push(i(Op::Param, types[1], 0, NONE, NONE, 1), 0);
    let mut l = match other {
        // Others go to the same place, now and then with something that is no constant.
        0 | 1 if !returns => {
            let a = value(&mut b, r, 0, 99);
            let c = if other == 0 { y.0 } else { value(&mut b, r, 1, 99) };
            vec![1, 2, a, c]
        }
        _ => vec![2, 0],
    };
    let mut order = cases.clone();
    (1..order.len()).rev().for_each(|k| order.swap(k, r.next(k + 1)));
    let mut ways = vec![];
    let odd = r.next(12) == 0;
    for (n, &k) in order.iter().enumerate() {
        let s = 64 - 8 * ty.bytes();
        l.push(b.int((first.wrapping_add(k) << s) as i64 >> s).0);
        let v = [value(&mut b, r, 0, k), if odd && n == 1 { y.0 } else { value(&mut b, r, 1, k) }];
        if returns {
            l.extend([3 + n as u32, 0]);
            ways.push(v);
        } else {
            l.extend([1, 2, v[0], v[1]]);
        }
    }
    let l = b.add_list(&l);
    b.push(i(Op::Switch, ty, 0, x, NONE, l), 0);
    b.end();
    // A block that nobody reaches is not allowed, so without use it becomes the one for all others.
    let uses = |b: &Body, t: u32| {
        let mut n = 0;
        b.edges(&b.insts[b.blocks[0].end as usize - 1], |to, _, _, _| n += (to == t) as u32);
        n
    };
    let meet = uses(&b, 1) > 0;
    let rest = uses(&b, 2) > 0;
    if meet {
        b.begin(false, false);
        let p = types.map(|t| b.push(i(Op::Param, t, 0, NONE, NONE, 0), 0));
        let v = b.insts.len() - 1;
        b.insts[v].c = 1;
        let l = b.add_list(&p.map(|p| p.0));
        b.push(i(Op::Return, Ty::None, 0, NONE, NONE, l), 0);
        b.end();
    }
    if rest {
        b.begin(false, false);
        if other == 3 {
            b.push(i(Op::Never, Ty::None, 0, NONE, NONE, 0), 0);
        } else {
            let v = [value(&mut b, r, 0, 77), value(&mut b, r, 1, 77)];
            let l = b.add_list(&v);
            b.push(i(Op::Return, Ty::None, 0, NONE, NONE, l), 0);
        }
        b.end();
    }
    for v in ways {
        b.begin(false, false);
        let l = b.add_list(&v);
        b.push(i(Op::Return, Ty::None, 0, NONE, NONE, l), 0);
        b.end();
    }
    // Close the gaps in the numbers.
    let shift = |t: u32| if t == 0 { 0 } else { t - (t > 1 && !meet) as u32 - (t > 2 && !rest) as u32 };
    let end = b.insts[b.blocks[0].end as usize - 1];
    let mut at = vec![];
    b.list_blocks(&end, |k| at.push(end.c as usize + 1 + k));
    at.into_iter().for_each(|k| b.lists[k] = shift(b.lists[k]));
    let mut tries: Vec<u64> = (0..k + 3).map(|k| first.wrapping_add(k).wrapping_sub(1) & low).collect();
    tries.extend([0, low, low / 2, low / 2 + 1]);
    (b, tries)
}
fn observe(b: &Body, args: &[u64], made: &[opt::table::Table]) -> Result<End, String> {
    let mut m = Memory::default();
    let mut at = vec![];
    for t in made {
        let a = m.add(t.bytes.iter().map(|&x| Some(x)).collect());
        for &(o, s) in &t.places {
            m.write(a + o as u64, 8, 0x7000_0000 + s * 16)?;
        }
        at.push(a);
    }
    run_in(b, args, &mut m, &mut Tables(at), &mut 1000)
}

static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn tables_do_the_same() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    all();
}
#[cfg(feature = "plant")]
#[test]
fn planted_mistakes_are_found() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let set = |k| opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
    for k in 18..=20 {
        set(k);
        let found = std::panic::catch_unwind(all).is_err();
        set(0);
        assert!(found, "missed {k}");
    }
}
fn all() {
    let (mut changed, mut ran, mut bytes) = (0, 0, 0);
    for s in 0..20_000u64 {
        let mut r = Rng(s * 0x9e37_79b9 + 5);
        let (b, tries) = body(&mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let (mut c, mut out, mut made) = (b.clone(), Body::default(), vec![]);
        if !opt::table::tables(&mut c, &mut out, 100, &mut made) {
            continue;
        }
        verify_final(&c).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
        assert!(!c.insts.iter().any(|i| i.op == Op::Switch));
        for &x in &tries {
            let Ok(want) = observe(&b, &[x, 42], &[]) else { continue };
            let have = observe(&c, &[x, 42], &made).unwrap_or_else(|e| panic!("seed {s}, {x}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
            assert_eq!(have, want, "seed {s}, {x}\n{}\n=====\n{}", write(&b), write(&c));
            ran += 1;
        }
        changed += 1;
        bytes += made.iter().map(|t| t.bytes.len()).sum::<usize>();
    }
    println!("{changed} of 20000 bodies changed, {ran} runs, {bytes} bytes of tables");
    assert!(changed > 10_000);
}
