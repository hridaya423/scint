use std::arch::aarch64::*;

#[inline(never)]
fn bytes(v: uint8x16_t) -> [u8; 16] {
    let mut out = [0u8; 16];
    unsafe { vst1q_u8(out.as_mut_ptr(), v) };
    out
}

#[inline(never)]
fn make(vals: [u8; 16]) -> uint8x16_t {
    unsafe { vld1q_u8(vals.as_ptr()) }
}

#[inline(never)]
fn gt_bytes(v: uint8x16_t) -> [u8; 16] {
    unsafe { bytes(vcgtzq_s8(vreinterpretq_s8_u8(v))) }
}

#[inline(never)]
fn mask_of(v: uint8x16_t) -> u64 {
    unsafe {
        let not_zero: uint16x8_t = vreinterpretq_u16_u8(vcgtzq_s8(vreinterpretq_s8_u8(v)));
        let narrowed: uint8x8_t = vshrn_n_u16(not_zero, 4);
        vget_lane_u64(vreinterpret_u64_u8(narrowed), 0)
    }
}

#[inline(never)]
unsafe fn llvm_sum16_i8(
    a0: i8, a1: i8, a2: i8, a3: i8, a4: i8, a5: i8, a6: i8, a7: i8,
    a8: i8, a9: i8, a10: i8, a11: i8, a12: i8, a13: i8, a14: i8, a15: i8,
) -> i64 {
    unsafe { std::arch::asm!("nop") };
    a0 as i64 + a1 as i64 + a2 as i64 + a3 as i64 + a4 as i64 + a5 as i64 + a6 as i64 + a7 as i64
        + a8 as i64 + a9 as i64 + a10 as i64 + a11 as i64 + a12 as i64 + a13 as i64 + a14 as i64 + a15 as i64
}

#[inline(never)]
fn ours_sum_mixed(
    a0: i8, a1: i16, a2: i32, a3: i64, a4: f32, a5: f64, a6: i8, a7: i16,
    a8: i32, a9: i64, a10: f32, a11: f64, a12: i8, a13: i16, a14: i32, a15: i64,
) -> i64 {
    a0 as i64 + a1 as i64 + a2 as i64 + a3
        + a4 as i64 + a5 as i64 + a6 as i64 + a7 as i64
        + a8 as i64 + a9 as i64 + a10 as i64 + a11 as i64
        + a12 as i64 + a13 as i64 + a14 as i64 + a15
}

#[inline(never)]
unsafe fn llvm_sum_mixed(
    a0: i8, a1: i16, a2: i32, a3: i64, a4: f32, a5: f64, a6: i8, a7: i16,
    a8: i32, a9: i64, a10: f32, a11: f64, a12: i8, a13: i16, a14: i32, a15: i64,
) -> i64 {
    unsafe { std::arch::asm!("nop") };
    ours_sum_mixed(a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13, a14, a15)
}

#[inline(never)]
unsafe fn llvm_calls_ours() -> i64 {
    unsafe { std::arch::asm!("nop") };
    ours_sum_mixed(
        10, 20, 30, 40, 5.0, 6.0, 7, 8,
        9, 10, 11.0, 12.0, 13, 14, 15, 16,
    )
}

fn main() {
    for vals in [
        [0u8, 1, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 0],
        [0x80, 0x7f, 0xff, 1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0, 7],
    ] {
        let v = make(vals);
        println!("gt={:02x?} mask={:016x}", gt_bytes(v), mask_of(v));
    }
    let i8s = unsafe {
        llvm_sum16_i8(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16)
    };
    let mixed = unsafe {
        llvm_sum_mixed(
            1, 2, 3, 4, 5.0, 6.0, 7, 8,
            9, 10, 11.0, 12.0, 13, 14, 15, 16,
        )
    };
    let cross = unsafe { llvm_calls_ours() };
    println!("sums {i8s} {mixed} {cross}");
}
