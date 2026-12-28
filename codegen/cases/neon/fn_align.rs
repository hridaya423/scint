// Reproduces ignored function alignment in code/generator/fill/src/emit.rs:203 (hardcoded align: 16).
// Run on Linux x86-64:
//   RUSTC_BOOTSTRAP=1 rustc -C opt-level=2 repro_fn_align.rs -o /tmp/align_stock && /tmp/align_stock
//   RUSTC_BOOTSTRAP=1 rustc -Z codegen-backend=/root/stable/fill/target/release/libfill.so \
//     -C opt-level=2 repro_fn_align.rs -o /tmp/align_stable && /tmp/align_stable
// Expected: 0   Actual (code/generator): 48 (or 16/32)   (Fixed in code/generator-debug)

#![feature(fn_align)]

#[inline(never)]
#[rustc_align(64)]
pub fn aligned64() -> usize {
    aligned64 as *const () as usize
}

fn main() {
    println!("{}", aligned64() % 64);
}
