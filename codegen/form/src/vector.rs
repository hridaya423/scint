//! Instructions on vectors, for `Op::Vec`: `aux` is the place in `LIST`. The interpreter computes them here; the machine code only needs
//! what stands in the list. Lanes are counted from the lowest.
use crate::Ty;

/// What the operands are. `ty` is the type of the result: V128, or V256, for which AVX2 does the same to each 16 bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    /// a, b of the type `ty`.
    Two,
    /// a of the type `ty`.
    One,
    /// The same as `One`, but the opcode has this number in place of a register, and `c` is the distance.
    ShiftBy(u8),
    /// a of the type `ty`; b is always V128 and holds the distance in its low 64 bits.
    Shift,
    /// a is V128; its low lanes become wider.
    Widen,
    /// a and the result are V128, and never wider: two lanes of 8 bytes become the two low ones of 4 bytes, the rest is 0.
    Shrink,
    /// `ty` is V128, a is V256: the half that `c` names.
    Take,
    /// `ty` is V256, a is V256, b is V128 and replaces the half that `c` names.
    Put,
    /// `ty` is V256 only, a and perhaps b too: lanes cross the middle.
    Cross,
    /// `ty` is I32: a, b of the type `c`; the result is 0 or 1. `ptest`, with the condition of the second opcode (`setcc`).
    Test(u8),
}

#[derive(Clone, Copy, Debug)]
pub struct Vector {
    pub name: &'static str,
    pub shape: Shape,
    /// 0, 0x66, 0xf3 or 0xf2.
    pub prefix: u8,
    /// The opcode follows 0f (1), 0f 38 (2) or 0f 3a (3). 4 denotes NEON. 0 is no instruction of the processor.
    pub map: u8,
    pub op: u8,
    /// `c` is a number that follows as a byte.
    pub number: bool,
    /// The processor's feature that it needs at 128 bits. At 256 bits all need AVX2, those on floats AVX.
    pub needs: Needs,
    /// a and b may change places.
    pub swaps: bool,
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Needs {
    Sse2,
    Ssse3,
    Sse41,
    Aes,
    Clmul,
    Sha,
    Avx,
    Avx2,
    Avx512f,
    Vpclmulqdq,
}
impl Needs {
    /// Its bit in `Body::needs`; none for what every x86-64 has.
    pub const fn bit(self) -> u32 {
        if self as u32 == 0 { 0 } else { 1 << self as u32 }
    }
}
use Needs::*;
use Shape::*;

const fn v(name: &'static str, shape: Shape, prefix: u8, map: u8, op: u8, number: bool, needs: Needs, swaps: bool) -> Vector {
    Vector { name, shape, prefix, map, op, number, needs, swaps }
}
const fn two(name: &'static str, op: u8) -> Vector {
    v(name, Two, 0x66, 1, op, false, Sse2, false)
}
const fn even(name: &'static str, op: u8) -> Vector {
    v(name, Two, 0x66, 1, op, false, Sse2, true)
}
const fn late(name: &'static str, op: u8, needs: Needs, swaps: bool) -> Vector {
    v(name, Two, 0x66, 2, op, false, needs, swaps)
}
const fn float(name: &'static str, prefix: u8, op: u8) -> Vector {
    v(name, Two, prefix, 1, op, false, Sse2, false)
}
const fn by(name: &'static str, op: u8, ext: u8) -> Vector {
    v(name, ShiftBy(ext), 0x66, 1, op, true, Sse2, false)
}
const fn lane(name: &'static str) -> Vector {
    v(name, Two, 0, 0, 0, false, Sse2, false)
}
const fn widen(name: &'static str, op: u8) -> Vector {
    v(name, Widen, 0x66, 2, op, false, Sse41, false)
}

#[cfg(target_arch = "aarch64")]
const fn neon(name: &'static str) -> Vector {
    v(name, Two, 0, 4, 0, false, Sse2, false)
}

/// New ones go at the end: the place is the number in the form.
pub const LIST: &[Vector] = &[
    even("paddb", 0xfc), even("paddw", 0xfd), even("paddd", 0xfe), even("paddq", 0xd4),
    two("psubb", 0xf8), two("psubw", 0xf9), two("psubd", 0xfa), two("psubq", 0xfb),
    even("paddusb", 0xdc), even("paddusw", 0xdd), two("psubusb", 0xd8), two("psubusw", 0xd9),
    even("paddsb", 0xec), even("paddsw", 0xed), two("psubsb", 0xe8), two("psubsw", 0xe9),
    even("pmullw", 0xd5), even("pmulhw", 0xe5), even("pmulhuw", 0xe4), even("pmuludq", 0xf4), even("pmaddwd", 0xf5), even("psadbw", 0xf6),
    late("pmulld", 0x40, Sse41, true), late("pmaddubsw", 0x04, Ssse3, false), late("pmulhrsw", 0x0b, Ssse3, true),
    even("pminub", 0xda), even("pmaxub", 0xde), even("pminsw", 0xea), even("pmaxsw", 0xee),
    late("pminsb", 0x38, Sse41, true), late("pmaxsb", 0x3c, Sse41, true), late("pminuw", 0x3a, Sse41, true), late("pmaxuw", 0x3e, Sse41, true),
    late("pminsd", 0x39, Sse41, true), late("pmaxsd", 0x3d, Sse41, true), late("pminud", 0x3b, Sse41, true), late("pmaxud", 0x3f, Sse41, true),
    two("pandn", 0xdf),
    two("punpcklbw", 0x60), two("punpcklwd", 0x61), two("punpckldq", 0x62), two("punpcklqdq", 0x6c),
    two("punpckhbw", 0x68), two("punpckhwd", 0x69), two("punpckhdq", 0x6a), two("punpckhqdq", 0x6d),
    two("packsswb", 0x63), two("packssdw", 0x6b), two("packuswb", 0x67), late("packusdw", 0x2b, Sse41, false),
    late("pshufb", 0x00, Ssse3, false),
    v("palignr", Two, 0x66, 3, 0x0f, true, Ssse3, false),
    v("pshufd", One, 0x66, 1, 0x70, true, Sse2, false), v("pshuflw", One, 0xf2, 1, 0x70, true, Sse2, false), v("pshufhw", One, 0xf3, 1, 0x70, true, Sse2, false),
    v("shufps", Two, 0, 1, 0xc6, true, Sse2, false), v("shufpd", Two, 0x66, 1, 0xc6, true, Sse2, false),
    by("psllw", 0x71, 6), by("pslld", 0x72, 6), by("psllq", 0x73, 6), by("psrlw", 0x71, 2), by("psrld", 0x72, 2), by("psrlq", 0x73, 2),
    by("psraw", 0x71, 4), by("psrad", 0x72, 4), by("pslldq", 0x73, 7), by("psrldq", 0x73, 3),
    v("psllw_v", Shift, 0x66, 1, 0xf1, false, Sse2, false), v("pslld_v", Shift, 0x66, 1, 0xf2, false, Sse2, false), v("psllq_v", Shift, 0x66, 1, 0xf3, false, Sse2, false),
    v("psrlw_v", Shift, 0x66, 1, 0xd1, false, Sse2, false), v("psrld_v", Shift, 0x66, 1, 0xd2, false, Sse2, false), v("psrlq_v", Shift, 0x66, 1, 0xd3, false, Sse2, false),
    v("psraw_v", Shift, 0x66, 1, 0xe1, false, Sse2, false), v("psrad_v", Shift, 0x66, 1, 0xe2, false, Sse2, false),
    widen("pmovzxbw", 0x30), widen("pmovzxbd", 0x31), widen("pmovzxbq", 0x32), widen("pmovzxwd", 0x33), widen("pmovzxwq", 0x34), widen("pmovzxdq", 0x35),
    widen("pmovsxbw", 0x20), widen("pmovsxbd", 0x21), widen("pmovsxbq", 0x22), widen("pmovsxwd", 0x23), widen("pmovsxwq", 0x24), widen("pmovsxdq", 0x25),
    v("vextracti128", Take, 0x66, 3, 0x39, true, Avx2, false), v("vinserti128", Put, 0x66, 3, 0x38, true, Avx2, false),
    v("vperm2i128", Cross, 0x66, 3, 0x46, true, Avx2, false),
    // Encoded with W = 1 and one operand; it stands in the place of the second.
    v("vpermq", Cross, 0x66, 3, 0x00, true, Avx2, false),
    // a = the numbers of the lanes, b = the lanes, as the processor has them.
    v("vpermd", Cross, 0x66, 2, 0x36, false, Avx2, false),
    late("aesenc", 0xdc, Aes, false), late("aesenclast", 0xdd, Aes, false), late("aesdec", 0xde, Aes, false), late("aesdeclast", 0xdf, Aes, false),
    v("pclmulqdq", Two, 0x66, 3, 0x44, true, Clmul, false),
    float("addps", 0, 0x58), float("addpd", 0x66, 0x58), float("subps", 0, 0x5c), float("subpd", 0x66, 0x5c),
    float("mulps", 0, 0x59), float("mulpd", 0x66, 0x59), float("divps", 0, 0x5e), float("divpd", 0x66, 0x5e),
    float("minps", 0, 0x5d), float("minpd", 0x66, 0x5d), float("maxps", 0, 0x5f), float("maxpd", 0x66, 0x5f),
    v("sqrtps", One, 0, 1, 0x51, false, Sse2, false), v("sqrtpd", One, 0x66, 1, 0x51, false, Sse2, false),
    v("cvtdq2ps", One, 0, 1, 0x5b, false, Sse2, false), v("cvttps2dq", One, 0xf3, 1, 0x5b, false, Sse2, false),
    v("ptest_z", Test(0x94), 0x66, 2, 0x17, false, Sse41, false), v("ptest_c", Test(0x92), 0x66, 2, 0x17, false, Sse41, false), v("ptest_nzc", Test(0x97), 0x66, 2, 0x17, false, Sse41, false),
    // The number is the condition: equal, less, less or equal, one is no number, and the opposite of each. A lane is all ones or 0.
    v("cmpps", Two, 0, 1, 0xc2, true, Sse2, false), v("cmppd", Two, 0x66, 1, 0xc2, true, Sse2, false),
    v("cvtdq2pd", Widen, 0xf3, 1, 0xe6, false, Sse2, false), v("cvtps2pd", Widen, 0, 1, 0x5a, false, Sse2, false),
    v("cvtpd2ps", Shrink, 0x66, 1, 0x5a, false, Sse2, false), v("cvttpd2dq", Shrink, 0x66, 1, 0xe6, false, Sse2, false),
    v("cvtpd2dq", Shrink, 0xf2, 1, 0xe6, false, Sse2, false), v("cvtps2dq", One, 0x66, 1, 0x5b, false, Sse2, false),
    v("roundps", One, 0x66, 3, 0x08, true, Sse41, false), v("roundpd", One, 0x66, 3, 0x09, true, Sse41, false),
    v("pabsb", One, 0x66, 2, 0x1c, false, Ssse3, false), v("pabsw", One, 0x66, 2, 0x1d, false, Ssse3, false), v("pabsd", One, 0x66, 2, 0x1e, false, Ssse3, false),
    late("psignb", 0x08, Ssse3, false), late("psignw", 0x09, Ssse3, false), late("psignd", 0x0a, Ssse3, false),
    late("phaddw", 0x01, Ssse3, false), late("phaddd", 0x02, Ssse3, false), late("phsubw", 0x05, Ssse3, false), late("phsubd", 0x06, Ssse3, false),
    late("vpsllvd", 0x47, Avx2, false), late("vpsrlvd", 0x45, Avx2, false), late("vpsravd", 0x46, Avx2, false),
    // Encoded with W = 1.
    late("vpsllvq", 0x47, Avx2, false), late("vpsrlvq", 0x45, Avx2, false),
    v("aesimc", One, 0x66, 2, 0xdb, false, Aes, false), v("aeskeygenassist", One, 0x66, 3, 0xdf, true, Aes, false),
    // Each lane by the lane of b. No processor's instructions (map 0): `late` replaces them before the machine code.
    lane("lshl16"), lane("lshl32"), lane("lshl64"), lane("lshr16"), lane("lshr32"), lane("lshr64"), lane("lsar16"), lane("lsar32"), lane("lsar64"),
    #[cfg(target_arch = "aarch64")]
    neon("umaxp16b"),
    #[cfg(target_arch = "aarch64")]
    neon("tbl16b"),
    #[cfg(target_arch = "aarch64")]
    neon("sqdmulh8h"),
    #[cfg(target_arch = "aarch64")]
    neon("sqdmulh4s"),
    #[cfg(target_arch = "aarch64")]
    neon("sqdmulh2s"),
    #[cfg(target_arch = "aarch64")]
    neon("lshl8"),
    #[cfg(target_arch = "aarch64")]
    neon("lshr8"),
    #[cfg(target_arch = "aarch64")]
    neon("lsar8"),
    #[cfg(target_arch = "aarch64")]
    v("xtn16", One, 0, 4, 0, true, Sse2, false),
    #[cfg(target_arch = "aarch64")]
    v("xtn32", One, 0, 4, 0, true, Sse2, false),
    #[cfg(target_arch = "aarch64")]
    v("xtn64", One, 0, 4, 0, true, Sse2, false),
    #[cfg(target_arch = "aarch64")]
    v("ext16b", Two, 0, 4, 0, true, Sse2, false),
    #[cfg(target_arch = "aarch64")]
    v("psllb", One, 0, 4, 0, true, Sse2, false),
    #[cfg(target_arch = "aarch64")]
    v("psrlb", One, 0, 4, 0, true, Sse2, false),
    #[cfg(target_arch = "aarch64")]
    v("psrab", One, 0, 4, 0, true, Sse2, false),
    #[cfg(target_arch = "aarch64")]
    v("psraq", One, 0, 4, 0, true, Sse2, false),
];

/// The number of an instruction by its name.
pub const fn number(name: &str) -> u16 {
    let (n, mut k) = (name.as_bytes(), 0);
    while k < LIST.len() {
        let m = LIST[k].name.as_bytes();
        let mut i = 0;
        while i < n.len() && i < m.len() && n[i] == m[i] {
            i += 1;
        }
        if i == n.len() && i == m.len() {
            return k as u16;
        }
        k += 1;
    }
    panic!("no such vector instruction")
}

impl Vector {
    /// The types of a and b when the instruction makes `ty`; `c` counts only for `Test`.
    pub const fn operands(&self, ty: Ty, c: u32) -> (Ty, Ty) {
        match self.shape {
            Two | Cross if self.has_two() => (ty, ty),
            Two | One | ShiftBy(_) | Cross => (ty, Ty::None),
            Shift => (ty, Ty::V128),
            Widen | Shrink => (Ty::V128, Ty::None),
            Take => (Ty::V256, Ty::None),
            Put => (Ty::V256, Ty::V128),
            Test(_) => { let t = if c == Ty::V256 as u32 { Ty::V256 } else { Ty::V128 }; (t, t) }
        }
    }
    /// Whether the encoding sets W, which only the forms with VEX have.
    pub const fn is_long(&self) -> bool {
        matches!((self.map, self.op), (3, 0x00)) || matches!(self.name.as_bytes(), b"vpsllvq" | b"vpsrlvq")
    }
    pub const fn has_two(&self) -> bool {
        match self.shape {
            Two | Shift | Put | Test(_) => true,
            // vpermq is the only one with a single operand.
            Cross => self.op != 0,
            _ => false,
        }
    }
    /// The bits that a function needs for this instruction with the result `ty`.
    pub fn bits(&self, ty: Ty, c: u32) -> u32 {
        let wide = matches!(self.operands(ty, c).0, Ty::V256) || matches!(ty, Ty::V256);
        self.needs.bit() | if !wide { 0 } else if self.is_float() || matches!(self.shape, Test(_)) { Avx.bit() } else { Avx2.bit() | Avx.bit() }
    }
    pub(crate) fn is_neon(&self) -> bool {
        self.map == 4
    }
    pub(crate) fn max_immediate(&self) -> u32 {
        if !self.is_neon() { return 255; }
        match self.name {
            "xtn16" => 8,
            "xtn32" => 16,
            "xtn64" => 32,
            "ext16b" => 15,
            _ => 255,
        }
    }
    pub fn is_float(&self) -> bool {
        self.name.ends_with("ps") || self.name.ends_with("pd") || self.name.starts_with("cvt")
    }
}

pub type Bytes = [u8; 32];

fn lanes<const N: usize>(a: &[u8], b: &[u8], f: impl Fn(u64, u64) -> u64) -> Vec<u8> {
    let get = |x: &[u8]| x.iter().rev().fold(0u64, |n, &b| n << 8 | b as u64);
    a.chunks(N).zip(b.chunks(N)).flat_map(|(x, y)| f(get(x), get(y)).to_le_bytes()[..N].to_vec()).collect()
}
fn sx(v: u64, bytes: usize) -> i64 {
    let k = 64 - 8 * bytes as u32;
    (v << k) as i64 >> k
}
fn clamp(v: i64, lo: i64, hi: i64) -> u64 {
    v.clamp(lo, hi) as u64
}

/// An integer of 32 bits; what does not fit gives the lowest one.
fn whole(x: f64) -> u32 {
    if x > -2147483649.0 && x < 2147483648.0 { x as i32 as u32 } else { 0x8000_0000 }
}

/// What the instruction makes of 16 or 32 bytes. The bytes above the type of the result are 0. `Test` gives 0 or 1 in the first byte.
pub fn compute(k: u16, wide: bool, a: &Bytes, b: &Bytes, c: u32) -> Option<Bytes> {
    let i = LIST.get(k as usize)?;
    let n = c as u8;
    let mut r = [0u8; 32];
    let size = if wide { 32 } else { 16 };
    match i.shape {
        Take => {
            let h = 16 * (n & 1) as usize;
            r[..16].copy_from_slice(&a[h..h + 16]);
        }
        Put => {
            r = *a;
            let h = 16 * (n & 1) as usize;
            r[h..h + 16].copy_from_slice(&b[..16]);
        }
        Cross => match i.name {
            "vpermq" => (0..4).for_each(|k| {
                let from = 8 * (n >> (2 * k) & 3) as usize;
                r[8 * k..8 * k + 8].copy_from_slice(&a[from..from + 8]);
            }),
            "vpermd" => (0..8).for_each(|k| {
                let from = 4 * (a[4 * k] & 7) as usize;
                r[4 * k..4 * k + 4].copy_from_slice(&b[from..from + 4]);
            }),
            _ => (0..2).for_each(|k| {
                let s = n >> (4 * k);
                if s & 8 == 0 {
                    let (x, h) = (if s & 2 == 0 { a } else { b }, 16 * (s & 1) as usize);
                    r[16 * k..16 * k + 16].copy_from_slice(&x[h..h + 16]);
                }
            }),
        },
        Widen if i.is_float() => {
            for k in 0..size / 8 {
                let x = u32::from_le_bytes(a[4 * k..4 * k + 4].try_into().unwrap());
                let v = if i.name == "cvtdq2pd" { x as i32 as f64 } else { f32::from_bits(x) as f64 };
                r[8 * k..8 * k + 8].copy_from_slice(&v.to_le_bytes());
            }
        }
        Shrink => {
            for k in 0..2 {
                let x = f64::from_le_bytes(a[8 * k..8 * k + 8].try_into().unwrap());
                let v = if i.name == "cvtpd2ps" { (x as f32).to_bits() } else { whole(if i.name == "cvtpd2dq" { x.round_ties_even() } else { x }) };
                r[4 * k..4 * k + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        Widen => {
            let at = |c: u8| match c { b'b' => 1, b'w' => 2, b'd' => 4, _ => 8 };
            let s = i.name.as_bytes();
            let (from, to) = (at(s[6]), at(s[7]));
            for k in 0..size / to {
                let v = a[k * from..][..from].iter().rev().fold(0u64, |n, &b| n << 8 | b as u64);
                let v = if s[4] == b's' { sx(v, from) as u64 } else { v };
                r[k * to..][..to].copy_from_slice(&v.to_le_bytes()[..to]);
            }
        }
        Test(cc) => {
            let zero = a[..size].iter().zip(b).all(|(x, y)| x & y == 0);
            let carry = a[..size].iter().zip(b).all(|(x, y)| !x & y == 0);
            r[0] = match cc { 0x94 => zero, 0x92 => carry, _ => !zero && !carry } as u8;
        }
        _ => {
            for h in (0..size).step_by(16) {
                let y: [u8; 16] = b[if i.shape == Shift { 0 } else { h }..][..16].try_into().unwrap();
                r[h..h + 16].copy_from_slice(&sixteen(i, &a[h..h + 16], &y, n)?);
            }
        }
    }
    Some(r)
}

fn sixteen(i: &Vector, a: &[u8], b: &[u8], n: u8) -> Option<Vec<u8>> {
    let join = |lo: &[u8], hi: &[u8]| [lo, hi].concat();
    let unpack = |lanes: usize, from: usize| -> Vec<u8> { (from..from + 8).step_by(lanes).flat_map(|k| join(&a[k..k + lanes], &b[k..k + lanes])).collect() };
    let shift = |bytes: usize, by: u64| -> Option<Vec<u8>> {
        let bits = 8 * bytes as u64;
        let one = |v: u64| match &i.name[..4] {
            "psll" if by < bits => v << by,
            "psrl" if by < bits => v >> by,
            "psra" => (sx(v, bytes) >> by.min(bits - 1)) as u64,
            _ => 0,
        };
        Some(match bytes { 1 => lanes::<1>(a, a, |x, _| one(x)), 2 => lanes::<2>(a, a, |x, _| one(x)), 4 => lanes::<4>(a, a, |x, _| one(x)), _ => lanes::<8>(a, a, |x, _| one(x)) })
    };
    let f4 = |f: fn(f32, f32) -> f32| lanes::<4>(a, b, |x, y| f(f32::from_bits(x as u32), f32::from_bits(y as u32)).to_bits() as u64);
    let f8 = |f: fn(f64, f64) -> f64| lanes::<8>(a, b, |x, y| f(f64::from_bits(x), f64::from_bits(y)).to_bits());
    let words = |k: usize| u32::from_le_bytes(a[4 * k..4 * k + 4].try_into().unwrap());
    let pack = |from: usize, lo: i64, hi: i64| -> Vec<u8> {
        a.chunks(from).chain(b.chunks(from)).flat_map(|c| clamp(sx(c.iter().rev().fold(0, |n, &b| n << 8 | b as u64), from), lo, hi).to_le_bytes()[..from / 2].to_vec()).collect()
    };
    let distance = u64::from_le_bytes(b[..8].try_into().unwrap());
    Some(match i.name {
        "xtn16" | "xtn32" | "xtn64" => {
            let lane = match i.name { "xtn16" => 1, "xtn32" => 2, _ => 4 };
            if n as usize > lane * 8 { return None; }
            let mut out = vec![0; 16];
            for (dst, src) in out.chunks_exact_mut(lane).zip(a.chunks_exact(2 * lane)) {
                let lo = src.iter().rev().fold(0u64, |v, &b| v << 8 | b as u64) >> n;
                dst.copy_from_slice(&lo.to_le_bytes()[..lane]);
            }
            out
        }
        "ext16b" if n < 16 => join(&a[n as usize..], &b[..n as usize]),
        "umaxp16b" => a.chunks_exact(2).chain(b.chunks_exact(2)).map(|x| x[0].max(x[1])).collect(),
        "tbl16b" => b.iter().map(|&x| a.get(x as usize).copied().unwrap_or(0)).collect(),
        "sqdmulh8h" => lanes::<2>(a, b, |x, y| clamp((sx(x, 2) * sx(y, 2)) >> 15, -32768, 32767)),
        "sqdmulh4s" | "sqdmulh2s" => {
            let mut v = lanes::<4>(a, b, |x, y| clamp((sx(x, 4) * sx(y, 4)) >> 31, i32::MIN as i64, i32::MAX as i64));
            if i.name == "sqdmulh2s" { v[8..].fill(0); }
            v
        }
        "lshl8" => lanes::<1>(a, b, |x, y| if y < 8 { x << y } else { 0 }),
        "lshr8" => lanes::<1>(a, b, |x, y| if y < 8 { x >> y } else { 0 }),
        "lsar8" => lanes::<1>(a, b, |x, y| (sx(x, 1) >> y.min(7)) as u64),
        "paddb" => lanes::<1>(a, b, |x, y| x + y), "paddw" => lanes::<2>(a, b, |x, y| x + y),
        "paddd" => lanes::<4>(a, b, |x, y| x + y), "paddq" => lanes::<8>(a, b, u64::wrapping_add),
        "psubb" => lanes::<1>(a, b, u64::wrapping_sub), "psubw" => lanes::<2>(a, b, u64::wrapping_sub),
        "psubd" => lanes::<4>(a, b, u64::wrapping_sub), "psubq" => lanes::<8>(a, b, u64::wrapping_sub),
        "paddusb" => lanes::<1>(a, b, |x, y| (x + y).min(255)), "paddusw" => lanes::<2>(a, b, |x, y| (x + y).min(65535)),
        "psubusb" => lanes::<1>(a, b, u64::saturating_sub), "psubusw" => lanes::<2>(a, b, u64::saturating_sub),
        "paddsb" => lanes::<1>(a, b, |x, y| clamp(sx(x, 1) + sx(y, 1), -128, 127)), "paddsw" => lanes::<2>(a, b, |x, y| clamp(sx(x, 2) + sx(y, 2), -32768, 32767)),
        "psubsb" => lanes::<1>(a, b, |x, y| clamp(sx(x, 1) - sx(y, 1), -128, 127)), "psubsw" => lanes::<2>(a, b, |x, y| clamp(sx(x, 2) - sx(y, 2), -32768, 32767)),
        "pmullw" => lanes::<2>(a, b, |x, y| x * y), "pmulhuw" => lanes::<2>(a, b, |x, y| x * y >> 16),
        "pmulhw" => lanes::<2>(a, b, |x, y| (sx(x, 2) * sx(y, 2) >> 16) as u64), "pmulld" => lanes::<4>(a, b, u64::wrapping_mul),
        "pmulhrsw" => lanes::<2>(a, b, |x, y| (((sx(x, 2) * sx(y, 2)) >> 14) + 1 >> 1) as u64),
        "pmuludq" => lanes::<8>(a, b, |x, y| (x as u32 as u64) * (y as u32 as u64)),
        "pmaddwd" => lanes::<4>(a, b, |x, y| (sx(x, 2) * sx(y, 2) + sx(x >> 16, 2) * sx(y >> 16, 2)) as u64),
        "pmaddubsw" => lanes::<2>(a, b, |x, y| clamp((x & 255) as i64 * sx(y, 1) + (x >> 8) as i64 * sx(y >> 8, 1), -32768, 32767)),
        "psadbw" => lanes::<8>(a, b, |x, y| (0..8).map(|k| (x >> (8 * k) & 255).abs_diff(y >> (8 * k) & 255)).sum()),
        "pminub" => lanes::<1>(a, b, u64::min), "pmaxub" => lanes::<1>(a, b, u64::max), "pminuw" => lanes::<2>(a, b, u64::min), "pmaxuw" => lanes::<2>(a, b, u64::max),
        "pminud" => lanes::<4>(a, b, u64::min), "pmaxud" => lanes::<4>(a, b, u64::max),
        "pminsb" => lanes::<1>(a, b, |x, y| sx(x, 1).min(sx(y, 1)) as u64), "pmaxsb" => lanes::<1>(a, b, |x, y| sx(x, 1).max(sx(y, 1)) as u64),
        "pminsw" => lanes::<2>(a, b, |x, y| sx(x, 2).min(sx(y, 2)) as u64), "pmaxsw" => lanes::<2>(a, b, |x, y| sx(x, 2).max(sx(y, 2)) as u64),
        "pminsd" => lanes::<4>(a, b, |x, y| sx(x, 4).min(sx(y, 4)) as u64), "pmaxsd" => lanes::<4>(a, b, |x, y| sx(x, 4).max(sx(y, 4)) as u64),
        "pandn" => lanes::<8>(a, b, |x, y| !x & y),
        "punpcklbw" => unpack(1, 0), "punpcklwd" => unpack(2, 0), "punpckldq" => unpack(4, 0), "punpcklqdq" => unpack(8, 0),
        "punpckhbw" => unpack(1, 8), "punpckhwd" => unpack(2, 8), "punpckhdq" => unpack(4, 8), "punpckhqdq" => unpack(8, 8),
        "packsswb" => pack(2, -128, 127), "packuswb" => pack(2, 0, 255), "packssdw" => pack(4, -32768, 32767), "packusdw" => pack(4, 0, 65535),
        "pshufb" => b.iter().map(|&k| if k & 128 != 0 { 0 } else { a[k as usize & 15] }).collect(),
        // b is the low part.
        "palignr" => (0..16).map(|k| { let k = k + n as usize; if k < 16 { b[k] } else if k < 32 { a[k - 16] } else { 0 } }).collect(),
        "pshufd" => (0..4).flat_map(|k| words((n >> (2 * k) & 3) as usize).to_le_bytes()).collect(),
        "pshuflw" => join(&(0..4).flat_map(|k| a[2 * (n >> (2 * k) & 3) as usize..][..2].to_vec()).collect::<Vec<_>>(), &a[8..]),
        "pshufhw" => join(&a[..8], &(0..4).flat_map(|k| a[8 + 2 * (n >> (2 * k) & 3) as usize..][..2].to_vec()).collect::<Vec<_>>()),
        "shufps" => (0..4).flat_map(|k| (if k < 2 { a } else { b })[4 * (n >> (2 * k) & 3) as usize..][..4].to_vec()).collect(),
        // At 256 bits the upper half has two bits of its own; `verify` keeps the four the same.
        "shufpd" => join(&a[8 * (n & 1) as usize..][..8], &b[8 * (n >> 1 & 1) as usize..][..8]),
        "psllb" | "psrlb" | "psrab" => shift(1, n as u64)?,
        "psllw" | "psrlw" | "psraw" => shift(2, n as u64)?,
        "pslld" | "psrld" | "psrad" => shift(4, n as u64)?,
        "psllq" | "psrlq" | "psraq" => shift(8, n as u64)?,
        "psllw_v" | "psrlw_v" | "psraw_v" => shift(2, distance)?, "pslld_v" | "psrld_v" | "psrad_v" => shift(4, distance)?, "psllq_v" | "psrlq_v" => shift(8, distance)?,
        "pslldq" => (0..16).map(|k| if k >= n as usize { a[k - n as usize] } else { 0 }).collect(),
        "psrldq" => (0..16).map(|k| *a.get(k + n as usize).unwrap_or(&0)).collect(),
        "pclmulqdq" => {
            let (x, y) = (u64::from_le_bytes(a[8 * (n & 1) as usize..][..8].try_into().unwrap()), u64::from_le_bytes(b[8 * (n >> 4 & 1) as usize..][..8].try_into().unwrap()));
            (0..64).filter(|k| y >> k & 1 != 0).fold(0u128, |r, k| r ^ (x as u128) << k).to_le_bytes().to_vec()
        }
        "aesenc" | "aesenclast" | "aesdec" | "aesdeclast" => aes(a, b, i.name.contains("dec"), i.name.ends_with("last")),
        "addps" => f4(|x, y| x + y), "addpd" => f8(|x, y| x + y), "subps" => f4(|x, y| x - y), "subpd" => f8(|x, y| x - y),
        "mulps" => f4(|x, y| x * y), "mulpd" => f8(|x, y| x * y), "divps" => f4(|x, y| x / y), "divpd" => f8(|x, y| x / y),
        // If one is no number, or both are 0, the result is b.
        "minps" => f4(|x, y| if x < y { x } else { y }), "minpd" => f8(|x, y| if x < y { x } else { y }),
        "maxps" => f4(|x, y| if x > y { x } else { y }), "maxpd" => f8(|x, y| if x > y { x } else { y }),
        "sqrtps" => lanes::<4>(a, a, |x, _| f32::from_bits(x as u32).sqrt().to_bits() as u64), "sqrtpd" => lanes::<8>(a, a, |x, _| f64::from_bits(x).sqrt().to_bits()),
        "cvtdq2ps" => lanes::<4>(a, a, |x, _| (x as u32 as i32 as f32).to_bits() as u64),
        "cvttps2dq" => lanes::<4>(a, a, |x, _| whole(f32::from_bits(x as u32) as f64) as u64),
        "cvtps2dq" => lanes::<4>(a, a, |x, _| whole(f32::from_bits(x as u32).round_ties_even() as f64) as u64),
        "cmpps" | "cmppd" => {
            let holds = |x: f64, y: f64| (match n & 3 { 0 => x == y, 1 => x < y, 2 => x <= y, _ => x.is_nan() || y.is_nan() }) != (n & 4 != 0);
            let ones = |c: bool| if c { u64::MAX } else { 0 };
            if i.name == "cmpps" { lanes::<4>(a, b, |x, y| ones(holds(f32::from_bits(x as u32) as f64, f32::from_bits(y as u32) as f64))) } else { lanes::<8>(a, b, |x, y| ones(holds(f64::from_bits(x), f64::from_bits(y)))) }
        }
        // Bit 2 of the number asks for the mode that the program has set, which is to the nearest.
        "roundps" | "roundpd" => {
            let f = |x: f64| match n & 7 { 1 => x.floor(), 2 => x.ceil(), 3 => x.trunc(), _ => x.round_ties_even() };
            if i.name == "roundps" { lanes::<4>(a, a, |x, _| (f(f32::from_bits(x as u32) as f64) as f32).to_bits() as u64) } else { lanes::<8>(a, a, |x, _| f(f64::from_bits(x)).to_bits()) }
        }
        "pabsb" => lanes::<1>(a, a, |x, _| sx(x, 1).unsigned_abs()), "pabsw" => lanes::<2>(a, a, |x, _| sx(x, 2).unsigned_abs()), "pabsd" => lanes::<4>(a, a, |x, _| sx(x, 4).unsigned_abs()),
        "psignb" => lanes::<1>(a, b, |x, y| (sx(x, 1) * sx(y, 1).signum()) as u64), "psignw" => lanes::<2>(a, b, |x, y| (sx(x, 2) * sx(y, 2).signum()) as u64),
        "psignd" => lanes::<4>(a, b, |x, y| (sx(x, 4) * sx(y, 4).signum()) as u64),
        "phaddw" | "phsubw" => a.chunks(4).chain(b.chunks(4)).flat_map(|c| { let (x, y) = (u16::from_le_bytes([c[0], c[1]]), u16::from_le_bytes([c[2], c[3]])); (if i.op == 1 { x.wrapping_add(y) } else { x.wrapping_sub(y) }).to_le_bytes() }).collect(),
        "phaddd" | "phsubd" => a.chunks(8).chain(b.chunks(8)).flat_map(|c| { let (x, y) = (u32::from_le_bytes(c[..4].try_into().unwrap()), u32::from_le_bytes(c[4..].try_into().unwrap())); (if i.op == 2 { x.wrapping_add(y) } else { x.wrapping_sub(y) }).to_le_bytes() }).collect(),
        "vpsllvd" => lanes::<4>(a, b, |x, y| if y < 32 { x << y } else { 0 }), "vpsrlvd" => lanes::<4>(a, b, |x, y| if y < 32 { x >> y } else { 0 }),
        "vpsravd" => lanes::<4>(a, b, |x, y| (sx(x, 4) >> y.min(31)) as u64),
        "vpsllvq" => lanes::<8>(a, b, |x, y| if y < 64 { x << y } else { 0 }), "vpsrlvq" => lanes::<8>(a, b, |x, y| if y < 64 { x >> y } else { 0 }),
        "lshl16" => lanes::<2>(a, b, |x, y| if y < 16 { x << y } else { 0 }), "lshl32" => lanes::<4>(a, b, |x, y| if y < 32 { x << y } else { 0 }),
        "lshl64" => lanes::<8>(a, b, |x, y| if y < 64 { x << y } else { 0 }), "lshr16" => lanes::<2>(a, b, |x, y| if y < 16 { x >> y } else { 0 }),
        "lshr32" => lanes::<4>(a, b, |x, y| if y < 32 { x >> y } else { 0 }), "lshr64" => lanes::<8>(a, b, |x, y| if y < 64 { x >> y } else { 0 }),
        "lsar16" => lanes::<2>(a, b, |x, y| (sx(x, 2) >> y.min(15)) as u64), "lsar32" => lanes::<4>(a, b, |x, y| (sx(x, 4) >> y.min(31)) as u64),
        "lsar64" => lanes::<8>(a, b, |x, y| (sx(x, 8) >> y.min(63)) as u64),
        "aesimc" => a.chunks(4).flat_map(|c| (0..4).map(|k| (0..4).fold(0, |r, j| r ^ times(c[(k + j) % 4], [14, 11, 13, 9][j]))).collect::<Vec<u8>>()).collect(),
        "aeskeygenassist" => {
            let s = |k: usize| forward(a[k]);
            let (x, y) = ([s(4), s(5), s(6), s(7)], [s(12), s(13), s(14), s(15)]);
            [x, [x[1] ^ n, x[2], x[3], x[0]], y, [y[1] ^ n, y[2], y[3], y[0]]].concat()
        }
        _ => return None,
    })
}

/// In the field of the cipher.
fn times(mut x: u8, mut y: u8) -> u8 {
    let mut r = 0;
    while y != 0 {
        if y & 1 != 0 {
            r ^= x;
        }
        x = x << 1 ^ if x & 128 != 0 { 0x1b } else { 0 };
        y >>= 1;
    }
    r
}
/// Its table: x to the power of 254 is the inverse.
fn forward(x: u8) -> u8 {
    let i = (0..253).fold(x, |r, _| times(r, x));
    i ^ i.rotate_left(1) ^ i.rotate_left(2) ^ i.rotate_left(3) ^ i.rotate_left(4) ^ 0x63
}

/// One round on a state of 16 bytes, by the definition of the cipher.
fn aes(state: &[u8], key: &[u8], back: bool, last: bool) -> Vec<u8> {
    let mut table: Vec<u8> = (0..=255).map(forward).collect();
    if back {
        let mut t = vec![0; 256];
        table.iter().enumerate().for_each(|(k, &v)| t[v as usize] = k as u8);
        table = t;
    }
    let moved: Vec<u8> = (0..16).map(|k| table[state[(k + if back { 16 - 4 * (k % 4) } else { 4 * (k % 4) }) % 16] as usize]).collect();
    let mix: [u8; 4] = if back { [14, 11, 13, 9] } else { [2, 3, 1, 1] };
    (0..16).map(|k| {
        let c = &moved[k / 4 * 4..][..4];
        let v = if last { moved[k] } else { (0..4).fold(0, |r, j| r ^ times(c[(k + j) % 4], mix[j])) };
        v ^ key[k]
    }).collect()
}
