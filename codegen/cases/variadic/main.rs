#![feature(c_variadic_int128, f128)]

use std::ffi::{VaList, c_char, c_int};

unsafe extern "C" {
    fn exercise();
    fn vsnprintf(s: *mut c_char, n: usize, fmt: *const c_char, args: VaList<'_>) -> c_int;
}

#[unsafe(no_mangle)]
unsafe extern "C" fn relay(dst: *mut c_char, fmt: *const c_char, args: ...) -> c_int {
    unsafe {
        let size = vsnprintf(std::ptr::null_mut(), 0, fmt, args.clone());
        let written = vsnprintf(dst, 128, fmt, args);
        assert_eq!(size, written);
        written
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mixed(a: i32, b: f64, mut args: ...) -> f64 {
    let mut sum = a as f64 + b;
    for _ in 0..12 {
        unsafe {
            sum += args.next_arg::<u64>() as f64;
            sum += args.next_arg::<f64>();
        }
    }
    unsafe { sum + *args.next_arg::<*const f64>() }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn read_list(mut args: VaList<'_>) -> u64 {
    unsafe {
        let n = args.next_arg::<u32>();
        let mut tail = args.clone();
        let x = args.next_arg::<i64>();
        assert_eq!(x, tail.next_arg::<i64>());
        n as u64 ^ x as u64
    }
}

#[repr(C)]
struct Triple(u64, u64, u64);

#[unsafe(no_mangle)]
unsafe extern "C" fn indirect(a: u64, b: u64, c: u64, d: u64, mut args: ...) -> Triple {
    unsafe {
        let wide = args.next_arg::<u128>();
        let r = args.next_arg::<u64>();
        Triple(wide as u64, r, a + b + c + d + args.next_arg::<u64>())
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn reg_wide(first: i32, mut args: ...) -> u128 {
    unsafe {
        let a = args.next_arg::<u128>();
        let b = args.next_arg::<f128>();
        let c = args.next_arg::<u128>();
        let d = args.next_arg::<u64>();
        a ^ c ^ (first as u128 + b as u128 + d as u128)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn split(a: u64, b: u64, c: u64, d: u64, e: u64, mut args: ...) -> u128 {
    unsafe {
        let w = args.next_arg::<u128>();
        let last = args.next_arg::<u64>();
        let next = args.next_arg::<u64>();
        w ^ ((a + b + c + d + e + last + next) as u128)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn stacked(
    a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64,
    x: f64, y: f64, z: f64, u: f64, v: f64, w: f64, p: f64, q: f64, r: f64, mut args: ...
) -> u128 {
    let fixed = a + b + c + d + e + f + g + (x + y + z + u + v + w + p + q + r) as u64;
    unsafe {
        let n = args.next_arg::<i32>();
        let val = args.next_arg::<u128>();
        let frac = args.next_arg::<f128>();
        let m = args.next_arg::<f64>();
        val ^ (fixed + n as u64 + frac as u64 + m as u64) as u128
    }
}

fn main() {
    unsafe { exercise() }
}
