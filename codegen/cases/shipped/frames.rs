use std::hint::black_box;

#[unsafe(no_mangle)]
#[inline(never)]
pub fn leaf(x: u64) -> u64 {
    x.rotate_left(13)
}

#[repr(align(64))]
struct Pages([u8; 16384]);

#[unsafe(no_mangle)]
#[inline(never)]
pub fn parent(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64, h: u64) -> u64 {
    let mut pages = Pages([a as u8; 16384]);
    let p = black_box(&mut pages);
    assert_eq!((p as *mut Pages).addr() % 64, 0);
    if h == 0 {
        panic!("through a probed frame");
    }
    leaf(a ^ b ^ c ^ d ^ e ^ f ^ g ^ h) + p.0[16383] as u64
}
