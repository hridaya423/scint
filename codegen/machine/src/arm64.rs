//! Writes AArch64 instructions (Apple silicon / Mach-O). Only the encodings used by the compiler and its tests live here.
//! Relocations carry the Mach-O fix-up kind; local branches are resolved by `resolve`.

/// General-purpose register number. Context decides whether 31 is SP or XZR.
pub type Reg = u8;
/// Floating-point/SIMD register number (S/D/Q share a number).
pub type Fp = u8;

pub const SP: u8 = 31;
pub const XZR: u8 = 31;
pub const X16: u8 = 16;
pub const X17: u8 = 17;

pub const X0: Reg = 0;
pub const X1: Reg = 1;
pub const X2: Reg = 2;
pub const X3: Reg = 3;
pub const X4: Reg = 4;
pub const X5: Reg = 5;
pub const X6: Reg = 6;
pub const X7: Reg = 7;
pub const X8: Reg = 8;
pub const X9: Reg = 9;
pub const X10: Reg = 10;
pub const X11: Reg = 11;
pub const X12: Reg = 12;
pub const X13: Reg = 13;
pub const X14: Reg = 14;
pub const X15: Reg = 15;
pub const X29: Reg = 29;
pub const X30: Reg = 30;

/// ARM64 condition codes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Cond {
    Eq = 0,
    Ne = 1,
    Hs = 2,
    Lo = 3,
    Mi = 4,
    Pl = 5,
    Vs = 6,
    Vc = 7,
    Hi = 8,
    Ls = 9,
    Ge = 10,
    Lt = 11,
    Gt = 12,
    Le = 13,
    Al = 14,
    Nv = 15,
}
impl Cond {
    pub const fn invert(self) -> Cond {
        unsafe { core::mem::transmute((self as u8) ^ 1) }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Size {
    B = 0,
    H = 1,
    W = 2,
    X = 3,
}

/// How a 32-bit field receives its value at link time. These are ARM64 Mach-O relocation types.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Fix {
    Branch26,
    Page21,
    PageOff12,
    GotPage21,
    GotPageOff12,
    TlvPage21,
    TlvPageOff12,
    Abs64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Reloc {
    pub at: u32,
    pub sym: u32,
    pub add: i32,
    pub fix: Fix,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Label(u32);

#[derive(Clone, Copy, Debug)]
enum Patch {
    B(Label),
    Cond(Label),
    Test(Label),
}

#[derive(Default, Clone, Debug)]
pub struct Asm {
    pub code: Vec<u8>,
    pub relocs: Vec<Reloc>,
    labels: Vec<Option<u32>>,
    patches: Vec<(u32, Patch)>,
}

impl Asm {
    pub fn clear(&mut self) {
        self.code.clear();
        self.relocs.clear();
        self.labels.clear();
        self.patches.clear();
    }
    pub fn len(&self) -> u32 {
        self.code.len() as u32
    }
    pub fn is_empty(&self) -> bool {
        self.code.is_empty()
    }
    pub fn word(&mut self, w: u32) {
        debug_assert!(self.code.len() % 4 == 0);
        self.code.extend_from_slice(&w.to_le_bytes());
    }
    pub fn label(&mut self) -> Label {
        let l = Label(self.labels.len() as u32);
        self.labels.push(None);
        l
    }
    pub fn place(&mut self, l: Label) {
        let at = self.len();
        self.labels[l.0 as usize] = Some(at);
    }
    pub fn here(&mut self) -> Label {
        let l = self.label();
        self.place(l);
        l
    }
    pub fn at(&self, l: Label) -> u32 {
        self.labels[l.0 as usize].expect("label not placed")
    }
    /// Patches every local branch. Call once the function's code is complete.
    pub fn resolve(&mut self) {
        assert!(self.try_resolve(), "local branch out of range");
    }
    pub(crate) fn try_resolve(&mut self) -> bool {
        for (at, p) in self.patches.drain(..) {
            let (l, bits, shift) = match p {
                Patch::B(l) => (l, 26, 0),
                Patch::Cond(l) => (l, 19, 5),
                Patch::Test(l) => (l, 14, 5),
            };
            let to = self.labels[l.0 as usize].expect("branch to an unplaced label");
            let delta = to as i64 - at as i64;
            debug_assert!(delta % 4 == 0);
            let imm = delta / 4;
            if !(-(1 << (bits - 1))..(1 << (bits - 1))).contains(&imm) {
                return false;
            }
            let dst = &mut self.code[at as usize..at as usize + 4];
            let word = u32::from_le_bytes((*dst).try_into().unwrap());
            let mask = ((1u32 << bits) - 1) << shift;
            dst.copy_from_slice(&((word & !mask) | (((imm as u32) << shift) & mask)).to_le_bytes());
        }
        true
    }
    pub fn forget_labels(&mut self) {
        self.labels.clear();
        self.patches.clear();
    }

    fn reloc(&mut self, at: u32, sym: u32, add: i32, fix: Fix) {
        self.relocs.push(Reloc { at, sym, add, fix });
    }

    /// Darwin compact unwind expects x19 at fp-8, x20 at fp-16, and so on.
    pub fn frame_pair(&mut self, index: u8, load: bool) {
        debug_assert!(index < 10 && index % 2 == 0);
        let imm7 = 128 - (2 + index as u32);
        let first = 19 + index as u32;
        self.word(0xa900_0000 | (load as u32) << 22 | imm7 << 15 | first << 10 | 29 << 5 | (first + 1));
    }

    // ---- Moves, constants and bitfields ----
    pub fn movz(&mut self, rd: u8, imm: u16, shift: u32, is64: bool) {
        debug_assert!(shift % 16 == 0 && shift < if is64 { 64 } else { 32 });
        self.word(if is64 { 0xD280_0000 } else { 0x5280_0000 } | ((shift / 16) << 21) | ((imm as u32) << 5) | rd as u32);
    }
    pub fn movk(&mut self, rd: u8, imm: u16, shift: u32, is64: bool) {
        debug_assert!(shift % 16 == 0 && shift < if is64 { 64 } else { 32 });
        self.word(if is64 { 0xF280_0000 } else { 0x7280_0000 } | ((shift / 16) << 21) | ((imm as u32) << 5) | rd as u32);
    }
    pub fn movn(&mut self, rd: u8, imm: u16, shift: u32, is64: bool) {
        self.word(if is64 { 0x9280_0000 } else { 0x1280_0000 } | ((shift / 16) << 21) | ((imm as u32) << 5) | rd as u32);
    }
    /// Materialises all bits of `v` in `rd`. With `is64 == false`, the upper 32 bits are cleared by the W write.
    pub fn mov_imm(&mut self, rd: u8, v: u64, is64: bool) {
        if v <= u16::MAX as u64 {
            self.movz(rd, v as u16, 0, is64);
            return;
        }
        // A write to Wd clears the high word, including for MOVN.
        let wide = is64 && v > u32::MAX as u64;
        let mask = if wide { u64::MAX } else { u32::MAX as u64 };
        let v = v & mask;
        if rd != SP && let Some(mask) = Self::bitmask(v, wide) {
            self.orr_mask(rd, XZR, mask, wide);
            return;
        }
        let chunks = if wide { 4 } else { 2 };
        let mut cost = 0;
        for k in 0..chunks {
            match (v >> (16 * k)) as u16 {
                0 => cost += 1,
                u16::MAX => cost -= 1,
                _ => {}
            }
        }
        let bits = if cost < 0 { !v & mask } else { v };
        let shift = if bits == 0 { 0 } else { bits.trailing_zeros() & !15 };
        if cost < 0 {
            self.movn(rd, (bits >> shift) as u16, shift, wide);
        } else {
            self.movz(rd, (bits >> shift) as u16, shift, wide);
        }
        for k in (shift / 16 + 1)..chunks {
            if (bits >> (16 * k)) as u16 != 0 {
                self.movk(rd, (v >> (16 * k)) as u16, 16 * k, wide);
            }
        }
    }
    pub fn mov(&mut self, rd: u8, rm: u8, is64: bool) {
        self.word(if is64 { 0xAA00_0000 } else { 0x2A00_0000 } | ((rm as u32) << 16) | (31 << 5) | rd as u32);
    }
    pub fn ubfm(&mut self, rd: u8, rn: u8, immr: u32, imms: u32, is64: bool) {
        self.word(
            if is64 { 0xD340_0000 } else { 0x5300_0000 }
                | ((immr & 63) << 16)
                | ((imms & 63) << 10)
                | ((rn as u32) << 5)
                | rd as u32,
        );
    }
    pub fn sbfm(&mut self, rd: u8, rn: u8, immr: u32, imms: u32, is64: bool) {
        self.word(
            if is64 { 0x9340_0000 } else { 0x1300_0000 }
                | ((immr & 63) << 16)
                | ((imms & 63) << 10)
                | ((rn as u32) << 5)
                | rd as u32,
        );
    }
    pub fn uxtb(&mut self, rd: u8, rn: u8) {
        self.ubfm(rd, rn, 0, 7, false);
    }
    pub fn uxth(&mut self, rd: u8, rn: u8) {
        self.ubfm(rd, rn, 0, 15, false);
    }
    pub fn sxtb(&mut self, rd: u8, rn: u8) {
        self.sbfm(rd, rn, 0, 7, false);
    }
    pub fn sxth(&mut self, rd: u8, rn: u8) {
        self.sbfm(rd, rn, 0, 15, false);
    }
    pub fn sxtw(&mut self, rd: u8, rn: u8) {
        self.sbfm(rd, rn, 0, 31, true);
    }
    pub fn lsl_imm(&mut self, rd: u8, rn: u8, shift: u32, is64: bool) {
        if shift == 0 {
            if rd != rn {
                self.mov(rd, rn, is64);
            }
            return;
        }
        let w = if is64 { 64 } else { 32 };
        debug_assert!(shift < w);
        self.ubfm(rd, rn, (w - shift) % w, w - 1 - shift, is64);
    }
    pub fn lsr_imm(&mut self, rd: u8, rn: u8, shift: u32, is64: bool) {
        let w = if is64 { 64 } else { 32 };
        debug_assert!(shift < w);
        self.ubfm(rd, rn, shift, w - 1, is64);
    }
    pub fn asr_imm(&mut self, rd: u8, rn: u8, shift: u32, is64: bool) {
        let w = if is64 { 64 } else { 32 };
        debug_assert!(shift < w);
        self.sbfm(rd, rn, shift, w - 1, is64);
    }

    // ---- Integer arithmetic and logic ----
    fn addsub_imm(&mut self, sub: bool, set: bool, rd: u8, rn: u8, imm: u32, is64: bool) {
        let (imm12, shift) = if imm < 4096 {
            (imm, 0u32)
        } else {
            debug_assert!(imm & 0xfff == 0 && imm >> 12 < 4096);
            (imm >> 12, 1u32)
        };
        let base = match (is64, sub) {
            (true, false) => 0x9100_0000,
            (true, true) => 0xD100_0000,
            (false, false) => 0x1100_0000,
            (false, true) => 0x5100_0000,
        } | if set { 0x2000_0000 } else { 0 };
        self.word(base | (shift << 22) | ((imm12 & 0xfff) << 10) | ((rn as u32) << 5) | rd as u32);
    }
    pub fn add_imm(&mut self, rd: u8, rn: u8, imm: u32, is64: bool) {
        self.addsub_imm(false, false, rd, rn, imm, is64);
    }
    pub fn sub_imm(&mut self, rd: u8, rn: u8, imm: u32, is64: bool) {
        self.addsub_imm(true, false, rd, rn, imm, is64);
    }
    pub fn adds_imm(&mut self, rd: u8, rn: u8, imm: u32, is64: bool) {
        self.addsub_imm(false, true, rd, rn, imm, is64);
    }
    pub fn subs_imm(&mut self, rd: u8, rn: u8, imm: u32, is64: bool) {
        self.addsub_imm(true, true, rd, rn, imm, is64);
    }
    /// ADD/SUB (shifted register), LSL #shift where shift is 0..63 (and 0..31 for 32-bit).
    fn addsub_reg(&mut self, sub: bool, set: bool, rd: u8, rn: u8, rm: u8, shift: u32, is64: bool) {
        debug_assert!(shift < if is64 { 64 } else { 32 });
        let base = match (is64, sub) {
            (true, false) => 0x8B00_0000,
            (true, true) => 0xCB00_0000,
            (false, false) => 0x0B00_0000,
            (false, true) => 0x4B00_0000,
        } | if set { 0x2000_0000 } else { 0 };
        self.word(base | ((rm as u32) << 16) | ((shift & 63) << 10) | ((rn as u32) << 5) | rd as u32);
    }
    pub fn add_reg(&mut self, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.addsub_reg(false, false, rd, rn, rm, 0, is64);
    }
    pub fn add_reg_lsl(&mut self, rd: u8, rn: u8, rm: u8, shift: u32, is64: bool) {
        self.addsub_reg(false, false, rd, rn, rm, shift, is64);
    }
    pub fn addsub_extended(&mut self, rd: u8, rn: u8, rm: u8, sub: bool, signed: bool, size: u32) {
        debug_assert!(rd < 31 && rn < 31); // Register 31 names SP here.
        debug_assert!(matches!(size, 1 | 2 | 4));
        let option = (signed as u32) << 2 | size.trailing_zeros();
        self.word(0x8b20_0000 | (sub as u32) << 30 | (rm as u32) << 16
            | option << 13 | (rn as u32) << 5 | rd as u32);
    }
    pub fn sub_reg(&mut self, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.addsub_reg(true, false, rd, rn, rm, 0, is64);
    }
    pub fn adds_reg(&mut self, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.addsub_reg(false, true, rd, rn, rm, 0, is64);
    }
    pub fn subs_reg(&mut self, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.addsub_reg(true, true, rd, rn, rm, 0, is64);
    }
    pub fn cmp_reg(&mut self, rn: u8, rm: u8, is64: bool) {
        self.subs_reg(31, rn, rm, is64);
    }
    pub fn cmn_reg(&mut self, rn: u8, rm: u8, is64: bool) {
        self.adds_reg(31, rn, rm, is64);
    }
    /// ADD/SUB with SP as an operand, using the extended-register form.
    fn addsub_ext_sp(&mut self, sub: bool, rd: u8, rn: u8, rm: u8) {
        let base = if sub { 0xCB20_0000 } else { 0x8B20_0000 };
        // option UXTX = 3, imm3 = 0
        self.word(base | ((rm as u32) << 16) | (3 << 13) | ((rn as u32) << 5) | rd as u32);
    }
    pub fn add_sp_reg(&mut self, rm: u8) {
        self.addsub_ext_sp(false, SP, SP, rm);
    }
    pub fn sub_sp_reg(&mut self, rm: u8) {
        self.addsub_ext_sp(true, SP, SP, rm);
    }
    /// ADD Xd, SP, Xm, UXTX.
    pub fn add_sp_base(&mut self, rd: u8, rm: u8) {
        self.addsub_ext_sp(false, rd, SP, rm);
    }
    /// N, immr and imms for a rotated run of ones repeated across the register.
    pub fn bitmask(value: u64, is64: bool) -> Option<u32> {
        let bits = if is64 { value } else { (value as u32 as u64) * 0x1_0000_0001 };
        let start = (bits & !bits.rotate_left(1)).trailing_zeros();
        if start == 64 {
            return None;
        }
        let run = bits.rotate_right(start);
        let ones = run.trailing_ones();
        let width = ones + run.rotate_right(ones).trailing_zeros();
        if !width.is_power_of_two() || bits.rotate_right(width) != bits {
            return None;
        }
        let immr = start.wrapping_neg() & (width - 1);
        let imms = ((2 * width).wrapping_neg() | (ones - 1)) & 63;
        Some(((width == 64) as u32) << 22 | immr << 16 | imms << 10)
    }

    fn logical_mask(&mut self, op: u32, rd: u8, rn: u8, mask: u32, is64: bool) {
        debug_assert_ne!(rd, SP);
        self.word((is64 as u32) << 31 | op | mask | (rn as u32) << 5 | rd as u32);
    }
    pub fn and_mask(&mut self, rd: u8, rn: u8, mask: u32, is64: bool) {
        self.logical_mask(0x1200_0000, rd, rn, mask, is64);
    }
    pub(crate) fn tst_mask(&mut self, rn: u8, mask: u32, is64: bool) {
        self.word((is64 as u32) << 31 | 0x7200_001f | mask | (rn as u32) << 5);
    }
    pub fn orr_mask(&mut self, rd: u8, rn: u8, mask: u32, is64: bool) {
        self.logical_mask(0x3200_0000, rd, rn, mask, is64);
    }
    pub fn eor_mask(&mut self, rd: u8, rn: u8, mask: u32, is64: bool) {
        self.logical_mask(0x5200_0000, rd, rn, mask, is64);
    }
    fn logical_reg(&mut self, op: u32, rd: u8, rn: u8, rm: u8, is64: bool, shift: u32, typ: u32) {
        debug_assert!(shift < if is64 { 64 } else { 32 });
        let base = op | if is64 { 0x8000_0000 } else { 0 };
        self.word(base | ((rm as u32) << 16) | ((typ & 3) << 22) | ((shift & 63) << 10) | ((rn as u32) << 5) | rd as u32);
    }
    pub fn and_reg(&mut self, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.logical_reg(0x0A00_0000, rd, rn, rm, is64, 0, 0);
    }
    pub fn orr_reg(&mut self, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.logical_reg(0x2A00_0000, rd, rn, rm, is64, 0, 0);
    }
    pub fn eor_reg(&mut self, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.logical_reg(0x4A00_0000, rd, rn, rm, is64, 0, 0);
    }
    pub fn ands_reg(&mut self, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.logical_reg(0x6A00_0000, rd, rn, rm, is64, 0, 0);
    }
    fn shift_var(&mut self, op: u32, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.word(op | if is64 { 0x8000_0000 } else { 0 } | ((rm as u32) << 16) | ((rn as u32) << 5) | rd as u32);
    }
    pub fn lslv(&mut self, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.shift_var(0x1AC0_2000, rd, rn, rm, is64);
    }
    pub fn lsrv(&mut self, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.shift_var(0x1AC0_2400, rd, rn, rm, is64);
    }
    pub fn asrv(&mut self, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.shift_var(0x1AC0_2800, rd, rn, rm, is64);
    }
    pub fn ror_imm(&mut self, rd: u8, rn: u8, shift: u32, is64: bool) {
        let base = if is64 { 0x93C0_0000 } else { 0x1380_0000 };
        self.word(base | (rn as u32) << 16 | shift << 10 | (rn as u32) << 5 | rd as u32);
    }
    pub fn rorv(&mut self, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.shift_var(0x1AC0_2C00, rd, rn, rm, is64);
    }
    pub fn madd(&mut self, rd: u8, rn: u8, rm: u8, ra: u8, is64: bool) {
        self.word(
            if is64 { 0x9B00_0000 } else { 0x1B00_0000 }
                | ((rm as u32) << 16)
                | ((ra as u32) << 10)
                | ((rn as u32) << 5)
                | rd as u32,
        );
    }
    pub fn msub(&mut self, rd: u8, rn: u8, rm: u8, ra: u8, is64: bool) {
        self.word(
            if is64 { 0x9B00_8000 } else { 0x1B00_8000 }
                | ((rm as u32) << 16)
                | ((ra as u32) << 10)
                | ((rn as u32) << 5)
                | rd as u32,
        );
    }
    pub fn mul(&mut self, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.madd(rd, rn, rm, 31, is64);
    }
    pub fn umulh(&mut self, rd: u8, rn: u8, rm: u8) {
        self.word(0x9BC0_7C00 | ((rm as u32) << 16) | ((rn as u32) << 5) | rd as u32);
    }
    pub fn smulh(&mut self, rd: u8, rn: u8, rm: u8) {
        self.word(0x9B40_7C00 | ((rm as u32) << 16) | ((rn as u32) << 5) | rd as u32);
    }
    pub fn udiv(&mut self, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.word(if is64 { 0x9AC0_0800 } else { 0x1AC0_0800 } | ((rm as u32) << 16) | ((rn as u32) << 5) | rd as u32);
    }
    pub fn sdiv(&mut self, rd: u8, rn: u8, rm: u8, is64: bool) {
        self.word(if is64 { 0x9AC0_0C00 } else { 0x1AC0_0C00 } | ((rm as u32) << 16) | ((rn as u32) << 5) | rd as u32);
    }
    pub fn clz(&mut self, rd: u8, rn: u8, is64: bool) {
        self.word(if is64 { 0xDAC0_1000 } else { 0x5AC0_1000 } | ((rn as u32) << 5) | rd as u32);
    }
    pub fn rbit(&mut self, rd: u8, rn: u8, is64: bool) {
        self.word(if is64 { 0xDAC0_0000 } else { 0x5AC0_0000 } | ((rn as u32) << 5) | rd as u32);
    }
    pub fn rev(&mut self, rd: u8, rn: u8, is64: bool) {
        self.word(if is64 { 0xDAC0_0C00 } else { 0x5AC0_0800 } | ((rn as u32) << 5) | rd as u32);
    }
    pub fn rev16(&mut self, rd: u8, rn: u8, is64: bool) {
        self.word(if is64 { 0xDAC0_0400 } else { 0x5AC0_0400 } | ((rn as u32) << 5) | rd as u32);
    }
    pub fn csel(&mut self, rd: u8, rn: u8, rm: u8, cond: Cond, is64: bool) {
        self.word(
            if is64 { 0x9A80_0000 } else { 0x1A80_0000 }
                | ((rm as u32) << 16)
                | ((cond as u32) << 12)
                | ((rn as u32) << 5)
                | rd as u32,
        );
    }
    pub fn cset(&mut self, rd: u8, cond: Cond, is64: bool) {
        self.word(
            if is64 { 0x9A80_0400 } else { 0x1A80_0400 }
                | (31 << 16)
                | ((cond.invert() as u32) << 12)
                | (31 << 5)
                | rd as u32,
        );
    }

    // ---- Loads and stores ----
    fn load_store_base(size: Size, load: bool, unscaled: bool) -> u32 {
        if unscaled {
            let b = 0x3800_0000 | ((size as u32) << 30);
            if load { b | 0x0040_0000 } else { b }
        } else {
            match (load, size) {
                (true, Size::B) => 0x3940_0000,
                (true, Size::H) => 0x7940_0000,
                (true, Size::W) => 0xB940_0000,
                (true, Size::X) => 0xF940_0000,
                (false, Size::B) => 0x3900_0000,
                (false, Size::H) => 0x7900_0000,
                (false, Size::W) => 0xB900_0000,
                (false, Size::X) => 0xF900_0000,
            }
        }
    }
    fn memop(&mut self, size: Size, load: bool, rt: u8, rn: u8, offset: i64) {
        let scale = 1i64 << (size as u32);
        if offset >= 0 && offset % scale == 0 && offset / scale < 4096 {
            let imm = (offset / scale) as u32;
            self.word(Self::load_store_base(size, load, false) | (imm << 10) | ((rn as u32) << 5) | rt as u32);
        } else if (-256..=255).contains(&offset) {
            let imm = (offset as i32 & 0x1ff) as u32;
            self.word(Self::load_store_base(size, load, true) | (imm << 12) | ((rn as u32) << 5) | rt as u32);
        } else {
            panic!("load/store offset {offset} does not fit; materialise the address first");
        }
    }
    /// LDR/STR with an X register index scaled by zero or log2(access size).
    pub fn indexed(&mut self, load: bool, rt: u8, rn: u8, rm: u8, shift: u16, size: Size) {
        debug_assert!(shift == 0 || shift == size as u16);
        self.word(Self::load_store_base(size, load, true)
            | 0x0020_6800 | ((rm as u32) << 16) | (u32::from(shift != 0) << 12)
            | ((rn as u32) << 5) | rt as u32);
    }
    pub fn load(&mut self, rt: u8, rn: u8, offset: i64, size: Size) {
        self.memop(size, true, rt, rn, offset);
    }
    pub fn store(&mut self, rt: u8, rn: u8, offset: i64, size: Size) {
        self.memop(size, false, rt, rn, offset);
    }
    fn fp_base(size: u8, load: bool) -> u32 {
        // size: 0=B, 1=H, 2=S, 3=D, 4=Q
        match (load, size) {
            (true, 0) => 0x3D40_0000,
            (false, 0) => 0x3D00_0000,
            (true, 1) => 0x7D40_0000,
            (false, 1) => 0x7D00_0000,
            (true, 2) => 0xBD40_0000,
            (false, 2) => 0xBD00_0000,
            (true, 3) => 0xFD40_0000,
            (false, 3) => 0xFD00_0000,
            (true, 4) => 0x3DC0_0000,
            (false, 4) => 0x3D80_0000,
            _ => unreachable!(),
        }
    }
    pub fn pair(&mut self, load: bool, rt: u8, rt2: u8, base: u8, words: i8, wide: bool) {
        debug_assert!((-64..64).contains(&words) && (!load || rt != rt2));
        self.word(0x2900_0000 | (wide as u32) << 31 | (load as u32) << 22
            | (words as u32 & 127) << 15 | (rt2 as u32) << 10 | (base as u32) << 5 | rt as u32);
    }

    pub fn pair_q(&mut self, load: bool, rt: u8, rt2: u8, base: u8, offset: u32) {
        debug_assert!(offset % 16 == 0 && offset < 64 * 16);
        let opcode = if load { 0xAD40_0000 } else { 0xAD00_0000 };
        self.word(opcode | ((offset / 16) << 15) | ((rt2 as u32) << 10)
            | ((base as u32) << 5) | rt as u32);
    }
    pub fn load_fp(&mut self, rt: u8, rn: u8, offset: i64, size: u8) {
        let scale = 1i64 << size;
        debug_assert!(offset >= 0 && offset % scale == 0 && offset / scale < 4096, "fp load offset");
        let imm = (offset / scale) as u32;
        self.word(Self::fp_base(size, true) | (imm << 10) | ((rn as u32) << 5) | rt as u32);
    }
    pub fn store_fp(&mut self, rt: u8, rn: u8, offset: i64, size: u8) {
        let scale = 1i64 << size;
        debug_assert!(offset >= 0 && offset % scale == 0 && offset / scale < 4096, "fp store offset");
        let imm = (offset / scale) as u32;
        self.word(Self::fp_base(size, false) | (imm << 10) | ((rn as u32) << 5) | rt as u32);
    }

    // ---- Atomics ----
    pub fn ldar(&mut self, rt: u8, rn: u8, size: Size) {
        self.word(0x08DF_FC00 | ((size as u32) << 30) | ((rn as u32) << 5) | rt as u32);
    }
    pub fn stlr(&mut self, rt: u8, rn: u8, size: Size) {
        self.word(0x089F_FC00 | ((size as u32) << 30) | ((rn as u32) << 5) | rt as u32);
    }
    /// LSE read-modify-write with acquire and release semantics. Writing
    /// the old value to XZR would turn off the acquire.
    pub fn lse(&mut self, op: u32, rs: u8, rt: u8, rn: u8, size: Size) {
        debug_assert!(op <= 8 && rt != XZR);
        self.word(0x38E0_0000 | ((size as u32) << 30) | ((rs as u32) << 16) | (op << 12) | ((rn as u32) << 5) | rt as u32);
    }
    pub fn casal(&mut self, expected: u8, desired: u8, rn: u8, size: Size) {
        self.word(0x08E0_FC00 | ((size as u32) << 30) | ((expected as u32) << 16) | ((rn as u32) << 5) | desired as u32);
    }
    pub fn mvn(&mut self, rd: u8, rm: u8, is64: bool) {
        self.word((if is64 { 0xAA20_03E0 } else { 0x2A20_03E0 }) | ((rm as u32) << 16) | rd as u32);
    }
    pub fn ldaxr(&mut self, rt: u8, rn: u8, size: Size) {
        self.word(0x085F_FC00 | ((size as u32) << 30) | ((rn as u32) << 5) | rt as u32);
    }
    /// Status (0 on success) goes to W `rs`.
    pub fn stlxr(&mut self, rs: u8, rt: u8, rn: u8, size: Size) {
        self.word(0x0800_FC00 | ((size as u32) << 30) | ((rs as u32) << 16) | ((rn as u32) << 5) | rt as u32);
    }
    pub fn clrex(&mut self) {
        self.word(0xD503_3F5F);
    }
    pub fn dmb_ish(&mut self) {
        self.word(0xD503_3BBF);
    }
    pub fn yield_insn(&mut self) {
        self.word(0xD503_203F);
    }

    // ---- Floating point ----
    fn f2(&mut self, base_s: u32, rd: u8, rn: u8, rm: u8, is_double: bool) {
        let base = base_s | if is_double { 0x0040_0000 } else { 0 };
        self.word(base | ((rm as u32) << 16) | ((rn as u32) << 5) | rd as u32);
    }
    pub fn fadd(&mut self, rd: u8, rn: u8, rm: u8, d: bool) {
        self.f2(0x1E20_2800, rd, rn, rm, d);
    }
    pub fn fsub(&mut self, rd: u8, rn: u8, rm: u8, d: bool) {
        self.f2(0x1E20_3800, rd, rn, rm, d);
    }
    pub fn fmul(&mut self, rd: u8, rn: u8, rm: u8, d: bool) {
        self.f2(0x1E20_0800, rd, rn, rm, d);
    }
    pub fn fdiv(&mut self, rd: u8, rn: u8, rm: u8, d: bool) {
        self.f2(0x1E20_1800, rd, rn, rm, d);
    }
    pub fn fmax(&mut self, rd: u8, rn: u8, rm: u8, d: bool) {
        self.f2(0x1E20_4800, rd, rn, rm, d);
    }
    pub fn fmin(&mut self, rd: u8, rn: u8, rm: u8, d: bool) {
        self.f2(0x1E20_5800, rd, rn, rm, d);
    }
    fn f1(&mut self, base_s: u32, rd: u8, rn: u8, d: bool) {
        let base = base_s | if d { 0x0040_0000 } else { 0 };
        self.word(base | ((rn as u32) << 5) | rd as u32);
    }
    pub fn fneg(&mut self, rd: u8, rn: u8, d: bool) {
        self.f1(0x1E21_4000, rd, rn, d);
    }
    pub fn fsqrt(&mut self, rd: u8, rn: u8, d: bool) {
        self.f1(0x1E21_C000, rd, rn, d);
    }
    pub fn fcmp(&mut self, rn: u8, rm: u8, d: bool) {
        let base = if d { 0x1E60_2000 } else { 0x1E20_2000 };
        self.word(base | ((rm as u32) << 16) | ((rn as u32) << 5));
    }
    pub fn fcvt_d_s(&mut self, dd: u8, sn: u8) {
        self.word(0x1E22_C000 | ((sn as u32) << 5) | dd as u32);
    }
    pub fn fcvt_s_d(&mut self, sd: u8, dn: u8) {
        self.word(0x1E62_4000 | ((dn as u32) << 5) | sd as u32);
    }
    pub fn mov_vector(&mut self, dst: u8, src: u8) {
        if dst != src {
            self.word(0x4ea01c00 | (src as u32) << 16 | (src as u32) << 5 | dst as u32);
        }
    }
    pub fn fmov_w_s(&mut self, wd: u8, sn: u8) {
        self.word(0x1E26_0000 | ((sn as u32) << 5) | wd as u32);
    }
    pub fn fmov_s_w(&mut self, sd: u8, wn: u8) {
        self.word(0x1E27_0000 | ((wn as u32) << 5) | sd as u32);
    }
    pub fn fmov_x_d(&mut self, xd: u8, dn: u8) {
        self.word(0x9E66_0000 | ((dn as u32) << 5) | xd as u32);
    }
    pub fn fmov_d_x(&mut self, dd: u8, xn: u8) {
        self.word(0x9E67_0000 | ((xn as u32) << 5) | dd as u32);
    }
    pub fn scvtf(&mut self, rd: u8, rn: u8, to_double: bool, src64: bool) {
        let base = 0x1E22_0000 | if to_double { 0x0040_0000 } else { 0 } | if src64 { 0x8000_0000 } else { 0 };
        self.word(base | ((rn as u32) << 5) | rd as u32);
    }
    pub fn ucvtf(&mut self, rd: u8, rn: u8, to_double: bool, src64: bool) {
        let base = 0x1E23_0000 | if to_double { 0x0040_0000 } else { 0 } | if src64 { 0x8000_0000 } else { 0 };
        self.word(base | ((rn as u32) << 5) | rd as u32);
    }
    pub fn fcvtzs(&mut self, rd: u8, rn: u8, from_double: bool, dst64: bool) {
        let base = 0x1E38_0000 | if from_double { 0x0040_0000 } else { 0 } | if dst64 { 0x8000_0000 } else { 0 };
        self.word(base | ((rn as u32) << 5) | rd as u32);
    }
    pub fn fcvtzu(&mut self, rd: u8, rn: u8, from_double: bool, dst64: bool) {
        let base = 0x1E39_0000 | if from_double { 0x0040_0000 } else { 0 } | if dst64 { 0x8000_0000 } else { 0 };
        self.word(base | ((rn as u32) << 5) | rd as u32);
    }

    // ---- Branches, symbols and addresses ----
    pub fn b(&mut self, l: Label) {
        let at = self.len();
        self.word(0x1400_0000);
        self.patches.push((at, Patch::B(l)));
    }
    pub fn b_cond(&mut self, c: Cond, l: Label) {
        let at = self.len();
        self.word(0x5400_0000 | c as u32);
        self.patches.push((at, Patch::Cond(l)));
    }
    pub fn cbz(&mut self, rt: u8, l: Label, is64: bool) {
        let at = self.len();
        self.word(if is64 { 0xB400_0000 } else { 0x3400_0000 } | rt as u32);
        self.patches.push((at, Patch::Cond(l)));
    }
    pub fn cbnz(&mut self, rt: u8, l: Label, is64: bool) {
        let at = self.len();
        self.word(if is64 { 0xB500_0000 } else { 0x3500_0000 } | rt as u32);
        self.patches.push((at, Patch::Cond(l)));
    }
    pub(crate) fn test_bit(&mut self, rt: u8, bit: u32, nonzero: bool, label: Label) {
        debug_assert!(bit < 64);
        let at = self.len();
        self.word(0x3600_0000 | (bit >> 5) << 31 | (nonzero as u32) << 24
            | (bit & 31) << 19 | rt as u32);
        self.patches.push((at, Patch::Test(label)));
    }
    pub fn br(&mut self, rn: u8) {
        self.word(0xD61F_0000 | ((rn as u32) << 5));
    }
    pub fn blr(&mut self, rn: u8) {
        self.word(0xD63F_0000 | ((rn as u32) << 5));
    }
    pub fn bl_symbol(&mut self, sym: u32) {
        let at = self.len();
        self.word(0x9400_0000);
        self.reloc(at, sym, 0, Fix::Branch26);
    }
    pub fn b_symbol(&mut self, sym: u32) {
        let at = self.len();
        self.word(0x1400_0000);
        self.reloc(at, sym, 0, Fix::Branch26);
    }
    pub fn adrp(&mut self, rd: u8, sym: u32, fix: Fix) {
        let at = self.len();
        debug_assert!(matches!(fix, Fix::Page21 | Fix::GotPage21 | Fix::TlvPage21));
        self.word(0x9000_0000 | rd as u32);
        self.reloc(at, sym, 0, fix);
    }
    pub fn add_pageoff(&mut self, rd: u8, rn: u8, sym: u32) {
        let at = self.len();
        self.word(0x9100_0000 | ((rn as u32) << 5) | rd as u32);
        self.reloc(at, sym, 0, Fix::PageOff12);
    }
    pub fn ldr_pageoff(&mut self, rt: u8, rn: u8, sym: u32, fix: Fix) {
        let at = self.len();
        debug_assert!(matches!(fix, Fix::GotPageOff12 | Fix::TlvPageOff12));
        self.word(0xF940_0000 | ((rn as u32) << 5) | rt as u32);
        self.reloc(at, sym, 0, fix);
    }
    pub fn ret(&mut self) {
        self.word(0xD65F_03C0);
    }
    pub fn brk(&mut self) {
        self.word(0xD420_0000);
    }
    pub fn nop(&mut self) {
        self.word(0xD503_201F);
    }
}
