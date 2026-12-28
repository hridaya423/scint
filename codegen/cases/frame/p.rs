#[inline(never)]
fn deep(n: usize) -> u8 { let a = [n as u8; 100_000]; std::hint::black_box(&a)[n] }
#[inline(never)]
fn wide(n: usize) -> u8 { let a = [n as u8; 65_536]; std::hint::black_box(&a)[n] }
fn main() { println!("{} {}", deep(3), wide(4)); }
