use aes_gcm::aead::{Aead, KeyInit, Payload};
use std::arch::x86_64::*;

fn hex(b: &[u8]) -> String { b.iter().map(|b| format!("{b:02x}")).collect() }
fn wide(v: __m128i) -> u128 { unsafe { std::mem::transmute(v) } }
fn narrow(v: u128) -> __m128i { unsafe { std::mem::transmute(v) } }

/// Carry-less product and CRC-32 bit by bit: what the fast ways must agree with.
fn slow_product(a: u64, b: u64) -> u128 { (0..64).filter(|i| b >> i & 1 == 1).fold(0, |s, i| s ^ (a as u128) << i) }
fn slow_crc(b: &[u8]) -> u32 { !b.iter().fold(!0u32, |c, b| (0..8).fold(c ^ *b as u32, |c, _| c >> 1 ^ 0xedb88320 & (c & 1).wrapping_neg())) }

#[target_feature(enable = "pclmulqdq")]
fn products(a: __m128i, b: __m128i) -> [u128; 4] {
    [wide(_mm_clmulepi64_si128::<0x00>(a, b)), wide(_mm_clmulepi64_si128::<0x01>(a, b)), wide(_mm_clmulepi64_si128::<0x10>(a, b)), wide(_mm_clmulepi64_si128::<0x11>(a, b))]
}
/// Encrypts 0 to 300 bytes in 16-byte steps, eight at once where there are so many, then takes the rounds back.
#[target_feature(enable = "aes")]
fn rounds(data: &[u8], keys: &[__m128i; 11]) -> Vec<u128> {
    let mut v: Vec<__m128i> = data.chunks(16).map(|c| { let mut b = [0; 16]; b[..c.len()].copy_from_slice(c); narrow(u128::from_le_bytes(b)) }).collect();
    let plain: Vec<u128> = v.iter().map(|v| wide(*v)).collect();
    for part in v.chunks_mut(8) {
        for b in part.iter_mut() { *b = _mm_xor_si128(*b, keys[0]); }
        for k in &keys[1..10] { for b in part.iter_mut() { *b = _mm_aesenc_si128(*b, *k); } }
        for b in part.iter_mut() { *b = _mm_aesenclast_si128(*b, keys[10]); }
    }
    let out = v.iter().map(|v| wide(*v)).collect();
    for b in &mut v {
        *b = _mm_xor_si128(*b, keys[10]);
        for k in keys[1..10].iter().rev() { *b = _mm_aesdec_si128(*b, _mm_aesimc_si128(*k)); }
        *b = _mm_aesdeclast_si128(*b, keys[0]);
    }
    assert_eq!(v.iter().map(|v| wide(*v)).collect::<Vec<_>>(), plain);
    out
}
#[target_feature(enable = "aes")]
fn keys(key: u128) -> [__m128i; 11] {
    let mut k = [narrow(key); 11];
    macro_rules! step { ($($i:literal $c:literal)*) => { $({
        let a = k[$i - 1];
        let h = _mm_shuffle_epi32::<0xff>(_mm_aeskeygenassist_si128::<$c>(a));
        let b = _mm_xor_si128(a, _mm_slli_si128::<4>(a));
        k[$i] = _mm_xor_si128(_mm_xor_si128(b, _mm_slli_si128::<8>(b)), h);
    })* } }
    step!(1 0x01 2 0x02 3 0x04 4 0x08 5 0x10 6 0x20 7 0x40 8 0x80 9 0x1b 10 0x36);
    k
}

fn main() {
    // The first two test cases of the GCM specification for 128 bits, and cases 13 and 14 for 256.
    let zero = [0u8; 12];
    let (s, l) = (aes_gcm::Aes128Gcm::new(&[0; 16].into()), aes_gcm::Aes256Gcm::new(&[0; 32].into()));
    assert_eq!(hex(&s.encrypt(&zero.into(), &[][..]).unwrap()), "58e2fccefa7e3061367f1d57a4e7455a");
    assert_eq!(hex(&s.encrypt(&zero.into(), &[0; 16][..]).unwrap()), "0388dace60b6a392f328c2b971b2fe78ab6e47d42cec13bdf53a67b21257bddf");
    assert_eq!(hex(&l.encrypt(&zero.into(), &[][..]).unwrap()), "530f8afbc74536b9a963b4f1c4cb738b");
    assert_eq!(hex(&l.encrypt(&zero.into(), &[0; 16][..]).unwrap()), "cea7403d4d606b6e074ec5d3baf39d18d0d1c8a799996bf0265b98b5d48ab919");
    // FIPS 197, appendix B.
    let key = u128::from_le_bytes(*b"\x2b\x7e\x15\x16\x28\xae\xd2\xa6\xab\xf7\x15\x88\x09\xcf\x4f\x3c");
    let k = unsafe { keys(key) };
    let c = unsafe { rounds(b"\x32\x43\xf6\xa8\x88\x5a\x30\x8d\x31\x31\x98\xa2\xe0\x37\x07\x34", &k) };
    assert_eq!(hex(&c[0].to_le_bytes()), "3925841d02dc09fbdc118597196a0b32");
    assert_eq!(crc32fast::hash(b"123456789"), 0xcbf43926);

    let all: Vec<u8> = (0..700u32).map(|i| (i.wrapping_mul(2654435761) >> 23) as u8).collect();
    let (s, l) = (aes_gcm::Aes128Gcm::new_from_slice(&all[40..56]).unwrap(), aes_gcm::Aes256Gcm::new_from_slice(&all[60..92]).unwrap());
    for n in 0..=300 {
        let (msg, aad) = (&all[n % 7..][..n], &all[300 + n % 5..][..(300 - n) % 61]);
        let nonce = <[u8; 12]>::try_from(&all[n..n + 12]).unwrap();
        let mut line = format!("{n}");
        macro_rules! both { ($($c:expr)*) => { $({
            let mut e = $c.encrypt(&nonce.into(), Payload { msg, aad }).unwrap();
            line += " "; line += &hex(&e);
            assert_eq!($c.decrypt(&nonce.into(), Payload { msg: &e, aad }).unwrap(), msg);
            let at = n * 31 % e.len(); e[at] ^= 1 << (n % 8);
            assert!($c.decrypt(&nonce.into(), Payload { msg: &e, aad }).is_err());
        })* } }
        both!(s l);
        let crc = crc32fast::hash(msg);
        assert_eq!(crc, slow_crc(msg), "crc of {n} bytes");
        for v in unsafe { rounds(msg, &k) } { line += &format!(" {v:x}"); }
        let at = |i: usize| u128::from_le_bytes(all[i..i + 16].try_into().unwrap());
        let (a, b) = (at(n), at(2 * n));
        let p = unsafe { products(narrow(a), narrow(b)) };
        let half = |v: u128, h: u32| (v >> (64 * h)) as u64;
        assert_eq!(p, [slow_product(half(a, 0), half(b, 0)), slow_product(half(a, 1), half(b, 0)), slow_product(half(a, 0), half(b, 1)), slow_product(half(a, 1), half(b, 1))], "products {n}");
        println!("{line} {crc:x} {:x}", p[3]);
    }
}
