use form::{draft::Draft, random::*, run::*, text::*, verify::{verify, verify_final}, *};

fn some(seed: u64, template: bool) -> Body {
    let mut r = Rng(seed * 0x9e37_79b9 + 1);
    let mut b = Body::default();
    let size = 5 + r.next(120);
    body(&mut r, size, template, &mut b);
    b
}
fn copy(b: &Body) -> Body {
    let mut o = Body::default();
    b.copy_into(&mut o, &mut Vec::new(), &mut Vec::new(), |_, i| i);
    o
}

#[test]
fn text_and_back() {
    for s in 0..2000 {
        let b = some(s, s % 2 == 0);
        let t = write(&b);
        verify(&b).unwrap_or_else(|e| panic!("seed {s}: {e}\n{t}"));
        let c = read(&t).unwrap_or_else(|e| panic!("seed {s}: {e}\n{t}"));
        assert_eq!(write(&c), t);
        assert_eq!(c.hash(), b.hash(), "seed {s}");
        verify(&c).unwrap();
    }
}

#[test]
fn copies_stay_valid_and_settle() {
    for s in 0..2000 {
        let mut b = some(s, true);
        let mut n = b.insts.len();
        loop {
            b = copy(&b);
            verify(&b).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}", write(&b)));
            if b.insts.len() == n {
                break;
            }
            n = b.insts.len();
        }
        assert_eq!(copy(&b), b);
    }
}

#[test]
fn replaced_value_is_gone_everywhere() {
    for s in 0..2000 {
        let mut b = some(s, false);
        let pick = |b: &Body| b.insts.iter().position(|i| matches!(i.op, Op::Add | Op::Xor | Op::Mul));
        let Some(v) = pick(&b) else { continue };
        b.insts[v].aux = 77;
        b.replace(v as u32, Ref::int(5).unwrap());
        verify(&b).unwrap();
        let c = copy(&b);
        verify(&c).unwrap();
        assert!(c.insts.iter().all(|i| i.op != Op::Same && i.aux != 77));
    }
}

#[test]
fn filled_copy_has_no_questions() {
    for s in 0..500 {
        let mut b = some(s, true);
        b.fill(&Fill { types: &[(24, 8, 24)], known: &[7], method: &|t, m| 100 + (t * 10 + m) as u64, drop: &|t| 200 + t as u64 });
        assert!(!b.is_template());
        verify(&b).unwrap();
        assert!(!write(&b).contains("size:"));
        assert!(!write(&b).contains("param:"));
    }
}

/// A stand-in for the real layouts: the type is 24 bytes, its tag the byte at 0, and it needs no drop.
#[test]
fn typed_operations_are_expanded_by_a_copy() {
    let mut refused = 0;
    for s in 0..500 {
        let mut b = some(s, true);
        b.fill(&Fill { types: &[(24, 8, 24)], known: &[7], method: &|t, m| (t + m) as u64, drop: &|t| t as u64 });
        let typed = b.insts.iter().any(|i| i.op.typed());
        assert_eq!(verify_final(&b).is_err(), typed, "seed {s}");
        refused += typed as u32;
        let mut o = Body::default();
        b.copy_into(&mut o, &mut Vec::new(), &mut Vec::new(), |o, i| match i.op {
            // Three instructions for one, as for a tag kept in an unused value.
            Op::TagOf => {
                let v = o.push(Inst { op: Op::Load, c: 0, ..i }, 0);
                let c = o.push(Inst { op: Op::Cmp, ty: i.ty, aux: 0, a: v, b: Ref::int(0).unwrap(), c: 0 }, 0);
                Inst { op: Op::ZExt, a: c, c: Ty::I8 as u32, ..i }
            }
            Op::SetTag => Inst { op: Op::Store, ty: Ty::I64, c: 0, ..i },
            Op::Move => Inst { op: Op::Copy, c: Ref::int(24).unwrap().0, ..i },
            Op::DropVal => Inst { op: Op::Same, a: Ref::NONE, c: 0, ..i },
            _ => i,
        });
        let o = copy(&o);
        verify_final(&o).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}", write(&o)));
    }
    assert!(refused > 100);
}

/// Any single changed word must be refused, or give another hash.
#[test]
fn damage_is_seen() {
    let (mut refused, mut other) = (0, 0);
    for s in 0..3000 {
        let b = some(s, false);
        let mut r = Rng(s + 99);
        let mut d = b.clone();
        let k = r.next(d.insts.len());
        match r.next(6) {
            0 => d.insts[k].a = Ref::value(k as u32 + r.next(9) as u32),
            1 => d.insts[k].op = Op::ALL[r.next(Op::ALL.len())],
            2 => d.insts[k].c ^= 1 + r.next(63) as u32,
            3 => d.insts[k].ty = Ty::ALL[r.next(Ty::ALL.len())],
            4 => {
                let n = d.lists.len();
                d.lists[r.next(n)] ^= 1 + r.next(31) as u32
            }
            _ => {
                let n = d.blocks.len();
                d.blocks[r.next(n)].end ^= 1
            }
        }
        if d == b {
            continue;
        }
        match verify(&d) {
            Err(_) => refused += 1,
            Ok(()) => {
                other += 1;
                assert_ne!(d.hash(), b.hash(), "seed {s}");
                copy(&d);
            }
        }
    }
    println!("refused {refused}, valid but different {other}");
    assert!(refused > 1000);
}

#[test]
fn bad_text_is_refused() {
    for s in ["block 1", "v0 = add.i64 0 v0 v0 0 @1", "block 0\nv1 = never.none 0 _ _ 0 @1", "block 0\nv0 = nope.none 0 _ _ 0 @1", "const x", "sym drop"] {
        assert!(read(s).is_err(), "{s}");
    }
}

#[test]
fn a_watched_value_is_not_kept_alive() {
    let t = "sig rust 0 i64.plain.0.0 -> i64.plain.0.0\nblock 0\n  v0 = param.i64 0 _ _ 0 @1\n  v1 = add.i64 0 v0 1 0 @1\n  v2 = watch.none 0 v1 _ 5 @1\n  v3 = watch.none 0 v0 _ 6 @1\n  v4 = ret.none 0 _ _ [v0] @1\n";
    let b = read(t).unwrap();
    verify(&b).unwrap();
    let c = copy(&b);
    verify(&c).unwrap();
    assert!(write(&c).contains("v1 = watch.none 0 _ _ 5"), "{}", write(&c));
    assert!(write(&c).contains("v2 = watch.none 0 v0 _ 6") && c.insts.len() == 4);
}

#[test]
fn calls_must_fit_their_signature() {
    let t = "sym global:1\nsig rust 0 -> i64.plain.0.0\nsig c 0 i32.zext.0.0 ptr.stack.3.24 -> i64.plain.0.0\nslot 24 8\nblock 0\n  v0 = slot.ptr 0 _ _ 0 @1\n  v1 = call.i64 0 s0 1 [7,v0] @1\n  v2 = ret.none 0 _ _ [v1] @1\n";
    verify(&read(t).unwrap()).unwrap();
    for (a, z) in [("[7,v0]", "[7]"), ("[7,v0]", "[v0,v0]"), ("call.i64", "call.i32"), ("s0 1 [", "s0 2 ["), ("[v1]", "[]"), ("[v1]", "[v0]"), ("[7,v0]", "[7,v0,1]")] {
        assert!(verify(&read(&t.replacen(a, z, 1)).unwrap()).is_err(), "{a} to {z}");
    }
    // C's `...` changes nothing here: such a call has a signature with all its arguments.
    assert!(verify(&read(&t.replace("sig c 0", "sig c 1").replace("[7,v0]", "[7,v0,1]")).unwrap()).is_err());
}

/// Blocks in another order, filled in turns, give the same body.
#[test]
fn order_of_drafting_does_not_matter() {
    for s in 0..2000 {
        let b = some(s, s % 2 == 0);
        let make = |mix: bool| {
            let mut r = Rng(s + 7);
            let mut d = Draft::default();
            let n = b.blocks.len();
            let mut name: Vec<u32> = (0..n as u32).collect();
            if mix {
                (2..n).rev().for_each(|k| name.swap(k, 1 + r.next(k)));
            }
            let mut of = vec![0; n];
            name.iter().enumerate().for_each(|(k, &x)| of[x as usize] = k);
            for &k in &of {
                d.block(b.blocks[k].cold != 0, b.blocks[k].landing != 0);
            }
            // A value must exist before it is named, so a block gets its next instructions only if all their operands are there.
            let mut at: Vec<u32> = b.blocks.iter().map(|q| q.start).collect();
            let mut map = vec![Ref::NONE; b.insts.len()];
            let mut left = b.insts.len();
            (d.body.consts, d.body.syms, d.body.slots) = (b.consts.clone(), b.syms.clone(), b.slots.clone());
            (d.body.types, d.body.sigs, d.body.args, d.body.facts) = (b.types.clone(), b.sigs.clone(), b.args.clone(), b.facts.clone());
            while left > 0 {
                let k = if mix { r.next(n) } else { (0..n).find(|&k| at[k] < b.blocks[k].end).unwrap() };
                for _ in 0..1 + r.next(4) {
                    let v = at[k];
                    if v == b.blocks[k].end {
                        break;
                    }
                    let mut i = b.insts[v as usize];
                    let mut ready = true;
                    let mut to = |x: Ref| match x.kind() {
                        Kind::Value(w) if x != Ref::NONE => {
                            ready &= map[w as usize] != Ref::NONE;
                            map[w as usize]
                        }
                        _ => x,
                    };
                    let [p, q, c] = i.op.operands();
                    if p { i.a = to(i.a) }
                    if q { i.b = to(i.b) }
                    if c { i.c = to(Ref(i.c)).0 }
                    let mut l = Vec::new();
                    if i.op.has_list() {
                        l = b.list(i.c).to_vec();
                        b.list_operands(&i, |x| l[x] = to(Ref(l[x])).0);
                        b.list_blocks(&i, |x| l[x] = name[l[x] as usize]);
                    }
                    if !ready {
                        break;
                    }
                    if i.op.has_list() {
                        i.c = d.body.add_list(&l);
                    }
                    map[v as usize] = d.push(name[k], i, b.place[v as usize]);
                    d.body.fact_of.push(b.fact_of[v as usize]);
                    at[k] += 1;
                    left -= 1;
                }
            }
            let mut o = Body::default();
            d.finish(&mut o);
            verify(&o).unwrap_or_else(|e| panic!("seed {s}, mixed {mix}: {e}\n{}", write(&o)));
            o
        };
        assert_eq!(write(&make(true)).lines().count(), write(&make(false)).lines().count());
        // Slot addresses keep the order in which they came, so compare without unused ones and by content.
        let sort = |b: &Body| { let mut l: Vec<String> = write(b).lines().filter(|l| l.contains("slot.ptr")).map(|l| l.split(" @").nth(1).unwrap().into()).collect(); l.sort(); l };
        assert_eq!(sort(&make(true)), sort(&make(false)), "seed {s}");
        if !b.insts.iter().any(|i| i.op == Op::SlotAddr) {
            assert_eq!(make(true).hash(), make(false).hash(), "seed {s}");
        }
    }
}

#[test]
fn a_drafted_call_with_results_may_share_its_target() {
    let mut d = Draft::default();
    let i = |op, ty, a, c| Inst { op, ty, aux: 0, a, b: Ref::NONE, c };
    let int = Arg { ty: Ty::I64, how: How::Plain, align: 0, flags: 0, size: 0 };
    d.body.add_sig(Conv::Rust, 0, &[int], &[int]);
    let f = d.body.sym(Sym::Global(1));
    let (a, call, both, pad) = (d.block(false, false), d.block(false, false), d.block(false, false), d.block(true, true));
    let p = d.push(a, i(Op::Param, Ty::I64, Ref::NONE, 0), 1);
    let e = d.push(pad, i(Op::Param, Ty::Ptr, Ref::NONE, 0), 4);
    d.push(pad, i(Op::Resume, Ty::None, e, 0), 4);
    let c = d.push(a, Inst { b: Ref::int(0).unwrap(), ..i(Op::Cmp, Ty::I64, p, 0) }, 1);
    let l = d.body.add_list(&[call, 0, both, 0]);
    d.push(a, i(Op::Branch, Ty::None, c, l), 1);
    let [r, none] = d.invoke(call, f, Ref::int(0).unwrap(), &[p], both, pad, [false; 2], 2);
    assert!(r != Ref::NONE && none == Ref::NONE);
    let l = d.body.add_list(&[p.0]);
    d.push(both, i(Op::Return, Ty::None, Ref::NONE, l), 3);
    let mut o = Body::default();
    d.finish(&mut o);
    verify(&o).unwrap_or_else(|e| panic!("{e}\n{}", write(&o)));
    assert_eq!(o.blocks.len(), 5);
}

/// A condition is one byte (review A7): the optimizer takes the whole value for 0 or 1.
#[test]
fn a_condition_is_a_byte() {
    for (ty, fine) in [(Ty::I8, true), (Ty::I16, false), (Ty::I32, false), (Ty::I64, false), (Ty::Ptr, false), (Ty::F32, false)] {
        for op in [Op::Branch, Op::Select] {
            let mut d = Draft::default();
            let i = |op, ty, a, c| Inst { op, ty, aux: 0, a, b: Ref::NONE, c };
            d.body.add_sig(Conv::Rust, 0, &[Arg { ty, how: How::Plain, align: 0, flags: 0, size: 0 }], &[]);
            let (a, out) = (d.block(false, false), d.block(false, false));
            let p = d.push(a, i(Op::Param, ty, Ref::NONE, 0), 1);
            if op == Op::Select {
                let one = Ref::int(1).unwrap();
                d.push(a, Inst { b: one, ..i(Op::Select, Ty::I32, p, one.0) }, 1);
                let l = d.body.add_list(&[out, 0]);
                d.push(a, i(Op::Jump, Ty::None, Ref::NONE, l), 1);
            } else {
                let l = d.body.add_list(&[out, 0, out, 0]);
                d.push(a, i(Op::Branch, Ty::None, p, l), 1);
            }
            let l = d.body.add_list(&[]);
            d.push(out, i(Op::Return, Ty::None, Ref::NONE, l), 2);
            let mut o = Body::default();
            d.finish(&mut o);
            assert_eq!(verify(&o).is_ok(), fine, "{ty:?} {op:?}: {:?}", verify(&o));
        }
    }
}

/// What a run shows: the end, the memory, and every call to the outside.
fn observe(b: &Body, seed: u64) -> Result<(End, Vec<u8>, Vec<(u64, Vec<u64>)>), String> {
    let mut r = Rng(seed * 77 + 5);
    let mut memory: Vec<u8> = (0..256).map(|_| r.next(256) as u8).collect();
    let x = match seed % 4 { 0 => seed, 1 => (seed as i64).wrapping_neg() as u64, _ => r.next(usize::MAX) as u64 };
    let mut calls = Vec::new();
    let mut outside = |f: u64, a: &[u64]| {
        calls.push((f, a.to_vec()));
        let h = a.iter().fold(f + calls.len() as u64, |h, &v| (h ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(23));
        if f == 3 && h % 3 == 0 { Err(h | 1) } else { Ok([h, 0]) }
    };
    let end = run(b, &[x, ARGUMENT], &mut memory, &mut outside, 1 << 22)?;
    Ok((end, memory, calls))
}

#[test]
fn runnable_bodies_run_and_a_copy_does_the_same() {
    let (mut ends, mut used) = ([0; 3], std::collections::BTreeMap::new());
    let mut noticed = 0;
    for s in 1..3000 {
        let mut b = Body::default();
        runnable(&mut Rng(s * 0x9e37_79b9 + 3), 20 + (s as usize * 7) % 300, &mut b);
        verify_final(&b).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}", write(&b)));
        let c = copy(&b);
        verify_final(&c).unwrap();
        let mut wrong = b.clone();
        let mut r = Rng(s + 1);
        let sums: Vec<usize> = b.insts.iter().enumerate().filter(|(_, i)| i.op == Op::Add).map(|(k, _)| k).collect();
        wrong.insts[sums[r.next(sums.len())]].op = Op::Sub;
        let mut seen = false;
        for input in 0..4 {
            let x = observe(&b, s * 4 + input).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}", write(&b)));
            assert_eq!(observe(&c, s * 4 + input).unwrap(), x, "seed {s}");
            ends[match x.0 { End::Returns(_) => 0, End::Throws(_) => 1, End::Traps => 2 }] += 1;
            seen |= observe(&wrong, s * 4 + input).as_ref() != Ok(&x);
        }
        noticed += seen as u32;
        b.insts.iter().for_each(|i| *used.entry(i.op.name()).or_insert(0) += 1);
    }
    println!("returned {}, thrown {}; one sum made a difference: noticed in {noticed} of 2999", ends[0], ends[1]);
    println!("{used:?}");
    assert!(ends[0] > 5000 && ends[1] > 100 && noticed > 1500);
}

#[test]
fn what_is_undefined_is_refused() {
    let t = |body: &str| format!("sig rust 0 i64.plain.0.0 ptr.plain.0.0 -> i64.plain.0.0\nslot 8 8\nblock 0\n  v0 = param.i64 0 _ _ 0 @1\n  v1 = param.ptr 0 _ _ 1 @1\n{body}  v3 = ret.none 0 _ _ [v2] @1\n");
    for (line, why) in [
        ("  v2 = udiv.i64 0 v0 0 0 @1\n", "zero"), ("  v2 = shl.i64 0 v0 64 0 @1\n", "shifts"),
        ("  v2 = load.i64 0 v1 _ 249 @1\n", "leave"), ("  v2 = sdiv.i64 0 c0 -1 0 @1\n", "quotient"),
    ] {
        let text = if line.contains("c0") { format!("const {}\n{}", 1u64 << 63, t(line)) } else { t(line) };
        let b = read(&text).unwrap();
        verify_final(&b).unwrap();
        assert!(run(&b, &[9, ARGUMENT], &mut [0; 256], &mut |_, _| Ok([0; 2]), 99).unwrap_err().contains(why), "{line}");
    }
}

/// One line per rule: the body, the two accesses by their instructions, and whether they may touch.
#[test]
fn accesses_that_cannot_touch() {
    use form::touch::{Touch, places};
    let answer = |facts: [&str; 2], lines: &str, x: usize, y: usize| {
        let text = format!(
            "sym global:0\nsym global:1\nslot 16 8\nslot 16 8\nsig rust 0 ptr.plain.0.0 ptr.plain.0.0 i64.plain.0.0\nsig rust 4 i64.plain.0.0 -> ptr.plain.0.0\nsig rust 4 ptr.plain.0.0\nblock 0\n  \
             v0 = param.ptr 0 _ _ 0 @1{}\n  v1 = param.ptr 0 _ _ 1 @1{}\n  v2 = param.i64 0 _ _ 2 @1\n  v3 = slot.ptr 0 _ _ 0 @1\n  v4 = slot.ptr 0 _ _ 1 @1\n{lines}",
            facts[0], facts[1]
        );
        let b = read(&text).unwrap();
        verify_final(&b).unwrap_or_else(|e| panic!("{e}\n{text}"));
        let t = Touch::of(&b);
        let mut p = vec![];
        for v in [x, y] {
            places(&b.insts[v], |q, _| p.push(q));
        }
        assert_eq!(t.may(p[0], p[1]), t.may(p[1], p[0]));
        t.may(p[0], p[1])
    };
    let st = |v: u32, at: &str, c: i32| format!("  v{v} = store.i64 0 {at} 7 {c} @1\n");
    let end = |v: u32| format!("  v{v} = ret.none 0 _ _ [] @1\n");
    let two = |f, a: &str, x, b: &str, y| answer(f, &[st(5, a, x), st(6, b, y), end(7)].concat(), 5, 6);
    let (none, alone) = (["", ""], [" !0,0,4", ""]);
    // Constant offsets from one start.
    assert!(!two(none, "v0", 0, "v0", 8));
    assert!(two(none, "v0", 0, "v0", 7));
    assert!(two(none, "s0", 0, "s0", 4));
    assert!(!two(none, "s0", 0, "s0", 8));
    // Two symbols can be two names of one place.
    assert!(two(none, "s0", 0, "s1", 0));
    // Slots, against each other and against what was there before.
    assert!(!two(none, "v3", 0, "v4", 0));
    assert!(two(none, "v3", 0, "v3", 0));
    assert!(!two(none, "v3", 0, "v0", 0));
    assert!(!two(none, "v3", 0, "s0", 0));
    // Parameters, without and with rustc's promise.
    assert!(two(none, "v0", 0, "v1", 0));
    assert!(two(none, "v0", 0, "s0", 0));
    assert!(!two(alone, "v0", 0, "v1", 0));
    assert!(!two(alone, "v0", 0, "s0", 0));
    // A loaded pointer: it may be a slot or a lone parameter only if that address got out.
    let loaded = |f, before: &str, at: &str| answer(f, &[before, "  v6 = load.ptr 0 v1 _ 0 @1\n", &st(7, "v6", 0), &st(8, at, 0), &end(9)].concat(), 7, 8);
    let nothing = "  v5 = fence.none 1 _ _ 0 @1\n";
    assert!(!loaded(none, nothing, "v3"));
    assert!(loaded(none, "  v5 = store.ptr 0 v1 v3 0 @1\n", "v3"));
    assert!(!loaded(none, "  v5 = store.ptr 0 v1 v4 0 @1\n", "v3"));
    assert!(loaded(none, "  v5 = call.none 0 s0 2 [v3] @1\n", "v3"));
    assert!(loaded(none, "  v5 = bits.i64 0 v3 _ 5 @1\n", "v3"));
    assert!(loaded(none, "  v5 = select.ptr 0 1 v3 v4 @1\n", "v3"));
    assert!(!loaded(none, "  v5 = cmp.ptr 0 v3 0 0 @1\n", "v3"));
    assert!(!loaded(alone, nothing, "v0"));
    assert!(loaded(alone, "  v5 = store.ptr 0 v1 v0 0 @1\n", "v0"));
    assert!(loaded(none, nothing, "v0"));
    // Offsets that are not constant stay with their pointer, and share what is constant.
    let moved = |c, at: &str, d| answer(none, &["  v5 = offset.ptr 3 v3 v2 0 @1\n  v6 = offset.ptr 0 v5 0 8 @1\n", &st(7, "v6", c), &st(8, at, d), &end(9)].concat(), 7, 8);
    assert!(moved(0, "v3", 0));
    assert!(!moved(0, "v4", 0));
    assert!(!moved(0, "v5", 0));
    assert!(moved(0, "v5", 8));
    // An allocator's answer, against parameters, slots, and another one.
    let made = |f: &str, at: &str| answer(none, &[&format!("  v5 = call.ptr 0 s0 1 [v2] @1{f}\n  v6 = call.ptr 0 s0 1 [v2] @1{f}\n"), &*st(7, "v5", 0), &st(8, at, 0), &end(9)].concat(), 7, 8);
    assert!(!made(" !0,0,8", "v0"));
    assert!(!made(" !0,0,8", "v6"));
    assert!(!made(" !0,0,8", "v3"));
    assert!(made("", "v0"));
    assert!(made("", "v6"));
}

#[test]
fn parameters_of_a_loop_at_the_start_are_not_the_functions() {
    use form::touch::{Place, Touch};
    let t = "slot 8 8\nsig rust 0 ptr.plain.0.0\nblock 0\n  v0 = param.ptr 0 _ _ 0 @1 !0,0,4\n  v1 = slot.ptr 0 _ _ 0 @1\n  v2 = jump.none 0 _ _ [#0,#1,v1] @1\n";
    let b = read(t).unwrap();
    let p = |v| Place { at: Ref::value(v), offset: 0, size: 8 };
    assert!(Touch::of(&b).may(p(0), p(1)));
}

#[test]
fn vectors_do_what_the_processor_does() {
    // Two vectors from memory, compared byte by byte and by signed greater-than, once through a block parameter.
    let t = "sig rust 0 ptr.plain.0.0 -> v128.plain.0.0\nblock 0\n  v0 = param.ptr 0 _ _ 0 @1\n  v1 = load.v128 0 v0 _ 0 @1\n  v2 = load.v128 0 v0 _ 16 @1\n  \
             v3 = lane_cmp.v128 COND v1 v2 1 @1\n  v4 = jump.none 0 _ _ [#1,#1,v3] @1\nblock 1\n  v5 = param.v128 0 _ _ 0 @1\n  v6 = tops.i32 0 v5 _ 0 @1\n  v7 = store.i32 0 v0 v6 32 @1\n  v8 = ret.none 0 _ _ [v5] @1\n";
    let mut memory = [0u8; 64];
    let (x, y) = ([1u8, 255, 3, 128, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 127, 200], [1u8, 1, 3, 127, 5, 0, 7, 8, 9, 10, 11, 12, 13, 14, 128, 200]);
    memory[..16].copy_from_slice(&x);
    memory[16..32].copy_from_slice(&y);
    for (cond, holds) in [(Cond::Eq, (|a, b| a == b) as fn(u8, u8) -> bool), (Cond::SGt, |a, b| a as i8 > b as i8)] {
        let b = read(&t.replace("COND", &(cond as u16).to_string())).unwrap_or_else(|e| panic!("{e}"));
        verify_final(&b).unwrap();
        let End::Returns(r) = run(&b, &[ARGUMENT], &mut memory, &mut |_, _| Ok([0; 2]), 99).unwrap() else { panic!() };
        let bytes: Vec<u8> = r.iter().flat_map(|w| w.to_le_bytes()).collect();
        let want: Vec<bool> = (0..16).map(|k| holds(x[k], y[k])).collect();
        assert_eq!(bytes, want.iter().map(|&w| if w { 255 } else { 0 }).collect::<Vec<u8>>());
        let mask = want.iter().enumerate().map(|(k, &w)| (w as u32) << k).sum::<u32>();
        assert_eq!(memory[32..36], mask.to_le_bytes());
    }
}

#[cfg(target_arch = "aarch64")]
#[test]
fn neon_immediates_match_the_interpreter() {
    for (name, limit) in [("xtn16", 8), ("xtn32", 16), ("xtn64", 32), ("ext16b", 15)] {
        let mut b = Body::default();
        b.add_sig(Conv::Rust, 0, &[], &[]);
        b.begin(false, false);
        let n = Ref::NONE;
        let x = b.push(Inst { op: Op::Splat, ty: Ty::V128, aux: 0, a: Ref::int(3).unwrap(), b: n, c: Ty::I8 as u32 }, 0);
        let aux = vector::number(name);
        let v = b.push(Inst { op: Op::Vec, ty: Ty::V128, aux, a: x, b: x, c: 0 }, 0);
        let c = b.add_list(&[]);
        b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: n, b: n, c }, 0);
        b.end();
        for shift in 0..=255 {
            b.insts[v.0 as usize].c = shift;
            let valid = shift <= limit;
            assert_eq!(verify_final(&b).is_ok(), valid, "{name} {shift}");
            assert_eq!(vector::compute(aux, false, &[0x55; 32], &[0x23; 32], shift).is_some(), valid, "{name} {shift}");
        }
        b.needs = vector::Needs::Avx.bit() | vector::Needs::Avx2.bit();
        b.insts[x.0 as usize].ty = Ty::V256;
        b.insts[v.0 as usize].ty = Ty::V256;
        b.insts[v.0 as usize].c = 0;
        assert!(verify_final(&b).unwrap_err().contains(name));
    }
}

#[test]
fn vector_instructions_run_and_come_back() {
    use form::vector::{LIST, Needs};
    let all = [Needs::Ssse3, Needs::Sse41, Needs::Aes, Needs::Clmul, Needs::Avx, Needs::Avx2].iter().map(|n| n.bit()).sum::<u32>();
    let (mut r, mut seen) = (form::random::Rng(77), vec![0; LIST.len()]);
    for k in 0..1500 {
        let mut b = Body::default();
        form::random::runnable_with(&mut r, 200, &mut b, if k % 3 == 0 { all & !Needs::Avx.bit() & !Needs::Avx2.bit() } else { all });
        verify_final(&b).unwrap_or_else(|e| panic!("{e}"));
        b.insts.iter().filter(|i| i.op == Op::Vec).for_each(|i| seen[i.aux as usize] += 1);
        let mut c = read(&write(&b)).unwrap();
        assert!(c.needs == b.needs && write(&c) == write(&b));
        let end = |b: &Body| {
            let mut m = [7u8; 256];
            let e = run(b, &[5, ARGUMENT], &mut m, &mut |f, a| if f == 3 && a[0] & 1 == 0 { Err(4) } else { Ok([a[0] ^ f, 0]) }, 1 << 20);
            format!("{e:?} {m:?}")
        };
        let first = end(&b);
        assert!(!first.starts_with("Err"), "{first}");
        assert_eq!(first, end(&c));
        c.needs = 0;
        assert!(verify_final(&c).is_err() || b.insts.iter().all(|i| i.op != Op::Vec || LIST[i.aux as usize].bits(i.ty, i.c) == 0));
    }
    for (x, n) in LIST.iter().zip(seen) {
        assert!(n > 0 || x.is_float() || x.map == 0, "{} never made", x.name);
    }
}

#[test]
fn a_draft_keeps_every_mark_of_a_block() {
    for landing in 0..=2 {
        let mut d = Draft::default();
        let sig = d.body.add_sig(Conv::C, 0, &[], &[]);
        let [first, then, pad] = [d.block(false, false), d.block(false, false), d.block(true, true)];
        d.body.blocks[pad as usize].landing = landing;
        let f = d.body.sym(Sym::Global(1));
        d.invoke(first, f, sig, &[], then, pad, [false; 2], 0);
        for b in [then, pad] {
            d.push(b, Inst { op: Op::Never, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c: 0 }, 0);
        }
        let mut b = Body::default();
        d.finish(&mut b);
        assert!(b.blocks.iter().any(|q| q.cold == 1 && q.landing == landing));
    }
}

#[test]
fn avx2_nibbles_use_a_single_wide_shift_and_mask() {
    use form::vector::{Needs, number};
    let mut b = Body::default();
    b.needs = Needs::Avx2.bit() | Needs::Avx.bit() | Needs::Sse2.bit();
    b.add_sig(Conv::Rust, 0, &[Arg { ty: Ty::Ptr, how: How::Plain, align: 0, flags: 0, size: 0 }], &[]);
    b.begin(false, false);
    let n = Ref::NONE;
    let ret = b.add_list(&[]);
    let mut put = |op, ty, aux, a, other, c| b.push(Inst { op, ty, aux, a, b: other, c }, 0);
    let p = put(Op::Param, Ty::Ptr, 0, n, n, 0);
    let by = put(Op::Splat, Ty::V128, 0, Ref::int(4).unwrap(), n, Ty::I16 as u32);
    let mask = put(Op::Splat, Ty::V128, 0, Ref::int(15).unwrap(), n, Ty::I8 as u32);
    let words = [0, 16].map(|at| put(Op::Load, Ty::V128, 0, p, n, at));
    let shifted = words.map(|x| put(Op::Vec, Ty::V128, number("lshr16"), x, by, 0));
    let high = shifted.map(|x| put(Op::And, Ty::V128, 0, x, mask, 0));
    let again = high.map(|x| put(Op::And, Ty::V128, 0, mask, x, 0));
    for (at, x) in [0, 16].into_iter().zip(again) {
        put(Op::Store, Ty::V128, 0, p, x, at);
    }
    put(Op::Return, Ty::None, 0, n, n, ret);
    b.end();
    verify_final(&b).unwrap();
    form::late::Late::new(true).run(&mut b, &mut Body::default());
    verify_final(&b).unwrap();
    let wide = |op| b.insts.iter().filter(|i| i.ty == Ty::V256 && i.op == op).count();
    assert_eq!(wide(Op::Vec), 1, "{}", write(&b));
    assert_eq!(wide(Op::And), 1, "{}", write(&b));
    assert!(b.insts.iter().any(|i| i.op == Op::Vec && i.aux == number("psrlw") && i.c == 4));
}

#[test]
fn avx2_window_carries_one_vector_when_only_the_upper_half_is_read() {
    use form::vector::{Needs, number};
    let mut b = read(&format!("sig rust 0 ptr.plain.0.0
block 0
v0 = param.ptr 0 _ _ 0 @0
v1 = load.v128 0 v0 _ 0 @0
v2 = load.v128 0 v0 _ 16 @0
v3 = half.i64 0 v1 _ 0 @0
v4 = half.i64 1 v1 _ 0 @0
v5 = half.i64 0 v2 _ 0 @0
v6 = half.i64 1 v2 _ 0 @0
v7 = jump.none 0 _ _ [#1,#4,v3,v4,v5,v6] @0
block 1
v8 = param.i64 0 _ _ 0 @0
v9 = param.i64 0 _ _ 1 @0
v10 = param.i64 0 _ _ 2 @0
v11 = param.i64 0 _ _ 3 @0
v12 = join.v128 0 v10 v11 0 @0
v13 = load.v128 0 v0 _ 32 @0
v14 = load.v128 0 v0 _ 48 @0
v15 = vec.v128 {align} v13 v12 14 @0
v16 = vec.v128 {align} v14 v13 14 @0
v17 = store.v128 0 v0 v15 0 @0
v18 = store.v128 0 v0 v16 16 @0
v19 = ret.none 0 _ _ [] @0", align = number("palignr"))).unwrap();
    b.needs = Needs::Avx2.bit() | Needs::Avx.bit() | Needs::Ssse3.bit();
    for pass in 0..2 {
        if pass == 1 {
            form::late::Late::new(true).run(&mut b, &mut Body::default());
        }
        verify_final(&b).unwrap();
        let mut data: [u8; 64] = std::array::from_fn(|k| k as u8);
        let expected = data[30..62].to_vec();
        run(&b, &[ARGUMENT], &mut data, &mut |_, _| Ok([0; 2]), 99).unwrap();
        assert_eq!(&data[..32], expected);
    }
    assert_eq!(b.blocks[1].params, 1, "{}", write(&b));
    assert!(b.insts.iter().any(|i| i.op == Op::Param && i.ty == Ty::V256));
    assert!(b.insts.iter().any(|i| i.op == Op::Vec && i.aux == number("vperm2i128") && i.c == 0x21));
}

/// `late` on bodies with halves: the same result and memory, valid, no lane shifts left, and most halves together.
#[test]
fn halves_become_whole_and_do_the_same() {
    let count: u64 = std::env::var("COUNT").ok().and_then(|v| v.parse().ok()).unwrap_or(3000);
    let seed: u64 = std::env::var("SEED").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let (mut b, mut spare, mut late) = (Body::default(), Body::default(), form::late::Late::new(true));
    let (mut halves, mut whole, mut moved, mut left) = (0, 0, 0, 0);
    let (mut cut, mut still) = (0, 0);
    for s in seed..seed + count {
        let mut r = Rng(s.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let size = 8 + r.next(120);
        form::random::halves(&mut r, size, &mut b);
        form::verify::verify_final(&b).unwrap_or_else(|e| panic!("seed {s}, made: {e}\n{}", text::write(&b)));
        let before = b.clone();
        late.run(&mut b, &mut spare);
        form::verify::verify_final(&b).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n{}", text::write(&before), text::write(&b)));
        assert!(!b.insts.iter().any(|i| i.op == Op::Vec && form::vector::LIST[i.aux as usize].map == 0), "seed {s}");
        for i in &b.insts {
            let v = (i.op == Op::Vec).then(|| form::vector::LIST[i.aux as usize].name).unwrap_or("");
            match i.ty {
                _ if i.op == Op::Join && i.ty == Ty::V256 || v.contains("128") => moved += 1,
                Ty::V256 => whole += 1,
                Ty::V128 => left += 1,
                _ => {}
            }
        }
        let eights = |b: &Body| b.insts.iter().filter(|i| i.ty == Ty::I64 && matches!(i.op, Op::Load | Op::Store | Op::Param)).count();
        (cut, still) = (cut + eights(&before), still + eights(&b));
        halves += before.insts.iter().filter(|i| i.ty == Ty::V128).count();
        if std::env::var("SHOW").is_ok() { println!("{}\n=====\n{}", text::write(&before), text::write(&b)) }
        for x in [s, !s] {
            let mut m = [0u8; 256];
            m.iter_mut().for_each(|m| *m = r.next(256) as u8);
            let mut n = m;
            let mut no = |_: u64, _: &[u64]| -> Result<[u64; 2], u64> { unreachable!() };
            let one = form::run::run(&before, &[x, form::run::ARGUMENT], &mut m, &mut no, 1 << 20);
            let two = form::run::run(&b, &[x, form::run::ARGUMENT], &mut n, &mut no, 1 << 20);
            assert!(format!("{one:?}") == format!("{two:?}") && m == n, "seed {s}: {one:?} and {two:?}, memory {}\n{}\n{}", if m == n { "same" } else { "differs" }, text::write(&before), text::write(&b));
        }
    }
    println!("{halves} halves became {whole} wide, {left} halves and {moved} moves between them; {cut} pieces of 8 bytes, {still} still");
    assert!(whole * 10 > halves && still * 2 < cut);
}

/// `Memory::facts`: a load, a sum and a parameter whose facts hold or do not hold.
#[test]
fn false_facts_are_found() {
    struct Nobody;
    impl Around for Nobody {
        fn symbol(&mut self, _: u64) -> Result<u64, String> {
            unreachable!()
        }
        fn call(&mut self, _: &mut Memory, _: Callee, _: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
            unreachable!()
        }
    }
    let one = |on: usize, fact: Fact, arg: u64, facts: bool| {
        let mut b = Body::default();
        let int = Arg { ty: Ty::I64, how: How::Plain, align: 0, flags: 0, size: 0 };
        b.add_sig(Conv::Rust, 0, &[int], &[int]);
        b.begin(false, false);
        let p = b.push(Inst { op: Op::Param, ty: Ty::I64, aux: 0, a: Ref::NONE, b: Ref::NONE, c: 0 }, 1);
        let s = b.push(Inst { op: Op::Add, ty: Ty::I64, aux: 0, a: p, b: Ref::int(1).unwrap(), c: 0 }, 1);
        b.know([p, s][on].0, fact);
        let l = b.add_list(&[s.0]);
        b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c: l }, 1);
        b.end();
        let mut m = Memory::default();
        m.facts = facts;
        run_in(&b, &[arg], &mut m, &mut Nobody, &mut 100).map(|_| ())
    };
    let small = Fact { lo: 3, hi: 9, flags: RANGE };
    let around = Fact { lo: u64::MAX - 1, hi: 1, flags: RANGE };
    let some = Fact { lo: 0, hi: 0, flags: NOT_NULL };
    for (on, fact, arg, holds) in [(0, small, 3, true), (0, small, 10, false), (1, small, 8, true), (1, small, 9, false), (1, small, 1, false), (0, around, 1, true), (0, around, u64::MAX, true), (0, around, 2, false), (0, some, 5, true), (0, some, 0, false), (1, some, u64::MAX, false)] {
        assert_eq!(one(on, fact, arg, true).is_ok(), holds, "value {on}, {fact:?}, {arg}");
        assert!(one(on, fact, arg, false).is_ok());
    }
}

#[test]
fn a_missing_operand_is_noticed() {
    let (mut r, mut b, mut put) = (form::random::Rng(77), Body::default(), 0);
    for _ in 0..300 {
        form::random::runnable(&mut r, 60, &mut b);
        assert!(!b.lost());
        for v in 0..b.insts.len() {
            let i = b.insts[v];
            let [x, y, z] = i.op.operands();
            for (at, on) in [(0, x), (1, y), (2, z)] {
                let old = b.insts[v];
                match at { 0 => b.insts[v].a = Ref::NONE, 1 => b.insts[v].b = Ref::NONE, _ if !i.op.has_list() => b.insts[v].c = Ref::NONE.0, _ => continue }
                assert_eq!(b.lost(), on && i.op != Op::Watch, "{:?} {at}", i.op);
                b.insts[v] = old;
                put += on as u32;
            }
            if i.op.has_list() {
                let mut all = vec![];
                b.list_operands(&i, |k| all.push(i.c as usize + 1 + k));
                for k in all {
                    let old = std::mem::replace(&mut b.lists[k], Ref::NONE.0);
                    assert!(b.lost(), "{:?}", i.op);
                    b.lists[k] = old;
                    put += 1;
                }
            }
        }
    }
    println!("{put} operands taken away");
}
