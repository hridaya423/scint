//! Runs a program that the back end wrote as text. world DIRECTORY... FUNCTION; FUNCTION is the end of a symbol's name.
use form::world::{Program, World};

fn main() {
    // The interpreter calls itself for every call of the program.
    std::thread::Builder::new().stack_size(8 << 30).spawn(all).unwrap().join().unwrap();
}
fn all() {
    let mut a: Vec<String> = std::env::args().skip(1).collect();
    let main = a.pop().expect("a function");
    let mut p = Program::default();
    for d in a {
        for f in std::fs::read_dir(d).unwrap().map(|f| f.unwrap().path()).filter(|f| f.extension().is_some_and(|e| e == "form")) {
            // std is built with both ways to panic; a program links one.
            if f.file_name().unwrap().to_str().unwrap().starts_with("panic_abort") {
                continue;
            }
            let text = std::fs::read_to_string(&f).unwrap();
            p.read(f.file_stem().unwrap().to_str().unwrap(), &text).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
        }
    }
    if std::env::var_os("COPIES").is_some() {
        // Every function goes through a copy, which must change nothing.
        let (mut out, mut map, mut uses) = Default::default();
        for b in p.bodies() {
            b.copy_into(&mut out, &mut map, &mut uses, |_, i| i);
            form::verify::verify_final(&out).unwrap();
            std::mem::swap(b, &mut out);
        }
    }
    if std::env::var_os("OPT").is_some() {
        let mut o = opt::Opt::default();
        for b in p.bodies() {
            let before = b.clone();
            o.run(b);
            if form::verify::verify_final(&before).is_err() {
                continue;
            }
            form::verify::verify_final(b).unwrap_or_else(|e| panic!("{e}\n{}\n====\n{}", form::text::write(&before), form::text::write(b)));
        }
    }
    let mut w = World::new(p);
    let name = w.names().find(|n| n.ends_with(&main)).expect("no such function").to_string();
    w.memory.promises = std::env::var("PROMISES").map_or(0, |v| v.parse().unwrap());
    w.memory.facts = std::env::var_os("FACTS").is_some();
    let steps = 20_000_000_000;
    let r = if std::env::var_os("STRING").is_some() { w.run_for_text(&name, steps) } else { w.run(&name, &[], steps) };
    if w.memory.promises > 0 {
        eprintln!("{} pairs of accesses promised to be apart", w.memory.kept);
    }
    use std::io::Write;
    std::io::stdout().write_all(&w.output).unwrap();
    std::io::stderr().write_all(&w.errors).unwrap();
    match r {
        Ok(Ok(_)) => {}
        Ok(Err(_)) => {
            eprintln!("an exception left the program");
            std::process::exit(101);
        }
        Err(e) => {
            eprintln!("undefined: {e}");
            std::process::exit(2);
        }
    }
}
