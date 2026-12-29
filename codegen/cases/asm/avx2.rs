use std::arch::x86_64::*;

#[target_feature(enable = "avx2")]
#[inline(never)]
unsafe fn permute(data: [u32; 8], lanes: [u32; 8]) -> ([u32; 8], [u32; 8]) {
    unsafe {
        let v = _mm256_loadu_si256(data.as_ptr().cast());
        let index = _mm256_loadu_si256(lanes.as_ptr().cast());
        let a = _mm256_permutevar8x32_epi32(v, index);
        let b = _mm256_permutevar8x32_ps(_mm256_castsi256_ps(v), index);
        (std::mem::transmute(a), std::mem::transmute(b))
    }
}

#[target_feature(enable = "avx2")]
#[inline(never)]
#[unsafe(no_mangle)]
unsafe fn slide(previous: &[u8; 32], current: &[u8; 32]) -> [u8; 32] {
    unsafe {
        let a = _mm256_loadu_si256(previous.as_ptr().cast());
        let b = _mm256_loadu_si256(current.as_ptr().cast());
        let c = _mm256_permute2x128_si256::<0x21>(a, b);
        let d = _mm256_alignr_epi8::<14>(b, c);
        let e = _mm256_alignr_epi8::<15>(b, c);
        std::mem::transmute(_mm256_xor_si256(d, e))
    }
}

#[target_feature(enable = "avx2")]
#[inline(never)]
unsafe fn shifts(data: [u32; 8], counts: [u32; 8], wide: [u64; 4]) {
    unsafe {
        let x = _mm256_loadu_si256(data.as_ptr().cast());
        let y = _mm256_loadu_si256(counts.as_ptr().cast());
        let z = _mm256_loadu_si256(wide.as_ptr().cast());
        let words: [u64; 4] = std::mem::transmute(data);
        let left: [u32; 8] = std::array::from_fn(|k| data[k].checked_shl(counts[k]).unwrap_or(0));
        let right: [u32; 8] = std::array::from_fn(|k| data[k].checked_shr(counts[k]).unwrap_or(0));
        let signed: [i32; 8] = std::array::from_fn(|k| (data[k] as i32) >> counts[k].min(31));
        let high: [u64; 4] = std::array::from_fn(|k| words[k].checked_shl(wide[k].min(64) as u32).unwrap_or(0));
        let low: [u64; 4] = std::array::from_fn(|k| words[k].checked_shr(wide[k].min(64) as u32).unwrap_or(0));
        assert_eq!(std::mem::transmute::<_, [u32; 8]>(_mm256_sllv_epi32(x, y)), left);
        assert_eq!(std::mem::transmute::<_, [u32; 8]>(_mm256_srlv_epi32(x, y)), right);
        assert_eq!(std::mem::transmute::<_, [i32; 8]>(_mm256_srav_epi32(x, y)), signed);
        assert_eq!(std::mem::transmute::<_, [u64; 4]>(_mm256_sllv_epi64(x, z)), high);
        assert_eq!(std::mem::transmute::<_, [u64; 4]>(_mm256_srlv_epi64(x, z)), low);
        let (x, y, z) = (_mm256_castsi256_si128(x), _mm256_castsi256_si128(y), _mm256_castsi256_si128(z));
        assert_eq!(std::mem::transmute::<_, [u32; 4]>(_mm_sllv_epi32(x, y)), left[..4]);
        assert_eq!(std::mem::transmute::<_, [u32; 4]>(_mm_srlv_epi32(x, y)), right[..4]);
        assert_eq!(std::mem::transmute::<_, [i32; 4]>(_mm_srav_epi32(x, y)), signed[..4]);
        assert_eq!(std::mem::transmute::<_, [u64; 2]>(_mm_sllv_epi64(x, z)), high[..2]);
        assert_eq!(std::mem::transmute::<_, [u64; 2]>(_mm_srlv_epi64(x, z)), low[..2]);
    }
}

fn main() {
    if !is_x86_feature_detected!("avx2") {
        return;
    }
    let mut state = 0x12a3_1438_8001_2334_u64;
    for _ in 0..20_000 {
        let mut words = || std::array::from_fn(|_| {
            state ^= state << 11;
            state ^= state >> 17;
            state ^= state << 13;
            state as u32
        });
        let (data, lanes) = (words(), words());
        let mut counts = lanes.map(|x| x & 63);
        counts[..4].copy_from_slice(&[0, 31, 32, u32::MAX]);
        let wide = [lanes[0] as u64 & 127, 63, 64, 1 << 32];
        unsafe { shifts(data, counts, wide) };
        let expected = lanes.map(|i| data[(i & 7) as usize]);
        assert_eq!(unsafe { permute(data, lanes) }, (expected, expected));
        let bytes = data.into_iter().chain(lanes).flat_map(u32::to_ne_bytes).collect::<Vec<_>>();
        let actual = unsafe { slide(bytes[..32].try_into().unwrap(), bytes[32..].try_into().unwrap()) };
        assert_eq!(actual, std::array::from_fn(|i| bytes[30 + i] ^ bytes[31 + i]));
    }
}
