use std::arch::aarch64::*;
use std::hint::black_box;

fn reference(mut sum: u32, mut word: u64, bytes: usize, polynomial: u32) -> u32 {
    for _ in 0..8 * bytes {
        let bit = (sum ^ word as u32) & 1;
        sum = (sum >> 1) ^ polynomial.wrapping_mul(bit);
        word >>= 1;
    }
    sum
}

#[inline(never)]
#[target_feature(enable = "crc")]
unsafe fn verify(sum: u32, word: u64) {
    let values = [
        __crc32b(sum, word as u8),
        __crc32h(sum, word as u16),
        __crc32w(sum, word as u32),
        __crc32d(sum, word),
        __crc32cb(sum, word as u8),
        __crc32ch(sum, word as u16),
        __crc32cw(sum, word as u32),
        __crc32cd(sum, word),
    ];
    for (i, &value) in values.iter().enumerate() {
        let polynomial = if i < 4 { 0xedb88320 } else { 0x82f63b78 };
        assert_eq!(value, reference(sum, word, 1 << (i % 4), polynomial));
    }
}

fn main() {
    if std::arch::is_aarch64_feature_detected!("crc") {
        let mut x = black_box(0x2718_2818_2845_9045u64);
        for i in 0..8192u32 {
            x = x.wrapping_mul(0xd134_2543_de82_ef95).wrapping_add(1);
            unsafe { verify(i.wrapping_mul(0x9e37_79b9), x) };
        }
    }
}
