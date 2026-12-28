use std::hint::black_box as bb;
#[inline(always)] fn one(n: u32) -> u32 { two(n) + 1 }
#[inline(always)] fn two(n: u32) -> u32 { if n == 7 { println!("{}", std::backtrace::Backtrace::force_capture()); } n * 2 }
#[inline(always)] fn again(n: u32) -> u32 { if n == 0 { println!("{}", std::backtrace::Backtrace::force_capture()); 0 } else { again(n - 1) + 1 } }
#[inline(always)] fn ping(n: u32) -> u32 { if n == 0 { println!("{}", std::backtrace::Backtrace::force_capture()); 0 } else { pong(n - 1) + 1 } }
#[inline(always)] fn pong(n: u32) -> u32 { ping(n) }
#[inline] fn hint(n: u32) -> u32 { one(n) }
struct D(u32);
impl Drop for D { #[inline(always)] fn drop(&mut self) { println!("drop {}", self.0 + one(1)); } }
#[target_feature(enable = "avx2")] #[inline] fn wide(n: u32) -> u32 { one(n) }
fn main() {
    println!("{} {} {}", one(bb(7)), again(bb(2)), ping(bb(2)));
    println!("{}", hint(bb(7)));
    if is_x86_feature_detected!("avx2") { println!("{}", unsafe { wide(bb(7)) }); }
    let f: fn(u32) -> u32 = one; println!("{}", bb(f)(bb(7)));
    let r = std::panic::catch_unwind(|| { let _d = D(bb(3)); let v: Result<u32, u32> = Err(bb(4)); v.unwrap() }); println!("{}", r.is_err());
    let o: Option<u32> = bb(None); let _d = D(bb(5)); o.expect("nothing there");
}
