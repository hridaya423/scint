//! edges FILE [OPT]: who reads the parameters that get constants, in the bodies of a text.
use form::*;
use std::collections::BTreeMap;
fn main() {
    let t = std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap();
    let mut n: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    let mut l = t.lines();
    let mut spare = Body::default();
    let mut wide = opt::wide::Wide::default();
    let mut insts = 0;
    let mut sample = vec![];
    while let Some(x) = l.next() {
        if !x.starts_with("function ") { continue }
        let text: Vec<&str> = l.by_ref().take_while(|l| *l != "end").collect();
        let mut b = form::text::read(&text.join("\n")).unwrap();
        if std::env::args().nth(2).is_some() { opt::Opt::default().run(&mut b); }
        opt::pick::picks(&mut b, &mut spare);
        wide.run(&mut b, &mut spare);
        opt::share::share(&mut b);
        opt::near::nears(&mut b, &mut spare);
        insts += b.insts.len();
        let mut users: Vec<Vec<(u32, String)>> = vec![vec![]; b.insts.len()];
        let mut got: Vec<Vec<Ref>> = vec![vec![]; b.insts.len()];
        for (w, i) in b.insts.iter().enumerate() {
            let [p, q, r] = i.op.operands();
            let mut add = |r: Ref, s: String| if r != Ref::NONE && let Kind::Value(v) = r.kind() { users[v as usize].push((w as u32, s)) };
            let name = i.op.name().to_string();
            if p { add(i.a, name.clone() + ".a") }
            if q { add(i.b, name.clone() + ".b") }
            if r { add(Ref(i.c), name.clone() + ".c") }
            if i.op.has_list() && !i.op.ends_block() { let l = b.list(i.c); b.list_operands(i, |k| add(Ref(l[k]), name.clone() + ".list")); }
            if i.op == Op::Return { let l = b.list(i.c); for x in l { add(Ref(*x), "return".into()) } }
            if i.op == Op::Invoke { let l = b.list(i.c); b.list_operands(i, |k| add(Ref(l[k]), "invoke.list?".into())); }
            b.edges(i, |to, args, before, _| {
                let first = b.blocks[to as usize].start + before;
                for (k, a) in args.iter().enumerate() {
                    let p = first + k as u32;
                    got[p as usize].push(Ref(*a));
                    if let Kind::Value(v) = Ref(*a).kind() && Ref(*a) != Ref::NONE { users[v as usize].push((w as u32, "param".into())) }
                }
            });
        }
        for (p, g) in got.iter().enumerate() {
            let c = g.iter().filter(|r| !matches!(r.kind(), Kind::Value(_)) && **r != Ref::NONE).count() as u32;
            let none = g.iter().filter(|r| **r == Ref::NONE).count();
            if c == 0 { continue }
            let mut k: Vec<String> = users[p].iter().map(|u| u.1.clone()).collect();
            k.sort(); k.dedup();
            let all = c as usize + none == g.len();
            let key = format!("{} {}", if all { "all const" } else { "mixed" }, k.join(" "));
            if key.starts_with(&std::env::var("KEY").unwrap_or("-".into())) && sample.len() < 6 { sample.push(format!("{x} v{p} {}\n{}", b.insts[p].ty.name(), form::text::write(&b))) }
            let e = n.entry(key).or_default();
            e.0 += 1; e.1 += c;
        }
    }
    let mut v: Vec<_> = n.into_iter().collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.1.1));
    println!("{insts} instructions, {} constants on edges, {} parameters", v.iter().map(|x| x.1.1).sum::<u32>(), v.iter().map(|x| x.1.0).sum::<u32>());
    for (k, (p, c)) in v.iter().take(40) { println!("{c:6} {p:5}  {k}"); }
    for s in sample { println!("{s}"); }
}
