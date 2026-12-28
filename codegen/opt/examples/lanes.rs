//! Loops that `lanes` changes in dumped functions (OPT_SHOW), and its time. `lanes FILE [show]`
use form::*;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let text = std::fs::read_to_string(&a[1]).unwrap();
    let mut bodies = vec![];
    for (k, t) in text.split("; BEFORE\n").enumerate() {
        let Some((_, after)) = t.split_once("; AFTER\n") else { continue };
        let form: String = after.lines().filter(|l| !l.starts_with(';') && !l.is_empty()).map(|l| format!("{l}\n")).collect();
        match form::text::read(&form) {
            Ok(b) => bodies.push((k, b)),
            Err(e) => println!("{k}: {e}"),
        }
    }
    let (mut l, mut s, mut out) = (opt::lanes::Lanes::default(), opt::sides::Sides::default(), Body::default());
    let (mut o, mut total) = (opt::Opt::default(), 0);
    for (k, b) in &bodies {
        let mut c = b.clone();
        if std::env::var_os("AGAIN").is_some() {
            o.run(&mut c);
        }
        let y = o.bytes.run(&mut c, &mut out);
        if y > 0 {
            o.walk.run(&mut c, &mut out);
        }
        let middle = c.insts.len();
        let n = l.run(&mut c, &mut out, &Default::default());
        let m = s.run(&mut c, &mut out);
        total += middle;
        if n + m + y > 0 {
            form::verify::verify_final(&c).unwrap();
            println!("{k}: {n} loops, {m} groups, {y} from bytes, {} to {middle} to {} instructions", b.insts.len(), c.insts.len());
            if a.len() > 2 {
                println!("{}", form::text::write(&c));
            }
        }
    }
    println!("{total} instructions after bytes");
    let count: usize = bodies.iter().map(|b| b.1.insts.len()).sum();
    let mut best = f64::MAX;
    for _ in 0..7 {
        let mut all: Vec<Body> = bodies.iter().map(|b| b.1.clone()).collect();
        let t = std::time::Instant::now();
        for b in &mut all {
            if o.bytes.run(b, &mut out) > 0 {
                o.walk.run(b, &mut out);
            }
            l.run(b, &mut out, &Default::default());
            s.run(b, &mut out);
        }
        best = best.min(t.elapsed().as_nanos() as f64);
    }
    println!("{} functions, {count} instructions, {:.1} ns each", bodies.len(), best / count as f64);
}
