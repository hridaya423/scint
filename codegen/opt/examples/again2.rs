fn main() {
    let t = std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap();
    let body: Vec<&str> = t.lines().filter(|l| !l.starts_with(';')).collect();
    let mut b = form::text::read(&body.join("\n")).unwrap();
    let (mut w, mut s) = (opt::walk::Walk::default(), form::Body::default());
    for k in 0..4 {
        println!("{k}: paired {} loops {} insts {}", opt::walk::paired(&b), w.loops, b.insts.len());
        w.run(&mut b, &mut s);
    }
}
