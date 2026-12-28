//! One function for each part of the round, all with the feature, as in the crate `sha2`.
use std::arch::x86_64::*;

const K: [u32; 64] = {
    // The first 32 bits of the fraction of the cube roots of the first 64 primes, by whole numbers.
    let (mut k, mut n, mut p) = ([0; 64], 0, 2u128);
    while n < 64 {
        let (mut d, mut prime) = (2, true);
        while d * d <= p {
            prime &= p % d != 0;
            d += 1;
        }
        if prime {
            let (mut low, mut high) = (0u128, 8 << 32);
            while high - low > 1 {
                let m = (low + high) / 2;
                if m * m * m <= p << 96 { low = m } else { high = m }
            }
            k[n] = low as u32;
            n += 1;
        }
        p += 1;
    }
    k
};

#[inline]
#[target_feature(enable = "sha")]
fn four(r: usize, abef: &mut __m128i, cdgh: &mut __m128i, w: __m128i) {
    let k = _mm_set_epi32(K[4 * r + 3] as i32, K[4 * r + 2] as i32, K[4 * r + 1] as i32, K[4 * r] as i32);
    let t = _mm_add_epi32(w, k);
    *cdgh = _mm_sha256rnds2_epu32(*cdgh, *abef, t);
    *abef = _mm_sha256rnds2_epu32(*abef, *cdgh, _mm_shuffle_epi32(t, 0x0e));
}

#[target_feature(enable = "sha,sse4.1")]
fn block(state: &mut [u32; 8], block: &[u8; 64]) {
    let [a, b, c, d, e, f, g, h] = state.map(|x| x as i32);
    let (mut abef, mut cdgh) = (_mm_set_epi32(a, b, e, f), _mm_set_epi32(c, d, g, h));
    let before = (abef, cdgh);
    let mut w: [__m128i; 4] = std::array::from_fn(|k| {
        let v: [i32; 4] = std::array::from_fn(|j| i32::from_be_bytes(block[16 * k + 4 * j..][..4].try_into().unwrap()));
        _mm_set_epi32(v[3], v[2], v[1], v[0])
    });
    for r in 0..16 {
        if r >= 4 {
            let t = _mm_add_epi32(_mm_sha256msg1_epu32(w[0], w[1]), _mm_alignr_epi8(w[3], w[2], 4));
            w = [w[1], w[2], w[3], _mm_sha256msg2_epu32(t, w[3])];
        }
        four(r, &mut abef, &mut cdgh, w[if r < 4 { r } else { 3 }]);
    }
    let (x, y) = (_mm_add_epi32(abef, before.0), _mm_add_epi32(cdgh, before.1));
    let word = |v, k| (if k == 3 { _mm_extract_epi32(v, 3) } else if k == 2 { _mm_extract_epi32(v, 2) } else if k == 1 { _mm_extract_epi32(v, 1) } else { _mm_extract_epi32(v, 0) }) as u32;
    *state = [word(x, 3), word(x, 2), word(y, 3), word(y, 2), word(x, 1), word(x, 0), word(y, 1), word(y, 0)];
}

fn main() {
    let mut state = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut last = [0u8; 64];
    (last[0], last[1], last[2], last[3], last[63]) = (b'a', b'b', b'c', 0x80, 24);
    unsafe { block(&mut state, &last) };
    println!("{}", state.map(|x| format!("{x:08x}")).concat());
}
