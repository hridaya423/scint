use std::arch::aarch64::*;
use std::hint::black_box;
use std::mem::transmute;

#[inline(never)]
unsafe fn compare(x: [u8; 16], y: [u8; 16]) {
    unsafe {
        let a: uint8x16_t = transmute(x);
        let b: uint8x16_t = transmute(y);
        let shuffled: [u8; 16] = transmute(vqtbl1q_u8(a, b));
        let pairs: [u8; 16] = transmute(vpmaxq_u8(a, b));
        let difference: [u8; 16] = transmute(vqsubq_u8(a, b));
        let equal: [u8; 16] = transmute(vceqq_u8(a, b));
        let mask: [u8; 16] = transmute(vcgtq_u8(a, b));
        let packed: [u8; 16] = transmute(vshrq_n_u8::<3>(a));
        let signed: [i16; 8] = transmute(vqdmulhq_s16(vreinterpretq_s16_u8(a), vreinterpretq_s16_u8(b)));
        for i in 0..16 {
            assert_eq!(shuffled[i], x.get(y[i] as usize).copied().unwrap_or(0));
            let either = if i < 8 { x } else { y };
            let at = 2 * (i % 8);
            assert_eq!(pairs[i], either[at].max(either[at + 1]));
            assert_eq!(difference[i], x[i].saturating_sub(y[i]));
            assert_eq!(equal[i], if x[i] == y[i] { 255 } else { 0 });
            assert_eq!(mask[i], if x[i] > y[i] { 255 } else { 0 });
            assert_eq!(packed[i], x[i] >> 3);
        }
        for (i, lane) in signed.iter().enumerate() {
            let a = i16::from_le_bytes([x[2 * i], x[2 * i + 1]]) as i32;
            let b = i16::from_le_bytes([y[2 * i], y[2 * i + 1]]) as i32;
            assert_eq!(*lane as i32, ((a * b) >> 15).clamp(-32768, 32767));
        }
    }
}

fn main() {
    let mut seed = 991u64;
    let mut bytes = || std::array::from_fn(|_| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) as u8
    });
    for _ in 0..1024 {
        unsafe { compare(black_box(bytes()), black_box(bytes())) };
    }
}
