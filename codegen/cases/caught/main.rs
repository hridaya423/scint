#[inline(never)]
fn breaks_here(x: u64) -> u64 {
    x.wrapping_mul(3) ^ 5
}
fn main() {
    println!("{}", breaks_here(std::env::args().count() as u64));
}
