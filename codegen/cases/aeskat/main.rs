// AES-256-GCM against answers from OpenSSL (tags.txt: one per length), every length 0 to 300 at every place 0 to 15 in memory.
// Once through the crates `aes-gcm`, `aes` and `polyval`, once through the functions below, which are built without the features
// they use and picked while the program runs. PICK=soft takes the path of a machine without them.
use aes_gcm::{AeadInPlace, Aes256Gcm, KeyInit};
use std::arch::x86_64::*;

#[repr(align(16))]
struct Buffer([u8; 336]);

struct Keys {
    round: [[u8; 16]; 15],
    sbox: [u8; 256],
}

fn times(mut a: u8, mut b: u8) -> u8 {
    let mut r = 0;
    while b != 0 {
        if b & 1 != 0 {
            r ^= a;
        }
        a = a << 1 ^ if a & 128 != 0 { 27 } else { 0 };
        b >>= 1;
    }
    r
}

fn keys(key: &[u8; 32]) -> Keys {
    let mut sbox = [0x63; 256];
    for v in 1..=255u8 {
        let i = (1..=255).find(|i| times(v, *i) == 1).unwrap();
        sbox[v as usize] = i ^ i.rotate_left(1) ^ i.rotate_left(2) ^ i.rotate_left(3) ^ i.rotate_left(4) ^ 0x63;
    }
    let mut w = [[0u8; 4]; 60];
    let mut rcon = 1;
    for i in 0..60 {
        if i < 8 {
            w[i].copy_from_slice(&key[4 * i..4 * i + 4]);
            continue;
        }
        let mut t = w[i - 1];
        if i % 8 == 0 {
            t.rotate_left(1);
        }
        if i % 4 == 0 {
            t = t.map(|b| sbox[b as usize]);
        }
        if i % 8 == 0 {
            t[0] ^= rcon;
            rcon *= 2;
        }
        for k in 0..4 {
            w[i][k] = w[i - 8][k] ^ t[k];
        }
    }
    let mut round = [[0; 16]; 15];
    for (i, b) in round.iter_mut().flatten().enumerate() {
        *b = w[i / 4][i % 4];
    }
    Keys { round, sbox }
}

fn block_soft(k: &Keys, block: [u8; 16]) -> [u8; 16] {
    let mut s = block;
    for i in 0..16 {
        s[i] ^= k.round[0][i];
    }
    for r in 1..15 {
        let mut t = [0; 16];
        for i in 0..16 {
            t[i] = k.sbox[s[(i + 4 * (i % 4)) % 16] as usize];
        }
        if r < 14 {
            for c in t.chunks_mut(4) {
                let o = [c[0], c[1], c[2], c[3]];
                for i in 0..4 {
                    c[i] = times(o[i], 2) ^ times(o[(i + 1) % 4], 3) ^ o[(i + 2) % 4] ^ o[(i + 3) % 4];
                }
            }
        }
        for i in 0..16 {
            s[i] = t[i] ^ k.round[r][i];
        }
    }
    s
}

fn hash_soft(h: [u8; 16], x: [u8; 16]) -> [u8; 16] {
    let (x, mut v, mut z) = (u128::from_be_bytes(x), u128::from_be_bytes(h), 0u128);
    for i in 0..128 {
        if x >> (127 - i) & 1 != 0 {
            z ^= v;
        }
        v = v >> 1 ^ if v & 1 != 0 { 0xe1 << 120 } else { 0 };
    }
    z.to_be_bytes()
}

#[target_feature(enable = "aes")]
fn block_hard(k: &Keys, block: [u8; 16]) -> [u8; 16] {
    unsafe {
        let key = |i: usize| _mm_loadu_si128(k.round[i].as_ptr().cast());
        let mut s = _mm_xor_si128(_mm_loadu_si128(block.as_ptr().cast()), key(0));
        for i in 1..14 {
            s = _mm_aesenc_si128(s, key(i));
        }
        let mut out = [0; 16];
        _mm_storeu_si128(out.as_mut_ptr().cast(), _mm_aesenclast_si128(s, key(14)));
        out
    }
}

#[target_feature(enable = "pclmulqdq,ssse3")]
fn hash_hard(h: [u8; 16], x: [u8; 16]) -> [u8; 16] {
    unsafe {
        let turn = _mm_set_epi8(0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15);
        let a = _mm_shuffle_epi8(_mm_loadu_si128(h.as_ptr().cast()), turn);
        let b = _mm_shuffle_epi8(_mm_loadu_si128(x.as_ptr().cast()), turn);
        let mid = _mm_xor_si128(_mm_clmulepi64_si128::<0x10>(a, b), _mm_clmulepi64_si128::<0x01>(a, b));
        let lo = _mm_xor_si128(_mm_clmulepi64_si128::<0x00>(a, b), _mm_slli_si128::<8>(mid));
        let hi = _mm_xor_si128(_mm_clmulepi64_si128::<0x11>(a, b), _mm_srli_si128::<8>(mid));
        let whole = |v| (_mm_cvtsi128_si64(v) as u64 as u128) | (_mm_cvtsi128_si64(_mm_srli_si128::<8>(v)) as u64 as u128) << 64;
        let (lo, hi): (u128, u128) = (whole(lo), whole(hi));
        let (hi, lo) = (hi << 1 | lo >> 127, lo << 1);
        let d = lo ^ lo << 127 ^ lo << 126 ^ lo << 121;
        (hi ^ d ^ d >> 1 ^ d >> 2 ^ d >> 7).to_be_bytes()
    }
}

fn seal(k: &Keys, hard: bool, nonce: &[u8; 12], extra: &[u8], from: &[u8], to: &mut [u8]) -> [u8; 16] {
    let block = |b| if hard { unsafe { block_hard(k, b) } } else { block_soft(k, b) };
    let h = block([0; 16]);
    let hash = |x| if hard { unsafe { hash_hard(h, x) } } else { hash_soft(h, x) };
    let counter = |n: u32| {
        let mut b = [0; 16];
        b[..12].copy_from_slice(nonce);
        b[12..].copy_from_slice(&n.to_be_bytes());
        block(b)
    };
    for (n, (f, t)) in from.chunks(16).zip(to.chunks_mut(16)).enumerate() {
        let pad = counter(n as u32 + 2);
        for i in 0..f.len() {
            t[i] = f[i] ^ pad[i];
        }
    }
    let mut sum = [0u8; 16];
    let mut add = |part: &[u8]| {
        for i in 0..part.len() {
            sum[i] ^= part[i];
        }
        sum = hash(sum);
    };
    extra.chunks(16).for_each(&mut add);
    to.chunks(16).for_each(&mut add);
    let bits = (extra.len() as u128 * 8) << 64 | to.len() as u128 * 8;
    add(&bits.to_be_bytes());
    let last = counter(1);
    std::array::from_fn(|i| sum[i] ^ last[i])
}

fn main() {
    let key: [u8; 32] = std::array::from_fn(|i| i as u8 * 7 + 1);
    let nonce: [u8; 12] = std::array::from_fn(|i| 200 - i as u8);
    let text: Vec<u8> = (0..300u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
    let hard = std::env::var("PICK").as_deref() != Ok("soft") && is_x86_feature_detected!("aes") && is_x86_feature_detected!("pclmulqdq") && is_x86_feature_detected!("ssse3");
    let (crates, own) = (Aes256Gcm::new(&key.into()), keys(&key));
    let (mut runs, mut wrong) = (0, 0);
    let mut check = |right: bool, what: &str, n: usize, at: usize| {
        runs += 1;
        if !right {
            wrong += 1;
            if wrong < 20 {
                println!("WRONG: {what}, length {n}, place {at}");
            }
        }
    };
    for (n, line) in include_str!("tags.txt").lines().enumerate() {
        let want: [u8; 16] = std::array::from_fn(|i| u8::from_str_radix(&line[2 * i..2 * i + 2], 16).unwrap());
        let extra = &text[..n % 37];
        for at in 0..16 {
            let mut a = Buffer([0xa5; 336]);
            a.0[at..at + n].copy_from_slice(&text[..n]);
            let to = (at * 7 + 3) % 16;
            let mut b = Buffer([0xa5; 336]);
            let tag = seal(&own, hard, &nonce, extra, &a.0[at..at + n], &mut b.0[to..to + n]);
            check(tag == want, "picked", n, at);
            let tag = crates.encrypt_in_place_detached(&nonce.into(), extra, &mut a.0[at..at + n]).unwrap();
            check(tag[..] == want, "crates", n, at);
            check(a.0[at..at + n] == b.0[to..to + n], "the two texts", n, at);
            let around = |x: &Buffer, at: usize| x.0[..at].iter().chain(&x.0[at + n..]).all(|b| *b == 0xa5);
            check(around(&a, at) && around(&b, to), "bytes around", n, at);
            let back = crates.decrypt_in_place_detached(&nonce.into(), extra, &mut a.0[at..at + n], &tag).is_ok();
            check(back && a.0[at..at + n] == text[..n], "crates back", n, at);
        }
    }
    println!("picked {}: {runs} answers, {wrong} wrong", if hard { "hard" } else { "soft" });
    std::process::exit((wrong > 0) as i32);
}
