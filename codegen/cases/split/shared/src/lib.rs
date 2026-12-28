use std::arch::asm;
#[inline]
pub fn twice(x: u64) -> u64 {
    let mut y = x;
    unsafe { asm!("add {0}, {0}", inout(reg) y) };
    y + inner(x)
}
#[inline(never)]
fn inner(x: u64) -> u64 {
    x % 10
}
pub fn many(v: &[u64]) -> Vec<u64> {
    v.iter().map(|&x| twice(x)).collect()
}
