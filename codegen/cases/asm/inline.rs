//! Inline assembly as programs use it; prints what must be the same as with LLVM.
use std::arch::asm;
use std::hint::black_box as b;

#[repr(C)]
struct Utsname([u8; 390]);

fn call(n: u64, x: u64, y: u64, z: u64) -> i64 {
    let r;
    unsafe { asm!("syscall", inlateout("rax") n => r, in("rdi") x, in("rsi") y, in("rdx") z, lateout("rcx") _, lateout("r11") _, options(nostack)) };
    r
}
fn six(n: u64, a: [u64; 6]) -> i64 {
    let r;
    unsafe { asm!("syscall", inlateout("rax") n => r, in("rdi") a[0], in("rsi") a[1], in("rdx") a[2], in("r10") a[3], in("r8") a[4], in("r9") a[5], lateout("rcx") _, lateout("r11") _, options(nostack, preserves_flags)) };
    r
}
#[inline(never)]
fn kept(x: u64) -> [u64; 5] {
    let (p, q, r, s): (u64, u64, u64, u64);
    unsafe { asm!("mov r12, rdi\nmov r13, rdi\nadd r13, 1\nmov r14, r13\nadd r14, 1\nmov r15, r14\nimul r15, r15", in("rdi") x, out("r12") p, out("r13") q, out("r14") r, out("r15") s) };
    [x, p, q, r, s]
}
fn many(a: u32, c: u16, d: u8, e: i64) -> (u32, u16, u8, i64) {
    let (mut a, mut c, mut d, mut e) = (a, c, d, e);
    unsafe {
        asm!("add {0:e}, {0:e}", inout(reg) a);
        asm!("xor {0:x}, -1", inout(reg) c);
        asm!("neg {0}", inout(reg_byte) d);
        asm!("sar {0}, {k}", inout(reg) e, k = const 3);
    }
    (a, c, d, e)
}
fn flags(x: u64, y: u64) -> (bool, bool, u64) {
    let (less, zero): (u8, u8);
    let low: u64;
    unsafe { asm!("cmp {x}, {y}\nsetb {l}\nsete {z}\nmov {o}, {y}\ncmovb {o}, {x}", x = in(reg) x, y = in(reg) y, l = out(reg_byte) less, z = out(reg_byte) zero, o = out(reg) low, options(pure, nomem, nostack)) };
    (less != 0, zero != 0, low)
}
fn vector(a: u128, c: u128) -> (u128, u32) {
    use std::arch::x86_64::*;
    unsafe {
        let (mut x, y): (__m128i, __m128i) = (std::mem::transmute(a), std::mem::transmute(c));
        let bits: u32;
        asm!("pcmpeqb {0}, {1}\npmovmskb {2:e}, {0}", inout(xmm_reg) x, in(xmm_reg) y, out(reg) bits);
        (std::mem::transmute(x), bits)
    }
}
fn all_lost(x: u64) -> u64 {
    let y;
    unsafe { asm!("mov rax, {0}\nbswap rax", in(reg) x, out("rax") y, clobber_abi("C")) };
    y
}
fn wide(a: u64, c: u64, d: u64) -> (u64, u64, u64, u64) {
    let (lo, hi, q, r): (u64, u64, u64, u64);
    unsafe {
        asm!("mul {0}", in(reg) c, inlateout("rax") a => lo, lateout("rdx") hi);
        asm!("div {0}", in(reg) d, inlateout("rax") lo => q, inlateout("rdx") hi % d => r);
    }
    (lo, hi, q, r)
}
/// Not known to our assembler: LLVM makes this one.
fn unknown(x: u64) -> u64 {
    let y;
    unsafe { asm!("cmp {0}, {0}\nlahf\nmov {1}, rax\nand {1}, 0x4000", in(reg) x, out(reg) y, out("rax") _) };
    y
}
/// Memory, labels and jumps, as crates for atomics have them.
fn pairs(p: &mut [u64; 4]) -> (u64, u64, u64, u64, u8) {
    #[repr(align(16))]
    struct A([u64; 2]);
    let mut a = A([p[0], p[1]]);
    let (lo, hi, sum, old): (u64, u64, u64, u64);
    let ok: u8;
    unsafe {
        asm!("mov {t}, rbx", "mov rax, qword ptr [rdi]", "mov rdx, qword ptr [rdi + 8]", "2:", "mov rbx, rax", "add rbx, rsi", "mov rcx, rdx", "adc rcx, r8",
            "lock cmpxchg16b xmmword ptr [rdi]", "jne 2b", "mov rbx, {t}", t = out(reg) _, out("rcx") _, out("rax") lo, out("rdx") hi, in("rdi") a.0.as_mut_ptr(), in("rsi") p[2], in("r8") p[3], options(nostack));
        asm!("xor {s:e}, {s:e}", "xor {i:e}, {i:e}", "3:", "add {s}, qword ptr [{p} + {i}*8]", "inc {i}", "cmp {i}, 4", "jb 3b", s = out(reg) sum, i = out(reg) _, p = in(reg) p.as_ptr());
        asm!("lock xadd qword ptr [{p}], {v}", "cmp {v}, 0", "je 2f", "mov dword ptr [{p} + 8], 77", "2:", "setne {o}", p = in(reg) p.as_mut_ptr(), v = inout(reg) 5u64 => old, o = out(reg_byte) ok);
    }
    p[2] = a.0[0]; p[3] = a.0[1];
    (lo, hi, sum, old, ok)
}
fn scalars(x: f32, y: f64) -> (f32, f64, i32) {
    let (mut x, mut y) = (x, y);
    let n;
    unsafe { asm!("sqrtss {0}, {0}", inout(xmm_reg) x); asm!("sqrtsd {0}, {0}", "addsd {0}, {0}", inout(xmm_reg) y); asm!("cvttsd2si {0:e}, {1}", out(reg) n, in(xmm_reg) y) };
    if is_x86_feature_detected!("fma") { unsafe { asm!("vfmadd213ss {0}, {1}, {2}", inout(xmm_reg) x, in(xmm_reg) x, in(xmm_reg) 0.5f32); asm!("vfmadd213sd {0}, {1}, {2}", inout(xmm_reg) y, in(xmm_reg) 3.0f64, in(xmm_reg) y) } }
    (x, y, n)
}
fn carries(a: [u64; 3], c: [u64; 3]) -> ([u64; 3], [u64; 3], u8, u8, u32) {
    use std::arch::x86_64::*;
    let (mut s, mut d, mut k, mut l) = ([0; 3], [0; 3], 0, 0);
    let mut low = 0;
    for i in 0..3 { k = _addcarry_u64(k, a[i], c[i], &mut s[i]); l = _subborrow_u64(l, a[i], c[i], &mut d[i]); }
    let m = _addcarry_u32(k, a[0] as u32, u32::MAX, &mut low);
    (s, d, k, l + 2 * m, low)
}
/// Only in the optimizer's way.
fn barriers(x: u64, f: f32) -> (u64, f32, u64, bool) {
    let (mut x, mut f, mut n, mut t) = (x, f, [x, 0], x > 3);
    unsafe {
        asm!("/* {0} */", inout(reg) x, options(pure, nomem, nostack, preserves_flags));
        asm!("/* {0} */", inout(xmm_reg) f);
        n[1] = x; asm!("# {0}", in(reg) &n, options(nostack, preserves_flags)); n[0] = 1;
        let mut b = t as u8; asm!("/*{0}*/", inout(reg_byte) b); t = b != 0;
    }
    (x, f, n[0] + n[1], t)
}
struct Loud(u32);
impl Drop for Loud {
    fn drop(&mut self) { println!("drop {}", self.0) }
}
fn main() {
    let mut u = Utsname([0; 390]);
    println!("{} {}", call(63, &mut u as *mut _ as u64, 0, 0), std::str::from_utf8(&u.0[..5]).unwrap());
    let text = b"written\n";
    println!("{}", call(1, 1, text.as_ptr() as u64, text.len() as u64));
    println!("{} {}", call(1, 99, text.as_ptr() as u64, 1), call(39, 0, 0, 0) as u32 == std::process::id());
    let p = six(9, [0, 8192, 3, 0x22, u64::MAX, 0]);
    let page = p as *mut u64;
    unsafe { *page.add(1023) = 5; println!("{} {}", p > 0, *page.add(1023) + *page) };
    println!("{:?}", kept(b(41)));
    println!("{:?}", many(b(0x9000_0001), b(0x0ff0), b(3), b(-81)));
    println!("{:?} {:?} {:?}", flags(b(1), b(2)), flags(b(2), b(2)), flags(b(u64::MAX), b(2)));
    println!("{:x?}", vector(b(0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10), b(0x0102_ff04_0506_ff08_090a_0b0c_0d0e_0f11)));
    println!("{:x} {:?}", all_lost(b(0x1122334455667788)), wide(b(u64::MAX - 5), b(77), b(1001)));
    let c = std::arch::x86_64::__cpuid_count(0, 0);
    println!("{:x} {:x} {:x}", c.ebx, c.ecx, c.edx);
    let v = std::panic::catch_unwind(|| { let _l = Loud(1); let n = call(39, 0, 0, 0); if n > 0 { panic!("after") } });
    println!("{}", v.is_err());
    unsafe { asm!("") ; asm!("nop", "/* {0} */", in(reg) &u, options(nostack)) }
    println!("{}", unknown(b(34)));
    println!("{:?} {:?}", barriers(b(4), b(1.5)), barriers(b(3), b(-0.0)));
    let mut p = b([u64::MAX - 1, 7, 3, 9]);
    println!("{:?} {p:?}", pairs(&mut p.clone()));
    println!("{:?}", pairs(&mut p)); println!("{p:?}"); p[0] = 0;
    println!("{:?}", pairs(&mut p)); println!("{p:?}");
    println!("{:?} {:?}", scalars(b(2.0), b(1234.5)), carries(b([u64::MAX, u64::MAX, 1]), b([1, 0, u64::MAX])));
    let t = std::thread::spawn(|| kept(7)).join().unwrap();
    println!("{t:?}");
    if b(true) { unsafe { asm!("syscall", in("rax") 231, in("rdi") 7, options(noreturn)) } }
}
