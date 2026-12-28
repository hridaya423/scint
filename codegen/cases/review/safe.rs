#[no_mangle] #[inline(never)]
pub fn transform(x:u32)->u32 {
    match char::from_u32(x) {
        Some(c) => std::hint::black_box(c) as u32,
        None => x & 0xffffff,
    }
}
fn main() {
    for n in [0x00000061,0xd800,0x110000,0xff000041] {println!("{}",transform(std::hint::black_box(n)));}
}
