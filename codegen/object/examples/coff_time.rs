//! Time the Windows COFF writer with unwind info, line tables and relocations.
#[cfg(not(target_os = "windows"))]
fn main() {
    eprintln!("coff_time requires Windows");
    std::process::exit(1);
}

#[cfg(target_os = "windows")]
fn main() {
    use object::{Change::*, *};
    use std::sync::Arc;
    use std::time::Instant;

    let n: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(5000);
    assert!((1..=8191).contains(&n), "choose 1–8191 functions to fit four sections per function in COFF");
    let code = vec![0x90u8; 400];
    let names: Vec<String> = (0..n).map(|k| format!("some_function_of_usual_length_{k}")).collect();
    for debug in [false, true] {
        let mut times = [0.0; 15];
        let mut size = 0;
        for time in &mut times {
            let t = Instant::now();
            let mut o = Object::new(debug.then_some((4, ["p", "main.rs", "/d"])));
            let file = o.file("main.rs");
            let routine = Arc::new(Routine {
                name: "some_function_of_usual_length",
                short: Name::from("some_function_of_usual_length"),
                file: Arc::from("main.rs"),
                line: 1,
                within: Within::Unit,
                result: None,
                params: Vec::new(),
                main: false,
                external: true,
            });
            let routine = o.routine(&routine);
            let syms: Vec<Sym> = names.iter().map(|_| o.function_symbol(Reach::Hidden)).collect();
            for (k, name) in names.iter().enumerate() {
                let rels: [Rel; 6] = std::array::from_fn(|j| Rel { at: 20 + 60 * j as u32, kind: Kind::Pc32, sym: syms[(k * 7 + j) % n], add: -4 });
                let lines: [Line; 12] = std::array::from_fn(|j| Line { at: 30 * j as u32, file, line: (k + j * 3 % 7) as u32, column: j as u32 });
                o.function(&Function {
                    sym: syms[k],
                    name,
                    routine: debug.then_some(routine),
                    blocks: &[],
                    variables: &[],
                    pieces: &[],
                    places: &[],
                    code: &code,
                    align: 16,
                    rels: &rels,
                    calls: &[],
                    lines: &lines,
                    frame: &[(1, Size(16)), (1, Saved(3, 16)), (5, Size(48))],
                });
            }
            assert_eq!(o.error(), None);
            let out = o.finish(&[], &[]);
            size = out.len();
            *time = t.elapsed().as_secs_f64();
        }
        times.sort_by(f64::total_cmp);
        let median = times[times.len() / 2];
        println!("{n} functions, debug info {debug}: median {:.2} ms, {:.1} MB", median * 1e3, size as f64 / 1e6);
    }
}
