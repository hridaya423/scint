use std::arch::aarch64::*;

#[inline(never)]
#[target_feature(enable = "neon")]
unsafe fn table_lookup(table: [u8; 16], index: [u8; 16]) -> [u8; 16] {
    let t = vld1q_u8(table.as_ptr());
    let i = vld1q_u8(index.as_ptr());
    let out = vqtbl1q_u8(t, i);
    let mut result = [0u8; 16];
    vst1q_u8(result.as_mut_ptr(), out);
    result
}

fn main() {
    let table = [10u8, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160];
    let index = [0u8, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    let out = unsafe { table_lookup(table, index) };
    println!("{out:?}");
}
