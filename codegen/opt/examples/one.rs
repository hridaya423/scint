//! one PASS FILE: runs one pass on a form in text and prints it.
use form::*;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut b = form::text::read(&std::fs::read_to_string(&a[2]).unwrap()).unwrap();
    let mut out = Body::default();
    let n = match a[1].as_str() {
        "rest" => opt::rest::rests(&mut b, &mut out) as usize,
        "carry" => opt::carry::carries(&mut b, &mut out) as usize,
        "bundle" => opt::bundle::Bundle::default().run(&mut b, &mut out),
        "sides" => opt::sides::Sides::default().run(&mut b, &mut out),
        "sink" => opt::sink::Sink::default().run(&mut b, &mut out),
        "walk" => { opt::walk::Walk::default().run(&mut b, &mut out); 0 }
        "loops" => opt::thread::Thread::default().loops(&mut b, &mut out) as usize,
        "ways" => { let mut o = opt::Opt::default(); o.walk.run(&mut b, &mut out); o.ways(&mut b, &mut out, 2, 3); 0 }
        x => panic!("no pass {x}"),
    };
    println!("{n}\n{}", form::text::write(&b));
}
