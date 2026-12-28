//! `cargo run --release --example kept FILE...`: the parts of stored units in bytes, and what the program made of them has.
use form::store::*;
fn main() {
    let files: Vec<Vec<u8>> = std::env::args().skip(1).map(|f| std::fs::read(f).unwrap()).collect();
    let units: Vec<Reader> = files.iter().map(|f| Reader::new(f, 0).unwrap()).collect();
    println!("{} units, {} bytes", files.len(), files.iter().map(|f| f.len()).sum::<usize>());
    let t = std::time::Instant::now();
    let p = Program::new(units).unwrap();
    println!("joined in {:?}", t.elapsed());
    let (mut n, mut insts, mut data, mut out, mut b) = ([0; 4], 0, 0, String::new(), form::Body::default());
    for id in 0..p.len() as u32 {
        let s = p.symbol(id).unwrap();
        match (s.home, s.what) {
            (Home::Form, What::Function) => {
                p.body(id, &mut b).unwrap();
                form::verify::verify_final(&b).unwrap_or_else(|e| panic!("{}: {e:?}", s.name));
                (n[0], insts) = (n[0] + 1, insts + b.insts.len());
            }
            (Home::Form, _) => (n[1], data) = (n[1] + 1, data + p.data(id).unwrap().bytes.len()),
            (Home::Object, _) => n[2] += 1,
            _ => n[3] += 1,
        }
        if s.home == Home::Form && s.flags & GLOBAL != 0 {
            out += s.name;
            out.push('\n');
        }
    }
    println!("functions {}, data {}, in objects {}, elsewhere {}; form instructions {insts}, bytes of data {data}", n[0], n[1], n[2], n[3]);
    std::fs::write("names.txt", out).unwrap();
}
