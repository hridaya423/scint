//! AArch64 lowering for Apple Silicon. Local values prefer caller-saved registers.
//! Live-through values use x19..x28 with the corresponding compact-unwind records.
mod colors;

use crate::arm64::{Asm, Cond as Ac, Fix, Label, Size as Asz, SP, X9, X10, X11, X12, X13, X14, X16, X17};
use crate::compile::{Frame, Unit};
use form::{Atomic, Body, Change, Cond, Const, Conv, How, Inst, Kind, Mem as Bits, Op, Ref, Sig, Sym, Ty, VARIADIC, order};


pub type Refusal = &'static str;
pub const LIB: u32 = 0xffff_ff00;
/// Library symbols by index. `LIB + i` in a relocation names `LIBS[i]`.
pub const LIBS: [&str; 5] = ["memcpy", "memmove", "memset", "_Unwind_Resume", "__tlv_bootstrap"];

const NONE: u32 = u32::MAX;
// Frame offsets are limited to 1 GiB. The high bit distinguishes a register from a spill.
const REGISTER: u32 = 1 << 31;
const STACK_ADDRESS: u32 = 1 << 30;
fn register(home: u32) -> Option<u8> {
    (home >= REGISTER && home != NONE).then_some(home as u8)
}
const X0R: u8 = 0;
const X1R: u8 = 1;
const X8R: u8 = 8;
const X15R: u8 = 15;

fn is_float(t: Ty) -> bool {
    matches!(t, Ty::F32 | Ty::F64 | Ty::V128 | Ty::V256)
}
fn is64(t: Ty) -> bool {
    matches!(t, Ty::I64 | Ty::Ptr)
}
fn small_memory(i: &Inst) -> bool {
    i.aux & (Bits::VOLATILE | Bits::ORDER) == 0
        && matches!(Ref(i.c).kind(), Kind::Int(n) if (0..=64).contains(&n) || (65..=128).contains(&n) && n % 8 == 0)
}

fn bytes(t: Ty) -> u32 {
    t.bytes()
}
fn mem_size(t: Ty) -> Asz {
    match t {
        Ty::I8 => Asz::B,
        Ty::I16 => Asz::H,
        Ty::I32 | Ty::F32 => Asz::W,
        _ => Asz::X,
    }
}
fn fp_code(t: Ty) -> u8 {
    match t {
        Ty::F32 => 2,
        Ty::F64 => 3,
        Ty::V128 => 4,
        _ => 3,
    }
}

/// Where a signature argument travels.
#[derive(Clone, Copy, Debug)]
enum Where {
    Int(u8),
    Float(u8),
    Pair(u8, u8),
    Stack(u32),
    Bytes(u32, u32),
    Result,
}

#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub start: u32,
    pub end: u32,
    pub pad: Option<(u32, bool)>,
}

/// Argument placement for the Darwin AArch64 ABI (AAPCS64 + Darwin PCS extensions decided by rustc's FnAbi).
fn places(b: &Body, s: &Sig, mut f: impl FnMut(usize, Where)) -> Result<u32, Refusal> {
    let (mut ints, mut floats, mut stack) = (0usize, 0usize, 0u32);
    let mut rest: Option<bool> = None;
    let args = b.sig_args(s);
    for (k, a) in args.iter().enumerate() {
        if s.flags & VARIADIC != 0 && a.flags & form::ARM_VARIADIC != 0 {
            ints = 8;
            floats = 8;
            stack = stack.next_multiple_of(8);
        }
        if a.flags & form::ARM_CONTINUATION != 0 {
            continue;
        }
        if args.get(k + 1).is_some_and(|x| x.flags & form::ARM_CONTINUATION != 0) {
            let group = &args[k..k+2];
            if is_float(a.ty) {
                let width = |x: &form::Arg| if x.flags & form::ARM_FLOAT_PAIR != 0 { 2 } else { 1 };
                let count = width(a) + width(&group[1]);
                if floats + count > 8 {
                    floats = 8;
                }
                for (offset, x) in group.iter().enumerate() {
                    let lanes = width(x);
                    let size = if lanes == 2 { x.size } else { bytes(x.ty) };
                    let lane_size = size / lanes as u32;
                    if floats == 8 {
                        stack = stack.next_multiple_of(lane_size);
                        f(k + offset, Where::Stack(stack));
                        stack += size;
                    } else {
                        let loc = if lanes == 2 { Where::Pair(floats as u8, lane_size.trailing_zeros() as u8) } else { Where::Float(floats as u8) };
                        f(k + offset, loc);
                        floats += lanes;
                    }
                }
            } else if ints + 2 <= 8 {
                f(k, Where::Int(ints as u8));
                f(k + 1, Where::Int(ints as u8 + 1));
                ints += 2;
            } else {
                ints = 8;
                stack = stack.next_multiple_of(if a.align == 4 { 16 } else { 8 });
                f(k, Where::Stack(stack));
                f(k + 1, Where::Stack(stack + 8));
                stack += 16;
            }
            continue;
        }
        if a.how == How::Result {
            f(k, Where::Result);
            continue;
        }
        if a.how == How::Stack {
            if a.align > 4 {
                return Err("an argument on the stack with more than 16 bytes alignment");
            }
            stack = stack.next_multiple_of(1 << a.align);
            f(k, Where::Bytes(stack, a.size));
            stack += a.size;
        } else if a.ty == Ty::V256 {
            return Err("a vector of 32 bytes");
        } else if is_float(a.ty) {
            if floats < 8 {
                f(k, Where::Float(floats as u8));
                floats += 1;
            } else {
                let (n, align) = match a.ty {
                    Ty::V128 if a.size == 8 => (8u32, 3u8),
                    Ty::V128 => (16u32, 4u8),
                    Ty::F32 => (4u32, 2u8),
                    _ => (8u32, 3u8),
                };
                stack = stack.next_multiple_of(1 << align);
                f(k, Where::Stack(stack));
                stack += n;
            }
        } else {
            let first = rest.is_none() && a.ty == Ty::I64 && a.align == 4;
            let on_stack = rest.take().unwrap_or(ints + first as usize >= 8);
            if first {
                rest = Some(on_stack);
            }
            if on_stack {
                let (n, align) = match a.ty {
                    Ty::I8 => (1u32, 0u8),
                    Ty::I16 => (2u32, 1u8),
                    Ty::I32 => (4u32, 2u8),
                    _ => (8u32, 3u8),
                };
                let align = if a.align > align { a.align } else { align };
                stack = stack.next_multiple_of(1 << align);
                f(k, Where::Stack(stack));
                stack += n;
            } else {
                if ints >= 8 {
                    return Err("too many integer arguments");
                }
                f(k, Where::Int(ints as u8));
                ints += 1;
            }
        }
    }
    Ok(stack)
}

fn result_places(b: &Body, s: &Sig, mut f: impl FnMut(usize, Where)) -> Result<(), Refusal> {
    let results = b.sig_results(s);
    if results.first().is_some_and(|a| a.flags & form::ARM_FLOAT_PAIR != 0) {
        let mut fp = 0;
        for (k, a) in results.iter().enumerate() {
            if a.flags & form::ARM_FLOAT_PAIR != 0 {
                f(k, Where::Pair(fp, (a.size / 2).trailing_zeros() as u8));
                fp += 2;
            } else {
                f(k, Where::Float(fp));
                fp += 1;
            }
        }
        return Ok(());
    }
    if s.conv == Conv::C {
        // What clang makes of a C aggregate with up to two words: an HFA of identical
        // floats uses d0/d1; every other pair is returned as two integer words in x0/x1.
        // rustc casts C aggregates to one integer unit before a signature reaches us.
        let hfa = !results.is_empty() && results.iter().all(|a| is_float(a.ty) && a.ty == results[0].ty);
        let (mut ints, mut floats) = (0u8, 0u8);
        for k in 0..results.len() {
            if hfa {
                if floats >= 2 {
                    return Err("more than two floating results");
                }
                f(k, Where::Float(floats));
                floats += 1;
            } else {
                if ints >= 2 {
                    return Err("more than two integer results");
                }
                f(k, Where::Int(ints));
                ints += 1;
            }
        }
        return Ok(());
    }
    // LLVM lowers each scalar result of a Rust ABI pair in its own register class:
    // integers and pointers use x0/x1, floats and vectors use d0/d1.
    let (mut ints, mut floats) = (0u8, 0u8);
    for k in 0..results.len() {
        let ty = results[k].ty;
        if is_float(ty) {
            if ty == Ty::V256 {
                return Err("a vector of 32 bytes");
            }
            if floats >= 2 {
                return Err("more than two floating results");
            }
            f(k, Where::Float(floats));
            floats += 1;
        } else {
            if ints >= 2 {
                return Err("more than two integer results");
            }
            f(k, Where::Int(ints));
            ints += 1;
        }
    }
    Ok(())
}

#[derive(Default)]
pub struct Compiler {
    pub asm: Asm,
    pub rows: Vec<Row>,
    pub lines: Vec<(u32, u32)>,
    pub slot_at: Vec<u32>,
    /// Bytes reserved below x29 (excluding the 16-byte fp/lr save area).
    pub frame_size: u32,
    pub frameless: bool,
    /// Offset from function start to the end of the prologue.
    pub prologue: u32,
    transfers: Vec<(u32, u32)>,
    uses: Vec<u32>,
    last: Vec<u32>,
    outgoing: Vec<u8>,
    colors: colors::Colors,
    saved: usize,
    pub frame: Vec<(u32, Frame)>,
    home: Vec<u32>,
    blocks: Vec<Label>,
    calls: Vec<Row>,
    cleanups: Vec<(usize, u32, u32, u32)>,
    line_at: Vec<(u32, u32)>,
    args: Vec<(usize, Where)>,
    ways: Vec<(u32, u32, u32, u32)>,
    results: Vec<(usize, Where)>,
}

impl Compiler {
    pub fn compile(&mut self, b: &Body, u: &Unit) -> Result<u32, Refusal> {
        self.emit(b, u, true)
    }

    fn emit(&mut self, b: &Body, u: &Unit, direct: bool) -> Result<u32, Refusal> {
        self.asm.clear();
        self.rows.clear();
        self.lines.clear();
        self.slot_at.clear();
        self.calls.clear();
        self.cleanups.clear();
        self.line_at.clear();
        let own = b.sigs[0];
        if !matches!(own.conv, Conv::C | Conv::Rust | Conv::Cold) {
            return Err("another calling convention");
        }
        if b.needs != 0 {
            return Err("processor features beyond the baseline");
        }
        self.arrange(b)?;
        self.asm.forget_labels();
        self.blocks.clear();
        for _ in &b.blocks {
            let l = self.asm.label();
            self.blocks.push(l);
        }
        self.begin(b, u)?;
        let mut line = u32::MAX;
        for k in 0..b.blocks.len() {
            let l = self.blocks[k];
            self.asm.place(l);
            let q = b.blocks[k];
            let mut deferred = None;
            let mut instructions = q.start + q.params as u32..q.end;
            while let Some(n) = instructions.next() {
                let address = deferred.take();
                let i = &b.insts[n as usize];
                // A slot address is setup, not source work: without it the line starts at
                // the first real instruction after debug slots are initialized.
                let p = if i.op == Op::SlotAddr { 0 } else { b.place.get(n as usize).copied().unwrap_or(0) };
                if p != line {
                    line = p;
                    self.line_at.push((self.asm.len(), p));
                }
                if i.op == Op::SlotAddr && self.home[n as usize] & STACK_ADDRESS != 0 {
                    continue;
                }
                if self.uses[n as usize] == 0
                    && !i.op.acts()
                    && !(i.op == Op::Load && i.aux & (Bits::ORDER | Bits::VOLATILE) != 0)
                {
                    continue;
                }
                if let Some(offset) = address {
                    self.indexed_memory(b, u, q.start, n, offset, i);
                } else if matches!(i.op, Op::ZExt | Op::SExt) && i.ty == Ty::I64
                    && n + 1 < q.end && self.uses[n as usize] == 1
                    && b.place.get(n as usize) == b.place.get(n as usize + 1)
                    && self.extended_arithmetic(b, u, n, i)
                {
                    instructions.next();
                } else if matches!(i.op, Op::Load | Op::Store) && n + 1 < q.end
                    && self.pair_memory(b, n)
                {
                    instructions.next();
                } else if i.op == Op::Offset && self.uses[n as usize] == 1
                    && n + 1 < q.end && Self::can_index(n, i, &b.insts[n as usize + 1])
                {
                    // Nothing writes a register between the address and its sole use.
                    deferred = Some(i);
                } else {
                    self.one(b, u, n, k as u32 + 1, direct)?;
                }
            }
        }
        self.emit_cleanups(b, u);
        // TBZ reaches 32 KiB, B.cond reaches 1 MiB. Retry with local skips and long jumps.
        if !self.asm.try_resolve() {
            return if direct { self.emit(b, u, false) } else { Err("branch out of range") };
        }
        std::mem::swap(&mut self.rows, &mut self.calls);
        std::mem::swap(&mut self.lines, &mut self.line_at);
        Ok(0)
    }

    // Leave the normal return path contiguous. Consecutive calls often
    // unwind to the same block with the same values, so they can share
    // both the argument shuffle and the exception-table entry.
    fn emit_cleanups(&mut self, b: &Body, u: &Unit) {
        if self.cleanups.is_empty() {
            return;
        }
        self.line_at.push((self.asm.len(), 0));
        let mut previous = None;
        for k in 0..self.cleanups.len() {
            let (call, to, start, len) = self.cleanups[k];
            let args = &b.lists[start as usize..][..len as usize];
            let pad = if let Some((target, inputs, pad)) = previous
                && target == to && inputs == args
            {
                pad
            } else {
                let pad = self.asm.len();
                self.edge(b, u, to, args, 1);
                let first = b.blocks[to as usize].start;
                self.put_int(first, b.insts[first as usize].ty, X0R);
                self.asm.b(self.blocks[to as usize]);
                previous = Some((to, args, pad));
                pad
            };
            self.calls[call].pad = Some((pad, b.blocks[to as usize].landing == form::HANDLER));
        }
    }

    fn collect_ways(&mut self, b: &Body, i: &Inst) {
        self.ways.clear();
        let ways = &mut self.ways;
        b.edges(i, |to, args, before, _| {
            let start = b.lists.subslice_range(args).unwrap().start;
            ways.push((to, start as u32, args.len() as u32, before));
        });
    }

    fn vector_result(op: Op, entry: bool) -> bool {
        (op == Op::Param && !entry)
            || matches!(op, Op::Load | Op::Join | Op::Splat | Op::LaneCmp | Op::Vec | Op::And | Op::Or | Op::Xor)
    }

    // The high bit of a last-use position means the value survives a clobber
    // or participates in a shuffle that writes argument registers.
    fn lifetimes(&mut self, b: &Body) {
        self.uses.clear();
        self.uses.resize(b.insts.len(), 0);
        self.last.clear();
        self.last.resize(b.insts.len(), 0);
        self.colors.reset(b);
        for (k, q) in b.blocks.iter().enumerate() {
            let mut start = q.start;
            for n in q.start + q.params as u32..q.end {
                let i = &b.insts[n as usize];
                if i.op == Op::Watch {
                    continue;
                }
                let call = matches!(i.op, Op::Call | Op::Invoke);
                let shuffle = i.op == Op::Return && b.sigs[0].results > 2;
                if i.op == Op::Invoke {
                    // A pair of ABI results can be written as two halves of a slot.
                    b.edges(i, |to, args, before, _| {
                        // Only the operands of the two edges must survive the call.
                        // An argument used on either edge still needs a saved register.
                        for &r in args {
                            if let Kind::Value(v) = Ref(r).kind() {
                                self.last[v as usize] |= REGISTER;
                            }
                        }
                        let first = b.blocks[to as usize].start;
                        for v in first..first + before {
                            if b.insts[v as usize].result() == Ty::V128 {
                                self.last[v as usize] = NONE;
                            }
                        }
                    });
                }
                b.inputs(i, |r| {
                    if let Kind::Value(v) = r.kind() {
                        self.uses[v as usize] += 1;
                        let last = &mut self.last[v as usize];
                        // ABI shuffles still address vector slots directly.
                        let vector_slot = b.insts[v as usize].result() == Ty::V128
                            && !matches!(i.op, Op::Half | Op::Store | Op::Vec | Op::Tops |
                                Op::LaneCmp | Op::And | Op::Or | Op::Xor |
                                Op::Jump | Op::Branch | Op::Switch);
                        if vector_slot || *last == NONE {
                            *last = NONE;
                            return;
                        }
                        *last = n | if shuffle || v < start {
                            REGISTER
                        } else {
                            *last & REGISTER
                        };
                        if v < q.start {
                            let def = b.insts[v as usize];
                            let ty = def.result();
                            if ((ty.is_int() || ty == Ty::Ptr) && def.op != Op::SlotAddr)
                                || (ty == Ty::V128 && Self::vector_result(def.op, v < b.blocks[0].end))
                            {
                                self.colors.cross(v, k as u32);
                            }
                        }
                    }
                });
                if call || i.op == Op::ThreadAddr
                    || (matches!(i.op, Op::Copy | Op::Set) && !small_memory(i))
                {
                    self.colors.clobber(k);
                    start = n;
                }
            }
        }
    }

    fn allocate(&mut self, b: &Body) {
        self.saved = self.colors.assign(b, &self.uses, &self.last, &mut self.home);
        for (k, q) in b.blocks.iter().enumerate() {
            let volatile = self.colors.volatile(k);
            let mut occupied = [0; colors::TEMP.len()];
            let mut result_regs = [0; 2];
            if volatile != 0 {
                for (r, until) in occupied.iter_mut().enumerate() {
                    if volatile & (1 << r) != 0 {
                        *until = q.end;
                    }
                }
            }
            let mut vectors = [0; 16];
            let mut extra = None;
            let mut held = self.colors.vectors(k);
            while held != 0 {
                vectors[held.trailing_zeros() as usize] = q.end;
                held &= held - 1;
            }
            let mut preserved = [0; 10];
            let reserved = self.colors.reserved[k];
            for id in q.start..q.end {
                let v = id as usize;
                let i = b.insts[v];
                if i.op == Op::SlotAddr && matches!(b.slots[i.c as usize].align, Const::Bits(1..=16)) {
                    self.home[v] = STACK_ADDRESS | i.c;
                    continue;
                }
                let t = i.result();
                let last = self.last[v];
                if t == Ty::V128 && last > id && last < q.end
                    && Self::vector_result(i.op, k == 0)
                {
                    // Keep adjacent producers in v0 when the consumer reads it first.
                    // v16..v31 are caller-saved and never used as scratch or arguments.
                    let next = &b.insts[last as usize];
                    if i.op != Op::Param && last == id + 1 && (next.a == Ref::value(id) || next.op == Op::Store) {
                        self.home[v] = REGISTER;
                    } else if let Some(r) = vectors.iter().position(|&end| end <= id) {
                        self.home[v] = REGISTER | (16 + r as u32);
                        vectors[r] = last;
                    } else if i.op != Op::Param && last < q.end - 1 {
                        // v4..v7 are scratch for edge shuffles and inline copies. Only
                        // borrow them inside the block, after its last copy. Scan once
                        // and only under pressure. `last` already excludes live-through calls.
                        let regs = extra.get_or_insert_with(|| {
                            let copy = b.insts[v + 1..q.end as usize].iter().rposition(|j| j.op == Op::Copy);
                            [copy.map_or(0, |p| id + 1 + p as u32); 4]
                        });
                        if let Some(r) = regs.iter().position(|&end| end <= id) {
                            self.home[v] = REGISTER | (4 + r as u32);
                            regs[r] = last;
                        }
                    }
                    continue;
                }
                if last == 0 || !(t.is_int() || t == Ty::Ptr) || self.colors.global(v)
                    || matches!(i.op, Op::Invoke | Op::SlotAddr)
                {
                    continue;
                }
                let target = self.outgoing[v];
                if last & REGISTER == 0 && i.op == Op::Param && k == 0 {
                    // Incoming integer arguments already have a register. Keep it
                    // until the first call, unless the final read shuffles results.
                    let end = b.insts[last as usize].op;
                    if !(end == Op::Return && b.sigs[0].results > 1)
                        && let Some(&(_, Where::Int(r))) = self.args.get(i.c as usize)
                        && (!matches!(end, Op::Call | Op::Invoke) || target == r)
                    {
                        self.home[v] = REGISTER | r as u32;
                        if r >= 2 {
                            occupied[r as usize - 2] = last;
                        } else {
                            result_regs[r as usize] = last;
                        }
                        continue;
                    }
                } else if last & REGISTER == 0 {
                    // A global register is reserved for the whole block. A local
                    // change of type that leaves every bit intact can share it.
                    if matches!(i.op, Op::Bits | Op::ZExt)
                        && let Kind::Value(src) = i.a.kind()
                        && self.colors.global(src as usize) && register(self.home[src as usize]).is_some()
                        && (i.op == Op::Bits && is64(t) || i.op == Op::ZExt && Self::zero_extended(b, i.a, i.from()))
                    {
                        self.home[v] = self.home[src as usize];
                        continue;
                    }
                    // Calls reserve all outgoing arguments, x8 (indirect result)
                    // and x15 (indirect function address).
                    let end = &b.insts[last as usize];
                    let target = if end.op == Op::Return && b.sigs[0].results == 1 { 0 } else { target };
                    if target < 8 {
                        // An invoke shuffles block parameters before it saves x0:x1.
                        // A pair-returning call reads x1 after writing its first result.
                        let until = if target < 2 {
                            (i.op != Op::Param && !(i.op == Op::Call && target == 1))
                                .then_some(&mut result_regs[target as usize])
                        } else {
                            Some(&mut occupied[target as usize - 2])
                        };
                        if let Some(until) = until && *until <= id {
                            *until = last;
                            self.home[v] = REGISTER | target as u32;
                            continue;
                        }
                    }
                    let safe = if matches!(end.op, Op::Call | Op::Invoke) {
                        (b.sig_args(b.sig(end)).len().clamp(2, 8) - 2)..6
                    } else {
                        0..occupied.len()
                    };
                    if let Some(r) = safe.into_iter().find(|&r| occupied[r] <= id) {
                        self.home[v] = REGISTER | colors::TEMP[r] as u32;
                        occupied[r] = last;
                        continue;
                    }
                    // The entry shuffle, invoke edges and multi-value returns
                    // need x0:x1 before all their operands have been read.
                    if self.colors.call_free(k) && i.op != Op::Param
                        && !(end.op == Op::Return && b.sigs[0].results > 1)
                        && let Some(r) = result_regs.iter().position(|&until| until <= id)
                    {
                        self.home[v] = REGISTER | r as u32;
                        result_regs[r] = last;
                        continue;
                    }
                }
                if let Some(r) = (0..10).find(|&r| reserved & (1 << r) == 0 && preserved[r] <= id) {
                    self.home[v] = REGISTER | (r as u32 + 19);
                    preserved[r] = last & !REGISTER;
                    self.saved = self.saved.max(r + 1);
                }
            }
        }
        self.saved = self.saved.next_multiple_of(2);
    }

    fn arrange(&mut self, b: &Body) -> Result<(), Refusal> {
        let n = b.insts.len();
        self.lifetimes(b);
        let mut out = 0u32;
        let mut leaf = b.sigs[0].flags & (form::NON_LEAF_FRAME_POINTER | form::FRAME_POINTER | VARIADIC)
            == form::NON_LEAF_FRAME_POINTER;
        self.outgoing.clear();
        self.outgoing.resize(n, u8::MAX);
        for (id, i) in b.insts.iter().enumerate() {
            if matches!(i.op, Op::Call | Op::Invoke) {
                leaf = false;
                let s = *b.sig(i);
                let args = &b.list(i.c)[usize::from(i.op == Op::Invoke)..];
                let stack = places(b, &s, |k, w| {
                    // Stack arguments are copied first. If a value is passed more than
                    // once, only the final register assignment may overwrite its source.
                    if let Where::Int(r) = w
                        && let Kind::Value(v) = Ref(args[k]).kind()
                        && self.last[v as usize] == id as u32
                    {
                        self.outgoing[v as usize] = r;
                    }
                })?;
                out = out.max(stack);
            } else if matches!(i.op, Op::ThreadAddr | Op::Resume | Op::VaList)
                || (matches!(i.op, Op::Copy | Op::Set) && !small_memory(i))
            {
                leaf = false;
            }
        }
        let mut top = out.next_multiple_of(16);
        self.home.clear();
        self.home.resize(n, NONE);
        self.args.clear();
        places(b, &b.sigs[0], |k, w| self.args.push((k, w)))?;
        self.allocate(b);
        for (v, i) in b.insts.iter().enumerate() {
            let t = i.result();
            if t == Ty::None || self.home[v] != NONE {
                continue;
            }
            if t == Ty::V256 {
                return Err("a vector of 32 bytes");
            }
            if self.uses[v] == 0 {
                continue;
            }
            let big = t == Ty::V128;
            if big {
                top = top.next_multiple_of(16);
            }
            self.home[v] = top;
            top = top.checked_add(if big { 16 } else { 8 }).ok_or("a frame of more than 1 GB")?;
        }
        self.slot_at.clear();
        for s in &b.slots {
            let (Const::Bits(size), Const::Bits(align)) = (s.size, s.align) else {
                return Err("a template");
            };
            if size + align + top as u64 > 1 << 30 {
                return Err("a frame of more than 1 GB");
            }
            top = top.next_multiple_of(align.clamp(1, 16) as u32);
            self.slot_at.push(top);
            top = top.checked_add(size as u32 + if align > 16 { align as u32 } else { 0 }).ok_or("a frame of more than 1 GB")?;
        }
        if top > (1 << 30) - 96 {
            return Err("a frame of more than 1 GB");
        }
        self.frame_size = top.next_multiple_of(16) + self.saved as u32 * 8;
        // Stack arguments use x29, as do saved registers and stack probes.
        self.frameless = leaf && self.saved == 0 && self.frame_size <= 4095
            && !self.args.iter().any(|(_, arg)| matches!(arg, Where::Stack(_) | Where::Bytes(..)));
        Ok(())
    }

    fn begin(&mut self, b: &Body, _u: &Unit) -> Result<(), Refusal> {
        if !self.frameless {
            self.asm.word(0xA9BF_7BFD); // stp x29, x30, [sp, #-16]!
            self.asm.add_imm(29, SP, 0, true); // mov x29, sp
        }
        let fs = self.frame_size;
        if fs <= 4095 {
            if fs != 0 {
                self.asm.sub_imm(SP, SP, fs, true);
            }
        } else {
            // Touch every page in the new frame before moving sp.
            self.asm.mov_imm(X9, fs as u64, true);
            self.asm.add_imm(X10, SP, 0, true);
            self.asm.sub_reg(X10, X10, X9, true);
            self.asm.add_imm(X11, SP, 0, true);
            let loop_l = self.asm.label();
            let done = self.asm.label();
            self.asm.place(loop_l);
            self.asm.sub_imm(X11, X11, 4096, true);
            self.asm.cmp_reg(X11, X10, true);
            self.asm.b_cond(Ac::Lo, done);
            self.asm.load(31, X11, 0, Asz::X);
            self.asm.b(loop_l);
            self.asm.place(done);
            self.asm.load(31, X10, 0, Asz::X);
            self.asm.add_imm(SP, X10, 0, true);
        }
        self.frame.clear();
        if self.frameless {
            self.frame.push((self.asm.len(), Frame::Size(fs)));
        }
        for pair in (0..self.saved as u8).step_by(2) {
            self.asm.frame_pair(pair, false);
            let at = self.asm.len();
            for k in [pair, pair + 1] {
                self.frame.push((at, Frame::Saved(19 + k, 24 + 8 * k as u32)));
            }
        }
        self.prologue = self.asm.len();
        let first = b.blocks[0].start;
        let params = b.blocks[0].params as u32;
        for n in first..first + params {
            let inst = b.insts[n as usize];
            if self.uses[n as usize] == 0 {
                continue;
            }
            let (c, t) = (inst.c, inst.ty);
            let (_, w) = self.args.get(c as usize).copied().ok_or("a parameter without an argument")?;
            let off = self.home[n as usize] as i64;
            let arg = &b.sig_args(&b.sigs[0])[c as usize];
            match w {
                Where::Int(r) => self.put_raw(n, r),
                Where::Pair(fp, code) => self.put_pair(n, fp, code),
                Where::Float(fp) => {
                    if arg.ty == Ty::V128 {
                        let code = if arg.size == 8 { 3 } else { 4 };
                        self.store_fp_at(code, fp, SP, off);
                    } else if t == Ty::F64 {
                        self.store_fp_at(3, fp, SP, off);
                    } else if t == Ty::F32 {
                        self.store_fp_at(2, fp, SP, off);
                    } else {
                        return Err("an argument type that is not a machine value");
                    }
                }
                Where::Stack(o) => {
                    self.addr_into(29, 16 + o as i64, X9);
                    if t == Ty::V128 {
                        let code = if arg.size == 8 { 3 } else { 4 };
                        self.load_fp_at(code, 0, X9, 0);
                        self.store_fp_at(code, 0, SP, off);
                    } else if t.is_float() {
                        let code = if t == Ty::F32 { 2 } else { 3 };
                        self.load_fp_at(code, 0, X9, 0);
                        self.store_fp_at(code, 0, SP, off);
                    } else {
                        self.load_at(mem_size(t), X10, X9, 0);
                        self.put_raw(n, X10);
                    }
                }
                Where::Bytes(o, _) => {
                    self.addr_into(29, 16 + o as i64, X9);
                    self.put_raw(n, X9);
                }
                Where::Result => self.put_raw(n, X8R),
            }
        }
        Ok(())
    }

    fn epilogue(&mut self) {
        for pair in (0..self.saved as u8).step_by(2) {
            self.asm.frame_pair(pair, true);
        }
        if self.frameless {
            if self.frame_size != 0 {
                self.asm.add_imm(SP, SP, self.frame_size, true);
            }
        } else {
            if self.frame_size != 0 {
                self.asm.add_imm(SP, 29, 0, true);
            }
            self.asm.word(0xA8C1_7BFD); // ldp x29, x30, [sp], #16
        }
        self.asm.ret();
    }

    // ---- Frame and register helpers ----
    fn addr_into(&mut self, base: u8, off: i64, dst: u8) {
        if off == 0 {
            if dst != base {
                if base == SP {
                    self.asm.add_imm(dst, SP, 0, true);
                } else {
                    self.asm.mov(dst, base, true);
                }
            }
        } else if (1..4096).contains(&off) {
            self.asm.add_imm(dst, base, off as u32, true);
        } else if (-4095..0).contains(&off) {
            self.asm.sub_imm(dst, base, (-off) as u32, true);
        } else {
            let tmp = if dst == X16 { X17 } else { X16 };
            self.asm.mov_imm(tmp, off as u64, true);
            if base == SP {
                self.asm.add_sp_base(dst, tmp);
            } else {
                self.asm.add_reg(dst, base, tmp, true);
            }
        }
    }
    fn mem_fits(size: Asz, off: i64) -> bool {
        let scale = 1i64 << (size as u32);
        (off >= 0 && off % scale == 0 && off / scale < 4096) || (-256..=255).contains(&off)
    }
    fn load_at(&mut self, size: Asz, rt: u8, base: u8, off: i64) {
        if Self::mem_fits(size, off) {
            self.asm.load(rt, base, off, size);
        } else {
            let tmp = if base == X16 { X17 } else { X16 };
            self.addr_into(base, off, tmp);
            self.asm.load(rt, tmp, 0, size);
        }
    }
    fn store_at(&mut self, size: Asz, rt: u8, base: u8, off: i64) {
        if Self::mem_fits(size, off) {
            self.asm.store(rt, base, off, size);
        } else {
            let tmp = if base == X16 { X17 } else { X16 };
            self.addr_into(base, off, tmp);
            self.asm.store(rt, tmp, 0, size);
        }
    }
    fn load_fp_at(&mut self, code: u8, fp: u8, base: u8, off: i64) {
        let scale = 1i64 << code;
        if off >= 0 && off % scale == 0 && off / scale < 4096 {
            self.asm.load_fp(fp, base, off, code);
        } else {
            let tmp = if base == X16 { X17 } else { X16 };
            self.addr_into(base, off, tmp);
            self.asm.load_fp(fp, tmp, 0, code);
        }
    }
    fn store_fp_at(&mut self, code: u8, fp: u8, base: u8, off: i64) {
        let scale = 1i64 << code;
        if off >= 0 && off % scale == 0 && off / scale < 4096 {
            self.asm.store_fp(fp, base, off, code);
        } else {
            let tmp = if base == X16 { X17 } else { X16 };
            self.addr_into(base, off, tmp);
            self.asm.store_fp(fp, tmp, 0, code);
        }
    }

    // Up to 64 bytes take at most seven pieces. Longer word multiples
    // take up to eight. Keep every piece live until the last load so
    // overlapping copies never read a byte that was already overwritten.
    fn memory_chunks(&mut self, base: u8, len: u32, load: bool, fill: bool) {
        let mut at = 0;
        let mut fp = u8::from(fill || len <= 112);
        while len - at >= 32 {
            self.asm.pair_q(load, fp, if fill { fp } else { fp + 1 }, base, at);
            at += 32;
            if !fill { fp += 2; }
        }
        for code in (0..=4).rev() {
            if len & (1 << code) == 0 {
                continue;
            }
            if load {
                self.asm.load_fp(fp, base, at as i64, code);
            } else {
                self.asm.store_fp(fp, base, at as i64, code);
            }
            at += 1 << code;
            if !fill { fp += 1; }
        }
    }

    fn get(&mut self, b: &Body, u: &Unit, r: Ref, to: u8) {
        match r.kind() {
            Kind::Value(v) => {
                let m = self.home[v as usize];
                debug_assert!(m != NONE, "a value without a home");
                if let Some(reg) = register(m) {
                    if reg != to {
                        self.asm.mov(to, reg, true);
                    }
                } else if m & STACK_ADDRESS != 0 {
                    let at = self.slot_at[(m ^ STACK_ADDRESS) as usize];
                    self.addr_into(SP, at as i64, to);
                } else {
                    self.load_at(Asz::X, to, SP, m as i64);
                }
            }
            Kind::Int(v) => self.asm.mov_imm(to, v as i64 as u64, true),
            Kind::Const(c) => {
                let Const::Bits(v) = b.consts[c as usize] else { unreachable!("a template") };
                self.asm.mov_imm(to, v, true);
            }
            Kind::Sym(s) => {
                let Sym::Global(g) = b.syms[s as usize] else { unreachable!("a template") };
                if (u.is_local)(g) {
                    self.asm.adrp(to, g as u32, Fix::Page21);
                    self.asm.add_pageoff(to, to, g as u32);
                } else {
                    self.asm.adrp(to, g as u32, Fix::GotPage21);
                    self.ldr_pageoff(to, to, g as u32, Fix::GotPageOff12);
                }
            }
        }
    }
    fn source(&mut self, b: &Body, u: &Unit, r: Ref, scratch: u8) -> u8 {
        if let Kind::Value(v) = r.kind()
            && let Some(reg) = register(self.home[v as usize])
        {
            return reg;
        }
        self.get(b, u, r, scratch);
        scratch
    }
    fn extended_arithmetic(&mut self, b: &Body, u: &Unit, n: u32, ext: &Inst) -> bool {
        let i = &b.insts[n as usize + 1];
        let other = match i.op {
            Op::Add | Op::Sub if i.b == Ref::value(n) => i.a,
            Op::Add if i.a == Ref::value(n) => i.b,
            _ => return false,
        };
        if !matches!(other.kind(), Kind::Value(_)) || self.uses[n as usize + 1] == 0 {
            return false;
        }
        let base = self.source(b, u, other, X9);
        let index = self.source(b, u, ext.a, X10);
        let dst = self.destination(n + 1, X9);
        self.asm.addsub_extended(dst, base, index, i.op == Op::Sub, ext.op == Op::SExt, bytes(ext.from()));
        self.put_raw(n + 1, dst);
        true
    }

    fn pair_memory(&mut self, b: &Body, n: u32) -> bool {
        let k = n as usize;
        let (i, j) = (&b.insts[k], &b.insts[k + 1]);
        if i.op != j.op || i.a != j.a || !matches!(i.ty, Ty::I32 | Ty::I64 | Ty::Ptr)
            || !matches!(j.ty, Ty::I32 | Ty::I64 | Ty::Ptr) || bytes(i.ty) != bytes(j.ty)
            || (i.aux | j.aux) & (Bits::ORDER | Bits::VOLATILE) != 0
            || b.place.get(k) != b.place.get(k + 1)
        {
            return false;
        }
        let step = bytes(i.ty) as i64;
        let align = step.trailing_zeros() as u16;
        if (i.aux >> Bits::ALIGN) & 15 < align || (j.aux >> Bits::ALIGN) & 15 < align {
            return false;
        }
        let (x, y) = (i.c as i32 as i64, j.c as i32 as i64);
        let off = x.min(y);
        if (x - y).abs() != step || off % step != 0 || !(-64..64).contains(&(off / step)) {
            return false;
        }
        let reg = |r: Ref| match r.kind() {
            Kind::Value(v) => register(self.home[v as usize]),
            Kind::Int(0) => Some(31),
            _ => None,
        };
        let Some(base @ 0..=30) = reg(i.a) else { return false };
        let load = i.op == Op::Load;
        let (a, b) = if load {
            if self.uses[k + 1] == 0 {
                return false;
            }
            (self.destination(n, X11), self.destination(n + 1, X12))
        } else {
            let (Some(a), Some(b)) = (reg(i.b), reg(j.b)) else { return false };
            (a, b)
        };
        let (lo, hi) = if x < y { (a, b) } else { (b, a) };
        self.asm.pair(load, lo, hi, base, (off / step) as i8, step == 8);
        if load {
            self.put_raw(n, a);
            self.put_raw(n + 1, b);
        }
        true
    }

    fn can_index(n: u32, addr: &Inst, access: &Inst) -> bool {
        matches!(access.op, Op::Load | Op::Store)
            && access.a == Ref::value(n) && access.ty != Ty::V128
            && access.aux & Bits::ORDER == 0 && addr.aux < 64
    }

    fn indexed_memory(&mut self, b: &Body, u: &Unit, start: u32, n: u32, addr: &Inst, i: &Inst) {
        let size = mem_size(i.ty);
        let load = i.op == Op::Load;
        let base = self.source(b, u, addr.a, X9);
        let reg = if load {
            self.destination(n, X11)
        } else if i.b == Ref::int(0).unwrap() {
            31
        } else {
            self.source(b, u, i.b, X11)
        };
        let bias = addr.c as i32 as i64 + i.c as i32 as i64;
        let address = if let Kind::Int(k) = addr.b.kind() {
            Some((base, (k as i64).wrapping_shl(addr.aux as u32).wrapping_add(bias)))
        } else {
            // In an unrolled loop the previous instruction can already hold
            // the next index. The deferred offset has written no register.
            let scale = addr.aux == 0 || addr.aux == size as u16;
            let advanced = if scale && bias != 0 && n >= start + 2 {
                let k = n as usize - 2;
                let add = &b.insts[k];
                if self.uses[k] != 0 && add.op == Op::Add && add.ty == Ty::I64 && add.a == addr.b
                    && matches!(add.b.kind(), Kind::Int(x) if (x as i64) << addr.aux == bias)
                {
                    register(self.home[k])
                } else { None }
            } else { None };
            if let Some(index) = advanced {
                self.asm.indexed(load, reg, base, index, addr.aux, size);
                None
            } else if bias == 0 && scale {
                let index = self.source(b, u, addr.b, X10);
                self.asm.indexed(load, reg, base, index, addr.aux, size);
                None
            } else {
                let index = self.source(b, u, addr.b, X10);
                self.asm.add_reg_lsl(X9, base, index, addr.aux as u32, true);
                Some((X9, bias))
            }
        };
        if let Some((base, at)) = address {
            if load {
                self.load_at(size, reg, base, at);
            } else {
                self.store_at(size, reg, base, at);
            }
        }
        if load {
            self.put_raw(n, reg);
        }
    }

    fn address(&mut self, b: &Body, u: &Unit, i: &Inst) -> (u8, i64) {
        let off = i.c as i32 as i64;
        if let Kind::Value(v) = i.a.kind() {
            let m = self.home[v as usize];
            if m & (REGISTER | STACK_ADDRESS) == STACK_ADDRESS {
                return (SP, self.slot_at[(m ^ STACK_ADDRESS) as usize] as i64 + off);
            }
        }
        (self.source(b, u, i.a, X9), off)
    }
    fn destination(&self, v: u32, scratch: u8) -> u8 {
        register(self.home[v as usize]).unwrap_or(scratch)
    }
    fn ldr_pageoff(&mut self, rt: u8, rn: u8, sym: u32, fix: Fix) {
        self.asm.ldr_pageoff(rt, rn, sym, fix);
    }
    fn zero_extended(b: &Body, r: Ref, t: Ty) -> bool {
        // These definitions write the entire word, including the high bits.
        // The ABI gives no such guarantee for a parameter or return value.
        let Kind::Value(v) = r.kind() else { return false };
        let def = &b.insts[v as usize];
        matches!(def.op, Op::Load | Op::Trunc | Op::ZExt | Op::Cmp | Op::Select |
            Op::Add | Op::Sub | Op::Mul | Op::And | Op::Or | Op::Xor)
            && def.result().is_int() && bytes(def.result()) <= bytes(t)
    }
    fn unsigned(&mut self, b: &Body, u: &Unit, r: Ref, t: Ty, scratch: u8) -> u8 {
        let src = self.source(b, u, r, scratch);
        if Self::zero_extended(b, r, t) {
            return src;
        }
        match t {
            Ty::I8 => self.asm.uxtb(scratch, src),
            Ty::I16 => self.asm.uxth(scratch, src),
            Ty::I32 => self.asm.mov(scratch, src, false),
            _ => return src,
        }
        scratch
    }
    fn get_zero(&mut self, b: &Body, u: &Unit, r: Ref, t: Ty, to: u8) {
        let src = self.unsigned(b, u, r, t, to);
        if src != to {
            self.asm.mov(to, src, true);
        }
    }
    fn get_signed(&mut self, b: &Body, u: &Unit, r: Ref, t: Ty, to: u8) {
        let src = self.source(b, u, r, to);
        match t {
            Ty::I8 | Ty::I16 | Ty::I32 => self.asm.sbfm(to, src, 0, bytes(t) * 8 - 1, true),
            _ if to != src => self.asm.mov(to, src, true),
            _ => {}
        }
    }
    fn get_float(&mut self, b: &Body, u: &Unit, r: Ref, t: Ty, to: u8) {
        if let Kind::Value(v) = r.kind() {
            let off = self.home[v as usize] as i64;
            self.load_fp_at(fp_code(t), to, SP, off);
        } else {
            self.get(b, u, r, X9);
            match t {
                Ty::F32 => self.asm.fmov_s_w(to, X9),
                Ty::F64 => self.asm.fmov_d_x(to, X9),
                _ => {}
            }
        }
    }
    fn put_int(&mut self, v: u32, t: Ty, reg: u8) {
        let dst = self.destination(v, reg);
        match t {
            Ty::I8 => self.asm.uxtb(dst, reg),
            Ty::I16 => self.asm.uxth(dst, reg),
            Ty::I32 => self.asm.mov(dst, reg, false),
            _ => return self.put_raw(v, reg),
        }
        self.put_raw(v, dst);
    }
    fn put_raw(&mut self, v: u32, reg: u8) {
        let off = self.home[v as usize];
        if let Some(dst) = register(off) {
            if dst != reg {
                self.asm.mov(dst, reg, true);
            }
        } else if off != NONE {
            self.store_at(Asz::X, reg, SP, off as i64);
        }
    }
    fn put_pair(&mut self, v: u32, fp: u8, code: u8) {
        let off = self.home[v as usize];
        if off != NONE {
            self.store_fp_at(code, fp, SP, off as i64);
            self.store_fp_at(code, fp + 1, SP, off as i64 + (1 << code));
        }
    }

    fn get_pair(&mut self, r: Ref, fp: u8, code: u8) -> Result<(), Refusal> {
        let Kind::Value(v) = r.kind() else { return Err("a constant vector") };
        let off = self.home[v as usize] as i64;
        self.load_fp_at(code, fp, SP, off);
        self.load_fp_at(code, fp + 1, SP, off + (1 << code));
        Ok(())
    }

    fn put_float(&mut self, v: u32, t: Ty, fp: u8) {
        let off = self.home[v as usize];
        if off == NONE {
            return;
        }
        if let Some(dst) = register(off) {
            debug_assert_eq!(t, Ty::V128);
            self.asm.mov_vector(dst, fp);
        } else {
            self.store_fp_at(fp_code(t), fp, SP, off as i64);
        }
    }
    fn put_second_int(&mut self, b: &Body, n: u32, reg: u8) {
        if let Some(second) = b.insts.get(n as usize + 1)
            && second.op == Op::Second
        {
            self.put_int(n + 1, second.ty, reg);
        }
    }

    fn argument(&mut self, b: &Body, u: &Unit, r: Ref, a: form::Arg, to: u8) {
        self.get(b, u, r, to);
        if a.ty.bytes() < 4 {
            match a.how {
                How::ZExt => match a.ty {
                    Ty::I8 => self.asm.uxtb(to, to),
                    _ => self.asm.uxth(to, to),
                },
                How::SExt => match a.ty {
                    Ty::I8 => self.asm.sxtb(to, to),
                    _ => self.asm.sxth(to, to),
                },
                _ => {}
            }
        }
    }

    fn library(&mut self, which: u32) {
        let start = self.asm.len();
        self.asm.bl_symbol(LIB + which);
        let end = self.asm.len();
        self.calls.push(Row { start, end, pad: None });
    }

    fn jump(&mut self, to: u32, next: u32) {
        if to != next {
            let l = self.blocks[to as usize];
            self.asm.b(l);
        }
    }

    // ---- One instruction ----
    fn uses_flags(&self, b: &Body, n: u32) -> bool {
        let i = &b.insts[n as usize];
        i.op == Op::Cmp && !i.ty.is_float() && self.uses[n as usize] == 1
            && b.insts.get(n as usize + 1).is_some_and(|j| {
                j.a == Ref::value(n) && (j.op == Op::Branch || j.op == Op::Select && j.ty != Ty::V128)
            })
    }

    fn direct_edge(&self, b: &Body, k: usize) -> bool {
        let (to, start, len, before) = self.ways[k];
        let first = b.blocks[to as usize].start + before;
        b.lists[start as usize..][..len as usize].iter().enumerate().all(|(j, &arg)| {
            let dest = self.home[first as usize + j];
            dest == NONE || matches!(Ref(arg).kind(), Kind::Value(v) if self.home[v as usize] == dest)
        })
    }

    fn switch_table(&mut self, b: &Body, u: &Unit, i: &Inst) -> bool {
        if self.ways.len() <= 8 || b.sigs[0].flags & form::NO_JUMP_TABLES != 0 {
            return false;
        }
        let mask = u64::MAX >> (64 - bytes(i.ty) * 8);
        let mut cases = Vec::with_capacity(self.ways.len() - 1);
        for k in 1..self.ways.len() {
            let (_, offset, _, _) = self.ways[k];
            let Some(v) = crate::compile::number(b, Ref(b.lists[offset as usize - 3])) else {
                return false;
            };
            cases.push((v & mask, k));
        }
        cases.sort_unstable_by_key(|&(v, _)| v);
        let Some((first, range)) = crate::compile::dense(&cases, mask) else { return false };
        if range > 4095 || range as usize + 6 >= cases.len() * 2
            || cases.windows(2).any(|w| w[0].0 == w[1].0)
        {
            return false;
        }
        let start = cases[first].0;
        let other = self.asm.label();
        let mut targets = vec![other; range as usize + 1];
        let mut shuffles = Vec::new();
        for (v, k) in cases {
            let dest = if self.direct_edge(b, k) {
                self.blocks[self.ways[k].0 as usize]
            } else {
                let l = self.asm.label();
                shuffles.push((l, self.ways[k]));
                l
            };
            targets[(v.wrapping_sub(start) & mask) as usize] = dest;
        }
        let x = self.source(b, u, i.a, X9);
        let wide = is64(i.ty);
        if start <= 4095 {
            self.asm.sub_imm(X9, x, start as u32, wide);
        } else {
            self.asm.mov_imm(X10, start, wide);
            self.asm.sub_reg(X9, x, X10, wide);
        }
        match i.ty {
            Ty::I8 => self.asm.uxtb(X9, X9),
            Ty::I16 => self.asm.uxth(X9, X9),
            _ => {}
        }
        if range < mask {
            self.asm.subs_imm(31, X9, range as u32, wide);
            self.asm.b_cond(Ac::Hi, other);
        }
        // ADR points three instructions ahead. Four-byte B entries keep
        // the table position independent with no data or relocations in text.
        self.asm.word(0x10000060 | X10 as u32);
        self.asm.add_reg_lsl(X10, X10, X9, 2, true);
        self.asm.br(X10);
        for l in targets {
            self.asm.b(l);
        }
        for (l, (to, offset, len, before)) in shuffles {
            self.asm.place(l);
            self.edge(b, u, to, &b.lists[offset as usize..][..len as usize], before);
            self.asm.b(self.blocks[to as usize]);
        }
        self.asm.place(other);
        true
    }

    fn bits(b: &Body, r: Ref) -> Option<u64> {
        match r.kind() {
            Kind::Int(v) => Some(v as i64 as u64),
            Kind::Const(c) => match b.consts[c as usize] {
                Const::Bits(v) => Some(v),
                _ => None,
            },
            _ => None,
        }
    }

    fn branch_bit(&self, b: &Body, n: u32) -> Option<(Ref, u32)> {
        let branch = b.insts.get(n as usize)?;
        if n < 2 || branch.op != Op::Branch { return None; }
        let cmp = &b.insts[n as usize - 1];
        let and = &b.insts[n as usize - 2];
        if and.op != Op::And || cmp.op != Op::Cmp || and.ty != cmp.ty || cmp.ty.is_float()
            || cmp.a != Ref::value(n - 2) || branch.a != Ref::value(n - 1)
            || self.uses[n as usize - 2] != 1 || self.uses[n as usize - 1] != 1
            || !Self::zero_test(cmp)
        {
            return None;
        }
        let mask = Self::bits(b, and.b)?;
        let bit = mask.trailing_zeros();
        (mask.is_power_of_two() && bit < bytes(and.ty) * 8).then_some((and.a, bit))
    }

    // For a nonzero negative immediate other than INT_MIN, CMN sets the
    // same flags as CMP against its two's complement, including carry.
    fn compare_immediate(&mut self, reg: u8, value: u64, wide: bool) -> bool {
        let signed = if wide { value as i64 } else { value as i32 as i64 };
        let magnitude = signed.unsigned_abs();
        if magnitude > 4095 && (magnitude & 4095 != 0 || magnitude >> 12 > 4095) {
            return false;
        }
        if signed < 0 {
            self.asm.adds_imm(31, reg, magnitude as u32, wide);
        } else {
            self.asm.subs_imm(31, reg, magnitude as u32, wide);
        }
        true
    }

    fn integer_compare(&mut self, b: &Body, u: &Unit, i: &Inst) -> Ac {
        let t = i.ty;
        let cond = Cond::ALL[i.aux as usize];
        let narrow = matches!(t, Ty::I8 | Ty::I16);
        if narrow && matches!(cond, Cond::SLt | Cond::SLe | Cond::SGt | Cond::SGe) {
            self.get_signed(b, u, i.a, t, X9);
            if !Self::bits(b, i.b).is_some_and(|v| {
                let signed = if t == Ty::I8 { v as i8 as u64 } else { v as i16 as u64 };
                self.compare_immediate(X9, signed, false)
            }) {
                self.get_signed(b, u, i.b, t, X10);
                self.asm.cmp_reg(X9, X10, false);
            }
            return int_cond(cond);
        }
        let lhs = if narrow { self.unsigned(b, u, i.a, t, X9) } else { self.source(b, u, i.a, X9) };
        let wide = is64(t);
        if let Some(value) = Self::bits(b, i.b) {
            let bound = match t {
                Ty::I8 => value as u8 as u64,
                Ty::I16 => value as u16 as u64,
                Ty::I32 => value as u32 as u64,
                _ => value,
            };
            if self.compare_immediate(lhs, bound, wide) {
                return int_cond(cond);
            }
            // Unsigned x < 2^k iff every bit above the low k bits is zero.
            if matches!(cond, Cond::ULt | Cond::UGe | Cond::ULe | Cond::UGt) {
                let limit = bound.wrapping_add(u64::from(matches!(cond, Cond::ULe | Cond::UGt)));
                if limit.is_power_of_two() && let Some(mask) = Asm::bitmask(!(limit - 1), wide) {
                    self.asm.tst_mask(lhs, mask, wide);
                    return if matches!(cond, Cond::ULt | Cond::ULe) { Ac::Eq } else { Ac::Ne };
                }
            }
        }
        let rhs = if narrow { self.unsigned(b, u, i.b, t, X10) } else { self.source(b, u, i.b, X10) };
        self.asm.cmp_reg(lhs, rhs, wide);
        int_cond(cond)
    }

    fn zero_test(i: &Inst) -> bool {
        matches!(Cond::ALL[i.aux as usize], Cond::Eq | Cond::Ne)
            && matches!(i.b.kind(), Kind::Int(0))
    }

    fn test_jump(&mut self, b: &Body, u: &Unit, n: u32, target: Label, yes: bool, direct: bool) {
        let (src, t, nonzero) = if n > 0 && self.uses_flags(b, n - 1) {
            let i = &b.insts[n as usize - 1];
            let cond = Cond::ALL[i.aux as usize];
            if !Self::zero_test(i) {
                let test = self.integer_compare(b, u, i);
                self.asm.b_cond(if yes { test } else { test.invert() }, target);
                return;
            }
            let nz = yes == (cond == Cond::Ne);
            if direct && let Some((src, bit)) = self.branch_bit(b, n) {
                let reg = self.source(b, u, src, X9);
                self.asm.test_bit(reg, bit, nz, target);
                return;
            }
            (i.a, i.ty, nz)
        } else {
            (b.insts[n as usize].a, Ty::I8, yes)
        };
        let reg = if matches!(t, Ty::I8 | Ty::I16) {
            self.unsigned(b, u, src, t, X9)
        } else {
            self.source(b, u, src, X9)
        };
        if nonzero {
            self.asm.cbnz(reg, target, is64(t));
        } else {
            self.asm.cbz(reg, target, is64(t));
        }
    }

    fn one(&mut self, b: &Body, u: &Unit, n: u32, next: u32, direct: bool) -> Result<(), Refusal> {
        let i = b.insts[n as usize];
        let (t, c) = (i.ty, Ref(i.c));
        let w64 = is64(t);
        match i.op {
            Op::And | Op::Or | Op::Xor if t == Ty::V128 => {
                let op = match i.op {
                    Op::And => 0x4e201c00,
                    Op::Or => 0x4ea01c00,
                    _ => 0x6e201c00,
                };
                self.binary_vector(n, &i, op)?;
            }
            Op::And if direct && self.branch_bit(b, n + 2).is_some() => {}
            Op::Add | Op::Sub | Op::And | Op::Or | Op::Xor | Op::Mul => {
                let dst = self.destination(n, X9);
                let x = self.source(b, u, i.a, X9);
                if matches!(i.op, Op::Add | Op::Sub)
                    && let Kind::Int(value) = i.b.kind()
                    && (-4095..=4095).contains(&value)
                {
                    if (i.op == Op::Sub) ^ (value < 0) {
                        self.asm.sub_imm(dst, x, value.unsigned_abs() as u32, w64);
                    } else {
                        self.asm.add_imm(dst, x, value.unsigned_abs() as u32, w64);
                    }
                } else if matches!(i.op, Op::And | Op::Or | Op::Xor)
                    && let Some(value) = Self::bits(b, i.b)
                    && let Some(mask) = Asm::bitmask(value, w64)
                {
                    match i.op {
                        Op::And => self.asm.and_mask(dst, x, mask, w64),
                        Op::Or => self.asm.orr_mask(dst, x, mask, w64),
                        _ => self.asm.eor_mask(dst, x, mask, w64),
                    }
                } else {
                    let y = self.source(b, u, i.b, X10);
                    match i.op {
                        Op::Add => self.asm.add_reg(dst, x, y, w64),
                        Op::Sub => self.asm.sub_reg(dst, x, y, w64),
                        Op::And => self.asm.and_reg(dst, x, y, w64),
                        Op::Or => self.asm.orr_reg(dst, x, y, w64),
                        Op::Xor => self.asm.eor_reg(dst, x, y, w64),
                        _ => self.asm.mul(dst, x, y, w64),
                    }
                }
                if matches!(t, Ty::I8 | Ty::I16) {
                    self.put_int(n, t, dst);
                } else {
                    self.put_raw(n, dst);
                }
            }
            Op::UDiv | Op::URem | Op::SDiv | Op::SRem | Op::DivRem => {
                let signed = matches!(i.op, Op::SDiv | Op::SRem) || (i.op == Op::DivRem && i.aux == 1);
                if signed {
                    self.get_signed(b, u, i.a, t, X10);
                    self.get_signed(b, u, i.b, t, X11);
                    self.asm.sdiv(X9, X10, X11, w64);
                } else {
                    self.get_zero(b, u, i.a, t, X10);
                    self.get_zero(b, u, i.b, t, X11);
                    self.asm.udiv(X9, X10, X11, w64);
                }
                if !matches!(i.op, Op::UDiv | Op::SDiv) {
                    self.asm.msub(X12, X9, X11, X10, w64);
                }
                match i.op {
                    Op::URem | Op::SRem => self.put_int(n, t, X12),
                    Op::DivRem => {
                        self.put_int(n, t, X9);
                        self.put_second_int(b, n, X12);
                    }
                    _ => self.put_int(n, t, X9),
                }
            }
            Op::Shl | Op::LShr | Op::AShr if matches!(t, Ty::I32 | Ty::I64) => {
                let src = self.source(b, u, i.a, X9);
                let dst = self.destination(n, X9);
                if let Kind::Int(k) = i.b.kind() {
                    let shift = k as u32 & (t.bytes() * 8 - 1);
                    match i.op {
                        Op::Shl => self.asm.lsl_imm(dst, src, shift, w64),
                        Op::LShr => self.asm.lsr_imm(dst, src, shift, w64),
                        _ => self.asm.asr_imm(dst, src, shift, w64),
                    }
                } else {
                    let shift = self.source(b, u, i.b, X11);
                    match i.op {
                        Op::Shl => self.asm.lslv(dst, src, shift, w64),
                        Op::LShr => self.asm.lsrv(dst, src, shift, w64),
                        _ => self.asm.asrv(dst, src, shift, w64),
                    }
                }
                self.put_raw(n, dst);
            }
            Op::Shl | Op::LShr | Op::AShr => {
                match i.op {
                    Op::Shl => self.get_zero(b, u, i.a, t, X9),
                    Op::LShr => self.get_zero(b, u, i.a, t, X9),
                    _ => self.get_signed(b, u, i.a, t, X9),
                }
                self.get(b, u, i.b, X11);
                match i.op {
                    Op::Shl => self.asm.lslv(X9, X9, X11, w64),
                    Op::LShr => self.asm.lsrv(X9, X9, X11, w64),
                    _ => self.asm.asrv(X9, X9, X11, w64),
                }
                self.put_int(n, t, X9);
            }
            Op::RotL | Op::RotR if matches!(t, Ty::I32 | Ty::I64) => {
                let src = self.source(b, u, i.a, X9);
                let dst = self.destination(n, X9);
                if let Kind::Int(k) = i.b.kind() {
                    let k = if i.op == Op::RotL { k.wrapping_neg() } else { k };
                    self.asm.ror_imm(dst, src, k as u32 & (bytes(t) * 8 - 1), w64);
                } else {
                    let mut amount = self.source(b, u, i.b, X11);
                    if i.op == Op::RotL {
                        self.asm.sub_reg(X11, 31, amount, w64);
                        amount = X11;
                    }
                    self.asm.rorv(dst, src, amount, w64);
                }
                self.put_raw(n, dst);
            }
            Op::RotL | Op::RotR => {
                let width = bytes(t) * 8;
                self.get_zero(b, u, i.a, t, X9);
                self.get(b, u, i.b, X11);
                self.asm.mov_imm(X12, (width - 1) as u64, !w64);
                self.asm.and_reg(X11, X11, X12, w64);
                self.asm.mov_imm(X12, width as u64, w64);
                self.asm.sub_reg(X12, X12, X11, w64);
                if i.op == Op::RotL {
                    self.asm.lslv(X13, X9, X11, w64);
                    self.asm.lsrv(X14, X9, X12, w64);
                } else {
                    self.asm.lsrv(X13, X9, X11, w64);
                    self.asm.lslv(X14, X9, X12, w64);
                }
                self.asm.orr_reg(X9, X13, X14, w64);
                self.put_int(n, t, X9);
            }
            Op::AddO | Op::SubO => {
                let signed = i.aux == 1;
                let width = bytes(t) * 8;
                let is_sub = i.op == Op::SubO;
                if w64 {
                    self.get(b, u, i.a, X10);
                    self.get(b, u, i.b, X11);
                    if is_sub {
                        self.asm.subs_reg(X9, X10, X11, true);
                        self.asm.cset(X13, if signed { Ac::Vs } else { Ac::Lo }, false);
                    } else {
                        self.asm.adds_reg(X9, X10, X11, true);
                        self.asm.cset(X13, if signed { Ac::Vs } else { Ac::Hs }, false);
                    }
                } else if signed {
                    self.get_signed(b, u, i.a, t, X10);
                    self.get_signed(b, u, i.b, t, X11);
                    if is_sub {
                        self.asm.sub_reg(X9, X10, X11, true);
                    } else {
                        self.asm.add_reg(X9, X10, X11, true);
                    }
                    self.asm.sbfm(X12, X9, 0, width - 1, true);
                    self.asm.cmp_reg(X12, X9, true);
                    self.asm.cset(X13, Ac::Ne, false);
                } else {
                    self.get_zero(b, u, i.a, t, X10);
                    self.get_zero(b, u, i.b, t, X11);
                    if is_sub {
                        self.asm.sub_reg(X9, X10, X11, true);
                    } else {
                        self.asm.add_reg(X9, X10, X11, true);
                    }
                    self.asm.lsr_imm(X12, X9, width, true);
                    self.asm.subs_imm(31, X12, 0, true);
                    self.asm.cset(X13, Ac::Ne, false);
                }
                self.put_int(n, t, X9);
                self.put_second_int(b, n, X13);
            }
            Op::AddC | Op::SubB => {
                let width = bytes(t) * 8;
                self.get_zero(b, u, i.a, t, X10);
                self.get_zero(b, u, i.b, t, X11);
                self.get_zero(b, u, c, Ty::I8, X12);
                if i.op == Op::AddC {
                    if w64 {
                        self.asm.adds_reg(X9, X10, X11, true);
                        self.asm.cset(X13, Ac::Hs, false);
                        self.asm.adds_reg(X9, X9, X12, true);
                        self.asm.cset(X14, Ac::Hs, false);
                        self.asm.orr_reg(X13, X13, X14, false);
                    } else {
                        self.asm.add_reg(X9, X10, X11, true);
                        self.asm.add_reg(X9, X9, X12, true);
                        self.asm.lsr_imm(X13, X9, width, true);
                        self.asm.subs_imm(31, X13, 0, true);
                        self.asm.cset(X13, Ac::Ne, false);
                    }
                } else if w64 {
                    self.asm.subs_reg(X9, X10, X11, true);
                    self.asm.cset(X13, Ac::Lo, false);
                    self.asm.subs_reg(X9, X9, X12, true);
                    self.asm.cset(X14, Ac::Lo, false);
                    self.asm.orr_reg(X13, X13, X14, false);
                } else {
                    self.asm.add_reg(X11, X11, X12, true);
                    self.asm.sub_reg(X9, X10, X11, true);
                    self.asm.lsr_imm(X13, X9, width, true);
                    self.asm.subs_imm(31, X13, 0, true);
                    self.asm.cset(X13, Ac::Ne, false);
                }
                self.put_int(n, t, X9);
                self.put_second_int(b, n, X13);
            }
            Op::MulO | Op::MulWide => {
                let signed = i.aux == 1;
                let width = bytes(t) * 8;
                if w64 {
                    self.get(b, u, i.a, X10);
                    self.get(b, u, i.b, X11);
                    self.asm.mul(X9, X10, X11, true);
                    if signed {
                        self.asm.smulh(X12, X10, X11);
                    } else {
                        self.asm.umulh(X12, X10, X11);
                    }
                    if i.op == Op::MulWide {
                        self.put_int(n, t, X9);
                        self.put_second_int(b, n, X12);
                    } else {
                        if signed {
                            self.asm.asr_imm(X13, X9, 63, true);
                            self.asm.cmp_reg(X12, X13, true);
                            self.asm.cset(X13, Ac::Ne, false);
                        } else {
                            self.asm.subs_imm(31, X12, 0, true);
                            self.asm.cset(X13, Ac::Ne, false);
                        }
                        self.put_int(n, t, X9);
                        self.put_second_int(b, n, X13);
                    }
                } else {
                    if signed {
                        self.get_signed(b, u, i.a, t, X10);
                        self.get_signed(b, u, i.b, t, X11);
                    } else {
                        self.get_zero(b, u, i.a, t, X10);
                        self.get_zero(b, u, i.b, t, X11);
                    }
                    self.asm.mul(X9, X10, X11, true);
                    if i.op == Op::MulWide {
                        if signed {
                            self.asm.asr_imm(X12, X9, width, true);
                        } else {
                            self.asm.lsr_imm(X12, X9, width, true);
                        }
                        self.put_int(n, t, X9);
                        self.put_second_int(b, n, X12);
                    } else {
                        if signed {
                            self.asm.sbfm(X13, X9, 0, width - 1, true);
                            self.asm.cmp_reg(X13, X9, true);
                        } else {
                            self.asm.lsr_imm(X13, X9, width, true);
                            self.asm.subs_imm(31, X13, 0, true);
                        }
                        self.asm.cset(X14, Ac::Ne, false);
                        self.put_int(n, t, X9);
                        self.put_second_int(b, n, X14);
                    }
                }
            }
            Op::Second => {}
            Op::FAdd | Op::FSub | Op::FMul | Op::FDiv => {
                let d = t == Ty::F64;
                self.get_float(b, u, i.a, t, 0);
                self.get_float(b, u, i.b, t, 1);
                match i.op {
                    Op::FAdd => self.asm.fadd(0, 0, 1, d),
                    Op::FSub => self.asm.fsub(0, 0, 1, d),
                    Op::FMul => self.asm.fmul(0, 0, 1, d),
                    _ => self.asm.fdiv(0, 0, 1, d),
                }
                self.put_float(n, t, 0);
            }
            Op::FNeg => {
                let d = t == Ty::F64;
                self.get_float(b, u, i.a, t, 0);
                self.asm.fneg(0, 0, d);
                self.put_float(n, t, 0);
            }
            Op::Sqrt => {
                let d = t == Ty::F64;
                self.get_float(b, u, i.a, t, 0);
                self.asm.fsqrt(0, 0, d);
                self.put_float(n, t, 0);
            }
            Op::Clz | Op::Ctz | Op::Pop | Op::Swap => {
                let dst = self.destination(n, X9);
                let width = bytes(t) * 8;
                let src = if width < 32 {
                    self.get_zero(b, u, i.a, t, X9);
                    X9
                } else {
                    self.source(b, u, i.a, X9)
                };
                match i.op {
                    Op::Clz => {
                        self.asm.clz(dst, src, w64);
                        if width < 32 {
                            self.asm.sub_imm(dst, dst, 32 - width, false);
                        }
                    }
                    Op::Ctz => {
                        // A sentinel above a short input handles zero without a branch.
                        let src = if width < 32 {
                            self.asm.orr_mask(X9, src, Asm::bitmask(1 << width, false).unwrap(), false);
                            X9
                        } else { src };
                        self.asm.rbit(dst, src, w64);
                        self.asm.clz(dst, dst, w64);
                    }
                    Op::Pop => {
                        if w64 {
                            self.asm.fmov_d_x(0, src);
                        } else {
                            self.asm.fmov_s_w(0, src);
                        }
                        self.asm.word(0x0e205800); // cnt v0.8b, v0.8b
                        self.asm.word(0x0e31b800); // addv b0, v0.8b
                        self.asm.fmov_w_s(dst, 0);
                    }
                    _ => match width {
                        8 => self.asm.mov(dst, src, false),
                        16 => self.asm.rev16(dst, src, false),
                        _ => self.asm.rev(dst, src, w64),
                    },
                }
                self.put_raw(n, dst);
            }
            Op::Join => {
                let low = self.source(b, u, i.a, X9);
                let high = self.source(b, u, i.b, X10);
                let home = self.home[n as usize];
                if let Some(dst) = register(home) {
                    self.asm.fmov_d_x(dst, low);
                    self.asm.word(0x4e181c00 | (high as u32) << 5 | dst as u32);
                } else {
                    self.store_at(Asz::X, low, SP, home as i64);
                    self.store_at(Asz::X, high, SP, home as i64 + 8);
                }
            }
            Op::Half => {
                let Kind::Value(v) = i.a.kind() else { return Err("a constant vector") };
                let home = self.home[v as usize];
                let dst = self.destination(n, X9);
                if let Some(src) = register(home) {
                    self.asm.word(0x4e083c00 | (i.aux as u32) << 20 | (src as u32) << 5 | dst as u32);
                } else {
                    self.load_at(Asz::X, dst, SP, home as i64 + 8 * i.aux as i64);
                }
                self.put_int(n, t, dst);
            }
            Op::Splat => {
                let src = self.source(b, u, i.a, X9);
                let dst = self.destination(n, 0);
                self.asm.word(0x4e000c00 | (bytes(i.from()) << 16) | (src as u32) << 5 | dst as u32);
                self.put_float(n, t, dst);
            }
            Op::LaneCmp => {
                let compare = if i.aux == Cond::SGt as u16 { 0x4e203400 } else { 0x6e208c00 };
                self.binary_vector(n, &i, compare | (bytes(i.from()).trailing_zeros() << 22))?;
            }
            Op::Tops => {
                self.vector_input(i.a, 0)?;
                self.asm.word(0x4e20a800); // cmlt v0.16b, v0.16b, #0
                self.asm.mov_imm(X9, 0x8040201008040201, true);
                self.asm.word(0x4e080d21); // dup v1.2d, x9
                self.asm.word(0x4e211c00); // and v0.16b, v0.16b, v1.16b
                // Three adjacent pair sums produce two eight-bit masks.
                for _ in 0..3 { self.asm.word(0x4e20bc00); }
                self.asm.word(0x0e023c09); // umov w9, v0.h[0]
                self.put_int(n, t, X9);
            }
            Op::Vec => {
                let op = &form::vector::LIST[i.aux as usize];
                match op.name {
                    "ext16b" if i.c < 16 => return self.binary_vector(n, &i, 0x6e000000 | i.c << 11),
                    "tbl16b" => return self.binary_vector(n, &i, 0x4e000000),
                    "umaxp16b" => return self.binary_vector(n, &i, 0x6e20a400),
                    "sqdmulh8h" => return self.binary_vector(n, &i, 0x4e60b400),
                    "sqdmulh4s" => return self.binary_vector(n, &i, 0x4ea0b400),
                    "sqdmulh2s" => return self.binary_vector(n, &i, 0x0ea0b400),
                    _ => {}
                }
                self.vector_input(i.a, 0)?;
                if op.has_two() { self.vector_input(i.b, 1)?; }
                self.neon(op.name, i.c)?;
                self.put_float(n, t, 0);
            }
            Op::Cmp if t.is_float() => {
                let cond = Cond::ALL[i.aux as usize];
                let d = t == Ty::F64;
                self.get_float(b, u, i.a, t, 0);
                self.get_float(b, u, i.b, t, 1);
                self.asm.fcmp(0, 1, d);
                self.fcmp_cond(cond, X9);
                self.put_int(n, Ty::I8, X9);
            }
            Op::Cmp if self.uses_flags(b, n) => {}
            Op::Cmp => {
                let cond = self.integer_compare(b, u, &i);
                let dst = self.destination(n, X9);
                self.asm.cset(dst, cond, false);
                self.put_raw(n, dst);
            }
            Op::Select if t == Ty::V128 => {
                let (Kind::Value(bv), Kind::Value(cv)) = (i.b.kind(), c.kind()) else {
                    return Err("a constant vector");
                };
                let (bo, co, no) = (self.home[bv as usize] as i64, self.home[cv as usize] as i64, self.home[n as usize] as i64);
                let condition = self.unsigned(b, u, i.a, Ty::I8, X9);
                self.asm.subs_imm(31, condition, 0, false);
                self.addr_into(SP, bo, X10);
                self.addr_into(SP, co, X11);
                self.asm.csel(X10, X10, X11, Ac::Ne, true);
                self.load_at(Asz::X, X12, X10, 0);
                self.load_at(Asz::X, X13, X10, 8);
                self.store_at(Asz::X, X12, SP, no);
                self.store_at(Asz::X, X13, SP, no + 8);
            }
            Op::Select => {
                let cond = if n > 0 && self.uses_flags(b, n - 1) {
                    self.integer_compare(b, u, &b.insts[n as usize - 1])
                } else {
                    let condition = self.unsigned(b, u, i.a, Ty::I8, X11);
                    self.asm.subs_imm(31, condition, 0, false);
                    Ac::Ne
                };
                // Loading either arm preserves NZCV from the comparison.
                let x = if matches!(i.b.kind(), Kind::Int(0)) { 31 } else { self.source(b, u, i.b, X9) };
                let y = if matches!(c.kind(), Kind::Int(0)) { 31 } else { self.source(b, u, c, X10) };
                let dst = self.destination(n, X9);
                self.asm.csel(dst, x, y, cond, matches!(t, Ty::I64 | Ty::Ptr | Ty::F64));
                if matches!(t, Ty::I8 | Ty::I16) {
                    self.put_int(n, t, dst);
                } else {
                    self.put_raw(n, dst);
                }
            }
            Op::Trunc | Op::Bits | Op::Same => {
                if t == Ty::V128 {
                    let Kind::Value(av) = i.a.kind() else { return Err("a constant vector") };
                    let ao = self.home[av as usize] as i64;
                    let no = self.home[n as usize] as i64;
                    self.load_at(Asz::X, X9, SP, ao);
                    self.load_at(Asz::X, X10, SP, ao + 8);
                    self.store_at(Asz::X, X9, SP, no);
                    self.store_at(Asz::X, X10, SP, no + 8);
                } else {
                    let dst = self.destination(n, X9);
                    self.get_zero(b, u, i.a, t, dst);
                    self.put_raw(n, dst);
                }
            }
            Op::ZExt => {
                let dst = self.destination(n, X9);
                self.get_zero(b, u, i.a, i.from(), dst);
                self.put_raw(n, dst);
            }
            Op::SExt => {
                let dst = self.destination(n, X9);
                let src = self.source(b, u, i.a, X9);
                self.asm.sbfm(dst, src, 0, bytes(i.from()) * 8 - 1, w64);
                if t == Ty::I16 {
                    self.asm.uxth(dst, dst);
                }
                self.put_raw(n, dst);
            }
            Op::FExt | Op::FTrunc => {
                let from = i.from();
                self.get_float(b, u, i.a, from, 0);
                if i.op == Op::FExt {
                    self.asm.fcvt_d_s(0, 0);
                } else {
                    self.asm.fcvt_s_d(0, 0);
                }
                self.put_float(n, t, 0);
            }
            Op::IToF => {
                let from = i.from();
                let signed = i.aux == 1;
                let src64 = is64(from);
                if signed {
                    self.get_signed(b, u, i.a, from, X9);
                } else {
                    self.get_zero(b, u, i.a, from, X9);
                }
                let d = t == Ty::F64;
                if signed {
                    self.asm.scvtf(0, X9, d, src64);
                } else {
                    self.asm.ucvtf(0, X9, d, src64);
                }
                self.put_float(n, t, 0);
            }
            Op::FToI => {
                let from = i.from();
                let signed = i.aux == 1;
                let d = from == Ty::F64;
                let width = bytes(t) * 8;
                self.get_float(b, u, i.a, from, 0);
                self.asm.fcmp(0, 0, d);
                let nan = self.asm.label();
                let done = self.asm.label();
                self.asm.b_cond(Ac::Vs, nan);
                if width < 32 {
                    let (lo, hi) = if signed {
                        (-((1u64 << (width - 1)) as f64), ((1u64 << (width - 1)) - 1) as f64)
                    } else {
                        (0.0, ((1u64 << width) - 1) as f64)
                    };
                    self.load_float_const(lo, 1, d);
                    self.load_float_const(hi, 2, d);
                    self.asm.fmax(0, 0, 1, d);
                    self.asm.fmin(0, 0, 2, d);
                    if signed {
                        self.asm.fcvtzs(9, 0, d, false);
                    } else {
                        self.asm.fcvtzu(9, 0, d, false);
                    }
                } else if signed {
                    self.asm.fcvtzs(9, 0, d, width == 64);
                } else {
                    self.asm.fcvtzu(9, 0, d, width == 64);
                }
                self.asm.b(done);
                self.asm.place(nan);
                self.asm.mov_imm(X9, 0, true);
                self.asm.place(done);
                self.put_int(n, t, X9);
            }
            Op::SlotAddr => {
                let Const::Bits(align) = b.slots[i.c as usize].align else { return Err("a template") };
                let at = self.slot_at[i.c as usize] as i64;
                let off = at + if align > 16 { align as i64 - 1 } else { 0 };
                self.addr_into(SP, off, X9);
                if align > 16 {
                    self.asm.mov_imm(X10, (-(align as i64)) as u64, true);
                    self.asm.and_reg(X9, X9, X10, true);
                }
                self.put_int(n, t, X9);
            }
            Op::Offset => {
                let x = self.source(b, u, i.a, X9);
                let dst = self.destination(n, X9);
                let shift = i.aux as u32;
                if shift >= 64 {
                    return Err("an offset shift of 64 or more");
                }
                if let Kind::Int(k) = i.b.kind() {
                    let offset = (k as i64).wrapping_shl(shift).wrapping_add(i.c as i32 as i64);
                    self.addr_into(x, offset, dst);
                } else {
                    let index = self.source(b, u, i.b, X10);
                    self.asm.add_reg_lsl(dst, x, index, shift, true);
                    if i.c != 0 {
                        self.addr_into(dst, i.c as i32 as i64, dst);
                    }
                }
                self.put_raw(n, dst);
            }
            Op::ThreadAddr => {
                let Kind::Sym(k) = i.a.kind() else { return Err("a thread-local variable without a name") };
                let Sym::Global(g) = b.syms[k as usize] else { return Err("a template") };
                let g = g as u32;
                self.asm.adrp(X9, g, Fix::TlvPage21);
                self.asm.ldr_pageoff(X9, X9, g, Fix::TlvPageOff12);
                self.asm.add_imm(X0R, X9, 0, true);
                self.asm.load(X8R, X0R, 0, Asz::X);
                let start = self.asm.len();
                self.asm.blr(X8R);
                let end = self.asm.len();
                self.calls.push(Row { start, end, pad: None });
                self.put_int(n, t, X0R);
            }
            Op::Load => {
                let ord = i.aux & Bits::ORDER;
                let (base, off) = self.address(b, u, &i);
                if t == Ty::V128 {
                    let fp = self.destination(n, 0);
                    self.load_fp_at(4, fp, base, off);
                    self.put_float(n, t, fp);
                } else {
                    let dst = self.destination(n, X11);
                    let size = mem_size(t);
                    if ord >= order::ACQUIRE {
                        self.addr_into(base, off, X10);
                        self.asm.ldar(dst, X10, size);
                    } else {
                        self.load_at(size, dst, base, off);
                    }
                    self.put_raw(n, dst);
                }
            }
            Op::Store => {
                let ord = i.aux & Bits::ORDER;
                let (base, off) = self.address(b, u, &i);
                if t == Ty::V128 {
                    let Kind::Value(v) = i.b.kind() else { return Err("a constant vector") };
                    let fp = self.destination(v, 0);
                    self.vector_input(i.b, fp)?;
                    self.store_fp_at(4, fp, base, off);
                } else {
                    let src = if i.b == Ref::int(0).unwrap() { 31 } else { self.source(b, u, i.b, X10) };
                    let size = mem_size(t);
                    if ord == order::RELEASE || ord >= order::ACQ_REL {
                        self.addr_into(base, off, X11);
                        self.asm.stlr(src, X11, size);
                    } else {
                        self.store_at(size, src, base, off);
                    }
                }
            }
            Op::Copy | Op::Set if small_memory(&i) => {
                let Kind::Int(len) = c.kind() else { unreachable!() };
                if len != 0 {
                    let dst = self.source(b, u, i.a, X9);
                    let fill = i.op == Op::Set;
                    if !fill {
                        let src = self.source(b, u, i.b, X10);
                        self.memory_chunks(src, len as u32, true, false);
                    } else if let Kind::Int(0) = i.b.kind() {
                        self.asm.word(0x4f00e401); // movi v1.16b, #0
                    } else {
                        let src = self.source(b, u, i.b, X10);
                        self.asm.word(0x4e010c01 | ((src as u32) << 5)); // dup v1.16b, wN
                    }
                    self.memory_chunks(dst, len as u32, false, fill);
                }
            }
            Op::Copy | Op::Set => {
                // Materialize arguments in ABI order. Only defer a write when
                // its register still holds an unread argument.
                let uses = |r: Ref, reg| matches!(r.kind(), Kind::Value(v) if register(self.home[v as usize]) == Some(reg));
                let dst = if uses(i.b, X0R) || uses(c, X0R) { X9 } else { X0R };
                let src = if uses(c, X1R) { X10 } else { X1R };
                self.get(b, u, i.a, dst);
                if i.op == Op::Set {
                    self.get_zero(b, u, i.b, Ty::I8, src);
                } else {
                    self.get(b, u, i.b, src);
                }
                self.get(b, u, c, 2);
                if dst != X0R { self.asm.mov(X0R, dst, true); }
                if src != X1R { self.asm.mov(X1R, src, true); }
                self.library(if i.op == Op::Set { 2 } else { (i.aux & Bits::OVERLAP != 0) as u32 });
            }
            Op::Rmw => self.rmw(b, u, n, &i)?,
            Op::CmpXchg => self.cmpxchg(b, u, n, &i)?,
            Op::Fence => {
                let ord = i.aux & 7;
                if i.aux & Atomic::ISB != 0 {
                    self.asm.word(0xd5033fdf); // isb sy
                } else if ord != 0 && ord != order::RELAXED && i.aux & Atomic::WEAK == 0 {
                    self.asm.dmb_ish();
                }
            }
            Op::Pause => self.asm.yield_insn(),
            Op::VaList => {
                let fixed = places(b, &b.sigs[0], |_, _| {})?;
                self.addr_into(29, 16 + fixed.next_multiple_of(8) as i64, X9);
                self.put_int(n, Ty::Ptr, X9);
            }
            Op::Live | Op::Dead | Op::Watch => {}
            Op::Call => {
                self.call(b, u, &i, b.list(i.c))?;
                self.store_call_results(b, n, &i)?;
            }
            Op::Invoke => {
                let l = b.list(i.c);
                self.call(b, u, &i, &l[1..1 + l[0] as usize])?;
                self.collect_ways(b, &i);
                let (to, start, len, before) = self.ways[0];
                self.edge(b, u, to, &b.lists[start as usize..][..len as usize], before);
                self.results.clear();
                result_places(b, b.sig(&i), |k, w| self.results.push((k, w)))?;
                let base = b.blocks[to as usize].start;
                for k in 0..self.results.len() {
                    let (k, w) = self.results[k];
                    let v = base + k as u32;
                    if (v as usize) < self.home.len() {
                        let ty = b.insts[v as usize].ty;
                        match w {
                            Where::Int(reg) => self.put_int(v, ty, reg),
                            Where::Float(fp) => self.put_float(v, ty, fp),
                            Where::Pair(fp, code) => self.put_pair(v, fp, code),
                            _ => {}
                        }
                    }
                }
                self.jump(to, next);
                let (to, start, len, before) = self.ways[1];
                debug_assert_eq!(before, 1);
                self.cleanups.push((self.calls.len() - 1, to, start, len));
            }
            Op::Jump | Op::Branch | Op::Switch => {
                self.collect_ways(b, &i);
                match i.op {
                    Op::Jump => {}
                    Op::Switch if direct && self.switch_table(b, u, &i) => {}
                    Op::Branch if direct && self.direct_edge(b, 1)
                        && (self.ways[0].0 == next || !self.direct_edge(b, 0)) =>
                    {
                        self.test_jump(b, u, n, self.blocks[self.ways[1].0 as usize], false, direct);
                    }
                    Op::Branch if direct && self.direct_edge(b, 0) => {
                        self.test_jump(b, u, n, self.blocks[self.ways[0].0 as usize], true, direct);
                        self.ways.swap(0, 1);
                    }
                    Op::Branch => {
                        let l = self.asm.label();
                        self.test_jump(b, u, n, l, false, direct);
                        let (to, start, len, before) = self.ways[0];
                        self.edge(b, u, to, &b.lists[start as usize..][..len as usize], before);
                        let yes = self.blocks[to as usize];
                        self.asm.b(yes);
                        self.asm.place(l);
                        self.ways.swap(0, 1);
                    }
                    _ => {
                        let mask = u64::MAX >> (64 - bytes(t) * 8);
                        let x = if matches!(t, Ty::I8 | Ty::I16) {
                            self.unsigned(b, u, i.a, t, X9)
                        } else {
                            self.source(b, u, i.a, X9)
                        };
                        for k in 1..self.ways.len() {
                            let (to, start, len, before) = self.ways[k];
                            let case = Ref(b.lists[start as usize - 3]);
                            let value = Self::bits(b, case).map(|v| v & mask);
                            if value != Some(0) && !value.is_some_and(|v| self.compare_immediate(x, v, w64)) {
                                self.get_zero(b, u, case, t, X10);
                                self.asm.cmp_reg(x, X10, w64);
                            }
                            if direct && self.direct_edge(b, k) {
                                let label = self.blocks[to as usize];
                                if value == Some(0) {
                                    self.asm.cbz(x, label, w64);
                                } else {
                                    self.asm.b_cond(Ac::Eq, label);
                                }
                                continue;
                            }
                            let other = self.asm.label();
                            if value == Some(0) {
                                self.asm.cbnz(x, other, w64);
                            } else {
                                self.asm.b_cond(Ac::Ne, other);
                            }
                            self.edge(b, u, to, &b.lists[start as usize..][..len as usize], before);
                            let yes = self.blocks[to as usize];
                            self.asm.b(yes);
                            self.asm.place(other);
                        }
                    }
                }
                let (to, start, len, before) = self.ways[0];
                self.edge(b, u, to, &b.lists[start as usize..][..len as usize], before);
                self.jump(to, next);
            }
            Op::Return => {
                let own = b.sigs[0];
                self.results.clear();
                result_places(b, &own, |k, w| self.results.push((k, w)))?;
                for k in 0..self.results.len() {
                    let (k, w) = self.results[k];
                    let r = Ref(b.list(i.c)[k]);
                    let arg = b.sig_results(&own)[k];
                    match w {
                        Where::Int(x) => self.argument(b, u, r, arg, x),
                        Where::Pair(fp, code) => self.get_pair(r, fp, code)?,
                        Where::Float(x) => {
                            if arg.ty == Ty::V128 {
                                let Kind::Value(v) = r.kind() else { return Err("a constant vector") };
                                let off = self.home[v as usize] as i64;
                                self.load_fp_at(fp_code(arg.ty), x, SP, off);
                            } else {
                                self.get_float(b, u, r, arg.ty, x);
                            }
                        }
                        _ => {}
                    }
                }
                self.epilogue();
            }
            Op::Resume => {
                self.get(b, u, i.a, X0R);
                self.library(3);
                self.asm.brk();
            }
            Op::Never | Op::Trap => self.asm.brk(),
            _ => return Err("an operation that a final body does not have"),
        }
        Ok(())
    }

    fn binary_vector(&mut self, n: u32, i: &Inst, op: u32) -> Result<(), Refusal> {
        let mut source = |r: Ref, temp: u8| {
            let Kind::Value(v) = r.kind() else { return Err("a non-register vector") };
            let home = self.home[v as usize];
            Ok(register(home).unwrap_or_else(|| {
                self.load_fp_at(4, temp, SP, home as i64);
                temp
            }))
        };
        let a = source(i.a, 1)?;
        let b = if i.a == i.b { a } else { source(i.b, 2)? };
        let dst = self.destination(n, 0);
        self.asm.word(op | (b as u32) << 16 | (a as u32) << 5 | dst as u32);
        self.put_float(n, Ty::V128, dst);
        Ok(())
    }

    fn vector_input(&mut self, r: Ref, fp: u8) -> Result<(), Refusal> {
        let Kind::Value(v) = r.kind() else { return Err("a non-register vector") };
        self.move_vector(self.home[v as usize], fp);
        Ok(())
    }

    fn move_vector(&mut self, home: u32, fp: u8) {
        if let Some(src) = register(home) {
            self.asm.mov_vector(fp, src);
        } else {
            self.load_fp_at(4, fp, SP, home as i64);
        }
    }

    // Canonical inputs v0 and v1, output v0. Shift counts are full unsigned
    // lanes in the form, but NEON reads only the signed low byte.
    fn neon(&mut self, name: &'static str, imm: u32) -> Result<(), Refusal> {
        let lane = |width: u32| width.trailing_zeros() << 22;
        let op = match name {
            "pandn" => 0x4e601c20, // bic v0.16b, v1.16b, v0.16b
            "xtn16" | "xtn32" | "xtn64" => {
                let bytes = match name { "xtn16" => 1, "xtn32" => 2, _ => 4 };
                if imm > 8 * bytes { return Err("invalid narrowing shift"); }
                if imm == 0 { 0x0e212800 | lane(bytes) } else { 0x0f008400 | ((16 * bytes - imm) << 16) }
            }
            "addps" => 0x4e21d400,
            "addpd" => 0x4e61d400,
            "subps" => 0x4ea1d400,
            "subpd" => 0x4ee1d400,
            "mulps" => 0x6e21dc00,
            "mulpd" => 0x6e61dc00,
            "divps" => 0x6e21fc00,
            "divpd" => 0x6e61fc00,
            "sqrtps" => 0x6ea1f800,
            "sqrtpd" => 0x6ee1f800,
            "psadbw" => {
                self.asm.word(0x6e217400); // uabd v0.16b, v0.16b, v1.16b
                self.asm.word(0x6e202800); // uaddlp v0.8h, v0.16b
                self.asm.word(0x6e602800); // uaddlp v0.4s, v0.8h
                0x6ea02800 // uaddlp v0.2d, v0.4s
            }
            "palignr" if imm < 16 => 0x6e000020 | (imm << 11),
            "pslldq" | "psrldq" | "palignr" => {
                let shift = if name == "palignr" { imm - 16 } else { imm };
                if shift >= 16 {
                    0x4f00e400 // movi v0.16b, #0
                } else if shift == 0 {
                    return Ok(());
                } else {
                    self.asm.word(0x4f00e401); // movi v1.16b, #0
                    if name == "pslldq" { 0x6e000020 | ((16 - shift) << 11) } else { 0x6e010000 | (shift << 11) }
                }
            }
            "pshufd" | "pshuflw" | "pshufhw" | "shufps" | "shufpd" => {
                let size = match name { "pshufd" | "shufps" => 4, "shufpd" => 8, _ => 2 };
                let base = if name == "pshufhw" { 8 } else { 0 };
                let mut indices = [0u8; 16];
                for (dst, src) in indices.iter_mut().enumerate() {
                    let n = dst as u32;
                    *src = if (base..base + 4 * size).contains(&n) {
                        let lane = (n - base) / size;
                        let index = if name == "shufpd" { imm >> lane & 1 } else { imm >> (lane * 2) & 3 };
                        let second = matches!(name, "shufps" | "shufpd") && n >= 8;
                        (base + 16 * second as u32 + size * index + n % size) as u8
                    } else {
                        n as u8
                    };
                }
                self.asm.mov_imm(X9, u64::from_le_bytes(indices[..8].try_into().unwrap()), true);
                self.asm.mov_imm(X10, u64::from_le_bytes(indices[8..].try_into().unwrap()), true);
                self.asm.word(0x9e670122); // fmov d2, x9
                self.asm.word(0x4e181d42); // mov v2.d[1], x10
                if matches!(name, "shufps" | "shufpd") { 0x4e022000 } else { 0x4e020000 }
            }
            "paddb" | "paddw" | "paddd" | "paddq" |
            "psubb" | "psubw" | "psubd" | "psubq" |
            "paddusb" | "paddusw" | "psubusb" | "psubusw" |
            "paddsb" | "paddsw" | "psubsb" | "psubsw" |
            "pmaxub" | "pminub" | "pmaxuw" | "pminuw" => {
                let size = match name.as_bytes().last().unwrap() { b'b' => 1, b'w' => 2, b'd' => 4, _ => 8 };
                let base = match &name[..name.len()-1] {
                    "padd" => 0x4e218400, "psub" => 0x6e218400,
                    "paddus" => 0x6e210c00, "psubus" => 0x6e212c00,
                    "padds" => 0x4e210c00, "psubs" => 0x4e212c00,
                    "pmaxu" => 0x6e216400, _ => 0x6e216c00,
                };
                base | lane(size)
            }
            "pmullw" => 0x4e619c00,
            "pmulld" => 0x4ea19c00,
            "punpcklbw" | "punpckhbw" | "punpcklwd" | "punpckhwd" |
            "punpckldq" | "punpckhdq" | "punpcklqdq" | "punpckhqdq" => {
                let size = match name.as_bytes()[7] { b'b' => 1, b'w' => 2, b'd' => 4, _ => 8 };
                0x4e013800 | lane(size) | if name.as_bytes()[6] == b'h' { 0x4000 } else { 0 }
            }
            "packssdw" | "packsswb" | "packuswb" => {
                // SQXTN or SQXTUN writes the low half, then the second
                // instruction narrows v1 into the high half without clearing it.
                let narrow = if name.starts_with("packss") { 0x0e214800 } else { 0x2e212800 };
                let low = narrow | lane(if name.ends_with("dw") { 2 } else { 1 });
                self.asm.word(low);
                low | 0x40000020
            }
            "pshufb" => {
                self.asm.word(0x4f04e5e2); // movi v2.16b, #0x8f
                self.asm.word(0x4e221c21);
                0x4e010000
            }
            "lshl8" | "lshr8" | "lsar8" | "lshl16" | "lshr16" | "lsar16" |
            "lshl32" | "lshr32" | "lsar32" | "lshl64" | "lshr64" | "lsar64" => {
                let width = match &name[4..] { "8" => 1, "16" => 2, "32" => 4, _ => 8 };
                if width == 8 {
                    self.asm.mov_imm(X9, 64, true);
                    self.asm.word(0x4e080d22);
                    self.asm.word(0x6ee23423); // cmhi v3.2d, v1.2d, v2.2d
                    self.asm.word(0x6ea31c41); // bit v1.16b, v2.16b, v3.16b
                } else {
                    self.asm.word(match width { 1 => 0x4f00e502, 2 => 0x4f008602, _ => 0x4f010402 });
                    self.asm.word(0x6e226c21 | lane(width)); // umin
                }
                if !name.starts_with("lshl") { self.asm.word(0x6e20b821 | lane(width)); }
                let base = if name.starts_with("lsar") { 0x4e214400 } else { 0x6e214400 };
                base | lane(width)
            }
            "psllb" | "psllw" | "pslld" | "psllq" | "psrlb" | "psrlw" | "psrld" | "psrlq" |
            "psrab" | "psraw" | "psrad" | "psraq" => {
                let bits = match name.as_bytes()[4] { b'b' => 8, b'w' => 16, b'd' => 32, _ => 64 };
                if imm == 0 { return Ok(()); }
                if imm >= bits && !name.starts_with("psra") {
                    0x4f00e400
                } else if name.starts_with("psll") {
                    0x4f005400 | ((bits + imm) << 16)
                } else {
                    let base = if name.starts_with("psra") { 0x4f000400 } else { 0x6f000400 };
                    base | ((2 * bits - imm.min(bits)) << 16)
                }
            }
            _ => return Err(name),
        };
        self.asm.word(op);
        Ok(())
    }

    fn load_float_const(&mut self, v: f64, fp: u8, d: bool) {
        let bits = if d { v.to_bits() } else { (v as f32).to_bits() as u64 };
        self.asm.mov_imm(X9, bits, true);
        if d {
            self.asm.fmov_d_x(fp, X9);
        } else {
            self.asm.fmov_s_w(fp, X9);
        }
    }

    fn fcmp_cond(&mut self, c: Cond, dst: u8) {
        let temp = X10;
        match c {
            Cond::OEq => self.asm.cset(dst, Ac::Eq, false),
            Cond::ONe => {
                self.asm.cset(dst, Ac::Ne, false);
                self.asm.cset(temp, Ac::Vc, false);
                self.asm.and_reg(dst, dst, temp, false);
            }
            Cond::OLt => self.asm.cset(dst, Ac::Lo, false),
            Cond::OLe => self.asm.cset(dst, Ac::Ls, false),
            Cond::OGt => {
                self.asm.cset(dst, Ac::Hi, false);
                self.asm.cset(temp, Ac::Vc, false);
                self.asm.and_reg(dst, dst, temp, false);
            }
            Cond::OGe => {
                self.asm.cset(dst, Ac::Hs, false);
                self.asm.cset(temp, Ac::Vc, false);
                self.asm.and_reg(dst, dst, temp, false);
            }
            Cond::Ord => self.asm.cset(dst, Ac::Vc, false),
            Cond::UEq => {
                self.asm.cset(dst, Ac::Eq, false);
                self.asm.cset(temp, Ac::Vs, false);
                self.asm.orr_reg(dst, dst, temp, false);
            }
            Cond::UNe => self.asm.cset(dst, Ac::Ne, false),
            Cond::FULt => {
                self.asm.cset(dst, Ac::Lo, false);
                self.asm.cset(temp, Ac::Vs, false);
                self.asm.orr_reg(dst, dst, temp, false);
            }
            Cond::FULe => {
                self.asm.cset(dst, Ac::Ls, false);
                self.asm.cset(temp, Ac::Vs, false);
                self.asm.orr_reg(dst, dst, temp, false);
            }
            Cond::FUGt => self.asm.cset(dst, Ac::Hi, false),
            Cond::FUGe => self.asm.cset(dst, Ac::Hs, false),
            Cond::Uno => self.asm.cset(dst, Ac::Vs, false),
            _ => self.asm.cset(dst, Ac::Al, false),
        }
    }

    fn rmw(&mut self, b: &Body, u: &Unit, n: u32, i: &Inst) -> Result<(), Refusal> {
        let t = i.ty;
        let size = mem_size(t);
        let w64 = size == Asz::X;
        let width = bytes(t) * 8;
        let what = Change::ALL[(i.aux >> Atomic::CHANGE) as usize];
        if b.sigs[0].flags & form::AARCH64_LSE != 0 && what != Change::Nand {
            let base = self.source(b, u, i.a, X10);
            let mut src = self.source(b, u, i.b, X11);
            let op = match what {
                Change::Add => 0,
                Change::Sub => {
                    self.asm.sub_reg(X11, 31, src, w64);
                    src = X11;
                    0
                }
                Change::And => {
                    self.asm.mvn(X11, src, w64);
                    src = X11;
                    1
                }
                Change::Xor => 2,
                Change::Or => 3,
                Change::Max => 4,
                Change::Min => 5,
                Change::UMax => 6,
                Change::UMin => 7,
                Change::Xchg => 8,
                Change::Nand => unreachable!(),
            };
            let dst = self.destination(n, X9);
            self.asm.lse(op, src, dst, base, size);
            self.put_raw(n, dst);
            return Ok(());
        }
        self.get(b, u, i.a, X10);
        self.get_zero(b, u, i.b, t, X11);
        let lp = self.asm.label();
        self.asm.place(lp);
        self.asm.ldaxr(X9, X10, size);
        match what {
            Change::Xchg => self.asm.mov(X12, X11, true),
            Change::Add => self.asm.add_reg(X12, X9, X11, w64),
            Change::Sub => self.asm.sub_reg(X12, X9, X11, w64),
            Change::And => self.asm.and_reg(X12, X9, X11, w64),
            Change::Or => self.asm.orr_reg(X12, X9, X11, w64),
            Change::Xor => self.asm.eor_reg(X12, X9, X11, w64),
            Change::Nand => {
                self.asm.and_reg(X12, X9, X11, w64);
                self.asm.movn(X13, 0, 0, true);
                self.asm.eor_reg(X12, X12, X13, true);
            }
            Change::Max | Change::Min | Change::UMax | Change::UMin => {
                let signed = matches!(what, Change::Max | Change::Min);
                if signed {
                    self.asm.sbfm(X13, X9, 0, width - 1, true);
                    self.asm.sbfm(X14, X11, 0, width - 1, true);
                    self.asm.cmp_reg(X13, X14, true);
                    match what {
                        Change::Max => self.asm.csel(X12, X13, X14, Ac::Gt, true),
                        _ => self.asm.csel(X12, X13, X14, Ac::Lt, true),
                    }
                } else {
                    self.asm.cmp_reg(X9, X11, w64);
                    match what {
                        Change::UMax => self.asm.csel(X12, X9, X11, Ac::Hi, w64),
                        _ => self.asm.csel(X12, X9, X11, Ac::Lo, w64),
                    }
                }
            }
        }
        self.asm.stlxr(X13, X12, X10, size);
        self.asm.cbnz(X13, lp, false);
        self.put_int(n, t, X9);
        Ok(())
    }

    fn cmpxchg(&mut self, b: &Body, u: &Unit, n: u32, i: &Inst) -> Result<(), Refusal> {
        let t = i.ty;
        let size = mem_size(t);
        let w64 = size == Asz::X;
        self.get(b, u, i.a, X10);
        self.get_zero(b, u, i.b, t, X11);
        self.get_zero(b, u, Ref(i.c), t, X12);
        if b.sigs[0].flags & form::AARCH64_LSE != 0 {
            self.asm.mov(X9, X11, w64);
            self.asm.casal(X9, X12, X10, size);
            self.asm.cmp_reg(X9, X11, w64);
            self.asm.cset(X14, Ac::Eq, false);
            self.put_raw(n, X9);
            self.put_second_int(b, n, X14);
            return Ok(());
        }
        let lp = self.asm.label();
        let mismatch = self.asm.label();
        let done = self.asm.label();
        self.asm.place(lp);
        self.asm.ldaxr(X9, X10, size);
        self.asm.cmp_reg(X9, X11, w64);
        self.asm.b_cond(Ac::Ne, mismatch);
        self.asm.stlxr(X13, X12, X10, size);
        self.asm.cbnz(X13, lp, false);
        self.asm.movz(X14, 1, 0, false);
        self.asm.b(done);
        self.asm.place(mismatch);
        self.asm.clrex();
        self.asm.movz(X14, 0, 0, false);
        self.asm.place(done);
        self.put_int(n, t, X9);
        self.put_second_int(b, n, X14);
        Ok(())
    }

    fn call(&mut self, b: &Body, u: &Unit, i: &Inst, args: &[u32]) -> Result<(), Refusal> {
        let s = *b.sig(i);
        if matches!(s.conv, Conv::Tail | Conv::Win64 | Conv::Interrupt | Conv::SysV64) {
            return Err("a call with another calling convention");
        }
        self.args.clear();
        places(b, &s, |k, w| self.args.push((k, w)))?;
        let a = b.sig_args(&s);
        let direct = match i.a.kind() {
            Kind::Sym(sym) => match b.syms[sym as usize] {
                Sym::Global(g) => Some(g as u32),
                _ => return Err("a template"),
            },
            _ => {
                self.get(b, u, i.a, X15R);
                None
            }
        };
        // Stack bytes and stack arguments first; they use scratch registers.
        for idx in 0..self.args.len() {
            let (k, w) = self.args[idx];
            let r = Ref(args[k]);
            match w {
                Where::Stack(o) => {
                    if a[k].ty == Ty::V128 {
                        let (Kind::Value(v), _) = (r.kind(), ()) else { return Err("a constant vector") };
                        let code = if a[k].size == 8 { 3 } else { 4 };
                        let off = self.home[v as usize] as i64;
                        self.load_fp_at(code, 0, SP, off);
                        self.store_fp_at(code, 0, SP, o as i64);
                    } else {
                        if a[k].ty.is_float() {
                            self.get(b, u, r, X9);
                        } else {
                            self.argument(b, u, r, a[k], X9);
                        }
                        self.store_at(mem_size(a[k].ty), X9, SP, o as i64);
                    }
                }
                Where::Bytes(o, n) => {
                    if n > 0 {
                        self.argument(b, u, r, a[k], X9);
                        self.addr_into(SP, o as i64, X10);
                        self.asm.mov_imm(X11, n as u64, true);
                        let lp = self.asm.label();
                        self.asm.place(lp);
                        self.asm.load(12, X9, 0, Asz::B);
                        self.asm.store(12, X10, 0, Asz::B);
                        self.asm.add_imm(X9, X9, 1, true);
                        self.asm.add_imm(X10, X10, 1, true);
                        self.asm.subs_imm(X11, X11, 1, true);
                        self.asm.b_cond(Ac::Ne, lp);
                    }
                }
                _ => {}
            }
        }
        for idx in 0..self.args.len() {
            let (k, w) = self.args[idx];
            let r = Ref(args[k]);
            match w {
                Where::Int(to) => self.argument(b, u, r, a[k], to),
                Where::Pair(fp, code) => self.get_pair(r, fp, code)?,
                Where::Float(fp) => {
                    if a[k].ty == Ty::V128 {
                        let Kind::Value(v) = r.kind() else { return Err("a constant vector") };
                        let code = if a[k].size == 8 { 3 } else { 4 };
                        let off = self.home[v as usize] as i64;
                        self.load_fp_at(code, fp, SP, off);
                    } else {
                        self.get_float(b, u, r, a[k].ty, fp);
                    }
                }
                Where::Result => self.get(b, u, r, X8R),
                _ => {}
            }
        }
        let start = self.asm.len();
        match direct {
            Some(g) => self.asm.bl_symbol(g),
            None => self.asm.blr(X15R),
        }
        let end = self.asm.len();
        self.calls.push(Row { start, end, pad: None });
        Ok(())
    }

    fn store_call_results(&mut self, b: &Body, n: u32, i: &Inst) -> Result<(), Refusal> {
        self.results.clear();
        result_places(b, b.sig(i), |k, w| self.results.push((k, w)))?;
        for idx in 0..self.results.len() {
            let (k, w) = self.results[idx];
            let v = n + k as u32;
            if (v as usize) >= self.home.len() || self.home[v as usize] == NONE {
                continue;
            }
            if k > 0 && b.insts.get(v as usize).is_none_or(|x| x.op != Op::Second) {
                continue;
            }
            let ty = b.insts[v as usize].ty;
            match w {
                Where::Int(reg) => self.put_int(v, ty, reg),
                Where::Float(fp) => self.put_float(v, ty, fp),
                Where::Pair(fp, code) => self.put_pair(v, fp, code),
                _ => {}
            }
        }
        Ok(())
    }

    fn move_register(&self, b: &Body, v: usize) -> Option<usize> {
        let reg = register(self.home[v])?;
        Some(reg as usize + if b.insts[v].result() == Ty::V128 { 32 } else { 0 })
    }

    fn edge(&mut self, b: &Body, u: &Unit, to: u32, args: &[u32], before: u32) {
        let first = b.blocks[to as usize].start + before;
        // A move into a block parameter can overwrite a later source even
        // when the two SSA names differ but share a physical register.
        let mut written = 0u64;
        let clash = args.iter().enumerate().any(|(k, &r)| {
            if let Kind::Value(v) = Ref(r).kind()
                && ((v >= first && v < first + k as u32)
                    || self.move_register(b, v as usize).is_some_and(|r| written & (1 << r) != 0))
            {
                return true;
            }
            if let Some(dst) = self.move_register(b, first as usize + k) {
                written |= 1 << dst;
            }
            false
        });
        if !clash {
            for (k, &r) in args.iter().enumerate() {
                let dst = first as usize + k;
                self.copy_ref_to(b, u, Ref(r), self.home[dst], b.insts[dst].result());
            }
            return;
        }
        self.shuffle(b, u, first, args);
    }

    // Each pending copy reads at most one other destination. Peel the copies
    // with no readers first. What remains is a set of disjoint cycles, each of
    // which can be rotated with a single temporary. Keep v0..v3 intact for
    // results of an invoke until its normal edge has been shuffled.
    fn shuffle(&mut self, b: &Body, u: &Unit, first: u32, args: &[u32]) {
        let mut regs = [NONE; 64];
        self.transfers.clear();
        self.transfers.resize(args.len(), (0, NONE));
        for k in 0..args.len() {
            if let Some(reg) = self.move_register(b, first as usize + k) {
                regs[reg] = k as u32;
            }
        }
        for (k, &r) in args.iter().enumerate() {
            if let Kind::Value(v) = Ref(r).kind() {
                let src = match self.move_register(b, v as usize) {
                    Some(reg) => regs[reg],
                    None if v.wrapping_sub(first) < args.len() as u32 => v - first,
                    None => NONE,
                };
                if src != NONE {
                    self.transfers[k].1 = src;
                    self.transfers[src as usize].0 += 1;
                }
            }
        }
        for cycle in [false, true] {
            for start in 0..args.len() {
                let (readers, src) = self.transfers[start];
                if readers == NONE || src == start as u32 || (!cycle && readers != 0) {
                    continue;
                }
                if cycle {
                    let v = first + start as u32;
                    if b.insts[v as usize].result() == Ty::V128 {
                        self.move_vector(self.home[v as usize], 7);
                    } else {
                        self.get(b, u, Ref::value(v), X14);
                    }
                }
                let mut k = start;
                loop {
                    let dst = first + k as u32;
                    let ty = b.insts[dst as usize].result();
                    let home = self.home[dst as usize];
                    let src = self.transfers[k].1;
                    self.transfers[k].0 = NONE;
                    if cycle && src == start as u32 {
                        if ty == Ty::V128 {
                            self.put_float(dst, ty, 7);
                        } else {
                            self.put_raw(dst, X14);
                        }
                        break;
                    }
                    self.copy_ref_to(b, u, Ref(args[k]), home, ty);
                    if src == NONE {
                        break;
                    }
                    k = src as usize;
                    self.transfers[k].0 -= 1;
                    if self.transfers[k].0 != 0 {
                        break;
                    }
                }
            }
        }
    }

    fn copy_ref_to(&mut self, b: &Body, u: &Unit, r: Ref, dest: u32, ty: Ty) {
        if dest == NONE || matches!(r.kind(), Kind::Value(v) if self.home[v as usize] == dest) {
            return;
        }
        let d = dest as i64;
        if ty == Ty::V128 {
            if let Kind::Value(v) = r.kind() {
                let src = self.home[v as usize];
                if let Some(fp) = register(dest) {
                    self.move_vector(src, fp);
                } else {
                    let fp = register(src).unwrap_or_else(|| {
                        self.move_vector(src, 6);
                        6
                    });
                    self.store_fp_at(4, fp, SP, d);
                }
            }
        } else if let Some(reg) = register(dest) {
            self.get(b, u, r, reg);
        } else {
            let src = if matches!(r.kind(), Kind::Int(0)) { 31 } else { self.source(b, u, r, X12) };
            self.store_at(Asz::X, src, SP, d);
        }
    }
}

fn int_cond(c: Cond) -> Ac {
    match c {
        Cond::Eq => Ac::Eq,
        Cond::Ne => Ac::Ne,
        Cond::ULt => Ac::Lo,
        Cond::ULe => Ac::Ls,
        Cond::UGt => Ac::Hi,
        Cond::UGe => Ac::Hs,
        Cond::SLt => Ac::Lt,
        Cond::SLe => Ac::Le,
        Cond::SGt => Ac::Gt,
        _ => Ac::Ge,
    }
}
