use std::arch::asm;

#[inline(never)]
fn read<T>(_: T) -> u64 {
    let x;
    unsafe {
        asm!(
            "lea {x}, [rip + 2f]",
            "movzx {x:e}, byte ptr [{x}]",
            "jmp 3f",
            "2: .incbin \"Data #1.Bin\", 1, 256",
            "3:",
            x = out(reg) x,
        );
    }
    x
}

mod other {
    #[inline(never)]
    pub fn add(mut value: u32) -> u32 {
        unsafe {
            core::arch::asm!(
                ".pushsection .rodata",
                "2: .incbin \"Data #1.Bin\", 0, 4",
                ".popsection",
                "addl 2b(%rip), {value:e}",
                value = inout(reg) value,
                options(att_syntax),
            );
        }
        value
    }
}

pub fn main() {
    assert_eq!(read(1_u64), 66);
    assert_eq!(read(2_u16), 66);
    assert_eq!(other::add(7), 0x4248);
}
