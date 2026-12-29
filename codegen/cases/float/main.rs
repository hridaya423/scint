#![feature(f16, f128)]

fn mix(h: &mut u128, n: u128) {
    *h = (*h).rotate_left(53).wrapping_add(0xa9837432f37003d398a231d489602bd5) ^ n;
}

#[inline(never)]
fn arithmetic(h: &mut u128, a: u128, b: u128) {
    let (x, y) = (f128::from_bits(a), f128::from_bits(b));
    for f in [
        x < y,
        x == y,
        x > y,
        x <= y,
        x >= y,
        x != y,
        x.is_nan(),
        x.is_infinite(),
        x.is_sign_negative(),
    ] {
        mix(h, f as u128);
    }
    for z in [
        x + y,
        x - y,
        x * y,
        x / y,
        x % y,
        x.mul_add(y, -x),
        x.floor(),
        x.ceil(),
        x.trunc(),
        x.round(),
        x.round_ties_even(),
        x.sqrt(),
        -x,
        x.abs(),
        x.copysign(y),
        (a as i128) as f128,
        a as f128,
        (a as i8) as f128,
        (a as u32) as f128,
        (a as i64) as f128,
    ] {
        mix(h, if z.is_nan() { 0x7ff8 } else { z.to_bits() });
    }
    mix(h, x as i8 as u128);
    mix(h, x as i16 as u128);
    mix(h, x as i32 as u128);
    mix(h, x as i64 as u128);
    mix(h, x as i128 as u128);
    mix(h, x as u8 as u128);
    mix(h, x as u16 as u128);
    mix(h, x as u32 as u128);
    mix(h, x as u64 as u128);
    mix(h, x as u128);
    if !x.is_nan() {
        mix(h, (x as f64).to_bits() as u128);
        mix(h, (x as f32).to_bits() as u128);
        mix(h, (x as f16).to_bits() as u128);
    }
    let (p, q) = (f16::from_bits(a as u16), f16::from_bits(b as u16));
    for z in [
        p + q,
        p - q,
        p * q,
        p / q,
        p % q,
        p.mul_add(q, -p),
        p.floor(),
        p.ceil(),
        p.trunc(),
        p.round(),
        p.round_ties_even(),
        p.sqrt(),
        -p,
        p.abs(),
        p.copysign(q),
        (a as i16) as f16,
        (a as u32) as f16,
        f64::from_bits(a as u64) as f16,
    ] {
        mix(h, if z.is_nan() { 0x7e00 } else { z.to_bits() as u128 });
    }
    mix(h, p as i8 as u128);
    mix(h, p as i64 as u128);
    mix(h, p as u128);
    if !p.is_nan() {
        mix(h, (p as f128).to_bits());
        mix(h, (p as f64).to_bits() as u128)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_half(a: f16, b: f16, c: f16, d: f16, e: f16, f: f16, g: f16, h: f16, i: f16, j: f128, k: f16) -> f16 {
    a + b + c + d + e + f + g + h + i + (j as f16) + k
}
#[unsafe(no_mangle)]
pub extern "C" fn rust_quad(a: f16, b: f16, c: f16, d: f16, e: f16, f: f16, g: f16, h: f16, i: f16, j: f128, k: f16) -> f128 {
    (a as f128)
        + (b as f128)
        + (c as f128)
        + (d as f128)
        + (e as f128)
        + (f as f128)
        + (g as f128)
        + (h as f128)
        + (i as f128)
        + j
        + (k as f128)
}
unsafe extern "C" {
    fn c_half(a: f16, b: f16, c: f16, d: f16, e: f16, f: f16, g: f16, h: f16, i: f16, j: f128, k: f16) -> f16;
    fn c_quad(a: f16, b: f16, c: f16, d: f16, e: f16, f: f16, g: f16, h: f16, i: f16, j: f128, k: f16) -> f128;
    fn check_c() -> i32;
}
fn abi() {
    unsafe {
        assert_eq!(check_c(), 0);
        assert_eq!(c_half(1., 2., 3., 4., 5., 6., 7., 8., 9., 10., 11.), 66.);
        assert_eq!(c_quad(1., 2., 3., 4., 5., 6., 7., 8., 9., 10., 11.), 66.);
    }
    println!("C ABI matched");
}

#[inline(never)]
#[unsafe(no_mangle)]
pub extern "C" fn half(x: f16, y: f16) -> f16 {
    if x < y { x * y + x / y } else { x - y }
}

#[inline(never)]
#[unsafe(no_mangle)]
pub extern "C" fn quad(x: f128, y: f128) -> f128 {
    if x != y { x * y + x / y } else { -y }
}
fn memory() {
    let mut sum = 0u128;
    for i in 0..=u16::MAX {
        let x = f16::from_bits(i);
        let y = f16::from_bits(i.wrapping_mul(19).wrapping_add(3017));
        let mut pair = [0x5555, 0, 0x7777];
        unsafe {
            std::ptr::write_volatile(pair.as_mut_ptr().add(1).cast::<f16>(), x);
            assert_eq!(std::ptr::read_volatile(pair.as_ptr().add(1).cast::<f16>()).to_bits(), i);
        }
        assert_eq!(pair, [0x5555, i, 0x7777]);
        for z in [half(x, y), half(y, x)] {
            sum = sum.rotate_left(1) ^ if z.is_nan() { 0x7e00 } else { z.to_bits() as u128 };
        }
        let xq = x as f128;
        let yq = y as f128;
        let zq = quad(xq, yq);
        sum = sum.rotate_left(11) ^ if zq.is_nan() { 111 } else { zq.to_bits() };
    }
    println!("{sum:032x}");
}

fn main() {
    abi();
    memory();
    let mut h = 0u128;
    let special = [
        0,
        1,
        1 << 127,
        0x7fff << 112,
        (0x7fff << 112) | 1,
        0xffff << 112,
        0x7ffe << 112,
        0x3fff << 112,
        0x4007 << 112,
        0x403f << 112,
        0x407f << 112,
        u128::MAX,
    ];
    for x in special {
        for y in special {
            arithmetic(&mut h, x, y);
        }
    }
    println!("edges {h:032x}");
    let mut a = 0xac575c0751236b3de45782309847864du128;
    for _ in 0..100000u32 {
        let b = a.rotate_left(39).wrapping_mul(0x7b58763892695dde657564890910271).wrapping_add(7);
        arithmetic(&mut h, a, b);

        a = b;
    }
    println!("100000 {h:032x}");
}
