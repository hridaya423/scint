//! pickcost DIR: nanoseconds per instruction of `pick` on forms that are already optimized (what `unit` wrote with NOPICK=1).
fn main() {
    let mut all = vec![];
    for p in std::fs::read_dir(std::env::args().nth(1).unwrap()).unwrap().map(|e| e.unwrap().path()) {
        let t = std::fs::read_to_string(p).unwrap();
        let mut l = t.lines();
        while let Some(x) = l.next() {
            if x.starts_with("function ") {
                let b: Vec<&str> = l.by_ref().take_while(|l| *l != "end").collect();
                all.push(form::text::read(&b.join("\n")).unwrap());
            }
        }
    }
    let n: usize = all.iter().map(|b| b.insts.len()).sum();
    let mut spare = form::Body::default();
    for _ in 0..5 {
        let mut c = all.clone();
        let t = std::time::Instant::now();
        let did = c.iter_mut().filter_map(|b| opt::pick::picks(b, &mut spare).then_some(())).count();
        let t = t.elapsed().as_nanos() as f64;
        let big: usize = c.iter().zip(&all).filter(|x| x.0 != x.1).map(|x| x.1.insts.len()).sum();
        let s: usize = c.iter().flat_map(|b| &b.insts).filter(|i| i.op == form::Op::Select).count();
        println!("{:.1} ns per instruction, {did} of {} bodies changed, {s} selects, {n} instructions, {big} in changed bodies", t / n as f64, all.len());
    }
}
