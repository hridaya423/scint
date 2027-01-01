#![feature(f16)]
use std::arch::asm;
use std::hint::black_box;

fn main() {
    for (v, want) in [(9.0, 3.0), (0.25, 0.5), (-0.0, -0.0), (f64::INFINITY, f64::INFINITY)] {
        let mut d: f64 = black_box(v);
        let mut s = d as f32;
        let mut h = d as f16;
        unsafe {
            asm!("fsqrt {0:d}, {0:d}", inout(vreg) d, options(nomem, nostack, pure));
            asm!("fsqrt {0:s}, {0:s}", inout(vreg) s, options(nomem, nostack, pure));
            asm!("fsqrt {0:h}, {0:h}", inout(vreg) h, options(nomem, nostack, pure));
        }
        assert_eq!(d.to_bits(), want.to_bits());
        assert_eq!(s.to_bits(), (want as f32).to_bits());
        assert_eq!(h.to_bits(), (want as f16).to_bits());
    }
    for (v, want) in [(3.5, 4.0), (2.5, 2.0), (-1.5, -2.0), (0.125, 0.0)] {
        let mut d: f64 = black_box(v);
        let mut s = d as f32;
        let mut h = d as f16;
        unsafe {
            asm!("mov fp, fp", options(nomem, preserves_flags, nostack));
            asm!("mov fp, fp", in("x0") &d, options(nomem, preserves_flags, nostack));
            asm!("nop", options(nomem, preserves_flags, nostack));
            asm!("frintn {0:d}, {0:d}", inout(vreg) d, options(nomem, nostack, pure));
            asm!("frintn {0:s}, {0:s}", inout(vreg) s, options(nomem, nostack, pure));
            asm!("frintn {0:h}, {0:h}", inout(vreg) h, options(nomem, nostack, pure));
        }
        assert_eq!(d, want);
        assert_eq!(s, want as f32);
        assert_eq!(h, want as f16);
    }
}
