use std::arch::x86_64::*;

#[cfg(wide_abi)]
#[unsafe(no_mangle)]
#[allow(improper_ctypes_definitions)]
pub unsafe extern "C" fn wide_arg(v: __m512i) -> u64 {
    unsafe { std::mem::transmute::<_, [u64; 8]>(v)[6] }
}

#[target_feature(enable = "avx512f,vpclmulqdq")]
#[inline(never)]
unsafe fn product(a: &[u64; 8], b: &[u64; 8]) -> [u128; 4] {
    unsafe {
        let x = _mm512_loadu_si512(a.as_ptr().cast());
        let y = _mm512_loadu_si512(b.as_ptr().cast());
        let lo = _mm512_clmulepi64_epi128::<0x00>(x, y);
        let hi = _mm512_clmulepi64_epi128::<0x11>(x, y);
        std::mem::transmute(_mm512_xor_si512(lo, hi))
    }
}

fn reference(x: u64, y: u64) -> u128 {
    (0..64).filter(|k| (x >> k) & 1 != 0).fold(0, |n, k| n ^ ((y as u128) << k))
}

fn main() {
    if !is_x86_feature_detected!("avx512f") || !is_x86_feature_detected!("vpclmulqdq") {
        return;
    }
    let mut n = 0x8391_4023_ad12_b364_u64;
    let mut values = || std::array::from_fn(|_| {
        n ^= n << 7;
        n ^= n >> 9;
        n ^= n << 13;
        n
    });
    for _ in 0..1024 {
        let (a, b) = (values(), values());
        let got = unsafe { product(&a, &b) };
        assert_eq!(got, std::array::from_fn(|i| {
            let k = 2 * i;
            reference(a[k], b[k]) ^ reference(a[k + 1], b[k + 1])
        }));
    }
}
