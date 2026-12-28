//@ expected: "[86, 1]" then "-1". ours (stable 20:20): ICE rustc_codegen_ssa/src/mir/operand.rs:285 "not immediate".
#![feature(repr_simd, core_intrinsics)]
#![allow(internal_features)]
use std::intrinsics::simd::{simd_bitmask, simd_select_bitmask};
#[repr(simd, packed)]
#[derive(Copy, Clone)]
struct I([i32; 10]);
fn main() {
    let x = I([0, -1, -1, 0, -1, 0, -1, 0, -1, 0]);
    let m: [u8; 2] = unsafe { simd_bitmask(x) };
    println!("{m:?}");
    let s: I = unsafe { simd_select_bitmask(m, I([-1; 10]), I([0; 10])) };
    println!("{}", unsafe { std::mem::transmute_copy::<I, [i32; 10]>(&s) }[1]);
}
