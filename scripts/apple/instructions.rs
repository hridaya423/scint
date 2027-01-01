#![feature(f16)]
use std::arch::asm;
use std::hint::black_box;

fn main() {
    macro_rules! select {
        ($t:ty, $xor:literal, $cmp:literal, $choose:literal, $equal:literal) => {{
            for (x, y) in [(0, 0), (0xff00, 0), (0, 1), (<$t>::MAX, <$t>::MAX), (<$t>::MAX, <$t>::MAX >> 1)] {
                let (x, y) = black_box((x, y));
                let mut dst = 0x7f41u16;
                unsafe {
                    asm!($xor, $cmp, $choose, out(reg) _, in(reg) x, in(reg) y,
                        inlateout(reg) dst, in(reg) 0x82eeu16, in(reg) dst, options(pure, nomem, nostack));
                }
                assert_eq!(dst, if (x == y) == $equal { 0x82ee } else { 0x7f41 });
            }
        }};
    }
    select!(u16, "eor {0:w}, {1:w}, {2:w}", "tst {0:w}, 0xffff", "csel {3:w}, {4:w}, {5:w}, EQ", true);
    select!(u16, "eor {0:w}, {1:w}, {2:w}", "tst {0:w}, 0xffff", "csel {3:w}, {4:w}, {5:w}, NE", false);
    select!(u32, "eor {0:w}, {1:w}, {2:w}", "cmp {0:w}, 0", "csel {3:w}, {4:w}, {5:w}, EQ", true);
    select!(u32, "eor {0:w}, {1:w}, {2:w}", "cmp {0:w}, 0", "csel {3:w}, {4:w}, {5:w}, NE", false);
    select!(u64, "eor {0:x}, {1:x}, {2:x}", "cmp {0:x}, 0", "csel {3:x}, {4:x}, {5:x}, EQ", true);
    select!(u64, "eor {0:x}, {1:x}, {2:x}", "cmp {0:x}, 0", "csel {3:x}, {4:x}, {5:x}, NE", false);
    let witness = black_box(37u64);
    unsafe { asm!("# {}", in(reg) &witness, options(readonly, preserves_flags, nostack)) };
    assert_eq!(witness, 37);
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
