//! loopcost DIR: nanoseconds per instruction of the loop and grouping passes on forms that are already optimized.
use form::*;
fn main() {
    let mut all = vec![];
    for p in std::fs::read_dir(std::env::args().nth(1).unwrap()).unwrap().map(|e| e.unwrap().path()) {
        let t = std::fs::read_to_string(p).unwrap();
        let mut data = opt::data::Data::default(); let _ = &mut data;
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
    let (mut lanes, mut bundle, mut sides, mut sink) = (opt::lanes::Lanes::default(), opt::bundle::Bundle::default(), opt::sides::Sides::default(), opt::sink::Sink::default());
    for _ in 0..5 {
        let mut c = all.clone();
        let mut spent = [0f64; 6];
        for k in 0..6 {
            let t = std::time::Instant::now();
            for (b, d) in &mut c {
                match k {
                    0 => { lanes.run(b, &mut spare, d); }
                    1 => { bundle.run(b, &mut spare); }
                    2 => { sides.run(b, &mut spare); }
                    3 => { opt::halves::halves(b, &mut spare); }
                    4 => { opt::carry::carries(b, &mut spare); }
                    _ => { sink.run(b, &mut spare); }
                }
            }
            spent[k] = t.elapsed().as_nanos() as f64 / n as f64;
        }
        let after: usize = c.iter().map(|b| b.0.insts.len()).sum();
        println!("{:.1} ns per instruction: lanes {:.1}, bundle {:.1}, sides {:.1}, halves {:.1}, carry {:.1}, sink {:.1}; {} bodies, {n} to {after} instructions", spent.iter().sum::<f64>(), spent[0], spent[1], spent[2], spent[3], spent[4], spent[5], all.len());
    }
}
