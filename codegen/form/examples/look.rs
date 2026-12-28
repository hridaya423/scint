//! Reads .form files, checks every body for the machine part, counts them. look FILE...
fn main() {
    for f in std::env::args().skip(1) {
        let mut p = form::world::Program::default();
        p.read("u", &std::fs::read_to_string(&f).unwrap()).unwrap();
        let (mut n, mut wrong, mut insts) = (0, 0, 0);
        for b in p.bodies() {
            n += 1;
            insts += b.insts.len();
            wrong += form::verify::verify_final(b).is_err() as u32;
        }
        // The scan for Touch, over all bodies, best of 20.
        let mut t = form::touch::Touch::default();
        let best = (0..20).map(|_| {
            let s = std::time::Instant::now();
            p.bodies().for_each(|b| t.read(b));
            s.elapsed()
        }).min().unwrap();
        println!("scan for Touch: {:.1} ns per instruction", best.as_nanos() as f64 / insts as f64);
        println!("{f}: {n} bodies, {insts} instructions, {wrong} wrong");
    }
}
