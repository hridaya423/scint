//! Instructions that move down to their only use, against the interpreter.
use form::random::{Rng, runnable_with};
use form::run::{ARGUMENT, run};
use form::text::write;
use form::verify::verify_final;
use form::*;

/// The same with variables for a debugger, which name values of the first block or of their own.
fn watched(b: &Body, r: &mut Rng) -> Body {
    let mut out = b.clone();
    (out.insts, out.place, out.blocks, out.lists, out.fact_of) = Default::default();
    let mut map = vec![Ref::NONE; b.insts.len()];
    let get = |map: &[Ref], x: Ref| if x != Ref::NONE && let Kind::Value(v) = x.kind() { map[v as usize] } else { x };
    for (k, q) in b.blocks.iter().enumerate() {
        out.begin(q.cold != 0, false);
        out.blocks.last_mut().unwrap().landing = q.landing;
        for v in q.start..q.end {
            let mut i = b.insts[v as usize];
            let old = if k > 0 && r.next(2) == 0 { r.next(b.blocks[0].end as usize) } else { q.start as usize + r.next((v - q.start).max(1) as usize) };
            let seen = map[old];
            if i.op != Op::Param && b.insts[v as usize - (v > q.start) as usize].op != Op::Cmp && i.op != Op::Second && seen != Ref::NONE && b.insts[old].result() != Ty::None && r.next(4) == 0 {
                out.push(Inst { op: Op::Watch, ty: Ty::None, aux: 0, a: seen, b: Ref::NONE, c: 0 }, 1);
            }
            let [x, y, z] = i.op.operands();
            if x { i.a = get(&map, i.a); }
            if y { i.b = get(&map, i.b); }
            if z { i.c = get(&map, Ref(i.c)).0; }
            if i.op.has_list() {
                let mut l = b.list(i.c).to_vec();
                b.list_operands(&i, |k| l[k] = get(&map, Ref(l[k])).0);
                i.c = out.add_list(&l);
            }
            let new = out.push(i, b.place[v as usize]);
            map[v as usize] = new;
            if b.fact(v) != Fact::default() {
                out.know(new.0, b.fact(v));
            }
        }
        out.end();
    }
    if !out.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
    out
}
fn all() {
    let from = std::env::var("FROM").map_or(1, |v| v.parse().unwrap());
    let (mut down, mut spare, mut opt) = (opt::down::Down::default(), Body::default(), opt::Opt::default());
    let (mut moved, mut bodies) = (0, 0);
    for s in from..from + 60_000u64 {
        let mut r = Rng(s * 0x517c_c1b7 + 5);
        let mut b = Body::default();
        let size = 10 + r.next(150);
        runnable_with(&mut r, size, &mut b, 0);
        if r.next(2) == 0 {
            opt.run(&mut b);
        }
        if r.next(3) == 0 {
            b = watched(&b, &mut r);
        }
        verify_final(&b).unwrap();
        let before = b.clone();
        let n = down.run(&mut b, &mut spare);
        assert!(n > 0 || b == before);
        moved += n;
        bodies += (n > 0) as usize;
        verify_final(&b).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n=====\n{}", write(&before), write(&b)));
        if n == 0 {
            continue;
        }
        for input in 0..4u64 {
            let ends = [&before, &b].map(|b| {
                let mut m: Vec<u8> = (0..256u64).map(|k| (k * 37 + s * input) as u8).collect();
                let mut calls = vec![];
                let mut outside = |f: u64, a: &[u64]| {
                    calls.push((f, a.to_vec()));
                    let h = a.iter().fold(f + calls.len() as u64, |h, &v| (h ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(23));
                    if f == 3 && h % 3 == 0 { Err(h | 1) } else { Ok([h, 0]) }
                };
                let end = run(b, &[s.wrapping_mul(input * 0x1234_5679), ARGUMENT], &mut m, &mut outside, 1 << 22);
                (end, m, calls)
            });
            assert!(ends[0] == ends[1], "seed {s} input {input}: {:?} {:?}\n{:?}\n{:?}\n{}\n=====\n{}", ends[0].0, ends[1].0, ends[0].2, ends[1].2, write(&before), write(&b));
        }
    }
    println!("{moved} instructions moved in {bodies} bodies");
    assert!(moved > 10_000);
}
static ONE: std::sync::RwLock<()> = std::sync::RwLock::new(());
#[test]
fn moving_down_changes_nothing() {
    let _one = ONE.read().unwrap_or_else(|e| e.into_inner());
    all();
}
#[cfg(feature = "plant")]
#[test]
fn planted_mistakes_are_found() {
    let _one = ONE.write().unwrap_or_else(|e| e.into_inner());
    for p in 125..=126 {
        opt::tidy::PLANT.store(p, std::sync::atomic::Ordering::Relaxed);
        let found = std::panic::catch_unwind(all).is_err();
        opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(found, "plant {p}");
    }
}
