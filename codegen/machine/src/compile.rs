//! A final body becomes x86-64 code: one walk to find out what is needed where, one walk that gives out registers and writes.
//!
//! A value is in a register, in its home (a place in the frame that nothing else ever uses), or both. It never changes, so a home
//! that was written once stays right. At the start of a block the places are those that the first way in had; every other way in
//! moves its values there. r11 and xmm15 are never given out: edges, copies and constants use them.
#[path = "seats.rs"]
mod seats;

use crate::x64::{Cond as Cc, *};
use form::vector::{LIST, Needs, Shape};
use form::{Arg, Atomic, Body, Change, Cond, Const, Conv, How, Inst, Kind, Mem as Bits, Op, Ref, Sig, Sym, Ty, VARIADIC, order};

pub const LIB: u32 = 0xffff_ff00;
/// Functions that the code calls by itself; `LIB` + index is the number in a relocation.
pub const LIBS: [&str; 5] = ["memcpy", "memmove", "memset", "_Unwind_Resume", "__tls_get_addr"];

/// Constants behind the function's own code: `POOL` + index in a relocation, until `end` fills in the distance.
const POOL: u32 = 0xfffe_0000;
/// The same for tables of places to jump to, counted in entries of four bytes.
const TABLE: u32 = 0xfffd_0000;

pub type Refusal = &'static str;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Row {
    pub start: u32,
    pub end: u32,
    /// Where the exception continues, and whether that block catches it.
    pub pad: Option<(u32, bool)>,
}
/// A change of the frame, for unwinding: from `at` on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Frame {
    /// Bytes from rsp to the caller's frame.
    Size(u32),
    /// The same, but from this register; its number is DWARF's.
    Base(u8, u32),
    /// A register of the caller, that far below its frame. The number is DWARF's.
    Saved(u8, u32),
    Remember,
    Restore,
}

const NONE: u32 = u32::MAX;
/// Owner of a register that an instruction uses only for itself.
const TEMP: u32 = u32::MAX - 1;
const NO: u8 = 255;
const R11: Reg = Reg(11);
#[cfg(not(target_os = "windows"))]
const SCRATCH_XMM: Xmm = Xmm(15);
#[cfg(target_os = "windows")]
const SCRATCH_XMM: Xmm = Xmm(4);
const SCRATCH_REG: u8 = 16 + SCRATCH_XMM.0;
/// Registers 0 to 15 are whole numbers, 16 to 31 xmm.
const INTS: u32 = 0xffff & !(1 << 4) & !(1 << 11);
#[cfg(not(target_os = "windows"))]
const FLOATS: u32 = 0x7fff << 16;
#[cfg(target_os = "windows")]
const FLOATS: u32 = 0xf << 16;
#[cfg(not(target_os = "windows"))]
pub(crate) const KEPT: u32 = 1 << 3 | 1 << 5 | 0xf << 12;
#[cfg(target_os = "windows")]
pub(crate) const KEPT: u32 = 1 << 3 | 1 << 5 | 1 << 6 | 1 << 7 | 0xf << 12;
#[cfg(not(target_os = "windows"))]
const ARGS: [u8; 6] = [7, 6, 2, 1, 8, 9];
#[cfg(target_os = "windows")]
const ARGS: [u8; 4] = [1, 2, 8, 9];
const RSP_BASE: Reg = RSP;
/// Room for the longest epilogue: add, pops, ret.
#[cfg(not(target_os = "windows"))]
const EPILOGUE: u32 = 18;
#[cfg(target_os = "windows")]
const EPILOGUE: u32 = 32;
const PROLOGUE: u32 = 64;
/// Stands for a distance that is known only once the frame is.
const LATER: i32 = 0x7000_0000;
/// With `tight`, homes count from here in steps of 16 until `lay_out`; `OBJECT` with their number names them in an address, a
/// slot has its number and one, and the caller's part of the frame is `CALLER`.
const HOMES: u32 = 1 << 30;
const OBJECT: u32 = 1 << 31;
const CALLER: u32 = OBJECT - 1;
/// So many objects look for a place beside others; the rest is put behind them.
const SHARERS: usize = 600;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Loc {
    reg: u8,
    home: bool,
}
const NOWHERE: Loc = Loc { reg: NO, home: false };

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    Reg(u8),
    /// Offset from rsp.
    Stack(u32),
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Src {
    At(Place),
    /// A constant or an address, made anew.
    Make(Ref),
}
/// Places as one number: comparing them is most of the work with moves.
#[derive(Clone, Copy, Debug)]
struct Move {
    to: u32,
    /// `NONE` for something made anew.
    from: u32,
    make: Ref,
    ty: Ty,
}
impl Move {
    fn new(to: Place, from: Src, ty: Ty) -> Move {
        match from {
            Src::At(p) => Move { to: to.pack(), from: p.pack(), make: Ref(0), ty },
            Src::Make(r) => Move { to: to.pack(), from: NONE, make: r, ty },
        }
    }
}
impl Place {
    fn pack(self) -> u32 {
        match self {
            Place::Reg(r) => r as u32,
            Place::Stack(off) => off + 32,
        }
    }
    fn unpack(p: u32) -> Place {
        if p < 32 { Place::Reg(p as u8) } else { Place::Stack(p - 32) }
    }
}
#[derive(Clone, Copy, Debug)]
struct Entry {
    value: u32,
    loc: Loc,
}
#[derive(Clone, Copy)]
struct Stub {
    label: Label,
    to: u32,
    moves: (u32, u32),
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Where {
    Reg(u8),
    /// Offset in the area of stack arguments.
    Stack(u32),
    /// The bytes themselves.
    Bytes(u32, u32),
}

/// A part of the frame while its place is looked for: from when to when it is needed, and how often it is named.
#[derive(Clone, Copy)]
struct Object {
    name: u32,
    size: u32,
    align: u32,
    count: u32,
    from: u32,
    to: u32,
}

/// What is known about a value.
#[derive(Clone, Copy)]
struct Val {
    uses: u32,
    last: u32,
    /// Number among the values that leave their block.
    global: u32,
    /// The next reader in this block.
    next: u32,
    /// Its place in the frame.
    home: u32,
    reads: u32,
    count: u32,
    loc: Loc,
    skip: u8,
    marks: u8,
}
const VAL: Val = Val { uses: 0, last: 0, global: NONE, next: NONE, home: NONE, reads: 0, count: 0, loc: NOWHERE, skip: 0, marks: 0 };
/// Its second result is wanted.
const KEEP: u8 = 1;
/// Somebody reads it other than as an address.
const OTHER: u8 = 2;
/// Its only reader could take it in.
const WANTED: u8 = 4;
const GLOBAL: u8 = 8;
/// The address of a slot at a fixed place in the frame.
const FIXED: u8 = 16;
/// The bits of its register above its width are zero.
const CLEAN: u8 = 32;

#[derive(Clone, Copy)]
struct Blk {
    ways_in: u32,
    loop_end: u32,
    /// The last block that leads back to this one, 0 for none.
    turns: u32,
    ways: (u32, u32),
    needs: (u32, u32),
    first_global: u32,
    entry: (u32, u32),
    label: Label,
    seen: u8,
}
/// `Blk::seen` once its code is there.
const WRITTEN: u8 = 3;
const BLK: Blk = Blk { ways_in: 0, loop_end: 0, turns: 0, ways: (0, 0), needs: (0, 0), first_global: 0, entry: (NONE, 0), label: Label(0), seen: 0 };

/// An instruction that makes no code of its own.
const DEAD: u8 = 1;
/// Taken in by those who use it.
const JOINED: u8 = 2;
/// Makes no code: a mark, a second result, the address of a slot in the frame.
const SILENT: u8 = 4;

/// One direct variable value in a general-purpose register, within a single block.
#[derive(Clone, Copy)]
pub struct RegisterRange {
    pub watch: u32,
    pub register: u8,
    pub start: u32,
    pub end: u32,
}

#[derive(Default)]
pub struct Compiler {
    pub asm: Asm,
    /// The frame is ordered by how often its parts are named, and values that never live together share a place. For optimized
    /// bodies: it costs time.
    pub tight: bool,
    /// With `tight`: slots share places too, by their marks `live` and `dead`, which then have to be right.
    pub share_slots: bool,
    /// With `tight`: leaves equal tails as they are.
    pub loose_tails: bool,
    /// Where blocks begin in the code, and whether they are in a loop.
    hot: Vec<(u32, bool)>,
    cuts: Vec<crate::x64::Cut>,
    #[cfg(feature = "check")]
    pub keep_loose: bool,
    /// The code before tails were merged, and its calls with their landing pads.
    #[cfg(feature = "check")]
    loose: Option<(Asm, Vec<(u32, u32, Option<(Label, bool)>)>)>,
    pub rows: Vec<Row>,
    pub frame: Vec<(u32, Frame)>,
    /// (offset, place) where the source line changes.
    pub lines: Vec<(u32, u32)>,
    pub registers: Vec<RegisterRange>,
    /// For `follow`.
    #[cfg(feature = "check")]
    pub marks: Vec<(u32, crate::follow::Mark)>,

    v: Vec<Val>,
    bl: Vec<Blk>,
    globals: Vec<u32>,
    live: Vec<u64>,
    out: Vec<u64>,
    words: usize,
    order: Vec<u32>,
    left_in: Vec<u32>,
    open: Vec<u32>,
    unlikely: Vec<u32>,
    calls: Vec<u32>,
    /// Instructions that need certain registers for themselves, in order, and which.
    fixes: Vec<(u32, u32)>,
    /// Blocks that each block leads to.
    ways: Vec<u32>,
    /// What each instruction reads, one after the other, and next to it where the same value is read next in its block.
    reads: Vec<u32>,
    ahead: Vec<u32>,
    /// Values that a block reads and does not define, with the first reader.
    needs: Vec<(u32, u32)>,
    /// The part of `reads` that belongs to the present instruction.
    here: (u32, u32),

    at: [u32; 32],
    /// Registers without an owner, and those that an instruction uses only for itself.
    empty: u32,
    temps: u32,
    touched: Vec<u32>,
    pinned: u32,
    used_kept: u32,
    ints: u32,
    pub slot_at: Vec<u32>,
    /// Where the function's code ends and its constants and tables begin.
    pub code_end: u32,
    /// Where the tables lead, one after the other, each entry with the number of its table's first one.
    tables: Vec<(Label, u32)>,
    pool: Vec<u64>,
    /// The last instruction made no code, so its result has the upper bits of what it was made from.
    kept: bool,
    frame_end: u32,
    va_list: u32,
    /// With `tight`: whose home each is, and what `lay_out` needs: the first position of each block and its predecessors' ends.
    homed: Vec<u32>,
    first: Vec<(u32, u32, u32)>,
    objects: Vec<Object>,
    slot_open: Vec<u64>,
    placed: Vec<(u32, u32, u32, u32)>,
    seats: seats::Seats,
    /// Whether `seats` says something about this function, and which registers are seats in what is left of this block.
    seated: bool,
    reserved: u32,
    /// Constants and addresses that registers without an owner still hold, for values made by `get`: which registers, and what.
    remains: u32,
    /// The function has values of 32 bytes, so the upper halves of the registers are in use.
    long: bool,
    left: [(u32, u64); 32],
    /// The last comparison that became a value, and its condition.
    fresh_flags: (u32, Option<Cc>),
    /// The addition whose carry is in the flags, if `holds_flags`.
    fresh_sum: u32,
    /// A slot wants 16 bytes, even if it has no size.
    aligned: bool,
    spare: u32,

    entries: Vec<Entry>,
    moves: Vec<Move>,
    stubs: Vec<Stub>,
    later: Vec<Move>,
    given: Vec<(Where, Arg)>,
    /// For short pieces of code that are copied to their place.
    small: Asm,
    shifts: Vec<(u32, u32)>,
    epilogues: Vec<u32>,
    patches: Vec<(u32, u32)>,
    pads: Vec<(u32, u32, Option<(Label, bool)>)>,
    now: u32,
    block: usize,
    from: u32,
}

/// What the function has to know of its unit.
pub struct Unit<'a> {
    /// Whether the symbol is defined in the same linked file for sure, so that its address needs no table.
    pub is_local: &'a dyn Fn(u64) -> bool,
}

/// Bytes of a value's home.
pub(crate) fn room(t: Ty) -> u32 {
    match t { Ty::V256 => 32, Ty::V128 => 16, _ => 8 }
}
fn is_float(t: Ty) -> bool {
    matches!(t, Ty::F32 | Ty::F64 | Ty::V128 | Ty::V256)
}
fn size(t: Ty) -> Size {
    match t {
        Ty::I8 => Size::B,
        Ty::I16 => Size::W,
        Ty::I32 => Size::D,
        _ => Size::Q,
    }
}
/// The size for arithmetic whose upper bits nobody reads.
fn wide(t: Ty) -> Size {
    size(t).max(Size::D)
}
fn bits_of(t: Ty) -> u32 {
    8 << size(t) as u32
}
fn cut(v: u64, t: Ty) -> i64 {
    let s = 64 - bits_of(t);
    ((v << s) as i64) >> s
}
/// What a register holds that got this constant.
fn in_register(v: u64, t: Ty) -> u64 {
    let v = cut(v, t);
    if size(t) == Size::Q { v as u64 } else { v as u32 as u64 }
}
fn lowest(mask: u32) -> u8 {
    mask.trailing_zeros() as u8
}
fn bits(mut mask: u32) -> impl Iterator<Item = u8> {
    std::iter::from_fn(move || {
        let r = lowest(mask);
        mask &= mask.wrapping_sub(1);
        (r < 32).then_some(r)
    })
}
fn ones(mut mask: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let r = mask.trailing_zeros() as usize;
        mask &= mask.wrapping_sub(1);
        (r < 64).then_some(r)
    })
}
fn int_cond(c: Cond) -> Cc {
    match c {
        Cond::Eq => Cc::E,
        Cond::Ne => Cc::Ne,
        Cond::ULt => Cc::B,
        Cond::ULe => Cc::Be,
        Cond::UGt => Cc::A,
        Cond::UGe => Cc::Ae,
        Cond::SLt => Cc::L,
        Cond::SLe => Cc::Le,
        Cond::SGt => Cc::G,
        _ => Cc::Ge,
    }
}
fn swapped(c: Cond) -> Cond {
    match c {
        Cond::ULt => Cond::UGt,
        Cond::ULe => Cond::UGe,
        Cond::UGt => Cond::ULt,
        Cond::UGe => Cond::ULe,
        Cond::SLt => Cond::SGt,
        Cond::SLe => Cond::SGe,
        Cond::SGt => Cond::SLt,
        Cond::SGe => Cond::SLe,
        c => c,
    }
}
/// How to answer a comparison of floats: whether the operands change places, the conditions that must all hold, and whether that is
/// then turned round.
fn float_cond(c: Cond) -> (bool, [Option<Cc>; 2], bool) {
    let one = |s, c| (s, [Some(c), None], false);
    match c {
        Cond::OEq => (false, [Some(Cc::E), Some(Cc::Np)], false),
        Cond::UNe => (false, [Some(Cc::E), Some(Cc::Np)], true),
        Cond::OGt => one(false, Cc::A),
        Cond::OGe => one(false, Cc::Ae),
        Cond::OLt => one(true, Cc::A),
        Cond::OLe => one(true, Cc::Ae),
        Cond::FULt => one(false, Cc::B),
        Cond::FULe => one(false, Cc::Be),
        Cond::FUGt => one(true, Cc::B),
        Cond::FUGe => one(true, Cc::Be),
        Cond::Ord => one(false, Cc::Np),
        Cond::UEq => one(false, Cc::E),
        Cond::ONe => one(false, Cc::Ne),
        _ => one(false, Cc::P),
    }
}

/// SysV AMD64, variable argument lists. The 24-byte header precedes an aligned register save area.
pub const VA_BYTES: u32 = 32 + 48 + 8 * 16;

/// RAX points at the first unnamed stack argument. Save registers before moving any named ones.
pub fn save_varargs(asm: &mut Asm, base: u32, gp: usize, fp: u32) {
    let at = |n: u32| Mem::at(RSP, (base + n) as i32);
    asm.store_i(Size::D, at(0), (gp * 8) as i32);
    asm.store_i(Size::D, at(4), (48 + fp * 16) as i32);
    asm.store(Size::Q, at(8), RAX);
    asm.lea(Size::Q, RAX, at(32));
    asm.store(Size::Q, at(16), RAX);
    for (k, r) in [RDI, RSI, RDX, RCX, Reg(8), Reg(9)].into_iter().enumerate().skip(gp) {
        asm.store(Size::Q, at(32 + k as u32 * 8), r);
    }
    for k in fp..8 {
        asm.vec_store(VecStore::MovUps, at(32 + 48 + k * 16), Xmm(k as u8));
    }
}

/// Where the arguments of a signature go; returns the bytes on the stack, and how many are in xmm registers.
#[cfg(not(target_os = "windows"))]
pub(crate) fn places(b: &Body, s: &Sig, given: &[u32], mut f: impl FnMut(usize, Where, Arg)) -> Result<(u32, u8), Refusal> {
    if !matches!(s.conv, Conv::C | Conv::Rust | Conv::SysV64) {
        return Err("another calling convention");
    }
    let (mut ints, mut floats, mut stack) = (0usize, 0u8, 0u32);
    let mut half = false;
    // Behind C's `...` an argument has the type of its value; constants there are whole numbers.
    let more = given.iter().skip(s.args as usize).map(|&r| Arg {
        ty: match Ref(r).kind() {
            Kind::Value(v) => b.insts[v as usize].result(),
            _ => Ty::I64,
        },
        how: How::Plain,
        align: 0,
        flags: 0,
        size: 0,
    });
    for (k, a) in b.sig_args(s).iter().copied().chain(more).enumerate() {
        let align = 1u32 << a.align.min(12);
        if a.how == How::Stack {
            if align > 16 {
                return Err("an argument on the stack with more than 16 bytes alignment");
            }
            stack = stack.next_multiple_of(align.max(8));
            f(k, Where::Bytes(stack, a.size), a);
            stack += a.size.next_multiple_of(8);
        } else if a.ty == Ty::V256 {
            return Err("a vector of 32 bytes");
        } else if is_float(a.ty) {
            if floats < 8 {
                f(k, Where::Reg(16 + floats), a);
                floats += 1;
            } else {
                let n = if a.ty == Ty::V128 && a.size != 8 { 16 } else { 8 };
                stack = stack.next_multiple_of(n);
                f(k, Where::Stack(stack), a);
                stack += n;
            }
        } else {
            let first = a.ty == Ty::I64 && a.align == 4 && !half;
            if first && ints == 5 {
                // Both halves go to the stack. The last register stays free for a later argument.
                half = true;
                stack = stack.next_multiple_of(16);
                f(k, Where::Stack(stack), a);
                stack += 8;
                continue;
            }
            if first && ints >= 6 {
                stack = stack.next_multiple_of(16);
            }
            if half || ints >= 6 {
                f(k, Where::Stack(stack), a);
                stack += 8;
            } else {
                f(k, Where::Reg(ARGS[ints]), a);
                ints += 1;
            }
            half = false;
        }
    }
    Ok((stack, floats))
}

/// Win64: each argument position 0..3 is a register (integer or float by its type), then the caller's shadow
/// space of 32 bytes and stack arguments.
#[cfg(target_os = "windows")]
pub(crate) fn places(b: &Body, s: &Sig, _given: &[u32], mut f: impl FnMut(usize, Where, Arg)) -> Result<(u32, u8), Refusal> {
    if !matches!(s.conv, Conv::C | Conv::Rust | Conv::Win64) {
        return Err("another calling convention on Windows");
    }
    if s.flags & VARIADIC != 0 {
        return Err("a variable number of arguments on Windows");
    }
    let (mut floats, mut stack) = (0u8, 32u32);
    for (k, a) in b.sig_args(s).iter().copied().enumerate() {
        if matches!(a.ty, Ty::V128 | Ty::V256) {
            return Err("a vector in a signature on Windows");
        }
        if a.how == How::Stack {
            if a.align > 4 {
                return Err("an argument on the stack with more than 16 bytes alignment");
            }
            let align = (1u32 << a.align).max(8);
            stack = stack.next_multiple_of(align);
            f(k, Where::Bytes(stack, a.size), a);
            stack += a.size.next_multiple_of(8);
        } else if k < 4 {
            if is_float(a.ty) {
                floats += 1;
                f(k, Where::Reg(16 + k as u8), a);
            } else {
                f(k, Where::Reg(ARGS[k]), a);
            }
        } else {
            if is_float(a.ty) {
                floats += 1;
            }
            if a.align >= 4 {
                stack = stack.next_multiple_of(16);
            }
            f(k, Where::Stack(stack), a);
            stack += 8;
        }
    }
    Ok((stack, floats))
}
fn result_places(b: &Body, s: &Sig) -> [u8; 2] {
    let (mut int, mut float) = ([0u8, 2].into_iter(), [16u8, 17].into_iter());
    let mut r = [NO; 2];
    for (k, a) in b.sig_results(s).iter().take(2).enumerate() {
        r[k] = if is_float(a.ty) { float.next().unwrap() } else { int.next().unwrap() };
    }
    r
}

pub(crate) fn given_to<'a>(b: &'a Body, i: &Inst) -> &'a [u32] {
    let l = b.list(i.c);
    if i.op == Op::Invoke { &l[1..1 + l[0] as usize] } else { l }
}

struct Address {
    base: Ref,
    index: Option<(Ref, u8)>,
    far: i32,
}

impl Compiler {
    /// Appends the function to `asm`. Its code begins at the returned offset; rows, frame and lines count from there.
    pub fn compile(&mut self, b: &Body, u: &Unit) -> Result<u32, Refusal> {
        let (start, relocs) = (self.asm.len(), self.asm.relocs.len());
        let r = self.function(b, u, start, relocs);
        if r.is_err() {
            self.asm.undo(start, relocs);
        }
        r
    }

    /// Follows every value through the function that `compile` just made; `begin` is what it returned, `relocs` the number of
    /// relocations before.
    #[cfg(feature = "check")]
    pub fn check(&self, b: &Body, begin: u32, relocs: usize) -> Result<crate::follow::Count, String> {
        let mut slots: Vec<(u32, u32)> = b.slots.iter().zip(&self.slot_at).map(|(s, &at)| if let (Const::Bits(n), Const::Bits(a)) = (s.size, s.align) { (at, at + n as u32 + if a > 16 { a as u32 - 16 } else { 0 }) } else { (at, at) }).collect();
        if self.tight {
            // A slot that nobody names has no place.
            slots.iter_mut().enumerate().filter(|(k, _)| self.objects.iter().all(|x| x.name as usize != *k)).for_each(|(_, s)| *s = (0, 0));
        }
        let tables: Vec<u32> = self.tables.iter().map(|t| t.1).collect();
        let f = crate::follow::Finished {
            code: &self.asm.code[begin as usize..],
            relocs: &self.asm.relocs[relocs..],
            start: begin,
            marks: &self.marks,
            rows: &self.rows,
            frame: &self.frame,
            slots: &slots,
            slot_at: &self.slot_at,
            tables: &tables,
        };
        crate::follow::follow(b, &f, &|s| global(b, s))
    }

    /// Whether merging tails left the function that `compile` made last as it was: against the code as it stood before, which `keep_loose`
    /// keeps, step by step. Nothing to do where nothing was merged.
    #[cfg(feature = "check")]
    pub fn check_merged(&mut self, begin: u32, relocs: usize) -> Result<(), String> {
        let Some((mut asm, pads)) = self.loose.take() else { return Ok(()) };
        let mut shifts = vec![(0, 0)];
        let start = self.from;
        asm.finish_at(start, begin, 0, |at, by| shifts.push((at, by)));
        let new = |at: u32| at - shifts[shifts.partition_point(|s| s.0 <= at) - 1].1 - begin;
        let rows: Vec<Row> = pads.iter().map(|&(a, z, pad)| Row { start: new(a), end: new(z), pad: pad.map(|(l, c)| (asm.at(l) - begin, c)) }).collect();
        let end = asm.len();
        asm.behind(0, &self.pool, &self.tables);
        let one = crate::follow::Code { code: &asm.code[begin as usize..], end: end - begin, relocs: &asm.relocs, start: begin, rows: &rows };
        let two = crate::follow::Code { code: &self.asm.code[begin as usize..], end: self.code_end - begin, relocs: &self.asm.relocs[relocs..], start: begin, rows: &self.rows };
        let tables: Vec<u32> = self.tables.iter().map(|t| t.1).collect();
        crate::follow::same(&one, &two, &tables)
    }

    /// `check` for the function without merged tails, made anew, and then both step by step: they must do the same.
    #[cfg(feature = "check")]
    pub fn check_both(&self, b: &Body, u: &Unit, begin: u32, relocs: usize) -> Result<crate::follow::Count, String> {
        if !self.tight || self.loose_tails {
            return self.check(b, begin, relocs);
        }
        // A second compile also replaces line, frame and landing pad offsets. Keep them with their own code.
        let mut loose = Self { tight: true, share_slots: self.share_slots, loose_tails: true, ..Self::default() };
        let from = loose.compile(b, u).map_err(|e| format!("only with merged tails: {e}"))?;
        let count = loose.check(b, from, 0)?;
        let one = crate::follow::Code { code: &loose.asm.code[from as usize..], end: loose.code_end - from, relocs: &loose.asm.relocs, start: from, rows: &loose.rows };
        let two = crate::follow::Code { code: &self.asm.code[begin as usize..], end: self.code_end - begin, relocs: &self.asm.relocs[relocs..], start: begin, rows: &self.rows };
        let tables: Vec<u32> = self.tables.iter().map(|t| t.1).collect();
        crate::follow::same(&one, &two, &tables).map(|_| count)
    }

    fn function(&mut self, b: &Body, u: &Unit, start: u32, relocs: usize) -> Result<u32, Refusal> {
        self.look(b)?;
        let flags = b.sigs[0].flags;
        self.ints = if flags & (form::FRAME_POINTER | form::NON_LEAF_FRAME_POINTER) != 0 { INTS & !(1 << RBP.0) } else { INTS };
        self.seated = false;
        self.reserved = 0;
        (self.fresh_flags, self.fresh_sum) = ((NONE, None), NONE);
        self.hot.clear();
        self.cuts.clear();
        if self.tight {
            self.find_seats(b);
        }
        self.begin(b)?;
        self.asm.forget_labels();
        self.from = start;
        self.asm.nop(PROLOGUE);
        self.asm.track = self.tight && !self.loose_tails;
        for k in &mut self.bl {
            k.label = self.asm.label();
        }
        self.arguments(b)?;
        if self.seated {
            self.sit_down(b, u);
        }
        for k in 0..self.order.len() {
            let after = self.order.get(k + 1).copied().unwrap_or(NONE);
            self.one_block(b, u, self.order[k] as usize, after, k == 0)?;
        }
        for k in 0..self.stubs.len() {
            let s = self.stubs[k];
            self.hot.push((self.asm.len(), !self.seated || self.seats.often[s.to as usize] > 1.0));
            self.asm.place(s.label);
            self.moves.clear();
            self.moves.extend_from_slice(&self.later[s.moves.0 as usize..s.moves.1 as usize]);
            self.make_moves(b, u);
            self.asm.jmp(self.bl[s.to as usize].label);
        }
        if self.tight {
            self.lay_out(b);
        }
        let fp = flags & form::FRAME_POINTER != 0 || flags & form::NON_LEAF_FRAME_POINTER != 0 && !self.pads.is_empty();
        self.end(start, relocs, fp)
    }

    // The first walk.

    fn look(&mut self, b: &Body) -> Result<(), Refusal> {
        for s in &b.slots {
            let (Const::Bits(size), Const::Bits(align)) = (s.size, s.align) else { return Err("a template") };
            if size.max(align) > 1 << 24 {
                return Err("a slot with size or alignment over 16 MiB");
            }
        }
        let blocks = b.blocks.len();
        self.v.clear();
        self.v.resize(b.insts.len(), VAL);
        self.bl.clear();
        self.bl.resize(blocks, BLK);
        self.calls.clear();
        self.fixes.clear();
        self.ways.clear();
        let loops = self.count(b);
        if self.bl[0].ways_in > 0 {
            return Err("a jump to the first block");
        }
        self.list_reads(b);
        self.words = self.globals.len().div_ceil(64);
        if self.words * blocks > 1 << 24 {
            return Err("too many values and blocks");
        }
        self.live.clear();
        self.live.resize(self.words * blocks, 0);
        self.out.clear();
        self.out.resize(self.words, 0);
        if self.words > 0 {
            self.find_live(loops);
        }
        // Hot blocks first. A block follows only after one that leads to it.
        self.order.clear();
        if self.tight {
            self.line_up(b);
            return Ok(());
        }
        self.bl[0].seen = 1;
        for cold in [false, true] {
            loop {
                let before = self.order.len();
                for k in 0..blocks {
                    if self.bl[k].seen == 1 && (cold || b.blocks[k].cold == 0) {
                        self.bl[k].seen = 2;
                        self.order.push(k as u32);
                        for w in self.bl[k].ways.0..self.bl[k].ways.1 {
                            let to = &mut self.bl[self.ways[w as usize] as usize].seen;
                            *to = (*to).max(1);
                        }
                    }
                }
                if self.order.len() == before || !loops {
                    break;
                }
            }
        }
        Ok(())
    }

    /// The order of the blocks for `tight`: each is followed, if possible, by one that it leads to and that nothing else has yet to
    /// lead to, so that few jumps are left.
    fn line_up(&mut self, b: &Body) {
        let blocks = b.blocks.len();
        // Ways in from blocks further to the front that are not written yet.
        let mut left = std::mem::take(&mut self.left_in);
        left.clear();
        left.resize(blocks, 0);
        for k in 0..blocks {
            for &to in &self.ways[self.bl[k].ways.0 as usize..self.bl[k].ways.1 as usize] {
                left[to as usize] += (to as usize > k && b.blocks[k].cold <= b.blocks[to as usize].cold) as u32;
            }
        }
        let mut open = std::mem::take(&mut self.open);
        open.clear();
        // The unlikely blocks wait here until all others have their place.
        let mut later = std::mem::take(&mut self.unlikely);
        if b.blocks[0].cold == 0 { &mut open } else { &mut later }.push(0);
        for cold in [false, true] {
            let mut last = NONE;
            open.append(&mut later);
            loop {
                let may = |c: &Self, k: u32| c.bl[k as usize].seen != 2 && (cold || b.blocks[k as usize].cold == 0);
                let mut next = NONE;
                if last != NONE {
                    let own = self.bl[last as usize];
                    let ways = &self.ways[own.ways.0 as usize..own.ways.1 as usize];
                    let same = |k: u32| own.loop_end != 0 && self.bl[k as usize].loop_end == own.loop_end;
                    next = ways.iter().copied().filter(|&k| may(self, k) && left[k as usize] == 0).max_by_key(|&k| same(k)).unwrap_or(NONE);
                }
                if next == NONE {
                    while open.last().is_some_and(|&k| self.bl[k as usize].seen == 2) {
                        open.pop();
                    }
                    let (mut seen, mut gone) = (0, 0);
                    for &k in open.iter().rev() {
                        if self.bl[k as usize].seen == 2 {
                            gone += 1;
                            continue;
                        }
                        if left[k as usize] == 0 {
                            next = k;
                            break;
                        }
                        next = next.min(k);
                        seen += 1;
                        if seen == 32 {
                            break;
                        }
                    }
                    if gone > 32 {
                        open.retain(|&k| self.bl[k as usize].seen != 2);
                    }
                }
                if next == NONE {
                    break;
                }
                self.bl[next as usize].seen = 2;
                self.order.push(next);
                for w in (self.bl[next as usize].ways.0..self.bl[next as usize].ways.1).rev() {
                    let to = self.ways[w as usize];
                    left[to as usize] -= (to > next && b.blocks[next as usize].cold <= b.blocks[to as usize].cold) as u32;
                    if self.bl[to as usize].seen != 2 {
                        let list = if cold || b.blocks[to as usize].cold == 0 { &mut open } else { &mut later };
                        list.push(to);
                    }
                }
                last = next;
            }
        }
        (self.left_in, self.open, self.unlikely) = (left, open, later);
    }

    /// Backward over everything: how often each value is read and by whom last, what is dead, what its reader takes in, and the
    /// ways between blocks. Whoever is read only by the dead is dead as well. Says whether there are loops.
    fn count(&mut self, b: &Body) -> bool {
        let mut loops = false;
        let tight = self.tight;
        let v = &mut self.v[..b.insts.len()];
        for (k, block) in b.blocks.iter().enumerate().rev() {
            for n in (block.start..block.end).rev() {
                let i = &b.insts[n as usize];
                let own = v[n as usize];
                if own.uses == 0 && !i.op.acts() && own.marks & KEEP == 0 && !(i.op == Op::Load && i.aux & (Bits::ORDER | Bits::VOLATILE) != 0) {
                    v[n as usize].skip = DEAD;
                    continue;
                }
                let mut add = |r: Ref, how: u8| {
                    if let Kind::Value(x) = r.kind() {
                        let x = &mut v[x as usize];
                        // The first reader that is seen is the last one.
                        if x.uses == 0 {
                            x.last = n;
                        }
                        x.uses += 1;
                        x.marks |= how;
                    }
                };
                match i.op {
                    Op::Second => {
                        v[n as usize].skip = if own.uses == 1 && own.marks & WANTED != 0 { JOINED } else { SILENT };
                        if let Kind::Value(x) = i.a.kind() {
                            v[x as usize].marks |= KEEP;
                        }
                        continue;
                    }
                    Op::SlotAddr => {
                        if fixed_slot(b, n) {
                            v[n as usize].marks |= FIXED;
                            v[n as usize].skip = SILENT;
                        }
                        continue;
                    }
                    Op::Param => continue,
                    Op::Watch | Op::Live | Op::Dead => {
                        v[n as usize].skip = SILENT;
                        continue;
                    }
                    Op::Load => add(i.a, if reaches(b, i) { 0 } else { OTHER }),
                    Op::Store => {
                        add(i.a, if reaches(b, i) { 0 } else { OTHER });
                        add(i.b, OTHER);
                    }
                    Op::Offset => {
                        if own.marks & OTHER == 0 && i.aux < 4 && far_of(b, i).is_some() {
                            v[n as usize].skip = JOINED;
                        }
                        let mut add = |r: Ref| {
                            if let Kind::Value(x) = r.kind() {
                                let x = &mut v[x as usize];
                                if x.uses == 0 {
                                    x.last = n;
                                }
                                x.uses += 1;
                                x.marks |= OTHER;
                            }
                        };
                        add(i.a);
                        add(i.b);
                    }
                    Op::Cmp if own.uses == 1 && own.marks & WANTED != 0 => {
                        v[n as usize].skip = JOINED;
                        let mut add = |r: Ref| {
                            if let Kind::Value(x) = r.kind() {
                                let x = &mut v[x as usize];
                                if x.uses == 0 {
                                    x.last = n;
                                }
                                x.uses += 1;
                                x.marks |= OTHER;
                            }
                        };
                        add(i.a);
                        add(i.b);
                    }
                    Op::ZExt | Op::Shl | Op::Mul if own.uses == 1 && own.marks & WANTED != 0 => {
                        add(i.a, OTHER);
                        v[n as usize].skip = JOINED;
                    }
                    _ => {
                        let [x, y, z] = i.op.operands();
                        if x {
                            add(i.a, if tight && moves_from(b, i, i.a) { 0 } else { OTHER });
                        }
                        if y {
                            add(i.b, if tight && i.op == Op::Copy && moves_from(b, i, i.b) { 0 } else { OTHER });
                        }
                        if z {
                            add(Ref(i.c), OTHER);
                        }
                        if i.op.has_list() {
                            let l = b.list(i.c);
                            b.list_operands(i, |k| add(Ref(l[k]), OTHER));
                        }
                        if i.op == Op::Return
                            && let Some(r) = large_result(b)
                        {
                            add(r, OTHER);
                        }
                        if matches!(i.op, Op::Call | Op::Invoke | Op::Copy | Op::Set) || i.op == Op::ThreadAddr && i.aux != form::TLS_INITIAL_EXEC {
                            self.calls.push(n);
                        }
                        let fixed = match i.op {
                            Op::UDiv | Op::SDiv | Op::URem | Op::SRem if number(b, i.b).is_none() => 1 | 1 << 2,
                            Op::MulWide | Op::DivRem => 1 | 1 << 2,
                            Op::Shl | Op::LShr | Op::AShr | Op::RotL | Op::RotR if number(b, i.b).is_none() => 1 << 1,
                            Op::CmpXchg | Op::Rmw => 1,
                            _ => 0,
                        };
                        if tight && fixed != 0 {
                            self.fixes.push((n, fixed));
                        }
                        if matches!(i.op, Op::Branch | Op::Select)
                            && let Kind::Value(x) = i.a.kind()
                            && x >= block.start
                        {
                            let c = &b.insts[x as usize];
                            let flags = c.op == Op::Second && x + 1 == n && i.op == Op::Branch && (matches!(b.insts[x as usize - 1].op, Op::AddO | Op::SubO | Op::MulO) || tight && matches!(b.insts[x as usize - 1].op, Op::AddC | Op::SubB | Op::CmpXchg));
                            let compare = c.op == Op::Cmp && (i.op == Op::Branch || !is_float(c.ty) && !is_float(i.ty));
                            if flags || compare {
                                v[x as usize].marks |= WANTED;
                            }
                        }
                        if tight && matches!(i.op, Op::Add | Op::Sub | Op::Or)
                            && let Some(x) = takes_in(b, n, block.start)
                        {
                            v[x as usize].marks |= WANTED;
                        }
                        if tight && carries_on(b, n, block.start) {
                            v[n as usize - 1].marks |= WANTED;
                        }
                    }
                }
            }
            let (ways, bl) = (&mut self.ways, &mut self.bl);
            let first = ways.len() as u32;
            let last = &b.insts[block.end as usize - 1];
            // Where a branch never goes there is no way, or a block that nothing reaches would settle the places of values for others.
            let (mut way, only) = (0, settled(b, last));
            b.edges(last, |to, _, _, _| {
                way += 1;
                if only.is_some_and(|x| x != way) {
                    return;
                }
                ways.push(to);
                bl[to as usize].ways_in += 1;
                if to as usize <= k {
                    loops = true;
                    bl[to as usize..=k].iter_mut().for_each(|x| x.loop_end = block.end);
                    bl[to as usize].turns = bl[to as usize].turns.max(k as u32);
                }
            });
            bl[k].ways = (first, ways.len() as u32);
        }
        self.calls.reverse();
        self.fixes.reverse();
        loops
    }

    /// Backward again, now that it is known who takes in whom: the flat list of what each instruction reads, and what each block
    /// needs from others.
    fn list_reads(&mut self, b: &Body) {
        self.reads.clear();
        self.ahead.clear();
        self.needs.clear();
        self.globals.clear();
        let (v, reads, ahead, needs) = (&mut self.v[..b.insts.len()], &mut self.reads, &mut self.ahead, &mut self.needs);
        for (k, block) in b.blocks.iter().enumerate().rev() {
            let first_need = needs.len();
            for n in (block.start..block.end).rev() {
                if v[n as usize].marks & GLOBAL != 0 {
                    self.globals.push(n);
                }
                let i = &b.insts[n as usize];
                if v[n as usize].skip != 0 || i.op == Op::Param {
                    continue;
                }
                let first = reads.len();
                let mut add = |r: Ref| {
                    let mut leaf = |r: Ref| {
                        if let Kind::Value(x) = r.kind()
                            && v[x as usize].marks & FIXED == 0
                        {
                            reads.push(x);
                        }
                    };
                    let Kind::Value(x) = r.kind() else { return };
                    if v[x as usize].skip != JOINED {
                        return leaf(r);
                    }
                    let x = &b.insts[x as usize];
                    if x.op != Op::Second {
                        leaf(x.a);
                        leaf(x.b);
                    }
                };
                let [x, y, z] = i.op.operands();
                if x {
                    add(i.a);
                }
                if y {
                    add(i.b);
                }
                if z {
                    add(Ref(i.c));
                }
                if i.op.has_list() {
                    let l = b.list(i.c);
                    b.list_operands(i, |k| add(Ref(l[k])));
                }
                if i.op == Op::Return
                    && let Some(r) = large_result(b)
                {
                    add(r);
                }
                ahead.resize(reads.len(), NONE);
                for j in (first..reads.len()).rev() {
                    let r = reads[j];
                    let x = &mut v[r as usize];
                    if r < block.start && x.next == NONE {
                        needs.push((r, NONE));
                        x.marks |= GLOBAL;
                    }
                    ahead[j] = x.next;
                    x.next = n;
                    // Whoever takes in the last reader reads later.
                    x.last = x.last.max(n);
                }
                let own = &mut v[n as usize];
                (own.reads, own.count) = (first as u32, (reads.len() - first) as u32);
            }
            for x in &mut needs[first_need..] {
                x.1 = std::mem::replace(&mut v[x.0 as usize].next, NONE);
            }
            self.bl[k].needs = (first_need as u32, needs.len() as u32);
            self.bl[k].first_global = self.globals.len() as u32;
        }
        // Numbered in the order of the values.
        self.globals.reverse();
        for (g, &x) in self.globals.iter().enumerate() {
            v[x as usize].global = g as u32;
        }
        let all = self.globals.len() as u32;
        self.bl.iter_mut().for_each(|x| x.first_global = all - x.first_global);
    }

    fn find_live(&mut self, loops: bool) {
        let words = self.words;
        for k in 0..self.bl.len() {
            for n in self.bl[k].needs.0..self.bl[k].needs.1 {
                let g = self.v[self.needs[n as usize].0 as usize].global as usize;
                self.live[k * words + g / 64] |= 1 << (g % 64);
            }
        }
        loop {
            let mut changed = false;
            for k in (0..self.bl.len()).rev() {
                self.live_out(k);
                let end = self.bl.get(k + 1).map_or(self.globals.len() as u32, |x| x.first_global);
                for g in self.bl[k].first_global..end {
                    self.out[g as usize / 64] &= !(1 << (g % 64));
                }
                for (l, o) in self.live[k * words..][..words].iter_mut().zip(&self.out) {
                    changed |= o & !*l != 0;
                    *l |= o;
                }
            }
            if !changed || !loops {
                break;
            }
        }
    }
    fn live_out(&mut self, k: usize) {
        if self.words == 1 {
            let ways = &self.ways[self.bl[k].ways.0 as usize..self.bl[k].ways.1 as usize];
            self.out[0] = ways.iter().fold(0, |o, &to| o | self.live[to as usize]);
            return;
        }
        self.out.fill(0);
        for w in self.bl[k].ways.0..self.bl[k].ways.1 {
            let to = self.ways[w as usize] as usize;
            for (o, l) in self.out.iter_mut().zip(&self.live[to * self.words..]) {
                *o |= l;
            }
        }
    }
    fn lives_on(&self, v: u32) -> bool {
        let g = self.v[v as usize].global;
        g != NONE && self.out[g as usize / 64] >> (g % 64) & 1 == 1
    }
    /// Whether nobody needs the value after the present instruction.
    fn is_last(&self, v: u32) -> bool {
        self.v[v as usize].next == NONE && !self.lives_on(v)
    }

    // Registers.

    fn begin(&mut self, b: &Body) -> Result<(), Refusal> {
        self.asm.vex = b.needs & Needs::Avx.bit() != 0;
        self.long = self.asm.vex && b.insts.iter().any(|i| i.ty == Ty::V256);
        if self.long && b.args.iter().any(|a| a.ty == Ty::V256) {
            return Err("a vector of 32 bytes as an argument or a result");
        }
        self.at = [NONE; 32];
        self.empty = u32::MAX;
        self.temps = 0;
        self.touched.clear();
        self.pinned = 0;
        self.remains = 0;
        self.kept = false;
        self.now = 0;
        self.used_kept = 0;
        self.rows.clear();
        self.frame.clear();
        self.lines.clear();
        self.registers.clear();
        #[cfg(feature = "check")]
        self.marks.clear();
        self.entries.clear();
        self.pool.clear();
        self.tables.clear();
        self.stubs.clear();
        self.later.clear();
        self.epilogues.clear();
        self.patches.clear();
        self.pads.clear();
        let mut out = 0;
        for i in self.calls.iter().map(|&k| &b.insts[k as usize]).filter(|i| matches!(i.op, Op::Call | Op::Invoke)) {
            let s = b.sig(i);
            // Up to six arguments all find a register.
            #[cfg(not(target_os = "windows"))]
            if s.args <= 6 && s.flags & VARIADIC == 0 && matches!(s.conv, Conv::Rust | Conv::C) && b.sig_args(s).iter().all(|a| a.how != How::Stack && a.align != 4) {
                continue;
            }
            out = out.max(places(b, s, given_to(b, i), |_, _, _| {})?.0);
        }
        #[cfg(target_os = "windows")]
        {
            // Shadow space for calls. Keeping it always also covers memcpy/memset calls that `begin` does not list.
            out = out.max(32);
        }
        let variadic = b.sigs[0].flags & VARIADIC != 0;
        if variadic {
            if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
                return Err("a function with a variable number of arguments");
            }
            self.va_list = out.next_multiple_of(16);
            out = self.va_list + VA_BYTES;
        }
        let mut end = out.next_multiple_of(16);
        self.slot_at.clear();
        self.aligned = variadic;
        for s in &b.slots {
            let (Const::Bits(size), Const::Bits(align)) = (s.size, s.align) else { unreachable!() };
            end = end.next_multiple_of(align.clamp(1, 16) as u32);
            self.aligned |= align >= 16;
            self.slot_at.push(if self.tight { 0 } else { end });
            end += size as u32 + if align > 16 { align as u32 - 16 } else { 0 };
            if end > 1 << 28 {
                return Err("a frame of more than 256 MB");
            }
        }
        self.frame_end = if self.tight { out.next_multiple_of(8) } else { end.next_multiple_of(16) };
        self.homed.clear();
        self.spare = NONE;
        Ok(())
    }
    fn home_of(&mut self, v: u32, t: Ty) -> u32 {
        if self.v[v as usize].home == NONE {
            if self.tight {
                self.v[v as usize].home = self.new_home(v);
                return self.v[v as usize].home;
            }
            let n = room(t);
            self.v[v as usize].home = self.frame_end.next_multiple_of(n.min(16));
            self.frame_end = self.v[v as usize].home + n;
        }
        self.v[v as usize].home
    }
    fn new_home(&mut self, v: u32) -> u32 {
        self.homed.push(v);
        HOMES + 16 * (self.homed.len() as u32 - 1)
    }
    fn set(&mut self, r: u8, v: u32) {
        debug_assert!(self.at[r as usize] == NONE, "register {r} is taken by {}", self.at[r as usize]);
        self.at[r as usize] = v;
        self.empty &= !(1 << r);
        self.remains &= !(1 << r);
        self.used_kept |= KEPT & 1 << r;
        if v == TEMP {
            self.temps |= 1 << r;
        } else if v < TEMP {
            self.v[v as usize].loc.reg = r;
            self.touched.push(v);
        }
    }
    fn free(&mut self, r: u8) {
        let v = self.at[r as usize];
        if v < TEMP {
            self.v[v as usize].loc.reg = NO;
        }
        self.drop(r);
    }
    fn drop(&mut self, r: u8) {
        self.at[r as usize] = NONE;
        self.empty |= 1 << r;
        self.temps &= !(1 << r);
        self.pinned &= !(1 << r);
    }
    fn drop_temps(&mut self) {
        for r in bits(self.temps) {
            self.at[r as usize] = NONE;
        }
        self.empty |= self.temps;
        self.temps = 0;
        self.pinned = 0;
    }
    fn pin(&mut self, r: u8) -> u8 {
        self.pinned |= 1 << r;
        r
    }
    fn copy_reg(&mut self, to: u8, from: u8) {
        if to >= 16 {
            self.asm.long = self.long;
            self.asm.vec_rr(Vec2::MovAps, Xmm(to - 16), Xmm(from - 16));
        } else {
            self.asm.mov_rr(Size::Q, Reg(to), Reg(from));
        }
    }
    fn stack(off: u32) -> Mem {
        match off.checked_sub(HOMES) {
            Some(k) => Mem::at(RSP_BASE, k as i32 & 15).framed(OBJECT | k / 16),
            None => Mem::at(RSP_BASE, off as i32),
        }
    }
    fn slot(&self, k: u32, far: i32) -> Option<Mem> {
        if self.tight {
            // No frame has 512 MB.
            return far.checked_add(1 << 29).map(|_| Mem::at(RSP_BASE, far).framed(k + 1));
        }
        Some(Mem::at(RSP_BASE, (self.slot_at[k as usize] as i32).checked_add(far)?))
    }
    fn to_stack(&mut self, off: u32, r: u8, t: Ty) {
        if r < 16 {
            self.asm.store(Size::Q, Self::stack(off), Reg(r))
        } else {
            self.asm.sized(t).vec_store(if room(t) > 8 { VecStore::MovUps } else { VecStore::MovSd }, Self::stack(off), Xmm(r - 16))
        }
    }
    fn from_stack(&mut self, r: u8, off: u32, t: Ty) {
        if r < 16 {
            self.asm.load(Size::Q, Reg(r), Self::stack(off))
        } else if room(t) > 8 {
            self.asm.sized(t).vec_rm(Vec2::MovUps, Xmm(r - 16), Self::stack(off))
        } else {
            self.asm.vec_load(VecLoad::MovSd, Xmm(r - 16), Self::stack(off))
        }
    }
    fn send_home(&mut self, b: &Body, v: u32) {
        if !self.v[v as usize].loc.home {
            let t = b.insts[v as usize].result();
            let off = self.home_of(v, t);
            self.to_stack(off, self.v[v as usize].loc.reg, t);
            self.v[v as usize].loc.home = true;
        }
    }
    /// How far away the next use is, roughly.
    fn distance(&self, v: u32) -> u32 {
        let next = self.v[v as usize].next;
        if next != NONE {
            return next - self.now;
        }
        let (last, end) = (self.v[v as usize].last, self.bl[self.block].loop_end);
        if end != 0 && last < end { 1000 } else { 100_000 + last.saturating_sub(self.now) }
    }
    fn crosses_call(&self, v: u32) -> bool {
        let k = self.calls.partition_point(|&c| c <= self.now.max(v));
        let end = self.v[v as usize].last.max(if self.lives_on(v) { self.bl[self.block].loop_end } else { 0 });
        self.calls.get(k).is_some_and(|&c| c < end)
    }
    /// A register that is free now, the farthest value leaving for it if need be. `v` is who gets it.
    fn choose(&mut self, b: &Body, float: bool, v: u32, avoid: u32) -> u8 {
        let all = if float { FLOATS } else { self.ints } & !self.pinned & !avoid;
        let free = all & self.empty;
        if self.seated && free != 0 {
            let open = free & !self.reserved;
            let inside = v < TEMP && self.v[v as usize].global == NONE;
            if v < TEMP {
                let w = self.wants(v);
                if w < 32 && free >> w & 1 == 1 && (!inside || self.reserved >> w & 1 == 0) {
                    return w;
                }
            }
            let known = KEPT & self.used_kept;
            let crosses = inside && open & KEPT != 0 && self.crosses_call(v);
            // Not where an instruction would drive it out before its last reader.
            let mut taken = 0;
            if inside && !float {
                let first = self.fixes.partition_point(|x| x.0 <= v.max(self.now));
                let last = self.v[v as usize].last;
                self.fixes[first..].iter().take_while(|x| x.0 < last).take(8).for_each(|x| taken |= x.1);
            }
            let fresh = |m: u32| {
                let m = if m & !taken != 0 { m & !taken } else { m };
                if m & !self.remains != 0 { m & !self.remains } else { m }
            };
            let order = if crosses { [open & known, open & KEPT, 0, 0, 0, 0] } else { [open & !KEPT, open & known, free & !KEPT, free & known, open, free] };
            let stays = open & !taken & if self.seats.often[self.block] > 1.0 { u32::MAX } else { !KEPT | known };
            let order = if taken != 0 && !crosses && stays != 0 { [stays & !KEPT, stays & known, stays, 0, 0, 0] } else { order };
            return lowest(fresh(order.into_iter().find(|m| *m != 0).unwrap()));
        }
        if free == 0 {
            let far = bits(all).max_by_key(|&r| {
                let v = self.at[r as usize];
                if v < TEMP { (self.distance(v), self.v[v as usize].loc.home) } else { (0, false) }
            });
            let r = far.expect("all registers are pinned");
            let w = self.at[r as usize];
            debug_assert!(w < TEMP);
            self.send_home(b, w);
            self.free(r);
            return r;
        }
        let kept = free & KEPT;
        let known = kept & self.used_kept;
        if v < TEMP && self.crosses_call(v) && kept != 0 {
            return lowest(if known != 0 { known } else { kept });
        }
        let other = free & !KEPT;
        lowest(if other != 0 { other } else if known != 0 { known } else { kept })
    }
    fn temp(&mut self, b: &Body, float: bool) -> u8 {
        let r = self.choose(b, float, NONE, 0);
        self.set(r, TEMP);
        self.pin(r)
    }
    /// The register that holds this value, fetched if need be.
    fn reg_of(&mut self, b: &Body, v: u32) -> u8 {
        let l = self.v[v as usize].loc;
        if l.reg != NO {
            return self.pin(l.reg);
        }
        debug_assert!(l.home, "v{v} is nowhere at v{}", self.now);
        let t = b.insts[v as usize].result();
        let r = self.choose(b, is_float(t), v, 0);
        self.from_stack(r, self.v[v as usize].home, t);
        self.set(r, v);
        self.pin(r)
    }
    fn is_plain(&self, r: Ref) -> Option<u32> {
        match r.kind() {
            Kind::Value(v) if self.v[v as usize].marks & FIXED == 0 => Some(v),
            _ => None,
        }
    }
    /// The operand in some register, which nobody may change.
    fn get(&mut self, b: &Body, u: &Unit, r: Ref, t: Ty) -> u8 {
        if let Some(v) = self.is_plain(r) {
            return self.reg_of(b, v);
        }
        if !self.seated {
            let to = self.temp(b, is_float(t));
            self.make(b, u, to, r, t);
            return to;
        }
        let what = match r.kind() {
            Kind::Value(_) | Kind::Sym(_) => (r.0, 0),
            // All 64 bits that the register gets: a -1 of 32 bits is no -1 of 64.
            _ => (Ref::NONE.0, if is_float(t) { number(b, r).unwrap() } else { in_register(number(b, r).unwrap(), t) }),
        };
        let class = if is_float(t) { FLOATS } else { self.ints };
        if let Some(k) = bits(self.remains & class).find(|&k| self.left[k as usize] == what) {
            // It may be in use by this very instruction.
            if self.at[k as usize] == NONE {
                self.set(k, TEMP);
            }
            self.remains |= 1 << k;
            return self.pin(k);
        }
        let to = self.temp(b, is_float(t));
        self.make(b, u, to, r, t);
        self.remains |= 1 << to;
        self.left[to as usize] = what;
        to
    }
    /// A constant or an address, in exactly this register. Leaves the flags alone.
    fn make(&mut self, b: &Body, u: &Unit, to: u8, r: Ref, t: Ty) {
        if to >= 16 {
            let v = number(b, r).expect("a float that is an address");
            self.float_constant(Xmm(to - 16), v);
            return;
        }
        match r.kind() {
            Kind::Value(v) => {
                let m = self.slot(b.insts[v as usize].c, 0).unwrap();
                self.asm.lea(Size::Q, Reg(to), m);
            }
            Kind::Sym(s) => {
                let g = global(b, s);
                if (u.is_local)(g as u64) || cfg!(target_os = "windows") {
                    self.asm.lea(Size::Q, Reg(to), Mem::sym(g, Fix::Rel, 0));
                } else {
                    self.asm.load(Size::Q, Reg(to), Mem::sym(g, Fix::Got, 0));
                }
            }
            _ => {
                let v = cut(number(b, r).unwrap(), t);
                if v == 0 && self.tight {
                    return self.asm.zero_later(Reg(to));
                }
                self.asm.mov_ri(Reg(to), in_register(v as u64, t));
            }
        }
    }
    fn float_constant(&mut self, to: Xmm, v: u64) {
        if v == 0 {
            self.asm.vec_rr(Vec2::XorPs, to, to);
        } else {
            let m = self.pooled(v);
            self.asm.vec_load(VecLoad::MovSd, to, m);
        }
    }
    fn pooled(&mut self, v: u64) -> Mem {
        let k = self.pool.iter().position(|x| *x == v).unwrap_or_else(|| {
            self.pool.push(v);
            self.pool.len() - 1
        });
        Mem::sym(POOL + k as u32, Fix::Rel, 0)
    }
    fn vector_constant(&mut self, to: Xmm, low: u64, high: u64) {
        if (low, high) == (u64::MAX, u64::MAX) {
            return self.asm.vec_rr(Vec2::PCmpEqD, to, to);
        }
        self.float_constant(to, low);
        if high == low && low != 0 {
            self.asm.vec_rr(Vec2::PUnpckLQdq, to, to);
        } else if high != 0 {
            self.float_constant(SCRATCH_XMM, high);
            self.asm.vec_rr(Vec2::PUnpckLQdq, to, SCRATCH_XMM);
        }
    }
    /// The operand's bits in exactly this register, whoever owns that.
    fn put(&mut self, b: &Body, u: &Unit, to: u8, r: Ref, t: Ty) {
        match self.is_plain(r) {
            Some(v) => {
                let l = self.v[v as usize].loc;
                if l.reg == to {
                } else if l.reg != NO {
                    self.copy_reg(to, l.reg);
                } else {
                    self.from_stack(to, self.v[v as usize].home, t);
                }
            }
            None => self.make(b, u, to, r, t),
        }
    }
    /// Makes a register free without losing its value.
    fn clear(&mut self, b: &Body, r: u8) {
        let v = self.at[r as usize];
        if v == NONE {
            return;
        }
        debug_assert!(v != TEMP);
        let all = if r >= 16 { FLOATS } else { self.ints } & !self.pinned & !(1 << r);
        let other = all & self.empty & (!KEPT | self.used_kept);
        let other = if other & !self.reserved != 0 { other & !self.reserved } else { other };
        match (other != 0).then(|| lowest(other)) {
            Some(k) if !self.v[v as usize].loc.home || self.v[v as usize].next != NONE => {
                self.copy_reg(k, r);
                self.free(r);
                self.set(k, v);
            }
            _ => {
                self.send_home(b, v);
                self.free(r);
            }
        }
    }
    /// The operand in this register, for an instruction that changes it.
    fn place_in(&mut self, b: &Body, u: &Unit, to: u8, r: Ref, t: Ty) {
        let v = self.is_plain(r);
        // `list` still holds what the instruction reads; another operand may be the same value.
        let ends = v.filter(|&v| self.is_last(v) && self.reads[self.here.0 as usize..self.here.1 as usize].iter().filter(|&&w| w == v).count() == 1);
        let old = ends.map_or(NO, |v| self.v[v as usize].loc.reg);
        if old == to && old != NO {
            self.free(to);
        } else {
            self.clear(b, to);
            self.put(b, u, to, r, t);
            // Nobody saves what has just been read for the last time.
            if let Some(v) = ends.filter(|_| self.tight)
                && let old = self.v[v as usize].loc.reg
                && old != NO
                && self.pinned >> old & 1 == 0
            {
                self.free(old);
            }
        }
        self.set(to, TEMP);
        self.pin(to);
    }
    fn reserve(&mut self, b: &Body, r: u8) {
        self.clear(b, r);
        self.set(r, TEMP);
        self.pin(r);
    }
    /// A register for the result of `n` that already holds the operand `a`, which it may change.
    fn start_with(&mut self, b: &Body, u: &Unit, n: u32, a: Ref, t: Ty, avoid: u32) -> u8 {
        if let Some(v) = self.is_plain(a) {
            let r = self.v[v as usize].loc.reg;
            if r != NO && avoid >> r & 1 == 0 && self.is_last(v) {
                self.free(r);
                self.set(r, TEMP);
                return self.pin(r);
            }
            if r != NO {
                self.pin(r);
            }
        }
        let r = self.choose(b, is_float(t), n, avoid);
        self.put(b, u, r, a, t);
        self.set(r, TEMP);
        self.pin(r)
    }
    /// The result of `n` is `a` itself.
    fn keep(&mut self, b: &Body, u: &Unit, n: u32, a: Ref, t: Ty) {
        let d = self.start_with(b, u, n, a, t, 0);
        self.release();
        self.define(n, d);
        self.kept = true;
    }
    /// A new register for the result of `n`.
    fn fresh(&mut self, b: &Body, n: u32, t: Ty) -> u8 {
        let r = self.choose(b, is_float(t), n, 0);
        self.set(r, TEMP);
        self.pin(r)
    }
    /// From now on the register holds the result of `n`.
    fn define(&mut self, n: u32, r: u8) {
        self.drop(r);
        if self.v[n as usize].uses > 0 {
            self.v[n as usize].loc = NOWHERE;
            self.set(r, n);
            #[cfg(feature = "check")]
            self.marks.push((self.asm.len(), crate::follow::Mark::Def(n, r)));
        }
    }
    /// Values that are read here for the last time give their registers back, and so do temporary ones. Their bits stay until
    /// somebody writes, so the result may go to the same register.
    fn release(&mut self) {
        for k in self.here.0..self.here.1 {
            let v = self.reads[k as usize];
            if self.is_last(v) {
                let r = self.v[v as usize].loc.reg;
                if r != NO {
                    self.free(r);
                }
                if self.seated {
                    let s = self.seat(v);
                    if s < 32 && self.seats.tail[self.block] >> s & 1 == 0 {
                        self.reserved &= !(1 << s);
                    }
                }
                self.v[v as usize].loc = NOWHERE;
            }
        }
        self.drop_temps();
    }

    // Addresses.

    fn address(&self, b: &Body, r: Ref, c: u32) -> Address {
        if let Kind::Value(v) = r.kind() {
            let i = &b.insts[v as usize];
            if i.op == Op::Offset && self.v[v as usize].skip == JOINED {
                let far = far_of(b, i).unwrap();
                if let Some(sum) = far.checked_add(c as i32) {
                    let index = if let Kind::Value(_) = i.b.kind() { Some((i.b, i.aux as u8)) } else { None };
                    return Address { base: i.a, index, far: sum };
                }
                unreachable!("an address that is too far");
            }
        }
        Address { base: r, index: None, far: c as i32 }
    }
    fn mem(&mut self, b: &Body, u: &Unit, r: Ref, c: u32) -> Mem {
        let a = self.address(b, r, c);
        if let Kind::Sym(s) = a.base.kind()
            && a.index.is_none()
            && a.far.unsigned_abs() < 1 << 24
            && ((u.is_local)(global(b, s) as u64) || cfg!(target_os = "windows"))
        {
            return Mem::sym(global(b, s), Fix::Rel, a.far);
        }
        self.mem_of(b, u, a)
    }
    fn mem_of(&mut self, b: &Body, u: &Unit, a: Address) -> Mem {
        let index = a.index.map(|(r, s)| (self.get(b, u, r, Ty::I64), s));
        let m = match a.base.kind() {
            Kind::Value(v)
                if fixed_slot(b, v)
                    && let Some(m) = self.slot(b.insts[v as usize].c, a.far) =>
            {
                m
            }
            _ => Mem::at(Reg(self.get(b, u, a.base, Ty::Ptr)), a.far),
        };
        match index {
            Some((i, s)) => m.plus(Reg(i), s),
            None => m,
        }
    }

    // Moves that happen all at once.

    fn source(&self, r: Ref) -> Src {
        match self.is_plain(r) {
            Some(v) => {
                let l = self.v[v as usize].loc;
                debug_assert!(l != NOWHERE, "v{v} is nowhere at v{}", self.now);
                Src::At(if l.reg != NO { Place::Reg(l.reg) } else { Place::Stack(self.v[v as usize].home) })
            }
            None => Src::Make(r),
        }
    }
    /// Carries out `self.moves`. Leaves the flags alone.
    fn make_moves(&mut self, b: &Body, u: &Unit) {
        let mut m = std::mem::take(&mut self.moves);
        m.retain(|m| m.from != m.to);
        // What is read at the beginning. It only gets less, so a register outside of it is free to be written.
        let (mut left, mut read, mut stack) = (0, 0u32, false);
        for m in m.iter().filter(|m| m.from != NONE) {
            left += 1;
            match m.from {
                r @ 0..32 => read |= 1 << r,
                _ => stack = true,
            }
        }
        while left > 0 {
            let mut moved = false;
            let mut k = 0;
            while k < m.len() {
                let Move { to, from, ty: t, .. } = m[k];
                let maybe = if to < 32 { read >> to & 1 == 1 } else { stack };
                if from == NONE || maybe && m.iter().any(|o| o.from == to) {
                    k += 1;
                    continue;
                }
                match (Place::unpack(to), Place::unpack(from)) {
                    (Place::Reg(x), Place::Reg(y)) => self.copy_reg(x, y),
                    (Place::Reg(x), Place::Stack(y)) => self.from_stack(x, y, t),
                    (Place::Stack(x), Place::Reg(y)) => self.to_stack(x, y, t),
                    (Place::Stack(x), Place::Stack(y)) => {
                        let v = if room(t) > 8 { t } else { Ty::F64 };
                        self.from_stack(SCRATCH_REG, y, v);
                        self.to_stack(x, SCRATCH_REG, v);
                    }
                }
                m.swap_remove(k);
                left -= 1;
                moved = true;
            }
            if !moved {
                // Only circles are left. One content waits elsewhere.
                let to = m.iter().find(|m| m.from != NONE).unwrap().to;
                let wait = match Place::unpack(to) {
                    Place::Reg(r) if r < 16 => {
                        self.asm.mov_rr(Size::Q, R11, Reg(r));
                        Place::Reg(11)
                    }
                    _ => {
                        if self.spare == NONE {
                            if self.tight {
                                self.spare = self.new_home(NONE);
                            } else {
                                self.spare = self.frame_end.next_multiple_of(16);
                                self.frame_end = self.spare + if self.long { 32 } else { 16 };
                            }
                        }
                        // Both contents may be vectors, whatever this move carries.
                        match Place::unpack(to) {
                            Place::Reg(r) => self.to_stack(self.spare, r, if self.long { Ty::V256 } else { Ty::V128 }),
                            Place::Stack(s) => {
                                let v = m.iter().filter(|o| o.from == to && room(o.ty) > 8).map(|o| o.ty).max_by_key(|t| room(*t)).unwrap_or(Ty::F64);
                                self.from_stack(SCRATCH_REG, s, v);
                                self.to_stack(self.spare, SCRATCH_REG, v);
                            }
                        }
                        Place::Stack(self.spare)
                    }
                };
                m.iter_mut().filter(|m| m.from == to).for_each(|m| m.from = wait.pack());
            }
        }
        for k in &m {
            let r = k.make;
            match Place::unpack(k.to) {
                Place::Reg(x) if x >= 16 && number(b, r) == Some(0) => {
                    // xorps does not touch the flags.
                    self.asm.vec_rr(Vec2::XorPs, Xmm(x - 16), Xmm(x - 16));
                }
                Place::Reg(x) => self.make(b, u, x, r, k.ty),
                Place::Stack(x) if self.tight && let Some(v) = number(b, r).map(|v| cut(v, if is_float(k.ty) { Ty::I64 } else { k.ty })) && let Ok(v) = i32::try_from(v) => {
                    self.asm.store_i(Size::Q, Self::stack(x), v);
                    if k.ty == Ty::V128 {
                        self.asm.store_i(Size::Q, Self::stack(x + 8), 0);
                    }
                }
                Place::Stack(x) => {
                    let t = if is_float(k.ty) { Ty::I64 } else { k.ty };
                    self.make(b, u, 11, r, t);
                    self.to_stack(x, 11, Ty::I64);
                    if k.ty == Ty::V128 {
                        self.asm.store_i(Size::Q, Self::stack(x + 8), 0);
                    }
                }
            }
        }
        m.clear();
        self.moves = m;
    }

    /// Prepares `self.moves` for an edge. The first way into a block decides where its values are.
    fn plan(&mut self, b: &Body, to: u32, args: &[u32], given: &[u8]) {
        let t = to as usize;
        let start = b.blocks[t].start;
        let is_new = self.bl[t].entry.0 == NONE;
        if is_new && self.seated {
            self.plan_entry(b, to, args, given);
        } else if is_new {
            let first = self.entries.len() as u32;
            let mut taken = 0u32;
            let single = self.bl[t].ways_in == 1 || self.bl[t].loop_end != 0;
            for w in 0..self.words {
                let mut bits = self.live[t * self.words + w];
                while bits != 0 {
                    let v = self.globals[w * 64 + bits.trailing_zeros() as usize];
                    bits &= bits - 1;
                    let mut loc = self.v[v as usize].loc;
                    debug_assert!(loc != NOWHERE, "v{v} is needed in block {to} and nowhere");
                    if loc.reg != NO {
                        taken |= 1 << loc.reg;
                        loc.home &= single;
                    }
                    self.entries.push(Entry { value: v, loc });
                }
            }
            for k in 0..b.blocks[t].params as usize {
                let p = start + k as u32;
                if self.v[p as usize].uses == 0 {
                    continue;
                }
                let ty = b.insts[p as usize].ty;
                let from = if k < given.len() { Src::At(Place::Reg(given[k])) } else { self.source(Ref(args[k - given.len()])) };
                let class = if is_float(ty) { FLOATS } else { self.ints };
                let reg = match from {
                    Src::At(Place::Reg(r)) if class & !taken & 1 << r != 0 => r,
                    _ => {
                        let mut free = class & !taken;
                        for r in bits(free & !self.empty & !self.temps) {
                            // Somebody else's register is no gain: it may be needed on the other way.
                            if !self.is_gone(self.at[r as usize], t) {
                                free &= !(1 << r);
                            }
                        }
                        let good = free & (!KEPT | self.used_kept);
                        let crosses = self.calls.iter().any(|&c| c > p && c < self.v[p as usize].last);
                        let kept = good & KEPT;
                        match (free, crosses && kept != 0, good) {
                            (0, _, _) => NO,
                            (_, true, _) => lowest(kept),
                            (_, _, 0) => lowest(free),
                            _ => lowest(if good & !KEPT != 0 { good & !KEPT } else { good }),
                        }
                    }
                };
                if reg != NO {
                    taken |= 1 << reg;
                    self.used_kept |= KEPT & 1 << reg;
                } else {
                    self.home_of(p, ty);
                }
                self.entries.push(Entry { value: p, loc: Loc { reg, home: reg == NO } });
            }
            self.bl[t].entry = (first, self.entries.len() as u32);
        }
        self.moves.clear();
        for k in self.bl[t].entry.0..self.bl[t].entry.1 {
            let e = self.entries[k as usize];
            let ty = b.insts[e.value as usize].result();
            let param = e.value.wrapping_sub(start) < b.blocks[t].params as u32;
            let from = if param {
                let k = (e.value - start) as usize;
                if k < given.len() { Src::At(Place::Reg(given[k])) } else { self.source(Ref(args[k - given.len()])) }
            } else {
                self.source(Ref::value(e.value))
            };
            if e.loc.reg != NO {
                self.moves.push(Move::new(Place::Reg(e.loc.reg), from, ty));
            }
            if e.loc.home && (param || !self.v[e.value as usize].loc.home) {
                let off = self.home_of(e.value, ty);
                self.moves.push(Move::new(Place::Stack(off), from, ty));
            }
        }
        self.moves.retain(|m| m.from != m.to);
    }
    fn is_gone(&self, v: u32, block: usize) -> bool {
        let g = self.v[v as usize].global;
        g == NONE || self.live[block * self.words + g as usize / 64] >> (g % 64) & 1 == 0
    }
    /// The label to jump to for the edge that was just planned, for a place where no moves can stand.
    fn target(&mut self, to: u32) -> Label {
        if self.moves.is_empty() {
            return self.bl[to as usize].label;
        }
        let first = self.later.len() as u32;
        self.later.extend_from_slice(&self.moves);
        let label = self.asm.label();
        self.stubs.push(Stub { label, to, moves: (first, self.later.len() as u32) });
        label
    }

    // The second walk.

    fn from_caller(&self, off: u32) -> Mem {
        if self.tight { Mem::at(RSP_BASE, off as i32).framed(CALLER) } else { Mem::at(RSP, LATER) }
    }
    fn patch(&mut self, off: u32) {
        if !self.tight {
            self.patches.push((self.asm.len() - 4, off));
        }
    }

    fn arguments(&mut self, b: &Body) -> Result<(), Refusal> {
        let own = &b.sigs[0];
        let mut all = [(0usize, Where::Reg(0)); 64];
        let mut count = 0;
        let (stack, fp) = places(b, own, &[], |k, w, _| {
            if count < 64 {
                all[count] = (k, w);
            }
            count += 1;
        })?;
        if count > 64 {
            return Err("more than 64 arguments");
        }
        if own.flags & VARIADIC != 0 {
            let gp = all[..count].iter().filter(|(_, w)| matches!(w, Where::Reg(0..16))).count();
            self.asm.lea(Size::Q, RAX, self.from_caller(stack));
            self.patch(stack);
            save_varargs(&mut self.asm, self.va_list, gp, fp.into());
        }
        self.block = 0;
        self.now = 0;
        if self.seated {
            self.reserved = self.seats.reserve[0];
        }
        if self.words > 0 {
            self.live_out(0);
        }
        for &(k, w) in &all[..count] {
            if let Where::Reg(r) = w
                && self.v[k].uses > 0
            {
                self.set(r, k as u32);
            }
        }
        for &(k, w) in &all[..count] {
            if self.v[k].uses == 0 {
                continue;
            }
            let t = b.insts[k].ty;
            match w {
                Where::Reg(_) => continue,
                Where::Stack(off) => {
                    let r = self.choose(b, is_float(t), k as u32, 0);
                    let m = self.from_caller(off);
                    if r < 16 {
                        self.asm.load(Size::Q, Reg(r), m);
                    } else if t == Ty::V128 && b.sig_args(own)[k].size != 8 {
                        self.asm.vec_rm(Vec2::MovUps, Xmm(r - 16), m);
                    } else {
                        self.asm.vec_load(VecLoad::MovSd, Xmm(r - 16), m);
                    }
                    self.patch(off);
                    self.set(r, k as u32);
                }
                Where::Bytes(off, _) => {
                    let r = self.choose(b, false, k as u32, 0);
                    self.asm.lea(Size::Q, Reg(r), self.from_caller(off));
                    self.patch(off);
                    self.set(r, k as u32);
                }
            }
        }
        Ok(())
    }

    fn watch_register(&mut self, b: &Body, watch: u32) {
        let i = &b.insts[watch as usize];
        if self.asm.track && i.aux == 0 && let Kind::Value(v) = i.a.kind() {
            let register = self.v[v as usize].loc.reg;
            if register < 16 && self.at[register as usize] == v {
                self.registers.push(RegisterRange { watch, register, start: self.asm.len(), end: NONE });
            }
        }
    }

    fn close_registers(&mut self, b: &Body, first: &mut usize, at: u32, last: bool) {
        // The allocator describes values between operations. Inside a sequence of
        // instructions only the first one is guaranteed to see the incoming value.
        let end = if last { at } else { self.asm.instruction_end(at) };
        for k in *first..self.registers.len() {
            let loc = &mut self.registers[k];
            let value = self.at[loc.register as usize];
            if last || end < self.asm.len() || !matches!(b.insts[loc.watch as usize].a.kind(), Kind::Value(v) if v == value) {
                loc.end = end;
                self.registers.swap(k, *first);
                *first += 1;
            }
        }
    }

    fn one_block(&mut self, b: &Body, u: &Unit, k: usize, after: u32, first: bool) -> Result<(), Refusal> {
        let block = b.blocks[k];
        self.block = k;
        if self.tight && !first && self.seated && self.bl[k].seen != WRITTEN && self.bl[k].turns != 0 && self.seats.often[k] > 1.0 && self.bl[k + 1..=self.bl[k].turns as usize].iter().all(|x| x.turns == 0) {
            self.asm.fill();
        }
        (self.fresh_flags, self.fresh_sum) = ((NONE, None), NONE);
        self.hot.push((self.asm.len(), !self.seated || self.seats.often[k] > 1.0));
        if self.bl[k].seen != WRITTEN {
            self.asm.place(self.bl[k].label);
            self.bl[k].seen = WRITTEN;
        }
        #[cfg(feature = "check")]
        self.marks.push((self.asm.len(), crate::follow::Mark::Block(k as u32)));
        if self.words > 0 {
            self.live_out(k);
        }
        if !first {
            for v in self.touched.drain(..) {
                self.v[v as usize].loc = NOWHERE;
            }
            self.at = [NONE; 32];
            self.empty = u32::MAX;
            self.temps = 0;
            for k in self.bl[k].entry.0..self.bl[k].entry.1 {
                let e = self.entries[k as usize];
                self.v[e.value as usize].loc = e.loc;
                self.touched.push(e.value);
                if e.loc.reg != NO {
                    self.at[e.loc.reg as usize] = e.value;
                    self.empty &= !(1 << e.loc.reg);
                }
            }
        }
        self.pinned = 0;
        self.reserved = if self.seated { self.seats.reserve[k] } else { 0 };
        self.remains = 0;
        for n in self.bl[k].needs.0..self.bl[k].needs.1 {
            let (v, first) = self.needs[n as usize];
            self.v[v as usize].next = first;
        }
        let mut place = NONE;
        let mut watches = self.registers.len();
        for n in block.start + block.params as u32..block.end {
            if self.v[n as usize].skip != 0 {
                if b.insts[n as usize].op == Op::Watch {
                    self.watch_register(b, n);
                }
                #[cfg(feature = "check")]
                if self.v[n as usize].skip == SILENT {
                    self.marks.push((self.asm.len(), crate::follow::Mark::Inst(n)));
                }
                continue;
            }
            self.now = n;
            #[cfg(feature = "check")]
            self.marks.push((self.asm.len(), crate::follow::Mark::Inst(n)));
            if b.place[n as usize] != place {
                place = b.place[n as usize];
                self.lines.push((self.asm.len(), place));
            }
            let own = &self.v[n as usize];
            self.here = (own.reads, own.reads + own.count);
            for k in self.here.0 as usize..self.here.1 as usize {
                self.v[self.reads[k] as usize].next = self.ahead[k];
            }
            let at = self.asm.len();
            if n + 1 == block.end { self.last_of_block(b, u, n, after)? } else {
                self.kept = false;
                self.one(b, u, n)?;
                let i = &b.insts[n as usize];
                let writes_32 = i.ty == Ty::I32 && matches!(i.op, Op::Add | Op::Sub | Op::Mul | Op::And | Op::Or | Op::Xor | Op::Tops | Op::Clz | Op::Ctz);
                if !self.kept && (matches!(i.op, Op::Load | Op::ZExt) || writes_32) {
                    self.v[n as usize].marks |= CLEAN;
                }
                if self.seated {
                    self.settle_result(b, n);
                    if b.insts[n as usize + 1].op == Op::Second {
                        self.settle_result(b, n + 1);
                    }
                }
            }
            if watches != self.registers.len() {
                self.close_registers(b, &mut watches, at, n + 1 == block.end);
            }
        }
        Ok(())
    }

    /// Whether the constant fits an instruction of this type.
    fn small(&self, b: &Body, r: Ref, t: Ty) -> Option<i32> {
        i32::try_from(cut(number(b, r)?, t)).ok()
    }

    /// Compares, and says which conditions must all hold, and whether the answer is then turned round.
    fn compare(&mut self, b: &Body, u: &Unit, i: &Inst) -> ([Option<Cc>; 2], bool) {
        let c = Cond::ALL[i.aux as usize];
        if is_float(i.ty) {
            let (swap, cc, not) = float_cond(c);
            let (x, y) = if swap { (i.b, i.a) } else { (i.a, i.b) };
            let x = self.get(b, u, x, i.ty);
            let y = self.get(b, u, y, i.ty);
            self.asm.vec_rr(if i.ty == Ty::F32 { Vec2::UComiSs } else { Vec2::UComiSd }, Xmm(x - 16), Xmm(y - 16));
            return (cc, not);
        }
        if let Some((sum, less)) = sum_compared(b, i)
            && self.tight
            && self.fresh_sum == sum
            && self.asm.holds_flags()
        {
            return ([Some(if less { Cc::B } else { Cc::Ae }), None], false);
        }
        let s = size(i.ty);
        let (mut x, mut y, mut c) = (i.a, i.b, c);
        if self.small(b, x, i.ty).is_some() && self.small(b, y, i.ty).is_none() {
            (x, y, c) = (y, x, swapped(c));
        }
        if self.seated {
            if let Some(v) = self.small(b, y, i.ty)
                && let Some(m) = self.at_home(x)
            {
                self.asm.alu_mi(Alu::Cmp, s, m, v);
                return ([Some(int_cond(c)), None], false);
            }
            if number(b, y).is_none()
                && let Some(m) = self.at_home(x)
            {
                let y = self.get(b, u, y, i.ty);
                self.asm.alu_mr(Alu::Cmp, s, m, Reg(y));
                return ([Some(int_cond(c)), None], false);
            }
            if number(b, x).is_none()
                && let Some(m) = self.at_home(y)
            {
                let x = self.get(b, u, x, i.ty);
                self.asm.alu_rm(Alu::Cmp, s, Reg(x), m);
                return ([Some(int_cond(c)), None], false);
            }
        }
        if let Some(v) = self.small(b, y, i.ty) {
            let r = self.get(b, u, x, i.ty);
            if v == 0 {
                self.asm.test_rr(s, Reg(r), Reg(r));
            } else {
                self.asm.alu_ri(Alu::Cmp, s, Reg(r), v);
            }
        } else {
            // Less and not less are in the carry alone, which an addition can take in.
            if self.tight && matches!(c, Cond::UGt | Cond::ULe) {
                (x, y, c) = (y, x, swapped(c));
            }
            let x = self.get(b, u, x, i.ty);
            let y = self.get(b, u, y, i.ty);
            self.asm.alu_rr(Alu::Cmp, s, Reg(x), Reg(y));
        }
        ([Some(int_cond(c)), None], false)
    }

    /// The operand's home, if it is only there and nobody reads it again soon.
    fn at_home(&self, r: Ref) -> Option<Mem> {
        let v = self.is_plain(r)?;
        let own = &self.v[v as usize];
        (own.loc.reg == NO && (self.is_last(v) || self.seated && (own.next == NONE || own.next > self.now + 12))).then(|| Self::stack(own.home))
    }

    fn alu(&mut self, b: &Body, u: &Unit, op: Alu, s: Size, to: u8, from: Ref, t: Ty) {
        if let Some(v) = self.small(b, from, t) {
            return self.asm.alu_ri(op, s, Reg(to), v);
        }
        if let Some(m) = self.at_home(from) {
            return self.asm.alu_rm(op, s, Reg(to), m);
        }
        let r = self.get(b, u, from, t);
        self.asm.alu_rr(op, s, Reg(to), Reg(r));
    }

    /// Of an addition or subtraction: the other operand and the one that it takes in.
    fn taken_in(&self, i: &Inst) -> Option<(Ref, u32)> {
        let joined = |r: Ref| match r.kind() {
            Kind::Value(v) if self.v[v as usize].skip == JOINED => Some(v),
            _ => None,
        };
        joined(i.b).map(|v| (i.a, v)).or_else(|| joined(i.a).map(|v| (i.b, v)))
    }
    /// `x` and the operand `v`, which has no code of its own: the answer of a comparison, a small multiple.
    fn add_more(&mut self, b: &Body, u: &Unit, n: u32, x: Ref, v: u32) -> Result<(), Refusal> {
        let (i, m) = (b.insts[n as usize], b.insts[v as usize]);
        let (t, w) = (i.ty, wide(i.ty));
        if m.op != Op::ZExt {
            let (scale, times) = multiple(b, &m).unwrap();
            let y = self.get(b, u, m.a, t);
            let x = self.get(b, u, x, t);
            let mut from = y;
            if times > 1 {
                from = self.temp(b, false);
                self.asm.lea(w, Reg(from), Mem::indexed(Reg(y), Reg(y), (times - 1).trailing_zeros() as u8, 0));
            }
            self.release();
            let d = self.fresh(b, n, t);
            self.asm.lea(w, Reg(d), Mem::indexed(Reg(x), Reg(from), scale, 0));
            self.define(n, d);
            return Ok(());
        }
        let avoid = match self.is_plain(m.a) {
            Some(c) if self.v[c as usize].loc.reg != NO => 1 << self.v[c as usize].loc.reg,
            _ => 0,
        };
        let d = self.start_with(b, u, n, x, t, avoid);
        match self.flags_of(m.a) {
            // The carry is the answer, or its opposite: x + !c = x + 1 - c.
            Some(cc @ (Cc::B | Cc::Ae)) => {
                let (op, v) = match (i.op == Op::Add, cc == Cc::B) {
                    (true, true) => (Alu::Adc, 0),
                    (true, false) => (Alu::Sbb, -1),
                    (false, true) => (Alu::Sbb, 0),
                    (false, false) => (Alu::Adc, -1),
                };
                self.answered(m.a);
                self.asm.alu_ri(op, w, Reg(d), v);
            }
            _ => {
                let c = self.get(b, u, m.a, Ty::I8);
                let more = self.temp(b, false);
                self.asm.extend_rr(None, Size::B, Reg(more), Reg(c));
                self.asm.alu_rr(if i.op == Op::Add { Alu::Add } else { Alu::Sub }, w, Reg(d), Reg(more));
            }
        }
        self.release();
        self.define(n, d);
        Ok(())
    }

    /// Fills the register with the value of type `t` that is in it, up to 32 bits, or 64 for the larger types.
    fn widen(&mut self, to: Reg, from: Reg, t: Ty, signed: bool) {
        match size(t) {
            Size::Q => {
                if to != from {
                    self.asm.mov_rr(Size::Q, to, from)
                }
            }
            Size::D => self.asm.mov_rr(Size::D, to, from),
            s => self.asm.extend_rr(signed.then_some(Size::D), s, to, from),
        }
    }

    fn one(&mut self, b: &Body, u: &Unit, n: u32) -> Result<(), Refusal> {
        let i = b.insts[n as usize];
        let t = i.ty;
        let (s, w) = (size(t), wide(t));
        match i.op {
            Op::SlotAddr if !fixed_slot(b, n) => {
                // The frame is aligned to 16 bytes, so the slot has room to begin a little later.
                let Const::Bits(align) = b.slots[i.c as usize].align else { unreachable!() };
                let d = Reg(self.fresh(b, n, t));
                let m = self.slot(i.c, align as i32 - 16).unwrap();
                self.asm.lea(Size::Q, d, m);
                self.asm.alu_ri(Alu::And, Size::Q, d, -(align as i32));
                self.define(n, d.0);
                return Ok(());
            }
            Op::Watch | Op::Live | Op::Dead | Op::Second | Op::SlotAddr => unreachable!("makes no code"),
            Op::And | Op::Or | Op::Xor | Op::LaneCmp if room(t) > 8 => {
                // Whole numbers of 32 bytes need AVX2.
                let old = t == Ty::V256 && b.needs & Needs::Avx2.bit() == 0;
                if old && i.op == Op::LaneCmp {
                    return Err("whole numbers of 32 bytes without AVX2");
                }
                let op = match (i.op, i.aux == Cond::Eq as u16, if i.op == Op::LaneCmp { i.from() } else { t }) {
                    (Op::And, ..) if old => Vec2::AndPs,
                    (Op::Or, ..) if old => Vec2::OrPs,
                    (Op::Xor, ..) if old => Vec2::XorPs,
                    (_, true, Ty::I64) => Vec2::PCmpEqQ,
                    (_, false, Ty::I64) => Vec2::PCmpGtQ,
                    (Op::And, ..) => Vec2::PAnd,
                    (Op::Or, ..) => Vec2::POr,
                    (Op::Xor, ..) => Vec2::PXor,
                    (_, true, Ty::I8) => Vec2::PCmpEqB,
                    (_, true, Ty::I16) => Vec2::PCmpEqW,
                    (_, true, _) => Vec2::PCmpEqD,
                    (_, _, Ty::I8) => Vec2::PCmpGtB,
                    (_, _, Ty::I16) => Vec2::PCmpGtW,
                    _ => Vec2::PCmpGtD,
                };
                if self.asm.vex {
                    let (x, y) = (self.get(b, u, i.a, t), self.get(b, u, i.b, t));
                    self.release();
                    let d = self.fresh(b, n, t);
                    self.asm.first = Some(Xmm(x - 16));
                    self.asm.sized(t).vec_rr(op, Xmm(d - 16), Xmm(y - 16));
                    self.define(n, d);
                    return Ok(());
                }
                let y = self.get(b, u, i.b, t);
                let d = self.start_with(b, u, n, i.a, t, if i.a == i.b { 0 } else { 1 << y });
                self.asm.vec_rr(op, Xmm(d - 16), Xmm(y - 16));
                self.release();
                self.define(n, d);
                return Ok(());
            }
            Op::Vec => {
                let v = &LIST[i.aux as usize];
                if v.map == 0 {
                    return Err("a vector operation that no processor has");
                }
                let (one, two) = v.operands(t, i.c);
                let long = t == Ty::V256 || one == Ty::V256;
                if let Shape::Test(cc) = v.shape {
                    let (x, y) = (self.get(b, u, i.a, one), self.get(b, u, i.b, two));
                    self.asm.long = long;
                    self.asm.listed(v, Xmm(x - 16), Xmm(y - 16), 0);
                    self.release();
                    let d = Reg(self.fresh(b, n, t));
                    self.asm.set(match cc { 0x94 => Cc::E, 0x92 => Cc::B, _ => Cc::A }, d);
                    self.asm.extend_rr(None, Size::B, d, d);
                    self.define(n, d.0);
                    return Ok(());
                }
                if self.asm.vex {
                    let x = Xmm(self.get(b, u, i.a, one) - 16);
                    let y = if two == Ty::None { x } else { Xmm(self.get(b, u, i.b, two) - 16) };
                    self.release();
                    let d = self.fresh(b, n, t);
                    let to = Xmm(d - 16);
                    self.asm.long = long;
                    match v.shape {
                        // The place of the result is that of the first operand elsewhere.
                        Shape::ShiftBy(_) => {
                            self.asm.first = Some(to);
                            self.asm.listed(v, to, x, i.c as u8);
                        }
                        // The one that writes to its second place.
                        Shape::Take => self.asm.listed(v, x, to, i.c as u8),
                        _ => {
                            self.asm.first = Some(x);
                            self.asm.listed(v, to, y, i.c as u8);
                        }
                    }
                    self.define(n, d);
                    return Ok(());
                }
                let d = if let Shape::ShiftBy(_) = v.shape {
                    let d = self.start_with(b, u, n, i.a, t, 0);
                    self.asm.listed(v, Xmm(0), Xmm(d - 16), i.c as u8);
                    d
                } else if two == Ty::None {
                    let y = self.get(b, u, i.a, one);
                    self.release();
                    let d = self.fresh(b, n, t);
                    self.asm.listed(v, Xmm(d - 16), Xmm(y - 16), i.c as u8);
                    self.define(n, d);
                    return Ok(());
                } else {
                    let ends = |c: &Self, r: Ref| c.is_plain(r).is_some_and(|v| c.is_last(v) && c.v[v as usize].loc.reg != NO);
                    let (x, y) = if v.swaps && !ends(self, i.a) && ends(self, i.b) { (i.b, i.a) } else { (i.a, i.b) };
                    let r = self.get(b, u, y, two);
                    let d = self.start_with(b, u, n, x, t, if x == y { 0 } else { 1 << r });
                    self.asm.listed(v, Xmm(d - 16), Xmm(r - 16), i.c as u8);
                    d
                };
                self.release();
                self.define(n, d);
                return Ok(());
            }
            Op::Splat => {
                let lane = i.from();
                if let Some(v) = number(b, i.a) {
                    let bits = bits_of(lane);
                    let v = v & (u64::MAX >> (64 - bits));
                    let d = self.fresh(b, n, t);
                    let v = (0..64 / bits).fold(0, |a, k| a | v << (k * bits));
                    if t == Ty::V256 && v == u64::MAX && b.needs & Needs::Avx2.bit() != 0 {
                        self.asm.sized(t).vec_rr(Vec2::PCmpEqD, Xmm(d - 16), Xmm(d - 16));
                    } else if t == Ty::V256 && v != 0 {
                        let m = self.pooled(v);
                        self.asm.broadcast_m(m, Xmm(d - 16));
                    } else {
                        self.vector_constant(Xmm(d - 16), v, v);
                    }
                    self.define(n, d);
                    return Ok(());
                }
                let r = self.get(b, u, i.a, lane);
                self.release();
                let d = self.fresh(b, n, t);
                let x = Xmm(d - 16);
                self.asm.from_int(FromInt::MovD, if lane == Ty::I64 { Size::Q } else { Size::D }, x, Reg(r));
                if t == Ty::V256 && b.needs & Needs::Avx2.bit() != 0 {
                    self.asm.broadcast(match lane { Ty::I8 => Broadcast::B, Ty::I16 => Broadcast::W, Ty::I32 => Broadcast::D, _ => Broadcast::Q }, x, x);
                    self.define(n, d);
                    return Ok(());
                }
                if lane == Ty::I64 {
                    self.asm.vec_rr(Vec2::PUnpckLQdq, x, x);
                    if t == Ty::V256 {
                        self.asm.twice(x);
                    }
                    self.define(n, d);
                    return Ok(());
                }
                if lane == Ty::I8 {
                    self.asm.vec_rr(Vec2::PUnpckLBw, x, x);
                }
                if lane != Ty::I32 {
                    self.asm.vec_rri(Vec3::PShufLw, x, x, 0);
                }
                self.asm.vec_rri(Vec3::PShufD, x, x, 0);
                if t == Ty::V256 {
                    self.asm.twice(x);
                }
                self.define(n, d);
                return Ok(());
            }
            Op::Join if t == Ty::V256 => {
                let low = self.get(b, u, i.a, Ty::V128);
                let high = self.get(b, u, i.b, Ty::V128);
                self.release();
                let d = self.fresh(b, n, t);
                self.asm.join(Xmm(d - 16), Xmm(low - 16), Xmm(high - 16));
                self.define(n, d);
                return Ok(());
            }
            Op::Join => {
                if let (Some(low), Some(high)) = (number(b, i.a), number(b, i.b)) {
                    let d = self.fresh(b, n, t);
                    self.vector_constant(Xmm(d - 16), low, high);
                    self.define(n, d);
                    return Ok(());
                }
                let d = self.fresh(b, n, t);
                let low = self.get(b, u, i.a, Ty::I64);
                self.asm.from_int(FromInt::MovD, Size::Q, Xmm(d - 16), Reg(low));
                if number(b, i.b) != Some(0) {
                    let high = self.get(b, u, i.b, Ty::I64);
                    self.asm.from_int(FromInt::MovD, Size::Q, SCRATCH_XMM, Reg(high));
                    self.asm.vec_rr(Vec2::PUnpckLQdq, Xmm(d - 16), SCRATCH_XMM);
                }
                self.release();
                self.define(n, d);
                return Ok(());
            }
            Op::Half | Op::Tops => {
                let from = if let Kind::Value(v) = i.a.kind() { b.insts[v as usize].result() } else { Ty::V128 };
                if from == Ty::V256 && b.needs & Needs::Avx2.bit() == 0 {
                    return Err("whole numbers of 32 bytes without AVX2");
                }
                let mut x = Xmm(self.get(b, u, i.a, from) - 16);
                self.release();
                let d = Reg(self.fresh(b, n, t));
                if i.op == Op::Tops {
                    self.asm.sized(from).mask(Mask::PMovMskB, d, x);
                } else {
                    if i.aux == 1 {
                        self.asm.vec_rri(Vec3::PShufD, SCRATCH_XMM, x, 0xee);
                        x = SCRATCH_XMM;
                    }
                    self.asm.bits(Size::Q, d, x);
                }
                self.define(n, d.0);
                return Ok(());
            }
            Op::Add | Op::Sub | Op::Or if let Some((x, v)) = self.taken_in(&i) => return self.add_more(b, u, n, x, v),
            Op::Add | Op::And | Op::Or | Op::Xor | Op::Sub => {
                let op = match i.op {
                    Op::Add => Alu::Add,
                    Op::And => Alu::And,
                    Op::Or => Alu::Or,
                    Op::Xor => Alu::Xor,
                    _ => Alu::Sub,
                };
                let (mut x, mut y) = (i.a, i.b);
                if i.op != Op::Sub {
                    let ends = |c: &Self, r: Ref| c.is_plain(r).is_some_and(|v| c.is_last(v) && c.v[v as usize].loc.reg != NO);
                    if number(b, x).is_some() || number(b, y).is_none() && !ends(self, x) && ends(self, y) {
                        (x, y) = (y, x);
                    }
                }
                if i.op != Op::And && self.small(b, y, t) == Some(0) {
                    self.keep(b, u, n, x, t);
                    return Ok(());
                }
                // `y` first, so that it stays while the result looks for a register.
                if let Some(v) = self.is_plain(y)
                    && self.v[v as usize].loc.reg != NO
                {
                    self.pin(self.v[v as usize].loc.reg);
                }
                let same = x == y;
                let carry = self.tight && i.op == Op::Add && (n + 1..n + 4).any(|k| b.insts.get(k as usize).is_some_and(|k| sum_compared(b, k).is_some_and(|x| x.0 == n)));
                // The old value is still needed: three operands save the copy.
                if !carry && matches!(i.op, Op::Add | Op::Sub)
                    && let Some(v) = self.is_plain(x)
                    && let from = self.v[v as usize].loc.reg
                    && from != NO
                    && (!self.is_last(v) || matches!(self.wants(n), w if w < 32 && w != from && self.at[w as usize] == NONE))
                {
                    let m = match (self.small(b, y, t), self.is_plain(y)) {
                        (Some(c), _) => (if i.op == Op::Sub { c.checked_neg() } else { Some(c) }).map(|c| Mem::at(Reg(from), c)),
                        (_, Some(y)) if i.op == Op::Add && self.v[y as usize].loc.reg != NO => Some(Mem::indexed(Reg(from), Reg(self.v[y as usize].loc.reg), 0, 0)),
                        _ => None,
                    };
                    if let Some(m) = m {
                        self.pin(from);
                        self.release();
                        let d = self.fresh(b, n, t);
                        self.asm.lea(w, Reg(d), m);
                        self.define(n, d);
                        return Ok(());
                    }
                }
                let avoid = match self.is_plain(y) {
                    Some(v) if !same && self.v[v as usize].loc.reg != NO => 1 << self.v[v as usize].loc.reg,
                    _ => 0,
                };
                let d = self.start_with(b, u, n, x, t, avoid);
                if same && self.is_plain(y).is_some_and(|v| self.is_last(v)) {
                    self.asm.alu_rr(op, w, Reg(d), Reg(d));
                } else {
                    self.alu(b, u, op, w, d, y, t);
                }
                if carry {
                    self.asm.hold_flags();
                    (self.fresh_flags, self.fresh_sum) = ((NONE, None), n);
                }
                self.release();
                self.define(n, d);
                return Ok(());
            }
            Op::Mul => {
                let (x, y) = if number(b, i.a).is_some() { (i.b, i.a) } else { (i.a, i.b) };
                if let Some(v) = self.small(b, y, t) {
                    if v == 1 {
                        self.keep(b, u, n, x, t);
                        return Ok(());
                    }
                    if v > 0 && v & (v - 1) == 0 {
                        let d = self.start_with(b, u, n, x, t, 0);
                        self.asm.shift_ri(Shift::Shl, w, Reg(d), v.trailing_zeros() as u8);
                        self.release();
                        self.define(n, d);
                        return Ok(());
                    }
                    let r = self.get(b, u, x, t);
                    self.release();
                    let d = self.fresh(b, n, t);
                    match v {
                        0 => self.asm.mov_ri(Reg(d), 0),
                        3 | 5 | 9 => self.asm.lea(w, Reg(d), Mem::indexed(Reg(r), Reg(r), (v - 1).trailing_zeros() as u8, 0)),
                        // Two short steps are faster than a product, and one or two bytes longer.
                        _ if self.tight && self.bl[self.block].loop_end != 0 && w >= Size::D && matches!(v >> v.trailing_zeros(), 3 | 5 | 9) && v > 0 => {
                            self.asm.lea(w, Reg(d), Mem::indexed(Reg(r), Reg(r), ((v >> v.trailing_zeros()) - 1).trailing_zeros() as u8, 0));
                            match v.trailing_zeros() {
                                1 => self.asm.alu_rr(Alu::Add, w, Reg(d), Reg(d)),
                                k => self.asm.shift_ri(Shift::Shl, w, Reg(d), k as u8),
                            }
                        }
                        _ => self.asm.imul_rri(w, Reg(d), Reg(r), v),
                    }
                    self.define(n, d);
                    return Ok(());
                }
                let r = self.get(b, u, y, t);
                let d = self.start_with(b, u, n, x, t, if x == y { 0 } else { 1 << r });
                self.asm.get_rr(Get::IMul, w, Reg(d), Reg(r));
                self.release();
                self.define(n, d);
                return Ok(());
            }
            Op::UDiv | Op::SDiv | Op::URem | Op::SRem | Op::DivRem => {
                let signed = matches!(i.op, Op::SDiv | Op::SRem) || i.op == Op::DivRem && i.aux == 1;
                if i.op != Op::DivRem
                    && let Some(v) = number(b, i.b)
                    && self.divide(b, u, n, &i, cut(v, t), signed)
                {
                    return Ok(());
                }
                self.put(b, u, 11, i.b, t);
                if s < Size::D {
                    self.widen(R11, R11, t, signed);
                }
                self.place_in(b, u, 0, i.a, t);
                if s < Size::D {
                    self.widen(RAX, RAX, t, signed);
                }
                self.reserve(b, 2);
                if signed {
                    self.asm.plain(if w == Size::Q { Plain::Cqo } else { Plain::Cdq });
                } else {
                    self.asm.zero(RDX);
                }
                self.asm.unary_r(if signed { Unary::IDiv } else { Unary::Div }, w, R11);
                self.release();
                self.define(n, if matches!(i.op, Op::UDiv | Op::SDiv | Op::DivRem) { 0 } else { 2 });
                self.second(b, n, 2);
                return Ok(());
            }
            Op::Shl | Op::LShr | Op::AShr | Op::RotL | Op::RotR => {
                let rotates = matches!(i.op, Op::RotL | Op::RotR);
                let op = match i.op {
                    Op::Shl => Shift::Shl,
                    Op::LShr => Shift::Shr,
                    Op::AShr => Shift::Sar,
                    Op::RotL => Shift::Rol,
                    _ => Shift::Ror,
                };
                let s = if rotates { s } else { w };
                let extend = matches!(i.op, Op::LShr | Op::AShr) && size(t) < Size::D;
                if let Some(by) = number(b, i.b) {
                    let by = (by % bits_of(t) as u64) as u8;
                    let d = self.start_with(b, u, n, i.a, t, 0);
                    if extend {
                        self.widen(Reg(d), Reg(d), t, i.op == Op::AShr);
                    }
                    if by != 0 {
                        self.asm.shift_ri(op, s, Reg(d), by);
                    }
                    self.release();
                    self.define(n, d);
                    return Ok(());
                }
                let Some(v) = self.is_plain(i.b) else { return Err("a shift by an address") };
                if self.at[1] != v {
                    self.clear(b, 1);
                    self.put(b, u, 1, i.b, Ty::I32);
                    self.set(1, TEMP);
                }
                self.pin(1);
                let d = self.start_with(b, u, n, i.a, t, 1 << 1);
                if extend {
                    self.widen(Reg(d), Reg(d), t, i.op == Op::AShr);
                }
                self.asm.shift_rcl(op, s, Reg(d));
                self.release();
                self.define(n, d);
                return Ok(());
            }
            Op::AddO | Op::SubO => {
                if let Some(v) = self.is_plain(i.b)
                    && self.v[v as usize].loc.reg != NO
                {
                    self.pin(self.v[v as usize].loc.reg);
                }
                let avoid = match self.is_plain(i.b) {
                    Some(v) if self.v[v as usize].loc.reg != NO => 1 << self.v[v as usize].loc.reg,
                    _ => 0,
                };
                let d = self.start_with(b, u, n, i.a, t, avoid);
                let flag = self.flag(b, n);
                self.alu(b, u, if i.op == Op::AddO { Alu::Add } else { Alu::Sub }, s, d, i.b, t);
                self.finish_flag(b, n, d, flag, if i.aux == 1 { Cc::O } else { Cc::B });
                return Ok(());
            }
            Op::AddC | Op::SubB => {
                // The carry is still in the flags: from here to its use there are only moves, and zeroes that leave it alone.
                let kept = matches!(Ref(i.c).kind(), Kind::Value(v) if self.v[v as usize].skip == JOINED);
                if !kept {
                    self.put(b, u, 11, Ref(i.c), Ty::I8);
                }
                if let Some(v) = self.is_plain(i.b)
                    && self.v[v as usize].loc.reg != NO
                {
                    self.pin(self.v[v as usize].loc.reg);
                }
                let avoid = match self.is_plain(i.b) {
                    Some(v) if self.v[v as usize].loc.reg != NO => 1 << self.v[v as usize].loc.reg,
                    _ => 0,
                };
                let d = self.start_with(b, u, n, i.a, t, avoid);
                let flag = self.flag(b, n);
                // `y` must be at hand before the carry is made, because a zero in a register would lose it.
                let y = if self.small(b, i.b, t).is_none() { Some(self.get(b, u, i.b, t)) } else { None };
                if !kept {
                    self.asm.alu_ri(Alu::Add, Size::B, R11, -1);
                } else if !self.asm.holds_flags() {
                    return Err("a carry that got lost");
                }
                let op = if i.op == Op::AddC { Alu::Adc } else { Alu::Sbb };
                match y {
                    Some(y) => self.asm.alu_rr(op, s, Reg(d), Reg(y)),
                    None => {
                        let v = self.small(b, i.b, t).unwrap();
                        self.asm.alu_ri(op, s, Reg(d), v)
                    }
                }
                self.finish_flag(b, n, d, flag, Cc::B);
                return Ok(());
            }
            Op::MulO if i.aux == 1 && s != Size::B => {
                let y = self.get(b, u, i.b, t);
                let d = self.start_with(b, u, n, i.a, t, 1 << y);
                let flag = self.flag(b, n);
                self.asm.get_rr(Get::IMul, s, Reg(d), Reg(y));
                self.finish_flag(b, n, d, flag, Cc::O);
                return Ok(());
            }
            Op::MulO => {
                self.put(b, u, 11, i.b, t);
                self.place_in(b, u, 0, i.a, t);
                self.reserve(b, 2);
                let flag = self.flag(b, n);
                self.asm.unary_r(if i.aux == 1 { Unary::IMul } else { Unary::Mul }, s, R11);
                self.finish_flag(b, n, 0, flag, Cc::O);
                return Ok(());
            }
            Op::MulWide => {
                if s == Size::Q {
                    // The second one from where it is, unless that is a register that the instruction writes.
                    let there = |c: &Self, r: Ref| c.is_plain(r).map_or(NO, |v| c.v[v as usize].loc.reg);
                    let (mut x, mut y) = (i.a, i.b);
                    if self.tight && matches!(there(self, y), 0 | 2) && there(self, x) != NO {
                        (x, y) = (y, x);
                    }
                    let from = match there(self, y) {
                        r if self.tight && !matches!(r, 0 | 2 | NO) => self.pin(r),
                        _ => {
                            self.put(b, u, 11, y, t);
                            11
                        }
                    };
                    self.place_in(b, u, 0, x, t);
                    self.reserve(b, 2);
                    self.asm.unary_r(if i.aux == 1 { Unary::IMul } else { Unary::Mul }, Size::Q, Reg(from));
                    self.release();
                    self.define(n, 0);
                    self.second(b, n, 2);
                    return Ok(());
                }
                self.put(b, u, 11, i.b, t);
                let signed = i.aux == 1;
                let d = self.start_with(b, u, n, i.a, t, 0);
                let h = self.temp(b, false);
                let all = |c: &mut Self, r: Reg| {
                    if t == Ty::I32 && signed { c.asm.extend_rr(Some(Size::Q), Size::D, r, r) } else if t == Ty::I32 { c.asm.mov_rr(Size::D, r, r) } else { c.widen(r, r, t, signed) }
                };
                all(self, R11);
                all(self, Reg(d));
                self.asm.get_rr(Get::IMul, Size::Q, Reg(d), R11);
                self.asm.mov_rr(Size::Q, Reg(h), Reg(d));
                self.asm.shift_ri(Shift::Shr, Size::Q, Reg(h), bits_of(t) as u8);
                self.release();
                self.define(n, d);
                self.second(b, n, h);
                return Ok(());
            }
            Op::Cmp => {
                let (cc, not) = self.compare(b, u, &i);
                self.asm.hold_flags();
                self.release();
                let d = self.fresh(b, n, Ty::I8);
                self.asm.set_idle(cc[0].unwrap(), Reg(d));
                if let Some(c) = cc[1] {
                    self.asm.set(c, R11);
                    self.asm.alu_rr(Alu::And, Size::D, Reg(d), R11);
                }
                if not {
                    self.asm.alu_ri(Alu::Xor, Size::D, Reg(d), 1);
                }
                self.fresh_sum = NONE;
                self.fresh_flags = if cc[1].is_none() && !not { (n, cc[0]) } else { (NONE, None) };
                self.define(n, d);
                return Ok(());
            }
            Op::Select if !is_float(t) => {
                let joined = match i.a.kind() {
                    Kind::Value(v) if self.v[v as usize].skip == JOINED => Some(b.insts[v as usize]),
                    _ => None,
                };
                // Moves do not touch the flags, so the comparison comes first and its operands may go.
                let cc = match &joined {
                    Some(c) => self.compare(b, u, c).0[0].unwrap(),
                    None => match self.flags_of(i.a) {
                        Some(cc) => {
                            if i.b != i.a && Ref(i.c) != i.a {
                                self.answered(i.a);
                            }
                            cc
                        }
                        None => {
                            let r = self.get(b, u, i.a, Ty::I8);
                            self.asm.test_rr(Size::B, Reg(r), Reg(r));
                            Cc::Ne
                        }
                    },
                };
                self.pinned = 0;
                let y = self.get(b, u, i.b, t);
                let d = self.start_with(b, u, n, Ref(i.c), t, 1 << y);
                self.asm.cmov_rr(cc, w, Reg(d), Reg(y));
                self.release();
                self.define(n, d);
                return Ok(());
            }
            Op::Select => {
                let c = self.get(b, u, i.a, Ty::I8);
                let y = self.get(b, u, i.b, t);
                let d = self.start_with(b, u, n, Ref(i.c), t, 1 << y);
                let over = self.asm.label();
                self.asm.test_rr(Size::B, Reg(c), Reg(c));
                self.asm.jcc(Cc::E, over);
                self.copy_reg(d, y);
                self.asm.place(over);
                self.release();
                self.define(n, d);
                return Ok(());
            }
            Op::FAdd | Op::FSub | Op::FMul | Op::FDiv => {
                let k = (t == Ty::F64) as usize + if room(t) > 8 { return Err("arithmetic on vectors") } else { 0 };
                let op = match i.op {
                    Op::FAdd => [Vec2::AddSs, Vec2::AddSd],
                    Op::FSub => [Vec2::SubSs, Vec2::SubSd],
                    Op::FMul => [Vec2::MulSs, Vec2::MulSd],
                    _ => [Vec2::DivSs, Vec2::DivSd],
                }[k];
                // Adding and multiplying take a constant as the second one: that comes straight from memory. Not a NaN, or the other's bits could win.
                let swap = self.tight && matches!(i.op, Op::FAdd | Op::FMul) && number(b, i.b).is_none() && number(b, i.a).is_some_and(|v| {
                    if t == Ty::F64 { !f64::from_bits(v).is_nan() } else { !f32::from_bits(v as u32).is_nan() }
                });
                let i = if swap { Inst { a: i.b, b: i.a, ..i } } else { i };
                if let Some(v) = number(b, i.b) && v != 0 {
                    let d = self.start_with(b, u, n, i.a, t, 0);
                    let m = self.pooled(v);
                    self.asm.vec_rm(op, Xmm(d - 16), m);
                    self.release();
                    self.define(n, d);
                    return Ok(());
                }
                let y = self.get(b, u, i.b, t);
                let d = self.start_with(b, u, n, i.a, t, if i.a == i.b { 0 } else { 1 << y });
                self.asm.vec_rr(op, Xmm(d - 16), Xmm(y - 16));
                self.release();
                self.define(n, d);
                return Ok(());
            }
            Op::FNeg => {
                if room(t) > 8 {
                    return Err("arithmetic on vectors");
                }
                let d = self.start_with(b, u, n, i.a, t, 0);
                self.float_constant(SCRATCH_XMM, if t == Ty::F32 { 1 << 31 } else { 1 << 63 });
                self.asm.vec_rr(Vec2::XorPs, Xmm(d - 16), SCRATCH_XMM);
                self.release();
                self.define(n, d);
                return Ok(());
            }
            Op::Sqrt => {
                if room(t) > 8 {
                    return Err("arithmetic on vectors");
                }
                let r = self.get(b, u, i.a, t);
                self.release();
                let d = self.fresh(b, n, t);
                self.asm.vec_rr(if t == Ty::F32 { Vec2::SqrtSs } else { Vec2::SqrtSd }, Xmm(d - 16), Xmm(r - 16));
                self.define(n, d);
                return Ok(());
            }
            Op::Clz | Op::Ctz => {
                let r = self.get(b, u, i.a, t);
                let d = self.fresh(b, n, t);
                let bits = bits_of(t);
                if i.op == Op::Clz {
                    self.widen(R11, Reg(r), t, false);
                    self.asm.get_rr(Get::Bsr, w, Reg(d), R11);
                    if i.aux != 1 {
                        self.asm.mov_ri(R11, (2 * bits - 1) as u64);
                        self.asm.cmov_rr(Cc::E, Size::D, Reg(d), R11);
                    }
                    self.asm.alu_ri(Alu::Xor, Size::D, Reg(d), bits as i32 - 1);
                } else if s < Size::D {
                    self.asm.mov_rr(Size::D, R11, Reg(r));
                    self.asm.alu_ri(Alu::Or, Size::D, R11, 1 << bits);
                    self.asm.get_rr(Get::Bsf, Size::D, Reg(d), R11);
                } else {
                    self.asm.get_rr(Get::Bsf, w, Reg(d), Reg(r));
                    if i.aux != 1 {
                        self.asm.mov_ri(R11, bits as u64);
                        self.asm.cmov_rr(Cc::E, Size::D, Reg(d), R11);
                    }
                }
                self.release();
                self.define(n, d);
                return Ok(());
            }
            Op::Pop => {
                let d = self.start_with(b, u, n, i.a, t, 0);
                let h = self.temp(b, false);
                let (d, h) = (Reg(d), Reg(h));
                self.widen(d, d, t, false);
                let q = Size::Q;
                let a = &mut self.asm;
                a.mov_rr(q, h, d);
                a.shift_ri(Shift::Shr, q, h, 1);
                a.mov_ri(R11, 0x5555_5555_5555_5555);
                a.alu_rr(Alu::And, q, h, R11);
                a.alu_rr(Alu::Sub, q, d, h);
                a.mov_ri(R11, 0x3333_3333_3333_3333);
                a.mov_rr(q, h, d);
                a.alu_rr(Alu::And, q, h, R11);
                a.shift_ri(Shift::Shr, q, d, 2);
                a.alu_rr(Alu::And, q, d, R11);
                a.alu_rr(Alu::Add, q, d, h);
                a.mov_rr(q, h, d);
                a.shift_ri(Shift::Shr, q, h, 4);
                a.alu_rr(Alu::Add, q, d, h);
                a.mov_ri(R11, 0x0f0f_0f0f_0f0f_0f0f);
                a.alu_rr(Alu::And, q, d, R11);
                a.mov_ri(R11, 0x0101_0101_0101_0101);
                a.get_rr(Get::IMul, q, d, R11);
                a.shift_ri(Shift::Shr, q, d, 56);
                self.release();
                self.define(n, d.0);
                return Ok(());
            }
            Op::Swap => {
                let d = self.start_with(b, u, n, i.a, t, 0);
                match s {
                    Size::B => {}
                    Size::W => self.asm.shift_ri(Shift::Rol, Size::W, Reg(d), 8),
                    _ => self.asm.bswap(s, Reg(d)),
                }
                self.release();
                self.define(n, d);
                return Ok(());
            }
            Op::ZExt | Op::SExt => {
                let from = i.from();
                let Some(v) = self.is_plain(i.a) else {
                    return self.whole(b, u, n, i.a, from, i.op == Op::SExt);
                };
                let own = &self.v[v as usize];
                if i.op == Op::ZExt && own.marks & CLEAN != 0 && own.loc.reg != NO && self.is_last(v) {
                    let d = self.start_with(b, u, n, i.a, from, 0);
                    self.release();
                    self.define(n, d);
                    return Ok(());
                }
                let r = self.get(b, u, i.a, from);
                self.release();
                let d = self.fresh(b, n, t);
                if i.op == Op::ZExt {
                    self.asm.extend_rr(None, size(from), Reg(d), Reg(r));
                } else {
                    self.asm.extend_rr(Some(w), size(from), Reg(d), Reg(r));
                }
                self.define(n, d);
                return Ok(());
            }
            Op::Trunc => {
                let d = self.start_with(b, u, n, i.a, i.from(), 0);
                self.release();
                self.define(n, d);
                return Ok(());
            }
            Op::Bits => {
                let from = i.from();
                if is_float(from) == is_float(t) {
                    let d = self.start_with(b, u, n, i.a, from, 0);
                    self.release();
                    self.define(n, d);
                    return Ok(());
                }
                if t == Ty::V128 || from == Ty::V128 {
                    return Err("a vector from or to a whole number");
                }
                let r = self.get(b, u, i.a, from);
                self.release();
                let d = self.fresh(b, n, t);
                if is_float(t) {
                    self.asm.from_int(FromInt::MovD, wide(from), Xmm(d - 16), Reg(r));
                } else {
                    self.asm.bits(w, Reg(d), Xmm(r - 16));
                }
                self.define(n, d);
                return Ok(());
            }
            Op::FExt | Op::FTrunc => {
                let r = self.get(b, u, i.a, i.from());
                self.release();
                let d = self.fresh(b, n, t);
                self.asm.vec_rr(if i.op == Op::FExt { Vec2::CvtSs2Sd } else { Vec2::CvtSd2Ss }, Xmm(d - 16), Xmm(r - 16));
                self.define(n, d);
                return Ok(());
            }
            Op::IToF => {
                let from = i.from();
                let r = self.get(b, u, i.a, from);
                let d = self.fresh(b, n, t);
                let (x, op) = (Xmm(d - 16), if t == Ty::F32 { FromInt::CvtSi2Ss } else { FromInt::CvtSi2Sd });
                self.asm.vec_rr(Vec2::XorPs, x, x);
                if i.aux == 1 || size(from) < Size::Q {
                    match (size(from), i.aux) {
                        (Size::Q, _) => self.asm.from_int(op, Size::Q, x, Reg(r)),
                        (Size::D, 1) => self.asm.from_int(op, Size::D, x, Reg(r)),
                        (_, signed) => {
                            self.widen(R11, Reg(r), from, signed == 1);
                            self.asm.from_int(op, if signed == 1 { Size::D } else { Size::Q }, x, R11);
                        }
                    }
                } else {
                    // Half of a large number, with the lost bit kept for rounding, then doubled.
                    let h = self.temp(b, false);
                    let (large, end) = (self.asm.label(), self.asm.label());
                    self.asm.test_rr(Size::Q, Reg(r), Reg(r));
                    self.asm.jcc(Cc::S, large);
                    self.asm.from_int(op, Size::Q, x, Reg(r));
                    self.asm.jmp(end);
                    self.asm.place(large);
                    self.asm.mov_rr(Size::Q, R11, Reg(r));
                    self.asm.mov_rr(Size::D, Reg(h), Reg(r));
                    self.asm.shift_ri(Shift::Shr, Size::Q, R11, 1);
                    self.asm.alu_ri(Alu::And, Size::D, Reg(h), 1);
                    self.asm.alu_rr(Alu::Or, Size::Q, R11, Reg(h));
                    self.asm.from_int(op, Size::Q, x, R11);
                    self.asm.vec_rr(if t == Ty::F32 { Vec2::AddSs } else { Vec2::AddSd }, x, x);
                    self.asm.place(end);
                }
                self.release();
                self.define(n, d);
                return Ok(());
            }
            Op::FToI => {
                self.float_to_int(b, u, n, &i);
                return Ok(());
            }
            Op::VaList => {
                self.release();
                let d = self.fresh(b, n, t);
                self.asm.lea(Size::Q, Reg(d), Mem::at(RSP, self.va_list as i32));
                self.define(n, d);
            }
            Op::ThreadAddr => {
                #[cfg(target_os = "windows")]
                return Err("a thread-local address on Windows");
                #[allow(unreachable_code)]
                let Kind::Sym(y) = i.a.kind() else { return Err("a thread-local address of a value") };
                if i.aux == form::TLS_INITIAL_EXEC {
                    self.release();
                    let d = self.fresh(b, n, t);
                    self.asm.thread_addr_initial(Reg(d), global(b, y));
                    self.define(n, d);
                    return Ok(());
                }
                self.save(b);
                self.clear_upper();
                let start = self.asm.len();
                self.asm.thread_addr(global(b, y), LIB + 4);
                self.pads.push((start, self.asm.len(), None));
                self.forget_changed();
                self.release();
                self.define(n, 0);
                return Ok(());
            }
            Op::Offset => {
                if let Some(far) = far_of(b, &i)
                    && i.aux < 4
                {
                    let index = if let Kind::Value(_) = i.b.kind() { Some((i.b, i.aux as u8)) } else { None };
                    let m = self.mem_of(b, u, Address { base: i.a, index, far });
                    self.release();
                    let d = self.fresh(b, n, t);
                    self.asm.lea(Size::Q, Reg(d), m);
                    self.define(n, d);
                    return Ok(());
                }
                self.put(b, u, 11, i.b, Ty::I64);
                self.asm.shift_ri(Shift::Shl, Size::Q, R11, i.aux as u8);
                let x = self.get(b, u, i.a, Ty::Ptr);
                self.release();
                let d = self.fresh(b, n, t);
                self.asm.lea(Size::Q, Reg(d), Mem::indexed(Reg(x), R11, 0, i.c as i32));
                self.define(n, d);
                return Ok(());
            }
            Op::Load => {
                let m = self.mem(b, u, i.a, i.c);
                self.release();
                let d = self.fresh(b, n, t);
                self.load(d, m, t);
                self.define(n, d);
                return Ok(());
            }
            Op::Store => {
                let exact = i.aux & Bits::ORDER == order::SEQ_CST;
                if exact && !is_float(t) {
                    self.put(b, u, 11, i.b, t);
                    let m = self.mem(b, u, i.a, i.c);
                    self.asm.swap(Swap::Xchg, s, m, R11);
                } else if is_float(t) {
                    let r = self.get(b, u, i.b, t);
                    let m = self.mem(b, u, i.a, i.c);
                    let op = match t {
                        Ty::F32 => VecStore::MovSs,
                        Ty::F64 => VecStore::MovSd,
                        _ => VecStore::MovUps,
                    };
                    self.asm.sized(t).vec_store(op, m, Xmm(r - 16));
                    if exact {
                        self.asm.plain(Plain::MFence);
                    }
                } else if let Some(v) = self.small(b, i.b, t) {
                    let m = self.mem(b, u, i.a, i.c);
                    self.asm.store_i(s, m, v);
                } else {
                    let r = self.get(b, u, i.b, t);
                    let m = self.mem(b, u, i.a, i.c);
                    self.asm.store(s, m, Reg(r));
                }
            }
            Op::Copy => {
                if let Some(size) = number(b, Ref(i.c))
                    && (size <= 16 || size <= 128 && i.aux & Bits::OVERLAP == 0)
                {
                    if size > 0 {
                        self.small_copy(b, u, &i, size as u32);
                    }
                } else {
                    let lib = LIB + (i.aux & Bits::OVERLAP != 0) as u32;
                    self.library(b, u, n, lib, &[(i.a, Ty::Ptr), (i.b, Ty::Ptr), (Ref(i.c), Ty::I64)]);
                }
            }
            Op::Set => {
                if let (Some(size @ 0..=128), Some(byte)) = (number(b, Ref(i.c)), number(b, i.b)) {
                    let pattern = (byte & 0xff) * 0x0101_0101_0101_0101;
                    let size = size as u32;
                    if size > 0 {
                        let m = self.mem(b, u, i.a, 0);
                        if size >= 16 {
                            self.float_constant(SCRATCH_XMM, pattern);
                            if pattern != 0 {
                                self.asm.vec_rr(Vec2::PUnpckLQdq, SCRATCH_XMM, SCRATCH_XMM);
                            }
                            // The last one may cover some bytes twice.
                            for at in (0..size - 15).step_by(16).chain((size % 16 != 0).then_some(size - 16)) {
                                self.asm.vec_store(VecStore::MovUps, Mem { disp: m.disp + at as i32, ..m }, SCRATCH_XMM);
                            }
                        } else {
                            self.asm.mov_ri(R11, pattern);
                            pieces(size, |at, n| self.asm.store(piece(n), Mem { disp: m.disp + at as i32, ..m }, R11));
                        }
                    }
                } else {
                    self.library(b, u, n, LIB + 2, &[(i.a, Ty::Ptr), (i.b, Ty::I8), (Ref(i.c), Ty::I64)]);
                }
            }
            Op::Fence => {
                if i.aux & Bits::ORDER == order::SEQ_CST && i.aux & Atomic::WEAK == 0 {
                    self.asm.plain(Plain::MFence);
                }
            }
            Op::Pause => self.asm.plain(Plain::Pause),
            Op::Rmw => {
                self.change(b, u, n, &i);
                return Ok(());
            }
            Op::CmpXchg => {
                self.place_in(b, u, 0, i.b, t);
                let new = self.get(b, u, Ref(i.c), t);
                let m = self.mem(b, u, i.a, 0);
                let flag = self.flag(b, n);
                self.asm.swap(Swap::CmpXchg, s, m, Reg(new));
                self.finish_flag(b, n, 0, flag, Cc::E);
                return Ok(());
            }
            Op::Call => {
                let l = b.list(i.c);
                self.call(b, u, n, &i, l, None)?;
                let r = result_places(b, b.sig(&i));
                self.release();
                if t != Ty::None {
                    self.define(n, r[0]);
                }
                if b.insts.get(n as usize + 1).is_some_and(|i| i.op == Op::Second) {
                    self.second(b, n, r[1]);
                }
                return Ok(());
            }
            _ => return Err(i.op.name()),
        }
        self.release();
        Ok(())
    }

    /// Division by a constant: shifts for a power of two, else a multiplication by the rounded inverse. Says whether it did it.
    fn divide(&mut self, b: &Body, u: &Unit, n: u32, i: &Inst, by: i64, signed: bool) -> bool {
        let (t, w) = (i.ty, wide(i.ty));
        let bits = bits_of(t);
        let rest = matches!(i.op, Op::URem | Op::SRem);
        let d = if signed { by.unsigned_abs() } else { by as u64 & u64::MAX >> (64 - bits) };
        if by == 1 {
            if rest {
                self.release();
                let q = self.fresh(b, n, t);
                self.asm.mov_ri(Reg(q), 0);
                self.define(n, q);
            } else {
                self.keep(b, u, n, i.a, t);
            }
            return true;
        }
        if d < 2 || d > 1 << (bits - 1) || signed && d == 1 << (bits - 1) {
            return false;
        }
        let k = d.trailing_zeros();
        if d.is_power_of_two() {
            if !signed {
                let q = Reg(self.start_with(b, u, n, i.a, t, 0));
                if !rest {
                    if w > size(t) {
                        self.widen(q, q, t, false);
                    }
                    self.asm.shift_ri(Shift::Shr, w, q, k as u8);
                } else if let Ok(v) = i32::try_from(d - 1) {
                    self.asm.alu_ri(Alu::And, w, q, v);
                } else {
                    self.asm.mov_ri(R11, d - 1);
                    self.asm.alu_rr(Alu::And, w, q, R11);
                }
                self.release();
                self.define(n, q.0);
                return true;
            }
            let r = Reg(self.get(b, u, i.a, t));
            let q = Reg(self.fresh(b, n, t));
            let x = if w > size(t) {
                self.widen(R11, r, t, true);
                R11
            } else {
                r
            };
            // Negative numbers are rounded towards zero, so d - 1 is added to them.
            let all = bits_of(if w == Size::Q { Ty::I64 } else { Ty::I32 });
            self.asm.mov_rr(w, q, x);
            if k > 1 {
                self.asm.shift_ri(Shift::Sar, w, q, all as u8 - 1);
            }
            self.asm.shift_ri(Shift::Shr, w, q, (all - k) as u8);
            self.asm.alu_rr(Alu::Add, w, q, x);
            if rest {
                self.asm.shift_ri(Shift::Shr, w, q, k as u8);
                self.asm.shift_ri(Shift::Shl, w, q, k as u8);
                self.asm.unary_r(Unary::Neg, w, q);
                self.asm.alu_rr(Alu::Add, w, q, x);
            } else {
                self.asm.shift_ri(Shift::Sar, w, q, k as u8);
                if by < 0 {
                    self.asm.unary_r(Unary::Neg, w, q);
                }
            }
            self.release();
            self.define(n, q.0);
            return true;
        }
        // Granlund and Montgomery 1994: with 2^p < m d <= 2^p + 2^(p - known), x m / 2^p is right for all x below 2^known.
        let inverse = |d: u64, known: u32, from: u32| {
            (from..).find_map(|p| {
                let m = (1u128 << p) / d as u128 + 1;
                (m * d as u128 - (1 << p) <= 1u128 << (p - known)).then_some((m, p))
            }).unwrap()
        };
        let q;
        let x;
        if bits <= 32 {
            x = Reg(self.get(b, u, i.a, t));
            q = Reg(self.fresh(b, n, t));
            if signed {
                self.asm.extend_rr(Some(Size::Q), size(t), q, x);
                let (m, p) = inverse(d, bits - 1, bits);
                self.asm.mov_ri(R11, m as u64);
                self.asm.get_rr(Get::IMul, Size::Q, q, R11);
                self.asm.mov_rr(Size::Q, R11, q);
                self.asm.shift_ri(Shift::Sar, Size::Q, q, p as u8);
                self.asm.shift_ri(Shift::Shr, Size::Q, R11, 63);
                self.asm.alu_rr(Alu::Add, w, q, R11);
            } else {
                self.asm.extend_rr(None, size(t), q, x);
                let (m, p) = inverse(d, bits, bits);
                if m >> 32 == 0 || bits < 32 {
                    self.asm.mov_ri(R11, m as u64);
                    self.asm.get_rr(Get::IMul, Size::Q, q, R11);
                    self.asm.shift_ri(Shift::Shr, Size::Q, q, p as u8);
                } else {
                    // The inverse has 33 bits; its highest one is added by hand.
                    self.asm.mov_ri(R11, m as u32 as u64);
                    self.asm.get_rr(Get::IMul, Size::Q, q, R11);
                    self.asm.shift_ri(Shift::Shr, Size::Q, q, 32);
                    self.asm.mov_rr(Size::D, R11, x);
                    self.asm.alu_rr(Alu::Sub, Size::D, R11, q);
                    self.asm.shift_ri(Shift::Shr, Size::D, R11, 1);
                    self.asm.alu_rr(Alu::Add, Size::D, q, R11);
                    if p > 33 {
                        self.asm.shift_ri(Shift::Shr, Size::D, q, (p - 33) as u8);
                    }
                }
            }
        } else {
            let before = if signed { 0 } else { k };
            let (m, p) = if signed { inverse(d, 63, 64) } else {
                match inverse(d, 64, 64) {
                    (m, _) if m >> 64 != 0 && k > 0 => inverse(d >> k, 64 - k, 64),
                    x => x,
                }
            };
            // An even number can be halved first, which saves the 65th bit of the inverse.
            let before = if !signed && inverse(d, 64, 64).0 >> 64 != 0 { before } else { 0 };
            let large = m >> 64 != 0;
            let alone = !signed && !rest && !large;
            if alone && before == 0 {
                self.place_in(b, u, 0, i.a, t);
                self.reserve(b, 2);
                x = RAX;
            } else {
                self.reserve(b, 0);
                self.reserve(b, 2);
                x = Reg(self.get(b, u, i.a, t));
                self.asm.mov_rr(Size::Q, RAX, x);
                if before > 0 {
                    self.asm.shift_ri(Shift::Shr, Size::Q, RAX, before as u8);
                }
            }
            q = RDX;
            self.asm.mov_ri(R11, m as u64);
            self.asm.unary_r(if signed { Unary::IMul } else { Unary::Mul }, Size::Q, R11);
            let mut left = p - 64;
            if signed {
                if m >> 63 != 0 {
                    // Read as a signed number the inverse is 2^64 too small.
                    self.asm.alu_rr(Alu::Add, Size::Q, q, x);
                }
                if left > 0 {
                    self.asm.shift_ri(Shift::Sar, Size::Q, q, left as u8);
                }
                self.asm.mov_rr(Size::Q, RAX, x);
                self.asm.shift_ri(Shift::Shr, Size::Q, RAX, 63);
                self.asm.alu_rr(Alu::Add, Size::Q, q, RAX);
            } else {
                if large {
                    self.asm.mov_rr(Size::Q, RAX, x);
                    self.asm.alu_rr(Alu::Sub, Size::Q, RAX, q);
                    self.asm.shift_ri(Shift::Shr, Size::Q, RAX, 1);
                    self.asm.alu_rr(Alu::Add, Size::Q, q, RAX);
                    left -= 1;
                }
                if left > 0 {
                    self.asm.shift_ri(Shift::Shr, Size::Q, q, left as u8);
                }
            }
        }
        if rest {
            // The sign of the divisor does not matter: the quotient still has that of a positive one.
            match i32::try_from(if w == Size::D { d as i32 as i64 } else { d as i64 }) {
                Ok(v) => self.asm.imul_rri(w, q, q, v),
                Err(_) => {
                    self.asm.mov_ri(R11, d);
                    self.asm.get_rr(Get::IMul, w, q, R11);
                }
            }
            self.asm.unary_r(Unary::Neg, w, q);
            self.asm.alu_rr(Alu::Add, w, q, x);
        } else if by < 0 && signed {
            self.asm.unary_r(Unary::Neg, w, q);
        }
        self.release();
        self.define(n, q.0);
        true
    }

    /// A constant or a slot's address, extended.
    fn whole(&mut self, b: &Body, u: &Unit, n: u32, a: Ref, from: Ty, signed: bool) -> Result<(), Refusal> {
        let d = self.fresh(b, n, Ty::I64);
        match number(b, a) {
            Some(v) => {
                let v = cut(v, from);
                let mask = u64::MAX >> (64 - bits_of(from));
                self.asm.mov_ri(Reg(d), if signed { v as u64 } else { v as u64 & mask });
            }
            None => self.make(b, u, d, a, from),
        }
        self.release();
        self.define(n, d);
        Ok(())
    }

    fn load(&mut self, d: u8, m: Mem, t: Ty) {
        match t {
            Ty::F32 => self.asm.vec_load(VecLoad::MovSs, Xmm(d - 16), m),
            Ty::F64 => self.asm.vec_load(VecLoad::MovSd, Xmm(d - 16), m),
            Ty::V128 | Ty::V256 => self.asm.sized(t).vec_rm(Vec2::MovUps, Xmm(d - 16), m),
            _ if size(t) < Size::D => self.asm.extend_rm(None, size(t), Reg(d), m),
            _ => self.asm.load(size(t), Reg(d), m),
        }
    }

    fn small_copy(&mut self, b: &Body, u: &Unit, i: &Inst, size: u32) {
        let from = self.mem(b, u, i.b, 0);
        let to = self.mem(b, u, i.a, 0);
        if i.aux & Bits::OVERLAP != 0 && size < 16 && !size.is_power_of_two() {
            // Everything is read before anything is written.
            let h = Reg(self.temp(b, false));
            let n = if size > 8 { 8 } else if size > 4 { 4 } else { 2 };
            let end = |m: Mem| Mem { disp: m.disp + (size - n) as i32, ..m };
            self.asm.load(piece(n), R11, from);
            self.asm.load(piece(n), h, end(from));
            self.asm.store(piece(n), to, R11);
            self.asm.store(piece(n), end(to), h);
            return;
        }
        pieces(size, |at, n| {
            let (f, t) = (Mem { disp: from.disp + at as i32, ..from }, Mem { disp: to.disp + at as i32, ..to });
            if n == 16 {
                self.asm.vec_rm(Vec2::MovUps, SCRATCH_XMM, f);
                self.asm.vec_store(VecStore::MovUps, t, SCRATCH_XMM);
            } else {
                self.asm.load(piece(n), R11, f);
                self.asm.store(piece(n), t, R11);
            }
        });
    }

    /// The register for the second result, if that is a truth value that somebody reads.
    fn flag(&mut self, b: &Body, n: u32) -> u8 {
        let k = n as usize + 1;
        if b.insts[k].op == Op::Second && self.v[k].skip == SILENT && self.v[k].uses > 0 { self.temp(b, false) } else { NO }
    }
    /// The condition of a comparison that was made into a number but whose flags are still there.
    fn flags_of(&self, r: Ref) -> Option<Cc> {
        if self.tight && self.fresh_flags.0 != NONE && r == Ref::value(self.fresh_flags.0) && self.asm.holds_flags() { self.fresh_flags.1 } else { None }
    }
    /// The flags of comparison `r` were just used in place of its answer. If this was the last use, the answer need not be made.
    fn answered(&mut self, r: Ref) {
        let Some(v) = self.is_plain(r) else { return };
        let at = self.v[v as usize].loc.reg;
        if at != NO && self.is_last(v) && self.asm.unread(Reg(at)) {
            #[cfg(feature = "check")]
            if let Some(k) = self.marks.iter().rposition(|m| matches!(m.1, crate::follow::Mark::Def(x, _) if x == v)) {
                self.marks.remove(k);
            }
        }
    }
    fn finish_flag(&mut self, b: &Body, n: u32, d: u8, flag: u8, c: Cc) {
        self.asm.hold_flags();
        (self.fresh_flags, self.fresh_sum) = ((NONE, None), NONE);
        if flag != NO {
            self.asm.set(c, Reg(flag));
        }
        self.release();
        self.define(n, d);
        if flag != NO {
            self.second(b, n, flag);
        }
    }
    fn second(&mut self, b: &Body, n: u32, r: u8) {
        let k = n as usize + 1;
        if k < b.insts.len() && b.insts[k].op == Op::Second && self.v[k].uses > 0 {
            self.define(k as u32, r);
        }
    }

    fn change(&mut self, b: &Body, u: &Unit, n: u32, i: &Inst) {
        let (t, s) = (i.ty, size(i.ty));
        let what = Change::ALL[(i.aux >> Atomic::CHANGE) as usize];
        if matches!(what, Change::Xchg | Change::Add | Change::Sub) {
            let m = self.mem(b, u, i.a, 0);
            let avoid = self.pinned;
            let d = self.start_with(b, u, n, i.b, t, avoid);
            match what {
                Change::Xchg => self.asm.swap(Swap::Xchg, s, m, Reg(d)),
                Change::Add => self.asm.swap(Swap::XAdd, s, m, Reg(d)),
                _ => {
                    self.asm.unary_r(Unary::Neg, wide(t), Reg(d));
                    self.asm.swap(Swap::XAdd, s, m, Reg(d));
                }
            }
            self.release();
            self.define(n, d);
            return;
        }
        self.reserve(b, 0);
        let v = Reg(self.get(b, u, i.b, t));
        let m = self.mem(b, u, i.a, 0);
        self.asm.load(s, RAX, m);
        let again = self.asm.label();
        self.asm.place(again);
        self.asm.mov_rr(Size::Q, R11, RAX);
        let w = wide(t);
        match what {
            Change::And => self.asm.alu_rr(Alu::And, w, R11, v),
            Change::Nand => {
                self.asm.alu_rr(Alu::And, w, R11, v);
                self.asm.unary_r(Unary::Not, w, R11);
            }
            Change::Or => self.asm.alu_rr(Alu::Or, w, R11, v),
            Change::Xor => self.asm.alu_rr(Alu::Xor, w, R11, v),
            _ => {
                self.asm.alu_rr(Alu::Cmp, s, RAX, v);
                let c = match what {
                    Change::Max => Cc::L,
                    Change::Min => Cc::G,
                    Change::UMax => Cc::B,
                    _ => Cc::A,
                };
                self.asm.cmov_rr(c, w, R11, v);
            }
        }
        self.asm.swap(Swap::CmpXchg, s, m, R11);
        self.asm.jcc(Cc::Ne, again);
        self.release();
        self.define(n, 0);
    }

    fn float_to_int(&mut self, b: &Body, u: &Unit, n: u32, i: &Inst) {
        let (from, t) = (i.from(), i.ty);
        let single = from == Ty::F32;
        let x = Xmm(self.get(b, u, i.a, from) - 16);
        let d = self.fresh(b, n, t);
        let h = Reg(self.temp(b, false));
        let (to, signed) = (Reg(d), i.aux == 1);
        let cvt = if single { ToInt::CvttSs2Si } else { ToInt::CvttSd2Si };
        let cmp = if single { Vec2::UComiSs } else { Vec2::UComiSd };
        // 2^63 and 2^64.
        let limit = |c: &mut Self, power: u32| {
            let v = if single { ((127 + power) as u64) << 23 } else { ((1023 + power) as u64) << 52 };
            c.float_constant(SCRATCH_XMM, v)
        };
        let q = Size::Q;
        if size(t) == q && !signed {
            let (large, end) = (self.asm.label(), self.asm.label());
            limit(self, 63);
            self.asm.vec_rr(cmp, x, SCRATCH_XMM);
            self.asm.jcc(Cc::Ae, large);
            // Below 2^63, or no number: the smallest integer then, which counts as negative like all that must become 0.
            self.asm.to_int(cvt, q, to, x);
            self.asm.zero(h);
            self.asm.test_rr(q, to, to);
            self.asm.cmov_rr(Cc::S, q, to, h);
            self.asm.jmp(end);
            self.asm.place(large);
            // No number sets the carry, so it never comes here.
            let half = if single { 0x5f00_0000u64 } else { 0x43e0_0000_0000_0000 };
            self.asm.mov_ri(R11, half ^ if single { 1 << 31 } else { 1 << 63 });
            self.asm.from_int(FromInt::MovD, q, SCRATCH_XMM, R11);
            self.asm.vec_rr(if single { Vec2::AddSs } else { Vec2::AddSd }, SCRATCH_XMM, x);
            self.asm.to_int(cvt, q, to, SCRATCH_XMM);
            self.asm.mov_ri(h, 1 << 63);
            self.asm.alu_rr(Alu::Xor, q, to, h);
            // 2^64 and more gave the smallest integer, which is now 0; everything else has its highest bit.
            self.asm.mov_ri(h, u64::MAX);
            self.asm.test_rr(q, to, to);
            self.asm.cmov_rr(Cc::Ns, q, to, h);
            self.asm.place(end);
        } else {
            self.asm.to_int(cvt, q, to, x);
            limit(self, 63);
            self.asm.vec_rr(cmp, x, SCRATCH_XMM);
            self.asm.mov_ri(h, i64::MAX as u64);
            self.asm.cmov_rr(Cc::Ae, q, to, h);
            self.asm.vec_rr(cmp, x, x);
            self.asm.mov_ri(h, 0);
            self.asm.cmov_rr(Cc::P, q, to, h);
            if size(t) != q {
                let bits = bits_of(t);
                let (low, high) = if signed { (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1) } else { (0, (1i64 << bits) - 1) };
                self.asm.mov_ri(h, low as u64);
                self.asm.alu_rr(Alu::Cmp, q, to, h);
                self.asm.cmov_rr(Cc::L, q, to, h);
                self.asm.mov_ri(h, high as u64);
                self.asm.alu_rr(Alu::Cmp, q, to, h);
                self.asm.cmov_rr(Cc::G, q, to, h);
            }
        }
        self.release();
        self.define(n, d);
    }

    // Calls.

    /// Everything needed after the call leaves the registers that the callee may change.
    fn save(&mut self, b: &Body) {
        for r in bits(!self.empty & !self.temps & !KEPT) {
            let v = self.at[r as usize];
            if self.is_last(v) || self.v[v as usize].loc.home {
                continue;
            }
            let mut free = if r < 16 { KEPT & self.empty & self.ints } else { 0 };
            if self.seated {
                let s = self.seat(v);
                free &= if s == NO { !self.reserved } else if s < 32 { 1 << s } else { 0 };
            }
            if free != 0 {
                let known = free & self.used_kept;
                let k = lowest(if known != 0 { known } else { free });
                self.copy_reg(k, r);
                self.free(r);
                self.set(k, v);
            } else {
                self.send_home(b, v);
            }
        }
    }
    /// Code without VEX is slow on some processors while the upper halves are not 0.
    fn clear_upper(&mut self) {
        if self.long {
            self.asm.plain(Plain::ZeroUpper);
        }
    }
    fn forget_changed(&mut self) {
        for r in bits(!self.empty & !KEPT) {
            self.free(r);
        }
        self.remains &= KEPT;
    }
    fn call(&mut self, b: &Body, u: &Unit, _n: u32, i: &Inst, args: &[u32], pad: Option<(Label, bool)>) -> Result<(), Refusal> {
        let sig = *b.sig(i);
        self.save(b);
        if args.len() > 64 {
            return Err("more than 64 arguments");
        }
        if args.len() > sig.args as usize && sig.flags & VARIADIC == 0 {
            return Err("a call with more arguments than its signature");
        }
        let mut given = std::mem::take(&mut self.given);
        given.clear();
        let (_, floats) = places(b, &sig, args, |_, w, a| given.push((w, a)))?;
        for (k, &a) in args.iter().enumerate() {
            let (a, t) = (Ref(a), if given[k].1.size == 8 && given[k].1.ty == Ty::V128 { Ty::F64 } else { given[k].1.ty });
            match given[k].0 {
                Where::Reg(_) => {}
                Where::Stack(off) => match self.source(a) {
                    Src::At(Place::Reg(r)) => self.to_stack(off, r, t),
                    Src::At(Place::Stack(from)) => {
                        let t = if t == Ty::V128 { t } else { Ty::F64 };
                        self.from_stack(SCRATCH_REG, from, t);
                        self.to_stack(off, SCRATCH_REG, t);
                    }
                    Src::Make(r) => {
                        self.make(b, u, 11, r, if is_float(t) { Ty::I64 } else { t });
                        self.to_stack(off, 11, Ty::I64);
                    }
                },
                Where::Bytes(off, size) => {
                    if size > 256 {
                        return Err("an argument of more than 256 bytes on the stack");
                    }
                    let held = match self.source(a) {
                        Src::At(Place::Reg(r)) => Some(Mem::at(Reg(r), 0)),
                        _ => None,
                    };
                    let from = held.unwrap_or(Mem::at(R11, 0));
                    if held.is_none() {
                        self.put(b, u, 11, a, Ty::Ptr);
                    }
                    // Whole words, all through xmm15, because r11 may be the address. Nothing is read beyond the end.
                    for at in (0..size / 8 * 8).step_by(8) {
                        self.asm.vec_load(VecLoad::MovSd, SCRATCH_XMM, Mem { disp: at as i32, ..from });
                        self.to_stack(off + at, SCRATCH_REG, Ty::F64);
                    }
                    let (mut at, mut left) = (size / 8 * 8, size % 8);
                    if left > 0 && size > 8 {
                        // The last eight bytes once more reach back into what is already there.
                        self.asm.vec_load(VecLoad::MovSd, SCRATCH_XMM, Mem { disp: size as i32 - 8, ..from });
                        self.to_stack(off + size - 8, SCRATCH_REG, Ty::F64);
                        left = 0;
                    }
                    while left > 0 {
                        let n = 1 << left.ilog2();
                        if at > 0 && held.is_none() {
                            self.put(b, u, 11, a, Ty::Ptr);
                        }
                        self.asm.load(piece(n), R11, Mem { disp: at as i32, ..from });
                        self.asm.store(piece(n), Self::stack(off + at), R11);
                        (at, left) = (at + n, left - n);
                    }
                }
            }
        }
        let direct = matches!(i.a.kind(), Kind::Sym(_));
        self.moves.clear();
        for (k, &a) in args.iter().enumerate() {
            if let Where::Reg(r) = given[k].0 {
                let from = self.source(Ref(a));
                self.moves.push(Move::new(Place::Reg(r), from, given[k].1.ty));
            }
        }
        // The callee waits in rax, which is never an argument; r11 may be needed for a circle.
        if !direct {
            let from = self.source(i.a);
            self.moves.push(Move::new(Place::Reg(0), from, Ty::Ptr));
        }
        self.make_moves(b, u);
        for (k, _) in args.iter().enumerate() {
            if let (Where::Reg(r), How::ZExt | How::SExt) = (given[k].0, given[k].1.how)
                && r < 16
                && size(given[k].1.ty) < Size::D
                && !plant(202)
            {
                self.widen(Reg(r), Reg(r), given[k].1.ty, given[k].1.how == How::SExt);
            }
        }
        if !direct {
            self.asm.mov_rr(Size::Q, R11, RAX);
        }
        if sig.flags & VARIADIC != 0 {
            self.asm.mov_ri(RAX, floats as u64);
        }
        self.clear_upper();
        let start = self.asm.len();
        match i.a.kind() {
            Kind::Sym(s) => self.asm.call_sym(global(b, s)),
            _ => self.asm.call_r(R11),
        }
        self.pads.push((start, self.asm.len(), pad));
        self.forget_changed();
        self.given = given;
        Ok(())
    }
    fn library(&mut self, b: &Body, u: &Unit, _n: u32, lib: u32, args: &[(Ref, Ty)]) {
        self.save(b);
        self.moves.clear();
        for (k, &(r, ty)) in args.iter().enumerate() {
            let from = self.source(r);
            self.moves.push(Move::new(Place::Reg(ARGS[k]), from, ty));
        }
        self.make_moves(b, u);
        self.clear_upper();
        let start = self.asm.len();
        self.asm.call_sym(lib);
        self.pads.push((start, self.asm.len(), None));
        self.forget_changed();
    }

    // Ends of blocks.

    fn go(&mut self, b: &Body, u: &Unit, to: u32, after: u32) {
        self.make_moves(b, u);
        if to != after {
            self.asm.jmp(self.bl[to as usize].label);
        }
    }

    /// Whether the moves on the way to `first` may be made before it is known that this way is taken: they write only registers that
    /// the way to `other` does not need, and there are few, or this way leads back in a loop.
    fn may_go_ahead(&mut self, b: &Body, first: (u32, &[u32]), other: (u32, &[u32])) -> bool {
        self.plan(b, first.0, first.1, &[]);
        let (count, mut written) = (self.moves.len(), 0u32);
        for m in &self.moves {
            if m.to >= 32 {
                return false;
            }
            written |= 1 << m.to;
        }
        if count > if self.bl[first.0 as usize].seen == WRITTEN { 8 } else { 2 } {
            return false;
        }
        self.plan(b, other.0, other.1, &[]);
        let mut again = 0u32;
        for m in &self.moves {
            if m.from < 32 && written >> m.from & 1 == 1 {
                return false;
            }
            if m.to < 32 {
                again |= 1 << m.to;
            }
        }
        let entry = self.bl[other.0 as usize].entry;
        !self.entries[entry.0 as usize..entry.1 as usize].iter().any(|e| e.loc.reg != NO && (written & !again) >> e.loc.reg & 1 == 1)
    }
    fn is_short_head(&self, b: &Body, to: u32) -> bool {
        let (block, own) = (&b.blocks[to as usize], &self.bl[to as usize]);
        let first = block.start + block.params as u32;
        own.seen == WRITTEN
            && own.loop_end != 0
            && b.blocks[self.block].cold == 0
            && block.end - first <= 6
            && b.insts[block.end as usize - 1].op == Op::Branch
            && !b.insts[first as usize..block.end as usize].iter().any(|i| matches!(i.op, Op::Call | Op::Copy | Op::Set | Op::ThreadAddr))
    }

    fn last_of_block(&mut self, b: &Body, u: &Unit, n: u32, after: u32) -> Result<(), Refusal> {
        let i = b.insts[n as usize];
        match i.op {
            Op::Jump => {
                let l = b.list(i.c);
                self.plan(b, l[0], &l[2..], &[]);
                if self.is_short_head(b, l[0]) {
                    // Back to the head of a loop: its test once more instead of a jump to it. Where its values are is settled.
                    self.make_moves(b, u);
                    return self.one_block(b, u, l[0] as usize, after, false);
                }
                self.go(b, u, l[0], after);
            }
            Op::Branch => {
                let l = b.list(i.c);
                let k = 2 + l[1] as usize;
                let (yes, no) = ((l[0], &l[2..k]), (l[k], &l[k + 2..]));
                let v = match i.a.kind() {
                    Kind::Value(v) => v,
                    _ => {
                        let taken = if settled(b, &i) == Some(1) { yes } else { no };
                        self.plan(b, taken.0, taken.1, &[]);
                        self.go(b, u, taken.0, after);
                        return Ok(());
                    }
                };
                let (cc, not) = if self.v[v as usize].skip == JOINED {
                    let c = b.insts[v as usize];
                    if c.op == Op::Second {
                        let m = b.insts[v as usize - 1];
                        let c = match m.op {
                            Op::CmpXchg => Cc::E,
                            Op::AddC | Op::SubB => Cc::B,
                            Op::MulO => Cc::O,
                            _ => if m.aux == 1 { Cc::O } else { Cc::B },
                        };
                        ([Some(c), None], false)
                    } else {
                        self.compare(b, u, &c)
                    }
                } else if let Some(cc) = self.flags_of(i.a) {
                    // The next block may want the answer itself.
                    if !yes.1.contains(&v) && !no.1.contains(&v) {
                        self.answered(i.a);
                    }
                    ([Some(cc), None], false)
                } else {
                    let r = self.get(b, u, i.a, Ty::I8);
                    self.asm.test_rr(Size::B, Reg(r), Reg(r));
                    ([Some(Cc::Ne), None], false)
                };
                self.drop_temps();
                // All conditions hold: `x`, else `y`.
                let (mut x, mut y) = if not { (no, yes) } else { (yes, no) };
                let mut cc = cc;
                // Whether the way to x and to y needs moves, as far as that is known.
                let mut has = [None; 2];
                // Keep exit copies off the loop path, including the gap between a compare and its branch.
                let exit = |to: u32, stay: u32| stay == after
                    && self.seats.often[to as usize] < self.seats.often[self.block]
                    && self.seats.often[stay as usize] >= self.seats.often[self.block];
                let defer = self.tight && self.seated && cc[1].is_none() && (exit(x.0, y.0) || exit(y.0, x.0));
                if defer {
                    if y.0 == after {
                        (x, y) = (y, x);
                        cc[0] = cc[0].map(Cc::not);
                    }
                } else if cc[1].is_none() && y.0 != after {
                    // The side that needs no moves, or that does not follow, is the one to jump to.
                    self.plan(b, x.0, x.1, &[]);
                    let x_moves = !self.moves.is_empty();
                    self.plan(b, y.0, y.1, &[]);
                    let y_moves = !self.moves.is_empty();
                    has = [Some(x_moves), Some(y_moves)];
                    if !x_moves && (x.0 != after || y_moves) {
                        (x, y) = (y, x);
                        has.swap(0, 1);
                        cc[0] = cc[0].map(Cc::not);
                    }
                } else if cc[1].is_none() {
                    self.plan(b, x.0, x.1, &[]);
                    has[0] = Some(!self.moves.is_empty());
                    if self.moves.is_empty() {
                        (x, y) = (y, x);
                        has.swap(0, 1);
                        cc[0] = cc[0].map(Cc::not);
                    }
                }
                let moves = has[1].unwrap_or_else(|| {
                    self.plan(b, y.0, y.1, &[]);
                    !self.moves.is_empty()
                });
                if !defer && self.tight && b.blocks[self.block].cold == 0 && let [Some(c), None] = cc {
                    // The moves of one way before the condition: then its jump is the condition's, and the other way just follows.
                    let ahead = |s: &Self, way: u32, other: u32| way != after && (other == after || s.bl[way as usize].seen == WRITTEN);
                    let early = if has[0] != Some(false) && ahead(self, x.0, y.0) && self.may_go_ahead(b, x, y) {
                        Some((c, x, y))
                    } else if moves && ahead(self, y.0, x.0) && self.may_go_ahead(b, y, x) {
                        Some((c.not(), y, x))
                    } else {
                        None
                    };
                    if let Some((c, first, other)) = early {
                        self.plan(b, first.0, first.1, &[]);
                        self.asm.hold_flags();
                        self.make_moves(b, u);
                        if !self.asm.holds_flags() {
                            return Err("a move that changes the flags");
                        }
                        #[cfg(feature = "check")]
                        let second = |to: (u32, &[u32])| !std::ptr::eq(to.1.as_ptr(), yes.1.as_ptr());
                        #[cfg(feature = "check")]
                        self.marks.push((self.asm.len(), crate::follow::Mark::Away(second(first))));
                        self.asm.jcc(c, self.bl[first.0 as usize].label);
                        #[cfg(feature = "check")]
                        self.marks.push((self.asm.len(), crate::follow::Mark::Way(second(other))));
                        self.plan(b, other.0, other.1, &[]);
                        self.go(b, u, other.0, after);
                        return Ok(());
                    }
                }
                let away = if defer { self.target(y.0) } else if moves { self.asm.label() } else { self.bl[y.0 as usize].label };
                let moves = moves && !defer;
                #[cfg(feature = "check")]
                let second = |to: (u32, &[u32])| !std::ptr::eq(to.1.as_ptr(), yes.1.as_ptr());
                #[cfg(feature = "check")]
                self.marks.push((self.asm.len(), crate::follow::Mark::Away(second(y))));
                cc.iter().flatten().for_each(|c| self.asm.jcc(c.not(), away));
                #[cfg(feature = "check")]
                self.marks.push((self.asm.len(), crate::follow::Mark::Way(second(x))));
                if has[0] == Some(false) {
                    self.moves.clear();
                } else {
                    self.plan(b, x.0, x.1, &[]);
                }
                self.go(b, u, x.0, if moves { NONE } else { after });
                if moves {
                    self.asm.place(away);
                    #[cfg(feature = "check")]
                    self.marks.push((self.asm.len(), crate::follow::Mark::Way(second(y))));
                    self.plan(b, y.0, y.1, &[]);
                    self.go(b, u, y.0, after);
                }
            }
            Op::Switch => {
                let l = b.list(i.c);
                let r = Reg(self.get(b, u, i.a, i.ty));
                let mask = u64::MAX >> (64 - bits_of(i.ty));
                let mut cases = Vec::with_capacity(l.len() / 3);
                let k = 2 + l[1] as usize;
                let mut at = k;
                while at < l.len() {
                    cases.push((number(b, Ref(l[at])).ok_or("a case that is no number")? & mask, Label(0)));
                    at += 3 + l[at + 2] as usize;
                }
                cases.sort_unstable_by_key(|c| c.0);
                // Taken before the ways are planned: it may send a value to the stack.
                let base = (b.sigs[0].flags & form::NO_JUMP_TABLES == 0 && has_dense(&cases, mask)).then(|| Reg(self.temp(b, false)));
                cases.clear();
                self.plan(b, l[0], &l[2..k], &[]);
                let other = self.target(l[0]);
                let mut k = k;
                while k < l.len() {
                    let v = number(b, Ref(l[k])).ok_or("a case that is no number")? & mask;
                    let m = l[k + 2] as usize;
                    self.plan(b, l[k + 1], &l[k + 3..k + 3 + m], &[]);
                    cases.push((v, self.target(l[k + 1])));
                    k += 3 + m;
                }
                cases.sort_unstable_by_key(|c| c.0);
                if let [.., x, y] = &mut cases[..] && plant(181) {
                    std::mem::swap(&mut x.1, &mut y.1);
                }
                self.cases(i.ty, r, base, &cases, other);
            }
            Op::Return => {
                let l = b.list(i.c);
                let own = b.sigs[0];
                if l.len() > 2 {
                    return Err("more than two results");
                }
                let places = result_places(b, &own);
                self.moves.clear();
                for (k, &r) in l.iter().enumerate() {
                    let from = self.source(Ref(r));
                    self.moves.push(Move::new(Place::Reg(places[k]), from, b.sig_results(&own)[k].ty));
                }
                if let Some(r) = large_result(b) {
                    let from = self.source(r);
                    self.moves.push(Move::new(Place::Reg(0), from, Ty::Ptr));
                }
                self.make_moves(b, u);
                for (k, a) in b.sig_results(&own).iter().enumerate() {
                    if matches!(a.how, How::ZExt | How::SExt) && size(a.ty) < Size::D && !plant(203) {
                        self.widen(Reg(places[k]), Reg(places[k]), a.ty, a.how == How::SExt);
                    }
                }
                self.clear_upper();
                self.epilogues.push(self.asm.len());
                self.asm.room(EPILOGUE);
            }
            Op::Resume => {
                #[cfg(target_os = "windows")]
                return Err("unwinding on Windows");
                #[allow(unreachable_code)]
                self.moves.clear();
                let from = self.source(i.a);
                self.moves.push(Move::new(Place::Reg(7), from, Ty::Ptr));
                self.make_moves(b, u);
                self.clear_upper();
                let start = self.asm.len();
                self.asm.call_sym(LIB + 3);
                self.pads.push((start, self.asm.len(), None));
                self.asm.plain(Plain::Ud2);
            }
            Op::Never | Op::Trap => self.asm.plain(Plain::Ud2),
            Op::Invoke => {
                #[cfg(target_os = "windows")]
                return Err("exception handling on Windows");
                #[allow(unreachable_code)]
                let l = b.list(i.c);
                let count = l[0] as usize;
                let args = &l[1..1 + count];
                let k = 1 + count;
                let m = l[k + 1] as usize;
                let normal = (l[k], &l[k + 2..k + 2 + m]);
                let k = k + 2 + m;
                let landing = (l[k], &l[k + 2..]);
                // What the edges carry must survive the call like everything that lives on.
                let carried = self.reads.len();
                for &r in normal.1.iter().chain(landing.1) {
                    if let Some(v) = self.is_plain(Ref(r)) {
                        self.reads.push(v);
                    }
                }
                let end = self.reads.len();
                for k in carried..end {
                    self.v[self.reads[k] as usize].next = n;
                }
                self.here = (0, 0);
                let label = self.asm.label();
                let catches = b.blocks[landing.0 as usize].landing == 2;
                let done = self.call(b, u, n, &i, args, Some((label, catches)));
                for k in carried..end {
                    self.v[self.reads[k] as usize].next = NONE;
                }
                self.reads.truncate(carried);
                done?;
                self.pinned = 0;
                self.plan(b, landing.0, landing.1, &[0]);
                if self.tight && self.moves.is_empty() {
                    self.pads.last_mut().unwrap().2 = Some((self.bl[landing.0 as usize].label, catches));
                }
                let first = self.later.len() as u32;
                self.later.extend_from_slice(&self.moves);
                if !self.tight || !self.moves.is_empty() {
                    self.stubs.push(Stub { label, to: landing.0, moves: (first, self.later.len() as u32) });
                }
                let r = result_places(b, b.sig(&i));
                self.plan(b, normal.0, normal.1, &r[..i.aux as usize]);
                self.go(b, u, normal.0, after);
            }
            _ => return Err(i.op.name()),
        }
        Ok(())
    }

    /// Jumps through a table to where the value leads. `base` is free, r11 as well.
    fn table(&mut self, t: Ty, r: Reg, base: Reg, cases: &[(u64, Label)], (first, range): (usize, u64), other: Label) {
        let mask = u64::MAX >> (64 - bits_of(t));
        let start = cases[first].0;
        let w = if t == Ty::I64 || t == Ty::Ptr { Size::Q } else { Size::D };
        let less = start.wrapping_add(plant(182) as u64).wrapping_neg();
        match i32::try_from(cut(less & mask, t)) {
            Ok(0) => self.asm.mov_rr(w, R11, r),
            Ok(v) => self.asm.lea(w, R11, Mem::at(r, v)),
            Err(_) => {
                self.asm.mov_ri(R11, less);
                self.asm.alu_rr(Alu::Add, w, R11, r);
            }
        }
        if size(t) < Size::D {
            self.asm.extend_rr(None, size(t), R11, R11);
        }
        if range < mask {
            self.asm.alu_ri(Alu::Cmp, w, R11, range as i32 - plant(184) as i32);
            self.asm.jcc(Cc::A, other);
        }
        let at = self.tables.len() as u32;
        self.asm.lea(Size::Q, base, Mem::sym(TABLE + at, Fix::Rel, 0));
        self.asm.extend_rm(Some(Size::Q), Size::D, R11, Mem::indexed(base, R11, 2, 0));
        self.asm.alu_rr(Alu::Add, Size::Q, R11, base);
        self.asm.jmp_r(R11);
        self.tables.resize(at as usize + range as usize + 1, (other, at));
        for c in cases {
            self.tables[at as usize + (c.0.wrapping_sub(start) & mask) as usize].0 = c.1;
        }
    }

    fn cases(&mut self, t: Ty, r: Reg, base: Option<Reg>, cases: &[(u64, Label)], other: Label) {
        if let Some(base) = base
            && let Some(all) = dense(cases, u64::MAX >> (64 - bits_of(t)))
            && self.tables.len() + (all.1 as usize) < (POOL - TABLE) as usize
        {
            return self.table(t, r, base, cases, all, other);
        }
        let test = |c: &mut Self, v: u64| match i32::try_from(cut(v, t)) {
            Ok(0) => c.asm.test_rr(size(t), r, r),
            Ok(v) => c.asm.alu_ri(Alu::Cmp, size(t), r, v),
            Err(_) => {
                c.asm.mov_ri(R11, v);
                c.asm.alu_rr(Alu::Cmp, size(t), r, R11);
            }
        };
        if cases.len() <= 3 {
            for &(v, to) in cases {
                test(self, v.wrapping_add(plant(183) as u64));
                self.asm.jcc(Cc::E, to);
            }
            return self.asm.jmp(other);
        }
        let (low, high) = cases.split_at(cases.len() / 2);
        let above = self.asm.label();
        test(self, high[0].0);
        self.asm.jcc(Cc::E, high[0].1);
        self.asm.jcc(Cc::A, above);
        self.cases(t, r, base, low, other);
        self.asm.place(above);
        self.cases(t, r, base, &high[1..], other);
    }

    // The frame.

    /// From when to when the content of each slot counts, for those that begin somewhere.
    fn slot_lives(&mut self, b: &Body, all: &mut [Object]) {
        let words = all.len().div_ceil(64);
        if words * b.blocks.len() > 1 << 20 {
            return;
        }
        for i in b.insts.iter().filter(|i| i.op == Op::Live) {
            (all[i.c as usize].from, all[i.c as usize].to) = (NONE, 0);
        }
        // By block: which slots may be live when it begins.
        let mut open = std::mem::take(&mut self.slot_open);
        open.clear();
        open.resize(words * (b.blocks.len() + 1), 0);
        let now = words * b.blocks.len();
        let mut done = false;
        while !done {
            done = true;
            for &k in &self.order {
                let block = b.blocks[k as usize];
                open.copy_within(k as usize * words..(k as usize + 1) * words, now);
                for i in b.insts[block.start as usize..block.end as usize].iter() {
                    let (w, bit) = (now + i.c as usize / 64, 1u64 << (i.c % 64));
                    match i.op {
                        Op::Live => open[w] |= bit,
                        Op::Dead => open[w] &= !bit,
                        _ => {}
                    }
                }
                for &to in &self.ways[self.bl[k as usize].ways.0 as usize..self.bl[k as usize].ways.1 as usize] {
                    for w in 0..words {
                        let (old, new) = (open[to as usize * words + w], open[now + w]);
                        if new & !old != 0 {
                            open[to as usize * words + w] = old | new;
                            // A block that was already looked at has to be looked at again.
                            done = false;
                        }
                    }
                }
            }
        }
        for &k in &self.order {
            let (block, first) = (b.blocks[k as usize], self.first[k as usize].0);
            let end = first + block.end - block.start;
            for w in 0..words {
                for bit in ones(open[k as usize * words + w]) {
                    let x = &mut all[w * 64 + bit];
                    (x.from, x.to) = (x.from.min(first), x.to.max(first));
                }
            }
            open.copy_within(k as usize * words..(k as usize + 1) * words, now);
            for (n, i) in b.insts[block.start as usize..block.end as usize].iter().enumerate() {
                let (w, bit) = (now + i.c as usize / 64, 1u64 << (i.c % 64));
                match i.op {
                    Op::Live => {
                        open[w] |= bit;
                        all[i.c as usize].from = all[i.c as usize].from.min(first + n as u32);
                    }
                    Op::Dead if open[w] & bit != 0 => {
                        open[w] &= !bit;
                        all[i.c as usize].to = all[i.c as usize].to.max(first + n as u32);
                    }
                    _ => {}
                }
            }
            for w in 0..words {
                for bit in ones(open[now + w]) {
                    let x = &mut all[w * 64 + bit];
                    x.to = x.to.max(end);
                }
            }
        }
        self.slot_open = open;
    }

    /// Gives slots and homes their places: who is named most often for its size comes next to rsp, and homes whose values never
    /// live together share theirs. Time is counted in instructions, in the order in which the blocks were written.
    fn lay_out(&mut self, b: &Body) {
        let mut all = std::mem::take(&mut self.objects);
        all.clear();
        for (k, s) in b.slots.iter().enumerate() {
            let (Const::Bits(size), Const::Bits(align)) = (s.size, s.align) else { unreachable!() };
            let size = size as u32 + if align > 16 { align as u32 - 16 } else { 0 };
            all.push(Object { name: k as u32, size, align: align.clamp(1, 16) as u32, count: 0, from: 0, to: NONE });
        }
        let slots = all.len();
        let come_and_go = self.share_slots && b.insts.iter().any(|i| i.op == Op::Live);
        if !self.homed.is_empty() || come_and_go {
            let mut at = 0;
            self.first.clear();
            self.first.resize(b.blocks.len(), (NONE, NONE, 0));
            for &k in &self.order {
                self.first[k as usize].0 = at;
                at += b.blocks[k as usize].end - b.blocks[k as usize].start;
                // Parameters get their values where the ways in begin.
                for w in self.bl[k as usize].ways.0..self.bl[k as usize].ways.1 {
                    let to = &mut self.first[self.ways[w as usize] as usize];
                    (to.1, to.2) = (to.1.min(at - 1), to.2.max(at - 1));
                }
            }
            for &v in &self.homed {
                if v == NONE {
                    all.push(Object { name: 0, size: if self.long { 32 } else { 16 }, align: 16, count: 0, from: 0, to: NONE });
                    continue;
                }
                let k = b.blocks.partition_point(|x| x.start <= v) - 1;
                let (block, first) = (b.blocks[k], self.first[k]);
                let own = self.v[v as usize];
                let (mut from, mut to) = (first.0 + v - block.start, first.0 + if own.global == NONE { own.last.max(v) } else { block.end } - block.start);
                if v < block.start + block.params as u32 {
                    from = first.0.min(first.1);
                    to = to.max(first.2);
                }
                let size = room(b.insts[v as usize].result());
                all.push(Object { name: v, size, align: size.min(16), count: 0, from, to });
            }
            // Which values live on into each block.
            self.out.fill(0);
            for &v in self.homed.iter().filter(|v| **v != NONE) {
                let g = self.v[v as usize].global;
                if g != NONE {
                    self.out[g as usize / 64] |= 1 << (g % 64);
                }
            }
            for &k in &self.order {
                let (block, first) = (b.blocks[k as usize], self.first[k as usize].0);
                for w in 0..self.words {
                    for g in ones(self.live[k as usize * self.words + w] & self.out[w]) {
                        let home = self.v[self.globals[w * 64 + g] as usize].home;
                        let x = &mut all[slots + ((home - HOMES) / 16) as usize];
                        x.from = x.from.min(first);
                        x.to = x.to.max(first + block.end - block.start);
                    }
                }
            }
        }
        if come_and_go {
            self.slot_lives(b, &mut all[..slots]);
        }
        for &(_, name) in &self.asm.waits {
            match name {
                CALLER | crate::x64::ZERO | crate::x64::KEEP | crate::x64::UNREAD => {}
                OBJECT.. => all[slots + (name - OBJECT) as usize].count += 1,
                _ => all[name as usize - 1].count += 1,
            }
        }
        for (k, x) in all.iter_mut().enumerate() {
            x.name = k as u32;
        }
        // Nobody names it, so it needs no place.
        all.retain(|x| x.count > 0);
        all.sort_unstable_by_key(|x| (std::cmp::Reverse(((x.count as u64) << 20) / x.size.max(1) as u64), x.name));
        let base = self.frame_end;
        let mut end = base;
        self.placed.clear();
        for (n, x) in all.iter().enumerate() {
            let fit = |at: u32| at.next_multiple_of(x.align);
            let mut at = fit(base);
            if n < SHARERS {
                for p in &self.placed {
                    if p.0 >= at + x.size {
                        break;
                    }
                    if p.1 > at && p.2 <= x.to && x.from <= p.3 {
                        at = fit(p.1);
                    }
                }
                let k = self.placed.partition_point(|p| p.0 <= at);
                self.placed.insert(k, (at, at + x.size, x.from, x.to));
            } else {
                at = fit(end);
            }
            end = end.max(at + x.size);
            if (x.name as usize) < slots {
                self.slot_at[x.name as usize] = at;
            } else {
                self.homed[x.name as usize - slots] = at;
            }
        }
        self.frame_end = end;
        self.objects = all;
    }

    fn end(&mut self, start: u32, relocs: usize, fp: bool) -> Result<u32, Refusal> {
        #[cfg(not(target_os = "windows"))]
        const ORDER: [u8; 6] = [5, 15, 14, 13, 12, 3];
        #[cfg(target_os = "windows")]
        const ORDER: [u8; 8] = [5, 6, 7, 15, 14, 13, 12, 3];
        const DWARF: [u8; 16] = [0, 2, 1, 3, 7, 6, 4, 5, 8, 9, 10, 11, 12, 13, 14, 15];
        if fp {
            debug_assert_eq!(self.used_kept & (1 << RBP.0), 0);
            self.used_kept |= 1 << RBP.0;
        }
        let saved = ORDER.into_iter().filter(|r| self.used_kept >> r & 1 == 1);
        let count = saved.clone().count() as u32;
        let leaf = self.pads.is_empty();
        let mut size = self.frame_end.next_multiple_of(8);
        if (size + 8 * count + 8) % 16 != 0 && !(leaf && size == 0 && !self.aligned) {
            size += 8;
        }
        for &(at, off) in &self.patches {
            let far = size + 8 * count + 8 + off;
            self.asm.code[at as usize..][..4].copy_from_slice(&far.to_le_bytes());
        }
        let caller = size + 8 * count + 8;
        // The prologue ends where the body begins, so the function starts somewhat later than its room.
        let mut p = std::mem::take(&mut self.small);
        p.clear();
        let mut far = 8;
        debug_assert!(self.frame.is_empty());
        for r in saved.clone() {
            p.push(Reg(r));
            far += 8;
            self.frame.push((p.len(), Frame::Size(far)));
            self.frame.push((p.len(), Frame::Saved(DWARF[r as usize], far)));
            if fp && r == RBP.0 {
                p.mov_rr(Size::Q, RBP, RSP);
            }
        }
        #[cfg(target_os = "windows")]
        if size >= 4096 {
            return Err("a frame of 4096 bytes or more on Windows");
        }
        #[cfg(not(target_os = "windows"))]
        if size >= 4096 {
            // Each page is touched in turn, so that the guard page is not jumped over.
            p.mov_rr(Size::Q, Reg(11), RSP);
            let pages = size / 4096;
            p.alu_ri(Alu::Sub, Size::Q, Reg(11), (pages * 4096) as i32);
            let l = p.label();
            // rsp moves in the loop, r11 stands still.
            self.frame.push((p.len(), Frame::Base(11, far + pages * 4096)));
            p.place(l);
            p.alu_ri(Alu::Sub, Size::Q, RSP, 4096);
            p.store_i(Size::Q, Mem::at(RSP, 0), 0);
            p.alu_rr(Alu::Cmp, Size::Q, RSP, Reg(11));
            p.jcc(Cc::Ne, l);
            p.finish(0, 0, |_, _| {});
            self.frame.push((p.len(), Frame::Base(7, far + pages * 4096)));
            if size % 4096 != 0 {
                p.alu_ri(Alu::Sub, Size::Q, RSP, (size % 4096) as i32);
            }
        } else if size > 0 {
            p.alu_ri(Alu::Sub, Size::Q, RSP, size as i32);
        }
        #[cfg(target_os = "windows")]
        if size > 0 {
            p.alu_ri(Alu::Sub, Size::Q, RSP, size as i32);
        }
        if size > 0 {
            self.frame.push((p.len(), Frame::Size(far + size)));
        }
        if p.len() > PROLOGUE {
            return Err("a long prologue");
        }
        let begin = start + PROLOGUE - p.len();
        self.asm.code[begin as usize..][..p.code.len()].copy_from_slice(&p.code);
        self.frame.iter_mut().for_each(|f| f.0 += begin);
        self.epilogues.sort_unstable();
        // Every way out has the same bytes.
        p.clear();
        let first = self.frame.len();
        if !self.epilogues.is_empty() {
            let mut far = far + size;
            self.frame.push((0, Frame::Remember));
            if size > 0 {
                p.alu_ri(Alu::Add, Size::Q, RSP, size as i32);
                far -= size;
                self.frame.push((p.len(), Frame::Size(far)));
            }
            for r in saved.clone().rev() {
                p.pop(Reg(r));
                far -= 8;
                self.frame.push((p.len(), Frame::Size(far)));
            }
            p.plain(Plain::Ret);
            self.frame.push((p.len(), Frame::Restore));
            debug_assert!(p.len() <= EPILOGUE);
            self.asm.cut_rooms(p.len());
        }
        let last = self.frame.len();
        for (k, &at) in self.epilogues.iter().enumerate() {
            self.asm.code[at as usize..][..p.code.len()].copy_from_slice(&p.code);
            if k > 0 {
                self.frame.extend_from_within(first..last);
            }
        }
        for (f, at) in self.frame[first..].chunks_exact_mut((last - first).max(1)).zip(&self.epilogues) {
            f.iter_mut().for_each(|f| f.0 += at);
        }
        self.small = p;
        if self.tight {
            let (slot_at, homed) = (&self.slot_at, &self.homed);
            self.asm.settle(|name| match name {
                CALLER => caller,
                OBJECT.. => homed[(name - OBJECT) as usize],
                _ => slot_at[name as usize - 1],
            });
        }
        if self.asm.track {
            self.asm.track = false;
            #[cfg(feature = "check")]
            let before = self.keep_loose.then(|| (self.asm.snapshot(relocs), self.pads.clone()));
            let hot = &self.hot;
            self.asm.merge_tails(|at| hot[hot.partition_point(|h| h.0 <= at) - 1].1, &mut self.cuts);
            #[cfg(feature = "check")]
            {
                self.loose = before.filter(|_| !self.cuts.is_empty());
            }
            if !self.cuts.is_empty() {
                // What was said about the bytes that are gone goes to the jump behind them. No call is among them.
                let cuts = &self.cuts;
                let out = |at: &mut u32| {
                    if let Some(c) = crate::x64::cut_at(cuts, *at) {
                        *at = c.to;
                    }
                };
                self.lines.iter_mut().for_each(|l| out(&mut l.0));
                // A shared tail also has incoming edges from the removed copies.
                for r in &mut self.registers {
                    for cut in cuts {
                        if r.start < cut.to && cut.from < r.end {
                            r.end = cut.from;
                        }
                        if r.start < cut.like + (cut.to - cut.from) && cut.like < r.end {
                            r.end = cut.like;
                        }
                    }
                }
                self.pads.iter_mut().for_each(|p| (out(&mut p.0), out(&mut p.1)).1);
                // The prologue or a full epilogue can end exactly where the removed bytes start.
                // Its unwind rule still begins there, at the next surviving instruction.
                debug_assert!(self.frame.iter().all(|&(at, _)| crate::x64::cut_at(cuts, at).is_none_or(|c| at == c.from)));
            }
        }
        let mut shifts = std::mem::take(&mut self.shifts);
        shifts.clear();
        shifts.push((0, 0));
        self.asm.finish_at(start, begin, relocs, |at, by| shifts.push((at, by)));
        // Most questions come in order, so the answer is near the last one.
        let mut near = 0;
        let mut new = |at: u32| {
            let fits = |k: usize| shifts[k].0 <= at && shifts.get(k + 1).is_none_or(|s| s.0 > at);
            if !fits(near) {
                near = if near + 1 < shifts.len() && fits(near + 1) { near + 1 } else { shifts.partition_point(|s| s.0 <= at) - 1 };
            }
            at - shifts[near].1 - begin
        };
        for f in &mut self.frame {
            f.0 = new(f.0);
        }
        for l in &mut self.lines {
            l.0 = new(l.0);
        }
        self.registers.retain_mut(|r| {
            if r.end <= r.start {
                return false;
            }
            r.start = new(r.start);
            r.end = new(r.end);
            r.register = DWARF[r.register as usize];
            r.start < r.end
        });
        self.registers.sort_unstable_by_key(|r| r.watch);
        #[cfg(feature = "check")]
        for m in &mut self.marks {
            m.0 = new(m.0);
        }
        if let Some(l) = self.lines.first_mut() {
            l.0 = 0;
        }
        for &(a, z, pad) in &self.pads {
            self.rows.push(Row { start: new(a), end: new(z), pad: pad.map(|(l, c)| (self.asm.at(l) - begin, c)) });
        }
        self.shifts = shifts;
        self.code_end = self.asm.len();
        self.asm.behind(relocs, &self.pool, &self.tables);
        Ok(begin)
    }
}

#[cfg(all(test, not(target_os = "windows")))]
#[test]
fn restore_at_the_start_of_a_merged_tail() {
    let mut c = Compiler::default();
    c.tight = true;
    c.used_kept = KEPT;
    c.frame_end = 256;
    c.asm.nop(PROLOGUE);
    c.asm.track = true;
    c.hot.push((0, false));
    let target = c.asm.label();
    c.asm.mov_ri(Reg(0), 42);
    c.asm.jmp(target);
    c.epilogues.push(c.asm.len());
    c.asm.room(EPILOGUE);
    let after_return = c.asm.len();
    c.asm.mov_ri(Reg(0), 42);
    c.asm.jmp(target);
    let next = c.asm.label();
    c.asm.place(next);
    c.asm.plain(Plain::Ret);
    c.asm.place(target);
    c.asm.plain(Plain::Ret);
    let begin = c.end(0, 0, false).unwrap();
    assert_eq!(c.cuts[0].from, after_return);
    let &(at, change) = c.frame.last().unwrap();
    assert_eq!(change, Frame::Restore);
    assert_eq!(c.asm.code[(begin + at - 1) as usize], 0xc3);
    assert_eq!(begin + at, c.asm.at(next));
}

impl Asm {
    /// The constants and jump tables, behind the code.
    fn behind(&mut self, relocs: usize, pool: &[u64], all: &[(Label, u32)]) {
        if !pool.is_empty() || !all.is_empty() {
            let code = &mut self.code;
            code.resize(code.len().next_multiple_of(8), 0xcc);
            let pool_at = code.len() as u32;
            pool.iter().for_each(|v| code.extend(v.to_le_bytes()));
            let tables = code.len() as u32;
            let mut left = relocs;
            for k in relocs..self.relocs.len() {
                let r = self.relocs[k];
                if (TABLE..LIB).contains(&r.sym) {
                    let to = if r.sym < POOL { tables + 4 * (r.sym - TABLE) } else { pool_at + 8 * (r.sym - POOL) };
                    let far = to as i32 + r.add - r.at as i32;
                    code[r.at as usize..][..4].copy_from_slice(&far.to_le_bytes());
                } else {
                    self.relocs[left] = r;
                    left += 1;
                }
            }
            self.relocs.truncate(left);
            for &(to, first) in all {
                let far = self.at(to).wrapping_sub(tables + 4 * first);
                self.code.extend(far.to_le_bytes());
            }
        }
    }
}

/// Whether a table pays for these sorted cases: the number of the case it begins with, and the distance to its last one. It begins
/// behind the widest gap, so numbers on both sides of zero are close to each other as well.
pub(crate) fn dense<T>(cases: &[(u64, T)], mask: u64) -> Option<(usize, u64)> {
    let n = cases.len();
    if n < 5 {
        return None;
    }
    let gap = |k: usize| cases[k].0.wrapping_sub(cases[(k + n - 1) % n].0) & mask;
    let first = (0..n).max_by_key(|&k| (gap(k), n - k)).unwrap();
    let range = cases[(first + n - 1) % n].0.wrapping_sub(cases[first].0) & mask;
    (range < 8 * n as u64).then_some((first, range))
}
/// Whether `cases` will come to a table on its way through halves.
/// Mistakes made on purpose, to see that `follow` finds them: 181 two cases change places, 182 a table begins one late, 183 a case is
/// compared with the next number, 184 a table's last row is out of reach, 202 a narrow argument and 203 a narrow result go out without their extension. `FILL_PLANT`, only with the check built in.
#[cfg(feature = "check")]
fn plant(k: u32) -> bool {
    static PLANT: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *PLANT.get_or_init(|| form::switch("FILL_PLANT").ok().and_then(|v| v.parse().ok()).unwrap_or(0)) == k
}
#[cfg(not(feature = "check"))]
const fn plant(_: u32) -> bool {
    false
}
fn has_dense(cases: &[(u64, Label)], mask: u64) -> bool {
    let n = cases.len();
    n >= 5 && (dense(cases, mask).is_some() || has_dense(&cases[..n / 2], mask) || has_dense(&cases[n / 2 + 1..], mask))
}

/// Offsets and lengths of the pieces of a copy. The last one may cover some bytes twice.
fn pieces(size: u32, mut f: impl FnMut(u32, u32)) {
    let mut at = 0;
    let largest = [16, 8, 4, 2, 1].into_iter().find(|n| *n <= size).unwrap();
    while at + largest <= size {
        f(at, largest);
        at += largest;
    }
    if at < size {
        // The smallest piece that covers the rest, ending at the end.
        let n = (size - at).next_power_of_two();
        f(size - n, n);
    }
}
fn piece(n: u32) -> Size {
    match n {
        1 => Size::B,
        2 => Size::W,
        4 => Size::D,
        _ => Size::Q,
    }
}
/// The address of a slot, unless it needs more alignment than the frame has: then it is a value like others.
pub(crate) fn fixed_slot(b: &Body, v: u32) -> bool {
    let i = &b.insts[v as usize];
    i.op == Op::SlotAddr && matches!(b.slots[i.c as usize].align, Const::Bits(0..=16))
}
fn global(b: &Body, s: u32) -> u32 {
    match b.syms[s as usize] {
        Sym::Global(g) => g as u32,
        _ => unreachable!("a template"),
    }
}

/// The constant part of an `Offset`, if its other parts fit an address.
fn far_of(b: &Body, i: &Inst) -> Option<i32> {
    match i.b.kind() {
        Kind::Value(_) => Some(i.c as i32),
        Kind::Int(_) | Kind::Const(_) => i32::try_from((number(b, i.b)? as i64).checked_mul(1 << i.aux)?.checked_add(i.c as i32 as i64)?).ok(),
        Kind::Sym(_) => None,
    }
}
/// Whether a copy or a fill is made of a few moves, which can take in the step that leads to its address `r`.
fn moves_from(b: &Body, i: &Inst, r: Ref) -> bool {
    let few = match (i.op, number(b, Ref(i.c))) {
        (Op::Copy, Some(size)) => size <= 16 || size <= 128 && i.aux & Bits::OVERLAP == 0,
        (Op::Set, Some(size)) => size <= 128 && number(b, i.b).is_some(),
        _ => false,
    };
    few && {
        let Kind::Value(v) = r.kind() else { return true };
        let step = &b.insts[v as usize];
        step.op != Op::Offset || far_of(b, step).is_none_or(|far| far.checked_add(128).is_some())
    }
}
/// Whether a load or store can take in the step that leads to its address: both distances together have to fit.
fn reaches(b: &Body, i: &Inst) -> bool {
    let Kind::Value(v) = i.a.kind() else { return true };
    let step = &b.insts[v as usize];
    step.op != Op::Offset || far_of(b, step).is_none_or(|far| far.checked_add(i.c as i32).is_some())
}
/// Where the caller of a C function wants a large result. Its address goes back in rax.
pub(crate) fn large_result(b: &Body) -> Option<Ref> {
    let own = b.sigs[0];
    if own.conv == Conv::Rust && !cfg!(target_os = "windows") {
        return None;
    }
    let at = b.sig_args(&own).iter().position(|a| a.how == How::Result)?;
    Some(Ref::value(b.blocks[0].start + at as u32))
}
/// The only way that a branch on a constant takes: 1 for the first, 2 for the second.
pub(crate) fn settled(b: &Body, i: &Inst) -> Option<u32> {
    let is_value = matches!(i.a.kind(), Kind::Value(_));
    (i.op == Op::Branch && !is_value).then(|| if number(b, i.a).unwrap_or(1) & 0xff != 0 { 1 } else { 2 })
}
pub(crate) fn number(b: &Body, r: Ref) -> Option<u64> {
    match r.kind() {
        Kind::Int(v) => Some(v as i64 as u64),
        Kind::Const(c) => match b.consts[c as usize] {
            Const::Bits(v) => Some(v),
            _ => None,
        },
        _ => None,
    }
}

/// Of a comparison of a sum with one of the numbers in it: the addition, and whether this asks for its carry or for none.
pub(crate) fn sum_compared(b: &Body, i: &Inst) -> Option<(u32, bool)> {
    if i.op != Op::Cmp || !matches!(i.ty, Ty::I32 | Ty::I64) {
        return None;
    }
    let (sum, part, less) = match Cond::ALL[i.aux as usize] {
        Cond::ULt => (i.a, i.b, true),
        Cond::UGe => (i.a, i.b, false),
        Cond::UGt => (i.b, i.a, true),
        Cond::ULe => (i.b, i.a, false),
        _ => return None,
    };
    let Kind::Value(v) = sum.kind() else { return None };
    let m = &b.insts[v as usize];
    (m.op == Op::Add && m.ty == i.ty && (m.a == part || m.b == part)).then_some((v, less))
}

/// A small multiple of `a`, as `times << scale`, that an addition can take in.
fn multiple(b: &Body, i: &Inst) -> Option<(u8, u64)> {
    if !matches!(i.ty, Ty::I32 | Ty::I64) {
        return None;
    }
    let v = number(b, i.b)?;
    let (scale, times) = match i.op {
        Op::Shl => (v, 1),
        Op::Mul if v > 0 => (v.trailing_zeros() as u64, v >> v.trailing_zeros()),
        _ => return None,
    };
    ((1..=3).contains(&scale) && matches!(times, 1 | 3 | 5 | 9)).then_some((scale as u8, times))
}
/// The bits of a whole number that may be ones. Numbers with none in common are added by `or`, too.
fn may_be_set(b: &Body, r: Ref, depth: u32) -> u64 {
    if let Some(v) = number(b, r) {
        return v;
    }
    let Kind::Value(v) = r.kind() else { return u64::MAX };
    let i = &b.insts[v as usize];
    let all = match i.ty {
        Ty::I8 => 0xff,
        Ty::I16 => 0xffff,
        Ty::I32 => 0xffff_ffff,
        _ => u64::MAX,
    };
    if depth == 4 {
        return all;
    }
    let of = |r| may_be_set(b, r, depth + 1);
    let shift = || number(b, i.b).filter(|&k| k < 64 - all.leading_zeros() as u64).map(|k| k as u32);
    all & match i.op {
        Op::Cmp => 1,
        Op::ZExt => of(i.a),
        Op::And => of(i.a) & of(i.b),
        Op::Or | Op::Xor => of(i.a) | of(i.b),
        Op::Shl => shift().map_or(all, |k| of(i.a) << k),
        Op::LShr => shift().map_or(all, |k| of(i.a) >> k),
        _ => all,
    }
}
/// Which operand the addition or subtraction `n` takes in: a small multiple, or a comparison whose answer may still be in the carry.
/// A few instructions before it at most, because what that one reads has to stay in registers until here.
fn takes_in(b: &Body, n: u32, start: u32) -> Option<u32> {
    let i = &b.insts[n as usize];
    if !matches!(i.ty, Ty::I32 | Ty::I64) || i.a == i.b {
        return None;
    }
    let fits = |r: Ref, other: Ref| match r.kind() {
        Kind::Value(v) if v >= start && v + 8 > n && matches!(other.kind(), Kind::Value(_)) => {
            let m = &b.insts[v as usize];
            let good = match m.op {
                Op::ZExt => {
                    i.op != Op::Or
                        && matches!(m.a.kind(), Kind::Value(c) if c >= start && {
                            let c = &b.insts[c as usize];
                            c.op == Op::Cmp && matches!(Cond::ALL[c.aux as usize], Cond::ULt | Cond::UGe | Cond::UGt | Cond::ULe)
                        })
                }
                Op::Shl | Op::Mul => i.op != Op::Sub && matches!(m.a.kind(), Kind::Value(_)) && multiple(b, m).is_some() && (i.op == Op::Add || may_be_set(b, r, 0) & may_be_set(b, other, 0) == 0),
                _ => false,
            };
            good.then_some(v)
        }
        _ => None,
    };
    fits(i.b, i.a).or_else(|| if i.op != Op::Sub { fits(i.a, i.b) } else { None })
}

/// `n` adds or subtracts with the carry that the instruction right before it makes.
fn carries_on(b: &Body, n: u32, start: u32) -> bool {
    let i = &b.insts[n as usize];
    if !matches!(i.op, Op::AddC | Op::SubB) || n < start + 2 || !matches!(Ref(i.c).kind(), Kind::Value(v) if v + 1 == n) || b.insts[n as usize - 1].op != Op::Second {
        return false;
    }
    let m = &b.insts[n as usize - 2];
    matches!(m.op, Op::AddC | Op::SubB) || matches!(m.op, Op::AddO | Op::SubO) && m.aux == 0
}
