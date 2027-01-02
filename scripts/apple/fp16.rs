// Compare exact lane bits with the same hardware instructions under stock rustc.
use std::arch::{aarch64::{float32x4_t, float64x2_t, uint16x4_t}, asm};
use std::io::{self, Write};
use std::mem::transmute;

#[target_feature(enable = "fp16")]
unsafe fn convert(h: [u16; 4], out: &mut Vec<u8>) {
    unsafe {
        let a: uint16x4_t = transmute(h);
        let f: float32x4_t;
        let (lo, hi): (float64x2_t, float64x2_t);
        asm!("fcvtl {0:v}.4s, {1:v}.4h", out(vreg) f, in(vreg) a, options(pure, nomem, nostack));
        asm!("fcvtl {2:v}.4s, {3:v}.4h", "fcvtl {0:v}.2d, {2:v}.2s", "fcvtl2 {1:v}.2d, {2:v}.4s",
             lateout(vreg) lo, lateout(vreg) hi, out(vreg) _, in(vreg) a, options(pure, nomem, nostack));
        out.extend_from_slice(&transmute::<_, [u8; 16]>(f));
        out.extend_from_slice(&transmute::<_, [u8; 32]>([lo, hi]));
        // One binary64 ULP above the midpoint between 1 and the next half.
        // Two-step narrowing rounds to 1, direct narrowing rounds up.
        let midpoint = f64::from_bits(0x3ff0_0200_0000_0001);
        let hi = if h[0] == 0 { transmute([midpoint, -midpoint]) } else { hi };
        let (b, c): (uint16x4_t, uint16x4_t);
        asm!("fcvtn {0:v}.4h, {1:v}.4s", out(vreg) b, in(vreg) f, options(pure, nomem, nostack));
        asm!("fcvtn {1:v}.2s, {2:v}.2d", "fcvtn2 {1:v}.4s, {3:v}.2d", "fcvtn {0:v}.4h, {1:v}.4s",
             lateout(vreg) c, out(vreg) _, in(vreg) lo, in(vreg) hi, options(pure, nomem, nostack));
        out.extend_from_slice(&transmute::<_, [u8; 8]>(b));
        out.extend_from_slice(&transmute::<_, [u8; 8]>(c));
        for x in h {
            let (s, d): (f32, f64);
            let (hs, hd): (u16, u16);
            asm!("fcvt {0:s}, {1:h}", out(vreg) s, in(vreg) x, options(pure, nomem, nostack));
            asm!("fcvt {0:d}, {1:h}", out(vreg) d, in(vreg) x, options(pure, nomem, nostack));
            asm!("fcvt {0:h}, {1:s}", out(vreg) hs, in(vreg) s, options(pure, nomem, nostack));
            let d = if x == 0 { midpoint } else { d };
            asm!("fcvt {0:h}, {1:d}", out(vreg) hd, in(vreg) d, options(pure, nomem, nostack));
            out.extend_from_slice(&s.to_le_bytes());
            out.extend_from_slice(&d.to_le_bytes());
            out.extend_from_slice(&hs.to_le_bytes());
            out.extend_from_slice(&hd.to_le_bytes());
            let y = x.wrapping_mul(517).wrapping_add(29);
            macro_rules! binary {
                ($op:literal) => {{
                    let r: u16;
                    asm!(concat!($op, " {0:h}, {1:h}, {2:h}"),
                         out(vreg) r, in(vreg) x, in(vreg) y, options(pure, nomem, nostack));
                    out.extend_from_slice(&r.to_le_bytes());
                }};
            }
            binary!("fadd");
            binary!("fsub");
            binary!("fmul");
            binary!("fdiv");
        }
    }
}

fn main() {
    if !std::arch::is_aarch64_feature_detected!("fp16") { return; }
    let mut out = Vec::new();
    for x in (0..=u16::MAX).step_by(4) {
        unsafe { convert([x, x+1, x+2, x+3], &mut out); }
    }
    io::stdout().write_all(&out).unwrap();
}
