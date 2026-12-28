//! Time and size for one object with many functions, each with 4 calls, one landing pad, 12 lines and 6 relocations.
use object::{Change::*, *};
use std::time::Instant;
fn main() {
    let n: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(5000);
    let code = vec![0x90u8; 400];
    let names: Vec<String> = (0..n).map(|k| format!("_RNvNtNtCs8uuN1nrGffB_4core6option13some_function_of_usual_length{k}")).collect();
    for debug in [false, true] {
        let mut best = f64::MAX;
        let mut size = 0;
        for _ in 0..15 {
            let t = Instant::now();
            let mut o = Object::new(debug.then_some((4, ["p", "main.rs", "/d"])));
            let file = o.file("main.rs");
            let syms: Vec<Sym> = names.iter().map(|_| o.function_symbol(Reach::Hidden)).collect();
            for (k, name) in names.iter().enumerate() {
                let rels: [Rel; 6] = std::array::from_fn(|j| Rel { at: 20 + 60 * j as u32, kind: Kind::Plt32, sym: syms[(k * 7 + j) % n], add: -4 });
                let calls: [Call; 4] = std::array::from_fn(|j| Call { start: 19 + 60 * j as u32, end: 24 + 60 * j as u32, pad: if j == 1 { Pad::Cleanup(300) } else { Pad::None } });
                let lines: [Line; 12] = std::array::from_fn(|j| Line { at: 30 * j as u32, file, line: (k + j * 3 % 7) as u32, column: j as u32 });
                o.function(&Function { sym: syms[k], name, routine: None, blocks: &[], variables: &[], pieces: &[], places: &[], code: &code, align: 16, rels: &rels, calls: &calls, lines: &lines, frame: &[(1, Size(16)), (1, Saved(3, 16)), (5, Size(48)), (390, Size(16)), (391, Size(8))] });
            }
            let out = o.finish(&[], &[]);
            size = out.len();
            best = best.min(t.elapsed().as_secs_f64());
        }
        println!("{n} functions, debug info {debug}: {:.2} ms, {:.2} us per function, {:.1} MB", best * 1e3, best * 1e6 / n as f64, size as f64 / 1e6);
    }
}
