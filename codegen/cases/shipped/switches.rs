#[unsafe(no_mangle)]
#[inline(never)]
pub fn dispatch(k: u32, x: u32) -> u32 {
    match k {
        0 => x.wrapping_mul(13),
        1 => x.rotate_left(8),
        2 => x.count_zeros(),
        3 => x ^ 1243,
        4 => x.leading_zeros(),
        5 => x.wrapping_add(23),
        6 => x.reverse_bits(),
        7 => x / 9,
        8 => x.rotate_right(2),
        9 => x.swap_bytes(),
        _ => 11,
    }
}

#[unsafe(no_mangle)]
#[inline(never)]
pub fn lookup(k: u32) -> u32 {
    match k {
        0 => 407,
        1 => 43,
        2 => 782,
        3 => 291,
        4 => 817,
        5 => 343,
        6 => 222,
        7 => 932,
        8 => 746,
        9 => 730,
        _ => 117,
    }
}
