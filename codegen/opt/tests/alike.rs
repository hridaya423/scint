//! Cold blocks that do the same become one, against the interpreter: a block is copied for one of its ways in, sometimes with a change
//! that somebody notices, and both are marked cold.
use form::random::{Rng, runnable_with};
use form::run::{ARGUMENT, run};
use form::text::write;
use form::verify::verify_final;
use form::*;

/// `b` with a second block `t`, which one of the ways into `t` takes instead. `differs`: with an operand of its own.
fn twice(b: &Body, r: &mut Rng, differs: bool) -> Option<Body> {
    let mut ways = vec![vec![]; b.blocks.len()];
    for (k, q) in b.blocks.iter().enumerate() {
        let i = &b.insts[q.end as usize - 1];
        b.list_blocks(i, |w| ways[b.list(i.c)[w] as usize].push((k, w)));
    }
    let good: Vec<usize> = (1..b.blocks.len()).filter(|&t| b.blocks[t].landing == 0 && ways[t].len() > 1 && ways[t].iter().all(|w| w.0 < t)).collect();
    if good.is_empty() {
        return None;
    }
    let t = good[r.next(good.len())];
    let way = ways[t][r.next(ways[t].len())];
    let mut out = Body { insts: vec![], blocks: vec![], lists: vec![], fact_of: vec![], place: vec![], ..b.clone() };
    let mut map = vec![Ref::NONE; b.insts.len()];
    let order: Vec<(usize, bool)> = (0..b.blocks.len()).flat_map(|k| if k == t { vec![(k, false), (k, true)] } else { vec![(k, false)] }).collect();
    let (mut changed, turn) = (false, r.next(2) == 0);
    for (k, copy) in order {
        let q = b.blocks[k];
        out.begin(q.cold != 0 || k == t || r.next(3) == 0, false);
        out.blocks.last_mut().unwrap().landing = q.landing;
        for w in q.start as usize..q.end as usize {
            let mut i = b.insts[w];
            let new = |x: Ref, map: &[Ref]| if x != Ref::NONE && let Kind::Value(v) = x.kind() { map[v as usize] } else { x };
            let [x, y, z] = i.op.operands();
            if x { i.a = new(i.a, &map); }
            if y { i.b = new(i.b, &map); }
            if z { i.c = new(Ref(i.c), &map).0; }
            if copy && differs && !turn && !changed && matches!(i.op, Op::Add | Op::Xor | Op::Sub) {
                // Another value from outside, of the same type.
                let other = (0..b.blocks[t].start).rev().find(|&v| b.insts[v as usize].op == Op::Param && b.insts[v as usize].ty == i.ty && v < b.blocks[0].end && map[v as usize] != i.b);
                if let Some(v) = other {
                    i.b = map[v as usize];
                    changed = true;
                }
            }
            if i.op.has_list() {
                let mut l = b.list(i.c).to_vec();
                let from = b.insts[w];
                b.list_operands(&from, |n| l[n] = new(Ref(l[n]), &map).0);
                b.list_blocks(&from, |n| {
                    let to = l[n] as usize;
                    l[n] = (to + (to > t || to == t && (k, n) == way) as usize) as u32;
                });
                if copy && differs && turn && matches!(i.op, Op::Return | Op::Call) {
                    b.list_operands(&from, |n| {
                        let Kind::Value(v) = Ref(b.list(from.c)[n]).kind() else { return };
                        let ty = b.insts[v as usize].ty;
                        if let Some(o) = (0..b.blocks[0].end).find(|&o| b.insts[o as usize].op == Op::Param && b.insts[o as usize].ty == ty && o != v).filter(|_| !changed) {
                            l[n] = map[o as usize].0;
                            changed = true;
                        }
                    });
                }
                i.c = out.add_list(&l);
            }
            let v = out.push(i, b.place[w]);
            map[w] = v;
            if let Some(&f) = b.fact_of.get(w).filter(|f| **f != 0) {
                out.know(v.0, b.facts[f as usize]);
            }
        }
        out.end();
    }
    (!differs || changed).then_some(out).filter(|o| verify_final(o).is_ok())
}
fn all() {
    let from = std::env::var("FROM").map_or(1, |v| v.parse().unwrap());
    let (mut alike, mut spare, mut opt) = (opt::alike::Alike::default(), Body::default(), opt::Opt::default());
    let (mut gone, mut tried, mut kept, mut arms_gone) = (0, 0, 0, 0);
    for s in from..from + 60_000u64 {
        let mut r = Rng(s * 0x517c_c1b7 + 9);
        let mut b = Body::default();
        let size = 10 + r.next(150);
        runnable_with(&mut r, size, &mut b, 0);
        if r.next(2) == 0 {
            opt.run(&mut b);
        }
        let differs = r.next(2) == 0;
        if let Some(t) = twice(&b, &mut r, differs) {
            b = t;
            tried += !differs as usize;
            kept += differs as usize;
        } else {
            b.blocks.iter_mut().for_each(|q| q.cold |= (r.next(2) == 0) as u8);
        }
        let before = b.clone();
        let n = alike.run(&mut b, &mut spare);
        assert!(n > 0 || b == before);
        assert_eq!(b.blocks.len() + n, before.blocks.len());
        gone += n;
        let arms = |b: &Body| -> usize {
            let ends = b.blocks.iter().map(|q| &b.insts[q.end as usize - 1]).filter(|i| i.op == Op::Switch);
            ends.map(|i| { let mut to = vec![]; b.list_blocks(i, |k| to.push(b.list(i.c)[k])); to.sort_unstable(); to.dedup(); to.len() }).sum()
        };
        arms_gone += arms(&before) - arms(&b);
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
    println!("{gone} blocks went; {tried} copied, {kept} copied with a change; {arms_gone} arms of switches among them");
    assert!(gone > 3_000 && tried > 3_000 && kept > 1_000);
}
/// A switch whose arms are equal, equal behind their first block, or lead straight into the end of another arm.
fn arms() {
    let int = |v: i64| Ref::int(v).unwrap();
    let (mut alike, mut spare, mut gone, mut fewer) = (opt::alike::Alike::default(), Body::default(), 0, 0);
    for s in 1..20_000u64 {
        let mut r = Rng(s * 0x517c_c1b7 + 5);
        let mut b = Body::default();
        let arg = Arg { ty: Ty::I64, how: How::Plain, align: 0, size: 0, flags: 0 };
        let own = b.add_sig(Conv::Rust, 0, &[arg, arg], &[arg]);
        let says = b.add_sig(Conv::Rust, NO_UNWIND, &[arg], &[]);
        let put = |b: &mut Body, op, ty, a, x, c| b.push(Inst { op, ty, aux: 0, a, b: x, c }, 0);
        let _ = own;
        b.begin(false, false);
        let x = put(&mut b, Op::Param, Ty::I64, Ref::NONE, Ref::NONE, 0);
        let y = put(&mut b, Op::Param, Ty::I64, Ref::NONE, Ref::NONE, 1);
        // Blocks 1..=ends come first in the order of the switch, the shared ends last.
        let (n, m) = (3 + r.next(6), 2 + r.next(3));
        let end = |r: &mut Rng| (1 + n + r.next(m)) as u32;
        let to: Vec<u32> = (0..=n).map(|_| if r.next(3) == 0 { end(&mut r) } else { 1 + r.next(n) as u32 }).collect();
        let mut l = vec![];
        for (k, &t) in to.iter().enumerate() {
            if k > 0 {
                l.push(int(k as i64 - 1).0);
            }
            let brings = if t as usize > n { vec![if r.next(2) == 0 { y.0 } else { int(r.next(2) as i64).0 }] } else { vec![] };
            l.extend([t, brings.len() as u32]);
            l.extend(brings);
        }
        let l = b.add_list(&l);
        put(&mut b, Op::Switch, Ty::I64, x, Ref::NONE, l);
        b.end();
        let say = |b: &mut Body, what: Ref| {
            let (f, l) = (b.sym(Sym::Global(1)), b.add_list(&[what.0]));
            b.push(Inst { op: Op::Call, ty: Ty::None, aux: 0, a: f, b: says, c: l }, 0);
        };
        for _ in 0..n {
            b.begin(true, false);
            say(&mut b, int(r.next(2) as i64));
            let l = [end(&mut r), 1, [x, y, int(0), int(1)][r.next(4)].0];
            let l = b.add_list(&l);
            put(&mut b, Op::Jump, Ty::None, Ref::NONE, Ref::NONE, l);
            b.end();
        }
        for _ in 0..m {
            b.begin(true, false);
            let p = put(&mut b, Op::Param, Ty::I64, Ref::NONE, Ref::NONE, 0);
            let z = put(&mut b, Op::Add, Ty::I64, p, int(r.next(2) as i64), 0);
            say(&mut b, z);
            let l = b.add_list(&[z.0]);
            put(&mut b, Op::Return, Ty::None, Ref::NONE, Ref::NONE, l);
            b.end();
        }
        verify_final(&b).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}", write(&b)));
        let before = b.clone();
        gone += alike.run(&mut b, &mut spare);
        verify_final(&b).unwrap();
        let count = |b: &Body| {
            let i = b.insts[b.blocks[0].end as usize - 1];
            let mut to = vec![];
            b.list_blocks(&i, |k| to.push(b.list(i.c)[k]));
            to.sort_unstable();
            to.dedup();
            to.len()
        };
        fewer += count(&before) - count(&b);
        for x in 0..n as u64 + 2 {
            let ends = [&before, &b].map(|b| {
                let mut calls = vec![];
                let mut outside = |f: u64, a: &[u64]| {
                    calls.push((f, a.to_vec()));
                    Ok([0, 0])
                };
                (run(b, &[x, 77], &mut vec![0; 16], &mut outside, 1000), calls)
            });
            assert!(ends[0] == ends[1], "seed {s} input {x}: {:?} {:?}\n{}\n=====\n{}", ends[0], ends[1], write(&before), write(&b));
        }
    }
    println!("{gone} blocks went, {fewer} of them arms of the switch");
    assert!(fewer > 10_000);
}
static ONE: std::sync::RwLock<()> = std::sync::RwLock::new(());
#[test]
fn one_block_does_for_both() {
    let _one = ONE.read().unwrap_or_else(|e| e.into_inner());
    all();
}
#[test]
fn arms_of_a_switch() {
    let _one = ONE.read().unwrap_or_else(|e| e.into_inner());
    arms();
}
#[cfg(feature = "plant")]
#[test]
fn planted_mistakes_are_found() {
    let _one = ONE.write().unwrap_or_else(|e| e.into_inner());
    for p in 178..=179 {
        opt::tidy::PLANT.store(p, std::sync::atomic::Ordering::Relaxed);
        let found = [all as fn(), arms].map(|f| std::panic::catch_unwind(f).is_err());
        opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(found == [true; 2], "plant {p}: {found:?}");
    }
}
