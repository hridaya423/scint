//! Time one Mach-O object with many functions, data symbols, externs and DWARF lines.
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("macho_time requires Apple Silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    use object::macho::{Fix, FunctionDebug, MachO, Reloc, SymKind};
    use object::{Call, Line, Pad, Place, Reach};
    use std::time::Instant;

    let n: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(5000);
    assert!((1..=1_000_000).contains(&n));
    let code = vec![0x1fu8; 400];
    let names: Vec<String> = (0..n).map(|k| format!("_RNvNtNtCs8uuN1nrGffB_4core6option13some_function_of_usual_length{k}")).collect();
    for debug in [false, true] {
        let mut times = [0.0; 15];
        let mut size = 0;
        for time in &mut times {
            let t = Instant::now();
            let mut m = MachO::new();
            if debug {
                m.set_debug(4, "scint", "main.rs", "/d").unwrap();
            }
            for i in 0..100 {
                m.extern_symbol(n as u32 + 1000 + i as u32, &format!("extern_symbol_with_a_usual_length_{i}"), SymKind::Function);
            }
            for k in 0..n {
                let rels: [Reloc; 6] = std::array::from_fn(|j| Reloc {
                    at: 20 + 60 * j as u32,
                    sym: ((k * 7 + j) % n) as u32,
                    add: -4,
                    fix: Fix::Branch26,
                });
                let calls: [Call; 4] = std::array::from_fn(|j| Call {
                    start: 19 + 60 * j as u32,
                    end: 24 + 60 * j as u32,
                    pad: if j == 1 { Pad::Cleanup(300) } else { Pad::None },
                });
                m.function(k as u32, &names[k], Reach::Hidden, 16, &code, &rels, &calls).unwrap();
                if debug {
                    let lines: Vec<Line> = (0..12).map(|j| Line { at: 30 * j as u32, file: 0, line: (k + j * 3 % 7) as u32, column: j as u32 }).collect();
                    m.set_function_debug(k as u32, FunctionDebug { routine: None, lines, blocks: vec![], variables: vec![], pieces: vec![], places: vec![] }).unwrap();
                }
            }
            for i in 0..1000 {
                let bytes = vec![i as u8; 64];
                let rels: [Reloc; 2] = std::array::from_fn(|j| Reloc { at: 8 * j as u32, sym: ((i * 3 + j) % n) as u32, add: 0, fix: Fix::Abs64 });
                m.data(n as u32 + i as u32, &format!("data_symbol_with_a_usual_length_{i}"), Reach::Hidden, Place::ReadOnly, 8, &bytes, 64, &rels).unwrap();
            }
            let out = m.finish_with(&[], &[]).unwrap();
            size = out.len();
            *time = t.elapsed().as_secs_f64();
        }
        times.sort_by(f64::total_cmp);
        let median = times[times.len() / 2];
        println!("{n} functions, debug info {debug}: median {:.2} ms, {:.2} us per function, {:.1} MB", median * 1e3, median * 1e6 / n as f64, size as f64 / 1e6);
    }
}
