//! joins FILE...: what joining slots takes away in optimized bodies.
use form::*;
fn main() {
    let t: String = std::env::args().skip(1).map(|f| std::fs::read_to_string(f).unwrap()).collect();
    let mut l = t.lines(); let mut j = opt::join::Join::default(); let mut o = opt::Opt::default(); let mut spare = Body::default();
    let count = |b: &Body| { let mut c = [b.insts.len(), 0, 0]; for i in &b.insts { c[1] += matches!(i.op, Op::Load | Op::Store) as usize; c[2] += matches!(i.op, Op::Copy) as usize; } c };
    let mut n = [[0usize; 3]; 3]; let mut time = std::time::Duration::ZERO;
    while let Some(x) = l.next() {
        if !x.starts_with("function ") { continue }
        let text: Vec<&str> = l.by_ref().take_while(|l| *l != "end").collect();
        let mut b = form::text::read(&text.join("\n")).unwrap();
        let own = b.sigs[0]; let mut far = vec![0i64; own.args as usize];
        for i in &b.insts { form::touch::places(i, |p, _| { let (mut r, mut at) = (p.at, p.offset + p.size as i64); while let Kind::Value(v) = r.kind() { let i = &b.insts[v as usize]; match (i.op, i.b.kind()) { (Op::Offset, Kind::Int(k)) => { at += ((k as i64) << i.aux) + i.c as i32 as i64; r = i.a } (Op::Param, _) if (v as usize) < far.len() => { far[v as usize] = far[v as usize].max(at); break } _ => break } } }) }
        for (k, f) in far.iter().enumerate() { let a = &mut b.args[own.first as usize + k]; if matches!(a.how, How::Result | How::Address) && std::env::var_os("SLOTS").is_none() { a.size = *f as u32; a.align = 4 } }
        let mut add = |k: usize, b: &Body| (0..3).for_each(|w| n[k][w] += count(b)[w]);
        add(0, &b); let good = form::verify::verify_final(&b).is_ok();
        let t = std::time::Instant::now();
        let did = j.run(&mut b, &mut spare, false);
        time += t.elapsed();
        if good { form::verify::verify_final(&b).unwrap_or_else(|e| panic!("{x} {e}")); }
        add(1, &b);
        if did { o.walk.run(&mut b, &mut spare); }
        add(2, &b);
    }
    println!("insts, loads and stores, copies: before {:?} joined {:?} then walked {:?}; {} pairs, {} hidden; {:.1} ns per instruction", n[0], n[1], n[2], j.joined, j.hidden, time.as_nanos() as f64 / n[0][0] as f64);
}
