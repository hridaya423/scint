//! What the optimizer does to real bodies, and its time. bodies DIRECTORY...
use form::*;
use std::time::Instant;

fn main() {
    let mut p = form::world::Program::default();
    for d in std::env::args().skip(1) {
        for f in std::fs::read_dir(d).unwrap().map(|f| f.unwrap().path()).filter(|f| f.extension().is_some_and(|e| e == "form")) {
            p.read(f.file_stem().unwrap().to_str().unwrap(), &std::fs::read_to_string(&f).unwrap()).unwrap();
        }
    }
    let count = |all: &[Body]| {
        let mut n = [0usize; 7];
        for b in all {
            n[0] += b.slots.len();
            n[1] += b.insts.len();
            n[2] += b.insts.iter().filter(|i| i.op == Op::Param).count();
            n[3] += b.insts.iter().filter(|i| matches!(i.op, Op::Load | Op::Store)).count();
            n[4] += b.insts.iter().filter(|i| matches!(i.op, Op::Copy)).count();
            n[5] += b.insts.iter().filter(|i| matches!(i.op, Op::Call | Op::Invoke)).count();
            n[6] += b.blocks.len();
        }
        n
    };
    let before: Vec<Body> = p.bodies().map(|b| b.clone()).collect();
    let mut after = vec![];
    let mut o = opt::Opt::default();
    let mut best = f64::MAX;
    for _ in 0..7 {
        after = before.clone();
        let t = Instant::now();
        after.iter_mut().for_each(|b| o.run(b));
        best = best.min(t.elapsed().as_secs_f64());
    }
    let (mut wrong, mut already) = (0, 0);
    for (b, a) in after.iter().zip(&before) {
        if let Err(e) = form::verify::verify_final(b) {
            if form::verify::verify_final(a).is_err() {
                already += 1;
                continue;
            }
            wrong += 1;
            if wrong < 4 {
                println!("{e}");
            }
        }
    }
    let (x, y) = (count(&before), count(&after));
    println!("{} functions, {wrong} wrong, {already} already before; {:.1} ns per instruction before", before.len(), best * 1e9 / x[1] as f64);
    for (k, name) in ["slots", "instructions", "parameters", "loads and stores", "copies", "calls", "blocks"].iter().enumerate() {
        println!("  {name}: {} -> {} ({:.0}%)", x[k], y[k], 100.0 * y[k] as f64 / x[k].max(1) as f64);
    }
    println!("  refused for size {}", o.slots.refused_size);
    let (mut why, mut size) = (std::collections::BTreeMap::new(), 0u64);
    for b in &after {
        let mut out = vec![None; b.slots.len()];
        let mut slot = vec![usize::MAX; b.insts.len()];
        for (v, i) in b.insts.iter().enumerate() {
            let of = |r: Ref| if let Kind::Value(v) = r.kind() { slot[v as usize] } else { usize::MAX };
            if i.op == Op::SlotAddr {
                slot[v] = i.c as usize;
            } else if i.op == Op::Offset && of(i.a) != usize::MAX && tidy(b, i.b) {
                slot[v] = of(i.a);
            } else {
                let mut seen = |r: Ref, how: &'static str| {
                    let s = of(r);
                    if s != usize::MAX && (out[s].is_none() || !how.starts_with("plain")) {
                        out[s] = Some(how);
                    }
                };
                let [x, y, z] = i.op.operands();
                match i.op {
                    Op::Load | Op::Set | Op::Copy => {
                        seen(i.a, "plain");
                        seen(i.b, "plain");
                    }
                    Op::Store => {
                        seen(i.a, "plain");
                        seen(i.b, "stored");
                    }
                    _ => {
                        [(x, i.a), (y, i.b), (z, Ref(i.c))].into_iter().filter(|x| x.0).for_each(|(_, r)| seen(r, i.op.name()));
                        if i.op.has_list() {
                            b.list_operands(i, |k| seen(Ref(b.list(i.c)[k]), i.op.name()));
                        }
                    }
                }
            }
        }
        for (s, w) in b.slots.iter().zip(out) {
            if let Const::Bits(n) = s.size {
                size += n;
                let w = w.unwrap_or("nothing");
                *why.entry(if w == "plain" { if n > 512 { "plain, large" } else { "plain, small" } } else { w }).or_insert(0) += 1;
            }
        }
    }
    println!("  why slots stay: {why:?}, {size} bytes");
}
fn tidy(b: &Body, r: Ref) -> bool {
    opt::tidy::known(b, r).is_some()
}
