//! A pass may not change what a function does: end, memory, and every call to the outside.
use form::random::{Rng, runnable, runnable_with};
use form::run::{ARGUMENT, End, run};
use form::text::write;
use form::verify::verify_final;
use form::*;

type Seen = (End, Vec<u8>, Vec<(u64, Vec<u64>)>);
fn observe(b: &Body, seed: u64) -> Result<Seen, String> {
    let mut r = Rng(seed * 77 + 5);
    let mut memory: Vec<u8> = (0..256).map(|_| r.next(256) as u8).collect();
    let x = match seed % 4 {
        0 => seed,
        1 => (seed as i64).wrapping_neg() as u64,
        _ => r.next(usize::MAX) as u64,
    };
    let mut calls = Vec::new();
    let mut outside = |f: u64, a: &[u64]| {
        calls.push((f, a.to_vec()));
        let h = a.iter().fold(f + calls.len() as u64, |h, &v| (h ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(23));
        if f == 3 && h % 3 == 0 { Err(h | 1) } else { Ok([h, 0]) }
    };
    let end = run(b, &[x, ARGUMENT], &mut memory, &mut outside, 1 << 22)?;
    Ok((end, memory, calls))
}

/// Moves values into slots, as a front end without joins does it: several in one slot, in pieces, through a copy of the slot.
fn spill(b: &Body, r: &mut Rng) -> Body {
    let mut out = Body { consts: b.consts.clone(), syms: b.syms.clone(), slots: b.slots.clone(), types: b.types.clone(), sigs: b.sigs.clone(), args: b.args.clone(), needs: b.needs, ..Body::default() };
    let none = Ref::NONE;
    let int = |v: i64| Ref::int(v).unwrap();
    let i = |op, ty, a, b, c| Inst { op, ty, aux: 0, a, b, c };
    // Blocks that one jump enters twice keep their parameters, and so do results of calls and exceptions.
    let mut keep: Vec<bool> = b.blocks.iter().map(|q| q.landing != 0).collect();
    keep[0] = true;
    for q in &b.blocks {
        let mut seen = vec![];
        b.edges(&b.insts[q.end as usize - 1], |to, _, before, _| {
            keep[to as usize] |= before > 0 || seen.contains(&to);
            seen.push(to);
        });
    }
    // By value: slot, offset. A shadow of a slot is the next one.
    let mut home = vec![None; b.insts.len()];
    let (mut slot, mut used) = (0u32, 64u64);
    let mut shadow = vec![];
    for (k, q) in b.blocks.iter().enumerate() {
        for v in q.start..q.end {
            let x = b.insts[v as usize];
            let param = v < q.start + q.params as u32;
            let ty = x.result();
            let fits = ty != Ty::None && !(param && keep[k]) && x.op != Op::SlotAddr && x.op != Op::Param || param && !keep[k];
            if !fits || r.next(3) == 0 {
                continue;
            }
            let n = ty.bytes() as u64;
            let at = if r.next(8) == 0 { used } else { used.next_multiple_of(n) };
            if at + n > 40 || r.next(4) == 0 {
                slot = out.slots.len() as u32;
                let s = Slot { size: Const::Bits(40), align: Const::Bits(16) };
                out.slots.extend([s, s]);
                shadow.push(slot);
                used = n;
                home[v as usize] = Some((slot, 0));
            } else {
                home[v as usize] = Some((slot, at as u32));
                used = at + n;
            }
        }
    }
    let mut map = vec![none; b.insts.len()];
    let mut address = std::collections::HashMap::new();
    // Defined in this block already: use the value itself now and then.
    for (k, q) in b.blocks.iter().enumerate() {
        out.begin(q.cold != 0, q.landing != 0);
        let mut here = vec![];
        let store = |out: &mut Body, address: &std::collections::HashMap<u32, Ref>, (s, o): (u32, u32), ty: Ty, x: Ref, r: &mut Rng| {
            let a = address[&s];
            if ty == Ty::I64 && r.next(4) == 0 {
                let l = out.push(i(Op::Trunc, Ty::I32, x, none, Ty::I64 as u32), 0);
                let h = out.push(i(Op::LShr, Ty::I64, x, int(32), 0), 0);
                let h = out.push(i(Op::Trunc, Ty::I32, h, none, Ty::I64 as u32), 0);
                out.push(i(Op::Store, Ty::I32, a, h, o + 4), 0);
                out.push(i(Op::Store, Ty::I32, a, l, o), 0);
            } else {
                let a = out.push(i(Op::Offset, Ty::Ptr, a, int(o as i64), 0), 0);
                out.push(i(Op::Store, ty, a, x, 0), 0);
            }
        };
        let load = |out: &mut Body, address: &std::collections::HashMap<u32, Ref>, (s, o): (u32, u32), ty: Ty, r: &mut Rng| {
            let mut a = address[&s];
            if r.next(3) == 0 {
                // Through the shadow; the range may cut other values of the slot in two.
                let from = r.next(o as usize + 1) as u32;
                let to = o + ty.bytes() + r.next((40 - o - ty.bytes()) as usize + 1) as u32;
                let x = out.push(i(Op::Offset, Ty::Ptr, a, int(0), from), 0);
                a = address[&(s + 1)];
                let y = out.push(i(Op::Offset, Ty::Ptr, a, int(from as i64), 0), 0);
                out.push(i(Op::Copy, Ty::None, y, x, int((to - from) as i64).0), 0);
            }
            if ty == Ty::I32 && r.next(4) == 0 {
                let l = out.push(i(Op::Load, Ty::I16, a, none, o), 0);
                let h = out.push(i(Op::Load, Ty::I16, a, none, o + 2), 0);
                let l = out.push(i(Op::ZExt, Ty::I32, l, none, Ty::I16 as u32), 0);
                let h = out.push(i(Op::ZExt, Ty::I32, h, none, Ty::I16 as u32), 0);
                let h = out.push(i(Op::Shl, Ty::I32, h, int(16), 0), 0);
                return out.push(i(Op::Or, Ty::I32, l, h, 0), 0);
            }
            out.push(i(Op::Load, ty, a, none, o), 0)
        };
        let mut first = true;
        let mut wait: Option<(u32, Ref)> = None;
        for v in q.start..q.end {
            let x = b.insts[v as usize];
            let param = v < q.start + q.params as u32;
            if param && !keep[k] && home[v as usize].is_some() {
                continue;
            }
            if x.op != Op::Second && let Some((v, x)) = wait.take() {
                store(&mut out, &address, home[v as usize].unwrap(), b.insts[v as usize].result(), x, r);
            }
            if !param && first {
                first = false;
                if k == 0 {
                    for s in b.slots.len()..out.slots.len() {
                        let a = out.push(i(Op::SlotAddr, Ty::Ptr, none, none, s as u32), 0);
                        address.insert(s as u32, a);
                    }
                    for s in b.slots.len()..out.slots.len() {
                        out.push(i(Op::Set, Ty::None, address[&(s as u32)], int(r.next(200) as i64), int(40).0), 0);
                    }
                }
            }
            let get = |out: &mut Body, x: Ref, r: &mut Rng| match x.kind() {
                Kind::Value(d) => match home[d as usize] {
                    Some(h) if !here.contains(&d) || r.next(3) == 0 => load(out, &address, h, b.insts[d as usize].result(), r),
                    _ => map[d as usize],
                },
                _ => x,
            };
            let mut y = x;
            let [p, s, t] = x.op.operands();
            if x.op == Op::Second {
                y.a = map[v as usize - 1];
            } else {
                if p {
                    y.a = get(&mut out, x.a, r);
                }
                if s {
                    y.b = if x.op == Op::Vec && x.a == x.b { y.a } else { get(&mut out, x.b, r) };
                }
                if t {
                    y.c = get(&mut out, Ref(x.c), r).0;
                }
            }
            if x.op.has_list() {
                let mut l = b.list(x.c).to_vec();
                b.list_operands(&x, |w| l[w] = get(&mut out, Ref(l[w]), r).0);
                // Arguments for parameters that moved are stored before the jump.
                let mut new = vec![];
                let mut w = if x.op == Op::Invoke { 1 + l[0] as usize } else { 0 };
                if matches!(x.op, Op::Invoke | Op::Jump | Op::Branch | Op::Switch) {
                    new.extend_from_slice(&l[..w]);
                    let from = w;
                    while w < l.len() {
                        if x.op == Op::Switch && w > from {
                            new.push(l[w]);
                            w += 1;
                        }
                        let (to, n) = (l[w] as usize, l[w + 1] as usize);
                        let at = new.len() + 1;
                        new.extend([to as u32, 0]);
                        for j in 0..n {
                            let q = b.blocks[to];
                            let param = q.start as usize + (q.params as usize - n) + j;
                            match home[param] {
                                Some(h) if !keep[to] => store(&mut out, &address, h, b.insts[param].ty, Ref(l[w + 2 + j]), r),
                                _ => {
                                    new.push(l[w + 2 + j]);
                                    new[at] += 1;
                                }
                            }
                        }
                        w += 2 + n;
                    }
                    l = new;
                }
                y.c = out.add_list(&l);
            }
            map[v as usize] = out.push(y, 0);
            if home[v as usize].is_some() {
                here.push(v);
                if x.op.has_second() {
                    wait = Some((v, map[v as usize]));
                } else {
                    store(&mut out, &address, home[v as usize].unwrap(), x.result(), map[v as usize], r);
                }
            }
        }
        out.end();
    }
    out
}

#[test]
fn random_functions_do_the_same() {
    let mut o = opt::Opt::default();
    let (mut slots, mut left, mut memory, mut memory_left) = (0, 0, 0, 0);
    let touches = |b: &Body| b.insts.iter().filter(|i| matches!(i.op, Op::Load | Op::Store | Op::Copy)).count();
    let from = std::env::var("FROM").map_or(1, |v| v.parse().unwrap());
    for s in from..from + 20_000u64 {
        let mut b = Body::default();
        let needs = if s % 3 == 0 { u32::MAX >> 1 } else { 0 };
        runnable_with(&mut Rng(s * 0x9e37_79b9 + 3), 20 + (s as usize * 7) % 300, &mut b, needs);
        if s % 8 != 0 {
            b = spill(&b, &mut Rng(s + 11));
            verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        }
        if s % 2 == 0 {
            // The body of an inner loop may stand behind the jump back of the outer one.
            let (mut r, from) = (Rng(s + 5), b.clone());
            opt::thread::layout_by(&from, &mut b, &mut |to| (1..to.len()).rev().for_each(|k| to.swap(k, r.next(k + 1) as usize)));
            verify_final(&b).unwrap_or_else(|e| panic!("another order, seed {s}: {e}\n{}", write(&b)));
        }
        let mut c = b.clone();
        o.run(&mut c);
        verify_final(&c).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
        for input in 0..4 {
            let want = observe(&b, s * 4 + input).unwrap();
            let have = observe(&c, s * 4 + input);
            assert!(have.as_ref() == Ok(&want), "seed {s} input {input}: {want:?}\nnow {have:?}\n{}\n=====\n{}", write(&b), write(&c));
        }
        (slots, left) = (slots + b.slots.len(), left + c.slots.len());
        (memory, memory_left) = (memory + touches(&b), memory_left + touches(&c));
    }
    println!("slots {slots} -> {left}, accesses {memory} -> {memory_left}, refused for size {}", o.slots.refused_size);
    assert!(left * 2 < slots);
}

/// Once wrong: an inner loop's body stands behind the jump back of the outer loop, and its store was not seen at the outer loop's start.
#[test]
fn a_loop_writes_behind_its_last_jump_back() {
    let i = |op, ty, aux, a, b, c| Inst { op, ty, aux, a, b, c };
    let none = Ref::NONE;
    let int = |v: i64| Ref::int(v).unwrap();
    let mut like = Body::default();
    runnable(&mut Rng(1), 20, &mut like);
    let mut b = Body { sigs: like.sigs.clone(), args: like.args.clone(), ..Body::default() };
    b.begin(false, false);
    b.push(i(Op::Param, Ty::I64, 0, none, none, 0), 0);
    let p = b.push(i(Op::Param, Ty::Ptr, 0, none, none, 0), 0);
    b.push(i(Op::Store, Ty::I64, 0, p, int(5), 0), 0);
    let c = b.add_list(&[1, 1, int(0).0]);
    b.push(i(Op::Jump, Ty::None, 0, none, none, c), 0);
    b.end();
    // Outer loop: adds what the inner one stored.
    b.begin(false, false);
    let n = b.push(i(Op::Param, Ty::I64, 0, none, none, 0), 0);
    let x = b.push(i(Op::Load, Ty::I64, 0, p, none, 0), 0);
    let c = b.add_list(&[2, 1, int(0).0]);
    b.push(i(Op::Jump, Ty::None, 0, none, none, c), 0);
    b.end();
    // Inner loop's test.
    b.begin(false, false);
    let k = b.push(i(Op::Param, Ty::I64, 0, none, none, 0), 0);
    let q = b.push(i(Op::Cmp, Ty::I64, Cond::ULt as u16, k, int(3), 0), 0);
    let c = b.add_list(&[4, 0, 3, 0]);
    b.push(i(Op::Branch, Ty::None, 0, q, none, c), 0);
    b.end();
    // The outer jump back, or the end.
    b.begin(false, false);
    let m = b.push(i(Op::Add, Ty::I64, 0, n, int(1), 0), 0);
    let q = b.push(i(Op::Cmp, Ty::I64, Cond::ULt as u16, m, int(4), 0), 0);
    let c = b.add_list(&[1, 1, m.0, 5, 0]);
    b.push(i(Op::Branch, Ty::None, 0, q, none, c), 0);
    b.end();
    // The inner body.
    b.begin(false, false);
    let y = b.push(i(Op::Add, Ty::I64, 0, k, int(20), 0), 0);
    b.push(i(Op::Store, Ty::I64, 0, p, y, 0), 0);
    let k = b.push(i(Op::Add, Ty::I64, 0, k, int(1), 0), 0);
    let c = b.add_list(&[2, 1, k.0]);
    b.push(i(Op::Jump, Ty::None, 0, none, none, c), 0);
    b.end();
    b.begin(false, false);
    let c = b.add_list(&[x.0]);
    b.push(i(Op::Return, Ty::None, 0, none, none, c), 0);
    b.end();
    verify_final(&b).unwrap();
    let want = observe(&b, 3).unwrap();
    let (mut walk, mut c) = (opt::walk::Walk::default(), b.clone());
    walk.run(&mut c, &mut Body::default());
    assert_eq!(observe(&c, 3).as_ref(), Ok(&want), "{}", write(&c));
    opt::Opt::default().run(&mut b);
    assert_eq!(observe(&b, 3), Ok(want), "{}", write(&b));
}

/// A search over all earlier ends per way made this quadratic: 31 ms for 16,000 ways.
#[test]
fn a_switch_with_many_ways_is_read_once() {
    let time = |n: u32| {
        let i = |op, ty, a, c| Inst { op, ty, aux: 0, a, b: Ref::NONE, c };
        let mut like = Body::default();
        runnable(&mut Rng(1), 20, &mut like);
        let mut b = Body { sigs: like.sigs.clone(), args: like.args.clone(), ..Body::default() };
        b.begin(false, false);
        let x = b.push(i(Op::Param, Ty::I64, Ref::NONE, 0), 0);
        b.push(i(Op::Param, Ty::Ptr, Ref::NONE, 0), 0);
        let mut l = vec![1, 0];
        (1..n).for_each(|k| l.extend([Ref::int(k as i64).unwrap().0, 1 + k, 0]));
        let l = b.add_list(&l);
        b.push(i(Op::Switch, Ty::I64, x, l), 0);
        b.end();
        for k in 0..n {
            b.begin(false, false);
            let y = b.push(Inst { op: Op::Add, ty: Ty::I64, aux: 0, a: x, b: Ref::int(k as i64).unwrap(), c: 0 }, 0);
            let l = b.add_list(&[y.0]);
            b.push(i(Op::Return, Ty::None, Ref::NONE, l), 0);
            b.end();
        }
        form::verify::verify_final(&b).unwrap();
        let mut o = opt::Opt::default();
        (0..5).map(|_| {
            let mut c = b.clone();
            let t = std::time::Instant::now();
            o.walk.run(&mut c, &mut Body::default());
            let t = t.elapsed();
            form::verify::verify_final(&c).unwrap();
            t
        }).min().unwrap()
    };
    let (small, large) = (time(2000), time(16000));
    println!("2,000 ways {small:?}, 16,000 ways {large:?}");
    assert!(large < small * 20);
}

/// Blocks, counts and values are all numbers in one list, so the list of a branch can fall into two equal halves although its ways
/// differ. It became a jump (found by worker 203).
#[test]
fn equal_halves_are_not_equal_ways() {
    let none = Ref::NONE;
    let int = |v: i64| Ref::int(v).unwrap();
    for (list, params, last) in [(&[3, 2, 0, 3, 1, 0][..], 4, 2), (&[1, 0, 4, 4, 2, 0, 4, 4][..], 5, 4)] {
        let mut b = Body::default();
        let arg = Arg { ty: Ty::I64, how: How::Plain, align: 0, size: 0, flags: 0 };
        b.add_sig(Conv::Rust, 0, &vec![arg; params], &[arg]);
        let returns = |b: &mut Body, x: Ref| {
            let l = b.add_list(&[x.0]);
            b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: none, b: none, c: l }, 0);
            b.end();
            b.begin(false, false);
        };
        b.begin(false, false);
        for k in 0..params as u32 {
            b.push(Inst { op: Op::Param, ty: Ty::I64, aux: 0, a: none, b: none, c: k }, 0);
        }
        let c = b.push(Inst { op: Op::Cmp, ty: Ty::I64, aux: Cond::Eq as u16, a: Ref::value(0), b: int(0), c: 0 }, 0);
        let l = b.add_list(list);
        b.push(Inst { op: Op::Branch, ty: Ty::None, aux: 0, a: c, b: none, c: l }, 0);
        b.end();
        b.begin(false, false);
        let l = b.add_list(&[2, 0]);
        b.push(Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: none, b: none, c: l }, 0);
        b.end();
        b.begin(false, false);
        if last == 4 {
            let c = b.push(Inst { op: Op::Cmp, ty: Ty::I64, aux: Cond::Eq as u16, a: Ref::value(1), b: int(0), c: 0 }, 0);
            let l = b.add_list(&[3, 0, 4, 4, 1, 1, 1, 1]);
            b.push(Inst { op: Op::Branch, ty: Ty::None, aux: 0, a: c, b: none, c: l }, 0);
            b.end();
            b.begin(false, false);
        }
        returns(&mut b, int(1000));
        let p: Vec<Ref> = (0..last).map(|k| b.push(Inst { op: Op::Param, ty: Ty::I64, aux: 0, a: none, b: none, c: k }, 0)).collect();
        let x = p.iter().skip(1).fold(p[0], |x, &y| {
            let x = b.push(Inst { op: Op::Mul, ty: Ty::I64, aux: 0, a: x, b: int(10), c: 0 }, 0);
            b.push(Inst { op: Op::Add, ty: Ty::I64, aux: 0, a: x, b: y, c: 0 }, 0)
        });
        returns(&mut b, x);
        b.blocks.pop();
        verify_final(&b).unwrap_or_else(|e| panic!("{e}\n{}", write(&b)));
        let mut c = b.clone();
        opt::Opt::default().run(&mut c);
        verify_final(&c).unwrap_or_else(|e| panic!("{e}\n{}", write(&c)));
        for x in 0..4 {
            let args: Vec<u64> = (0..params as u64).map(|k| if k < 2 { x >> k & 1 } else { k }).collect();
            let see = |b: &Body| run(b, &args, &mut [0; 8], &mut |_, _| Ok([0, 0]), 1000);
            assert_eq!(see(&b), see(&c), "{}\n=====\n{}", write(&b), write(&c));
        }
    }
}

/// Small ones find what large ones hide: once, 32 bits from a vector of 32 bytes were taken for 16.
#[test]
fn small_functions_with_vectors_do_the_same() {
    let mut o = opt::Opt::default();
    for size in [8, 12, 16, 25, 40, 80] {
        for s in 0..15_000u64 {
            let mut b = Body::default();
            runnable_with(&mut Rng(s * 0x9e37_79b9 + 3 + size as u64), size, &mut b, u32::MAX >> 1);
            let mut c = b.clone();
            o.run(&mut c);
            verify_final(&c).unwrap_or_else(|e| panic!("size {size}, seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
            for input in 0..3 {
                assert!(observe(&b, s + input) == observe(&c, s + input), "size {size}, seed {s}\n{}\n=====\n{}", write(&b), write(&c));
            }
        }
    }
}
