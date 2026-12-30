//! The simplest machine code for a final body: every value has a place in the frame, every instruction is one fixed sequence that
//! loads its operands, works in rax, rcx, rdx, r10, r11, xmm0 and xmm1, and stores the result. Nothing is in a register between two
//! instructions. Same interface as `machine::compile`, so that one can check the other.
use form::{Atomic, Body, Change, Cond, Const, Conv, How, Inst, Kind, Mem as Bits, Op, Ref, Sig, Sym, Ty, VARIADIC, order};
use machine::compile::{Frame, LIB, Refusal, Row, Unit};
use machine::x64::{Cond as Cc, *};

/// Functions that the code calls by itself; `LIB` + index is the number in a relocation. The first four are those of `machine`.
pub const LIBS: [&str; 5] = ["memcpy", "memmove", "memset", "_Unwind_Resume", "__tls_get_addr"];
const THREAD_GET: u32 = LIB + 4;

const NONE: u32 = u32::MAX;
const ARGS: [Reg; 6] = [RDI, RSI, RDX, RCX, Reg(8), Reg(9)];
const R10: Reg = Reg(10);
const R11: Reg = Reg(11);
const X0: Xmm = Xmm(0);
const X1: Xmm = Xmm(1);
/// Used only to move values from place to place, so that results of a call survive it.
const X7: Xmm = Xmm(7);

fn is_float(t: Ty) -> bool {
    matches!(t, Ty::F32 | Ty::F64 | Ty::V128)
}
fn size(t: Ty) -> Size {
    match t {
        Ty::I8 => Size::B,
        Ty::I16 => Size::W,
        Ty::I32 | Ty::F32 => Size::D,
        _ => Size::Q,
    }
}
fn wide(t: Ty) -> Size {
    size(t).max(Size::D)
}
fn width(t: Ty) -> u32 {
    t.bytes() * 8
}

#[derive(Clone, Copy)]
enum Where {
    Int(Reg),
    Float(Xmm),
    /// Offset in the area of stack arguments.
    Stack(u32),
    /// The bytes themselves.
    Bytes(u32, u32),
}

/// Where the arguments of a signature travel; the bytes on the stack, and how many are in xmm registers.
fn places(b: &Body, s: &Sig, mut f: impl FnMut(usize, Where)) -> Result<(u32, u32), Refusal> {
    let (mut ints, mut floats, mut stack) = (0, 0, 0u32);
    // The second half of a 128-bit integer goes where the first one went.
    let mut rest: Option<bool> = None;
    for (k, a) in b.sig_args(s).iter().enumerate() {
        if a.how == How::Stack {
            if a.align > 4 {
                return Err("an argument on the stack with more than 16 bytes alignment");
            }
            stack = stack.next_multiple_of(8.max(1 << a.align));
            f(k, Where::Bytes(stack, a.size));
            stack += a.size.next_multiple_of(8);
        } else if a.ty == Ty::V256 {
            return Err("a vector of 32 bytes");
        } else if is_float(a.ty) {
            if floats < 8 {
                f(k, Where::Float(Xmm(floats)));
                floats += 1;
            } else {
                let n = if a.ty == Ty::V128 && a.size != 8 { 16 } else { 8 };
                stack = stack.next_multiple_of(n);
                f(k, Where::Stack(stack));
                stack += n;
            }
        } else {
            let first = rest.is_none() && a.ty == Ty::I64 && a.align == 4;
            let on_stack = rest.take().unwrap_or(ints + first as usize >= 6);
            if first {
                rest = Some(on_stack);
                if on_stack {
                    stack = stack.next_multiple_of(16);
                }
            }
            if on_stack {
                f(k, Where::Stack(stack));
                stack += 8;
            } else {
                f(k, Where::Int(ARGS[ints]));
                ints += 1;
            }
        }
    }
    Ok((stack, floats as u32))
}

fn results(b: &Body, s: &Sig, mut f: impl FnMut(usize, Where)) {
    let (mut ints, mut floats) = ([RAX, RDX].into_iter(), [X0, X1].into_iter());
    for (k, a) in b.sig_results(s).iter().enumerate() {
        f(k, if is_float(a.ty) { Where::Float(floats.next().unwrap()) } else { Where::Int(ints.next().unwrap()) });
    }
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

#[derive(Default)]
pub struct Compiler {
    pub asm: Asm,
    pub rows: Vec<Row>,
    pub frame: Vec<(u32, Frame)>,
    /// (offset, place) where the source line changes.
    pub lines: Vec<(u32, u32)>,
    uses: Vec<u32>,
    last: Vec<u32>,
    /// Whether the value is needed outside its block.
    crosses: Vec<bool>,
    /// Offset from rsp of a value's place.
    home: Vec<u32>,
    free: [Vec<u32>; 2],
    /// Offset from rsp of each slot.
    pub slot_at: Vec<u32>,
    blocks: Vec<Label>,
    calls: Vec<(Label, Label, Option<(Label, bool)>)>,
    frames: Vec<(Label, Frame)>,
    places: Vec<(Label, u32)>,
    /// Where values wait while an edge moves them, and the size of the frame.
    wait: u32,
    total: u32,
    frame_pointer: bool,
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

    fn function(&mut self, b: &Body, u: &Unit, start: u32, relocs: usize) -> Result<u32, Refusal> {
        let own = &b.sigs[0];
        if !matches!(own.conv, Conv::C | Conv::Rust | Conv::SysV64)
            || own.flags & VARIADIC != 0 && !cfg!(all(target_os = "linux", target_arch = "x86_64"))
        {
            return Err("another calling convention");
        }
        self.arrange(b)?;
        self.asm.forget_labels();
        self.calls.clear();
        self.frames.clear();
        self.places.clear();
        self.blocks.clear();
        for _ in &b.blocks {
            let l = self.asm.label();
            self.blocks.push(l);
        }
        self.begin(b)?;
        let mut line = 0;
        for k in 0..b.blocks.len() {
            let l = self.blocks[k];
            self.asm.place(l);
            let q = b.blocks[k];
            for n in q.start + q.params as u32..q.end {
                let p = b.place.get(n as usize).copied().unwrap_or(0);
                if p != line {
                    line = p;
                    let l = self.here();
                    self.places.push((l, p));
                }
                let i = &b.insts[n as usize];
                if self.uses[n as usize] == 0 && !i.op.acts() && !(i.op == Op::Load && i.aux & (Bits::ORDER | Bits::VOLATILE) != 0) {
                    continue;
                }
                self.one(b, u, n, k as u32 + 1)?;
            }
        }
        self.asm.finish(start, relocs, |_, _| {});
        let at = |l: Label| self.asm.at(l) - start;
        self.rows.clear();
        self.rows.extend(self.calls.iter().map(|&(s, e, p)| Row { start: at(s), end: at(e), pad: p.map(|(l, catches)| (at(l), catches)) }));
        self.frame.clear();
        self.frame.extend(self.frames.iter().map(|&(l, f)| (at(l), f)));
        self.lines.clear();
        self.lines.extend(self.places.iter().map(|&(l, p)| (at(l), p)));
        Ok(start)
    }

    fn here(&mut self) -> Label {
        let l = self.asm.label();
        self.asm.place(l);
        l
    }

    /// Gives every value a place. A value that stays in its block hands its place on after its last use.
    fn arrange(&mut self, b: &Body) -> Result<(), Refusal> {
        let n = b.insts.len();
        b.count_uses(&mut self.uses);
        self.last.clear();
        self.last.resize(n, 0);
        self.crosses.clear();
        self.crosses.resize(n, false);
        self.home.clear();
        self.home.resize(n, NONE);
        let (mut out, mut most) = (0u32, 0u32);
        for q in &b.blocks {
            for k in q.start..q.end {
                let i = &b.insts[k as usize];
                let mut read = |r: Ref| {
                    if let Kind::Value(v) = r.kind() {
                        self.last[v as usize] = k;
                        self.crosses[v as usize] |= v < q.start;
                    }
                };
                let o = i.op.operands();
                (o[0] && i.op != Op::Watch).then(|| read(i.a));
                o[1].then(|| read(i.b));
                o[2].then(|| read(Ref(i.c)));
                if i.op.has_list() {
                    let l = b.list(i.c);
                    b.list_operands(i, |k| read(Ref(l[k])));
                }
                if matches!(i.op, Op::Call | Op::Invoke) {
                    out = out.max(places(b, b.sig(i), |_, _| {})?.0);
                }
                b.edges(i, |_, args, _, _| most = most.max(args.len() as u32));
            }
        }
        out = out.next_multiple_of(16);
        if b.sigs[0].flags & VARIADIC != 0 {
            out += machine::compile::VA_BYTES;
        }
        self.wait = out;
        let mut top = out + most * 16;
        self.free.iter_mut().for_each(Vec::clear);
        for q in &b.blocks {
            for k in q.start..q.end {
                let i = &b.insts[k as usize];
                let t = i.result();
                if t == Ty::V256 {
                    return Err("a vector of 32 bytes");
                }
                // A second result is written together with the first, before the operands are free.
                let second = b.insts.get(k as usize + 1).is_some_and(|s| s.op == Op::Second && k + 1 < q.end);
                for v in [Some(k), second.then_some(k + 1)].into_iter().flatten() {
                    let t = b.insts[v as usize].result();
                    if t == Ty::None || self.home[v as usize] != NONE {
                        continue;
                    }
                    let big = t == Ty::V128;
                    let kept = self.crosses[v as usize] || b.insts[v as usize].op == Op::Param;
                    let old = if kept { None } else { self.free[big as usize].pop() };
                    self.home[v as usize] = old.unwrap_or_else(|| {
                        if big {
                            top = top.next_multiple_of(16);
                        }
                        top += if big { 16 } else { 8 };
                        top - if big { 16 } else { 8 }
                    });
                }
                let (home, free) = (&self.home, &mut self.free);
                let mut done = |r: Ref| {
                    if let Kind::Value(v) = r.kind() {
                        let x = &b.insts[v as usize];
                        if self.last[v as usize] == k && !self.crosses[v as usize] && x.op != Op::Param && home[v as usize] != NONE {
                            let list = &mut free[(x.result() == Ty::V128) as usize];
                            if !list.contains(&home[v as usize]) {
                                list.push(home[v as usize]);
                            }
                        }
                    }
                };
                let o = i.op.operands();
                (o[0] && !matches!(i.op, Op::Watch | Op::Second)).then(|| done(i.a));
                o[1].then(|| done(i.b));
                o[2].then(|| done(Ref(i.c)));
                if i.op == Op::Call {
                    let l = b.list(i.c);
                    b.list_operands(i, |k| done(Ref(l[k])));
                }
            }
            // What was local to this block is free again.
            self.free.iter_mut().for_each(Vec::clear);
        }
        self.slot_at.clear();
        for s in &b.slots {
            let (Const::Bits(size), Const::Bits(align)) = (s.size, s.align) else { return Err("a template") };
            if size + align + top as u64 > 1 << 30 {
                return Err("a frame of more than 1 GB");
            }
            top = top.next_multiple_of(16);
            self.slot_at.push(top);
            // rsp is a multiple of 16 only; more is found when the address is taken.
            top += size as u32 + if align > 16 { align as u32 } else { 0 };
        }
        self.total = top.next_multiple_of(16) + 8;
        Ok(())
    }

    fn begin(&mut self, b: &Body) -> Result<(), Refusal> {
        let f = self.total as i32;
        let flags = b.sigs[0].flags;
        self.frame_pointer = flags & form::FRAME_POINTER != 0 || flags & form::NON_LEAF_FRAME_POINTER != 0
            && b.insts.iter().any(|i| match i.op {
                Op::Call | Op::Invoke | Op::Set | Op::Resume => true,
                Op::Copy => i.aux & Bits::OVERLAP != 0 || !matches!(Ref(i.c).kind(), Kind::Int(0..=64)),
                Op::ThreadAddr => i.aux != form::TLS_INITIAL_EXEC,
                _ => false,
            });
        if self.frame_pointer {
            self.asm.push(RBP);
            let l = self.here();
            self.frames.push((l, Frame::Size(16)));
            self.frames.push((l, Frame::Saved(6, 16)));
            self.asm.mov_rr(Size::Q, RBP, RSP);
        }
        let adjust = f - 8 * self.frame_pointer as i32;
        if adjust >= 4096 {
            // Every page is touched in order, so that the guard page is not stepped over.
            self.asm.lea(Size::Q, R11, Mem::at(RSP, -adjust));
            self.asm.mov_rr(Size::Q, R10, RSP);
            let l = self.here();
            self.asm.alu_ri(Alu::Sub, Size::Q, R10, 4096);
            self.asm.alu_mi(Alu::Or, Size::D, Mem::at(R10, 0), 0);
            self.asm.alu_rr(Alu::Cmp, Size::Q, R10, R11);
            self.asm.jcc(Cc::A, l);
        }
        if adjust != 0 {
            self.asm.alu_ri(Alu::Sub, Size::Q, RSP, adjust);
        }
        let l = self.here();
        self.frames.push((l, Frame::Size(f as u32 + 8)));
        let mut all = vec![];
        let (stack, fp) = places(b, &b.sigs[0], |k, w| all.push((k, w)))?;
        if b.sigs[0].flags & VARIADIC != 0 {
            let gp = all.iter().filter(|(_, w)| matches!(w, Where::Int(_))).count();
            self.asm.lea(Size::Q, RAX, Mem::at(RSP, f + 8 + stack as i32));
            machine::compile::save_varargs(&mut self.asm, self.wait - machine::compile::VA_BYTES, gp, fp);
        }
        let (first, params) = (b.blocks[0].start, b.blocks[0].params as u32);
        for n in first..first + params {
            let (c, t) = (b.insts[n as usize].c, b.insts[n as usize].ty);
            let (_, w) = all[c as usize];
            let to = self.at(n);
            let given = |o: u32| Mem::at(RSP, f + 8 + o as i32);
            match w {
                Where::Int(r) => self.asm.store(Size::Q, to, r),
                Where::Float(x) => self.asm.vec_store(if t == Ty::V128 { VecStore::MovUps } else { VecStore::MovSd }, to, x),
                Where::Stack(o) if t == Ty::V128 && b.sig_args(&b.sigs[0])[c as usize].size != 8 => {
                    self.asm.vec_rm(Vec2::MovUps, X0, given(o));
                    self.asm.vec_store(VecStore::MovUps, to, X0);
                }
                Where::Stack(o) => {
                    self.asm.load(Size::Q, RAX, given(o));
                    self.asm.store(Size::Q, to, RAX);
                }
                Where::Bytes(o, _) => {
                    self.asm.lea(Size::Q, RAX, given(o));
                    self.asm.store(Size::Q, to, RAX);
                }
            }
        }
        Ok(())
    }

    fn at(&self, v: u32) -> Mem {
        debug_assert!(self.home[v as usize] != NONE);
        Mem::at(RSP, self.home[v as usize] as i32)
    }

    /// All 64 bits of the operand; those above its type's width are unknown.
    fn get(&mut self, b: &Body, u: &Unit, r: Ref, to: Reg) {
        match r.kind() {
            Kind::Value(v) => {
                let m = self.at(v);
                self.asm.load(Size::Q, to, m)
            }
            Kind::Int(v) => self.asm.mov_ri(to, v as i64 as u64),
            Kind::Const(c) => {
                let Const::Bits(v) = b.consts[c as usize] else { unreachable!("a template") };
                self.asm.mov_ri(to, v)
            }
            Kind::Sym(s) => {
                let Sym::Global(g) = b.syms[s as usize] else { unreachable!("a template") };
                if (u.is_local)(g) {
                    self.asm.lea(Size::Q, to, Mem::sym(g as u32, Fix::Rel, 0));
                } else {
                    self.asm.load(Size::Q, to, Mem::sym(g as u32, Fix::Got, 0));
                }
            }
        }
    }
    /// With zeros above.
    fn get_zero(&mut self, b: &Body, u: &Unit, r: Ref, t: Ty, to: Reg) {
        self.get(b, u, r, to);
        if size(t) != Size::Q {
            self.asm.extend_rr(None, size(t), to, to);
        }
    }
    fn get_signed(&mut self, b: &Body, u: &Unit, r: Ref, t: Ty, to: Reg) {
        self.get(b, u, r, to);
        if size(t) != Size::Q {
            self.asm.extend_rr(Some(Size::Q), size(t), to, to);
        }
    }
    fn get_float(&mut self, b: &Body, u: &Unit, r: Ref, t: Ty, to: Xmm) {
        match r.kind() {
            Kind::Value(v) => {
                let m = self.at(v);
                self.asm.vec_rm(if t == Ty::V128 { Vec2::MovUps } else { Vec2::MovQ }, to, m)
            }
            _ => {
                self.get(b, u, r, R11);
                self.asm.from_int(FromInt::MovD, Size::Q, to, R11);
            }
        }
    }
    fn put(&mut self, v: u32, from: Reg) {
        if self.home[v as usize] != NONE {
            let m = self.at(v);
            self.asm.store(Size::Q, m, from);
        }
    }
    fn put_second(&mut self, b: &Body, n: u32, from: Reg) {
        if b.insts.get(n as usize + 1).is_some_and(|i| i.op == Op::Second) {
            self.put(n + 1, from);
        }
    }
    fn put_float(&mut self, v: u32, t: Ty, from: Xmm) {
        let m = self.at(v);
        self.asm.vec_store(if t == Ty::V128 { VecStore::MovUps } else { VecStore::MovSd }, m, from);
    }
    fn is_vector(b: &Body, r: Ref) -> bool {
        matches!(r.kind(), Kind::Value(v) if b.insts[v as usize].result() == Ty::V128)
    }

    /// Moves the arguments of an edge into the parameters of its block. Changes only r11 and xmm7.
    fn edge(&mut self, b: &Body, u: &Unit, to: u32, args: &[u32], before: u32) {
        let first = b.blocks[to as usize].start + before;
        let clash = args.iter().enumerate().any(|(k, &r)| matches!(Ref(r).kind(), Kind::Value(v) if v >= first && v < first + k as u32));
        let copy = |s: &mut Self, r: Ref, from: Option<Mem>, to: Mem| {
            if Self::is_vector(b, r) {
                let Kind::Value(v) = r.kind() else { unreachable!() };
                let from = from.unwrap_or(s.at(v));
                s.asm.vec_rm(Vec2::MovUps, X7, from);
                s.asm.vec_store(VecStore::MovUps, to, X7);
            } else {
                match from {
                    Some(m) => s.asm.load(Size::Q, R11, m),
                    None => s.get(b, u, r, R11),
                }
                s.asm.store(Size::Q, to, R11);
            }
        };
        let wait = |k: usize| Mem::at(RSP, self.wait as i32 + 16 * k as i32);
        let waits: Vec<Mem> = (0..args.len()).map(wait).collect();
        if clash {
            args.iter().zip(&waits).for_each(|(&r, &w)| copy(self, Ref(r), None, w));
        }
        for (k, &r) in args.iter().enumerate() {
            if Ref(r) != Ref::value(first + k as u32) {
                let m = self.at(first + k as u32);
                copy(self, Ref(r), clash.then(|| waits[k]), m);
            }
        }
    }

    /// The last row of `calls` gets the landing block later.
    fn call(&mut self, b: &Body, u: &Unit, i: &Inst, args: &[u32]) -> Result<(), Refusal> {
        let s = *b.sig(i);
        if matches!(s.conv, Conv::Tail | Conv::Win64 | Conv::Interrupt) {
            return Err("a call with another calling convention");
        }
        let mut all = vec![];
        let (_, floats) = places(b, &s, |k, w| all.push((k, w)))?;
        let a = b.sig_args(&s);
        // The stack first, because it needs registers.
        for &(k, w) in &all {
            let r = Ref(args[k]);
            match w {
                Where::Stack(o) if a[k].ty == Ty::V128 => {
                    self.get_float(b, u, r, Ty::V128, X0);
                    self.asm.vec_store(if a[k].size == 8 { VecStore::MovSd } else { VecStore::MovUps }, Mem::at(RSP, o as i32), X0);
                }
                Where::Stack(o) => {
                    self.argument(b, u, r, a[k], RAX);
                    self.asm.store(Size::Q, Mem::at(RSP, o as i32), RAX);
                }
                Where::Bytes(o, n) => {
                    self.get(b, u, r, RSI);
                    self.asm.lea(Size::Q, RDI, Mem::at(RSP, o as i32));
                    self.asm.mov_ri(RCX, n as u64);
                    self.asm.plain(Plain::RepMovsB);
                }
                _ => {}
            }
        }
        for &(k, w) in &all {
            match w {
                Where::Int(to) => self.argument(b, u, Ref(args[k]), a[k], to),
                Where::Float(x) => self.get_float(b, u, Ref(args[k]), a[k].ty, x),
                _ => {}
            }
        }
        let direct = match i.a.kind() {
            Kind::Sym(s) => match b.syms[s as usize] {
                Sym::Global(g) => Some(g as u32),
                _ => return Err("a template"),
            },
            _ => {
                self.get(b, u, i.a, R11);
                None
            }
        };
        if s.flags & VARIADIC != 0 {
            self.asm.mov_ri(RAX, floats as u64);
        }
        let start = self.here();
        match direct {
            Some(g) => self.asm.call_sym(g),
            None => self.asm.call_r(R11),
        }
        let end = self.here();
        self.calls.push((start, end, None));
        Ok(())
    }
    fn argument(&mut self, b: &Body, u: &Unit, r: Ref, a: form::Arg, to: Reg) {
        self.get(b, u, r, to);
        if size(a.ty) < Size::D {
            match a.how {
                How::ZExt => self.asm.extend_rr(None, size(a.ty), to, to),
                How::SExt => self.asm.extend_rr(Some(Size::D), size(a.ty), to, to),
                _ => {}
            }
        }
    }
    fn library(&mut self, which: u32) {
        let start = self.here();
        self.asm.call_sym(LIB + which);
        let end = self.here();
        self.calls.push((start, end, None));
    }

    fn jump(&mut self, to: u32, next: u32) {
        if to != next {
            let l = self.blocks[to as usize];
            self.asm.jmp(l);
        }
    }

    fn one(&mut self, b: &Body, u: &Unit, n: u32, next: u32) -> Result<(), Refusal> {
        let i = b.insts[n as usize];
        let (t, c) = (i.ty, Ref(i.c));
        let (s, w) = (size(t), wide(t));
        match i.op {
            Op::And | Op::Or | Op::Xor if t == Ty::V128 => {
                self.get_float(b, u, i.a, t, X0);
                self.get_float(b, u, i.b, t, X1);
                self.asm.vec_rr([Vec2::PAnd, Vec2::POr, Vec2::PXor][i.op as usize - Op::And as usize], X0, X1);
                self.put_float(n, t, X0);
            }
            Op::Add | Op::Sub | Op::And | Op::Or | Op::Xor | Op::Mul => {
                self.get(b, u, i.a, RAX);
                self.get(b, u, i.b, RCX);
                match i.op {
                    Op::Mul => self.asm.get_rr(Get::IMul, w, RAX, RCX),
                    o => {
                        let o = match o {
                            Op::Add => Alu::Add,
                            Op::Sub => Alu::Sub,
                            Op::And => Alu::And,
                            Op::Or => Alu::Or,
                            _ => Alu::Xor,
                        };
                        self.asm.alu_rr(o, w, RAX, RCX)
                    }
                }
                self.put(n, RAX);
            }
            Op::UDiv | Op::URem | Op::SDiv | Op::SRem | Op::DivRem => {
                let signed = matches!(i.op, Op::SDiv | Op::SRem) || i.op == Op::DivRem && i.aux == 1;
                if signed {
                    self.get_signed(b, u, i.a, t, RAX);
                    self.get_signed(b, u, i.b, t, RCX);
                    self.asm.plain(if w == Size::Q { Plain::Cqo } else { Plain::Cdq });
                } else {
                    self.get_zero(b, u, i.a, t, RAX);
                    self.get_zero(b, u, i.b, t, RCX);
                    self.asm.zero(RDX);
                }
                self.asm.unary_r(if signed { Unary::IDiv } else { Unary::Div }, w, RCX);
                self.put(n, if matches!(i.op, Op::UDiv | Op::SDiv | Op::DivRem) { RAX } else { RDX });
                self.put_second(b, n, RDX);
            }
            Op::Shl | Op::LShr | Op::AShr => {
                match i.op {
                    Op::Shl => self.get(b, u, i.a, RAX),
                    Op::LShr => self.get_zero(b, u, i.a, t, RAX),
                    _ => self.get_signed(b, u, i.a, t, RAX),
                }
                self.get(b, u, i.b, RCX);
                self.asm.shift_rcl([Shift::Shl, Shift::Shr, Shift::Sar][i.op as usize - Op::Shl as usize], w, RAX);
                self.put(n, RAX);
            }
            Op::RotL | Op::RotR => {
                self.get(b, u, i.a, RAX);
                self.get(b, u, i.b, RCX);
                self.asm.shift_rcl(if i.op == Op::RotL { Shift::Rol } else { Shift::Ror }, s, RAX);
                self.put(n, RAX);
            }
            Op::AddO | Op::SubO | Op::MulO | Op::MulWide | Op::AddC | Op::SubB => {
                self.get(b, u, i.a, RAX);
                self.get(b, u, i.b, R10);
                let signed = i.aux == 1;
                let mut flag = if signed { Cc::O } else { Cc::B };
                match i.op {
                    Op::AddO => self.asm.alu_rr(Alu::Add, s, RAX, R10),
                    Op::SubO => self.asm.alu_rr(Alu::Sub, s, RAX, R10),
                    Op::MulO | Op::MulWide => {
                        self.asm.unary_r(if signed { Unary::IMul } else { Unary::Mul }, s, R10);
                        flag = Cc::O;
                        if i.op == Op::MulWide {
                            if s == Size::B {
                                self.asm.mov_rr(Size::D, RDX, RAX);
                                self.asm.shift_ri(Shift::Shr, Size::D, RDX, 8);
                            }
                            self.put(n, RAX);
                            self.put_second(b, n, RDX);
                            return Ok(());
                        }
                    }
                    _ => {
                        self.get(b, u, c, RCX);
                        // The carry flag becomes what cl is.
                        self.asm.alu_ri(Alu::Add, Size::B, RCX, -1);
                        self.asm.alu_rr(if i.op == Op::AddC { Alu::Adc } else { Alu::Sbb }, s, RAX, R10);
                        flag = Cc::B;
                    }
                }
                self.asm.set(flag, RDX);
                self.put(n, RAX);
                self.put_second(b, n, RDX);
            }
            // Written by the instruction before it.
            Op::Second => {}
            Op::FAdd | Op::FSub | Op::FMul | Op::FDiv => {
                self.get_float(b, u, i.a, t, X0);
                self.get_float(b, u, i.b, t, X1);
                let o = [[Vec2::AddSs, Vec2::SubSs, Vec2::MulSs, Vec2::DivSs], [Vec2::AddSd, Vec2::SubSd, Vec2::MulSd, Vec2::DivSd]];
                self.asm.vec_rr(o[(t == Ty::F64) as usize][i.op as usize - Op::FAdd as usize], X0, X1);
                self.put_float(n, t, X0);
            }
            Op::FNeg => {
                self.get(b, u, i.a, RAX);
                self.asm.bit_ri(Bit::Btc, s, RAX, width(t) as u8 - 1);
                self.put(n, RAX);
            }
            Op::Sqrt => {
                self.get_float(b, u, i.a, t, X0);
                self.asm.vec_rr(if t == Ty::F32 { Vec2::SqrtSs } else { Vec2::SqrtSd }, X0, X0);
                self.put_float(n, t, X0);
            }
            Op::Clz => {
                self.get_zero(b, u, i.a, t, RAX);
                self.asm.get_rr(Get::Bsr, Size::Q, RCX, RAX);
                self.asm.mov_ri(RDX, u64::MAX);
                self.asm.cmov_rr(Cc::E, Size::Q, RCX, RDX);
                self.asm.mov_ri(RAX, width(t) as u64 - 1);
                self.asm.alu_rr(Alu::Sub, Size::D, RAX, RCX);
                self.put(n, RAX);
            }
            Op::Ctz => {
                self.get_zero(b, u, i.a, t, RAX);
                self.asm.get_rr(Get::Bsf, Size::Q, RCX, RAX);
                self.asm.mov_ri(RDX, width(t) as u64);
                self.asm.cmov_rr(Cc::E, Size::Q, RCX, RDX);
                self.put(n, RCX);
            }
            Op::Pop => {
                self.get_zero(b, u, i.a, t, RAX);
                let a = &mut self.asm;
                let half = |a: &mut Asm, by: u8, mask: u64| {
                    a.mov_rr(Size::Q, RCX, RAX);
                    a.shift_ri(Shift::Shr, Size::Q, RCX, by);
                    a.mov_ri(RDX, mask);
                    a.alu_rr(Alu::And, Size::Q, RCX, RDX);
                };
                half(a, 1, 0x5555_5555_5555_5555);
                a.alu_rr(Alu::Sub, Size::Q, RAX, RCX);
                half(a, 2, 0x3333_3333_3333_3333);
                a.alu_rr(Alu::And, Size::Q, RAX, RDX);
                a.alu_rr(Alu::Add, Size::Q, RAX, RCX);
                a.mov_rr(Size::Q, RCX, RAX);
                a.shift_ri(Shift::Shr, Size::Q, RCX, 4);
                a.alu_rr(Alu::Add, Size::Q, RAX, RCX);
                a.mov_ri(RDX, 0x0f0f_0f0f_0f0f_0f0f);
                a.alu_rr(Alu::And, Size::Q, RAX, RDX);
                a.mov_ri(RDX, 0x0101_0101_0101_0101);
                a.get_rr(Get::IMul, Size::Q, RAX, RDX);
                a.shift_ri(Shift::Shr, Size::Q, RAX, 56);
                self.put(n, RAX);
            }
            Op::Swap => {
                self.get(b, u, i.a, RAX);
                match s {
                    Size::B => {}
                    Size::W => self.asm.shift_ri(Shift::Rol, Size::W, RAX, 8),
                    _ => self.asm.bswap(s, RAX),
                }
                self.put(n, RAX);
            }
            Op::Join => {
                self.get(b, u, i.a, RAX);
                self.get(b, u, i.b, RCX);
                let h = self.home[n as usize] as i32;
                self.asm.store(Size::Q, Mem::at(RSP, h), RAX);
                self.asm.store(Size::Q, Mem::at(RSP, h + 8), RCX);
            }
            Op::Half => {
                let Kind::Value(v) = i.a.kind() else { return Err("a constant vector") };
                let h = self.home[v as usize] as i32 + 8 * i.aux as i32;
                self.asm.load(Size::Q, RAX, Mem::at(RSP, h));
                self.put(n, RAX);
            }
            Op::Splat => {
                self.get_zero(b, u, i.a, i.from(), RAX);
                self.asm.mov_ri(RCX, u64::MAX / (u64::MAX >> (64 - width(i.from()))));
                self.asm.get_rr(Get::IMul, Size::Q, RAX, RCX);
                let h = self.home[n as usize] as i32;
                self.asm.store(Size::Q, Mem::at(RSP, h), RAX);
                self.asm.store(Size::Q, Mem::at(RSP, h + 8), RAX);
            }
            Op::LaneCmp => {
                self.get_float(b, u, i.a, t, X0);
                self.get_float(b, u, i.b, t, X1);
                let o = [[Vec2::PCmpEqB, Vec2::PCmpEqW, Vec2::PCmpEqD], [Vec2::PCmpGtB, Vec2::PCmpGtW, Vec2::PCmpGtD]];
                self.asm.vec_rr(o[(i.aux != Cond::Eq as u16) as usize][size(i.from()) as usize], X0, X1);
                self.put_float(n, t, X0);
            }
            Op::Tops => {
                self.get_float(b, u, i.a, Ty::V128, X0);
                self.asm.mask(Mask::PMovMskB, RAX, X0);
                self.put(n, RAX);
            }
            Op::Cmp if t.is_float() => {
                let c = Cond::ALL[i.aux as usize];
                let swap = matches!(c, Cond::OLt | Cond::OLe | Cond::FUGt | Cond::FUGe);
                let (x, y) = if swap { (i.b, i.a) } else { (i.a, i.b) };
                self.get_float(b, u, x, t, X0);
                self.get_float(b, u, y, t, X1);
                self.asm.vec_rr(if t == Ty::F32 { Vec2::UComiSs } else { Vec2::UComiSd }, X0, X1);
                let a = &mut self.asm;
                match c {
                    Cond::OEq => {
                        a.set(Cc::E, RAX);
                        a.set(Cc::Np, RCX);
                        a.alu_rr(Alu::And, Size::D, RAX, RCX);
                    }
                    Cond::UNe => {
                        a.set(Cc::Ne, RAX);
                        a.set(Cc::P, RCX);
                        a.alu_rr(Alu::Or, Size::D, RAX, RCX);
                    }
                    Cond::OGt | Cond::OLt => a.set(Cc::A, RAX),
                    Cond::OGe | Cond::OLe => a.set(Cc::Ae, RAX),
                    Cond::FULt | Cond::FUGt => a.set(Cc::B, RAX),
                    Cond::FULe | Cond::FUGe => a.set(Cc::Be, RAX),
                    Cond::UEq => a.set(Cc::E, RAX),
                    Cond::ONe => a.set(Cc::Ne, RAX),
                    Cond::Ord => a.set(Cc::Np, RAX),
                    _ => a.set(Cc::P, RAX),
                }
                self.put(n, RAX);
            }
            Op::Cmp => {
                self.get(b, u, i.a, RAX);
                self.get(b, u, i.b, RCX);
                self.asm.alu_rr(Alu::Cmp, s, RAX, RCX);
                self.asm.set(int_cond(Cond::ALL[i.aux as usize]), RAX);
                self.put(n, RAX);
            }
            Op::Select if t == Ty::V128 => {
                let (Kind::Value(x), Kind::Value(y)) = (i.b.kind(), c.kind()) else { return Err("a constant vector") };
                let (x, y) = (self.at(x), self.at(y));
                self.get(b, u, i.a, RDX);
                self.asm.lea(Size::Q, RAX, x);
                self.asm.lea(Size::Q, RCX, y);
                self.asm.test_rr(Size::B, RDX, RDX);
                self.asm.cmov_rr(Cc::E, Size::Q, RAX, RCX);
                self.asm.vec_rm(Vec2::MovUps, X0, Mem::at(RAX, 0));
                self.put_float(n, t, X0);
            }
            Op::Select => {
                self.get(b, u, i.b, RAX);
                self.get(b, u, c, RCX);
                self.get(b, u, i.a, RDX);
                self.asm.test_rr(Size::B, RDX, RDX);
                self.asm.cmov_rr(Cc::E, Size::Q, RAX, RCX);
                self.put(n, RAX);
            }
            Op::Trunc | Op::Bits | Op::Same => {
                self.get(b, u, i.a, RAX);
                self.put(n, RAX);
            }
            Op::ZExt => {
                self.get_zero(b, u, i.a, i.from(), RAX);
                self.put(n, RAX);
            }
            Op::SExt => {
                self.get_signed(b, u, i.a, i.from(), RAX);
                self.put(n, RAX);
            }
            Op::FExt | Op::FTrunc => {
                self.get_float(b, u, i.a, i.from(), X0);
                self.asm.vec_rr(if i.op == Op::FExt { Vec2::CvtSs2Sd } else { Vec2::CvtSd2Ss }, X0, X0);
                self.put_float(n, t, X0);
            }
            Op::IToF => {
                let o = if t == Ty::F32 { FromInt::CvtSi2Ss } else { FromInt::CvtSi2Sd };
                self.asm.vec_rr(Vec2::XorPs, X0, X0);
                if i.aux == 1 {
                    self.get_signed(b, u, i.a, i.from(), RAX);
                    self.asm.from_int(o, Size::Q, X0, RAX);
                } else {
                    self.get_zero(b, u, i.a, i.from(), RAX);
                    let (big, end) = (self.asm.label(), self.asm.label());
                    self.asm.test_rr(Size::Q, RAX, RAX);
                    self.asm.jcc(Cc::S, big);
                    self.asm.from_int(o, Size::Q, X0, RAX);
                    self.asm.jmp(end);
                    self.asm.place(big);
                    // Half of it, with the lost bit kept for rounding, twice.
                    self.asm.mov_rr(Size::Q, RCX, RAX);
                    self.asm.shift_ri(Shift::Shr, Size::Q, RAX, 1);
                    self.asm.alu_ri(Alu::And, Size::D, RCX, 1);
                    self.asm.alu_rr(Alu::Or, Size::Q, RAX, RCX);
                    self.asm.from_int(o, Size::Q, X0, RAX);
                    self.asm.vec_rr(if t == Ty::F32 { Vec2::AddSs } else { Vec2::AddSd }, X0, X0);
                    self.asm.place(end);
                }
                self.put_float(n, t, X0);
            }
            Op::FToI => {
                self.get_float(b, u, i.a, i.from(), X0);
                if i.from() == Ty::F32 {
                    self.asm.vec_rr(Vec2::CvtSs2Sd, X0, X0);
                }
                self.to_int(t, i.aux == 1);
                self.put(n, RAX);
            }
            Op::SlotAddr => {
                let Const::Bits(align) = b.slots[i.c as usize].align else { return Err("a template") };
                let at = self.slot_at[i.c as usize] as i32;
                self.asm.lea(Size::Q, RAX, Mem::at(RSP, at + if align > 16 { align as i32 - 1 } else { 0 }));
                if align > 16 {
                    self.asm.alu_ri(Alu::And, Size::Q, RAX, -(align as i32));
                }
                self.put(n, RAX);
            }
            Op::Offset => {
                self.get(b, u, i.a, RAX);
                self.get(b, u, i.b, RCX);
                self.asm.lea(Size::Q, RAX, Mem::indexed(RAX, RCX, i.aux as u8, i.c as i32));
                self.put(n, RAX);
            }
            Op::VaList => {
                self.asm.lea(Size::Q, RAX, Mem::at(RSP, (self.wait - machine::compile::VA_BYTES) as i32));
                self.put(n, RAX);
            }
            Op::ThreadAddr => {
                let Kind::Sym(k) = i.a.kind() else { return Err("a thread-local variable without a name") };
                let Sym::Global(g) = b.syms[k as usize] else { return Err("a template") };
                if i.aux == form::TLS_INITIAL_EXEC {
                    self.asm.thread_addr_initial(RAX, g as u32);
                } else {
                    self.asm.thread_addr(g as u32, THREAD_GET);
                }
                self.put(n, RAX);
            }
            Op::Load => {
                self.get(b, u, i.a, RCX);
                let m = Mem::at(RCX, i.c as i32);
                if t == Ty::V128 {
                    self.asm.vec_rm(Vec2::MovUps, X0, m);
                    if self.uses[n as usize] > 0 {
                        self.put_float(n, t, X0);
                    }
                } else {
                    self.asm.extend_or_load(s, RAX, m);
                    if self.uses[n as usize] > 0 {
                        self.put(n, RAX);
                    }
                }
            }
            Op::Store => {
                self.get(b, u, i.a, RCX);
                let m = Mem::at(RCX, i.c as i32);
                if t == Ty::V128 {
                    self.get_float(b, u, i.b, t, X0);
                    self.asm.vec_store(VecStore::MovUps, m, X0);
                } else {
                    self.get(b, u, i.b, RAX);
                    if i.aux & Bits::ORDER == order::SEQ_CST {
                        self.asm.swap(Swap::Xchg, s, m, RAX);
                    } else {
                        self.asm.store(s, m, RAX);
                    }
                }
            }
            Op::Copy => {
                self.get(b, u, i.a, RDI);
                self.get(b, u, i.b, RSI);
                let overlap = i.aux & Bits::OVERLAP != 0;
                match c.kind() {
                    Kind::Int(k) if (0..=64).contains(&k) && !overlap => {
                        let mut at = 0;
                        for s in [Size::Q, Size::D, Size::W, Size::B] {
                            let each = 1 << s as i32;
                            while k - at >= each {
                                self.asm.extend_or_load(s, RAX, Mem::at(RSI, at));
                                self.asm.store(s, Mem::at(RDI, at), RAX);
                                at += each;
                            }
                        }
                    }
                    _ => {
                        self.get(b, u, c, RDX);
                        self.library(overlap as u32);
                    }
                }
            }
            Op::Set => {
                self.get(b, u, i.a, RDI);
                self.get_zero(b, u, i.b, Ty::I8, RSI);
                self.get(b, u, c, RDX);
                self.library(2);
            }
            Op::Rmw => self.change(b, u, n, &i),
            Op::CmpXchg => {
                self.get(b, u, i.a, R10);
                self.get(b, u, i.b, RAX);
                self.get(b, u, c, RCX);
                self.asm.swap(Swap::CmpXchg, s, Mem::at(R10, 0), RCX);
                self.asm.set(Cc::E, RDX);
                self.put(n, RAX);
                self.put_second(b, n, RDX);
            }
            Op::Fence => {
                if i.aux & 7 == order::SEQ_CST && i.aux & Atomic::WEAK == 0 {
                    self.asm.plain(Plain::MFence);
                }
            }
            Op::Pause => self.asm.plain(Plain::Pause),
            Op::Live | Op::Dead | Op::Watch => {}
            Op::Call => {
                self.call(b, u, &i, b.list(i.c))?;
                let mut to = vec![];
                results(b, b.sig(&i), |k, w| to.push((k, w)));
                for (k, w) in to {
                    // A second result that nobody asked for has no instruction.
                    let v = n + k as u32;
                    if (k == 0 || b.insts.get(v as usize).is_some_and(|x| x.op == Op::Second)) && self.home[v as usize] != NONE {
                        match w {
                            Where::Int(r) => self.put(v, r),
                            Where::Float(x) => self.put_float(v, b.insts[v as usize].ty, x),
                            _ => {}
                        }
                    }
                }
            }
            Op::Invoke => {
                let l = b.list(i.c);
                self.call(b, u, &i, &l[1..1 + l[0] as usize])?;
                let mut ways = vec![];
                b.edges(&i, |to, args, before, _| ways.push((to, args.to_vec(), before)));
                let (to, args, before) = &ways[0];
                self.edge(b, u, *to, args, *before);
                let mut given = vec![];
                results(b, b.sig(&i), |k, w| given.push((k, w)));
                for (k, w) in given {
                    let v = b.blocks[*to as usize].start + k as u32;
                    match w {
                        Where::Int(r) => self.put(v, r),
                        Where::Float(x) => self.put_float(v, b.insts[v as usize].ty, x),
                        _ => {}
                    }
                }
                let normal = self.blocks[*to as usize];
                self.asm.jmp(normal);
                let pad = self.here();
                let (to, args, before) = &ways[1];
                self.calls.last_mut().unwrap().2 = Some((pad, b.blocks[*to as usize].landing == 2));
                self.edge(b, u, *to, args, *before);
                let first = b.blocks[*to as usize].start;
                self.put(first, RAX);
                self.jump(*to, next);
            }
            Op::Jump | Op::Branch | Op::Switch => {
                let mut ways = vec![];
                b.edges(&i, |to, args, before, _| ways.push((to, args.to_vec(), before)));
                match i.op {
                    Op::Jump => {}
                    Op::Branch => {
                        self.get(b, u, i.a, RAX);
                        self.asm.test_rr(Size::B, RAX, RAX);
                        let l = self.asm.label();
                        self.asm.jcc(Cc::E, l);
                        let (to, args, before) = &ways[0];
                        self.edge(b, u, *to, args, *before);
                        let yes = self.blocks[*to as usize];
                        self.asm.jmp(yes);
                        self.asm.place(l);
                        ways.swap(0, 1);
                    }
                    _ => {
                        self.get(b, u, i.a, RAX);
                        let l = b.list(i.c);
                        let mut at = 2 + l[1] as usize;
                        for (to, args, before) in &ways[1..] {
                            self.get(b, u, Ref(l[at]), RCX);
                            at += 3 + args.len();
                            self.asm.alu_rr(Alu::Cmp, s, RAX, RCX);
                            let other = self.asm.label();
                            self.asm.jcc(Cc::Ne, other);
                            self.edge(b, u, *to, args, *before);
                            let yes = self.blocks[*to as usize];
                            self.asm.jmp(yes);
                            self.asm.place(other);
                        }
                    }
                }
                let (to, args, before) = &ways[0];
                self.edge(b, u, *to, args, *before);
                self.jump(*to, next);
            }
            Op::Return => {
                let own = b.sigs[0];
                let mut to = vec![];
                results(b, &own, |k, w| to.push((k, w)));
                for (k, w) in to {
                    let r = Ref(b.list(i.c)[k]);
                    match w {
                        Where::Int(x) => self.argument(b, u, r, b.sig_results(&own)[k], x),
                        Where::Float(x) => self.get_float(b, u, r, b.sig_results(&own)[k].ty, x),
                        _ => {}
                    }
                }
                let adjust = self.total as i32 - 8 * self.frame_pointer as i32;
                if self.frame_pointer {
                    let l = self.here();
                    self.frames.push((l, Frame::Remember));
                }
                if adjust != 0 {
                    self.asm.alu_ri(Alu::Add, Size::Q, RSP, adjust);
                }
                if self.frame_pointer {
                    let l = self.here();
                    self.frames.push((l, Frame::Size(16)));
                    self.asm.pop(RBP);
                }
                let l = self.here();
                self.frames.push((l, Frame::Size(8)));
                self.asm.plain(Plain::Ret);
                let l = self.here();
                self.frames.push((l, if self.frame_pointer { Frame::Restore } else { Frame::Size(self.total + 8) }));
            }
            Op::Resume => {
                self.get(b, u, i.a, RDI);
                self.library(3);
                self.asm.plain(Plain::Ud2);
            }
            Op::Never | Op::Trap => self.asm.plain(Plain::Ud2),
            _ => return Err("an operation that a final body does not have"),
        }
        Ok(())
    }

    /// The double in xmm0 to an integer in rax, as `as` does.
    fn to_int(&mut self, t: Ty, signed: bool) {
        let a = &mut self.asm;
        let (end, nan) = (a.label(), a.label());
        let limit = |a: &mut Asm, v: f64| {
            a.mov_ri(R11, v.to_bits());
            a.from_int(FromInt::MovD, Size::Q, X1, R11);
        };
        a.vec_rr(Vec2::UComiSd, X0, X0);
        a.jcc(Cc::P, nan);
        if size(t) != Size::Q {
            let (lo, hi) = if signed { (-((1u64 << (width(t) - 1)) as f64), ((1u64 << (width(t) - 1)) - 1) as f64) } else { (0.0, ((1u64 << width(t)) - 1) as f64) };
            limit(a, lo);
            a.vec_rr(Vec2::MaxSd, X0, X1);
            limit(a, hi);
            a.vec_rr(Vec2::MinSd, X0, X1);
            a.to_int(ToInt::CvttSd2Si, Size::Q, RAX, X0);
        } else if signed {
            // Too small gives the smallest one by itself.
            a.to_int(ToInt::CvttSd2Si, Size::Q, RAX, X0);
            limit(a, 9223372036854775808.0);
            a.vec_rr(Vec2::UComiSd, X0, X1);
            a.jcc(Cc::B, end);
            a.mov_ri(RAX, i64::MAX as u64);
        } else {
            let (big, most) = (a.label(), a.label());
            limit(a, 0.0);
            a.vec_rr(Vec2::MaxSd, X0, X1);
            limit(a, 9223372036854775808.0);
            a.vec_rr(Vec2::UComiSd, X0, X1);
            a.jcc(Cc::Ae, big);
            a.to_int(ToInt::CvttSd2Si, Size::Q, RAX, X0);
            a.jmp(end);
            a.place(big);
            a.vec_rr(Vec2::SubSd, X0, X1);
            a.vec_rr(Vec2::UComiSd, X0, X1);
            a.jcc(Cc::Ae, most);
            a.to_int(ToInt::CvttSd2Si, Size::Q, RAX, X0);
            a.bit_ri(Bit::Btc, Size::Q, RAX, 63);
            a.jmp(end);
            a.place(most);
            a.mov_ri(RAX, u64::MAX);
        }
        a.jmp(end);
        a.place(nan);
        a.zero(RAX);
        a.place(end);
    }

    fn change(&mut self, b: &Body, u: &Unit, n: u32, i: &Inst) {
        let s = size(i.ty);
        self.get(b, u, i.a, R10);
        self.get(b, u, i.b, RCX);
        let (a, m) = (&mut self.asm, Mem::at(R10, 0));
        let what = Change::ALL[(i.aux >> Atomic::CHANGE) as usize];
        match what {
            Change::Xchg => {
                a.swap(Swap::Xchg, s, m, RCX);
                a.mov_rr(Size::Q, RAX, RCX);
            }
            Change::Add | Change::Sub => {
                if what == Change::Sub {
                    a.unary_r(Unary::Neg, Size::Q, RCX);
                }
                a.swap(Swap::XAdd, s, m, RCX);
                a.mov_rr(Size::Q, RAX, RCX);
            }
            _ => {
                a.extend_or_load(s, RAX, m);
                let again = a.label();
                a.place(again);
                a.mov_rr(Size::Q, RDX, RAX);
                match what {
                    Change::And | Change::Nand => {
                        a.alu_rr(Alu::And, Size::Q, RDX, RCX);
                        if what == Change::Nand {
                            a.unary_r(Unary::Not, Size::Q, RDX);
                        }
                    }
                    Change::Or => a.alu_rr(Alu::Or, Size::Q, RDX, RCX),
                    Change::Xor => a.alu_rr(Alu::Xor, Size::Q, RDX, RCX),
                    _ => {
                        a.alu_rr(Alu::Cmp, s, RDX, RCX);
                        let other = match what {
                            Change::Max => Cc::L,
                            Change::Min => Cc::G,
                            Change::UMax => Cc::B,
                            _ => Cc::A,
                        };
                        a.cmov_rr(other, Size::Q, RDX, RCX);
                    }
                }
                a.swap(Swap::CmpXchg, s, m, RDX);
                a.jcc(Cc::Ne, again);
            }
        }
        self.put(n, RAX);
    }
}

trait Loads {
    fn extend_or_load(&mut self, s: Size, to: Reg, from: Mem);
}
impl Loads for Asm {
    /// 8 to 64 bits, with zeros above.
    fn extend_or_load(&mut self, s: Size, to: Reg, from: Mem) {
        if s == Size::Q { self.load(s, to, from) } else { self.extend_rm(None, s, to, from) }
    }
}

#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
#[test]
fn frame_pointer_for_tls_resolver_call() {
    let mut c = Compiler::default();
    let mut b = Body::default();
    let arg = form::Arg { ty: Ty::Ptr, how: How::Plain, align: 0, flags: 0, size: 0 };
    b.add_sig(Conv::Rust, form::NON_LEAF_FRAME_POINTER, &[], &[arg]);
    let a = b.sym(Sym::Global(1));
    b.begin(false, false);
    let out = b.push(Inst { op: Op::ThreadAddr, ty: Ty::Ptr, aux: 0, a, b: Ref::NONE, c: 0 }, 0);
    let list = b.add_list(&[out.0]);
    b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c: list }, 0);
    b.end();
    for (model, mode, expected) in [
        (0, form::NON_LEAF_FRAME_POINTER, true),
        (form::TLS_INITIAL_EXEC, form::NON_LEAF_FRAME_POINTER, false),
        (form::TLS_INITIAL_EXEC, form::FRAME_POINTER, true),
    ] {
        b.insts[0].aux = model;
        b.sigs[0].flags = mode;
        let start = c.compile(&b, &Unit { is_local: &|_| false }).unwrap();
        let code = &c.asm.code[start as usize..];
        assert_eq!(code.starts_with(&[0x55, 0x48, 0x89, 0xe5]), expected);
        assert_eq!(code.ends_with(&[0x5d, 0xc3]), expected);
        assert_eq!(c.frame.contains(&(1, Frame::Saved(6, 16))), expected);
    }
}
