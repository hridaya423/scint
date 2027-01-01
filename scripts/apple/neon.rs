use std::convert::TryInto;
use std::arch::aarch64::*;
use std::hint::black_box;
use std::mem::transmute;

#[inline(never)]
unsafe fn compare(x: [u8; 16], y: [u8; 16]) {
    unsafe {
        let a: uint8x16_t = transmute(x);
        let b: uint8x16_t = transmute(y);
        macro_rules! add_pairs {
            ($in:ty, $out:ty, $n:literal, $add:ident, $acc:ident) => {{
                let input: [$in; 2 * $n] = transmute(x);
                let extra: [$out; $n] = transmute(y);
                let sum: [$out; $n] = transmute($add(transmute(x)));
                let acc: [$out; $n] = transmute($acc(transmute(y), transmute(x)));
                for i in 0..$n {
                    let pair = input[2*i] as $out + input[2*i + 1] as $out;
                    assert_eq!(sum[i], pair);
                    assert_eq!(acc[i], pair.wrapping_add(extra[i]));
                }
            }};
        }
        add_pairs!(u8, u16, 8, vpaddlq_u8, vpadalq_u8);
        add_pairs!(u16, u32, 4, vpaddlq_u16, vpadalq_u16);
        add_pairs!(u32, u64, 2, vpaddlq_u32, vpadalq_u32);
        let lo: [u32; 4] = transmute(x);
        let hi: [u32; 4] = transmute(y);
        let sums: [u32; 2] = transmute(vpadd_u32(
            vget_low_u32(vreinterpretq_u32_u8(a)), vget_high_u32(vreinterpretq_u32_u8(b))));
        assert_eq!(sums, [lo[0].wrapping_add(lo[1]), hi[2].wrapping_add(hi[3])]);
        let m: [u16; 8] = transmute(x);
        let n: [u16; 8] = transmute(y);
        let lanes: [u32; 4] = transmute(vmlal_u16(vdupq_n_u32(291),
            vget_low_u16(vreinterpretq_u16_u8(a)), vget_low_u16(vreinterpretq_u16_u8(b))));
        for i in 0..4 {
            assert_eq!(lanes[i], 291 + u32::from(m[i]) * u32::from(n[i]));
        }
        assert_eq!(vaddlvq_u8(a), x.iter().map(|&v| v as u16).sum::<u16>());
        assert_eq!(vaddlvq_u8(vdupq_n_u8(255)), 4080);
        assert_eq!(vaddvq_u8(a), x.iter().copied().fold(0u8, u8::wrapping_add));
        macro_rules! extract {
            ($($n:literal),*) => {$({
                let pair: [u8; 16] = transmute(vextq_u8::<$n>(a, b));
                let rotated: [u8; 16] = transmute(vextq_u8::<$n>(b, b));
                for k in 0..16 {
                    assert_eq!(pair[k], if k + $n < 16 { x[k + $n] } else { y[k + $n - 16] });
                    assert_eq!(rotated[k], y[(k + $n) % 16]);
                }
            })*};
        }
        extract!(0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15);
        let shuffled: [u8; 16] = transmute(vqtbl1q_u8(a, b));
        let pairs: [u8; 16] = transmute(vpmaxq_u8(a, b));
        let difference: [u8; 16] = transmute(vqsubq_u8(a, b));
        let equal: [u8; 16] = transmute(vceqq_u8(a, b));
        let mask: [u8; 16] = transmute(vcgtq_u8(a, b));
        let packed: [u8; 16] = transmute(vshrq_n_u8::<3>(a));
        macro_rules! shifts {
            ($ty:ty, $int:ty, $lanes:literal, $left:ident, $right:ident, $signed:ident, $bits:literal) => {{
                let input: [$ty; $lanes] = transmute(x);
                let left: [$ty; $lanes] = transmute($left::<$bits>(transmute(x)));
                let right: [$ty; $lanes] = transmute($right::<$bits>(transmute(x)));
                let signed: [$int; $lanes] = transmute($signed::<$bits>(transmute(x)));
                for i in 0..$lanes {
                    assert_eq!(left[i], input[i] << $bits);
                    assert_eq!(right[i], input[i] >> $bits);
                    assert_eq!(signed[i], (input[i] as $int) >> $bits);
                }
            }};
        }
        shifts!(u8, i8, 16, vshlq_n_u8, vshrq_n_u8, vshrq_n_s8, 7);
        shifts!(u16, i16, 8, vshlq_n_u16, vshrq_n_u16, vshrq_n_s16, 11);
        shifts!(u32, i32, 4, vshlq_n_u32, vshrq_n_u32, vshrq_n_s32, 21);
        shifts!(u64, i64, 2, vshlq_n_u64, vshrq_n_u64, vshrq_n_s64, 53);
        let bytes: [u8; 8] = transmute(vshrn_n_u16::<4>(vreinterpretq_u16_u8(a)));
        let halfs: [i16; 4] = transmute(vshrn_n_s32::<13>(vreinterpretq_s32_u8(a)));
        let words: [u32; 2] = transmute(vshrn_n_u64::<32>(vreinterpretq_u64_u8(a)));
        let low: [u8; 8] = transmute(vmovn_u16(vreinterpretq_u16_u8(a)));
        for (i, lane) in x.chunks_exact(2).enumerate() {
            assert_eq!(bytes[i], (u16::from_le_bytes(lane.try_into().unwrap()) >> 4) as u8);
            assert_eq!(low[i], lane[0]);
        }
        for (i, lane) in x.chunks_exact(4).enumerate() {
            assert_eq!(halfs[i], (i32::from_le_bytes(lane.try_into().unwrap()) >> 13) as i16);
        }
        for (i, lane) in x.chunks_exact(8).enumerate() {
            assert_eq!(words[i], (u64::from_le_bytes(lane.try_into().unwrap()) >> 32) as u32);
        }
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

#[inline(never)]
unsafe fn floats() {
    macro_rules! exercise {
        ($vector:ty, $ty:ty, $input:expr, $other:expr, $add:ident, $sub:ident, $mul:ident, $div:ident, $sqrt:ident) => {{
            let x = black_box($input);
            let y = black_box($other);
            let a: $vector = transmute(x);
            let b: $vector = transmute(y);
            let results = [
                $add(a, b), $sub(a, b), $mul(a, b), $div(a, b), $sqrt(a),
            ];
            for i in 0..x.len() {
                let x = x[i];
                let y = y[i];
                let expected = [x + y, x - y, x * y, x / y, x.sqrt()];
                for (n, value) in results.iter().enumerate() {
                    let lanes: [$ty; $input.len()] = transmute(*value);
                    if expected[n].is_nan() {
                        assert!(lanes[i].is_nan());
                    } else {
                        assert_eq!(lanes[i].to_bits(), expected[n].to_bits());
                    }
                }
            }
        }};
    }
    exercise!(float64x2_t, f64, [9.0f64, -0.0], [2.5f64, -3.5], vaddq_f64, vsubq_f64, vmulq_f64, vdivq_f64, vsqrtq_f64);
    exercise!(float32x4_t, f32, [2.0f32, 0.25, -4.0, 0.0], [3.0f32, 2.5, -0.125, 0.0],
        vaddq_f32, vsubq_f32, vmulq_f32, vdivq_f32, vsqrtq_f32);
}

fn main() {
    unsafe { floats() };
    if std::arch::is_aarch64_feature_detected!("aes") {
        for (x, y) in [(0u64, 5u64), (7, 3), (1 << 63, 1 << 63), (u64::MAX, u64::MAX)] {
            let (x,y) = black_box((x,y));
            let mut expected = 0u128;
            for i in 0..64 {
                if (x >> i) & 1 == 1 { expected ^= u128::from(y) << i; }
            }
            assert_eq!(unsafe { vmull_p64(x, y) }, expected);
        }
    }
    let mut seed = 991u64;
    let mut bytes = || std::array::from_fn(|_| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) as u8
    });
    for _ in 0..1024 {
        unsafe { compare(black_box(bytes()), black_box(bytes())) };
    }
}
