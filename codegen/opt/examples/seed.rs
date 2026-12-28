use form::*;
fn main() {
    // seed FILE: joins the slots of one body and prints both.
    let t = std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap();
    let mut b = form::text::read(&t).unwrap(); let mut s = Body::default(); let mut j = opt::join::Join::default();
    j.run(&mut b, &mut s, false); println!("{}\n{}", j.joined, form::text::write(&b));
}
