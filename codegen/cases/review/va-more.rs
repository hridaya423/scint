use std::hint::black_box as b;
#[repr(C)] #[derive(Clone, Copy)] struct Three(u64, u64, u64);
#[repr(C)] #[derive(Clone, Copy)] struct Two(u64, u64);
#[repr(C)] #[derive(Clone, Copy)] struct Mixed(f64, u64);
#[repr(C)] #[derive(Clone, Copy)] struct Floats(f64, f64);
#[repr(C)] #[derive(Clone, Copy)] struct Small(u32, u16);
#[repr(C, align(16))] #[derive(Clone, Copy)] struct Wide(u64, u64, u64, u64);
struct Loud(u64);
impl Drop for Loud { fn drop(&mut self) { println!("drop {}", self.0) } }
unsafe extern "C-unwind" { fn mix(kinds: *const std::ffi::c_char, ...) -> u64; }
macro_rules! show { ($k:literal $(, $x:expr)*) => { println!("{} {:x}", $k, mix(concat!($k, "\0").as_ptr().cast() $(, b($x))*)) } }
fn main() { unsafe {
    let _keep = Loud(b(1)); // `mix` may unwind, so each call here is an invoke
    show!("");
    show!("ildp", -5i32, 1u64 << 40, 2.5f64, &77u64 as *const u64);
    show!("3l", Three(11, 22, 33), 44u64);
    show!("l3l3i", 1u64, Three(2, 3, 4), 5u64, Three(6, 7, 8), 9i32);
    show!("2l", Two(1, 2), 3u64);
    show!("llll2l", 1u64, 2u64, 3u64, 4u64, Two(5, 6), 7u64); // one register left: the pair goes to the stack, the last number takes the register
    show!("lllll2l", 1u64, 2u64, 3u64, 4u64, 5u64, Two(6, 7), 8u64);
    show!("mmmmmmml", Mixed(1., 2), Mixed(3., 4), Mixed(5., 6), Mixed(7., 8), Mixed(9., 10), Mixed(11., 12), Mixed(13., 14), 15u64);
    show!("fffffd", Floats(1., 2.), Floats(3., 4.), Floats(5., 6.), Floats(7., 8.), Floats(9., 10.), 11f64);
    show!("ddddddddddl", 1f64, 2f64, 3f64, 4f64, 5f64, 6f64, 7f64, 8f64, 9f64, 10f64, 11u64);
    show!("dddddddfd", 1f64, 2f64, 3f64, 4f64, 5f64, 6f64, 7f64, Floats(8., 9.), 10f64);
    show!("sis", Small(1, 2), 3i32, Small(4, 5));
    show!("lw", 1u64, Wide(2, 3, 4, 5));
    show!("llllllwlw3", 1u64, 2u64, 3u64, 4u64, 5u64, 6u64, Wide(7, 8, 9, 10), 11u64, Wide(12, 13, 14, 15), Three(16, 17, 18));
} }
