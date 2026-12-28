#[repr(C)]
struct Triple(u64,u64,u64);
extern "C" { fn take(fixed:i32, ...) -> u64; }
fn main() {
    println!("{}", unsafe { take(7, Triple(11,22,33),44u64) });
}
