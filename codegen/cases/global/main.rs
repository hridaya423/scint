use core::arch::{global_asm, naked_asm};
static BIAS: i32 = 17;

#[inline(never)]
extern "C" fn twice(n: i32) -> i32 { n.wrapping_mul(2) }

global_asm!(
    ".pushsection .text.scint_case,\"ax\",@progbits",
    ".globl from_asm",
    ".type from_asm,@function",
    "from_asm:",
    ".cfi_startproc",
    "add edi, dword ptr [rip + {bias}] // 17",
    "add edi, {delta}",
    "jmp {double}",
    ".cfi_endproc",
    ".size from_asm, . - from_asm",
    ".popsection",
    ".pushsection .rodata.case,\"a\",@progbits",
    ".globl label",
    "label: .ascii \"a//b\"",
    ".popsection",
    bias = sym BIAS,
    delta = const -7i8,
    double = sym twice,
);
global_asm!(
    ".text",
    ".globl negate",
    "negate:",
    "movl %edi, %eax",
    "negl %eax",
    "ret",
    options(att_syntax)
);
#[unsafe(naked)]
extern "C" fn plus(n: i32) -> i32 {
    naked_asm!("lea eax, [rdi + {k}]", "ret", k = const 42);
}
unsafe extern "C" {
    fn from_asm(n: i32) -> i32;
    fn negate(n: i32) -> i32;
    static label: [u8; 4];
}
fn main() {
    assert_eq!(unsafe { label }, *b"a//b");
    for i in -200..=200 {
        assert_eq!(unsafe { from_asm(i) }, (i + 10) * 2);
        assert_eq!(unsafe { negate(i) }, -i);
        assert_eq!(plus(i), i + 42);
    }
    println!("global and naked assembly matched");
}
