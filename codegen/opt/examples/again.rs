//! again FILE: a form as text (lines with `;` are left out) once more through the optimizer, printed after each walk that changes it.
fn main() {
    let t = std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap();
    let body: Vec<&str> = t.lines().filter(|l| !l.starts_with(';')).collect();
    let mut b = form::text::read(&body.join("\n")).unwrap();
    println!("{} instructions", b.insts.len());
    opt::Opt::default().run(&mut b);
    println!("{}", form::text::write(&b));
}
