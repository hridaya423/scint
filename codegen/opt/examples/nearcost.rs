//! nearcost DIR: nanoseconds per instruction of `near` on forms that are already optimized.
use form::*;
fn main() {
    let mut all = vec![];
    for p in std::fs::read_dir(std::env::args().nth(1).unwrap()).unwrap().map(|e| e.unwrap().path()) {
        let t = std::fs::read_to_string(p).unwrap();
        let mut data = opt::data::Data::default();
        for (k, l) in t.lines().filter(|l| l.starts_with("symbol ")).enumerate() {
            if l.ends_with(" memcmp") || l.ends_with(" bcmp") {
                data.compares(k as u32);
            }
        }
        let mut l = t.lines();
        while let Some(x) = l.next() {
            if x.starts_with("function ") {
                let b: Vec<&str> = l.by_ref().take_while(|l| *l != "end").collect();
                all.push((form::text::read(&b.join("\n")).unwrap(), data.clone()));
            }
        }
    }
    let n: usize = all.iter().map(|b| b.0.insts.len()).sum();
    let mut spare = Body::default();
    for _ in 0..5 {
        let mut c = all.clone();
        let t = std::time::Instant::now();
        let did = c.iter_mut().filter_map(|(b, d)| { let _ = &d; opt::near::nears(b, &mut spare) }.then_some(())).count();
        let t = t.elapsed().as_nanos() as f64;
        let after: usize = c.iter().map(|b| b.0.insts.len()).sum();
        println!("{:.1} ns per instruction, {did} of {} bodies changed, {n} to {after} instructions", t / n as f64, all.len());
    }
}
