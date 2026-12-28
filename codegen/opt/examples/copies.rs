//! copies FILE...: from where to where optimized bodies copy, and what else loads and stores of slots are for.
use form::*; use std::collections::*;
fn main() {
    let t: String = std::env::args().skip(1).map(|f| std::fs::read_to_string(f).unwrap()).collect();
    let mut l = t.lines(); let mut o = opt::Opt::default(); let mut n: BTreeMap<String, [u64; 3]> = Default::default(); let (mut sl, mut ss) = (BTreeMap::<String,u64>::new(), BTreeMap::<String,u64>::new());
    while let Some(x) = l.next() {
        if !x.starts_with("function ") { continue }
        let text: Vec<&str> = l.by_ref().take_while(|l| *l != "end").collect();
        let mut b = form::text::read(&text.join("\n")).unwrap();
        let own = b.sigs[0]; let mut far = vec![0i64; own.args as usize];
        for i in &b.insts { form::touch::places(i, |p, _| { let (mut r, mut at) = (p.at, p.offset + p.size as i64); while let Kind::Value(v) = r.kind() { let i = &b.insts[v as usize]; match (i.op, i.b.kind()) { (Op::Offset, Kind::Int(k)) => { at += ((k as i64) << i.aux) + i.c as i32 as i64; r = i.a } (Op::Param, _) if (v as usize) < far.len() => { far[v as usize] = far[v as usize].max(at); break } _ => break } } }) }
        for (k, f) in far.iter().enumerate() { let a = &mut b.args[own.first as usize + k]; if matches!(a.how, How::Result | How::Address) && std::env::var_os("SLOTS").is_none() { a.size = *f as u32; a.align = 4 } }
        if std::env::var_os("RAW").is_none() { let mut sp = Body::default(); o.join(&mut b, &mut sp, false); }
        let ret = b.sig_args(&b.sigs[0]).iter().position(|a| a.how == How::Result);
        let root = |mut r: Ref| loop { match r.kind() { Kind::Value(v) if r != Ref::NONE => { let i = &b.insts[v as usize]; match i.op { Op::SlotAddr => return "slot", Op::Offset => r = i.a, Op::Param if v < b.blocks[0].params as u32 => return if ret == Some(v as usize) { "result" } else { "param" }, Op::Param => return "joined", _ => return "pointer" } } Kind::Sym(_) => return "static", _ => return "?" } };
        let mut uses = vec![]; b.count_uses(&mut uses);
        let mut user: Vec<Option<Op>> = vec![None; b.insts.len()];
        for i in &b.insts { let [p,q,r] = i.op.operands(); for (is, a) in [(p,i.a),(q,i.b),(r,Ref(i.c))] { if is && a != Ref::NONE && let Kind::Value(v) = a.kind() { user[v as usize] = Some(i.op) } } if i.op.has_list() { let l = b.list(i.c); b.list_operands(i, |k| if let Kind::Value(v) = Ref(l[k]).kind() { user[v as usize] = Some(i.op) }) } }
        for (v, i) in b.insts.iter().enumerate() {
            match i.op {
                Op::Store => { let from = if let Kind::Value(l) = i.b.kind() { let j = &b.insts[l as usize]; if j.op == Op::Load { Some((root(j.a), uses[l as usize] == 1)) } else { None } } else { None };
                    if let Some((f, one)) = from { let e = n.entry(format!("{f} to {}", root(i.a))).or_default(); e[if one { 0 } else { 1 }] += 1; }
                    if root(i.a) == "slot" { *ss.entry(match (from, i.b.kind()) { (Some(_), _) => "a loaded word".into(), (_, Kind::Value(l)) => format!("{}", b.insts[l as usize].op.name()), _ => "a constant".into() }).or_default() += 1 } }
                Op::Copy => n.entry(format!("{} to {}", root(i.b), root(i.a))).or_default()[2] += 1,
                Op::Load if root(i.a) == "slot" => *sl.entry(format!("{}{}", user[v].map_or("?", |o| o.name()), if uses[v] > 1 { " and others" } else { "" })).or_default() += 1,
                _ => {}
            }
        }
    }
    println!("word copies (load used once, used more), copy instructions"); let mut v: Vec<_> = n.into_iter().collect(); v.sort_by_key(|x| std::cmp::Reverse(x.1.iter().sum::<u64>())); for (k, x) in v { println!("{k:22} {x:?}") }
    for (t, m) in [("loads of slots go to", sl), ("stores to slots come from", ss)] { let mut v: Vec<_> = m.into_iter().collect(); v.sort_by_key(|x| std::cmp::Reverse(x.1)); println!("{t}: {} in all; {:?}", v.iter().map(|x| x.1).sum::<u64>(), &v[..14.min(v.len())]); }
}
