#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Small {
    pub a: i32,
    pub b: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Big {
    pub a: i64,
    pub b: i64,
    pub c: i64,
}

static STORED: u32 = 4242;

#[inline(never)]
pub fn make_small(a: i32, b: i32) -> Small {
    Small { a: a * 2, b: b + 3 }
}

#[inline(never)]
pub fn sum_small(s: Small) -> Small {
    Small { a: s.a + 10, b: s.b * 4 }
}

#[inline(never)]
pub fn make_big(a: i64, b: i64) -> Big {
    Big { a: a + b, b: a - b, c: a * b }
}

#[inline(never)]
pub fn sum_big(b: Big) -> i64 {
    b.a * 3 + b.b * 5 + b.c
}

#[inline(never)]
pub fn make_u128(a: u128, b: i128) -> u128 {
    a.wrapping_mul(7).wrapping_add(b as u128)
}

#[inline(never)]
pub fn make_pair(a: u32, b: u32) -> (u32, u32) {
    (a ^ 0x55, b + 100)
}

#[inline(never)]
pub fn sum_pair(p: (u32, u32)) -> u32 {
    p.0.wrapping_mul(31).wrapping_add(p.1)
}

#[inline(never)]
pub fn pick_ref(flag: bool) -> Option<&'static u32> {
    if flag { Some(&STORED) } else { None }
}

#[inline(never)]
pub fn call_cb(f: fn(Small) -> Big, s: Small) -> Big {
    f(s)
}

#[inline(never)]
pub extern "C" fn c_make_small(a: i32, b: i32) -> Small {
    Small { a: a + 100, b: b - 100 }
}

#[inline(never)]
pub extern "C" fn c_call_small(f: extern "C" fn(Small) -> Small, s: Small) -> Small {
    f(s)
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mixed {
    pub a: i64,
    pub b: f64,
}

#[inline(never)]
pub fn make_mixed(a: i64, b: f64) -> Mixed {
    Mixed { a: a + 3, b: b * 2.0 }
}

#[inline(never)]
pub fn sum_mixed(m: Mixed) -> f64 {
    m.a as f64 + m.b
}

#[inline(never)]
pub fn make_f2(x: f64, y: f64) -> (f64, f64) {
    (x + 1.0, y + 2.0)
}

#[inline(never)]
pub fn sum_f2(p: (f64, f64)) -> f64 {
    p.0 * 3.0 + p.1
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mixed2 {
    pub b: f64,
    pub a: i64,
}

#[inline(never)]
pub fn make_mixed2(a: i64, b: f64) -> Mixed2 {
    Mixed2 { b: b * 3.0, a: a - 7 }
}

#[inline(never)]
pub fn sum_mixed2(m: Mixed2) -> f64 {
    m.a as f64 - m.b
}

#[inline(never)]
pub fn call_mixed_cb(f: fn(i64, f64) -> Mixed, a: i64, b: f64) -> Mixed {
    f(a, b)
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct F2Mix {
    pub x: f32,
    pub y: f64,
}

#[inline(never)]
pub fn make_f2mix(x: f32, y: f64) -> F2Mix {
    F2Mix { x: x + 1.5, y: y * 2.0 }
}

#[inline(never)]
pub fn sum_f2mix(v: F2Mix) -> f64 {
    v.x as f64 + v.y
}

#[inline(never)]
pub extern "C" fn c_u8(x: u8) -> u8 {
    x.wrapping_add(200)
}

#[inline(never)]
pub extern "C" fn c_i16(x: i16) -> i16 {
    x.wrapping_sub(1000)
}

#[inline(never)]
pub extern "C" fn c_bool(x: bool) -> bool {
    !x
}

#[inline(never)]
pub fn rust_u8(x: u8) -> u8 {
    x.wrapping_add(123)
}

#[inline(never)]
pub fn rust_i16(x: i16) -> i16 {
    x.wrapping_add(500)
}

#[inline(never)]
pub extern "C" fn c_call_u8(f: extern "C" fn(u8) -> u8, x: u8) -> u8 {
    f(x)
}

#[inline(never)]
pub extern "C" fn c_call_i16(f: extern "C" fn(i16) -> i16, x: i16) -> i16 {
    f(x)
}
