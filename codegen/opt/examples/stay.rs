//! stay FILE: which use keeps each slot that is left in the bodies of a text, by size.
use form::*;
use std::collections::BTreeMap;
fn main() {
    // Many files that are already optimized, or one that is not.
    let files: Vec<String> = std::env::args().skip(1).collect();
    let done = files.len() > 1;
    let t: String = files.iter().map(|f| std::fs::read_to_string(f).unwrap()).collect();
    let (mut n, mut traffic): (BTreeMap<String, [u32; 3]>, BTreeMap<String, [u64; 2]>) = Default::default();
    let mut l = t.lines();
    let (mut spare, mut wide) = (Body::default(), opt::wide::Wide::default());
    let mut own = 0;
    while let Some(x) = l.next() {
        if !x.starts_with("function ") { continue }
        let text: Vec<&str> = l.by_ref().take_while(|l| *l != "end").collect();
        let mut b = form::text::read(&text.join("\n")).unwrap();
        if !done {
            opt::Opt::default().run(&mut b);
            wide.run(&mut b, &mut spare);
        }
        let mut depth = vec![0u32; b.blocks.len()];
        for k in 0..b.blocks.len() {
            let mut back = vec![];
            b.edges(&b.insts[b.blocks[k].end as usize - 1], |to, _, _, _| if to as usize <= k { back.push(to as usize) });
            back.sort(); back.dedup();
            for to in back { depth[to..=k].iter_mut().for_each(|d| *d += 1) }
        }
        let mut heat = vec![1u64; b.insts.len()];
        for (k, q) in b.blocks.iter().enumerate() { heat[q.start as usize..q.end as usize].fill(if q.cold != 0 { 0 } else { 8u64.pow(depth[k].min(4)) }) }
        // Everything that leads to a slot by constant steps, and by others.
        let mut root: Vec<Option<(u32, bool)>> = vec![None; b.insts.len()];
        let mut why: Vec<std::collections::BTreeSet<&str>> = vec![Default::default(); b.slots.len()];
        let mut count = vec![[0u64; 2]; b.slots.len()];
        for (v, i) in b.insts.iter().enumerate() {
            if i.op == Op::SlotAddr { root[v] = Some((i.c, true)); continue }
            let of = |root: &[Option<(u32, bool)>], r: Ref| if r != Ref::NONE && let Kind::Value(v) = r.kind() { root[v as usize] } else { None };
            let [p, q, r] = i.op.operands();
            let (x, y, z) = (if p { of(&root, i.a) } else { None }, if q { of(&root, i.b) } else { None }, if r { of(&root, Ref(i.c)) } else { None });
            match i.op {
                Op::Offset => if let Some((s, c)) = x { root[v] = Some((s, c && matches!(i.b.kind(), Kind::Int(_)))) },
                Op::Load | Op::Store => {
                    if let Some((s, c)) = x { { let c = &mut count[s as usize]; c[0] += 1; c[1] += heat[v]; } why[s as usize].insert(if c { "access" } else { "index" }); }
                    if let Some((s, _)) = y { why[s as usize].insert("address stored"); }
                }
                Op::Copy | Op::Set => {
                    for (w, a) in [(0, x), (1, y)] { if let Some((s, _)) = a { { let c = &mut count[s as usize]; c[0] += 1; c[1] += heat[v]; } why[s as usize].insert(if w == 0 { if i.op == Op::Set { "set" } else { "copy to" } } else { "copy from" }); } }
                    if let (Some(a), Some(b)) = (x, y) && i.op == Op::Copy && a.0 == b.0 { own += 1 }
                }
                _ => for a in [x, y, z].into_iter().flatten() { why[a.0 as usize].insert(match i.op { Op::Select => "select", Op::Cmp => "cmp", _ => "other" }); }
            }
            if i.op.has_list() {
                let l = b.list(i.c);
                b.list_operands(i, |k| if let Some((s, _)) = of(&root, Ref(l[k])) { why[s as usize].insert(if matches!(i.op, Op::Call | Op::Invoke) { "call" } else { "param" }); });
            }
        }
        for (s, w) in why.iter().enumerate() {
            if w.is_empty() { continue }
            let Const::Bits(size) = b.slots[s].size else { continue };
            let key = if w.contains("address stored") { "address stored" } else if w.contains("call") { "call" } else if w.contains("index") { "index" } else if w.contains("param") || w.contains("select") { "joined" } else if w.contains("other") || w.contains("cmp") { "other" } else if w.contains("copy to") && w.contains("copy from") { "copied in and out" } else if w.contains("copy to") || w.contains("copy from") { "copied one way" } else { "plain access only" };
            n.entry(key.into()).or_default()[if size <= 8 { 0 } else if size <= 32 { 1 } else { 2 }] += 1;
            { let t = traffic.entry(key.into()).or_default(); t[0] += count[s][0]; t[1] += count[s][1]; }
            if std::env::var("KEY").is_ok_and(|k| k == key) { println!("{:9} {x} slot {s} size {size} {} {w:?}", count[s][1], count[s][0]); }
        }
    }
    println!("{own} copies within one slot");
    for (k, v) in n { println!("{k:20} <=8: {:5}  <=32: {:5}  more: {:5}  accesses {:6}, by loop depth {}", v[0], v[1], v[2], traffic[&k][0], traffic[&k][1]); }
}
