use core::arch::{asm, x86_64::__cpuid};

fn main() {
    unsafe {
        let (a, b, c, d): (u32, u64, u32, u32);
        asm!(
            "xor %eax, %eax",
            "mov %rbx, {tmp:r}",
            "cpuid",
            "xchgq %rbx, {tmp:r}",
            tmp = lateout(reg) b,
            lateout("eax") a,
            lateout("ecx") c,
            lateout("edx") d,
            options(nostack, att_syntax),
        );
        let expected = __cpuid(0);
        assert_eq!((a, b, c, d), (expected.eax, expected.ebx as u64, expected.ecx, expected.edx));
        let mut value = 24_u32;
        asm!("subl {rhs:e}, {lhs:e}", lhs = inout(reg) value, rhs = in(reg) 7_u32, options(att_syntax));
        assert_eq!(value, 17);
        let mut counter = 13_u64;
        let mut amount = 9_u64;
        asm!(
            "lock xadd {amount}, ({counter})",
            amount = inout(reg) amount,
            counter = in(reg) &mut counter,
            options(att_syntax),
        );
        assert_eq!((amount, counter), (13, 22));
    }
}
