//! Writes x86-64 instructions. Knows encodings and nothing about values, registers' owners or blocks' order.
//! Every operation is a constant from one of the tables below; a table entry names the opcode, and the method called
//! names the shape of the operands.

/// rax 0, rcx, rdx, rbx, rsp, rbp, rsi, rdi, r8 to r15.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[repr(transparent)]
pub struct Reg(pub u8);
/// xmm0 to xmm15.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[repr(transparent)]
pub struct Xmm(pub u8);

pub const RAX: Reg = Reg(0);
pub const RCX: Reg = Reg(1);
pub const RDX: Reg = Reg(2);
pub const RBX: Reg = Reg(3);
pub const RSP: Reg = Reg(4);
pub const RBP: Reg = Reg(5);
pub const RSI: Reg = Reg(6);
pub const RDI: Reg = Reg(7);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[repr(u8)]
pub enum Size {
    B,
    W,
    D,
    Q,
}
use Size::*;

/// The number that the processor uses; its lowest bit negates.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Cond {
    O,
    No,
    B,
    Ae,
    E,
    Ne,
    Be,
    A,
    S,
    Ns,
    P,
    Np,
    L,
    Ge,
    Le,
    G,
}
impl Cond {
    pub const ALL: [Cond; 16] =
        [Cond::O, Cond::No, Cond::B, Cond::Ae, Cond::E, Cond::Ne, Cond::Be, Cond::A, Cond::S, Cond::Ns, Cond::P, Cond::Np, Cond::L, Cond::Ge, Cond::Le, Cond::G];
    pub const fn not(self) -> Cond {
        Self::ALL[self as usize ^ 1]
    }
}

/// How a 32-bit field gets its value at link time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Fix {
    /// Distance to the symbol.
    Rel,
    /// Distance to a function, directly or through the PLT.
    Call,
    /// Distance to the symbol's entry in the global offset table, for an instruction that the linker may turn into `lea`.
    Got,
    /// Offset of a thread-local variable from fs, known when linking a program.
    TpOff,
    /// Distance to the table entry that holds that offset.
    GotTpOff,
    /// Distance to the pair that `__tls_get_addr` takes.
    TlsGd,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Reloc {
    pub at: u32,
    pub sym: u32,
    pub add: i32,
    pub fix: Fix,
}

/// A place in memory. 12 bytes, passed by value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Mem {
    /// A register, or `SYM`.
    pub(crate) base: u8,
    /// A register, or `NO_INDEX`.
    pub(crate) index: u8,
    /// The logarithm.
    pub(crate) scale: u8,
    /// `FS`, or a `Fix`.
    pub(crate) flags: u8,
    /// Added to the address.
    pub disp: i32,
    pub(crate) sym: u32,
}
const NO_BASE: u8 = 0x10;
const SYM: u8 = 0x11;
/// rsp cannot be an index; its number stands for none.
const NO_INDEX: u8 = 4;
const FS: u8 = 0x80;
impl Mem {
    pub const fn at(base: Reg, disp: i32) -> Mem {
        Mem { base: base.0, index: NO_INDEX, scale: 0, flags: 0, disp, sym: 0 }
    }
    /// base + index * (1 << scale) + disp
    pub const fn indexed(base: Reg, index: Reg, scale: u8, disp: i32) -> Mem {
        assert!(index.0 != 4 && scale < 4);
        Mem { base: base.0, index: index.0, scale, flags: 0, disp, sym: 0 }
    }
    /// This one and index * (1 << scale).
    pub(crate) const fn plus(self, index: Reg, scale: u8) -> Mem {
        assert!(index.0 != 4 && scale < 4);
        Mem { index: index.0, scale, ..self }
    }
    /// index * (1 << scale) + disp
    pub const fn scaled(index: Reg, scale: u8, disp: i32) -> Mem {
        assert!(index.0 != 4 && scale < 4);
        if scale == 0 {
            return Mem::at(index, disp);
        }
        Mem { base: NO_BASE, index: index.0, scale, flags: 0, disp, sym: 0 }
    }
    pub const fn sym(sym: u32, fix: Fix, disp: i32) -> Mem {
        Mem { base: SYM, index: NO_INDEX, scale: 0, flags: fix as u8, disp, sym }
    }
    /// `disp` bytes into an object of the frame, whose place `Asm::settle` says. Not 0.
    pub(crate) const fn framed(self, object: u32) -> Mem {
        Mem { base: RSP.0, sym: object, ..self }
    }
    /// fs:[disp]
    pub const fn thread(disp: i32) -> Mem {
        Mem { base: NO_BASE, index: NO_INDEX, scale: 0, flags: FS, disp, sym: 0 }
    }
}

/// Bits 0..8 opcode, 8..10 map (none, 0F, 0F38, 0F3A), 10..12 prefix (none, 66, F3, F2), 12..15 the digit that takes the
/// place of a register, 15 a 64-bit operation, 16 `lock`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
struct Code(u32);
const P0F: u32 = 1 << 8;
const P38: u32 = 2 << 8;
const P3A: u32 = 3 << 8;
const P66: u32 = 1 << 10;
const PF3: u32 = 2 << 10;
const PF2: u32 = 3 << 10;
const WIDE: u32 = 1 << 15;
const LOCK: u32 = 1 << 16;
impl Code {
    /// Of the opcodes behind 0f that this file writes: those on xmm registers.
    const fn is_vector(self) -> bool {
        match self.0 >> 8 & 3 {
            0 => false,
            1 => matches!(self.0 as u8, 0x10..=0x17 | 0x28..=0x2f | 0x50..=0x7f | 0xc2 | 0xc4..=0xc6 | 0xd0..=0xfe),
            _ => true,
        }
    }
    /// With VEX the first operand has a place of its own.
    const fn has_first(self) -> bool {
        let packed = self.0 >> 10 & 3 < 2;
        match (self.0 >> 8 & 3, self.0 as u8) {
            (1, 0x10 | 0x11 | 0x28 | 0x29 | 0x2b..=0x2f | 0x50 | 0x5b | 0x6e..=0x70 | 0x7e | 0x7f | 0xd6 | 0xd7 | 0xe6 | 0xe7 | 0xf0) => false,
            (1, 0x51..=0x53 | 0x5a) => !packed,
            (2, 0x17..=0x25 | 0x30..=0x35 | 0x58..=0x5a | 0x78 | 0x79 | 0xdb) => false,
            (3, 0x00 | 0x01 | 0x08 | 0x09 | 0x19 | 0x39 | 0xdf) => false,
            _ => true,
        }
    }
}
const fn digit(n: u8) -> u32 {
    (n as u32) << 12
}

macro_rules! table {
    ($(#[$m:meta])* $t:ident($r:ty) { $($v:ident = $s:literal $e:expr),* $(,)? }) => {
        $(#[$m])* #[derive(Clone, Copy, PartialEq, Eq, Debug)] #[repr(transparent)] pub struct $t($r);
        #[allow(non_upper_case_globals)]
        impl $t {
            $(pub const $v: $t = $t($e);)*
            pub const ALL: &'static [($t, &'static str)] = &[$(($t::$v, $s)),*];
        }
    };
}

table! {
    /// Two operands, the first is also the result (not for cmp).
    Alu(u8) { Add = "add" 0, Or = "or" 1, Adc = "adc" 2, Sbb = "sbb" 3, And = "and" 4, Sub = "sub" 5, Xor = "xor" 6, Cmp = "cmp" 7 }
}
table! {
    /// By a constant or by cl.
    Shift(u8) { Rol = "rol" 0, Ror = "ror" 1, Shl = "shl" 4, Shr = "shr" 5, Sar = "sar" 7 }
}
table! {
    /// Mul to IDiv use rax and rdx.
    Unary(u8) { Not = "not" 2, Neg = "neg" 3, Mul = "mul" 4, IMul = "imul" 5, Div = "div" 6, IDiv = "idiv" 7 }
}
table! {
    /// Register from register or memory, 16 to 64 bits. popcnt, lzcnt and tzcnt are not in the first x86-64 processors:
    /// lzcnt and tzcnt run there as bsr and bsf, with other results.
    Get(u32) { IMul = "imul" P0F | 0xaf, Bsf = "bsf" P0F | 0xbc, Bsr = "bsr" P0F | 0xbd, Popcnt = "popcnt" PF3 | P0F | 0xb8, Lzcnt = "lzcnt" PF3 | P0F | 0xbd, Tzcnt = "tzcnt" PF3 | P0F | 0xbc }
}
table! {
    /// A bit of a register, by number, into the carry flag; all but the first also change it.
    Bit(u8) { Bt = "bt" 4, Bts = "bts" 5, Btr = "btr" 6, Btc = "btc" 7 }
}
table! {
    /// Memory and register, in one step for all processors.
    Swap(u32) { Xchg = "xchg" 0x86, CmpXchg = "lock cmpxchg" LOCK | P0F | 0xb0, XAdd = "lock xadd" LOCK | P0F | 0xc0 }
}
/// Bytes that a vector operation reads from memory.
const M4: u32 = 1 << 20;
const M8: u32 = 2 << 20;
table! {
    /// xmm from xmm or memory. Memory of 16 bytes must be aligned, except for the `movu` ones.
    Vec2(u32) {
        AddSs = "addss" PF3 | P0F | M4 | 0x58, AddSd = "addsd" PF2 | P0F | M8 | 0x58, AddPs = "addps" P0F | 0x58, AddPd = "addpd" P66 | P0F | 0x58,
        MulSs = "mulss" PF3 | P0F | M4 | 0x59, MulSd = "mulsd" PF2 | P0F | M8 | 0x59, MulPs = "mulps" P0F | 0x59, MulPd = "mulpd" P66 | P0F | 0x59,
        SubSs = "subss" PF3 | P0F | M4 | 0x5c, SubSd = "subsd" PF2 | P0F | M8 | 0x5c, SubPs = "subps" P0F | 0x5c, SubPd = "subpd" P66 | P0F | 0x5c,
        MinSs = "minss" PF3 | P0F | M4 | 0x5d, MinSd = "minsd" PF2 | P0F | M8 | 0x5d, MinPs = "minps" P0F | 0x5d, MinPd = "minpd" P66 | P0F | 0x5d,
        DivSs = "divss" PF3 | P0F | M4 | 0x5e, DivSd = "divsd" PF2 | P0F | M8 | 0x5e, DivPs = "divps" P0F | 0x5e, DivPd = "divpd" P66 | P0F | 0x5e,
        MaxSs = "maxss" PF3 | P0F | M4 | 0x5f, MaxSd = "maxsd" PF2 | P0F | M8 | 0x5f, MaxPs = "maxps" P0F | 0x5f, MaxPd = "maxpd" P66 | P0F | 0x5f,
        SqrtSs = "sqrtss" PF3 | P0F | M4 | 0x51, SqrtSd = "sqrtsd" PF2 | P0F | M8 | 0x51, SqrtPs = "sqrtps" P0F | 0x51, SqrtPd = "sqrtpd" P66 | P0F | 0x51,
        UComiSs = "ucomiss" P0F | M4 | 0x2e, UComiSd = "ucomisd" P66 | P0F | M8 | 0x2e,
        CvtSs2Sd = "cvtss2sd" PF3 | P0F | M4 | 0x5a, CvtSd2Ss = "cvtsd2ss" PF2 | P0F | M8 | 0x5a,
        CvtDq2Ps = "cvtdq2ps" P0F | 0x5b, CvttPs2Dq = "cvttps2dq" PF3 | P0F | 0x5b, CvtDq2Pd = "cvtdq2pd" PF3 | P0F | M8 | 0xe6, CvttPd2Dq = "cvttpd2dq" P66 | P0F | 0xe6,
        AndPs = "andps" P0F | 0x54, AndnPs = "andnps" P0F | 0x55, OrPs = "orps" P0F | 0x56, XorPs = "xorps" P0F | 0x57,
        UnpckLPs = "unpcklps" P0F | 0x14, UnpckLPd = "unpcklpd" P66 | P0F | 0x14, UnpckHPd = "unpckhpd" P66 | P0F | 0x15,
        MovAps = "movaps" P0F | 0x28, MovUps = "movups" P0F | 0x10, MovDqa = "movdqa" P66 | P0F | 0x6f, MovDqu = "movdqu" PF3 | P0F | 0x6f, MovQ = "movq" PF3 | P0F | M8 | 0x7e,
        PAddB = "paddb" P66 | P0F | 0xfc, PAddW = "paddw" P66 | P0F | 0xfd, PAddD = "paddd" P66 | P0F | 0xfe, PAddQ = "paddq" P66 | P0F | 0xd4,
        PSubB = "psubb" P66 | P0F | 0xf8, PSubW = "psubw" P66 | P0F | 0xf9, PSubD = "psubd" P66 | P0F | 0xfa, PSubQ = "psubq" P66 | P0F | 0xfb,
        PMulLw = "pmullw" P66 | P0F | 0xd5, PMulUdq = "pmuludq" P66 | P0F | 0xf4, PSadBw = "psadbw" P66 | P0F | 0xf6,
        PAnd = "pand" P66 | P0F | 0xdb, PAndn = "pandn" P66 | P0F | 0xdf, POr = "por" P66 | P0F | 0xeb, PXor = "pxor" P66 | P0F | 0xef,
        PCmpEqB = "pcmpeqb" P66 | P0F | 0x74, PCmpEqW = "pcmpeqw" P66 | P0F | 0x75, PCmpEqD = "pcmpeqd" P66 | P0F | 0x76,
        PCmpGtB = "pcmpgtb" P66 | P0F | 0x64, PCmpGtW = "pcmpgtw" P66 | P0F | 0x65, PCmpGtD = "pcmpgtd" P66 | P0F | 0x66,
        PMinUb = "pminub" P66 | P0F | 0xda, PMaxUb = "pmaxub" P66 | P0F | 0xde, PMinSw = "pminsw" P66 | P0F | 0xea, PMaxSw = "pmaxsw" P66 | P0F | 0xee,
        PUnpckLBw = "punpcklbw" P66 | P0F | 0x60, PUnpckLWd = "punpcklwd" P66 | P0F | 0x61, PUnpckLDq = "punpckldq" P66 | P0F | 0x62, PUnpckLQdq = "punpcklqdq" P66 | P0F | 0x6c,
        PUnpckHBw = "punpckhbw" P66 | P0F | 0x68, PUnpckHWd = "punpckhwd" P66 | P0F | 0x69, PUnpckHDq = "punpckhdq" P66 | P0F | 0x6a, PUnpckHQdq = "punpckhqdq" P66 | P0F | 0x6d,
        PCmpEqQ = "pcmpeqq" P66 | P38 | 0x29, PCmpGtQ = "pcmpgtq" P66 | P38 | 0x37,
        PackUsWb = "packuswb" P66 | P0F | 0x67, PackSsDw = "packssdw" P66 | P0F | 0x6b, PackSsWb = "packsswb" P66 | P0F | 0x63,
        PSllW = "psllw" P66 | P0F | 0xf1, PSllD = "pslld" P66 | P0F | 0xf2, PSllQ = "psllq" P66 | P0F | 0xf3,
        PSrlW = "psrlw" P66 | P0F | 0xd1, PSrlD = "psrld" P66 | P0F | 0xd2, PSrlQ = "psrlq" P66 | P0F | 0xd3, PSraW = "psraw" P66 | P0F | 0xe1, PSraD = "psrad" P66 | P0F | 0xe2,
    }
}
impl Vec2 {
    /// How many bytes it reads if its source is memory.
    pub const fn reads(self) -> u32 {
        [16, 4, 8][(self.0 >> 20) as usize]
    }
}
table! {
    /// xmm from xmm or memory, and a constant.
    Vec3(u32) { PShufD = "pshufd" P66 | P0F | 0x70, PShufLw = "pshuflw" PF2 | P0F | 0x70, PShufHw = "pshufhw" PF3 | P0F | 0x70, ShufPs = "shufps" P0F | 0xc6, ShufPd = "shufpd" P66 | P0F | 0xc6 }
}
table! {
    /// Only with VEX: the lowest lane into every lane; `Sd` only from memory.
    Broadcast(u32) { B = "vpbroadcastb" P66 | P38 | 0x78, W = "vpbroadcastw" P66 | P38 | 0x79, D = "vpbroadcastd" P66 | P38 | 0x58, Q = "vpbroadcastq" P66 | P38 | 0x59, Sd = "vbroadcastsd" P66 | P38 | 0x19 }
}
table! {
    /// Shifts each lane of a register, or all 16 bytes for the last two, by a constant.
    VecShift(u32) {
        PSrlW = "psrlw" digit(2) | 0x71, PSraW = "psraw" digit(4) | 0x71, PSllW = "psllw" digit(6) | 0x71, PSrlD = "psrld" digit(2) | 0x72, PSraD = "psrad" digit(4) | 0x72, PSllD = "pslld" digit(6) | 0x72,
        PSrlQ = "psrlq" digit(2) | 0x73, PSllQ = "psllq" digit(6) | 0x73, PSrlDq = "psrldq" digit(3) | 0x73, PSllDq = "pslldq" digit(7) | 0x73,
    }
}
table! {
    /// Memory from xmm.
    VecStore(u32) { MovSs = "movss" PF3 | P0F | M4 | 0x11, MovSd = "movsd" PF2 | P0F | M8 | 0x11, MovAps = "movaps" P0F | 0x29, MovUps = "movups" P0F | 0x11, MovDqa = "movdqa" P66 | P0F | 0x7f, MovDqu = "movdqu" PF3 | P0F | 0x7f }
}
impl VecStore {
    pub const fn writes(self) -> u32 {
        Vec2(self.0).reads()
    }
}
table! {
    /// xmm from memory; the rest of the register becomes zero.
    VecLoad(u32) { MovSs = "movss" PF3 | P0F | M4 | 0x10, MovSd = "movsd" PF2 | P0F | M8 | 0x10 }
}
impl VecLoad {
    pub const fn reads(self) -> u32 {
        Vec2(self.0).reads()
    }
}
table! {
    /// Float from a 32 or 64-bit integer. Keeps the upper part of the register, so clear that first.
    FromInt(u32) { CvtSi2Ss = "cvtsi2ss" PF3 | P0F | 0x2a, CvtSi2Sd = "cvtsi2sd" PF2 | P0F | 0x2a, MovD = "mov" P66 | P0F | 0x6e }
}
table! {
    /// 32 or 64-bit integer from the lowest float; out of range gives the smallest integer.
    ToInt(u32) { CvttSs2Si = "cvttss2si" PF3 | P0F | 0x2c, CvttSd2Si = "cvttsd2si" PF2 | P0F | 0x2c }
}
table! {
    /// One bit per lane.
    Mask(u32) { PMovMskB = "pmovmskb" P66 | P0F | 0xd7, MovMskPs = "movmskps" P0F | 0x50, MovMskPd = "movmskpd" P66 | P0F | 0x50 }
}
table! {
    /// No operands. The `rep` ones take their count from rcx, rdi is the target and rsi the source.
    Plain(u64) {
        Cwd = "cwd" 0x9966, Cdq = "cdq" 0x99, Cqo = "cqo" 0x9948, Ret = "ret" 0xc3, Ud2 = "ud2" 0x0b0f, Int3 = "int3" 0xcc, Leave = "leave" 0xc9, ZeroUpper = "vzeroupper" 0x77f8c5,
        MFence = "mfence" 0xf0ae0f, Pause = "pause" 0x90f3, EndBr64 = "endbr64" 0xfa1e0ff3,
        RepMovsB = "rep movsb" 0xa4f3, RepMovsQ = "rep movsq" 0xa548f3, RepStosB = "rep stosb" 0xaaf3, RepStosQ = "rep stosq" 0xab48f3,
    }
}

/// A place in the code that jumps name before or after it is known.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Label(pub u32);

#[derive(Clone, Copy, Debug)]
struct Jump {
    /// Of the first byte.
    at: u32,
    to: Label,
    /// Bytes of the long form: 5, or 6 with a condition.
    long: u8,
    /// Bytes saved up to and with this one.
    gone: u32,
}

/// Set in `Jump::long` once the two-byte form is chosen.
const SHORT: u8 = 0x80;
/// Set in `Jump::long` when the target is the next instruction, so that the jump is left out.
const GONE: u8 = 0x40;
const LONG: u8 = 0x3f;
/// The target of an entry in the list of jumps that is no jump: `long` bytes at `at` that nobody needs.
const ROOM: Label = Label(UNSET);
/// The same, but at the end so many of the bytes stay that the next place is a multiple of 16.
const FILL: Label = Label(UNSET - 1);
fn saves(j: &Jump) -> u32 {
    match j.long & !LONG {
        0 => 0,
        SHORT => (j.long & LONG) as u32 - 2,
        _ => (j.long & LONG) as u32,
    }
}

/// The code of many functions, one after the other. `clear` keeps the memory.
#[derive(Default, Debug)]
pub struct Asm {
    pub code: Vec<u8>,
    pub relocs: Vec<Reloc>,
    jumps: Vec<Jump>,
    labels: Vec<u32>,
    /// Labels at the end of the code so far, and where that was.
    here: Vec<Label>,
    here_at: u32,
    /// Labels that stand on a jump, and its target.
    through: Vec<(Label, Label)>,
    /// Distances from rsp that wait for `settle`: where, and in which object of the frame.
    pub(crate) waits: Vec<(u32, u32)>,
    /// Where the last instruction stands of those that are known to set all flags.
    flags_at: u32,
    /// Up to here nothing touched the flags since `hold_flags`; only the plain moves below move it on.
    kept: u32,
    /// A `set` whose register nobody has touched since: its place and that register.
    idle: (u32, u8),
    /// Where each instruction of the function begins, with `STOP`, `FLOW` and `KEPT`, for `merge_tails`. Only with `track`.
    starts: Vec<u32>,
    pub(crate) track: bool,
    /// Vector instructions are encoded with VEX. Then the next one, and no other, has 32 bytes if `long`, and `first` as its first
    /// operand (a shift by a constant: as its result) in place of the register that also gets the result.
    pub vex: bool,
    pub long: bool,
    pub first: Option<Xmm>,
}

/// Bits in `Asm::starts`. No equal tail goes past this instruction: it jumps, calls, has a relocation or is gone.
const STOP: u32 = 1 << 31;
/// Nothing runs from this instruction into the next one.
const FLOW: u32 = 1 << 30;
/// Another tail continues in this instruction, so it stays where it is.
const KEPT: u32 = 1 << 29;
const PLACE: u32 = KEPT - 1;

/// The cut that this place is in. Its end, where the jump stands, is not.
pub(crate) fn cut_at(cuts: &[Cut], at: u32) -> Option<Cut> {
    let k = cuts.partition_point(|c| c.from <= at);
    cuts[..k].last().copied().filter(|c| at < c.to)
}

/// The code from `from` to `to`, a jump, was the same as that at `like`, and is gone.
#[derive(Clone, Copy)]
pub(crate) struct Cut {
    pub from: u32,
    pub to: u32,
    pub like: u32,
}

/// One instruction while it is put together.
struct One {
    bytes: u128,
    len: u32,
}
impl One {
    #[inline(always)]
    fn put(&mut self, v: u64, n: u32) {
        self.bytes |= (v as u128) << (self.len * 8);
        self.len += n;
    }
}

const UNSET: u32 = u32::MAX;
/// In `Asm::waits`: a zero that may become xor, and one that may not.
pub(crate) const ZERO: u32 = u32::MAX;
pub(crate) const KEEP: u32 = u32::MAX - 1;
/// A `set` whose answer nobody read but in the flags; `settle` takes it out.
pub(crate) const UNREAD: u32 = u32::MAX - 2;

const NOPS: [u128; 10] = [
    0,
    0x90,
    0x9066,
    0x001f0f,
    0x00401f0f,
    0x0000441f0f,
    0x0000441f0f66,
    0x00000000801f0f,
    0x0000000000841f0f,
    0x0000000000841f0f66,
];

impl Asm {
    pub fn clear(&mut self) {
        self.code.clear();
        self.relocs.clear();
        self.jumps.clear();
        self.labels.clear();
        self.here.clear();
        self.through.clear();
        self.waits.clear();
        self.flags_at = 0;
        (self.kept, self.idle) = (UNSET, (UNSET, 0));
        self.starts.clear();
    }
    /// Drops everything from this byte and this relocation on.
    pub fn undo(&mut self, code: u32, relocs: usize) {
        self.code.truncate(code as usize);
        self.relocs.truncate(relocs);
        self.jumps.clear();
        self.labels.clear();
        self.here.clear();
        self.through.clear();
        self.waits.clear();
        self.flags_at = 0;
        (self.kept, self.idle) = (UNSET, (UNSET, 0));
        self.starts.clear();
    }
    pub fn len(&self) -> u32 {
        self.code.len() as u32
    }
    pub fn is_empty(&self) -> bool {
        self.code.is_empty()
    }

    pub(crate) fn instruction_end(&self, at: u32) -> u32 {
        let k = self.starts.partition_point(|s| s & PLACE <= at);
        self.starts.get(k).map_or(self.len(), |s| s & PLACE)
    }

    #[inline(always)]
    fn write(&mut self, one: One) {
        let n = self.code.len();
        if self.track {
            self.starts.push(n as u32);
        }
        self.code.reserve(16);
        // SAFETY: 16 bytes past the length were just reserved, and an instruction has at most 15.
        unsafe {
            self.code.as_mut_ptr().add(n).cast::<u128>().write_unaligned(one.bytes.to_le());
            self.code.set_len(n + one.len as usize);
        }
    }

    /// Says something about the last instruction for `merge_tails`.
    #[inline(always)]
    fn note(&mut self, bits: u32) {
        if let Some(s) = self.starts.last_mut() {
            *s |= bits;
        }
    }

    /// Everything before the byte that names the operands. `reg`, `index` and `base` are numbers of registers;
    /// `rex` asks for the prefix although no bit in it is needed.
    #[inline(always)]
    fn start(code: Code, size: Size, reg: u8, index: u8, base: u8, rex: bool, fs: bool) -> One {
        let mut o = One { bytes: 0, len: 0 };
        let c = code.0;
        if c & LOCK != 0 {
            o.put(0xf0, 1);
        }
        if fs {
            o.put(0x64, 1);
        }
        if size == W {
            o.put(0x66, 1);
        }
        if c & PF2 != 0 {
            o.put([0, 0x66, 0xf3, 0xf2][(c >> 10 & 3) as usize], 1);
        }
        let w = (size == Q || c & WIDE != 0) as u8;
        let r = w << 3 | (reg >> 3 & 1) << 2 | (index >> 3 & 1) << 1 | base >> 3 & 1;
        if r != 0 || rex {
            o.put(0x40 | r as u64, 1);
        }
        match c >> 8 & 3 {
            0 => {}
            1 => o.put(0x0f, 1),
            2 => o.put(0x380f, 2),
            _ => o.put(0x3a0f, 2),
        }
        o.put((c & 0xff) as u64, 1);
        o
    }

    #[cold]
    fn start_vex(&mut self, code: Code, size: Size, reg: u8, index: u8, base: u8, fs: bool) -> One {
        let (c, long) = (code.0, std::mem::take(&mut self.long));
        let (map, op, prefix) = (c >> 8 & 3, c as u8, c >> 10 & 3);
        let shift = map == 1 && matches!(op, 0x71..=0x73);
        let first = self.first.take().map_or(if shift { base } else { reg }, |x| x.0);
        let first = if shift || code.has_first() { first } else { 0 };
        let w = size == Q || c & WIDE != 0 && !shift;
        let end = ((!first & 15) << 3 | (long as u8) << 2 | prefix as u8) as u64;
        let mut o = One { bytes: 0, len: 0 };
        if fs {
            o.put(0x64, 1);
        }
        let not = |r: u8| (r < 8) as u64;
        if map == 1 && !w && index < 8 && base < 8 {
            o.put(0xc5, 1);
            o.put(not(reg) << 7 | end, 1);
        } else {
            o.put(0xc4, 1);
            o.put(not(reg) << 7 | not(index) << 6 | not(base) << 5 | map as u64, 1);
            o.put((w as u64) << 7 | end, 1);
        }
        o.put(op as u64, 1);
        o
    }

    /// The register in the second place and the one in the first, with a constant of `n` bytes after them.
    #[inline(always)]
    fn regs(&mut self, code: Code, size: Size, reg: u8, rm: u8, rex: bool, imm: i64, n: u32) {
        if self.idle.0 != UNSET && (reg == self.idle.1 || rm == self.idle.1) {
            self.idle.0 = UNSET;
        }
        let mut o = if self.vex && code.is_vector() { self.start_vex(code, size, reg, 0, rm, false) } else { Self::start(code, size, reg, 0, rm, rex, false) };
        o.put((0xc0 | (reg & 7) << 3 | rm & 7) as u64, 1);
        o.put(low(imm, n), n);
        self.write(o);
    }

    #[inline(always)]
    fn mem(&mut self, code: Code, size: Size, reg: u8, m: Mem, rex: bool, imm: i64, n: u32) {
        if self.idle.0 != UNSET && [reg, m.base, m.index].contains(&self.idle.1) {
            self.idle.0 = UNSET;
        }
        let low_base = if m.base < 16 { m.base } else { 0 };
        let (index, fs) = (if m.index == NO_INDEX { 0 } else { m.index }, m.flags == FS);
        let mut o = if self.vex && code.is_vector() { self.start_vex(code, size, reg, index, low_base, fs) } else { Self::start(code, size, reg, index, low_base, rex, fs) };
        let r = ((reg & 7) << 3) as u64;
        if m.base == SYM {
            o.put(r | 5, 1);
            let at = self.len() + o.len;
            const FIXES: [Fix; 6] = [Fix::Rel, Fix::Call, Fix::Got, Fix::TpOff, Fix::GotTpOff, Fix::TlsGd];
            // The processor counts from the end of the instruction.
            self.relocs.push(Reloc { at, sym: m.sym, add: m.disp - 4 - n as i32, fix: FIXES[m.flags as usize] });
            o.put(0, 4);
        } else if m.base == NO_BASE {
            o.put(r | 4 | ((m.scale << 6 | (m.index & 7) << 3 | 5) as u64) << 8, 2);
            o.put(m.disp as u32 as u64, 4);
        } else {
            // rbp and r13 have no form without a distance.
            let mode = if m.sym != 0 {
                2
            } else if m.disp == 0 && m.base & 7 != 5 {
                0
            } else if m.disp as i8 as i32 == m.disp {
                1
            } else {
                2
            };
            if m.index != NO_INDEX || m.base & 7 == 4 {
                o.put(mode << 6 | r | 4 | ((m.scale << 6 | (m.index & 7) << 3 | m.base & 7) as u64) << 8, 2);
            } else {
                o.put(mode << 6 | r | (m.base & 7) as u64, 1);
            }
            if m.sym != 0 {
                self.waits.push((self.len() + o.len, m.sym));
            }
            o.put(low(m.disp as i64, [0, 1, 4][mode as usize]), [0, 1, 4][mode as usize]);
        }
        o.put(low(imm, n), n);
        self.write(o);
        if m.base == SYM {
            self.note(STOP);
        }
    }

    // Whole numbers.

    pub fn alu_rr(&mut self, op: Alu, s: Size, to: Reg, from: Reg) {
        self.arithmetic(op);
        self.regs(Code((op.0 << 3) as u32 | (s != B) as u32), s, from.0, to.0, s == B && (high(from) || high(to)), 0, 0)
    }
    pub fn alu_rm(&mut self, op: Alu, s: Size, to: Reg, from: Mem) {
        self.arithmetic(op);
        self.mem(Code((op.0 << 3) as u32 | 2 | (s != B) as u32), s, to.0, from, s == B && high(to), 0, 0)
    }
    pub fn alu_mr(&mut self, op: Alu, s: Size, to: Mem, from: Reg) {
        self.arithmetic(op);
        self.mem(Code((op.0 << 3) as u32 | (s != B) as u32), s, from.0, to, s == B && high(from), 0, 0)
    }
    /// For 64 bits the constant is extended with its sign.
    pub fn alu_ri(&mut self, op: Alu, s: Size, to: Reg, v: i32) {
        self.arithmetic(op);
        let (code, n) = alu_imm(op, s, v);
        if to == RAX && (s == B || n > 1) {
            let mut o = Self::start(Code((op.0 << 3) as u32 | 4 | (s != B) as u32), s, 0, 0, 0, false, false);
            o.put(low(v as i64, n), n);
            return self.write(o);
        }
        self.regs(code, s, op.0, to.0, s == B && high(to), v as i64, n)
    }
    pub fn alu_mi(&mut self, op: Alu, s: Size, to: Mem, v: i32) {
        self.arithmetic(op);
        let (code, n) = alu_imm(op, s, v);
        self.mem(code, s, op.0, to, false, v as i64, n)
    }
    /// In one step for all processors. Not for cmp.
    pub fn lock_alu_mr(&mut self, op: Alu, s: Size, to: Mem, from: Reg) {
        debug_assert!(op != Alu::Cmp);
        self.mem(Code(LOCK | (op.0 << 3) as u32 | (s != B) as u32), s, from.0, to, s == B && high(from), 0, 0)
    }
    pub fn lock_alu_mi(&mut self, op: Alu, s: Size, to: Mem, v: i32) {
        debug_assert!(op != Alu::Cmp);
        let (code, n) = alu_imm(op, s, v);
        self.mem(Code(LOCK | code.0), s, op.0, to, false, v as i64, n)
    }
    pub fn test_rr(&mut self, s: Size, a: Reg, b: Reg) {
        self.flags_at = self.len();
        self.regs(Code(0x84 | (s != B) as u32), s, b.0, a.0, s == B && (high(a) || high(b)), 0, 0)
    }
    pub fn test_ri(&mut self, s: Size, a: Reg, v: i32) {
        self.flags_at = self.len();
        let n = full(s);
        if a == RAX {
            let mut o = Self::start(Code(0xa8 | (s != B) as u32), s, 0, 0, 0, false, false);
            o.put(low(v as i64, n), n);
            return self.write(o);
        }
        self.regs(Code(0xf6 | (s != B) as u32), s, 0, a.0, s == B && high(a), v as i64, n)
    }
    pub fn test_mr(&mut self, s: Size, a: Mem, b: Reg) {
        self.flags_at = self.len();
        self.mem(Code(0x84 | (s != B) as u32), s, b.0, a, s == B && high(b), 0, 0)
    }
    pub fn test_mi(&mut self, s: Size, a: Mem, v: i32) {
        self.flags_at = self.len();
        self.mem(Code(0xf6 | (s != B) as u32), s, 0, a, false, v as i64, full(s))
    }
    pub fn unary_r(&mut self, op: Unary, s: Size, r: Reg) {
        self.regs(Code(0xf6 | (s != B) as u32), s, op.0, r.0, s == B && high(r), 0, 0)
    }
    pub fn unary_m(&mut self, op: Unary, s: Size, m: Mem) {
        self.mem(Code(0xf6 | (s != B) as u32), s, op.0, m, false, 0, 0)
    }
    pub fn shift_ri(&mut self, op: Shift, s: Size, r: Reg, by: u8) {
        let one = by == 1;
        self.regs(Code(if one { 0xd0 } else { 0xc0 } | (s != B) as u32), s, op.0, r.0, s == B && high(r), by as i64, !one as u32)
    }
    pub fn shift_rcl(&mut self, op: Shift, s: Size, r: Reg) {
        self.regs(Code(0xd2 | (s != B) as u32), s, op.0, r.0, s == B && high(r), 0, 0)
    }
    pub fn shift_mi(&mut self, op: Shift, s: Size, m: Mem, by: u8) {
        let one = by == 1;
        self.mem(Code(if one { 0xd0 } else { 0xc0 } | (s != B) as u32), s, op.0, m, false, by as i64, !one as u32)
    }
    pub fn shift_mcl(&mut self, op: Shift, s: Size, m: Mem) {
        self.mem(Code(0xd2 | (s != B) as u32), s, op.0, m, false, 0, 0)
    }
    /// Shifts `to`, and the bits that come in are those that leave `from`. Not for bytes.
    pub fn shift2_ri(&mut self, left: bool, s: Size, to: Reg, from: Reg, by: u8) {
        debug_assert!(s != B);
        self.regs(Code(P0F | if left { 0xa4 } else { 0xac }), s, from.0, to.0, false, by as i64, 1)
    }
    pub fn shift2_rcl(&mut self, left: bool, s: Size, to: Reg, from: Reg) {
        debug_assert!(s != B);
        self.regs(Code(P0F | if left { 0xa5 } else { 0xad }), s, from.0, to.0, false, 0, 0)
    }
    pub fn get_rr(&mut self, op: Get, s: Size, to: Reg, from: Reg) {
        debug_assert!(s != B);
        self.regs(Code(op.0), s, to.0, from.0, false, 0, 0)
    }
    pub fn get_rm(&mut self, op: Get, s: Size, to: Reg, from: Mem) {
        debug_assert!(s != B);
        self.mem(Code(op.0), s, to.0, from, false, 0, 0)
    }
    pub fn imul_rri(&mut self, s: Size, to: Reg, from: Reg, v: i32) {
        let (code, n) = imul_imm(s, v);
        self.regs(code, s, to.0, from.0, false, v as i64, n)
    }
    pub fn imul_rmi(&mut self, s: Size, to: Reg, from: Mem, v: i32) {
        let (code, n) = imul_imm(s, v);
        self.mem(code, s, to.0, from, false, v as i64, n)
    }
    pub fn bit_ri(&mut self, op: Bit, s: Size, r: Reg, bit: u8) {
        debug_assert!(s != B);
        self.regs(Code(P0F | 0xba), s, op.0, r.0, false, bit as i64, 1)
    }
    pub fn bit_rr(&mut self, op: Bit, s: Size, r: Reg, bit: Reg) {
        debug_assert!(s != B);
        self.regs(Code(P0F | 0x83 | (op.0 << 3) as u32), s, bit.0, r.0, false, 0, 0)
    }
    pub fn bswap(&mut self, s: Size, r: Reg) {
        debug_assert!(s >= D);
        self.write(Self::start(Code(P0F | 0xc8 | (r.0 & 7) as u32), s, 0, 0, r.0, false, false))
    }

    // Moves.

    pub fn mov_rr(&mut self, s: Size, to: Reg, from: Reg) {
        let at = self.len();
        self.regs(Code(0x88 | (s != B) as u32), s, from.0, to.0, s == B && (high(from) || high(to)), 0, 0);
        self.keep(at)
    }
    /// All 64 bits of `to`, in the shortest form that leaves the flags alone.
    pub fn mov_ri(&mut self, to: Reg, v: u64) {
        let at = self.len();
        self.constant(to, v);
        self.keep(at)
    }
    fn constant(&mut self, to: Reg, v: u64) {
        if v as i64 as i32 as i64 == v as i64 && v >> 32 != 0 {
            return self.regs(Code(0xc7), Q, 0, to.0, false, v as i64, 4);
        }
        let wide = v >> 32 != 0;
        let mut o = Self::start(Code(0xb8 | (to.0 & 7) as u32), if wide { Q } else { D }, 0, 0, to.0, false, false);
        o.put(v, if wide { 8 } else { 4 });
        self.write(o)
    }
    fn arithmetic(&mut self, op: Alu) {
        if matches!(op, Alu::Adc | Alu::Sbb) {
            self.flags_read();
        }
        self.flags_at = self.len();
    }
    /// The last instruction made flags that somebody may want later.
    pub(crate) fn hold_flags(&mut self) {
        self.kept = self.len();
    }
    /// Whether the flags of the last `hold_flags` are still there.
    pub(crate) fn holds_flags(&self) -> bool {
        self.kept == self.len()
    }
    fn keep(&mut self, at: u32) {
        if self.kept == at {
            self.kept = self.len();
        }
    }
    /// Zeroes since the flags were set have to leave them alone.
    fn flags_read(&mut self) {
        for w in self.waits.iter_mut().rev().take_while(|w| w.0 >= self.flags_at) {
            if w.1 == ZERO {
                w.1 = KEEP;
            }
        }
    }
    /// 0, by xor where nobody reads the flags afterwards; `settle` decides.
    pub(crate) fn zero_later(&mut self, r: Reg) {
        self.waits.push((self.len(), ZERO));
        self.mov_ri(r, 0);
    }
    /// Changes the flags.
    pub fn zero(&mut self, r: Reg) {
        self.alu_rr(Alu::Xor, D, r, r)
    }
    /// 8 and 16 bits keep the rest of the register; `extend_rm` is better for them.
    pub fn load(&mut self, s: Size, to: Reg, from: Mem) {
        let at = self.len();
        self.mem(Code(0x8a | (s != B) as u32), s, to.0, from, s == B && high(to), 0, 0);
        self.keep(at)
    }
    pub fn store(&mut self, s: Size, to: Mem, from: Reg) {
        let at = self.len();
        self.mem(Code(0x88 | (s != B) as u32), s, from.0, to, s == B && high(from), 0, 0);
        self.keep(at)
    }
    /// For 64 bits the constant is extended with its sign.
    pub fn store_i(&mut self, s: Size, to: Mem, v: i32) {
        let at = self.len();
        self.mem(Code(0xc6 | (s != B) as u32), s, 0, to, false, v as i64, full(s));
        self.keep(at)
    }
    pub fn lea(&mut self, s: Size, to: Reg, m: Mem) {
        let at = self.len();
        debug_assert!(s >= D);
        self.mem(Code(0x8d), s, to.0, m, false, 0, 0);
        self.keep(at)
    }
    /// From 8, 16 or 32 bits to 32 or 64. Without sign the result always fills 64 bits, so `to` is not asked for.
    pub fn extend_rr(&mut self, signed: Option<Size>, s: Size, to: Reg, from: Reg) {
        if signed.is_none() && s == D {
            return self.mov_rr(D, to, from);
        }
        let at = self.len();
        self.regs(extend(signed, s), signed.unwrap_or(D), to.0, from.0, s == B && high(from), 0, 0);
        self.keep(at)
    }
    pub fn extend_rm(&mut self, signed: Option<Size>, s: Size, to: Reg, from: Mem) {
        if signed.is_none() && s == D {
            return self.load(D, to, from);
        }
        let at = self.len();
        self.mem(extend(signed, s), signed.unwrap_or(D), to.0, from, false, 0, 0);
        self.keep(at)
    }
    /// The lowest byte only.
    pub fn set(&mut self, c: Cond, r: Reg) {
        let at = self.len();
        self.flags_read();
        self.regs(Code(P0F | 0x90 | c as u32), B, 0, r.0, high(r), 0, 0);
        self.keep(at)
    }
    /// `set`, which `unread` may take back.
    pub(crate) fn set_idle(&mut self, c: Cond, r: Reg) {
        let at = self.len();
        self.set(c, r);
        self.idle = (at, r.0);
    }
    /// The register of the last `set_idle` is not needed: only its flags were. Says whether that `set` goes, which it does if nothing
    /// has touched its register and nothing but moves came since.
    pub(crate) fn unread(&mut self, r: Reg) -> bool {
        if !self.holds_flags() || self.idle.0 == UNSET || self.idle.1 != r.0 {
            return false;
        }
        let at = std::mem::replace(&mut self.idle.0, UNSET);
        let k = self.waits.partition_point(|w| w.0 < at);
        self.waits.insert(k, (at, UNREAD));
        true
    }
    /// For 32 bits it clears the upper half of `to` also if the condition is false.
    pub fn cmov_rr(&mut self, c: Cond, s: Size, to: Reg, from: Reg) {
        let at = self.len();
        self.flags_read();
        debug_assert!(s != B);
        self.regs(Code(P0F | 0x40 | c as u32), s, to.0, from.0, false, 0, 0);
        self.keep(at)
    }
    /// Reads the memory in any case.
    pub fn cmov_rm(&mut self, c: Cond, s: Size, to: Reg, from: Mem) {
        let at = self.len();
        self.flags_read();
        debug_assert!(s != B);
        self.mem(Code(P0F | 0x40 | c as u32), s, to.0, from, false, 0, 0);
        self.keep(at)
    }
    /// CmpXchg compares with rax and leaves the old value there.
    pub fn swap(&mut self, op: Swap, s: Size, m: Mem, r: Reg) {
        self.mem(Code(op.0 | (s != B) as u32), s, r.0, m, s == B && high(r), 0, 0)
    }
    /// Compares rdx:rax, writes rcx:rbx. Not in the first x86-64 processors.
    pub fn cmpxchg16b(&mut self, m: Mem) {
        self.mem(Code(LOCK | P0F | 0xc7), Q, 1, m, false, 0, 0)
    }
    pub fn push(&mut self, r: Reg) {
        self.write(Self::start(Code(0x50 | (r.0 & 7) as u32), D, 0, 0, r.0, false, false))
    }
    pub fn pop(&mut self, r: Reg) {
        self.write(Self::start(Code(0x58 | (r.0 & 7) as u32), D, 0, 0, r.0, false, false))
    }
    pub fn plain(&mut self, op: Plain) {
        self.write(One { bytes: op.0 as u128, len: (71 - op.0.leading_zeros()) / 8 });
        if op == Plain::Ret || op == Plain::Ud2 {
            self.note(STOP | FLOW);
        }
    }

    // Floats and vectors.

    pub fn vec_rr(&mut self, op: Vec2, to: Xmm, from: Xmm) {
        let at = self.len();
        self.regs(Code(op.0), D, to.0, from.0, false, 0, 0);
        if !matches!(op, Vec2::UComiSs | Vec2::UComiSd) {
            self.keep(at)
        }
    }
    pub fn vec_rm(&mut self, op: Vec2, to: Xmm, from: Mem) {
        let at = self.len();
        self.mem(Code(op.0), D, to.0, from, false, 0, 0);
        if !matches!(op, Vec2::UComiSs | Vec2::UComiSd) {
            self.keep(at)
        }
    }
    pub fn vec_rri(&mut self, op: Vec3, to: Xmm, from: Xmm, v: u8) {
        self.regs(Code(op.0), D, to.0, from.0, false, v as i64, 1)
    }
    pub fn vec_rmi(&mut self, op: Vec3, to: Xmm, from: Mem, v: u8) {
        self.mem(Code(op.0), D, to.0, from, false, v as i64, 1)
    }
    /// `p`: ss 2, sd 3, ps 0, pd 1. `how`: eq, lt, le, unord, neq, nlt, nle, ord. All bits of a lane become the answer.
    pub fn vec_cmp(&mut self, p: u8, how: u8, to: Xmm, from: Xmm) {
        debug_assert!(p < 4 && how < 8);
        self.regs(Code((p as u32) << 10 | P0F | 0xc2), D, to.0, from.0, false, how as i64, 1)
    }
    pub fn vec_shift(&mut self, op: VecShift, r: Xmm, by: u8) {
        self.regs(Code(P66 | P0F | op.0), D, (op.0 >> 12 & 7) as u8, r.0, false, by as i64, 1)
    }
    /// 32 bytes, all lanes alike.
    pub fn broadcast(&mut self, op: Broadcast, to: Xmm, from: Xmm) {
        self.long = true;
        self.regs(Code(op.0), D, to.0, from.0, false, 0, 0)
    }
    pub fn broadcast_m(&mut self, from: Mem, to: Xmm) {
        self.long = true;
        self.mem(Code(Broadcast::Sd.0), D, to.0, from, false, 0, 0)
    }
    /// The lower 16 bytes also into the upper ones.
    pub fn twice(&mut self, r: Xmm) {
        self.join(r, r, r)
    }
    /// 32 bytes of two halves.
    pub fn join(&mut self, to: Xmm, low: Xmm, high: Xmm) {
        (self.long, self.first) = (true, Some(low));
        self.regs(Code(P66 | P3A | 0x18), D, to.0, high.0, false, 1, 1)
    }
    /// The next instruction has 32 bytes if this is a vector of 32.
    pub fn sized(&mut self, t: form::Ty) -> &mut Asm {
        self.long = t == form::Ty::V256;
        self
    }
    /// An instruction of the form's list: `reg` is the first operand and, but for `ptest`, the result.
    pub fn listed(&mut self, v: &form::vector::Vector, reg: Xmm, rm: Xmm, number: u8) {
        let prefix = match v.prefix { 0 => 0, 0x66 => P66, 0xf3 => PF3, _ => PF2 };
        let reg = if let form::vector::Shape::ShiftBy(digit) = v.shape { digit } else { reg.0 };
        if let form::vector::Shape::Test(_) = v.shape {
            self.flags_at = self.len();
        }
        self.regs(Code(prefix | (v.map as u32) << 8 | v.op as u32 | if v.is_long() { WIDE } else { 0 }), D, reg, rm.0, false, number as i64, v.number as u32)
    }
    pub fn vec_load(&mut self, op: VecLoad, to: Xmm, from: Mem) {
        let at = self.len();
        self.mem(Code(op.0), D, to.0, from, false, 0, 0);
        self.keep(at)
    }
    pub fn vec_store(&mut self, op: VecStore, to: Mem, from: Xmm) {
        let at = self.len();
        self.mem(Code(op.0), D, from.0, to, false, 0, 0);
        self.keep(at)
    }
    /// `s` is the size of the integer.
    pub fn from_int(&mut self, op: FromInt, s: Size, to: Xmm, from: Reg) {
        debug_assert!(s >= D);
        self.regs(Code(op.0), s, to.0, from.0, false, 0, 0)
    }
    pub fn from_int_m(&mut self, op: FromInt, s: Size, to: Xmm, from: Mem) {
        debug_assert!(s >= D && op != FromInt::MovD);
        self.mem(Code(op.0), s, to.0, from, false, 0, 0)
    }
    pub fn to_int(&mut self, op: ToInt, s: Size, to: Reg, from: Xmm) {
        debug_assert!(s >= D);
        self.regs(Code(op.0), s, to.0, from.0, false, 0, 0)
    }
    pub fn to_int_m(&mut self, op: ToInt, s: Size, to: Reg, from: Mem) {
        debug_assert!(s >= D);
        self.mem(Code(op.0), s, to.0, from, false, 0, 0)
    }
    /// The bits of the lowest lane.
    pub fn bits(&mut self, s: Size, to: Reg, from: Xmm) {
        debug_assert!(s >= D);
        self.regs(Code(P66 | P0F | 0x7e), s, from.0, to.0, false, 0, 0)
    }
    pub fn mask(&mut self, op: Mask, to: Reg, from: Xmm) {
        self.regs(Code(op.0), D, to.0, from.0, false, 0, 0)
    }

    // Control.

    pub fn call_sym(&mut self, sym: u32) {
        self.relocs.push(Reloc { at: self.len() + 1, sym, add: -4, fix: Fix::Call });
        self.write(One { bytes: 0xe8, len: 5 });
        self.note(STOP)
    }
    /// Linux x86-64 stores the thread pointer at FS:0. The linker may relax the add to a constant offset.
    pub fn thread_addr_initial(&mut self, to: Reg, sym: u32) {
        self.load(Q, to, Mem::thread(0));
        self.alu_rm(Alu::Add, Q, to, Mem::sym(sym, Fix::GotTpOff, 0));
    }
    /// Address of a thread-local variable in rax, through a call. The linker knows these 16 bytes and replaces them in a program.
    pub fn thread_addr(&mut self, sym: u32, get: u32) {
        let at = self.len();
        self.relocs.push(Reloc { at: at + 4, sym, add: -4, fix: Fix::TlsGd });
        self.relocs.push(Reloc { at: at + 12, sym: get, add: -4, fix: Fix::Call });
        self.write(One { bytes: 0x3d8d_4866, len: 8 });
        self.note(STOP);
        self.write(One { bytes: 0xe848_6666, len: 8 });
        self.note(STOP)
    }
    pub fn jmp_sym(&mut self, sym: u32) {
        self.relocs.push(Reloc { at: self.len() + 1, sym, add: -4, fix: Fix::Call });
        self.write(One { bytes: 0xe9, len: 5 });
        self.note(STOP | FLOW)
    }
    pub fn call_r(&mut self, r: Reg) {
        self.regs(Code(0xff), D, 2, r.0, false, 0, 0);
        self.note(STOP)
    }
    pub fn call_m(&mut self, m: Mem) {
        self.mem(Code(0xff), D, 2, m, false, 0, 0);
        self.note(STOP)
    }
    pub fn jmp_r(&mut self, r: Reg) {
        self.regs(Code(0xff), D, 4, r.0, false, 0, 0);
        self.note(STOP | FLOW)
    }
    pub fn jmp_m(&mut self, m: Mem) {
        self.mem(Code(0xff), D, 4, m, false, 0, 0);
        self.note(STOP | FLOW)
    }
    pub fn label(&mut self) -> Label {
        self.labels.push(UNSET);
        Label(self.labels.len() as u32 - 1)
    }
    pub fn place(&mut self, l: Label) {
        self.kept = UNSET;
        debug_assert!(self.labels[l.0 as usize] == UNSET);
        self.labels[l.0 as usize] = self.len();
        if self.here_at != self.len() {
            self.here.clear();
            self.here_at = self.len();
        }
        self.here.push(l);
    }
    /// Where the label is; final only after `finish`.
    pub fn at(&self, l: Label) -> u32 {
        self.labels[l.0 as usize]
    }
    pub fn jmp(&mut self, to: Label) {
        if self.here_at == self.len() {
            self.through.extend(self.here.drain(..).map(|l| (l, to)));
        }
        self.jumps.push(Jump { at: self.len(), to, long: 5, gone: 0 });
        self.write(One { bytes: 0xe9, len: 5 });
        self.note(STOP | FLOW)
    }
    pub fn jcc(&mut self, c: Cond, to: Label) {
        self.flags_read();
        self.jumps.push(Jump { at: self.len(), to, long: 6, gone: 0 });
        self.write(One { bytes: 0x800f | (c as u128) << 8, len: 6 });
        self.note(STOP)
    }
    /// Does nothing, in as few instructions as possible.
    /// Room for `n` bytes that are written later, when `cut_rooms` says how many of them are needed. Something is.
    pub fn room(&mut self, n: u32) {
        debug_assert!(n <= LONG as u32 && n < GONE as u32);
        self.jumps.push(Jump { at: self.len(), to: ROOM, long: GONE | n as u8, gone: 0 });
        // As one instruction. It ends in a return.
        let (from, track) = (self.len(), std::mem::take(&mut self.track));
        self.nop(n);
        self.track = track;
        if track {
            self.starts.push(from | STOP | FLOW);
        }
    }
    /// The next instruction gets a place that is a multiple of 16, once all jumps have their length.
    pub fn fill(&mut self) {
        self.room(15);
        self.jumps.last_mut().unwrap().to = FILL;
        self.jumps.last_mut().unwrap().long = 15;
        if self.track {
            *self.starts.last_mut().unwrap() &= !FLOW;
        }
    }
    /// All rooms keep their first `used` bytes.
    pub fn cut_rooms(&mut self, used: u32) {
        for j in self.jumps.iter_mut().filter(|j| j.to == ROOM) {
            j.at += used;
            j.long -= used as u8;
        }
    }

    /// Every object of the frame has its place now. What a distance no longer needs becomes room.
    pub(crate) fn settle(&mut self, place: impl Fn(u32) -> u32) {
        let jumps = std::mem::take(&mut self.jumps);
        self.jumps.reserve(jumps.len() + self.waits.len());
        let mut next = jumps.iter().peekable();
        for &(at, object) in &self.waits {
            if object == KEEP {
                continue;
            }
            while let Some(j) = next.next_if(|j| j.at <= at) {
                self.jumps.push(*j);
            }
            let k = at as usize;
            if object == UNREAD {
                let long = if self.code[k] == 0x0f { 3 } else { 4 };
                self.jumps.push(Jump { at, to: ROOM, long: GONE | long, gone: 0 });
                continue;
            }
            if object == ZERO {
                let high = self.code[k] == 0x41;
                let r = self.code[k + high as usize] & 7;
                let new = [0x45, 0x31, 0xc0 | r * 9];
                let used = 2 + high as usize;
                self.code[k..k + used].copy_from_slice(&new[3 - used..]);
                self.jumps.push(Jump { at: at + used as u32, to: ROOM, long: GONE | 3, gone: 0 });
                continue;
            }
            let bytes: [u8; 4] = self.code[k..k + 4].try_into().unwrap();
            let far = i32::from_le_bytes(bytes).wrapping_add(place(object) as i32);
            self.code[k..k + 4].copy_from_slice(&far.to_le_bytes());
            // rsp as a base has a byte between the one with the form and the distance.
            let used = if far == 0 { 0 } else if far as i8 as i32 == far { 1 } else { continue };
            self.code[k - 2] = self.code[k - 2] & 0x3f | (used as u8) << 6;
            self.jumps.push(Jump { at: at + used, to: ROOM, long: GONE | (4 - used) as u8, gone: 0 });
        }
        self.jumps.extend(next);
        self.waits.clear();
    }

    pub fn nop(&mut self, mut n: u32) {
        while n > 0 {
            let k = n.min(9);
            self.write(One { bytes: NOPS[k as usize], len: k });
            n -= k;
        }
    }

    /// What `finish_at` and `behind` need of the function that is being made.
    #[cfg(feature = "check")]
    pub(crate) fn snapshot(&self, relocs: usize) -> Asm {
        Asm { code: self.code.clone(), relocs: self.relocs[relocs..].to_vec(), jumps: self.jumps.clone(), labels: self.labels.clone(), through: self.through.clone(), ..Asm::default() }
    }

    /// Jumps to a place where only a jump stands go where that one goes.
    fn see_through(&mut self) {
        if self.through.is_empty() {
            return;
        }
        self.through.sort_unstable_by_key(|t| t.0.0);
        for j in &mut self.jumps {
            // A loop of nothing but jumps has no end.
            for _ in 0..8 {
                let Ok(k) = self.through.binary_search_by_key(&j.to.0, |t| t.0.0) else { break };
                j.to = self.through[k].1;
            }
        }
        self.through.clear();
    }

    /// Where several ways to one place end in the same instructions, one copy of these stays and the others jump to it. In a loop,
    /// which `hot` tells by the place, only if no way runs through more jumps than before. Between `settle` and `finish`.
    /// `cuts` gets what is gone, in order.
    pub(crate) fn merge_tails(&mut self, hot: impl Fn(u32) -> bool, cuts: &mut Vec<Cut>) {
        cuts.clear();
        self.see_through();
        let place = |s: &u32| s & PLACE;
        // Target, place of the jump, its number.
        let mut ways: Vec<(u32, u32, u32)> = (self.jumps.iter().enumerate())
            .filter(|(_, j)| j.to != ROOM && j.to != FILL && j.long == 5)
            .map(|(n, j)| (self.labels[j.to.0 as usize], j.at, n as u32))
            .collect();
        ways.sort_unstable();
        let mut retarget = vec![];
        // Ends of tails that stay, and whether they run into the target.
        let mut kept: Vec<(u32, bool)> = vec![];
        for group in ways.chunk_by(|a, b| a.0 == b.0) {
            let to = group[0].0;
            kept.clear();
            kept.push((to, true));
            kept.extend(group.iter().filter(|w| w.1 + 5 == to).map(|w| (w.1, true)));
            for &(_, at, n) in group.iter().filter(|w| w.1 + 5 != to) {
                let end = self.starts.partition_point(|s| place(s) < at);
                let hot = hot(at);
                let mut best = (0, 0, 0);
                for &(to, _) in kept.iter().take(12).filter(|k| k.1 || !hot) {
                    let mut a = self.starts.partition_point(|s| place(s) < to);
                    let (first, mut b) = (a, end);
                    let (mut a_from, mut b_from) = (to, at);
                    while a > 0 && b > 0 {
                        let (x, y) = (self.starts[a - 1], self.starts[b - 1]);
                        let (x_at, y_at) = (x & PLACE, y & PLACE);
                        if (x | y) & STOP != 0
                            || y & KEPT != 0
                            || a_from - x_at != b_from - y_at
                            // The two must not overlap.
                            || if to < at { y_at < to } else { x_at < at }
                            || self.code[x_at as usize..a_from as usize] != self.code[y_at as usize..b_from as usize]
                        {
                            break;
                        }
                        (a, b, a_from, b_from) = (a - 1, b - 1, x_at, y_at);
                    }
                    if at - b_from > best.0 {
                        best = (at - b_from, first - a, to);
                    }
                }
                let (bytes, count, like) = best;
                if bytes < 4 {
                    kept.push((at, false));
                    continue;
                }
                let a = self.starts.partition_point(|s| place(s) < like);
                self.starts[a - count..a].iter_mut().for_each(|s| *s |= KEPT);
                self.starts[end - count..end].iter_mut().for_each(|s| *s |= STOP);
                cuts.push(Cut { from: at - bytes, to: at, like: like - bytes });
                retarget.push((n, end - count));
            }
        }
        if cuts.is_empty() {
            return;
        }
        let mut order: Vec<usize> = (0..cuts.len()).collect();
        order.sort_unstable_by_key(|&k| cuts[k].from);
        let sorted: Vec<Cut> = order.iter().map(|&k| cuts[k]).collect();
        *cuts = sorted;
        for l in self.labels.iter_mut().filter(|l| **l != UNSET) {
            // Who lands on the jump behind a copy that is gone does not want the copy. Behind the one that stays is a jump to the same
            // place, or the place itself, which may be inside of another copy. Tables and landing pads come here, since jumps saw through.
            if let Some(c) = cut_at(cuts, l.wrapping_sub(1)).filter(|c| c.to == *l) {
                *l = c.like + (c.to - c.from);
            }
            if let Some(c) = cut_at(cuts, *l) {
                *l = c.like + (*l - c.from);
            }
        }
        let jumps = std::mem::take(&mut self.jumps);
        self.jumps.reserve(jumps.len() + cuts.len());
        let mut n = 0;
        for (c, &k) in cuts.iter().zip(&order) {
            let (number, first) = retarget[k];
            while jumps[n].at < c.from {
                self.jumps.push(jumps[n]);
                n += 1;
            }
            // What was room inside is gone with the rest.
            n = number as usize;
            let mut at = c.from;
            while at < c.to {
                let long = (c.to - at).min(LONG as u32);
                self.jumps.push(Jump { at, to: ROOM, long: GONE | long as u8, gone: 0 });
                at += long;
            }
            if first > 0 && self.starts[first - 1] & FLOW != 0 {
                // Who came to the tail now goes to the other one, so nobody comes to its jump.
                self.jumps.push(Jump { at: c.to, to: ROOM, long: GONE | 5, gone: 0 });
            } else {
                self.labels.push(c.like);
                self.jumps.push(Jump { to: Label(self.labels.len() as u32 - 1), ..jumps[n] });
            }
            n += 1;
        }
        self.jumps.extend_from_slice(&jumps[n..]);
    }

    /// Ends the function that began at byte `from`, whose first relocation is number `first`: jumps get their distance, and the
    /// two-byte form where that reaches. `moved` is called with the start of each stretch of old code and how far it moved
    /// towards the front, in order; whoever noted other places adjusts them with that.
    pub fn finish(&mut self, from: u32, first: usize, moved: impl FnMut(u32, u32)) {
        self.finish_at(from, from, first, moved)
    }
    /// `finish` for a function whose first byte will be `begin`: multiples of 16 count from there.
    pub(crate) fn finish_at(&mut self, from: u32, begin: u32, first: usize, mut moved: impl FnMut(u32, u32)) {
        // A shorter jump only brings other jumps and their targets closer, so one look at the long distances is safe.
        self.see_through();
        let (mut gone, mut fills) = (0, false);
        let mut labels = std::mem::take(&mut self.labels);
        let mut jumps = std::mem::take(&mut self.jumps);
        self.here.clear();
        // From the last one, so that jumps over left out jumps are seen as well.
        let (mut from_here, mut free) = (UNSET, UNSET);
        for j in jumps.iter_mut().rev() {
            let end = j.at + (j.long & LONG) as u32;
            let reach = if end == from_here { free } else { end };
            if j.to == ROOM || j.to == FILL {
                gone += saves(j);
                fills |= j.to == FILL;
                (from_here, free) = (j.at, reach);
                continue;
            }
            let to = labels[j.to.0 as usize];
            if to >= end && to <= reach {
                j.long |= GONE;
                gone += saves(j);
                (from_here, free) = (j.at, reach);
            }
        }
        let mut before = 0;
        for n in 0..jumps.len() {
            if n > 0 {
                before += saves(&jumps[n - 1]);
                jumps[n - 1].gone = before;
            }
            let j = jumps[n];
            if j.long & GONE != 0 || j.to == FILL {
                continue;
            }
            let to = labels[j.to.0 as usize];
            debug_assert!(to != UNSET, "a jump to a label that was never placed");
            let is_short = if to > j.at {
                let mut ahead = to - (j.at + j.long as u32);
                // What is already known to go in between counts, where that can decide it.
                if (128..=300).contains(&ahead) {
                    ahead -= jumps[n + 1..].iter().take_while(|k| k.at < to).filter(|k| k.long & GONE != 0).map(saves).sum::<u32>();
                }
                ahead <= 127
            } else {
                // Everything back to there is decided, so this distance is exact.
                let back = j.at + 2 - to;
                back <= 128 || {
                    let first = jumps[..n].partition_point(|k| k.at < to);
                    back - (before - if first == 0 { 0 } else { jumps[first - 1].gone }) <= 128
                }
            };
            if is_short {
                jumps[n].long |= SHORT;
                gone += saves(&jumps[n]);
            }
        }
        if gone > 0 || fills {
            // Labels are placed in any order, so each looks for its jump; relocations are in order.
            // Blocks have their labels in order, so the answer is mostly near the last one.
            let mut before = 0;
            for j in &mut jumps {
                if j.to == FILL {
                    let used = (j.at - before - begin).wrapping_neg() % 16;
                    let mut at = j.at as usize;
                    while at < (j.at + used) as usize {
                        let k = (j.at as usize + used as usize - at).min(9);
                        self.code[at..at + k].copy_from_slice(&NOPS[k].to_le_bytes()[..k]);
                        at += k;
                    }
                    *j = Jump { at: j.at + used, to: ROOM, long: GONE | (15 - used) as u8, gone: 0 };
                }
                before += saves(j);
                j.gone = before;
            }
            let mut near = 0;
            let mut shift = |at: u32| {
                let fits = |n: usize| (n == 0 || jumps[n - 1].at < at) && jumps.get(n).is_none_or(|j| j.at >= at);
                if !fits(near) {
                    near = if near < jumps.len() && fits(near + 1) { near + 1 } else { jumps.partition_point(|j| j.at < at) };
                }
                if near == 0 { 0 } else { jumps[near - 1].gone }
            };
            for l in labels.iter_mut().filter(|l| **l != UNSET) {
                *l -= shift(*l);
            }
            for r in &mut self.relocs[first..] {
                r.at -= shift(r.at);
            }
            let mut to = jumps[0].at as usize;
            debug_assert!(to >= from as usize);
            for n in 0..jumps.len() {
                let j = jumps[n];
                let long = (j.long & LONG) as usize;
                let next = jumps.get(n + 1).map_or(self.code.len(), |j| j.at as usize);
                let at = j.at as usize;
                debug_assert!(next >= at + long);
                jumps[n].at = to as u32;
                if j.long & GONE != 0 {
                } else if j.long & SHORT != 0 {
                    let op = if long == 5 { 0xeb } else { self.code[at + 1] - 0x10 };
                    self.code[to] = op;
                    to += 2;
                } else {
                    self.code.copy_within(at..at + long, to);
                    to += long;
                }
                moved((at + long) as u32, (at + long - to) as u32);
                self.code.copy_within(at + long..next, to);
                to += next - at - long;
            }
            self.code.truncate(to);
        }
        for j in &jumps {
            if j.long & GONE != 0 {
                continue;
            }
            let to = labels[j.to.0 as usize] as i64;
            if j.long & SHORT != 0 {
                let d = to - (j.at + 2) as i64;
                self.code[j.at as usize + 1] = i8::try_from(d).expect("a short jump that does not reach") as u8;
            } else {
                let end = j.at as usize + j.long as usize;
                self.code[end - 4..end].copy_from_slice(&((to - end as i64) as i32).to_le_bytes());
            }
        }
        jumps.clear();
        self.labels = labels;
        self.jumps = jumps;
    }
    /// After `finish`, once nobody asks `at` any more.
    /// Before a function too: the last one became shorter, so a place noted in it may now be in this one.
    pub fn forget_labels(&mut self) {
        self.labels.clear();
        self.starts.clear();
        self.flags_at = self.len();
        self.kept = UNSET;
    }
}

/// The lowest `n` bytes.
#[inline(always)]
fn low(v: i64, n: u32) -> u64 {
    if n >= 8 { v as u64 } else { v as u64 & ((1 << (n * 8)) - 1) }
}
/// The lowest byte of rsp, rbp, rsi and rdi has a name only with a prefix; without it their numbers mean ah to bh.
#[inline(always)]
fn high(r: Reg) -> bool {
    r.0 >= 4
}
fn full(s: Size) -> u32 {
    [1, 2, 4, 4][s as usize]
}
/// Whether the constant fits one byte, seen at the size of the operation.
fn is_byte(s: Size, v: i32) -> bool {
    if s == W { v as i16 as i8 as i16 == v as i16 } else { v as i8 as i32 == v }
}
#[inline(always)]
fn alu_imm(_: Alu, s: Size, v: i32) -> (Code, u32) {
    if s == B {
        (Code(0x80), 1)
    } else if is_byte(s, v) {
        (Code(0x83), 1)
    } else {
        (Code(0x81), full(s))
    }
}
fn imul_imm(s: Size, v: i32) -> (Code, u32) {
    debug_assert!(s != B);
    if is_byte(s, v) { (Code(0x6b), 1) } else { (Code(0x69), full(s)) }
}
fn extend(signed: Option<Size>, from: Size) -> Code {
    debug_assert!(signed.is_none_or(|to| to >= D && to > from));
    Code(match (from, signed) {
        (B, None) => P0F | 0xb6,
        (W, None) => P0F | 0xb7,
        (B, _) => P0F | 0xbe,
        (W, _) => P0F | 0xbf,
        _ => 0x63,
    })
}
