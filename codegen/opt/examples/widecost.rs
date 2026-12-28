//! widecost DIR: nanoseconds per instruction of `wide` on forms that are already optimized.
use form::*;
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
    let (mut spare, mut wide) = (Body::default(), opt::wide::Wide::default());
    for _ in 0..5 {
        let mut c = all.clone();
        let t = std::time::Instant::now();
        let gone: usize = c.iter_mut().map(|b| wide.run(b, &mut spare)).sum();
        println!("{:.1} ns per instruction, {gone} of {n} instructions went, {} bodies", t.elapsed().as_nanos() as f64 / n as f64, all.len());
    }
}
