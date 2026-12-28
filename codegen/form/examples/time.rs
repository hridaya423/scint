use form::{draft::Draft, random::*, *};
use std::time::Instant;
fn main() {
    println!("instruction {} bytes, block {} bytes", size_of::<Inst>(), size_of::<Block>());
    for size in [15, 45, 200] {
        let mut r = Rng(42);
        let v: Vec<Body> = (0..4000).map(|_| { let mut b = Body::default(); body(&mut r, size, true, &mut b); b }).collect();
        let n: usize = v.iter().map(|b| b.insts.len()).sum();
        let (mut out, mut map, mut uses, mut x) = (Body::default(), Vec::new(), Vec::new(), 0u64);
        let mut best = [f64::MAX; 5];
        for _ in 0..15 {
            let t = Instant::now();
            for b in &v { for i in &b.insts { x = x.wrapping_add((i.op as u64) << (i.ty as u64) ^ i.a.0 as u64); } }
            best[0] = best[0].min(t.elapsed().as_secs_f64());
            let t = Instant::now();
            for b in &v { b.copy_into(&mut out, &mut map, &mut uses, |_, i| i); x ^= out.insts.len() as u64; }
            best[1] = best[1].min(t.elapsed().as_secs_f64());
            let t = Instant::now();
            for b in &v { x ^= b.hash(); }
            best[2] = best[2].min(t.elapsed().as_secs_f64());
            let t = Instant::now();
            for b in &v { out.clone_from(b); out.fill(&Fill { types: &[(24, 8, 24)], known: &[7], method: &|t, m| (t + m) as u64, drop: &|t| t as u64 }); x ^= out.consts.len() as u64; }
            let four = t.elapsed();
            let mut d = Draft::default();
            let t = Instant::now();
            for b in &v {
                d.clear();
                (d.body.consts.extend_from_slice(&b.consts), d.body.syms.extend_from_slice(&b.syms), d.body.slots.extend_from_slice(&b.slots));
                (d.body.types.extend_from_slice(&b.types), d.body.sigs.extend_from_slice(&b.sigs), d.body.args.extend_from_slice(&b.args));
                (d.body.facts.extend_from_slice(&b.facts), d.body.fact_of.extend_from_slice(&b.fact_of), d.body.lists.extend_from_slice(&b.lists));
                for q in &b.blocks { d.block(q.cold != 0, q.landing != 0); }
                for (k, q) in b.blocks.iter().enumerate() { for n in q.start..q.end { d.push(k as u32, b.insts[n as usize], b.place[n as usize]); } }
                d.finish(&mut out);
                x ^= out.insts.len() as u64;
            }
            best[4] = best[4].min(t.elapsed().as_secs_f64());
            best[3] = best[3].min(four.as_secs_f64());
        }
        let ns = best.map(|s| s * 1e9 / n as f64);
        println!("{:5.1} instructions a body: read {:.2}, copy pass {:.2}, hash {:.2}, clone and fill {:.2}, draft and finish {:.2} ns per instruction; copy pass {:.0} ns per body ({x:x})", n as f64 / v.len() as f64, ns[0], ns[1], ns[2], ns[3], ns[4], ns[1] * n as f64 / v.len() as f64);
    }
}
