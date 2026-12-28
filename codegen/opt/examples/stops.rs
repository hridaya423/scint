//! stops FILE...: slots that a call gets, in optimized bodies: filled only by copies of one place, or read only to be copied to one place.
use form::*;
use std::collections::*;
fn main() {
    let t: String = std::env::args().skip(1).map(|f| std::fs::read_to_string(f).unwrap()).collect();
    let mut l = t.lines();
    let mut n: BTreeMap<String, [u64; 3]> = Default::default();
    let show = std::env::var("KEY").unwrap_or("-".into());
    while let Some(x) = l.next() {
        if !x.starts_with("function ") { continue }
        let text: Vec<&str> = l.by_ref().take_while(|l| *l != "end").collect();
        let b = form::text::read(&text.join("\n")).unwrap();
        #[derive(Default, Clone)]
        struct S { from: BTreeSet<String>, to: BTreeSet<String>, writes: u32, reads: u32, wc: u32, rc: u32, calls: Vec<(bool, u8, How)>, odd: bool, bytes: u32 }
        let mut s = vec![S::default(); b.slots.len()];
        let at = |mut r: Ref, mut o: i64| loop {
            let Kind::Value(v) = r.kind() else { return (format!("{r:?}"), o) };
            if r == Ref::NONE { return ("none".into(), 0) }
            let i = &b.insts[v as usize];
            match (i.op, i.b.kind()) {
                (Op::SlotAddr, _) => return (format!("s{}", i.c), o),
                (Op::Offset, Kind::Int(k)) => { o += ((k as i64) << i.aux) + i.c as i32 as i64; r = i.a }
                (Op::Offset, _) => return (format!("x{v}"), o),
                _ => return (format!("v{v}"), o),
            }
        };
        let slot = |r: &str| r.strip_prefix('s').and_then(|r| r.parse::<usize>().ok());
        let mut uses = vec![]; b.count_uses(&mut uses);
        let mut loaded: HashMap<u32, (String, i64)> = HashMap::new();
        for (v, i) in b.insts.iter().enumerate() {
            match i.op {
                Op::Load => { let p = at(i.a, i.c as i32 as i64); loaded.insert(v as u32, p.clone()); if let Some(k) = slot(&p.0) { s[k].reads += 1; } }
                Op::Store => {
                    let p = at(i.a, i.c as i32 as i64);
                    let src = if let Kind::Value(l) = i.b.kind() { loaded.get(&l).cloned().filter(|_| uses[l as usize] == 1) } else { None };
                    if let Some(k) = slot(&p.0) { s[k].writes += 1; if let Some(q) = &src { s[k].wc += 1; s[k].bytes += i.ty.bytes(); s[k].from.insert(format!("{} {}", q.0, q.1 - p.1)); } }
                    if let Some(q) = &src && let Some(k) = slot(&q.0) { s[k].rc += 1; s[k].to.insert(format!("{} {}", p.0, p.1 - q.1)); }
                }
                Op::Copy => {
                    let (p, q) = (at(i.a, 0), at(i.b, 0));
                    if let Some(k) = slot(&p.0) { s[k].writes += 1; s[k].wc += 1; s[k].from.insert(format!("{} {}", q.0, q.1 - p.1)); }
                    if let Some(k) = slot(&q.0) { s[k].reads += 1; s[k].rc += 1; s[k].to.insert(format!("{} {}", p.0, p.1 - q.1)); }
                }
                Op::Set => if let Some(k) = slot(&at(i.a, 0).0) { s[k].writes += 1 },
                Op::Call | Op::Invoke => {
                    let l = b.list(i.c); let sig = b.sig(i); let from = (i.op == Op::Invoke) as usize;
                    let mut w = from; let end = if i.op == Op::Invoke { 1 + l[0] as usize } else { l.len() };
                    for a in b.sig_args(sig) { if w >= end { break } if a.ty.words() == 1 { let (r, o) = at(Ref(l[w]), 0); if let Some(k) = slot(&r) { s[k].calls.push((w == from && o == 0, a.flags, a.how)); } } w += a.ty.words(); }
                }
                _ => {
                    let [p, q, r] = i.op.operands();
                    for a in [(p, i.a), (q, i.b), (r, Ref(i.c))] { if a.0 && i.op != Op::Offset && a.1 != Ref::NONE && let Kind::Value(_) = a.1.kind() && let Some(k) = slot(&at(a.1, 0).0) { s[k].odd = true } }
                }
            }
        }
        for (k, s) in s.iter().enumerate() {
            if s.calls.is_empty() { continue }
            let one = s.calls.len() == 1;
            let ro = s.calls.iter().all(|c| c.1 & 3 == 3);
            let stopin = s.wc == s.writes && s.writes > 0 && s.from.len() == 1 && s.reads == 0;
            let stopout = s.rc == s.reads && s.reads > 0 && s.to.len() == 1 && s.writes == 0;
            let key = format!("{}{}{}", if stopin { "filled by copying one place" } else if stopout { "only copied on to one place" } else if s.reads == 0 && s.writes == 0 { "calls only" } else if s.reads == 0 { "built, then passed" } else if s.writes == 0 { "result, read" } else { "written and read" }, if one { ", one call" } else { ", more calls" }, if ro { ", read only" } else { "" });
            if key.starts_with(&show) { println!("{x} slot {k} {:?} {:?} {:?} w{} r{}", s.from, s.to, s.calls, s.writes, s.reads) }
            let e = n.entry(key).or_default(); e[0] += 1; e[1] += (s.writes + s.reads) as u64; e[2] += (s.wc + s.rc) as u64;
        }
    }
    for (k, v) in n { println!("{k:60} slots {:6} accesses {:6}, of them copies {:6}", v[0], v[1], v[2]); }
}
