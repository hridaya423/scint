//! rustc's builder: MIR statements become instructions of the form.
use std::borrow::Cow;
use std::ops::{Deref, Range};

use form::{CLEANUP, HANDLER, Atomic, Change, Cond, Const, Fact, Inst, Kind as Operand, Mem, NO_UNWIND, NOT_NULL, Op, RANGE, Ref, Slot, Ty as M};
use opt::real::{AHEAD, INSIDE};
use rustc_abi::{Align, BackendRepr, HasDataLayout, Primitive, Scalar, Size, TargetDataLayout, WrappingRange};
use rustc_ast::expand::typetree::FncTree;
use rustc_ast::{InlineAsmOptions, InlineAsmTemplatePiece};
use rustc_codegen_ssa::MemFlags;
use rustc_codegen_ssa::common::{AtomicRmwBinOp, IntPredicate, RealPredicate, SynchronizationScope};
use rustc_codegen_ssa::mir::debuginfo::VariableKind;
use rustc_codegen_ssa::mir::operand::{OperandRef, OperandValue};
use rustc_codegen_ssa::mir::place::{PlaceRef, PlaceValue};
use rustc_codegen_ssa::traits::*;
use rustc_hir::def_id::DefId;
use rustc_middle::middle::codegen_fn_attrs::{CodegenFnAttrFlags, CodegenFnAttrs};
use rustc_middle::mir::coverage::CoverageKind;
use rustc_middle::ty::layout::{FnAbiError, FnAbiOfHelpers, FnAbiRequest, HasTyCtxt, HasTypingEnv, LayoutError, LayoutOfHelpers, TyAndLayout};
use rustc_middle::ty::{self, AtomicOrdering, Instance, Ty, TyCtxt};
use rustc_span::{BytePos, Pos, SourceFile, Span, Symbol};
use rustc_target::callconv::{ArgAbi, ArgAttribute, FnAbi, PassMode};
use rustc_target::spec::{HasTargetSpec, HasX86AbiOpt, Target, X86Abi};

use crate::cx::{Cx, Fun, Kind, Place, Scope, SigId, Variable, Watched, log2};
use crate::value::{Wide, Shape, T, V, Val};

pub struct Bx<'a, 'tcx> {
    pub cx: &'a Cx<'tcx>,
    pub block: u32,
    pub place: u32,
}

impl<'a, 'tcx> Deref for Bx<'a, 'tcx> {
    type Target = Cx<'tcx>;
    fn deref(&self) -> &Cx<'tcx> {
        self.cx
    }
}

const N: Ref = Ref::NONE;

thread_local! {
    /// Positions of the session's source with 1 added, their lines and columns, each at its own place modulo the length. Code from
    /// other crates is filled again for every type, with the same positions.
    pub static LINES: std::cell::RefCell<Vec<(u32, u32, u32)>> = const { std::cell::RefCell::new(Vec::new()) };
}

impl<'a, 'tcx> Bx<'a, 'tcx> {
    pub fn emit(&mut self, op: Op, ty: M, aux: u16, a: Ref, b: Ref, c: u32) -> Ref {
        self.cx.filling.borrow_mut().draft.push(self.block, Inst { op, ty, aux, a, b, c }, self.place)
    }
    fn number(&self, v: i64) -> Ref {
        self.cx.filling.borrow_mut().draft.body.int(v)
    }
    fn symbol(&self, s: u32) -> Ref {
        self.cx.filling.borrow_mut().draft.body.sym(form::Sym::Global(s as u64))
    }
    fn list(&self, words: &[u32]) -> u32 {
        self.cx.filling.borrow_mut().draft.body.add_list(words)
    }
    fn watch(&mut self, aux: u16, a: Ref, variable: u32, at: u32, offset: i64, more: Vec<u64>, part: &Option<Range<Size>>) {
        let inlined_at = self.cx.places.borrow()[at as usize].inlined_at;
        let n = {
            let mut all = self.cx.watched.borrow_mut();
            all.push(Watched { variable, inlined_at, offset, more, part: part.as_ref().map(|p| (p.start.bytes(), p.end.bytes())) });
            all.len() as u32 - 1
        };
        self.emit(Op::Watch, M::None, aux, a, N, n);
    }
    pub fn new_block(&self) -> u32 {
        self.cx.filling.borrow_mut().draft.block(false, false)
    }
    /// The operand for a value that fits one register.
    pub fn operand(&mut self, v: Val) -> Ref {
        match v.v {
            V::Undef | V::Bits(_) if v.ty.lane().is_some() || v.ty == T::F128 => {
                let b = v.constant().unwrap_or(0);
                let (lo, hi) = (self.number(b as u64 as i64), self.number((b >> 64) as u64 as i64));
                self.emit(Op::Join, M::V128, 0, lo, hi, 0)
            }
            V::Undef => self.number(0),
            V::Bits(b) => {
                let b = b.get();
                if v.ty == T::F16 {
                    return self.number(b as u16 as i64);
                }
                let shift = 64 - v.ty.bits().clamp(1, 64);
                // Written with its sign, because small negative numbers need no table entry. A truth value stays 0 or 1.
                self.number(if v.ty == T::BOOL { b as i64 & 1 } else { ((b as u64) << shift) as i64 >> shift })
            }
            V::At(r, 0) => r,
            V::At(r, off) => {
                let zero = self.number(0);
                let r = self.emit(Op::Offset, M::Ptr, 0, r, zero, off as u32);
                self.know(Val::at(T::Ptr, r), |f| f.flags |= INSIDE);
                r
            }
            V::Sym(s, off) => {
                let mut r = self.symbol(s);
                if off != 0 {
                    let by = self.number(if off as i32 as i64 == off { 0 } else { off });
                    r = self.emit(Op::Offset, M::Ptr, 0, r, by, if off as i32 as i64 == off { off as u32 } else { 0 });
                }
                if v.ty == T::Ptr { r } else { self.emit(Op::Bits, M::I64, 0, r, N, M::Ptr as u32) }
            }
            V::Parts(..) => {
                self.refuse("several registers where one was expected");
                self.number(0)
            }
        }
    }
    /// An address as a base and a constant that fits the instruction.
    fn address(&mut self, v: Val) -> (Ref, u32) {
        match v.v {
            V::At(r, off) => (r, off as u32),
            V::Sym(s, off) if off as i32 as i64 == off => (self.symbol(s), off as u32),
            V::Bits(_) | V::Undef => {
                let n = self.operand(v.retag(T::I64));
                (self.emit(Op::Bits, M::Ptr, 0, n, N, M::I64 as u32), 0)
            }
            _ => (self.operand(v), 0),
        }
    }
    /// An address as one operand, for operations that take no constant.
    pub fn pointer(&mut self, v: Val) -> Ref {
        match self.address(v) {
            (r, 0) => r,
            (r, off) => {
                let zero = self.number(0);
                let r = self.emit(Op::Offset, M::Ptr, 0, r, zero, off);
                self.know(Val::at(T::Ptr, r), |f| f.flags |= INSIDE);
                r
            }
        }
    }
    pub fn machine(&self, t: T, what: &str) -> Option<M> {
        let m = t.machine();
        if m.is_none() {
            self.refuse(format!("{what} of {}", self.kind_name(t)));
        }
        m
    }
    pub fn kind_name(&self, t: T) -> String {
        match t {
            T::Shape(i) => match self.the_shape(i) {
                Shape::Vector(..) => "a vector".into(),
                Shape::Memory(_) => "an aggregate".into(),
                Shape::Parts(..) => "a pair".into(),
                Shape::Array(..) => "an array".into(),
            },
            T::Int(n) => format!("i{n}"),
            t => format!("{t:?}").to_lowercase(),
        }
    }
    pub fn halves(&self, v: Val) -> (Val, Val) {
        if let V::Parts(at, n) = v.v && n >= 2 {
            let p = self.cx.parts.borrow();
            return (p[at as usize], p[at as usize + 1]);
        }
        let p = self.split(v);
        (p[0], p[1])
    }
    pub fn whole(&self, lo: Val, hi: Val) -> Val {
        if let (Some(l), Some(h)) = (lo.constant(), hi.constant()) {
            return Val::bits(T::Int(128), l | h << 64);
        }
        self.join(T::Int(128), &[lo, hi])
    }

    fn unary(&mut self, op: Op, aux: u16, v: Val) -> Val {
        let Some(m) = self.machine(v.ty, op.name()) else { return Val::undef(v.ty) };
        let a = self.operand(v);
        Val::at(v.ty, self.emit(op, m, aux, a, N, 0))
    }
    pub fn unary_bits(&mut self, op: Op, aux: u16, v: Val) -> Val {
        self.unary(op, aux, v)
    }
    pub fn binary(&mut self, op: Op, x: Val, y: Val) -> Val {
        let t = x.ty;
        #[cfg(feature = "native-only")]
        if matches!(t, T::F16 | T::F128) {
            return self.soft_binary(op, x, y);
        }
        if t == T::Int(128) {
            return self.wide(op, x, y);
        }
        if let (T::Shape(_), Some(_)) = (t, self.fields(t)) {
            let v: Vec<Val> = self.split(x).into_iter().zip(self.split(y)).map(|(p, q)| self.binary(op, p, q)).collect();
            return self.join(t, &v);
        }
        if let (Some(a), Some(b)) = (x.constant(), y.constant())
            && t.is_int()
        {
            let r = match op {
                Op::Add => Some(a.wrapping_add(b)),
                Op::Sub => Some(a.wrapping_sub(b)),
                Op::Mul => Some(a.wrapping_mul(b)),
                Op::And => Some(a & b),
                Op::Or => Some(a | b),
                Op::Xor => Some(a ^ b),
                Op::Shl if b < t.bits() as u128 => Some(a << b),
                Op::LShr if b < t.bits() as u128 => Some(a >> b),
                _ => None,
            };
            if let Some(r) = r {
                return Val::bits(t, r);
            }
        }
        if y.constant() == Some(0) && matches!(op, Op::Add | Op::Sub | Op::Or | Op::Xor | Op::Shl | Op::LShr | Op::AShr) {
            return x;
        }
        if t.is_int() && !matches!(t.bits(), 8 | 16 | 32 | 64) && !(t == T::BOOL && matches!(op, Op::And | Op::Or | Op::Xor)) {
            self.refuse(format!("{} of {}", op.name(), self.kind_name(t)));
            return Val::undef(t);
        }
        let Some(m) = self.machine(t, op.name()) else { return Val::undef(t) };
        let (a, b) = (self.operand(x), self.operand(y));
        Val::at(t, self.emit(op, m, 0, a, b, 0))
    }
    /// Two results: the value, and the second one with type `u`.
    pub fn double(&mut self, op: Op, aux: u16, x: Val, y: Val, c: Option<Val>, u: T) -> (Val, Val) {
        let Some(m) = self.machine(x.ty, op.name()) else { return (Val::undef(x.ty), Val::undef(u)) };
        let (a, b) = (self.operand(x), self.operand(y));
        let c = c.map_or(0, |c| self.operand(c).0);
        let v = self.emit(op, m, aux, a, b, c);
        let s = self.emit(Op::Second, u.machine().unwrap(), 0, v, N, 0);
        (Val::at(x.ty, v), Val::at(u, s))
    }
    fn wide(&mut self, op: Op, x: Val, y: Val) -> Val {
        let t = T::Int(128);
        let ((a, b), (c, d)) = (self.halves(x), self.halves(y));
        match op {
            Op::And | Op::Or | Op::Xor => {
                let (l, h) = (self.binary(op, a, c), self.binary(op, b, d));
                self.whole(l, h)
            }
            Op::Add => self.wide_sum(Op::AddO, Op::AddC, x, y).0,
            Op::Sub => self.wide_sum(Op::SubO, Op::SubB, x, y).0,
            Op::Mul => {
                let (l, h) = self.double(Op::MulWide, 0, a, c, None, T::I64);
                let (p, q) = (self.binary(Op::Mul, a, d), self.binary(Op::Mul, b, c));
                let h = self.binary(Op::Add, h, p);
                let h = self.binary(Op::Add, h, q);
                self.whole(l, h)
            }
            Op::Shl | Op::LShr | Op::AShr => self.wide_shift(op, x, c),
            Op::UDiv => self.runtime("__udivti3", &[x, y], t),
            Op::SDiv => self.runtime("__divti3", &[x, y], t),
            Op::URem => self.runtime("__umodti3", &[x, y], t),
            Op::SRem => self.runtime("__modti3", &[x, y], t),
            _ => {
                self.refuse(format!("{} of i128", op.name()));
                Val::undef(t)
            }
        }
    }
    /// Sum or difference of 128 bits, and the unsigned carry.
    fn wide_sum(&mut self, first: Op, then: Op, x: Val, y: Val) -> (Val, Val) {
        let ((a, b), (c, d)) = (self.halves(x), self.halves(y));
        let (l, carry) = self.double(first, 0, a, c, None, T::BOOL);
        let (h, carry) = self.double(then, 0, b, d, Some(carry), T::BOOL);
        (self.whole(l, h), carry)
    }
    fn wide_shift(&mut self, op: Op, x: Val, by: Val) -> Val {
        let (lo, hi) = self.halves(x);
        let n = |v: u64| Val::bits(T::I64, v as u128);
        let small = self.binary(Op::And, by, n(63));
        let rest = self.binary(Op::Xor, small, n(63));
        let big = self.binary(Op::And, by, n(64));
        let big = self.icmp(IntPredicate::IntNE, big, n(0));
        // What crosses the middle is shifted by one more in a step of its own, so that no shift reaches 64.
        if op == Op::Shl {
            let l = self.binary(Op::Shl, lo, small);
            let up = self.binary(Op::LShr, lo, n(1));
            let up = self.binary(Op::LShr, up, rest);
            let h = self.binary(Op::Shl, hi, small);
            let h = self.binary(Op::Or, h, up);
            let (rl, rh) = (self.select(big, n(0), l), self.select(big, l, h));
            return self.whole(rl, rh);
        }
        let h = self.binary(op, hi, small);
        let down = self.binary(Op::Shl, hi, n(1));
        let down = self.binary(Op::Shl, down, rest);
        let l = self.binary(Op::LShr, lo, small);
        let l = self.binary(Op::Or, l, down);
        let fill = if op == Op::AShr { self.binary(Op::AShr, hi, n(63)) } else { n(0) };
        let (rl, rh) = (self.select(big, h, l), self.select(big, fill, h));
        self.whole(rl, rh)
    }
    fn wide_compare(&mut self, p: IntPredicate, x: Val, y: Val) -> Val {
        use IntPredicate::*;
        let n = |v: u64| Val::bits(T::I64, v as u128);
        let ((a, b), (c, d)) = (self.halves(x), self.halves(y));
        match p {
            IntEQ | IntNE => {
                let (l, h) = (self.binary(Op::Xor, a, c), self.binary(Op::Xor, b, d));
                let r = self.binary(Op::Or, l, h);
                self.icmp(p, r, n(0))
            }
            IntULT => self.wide_sum(Op::SubO, Op::SubB, x, y).1,
            IntUGT => self.wide_compare(IntULT, y, x),
            IntUGE | IntULE => {
                let r = self.wide_compare(if matches!(p, IntUGE) { IntULT } else { IntUGT }, x, y);
                self.not(r)
            }
            _ => {
                let sign = n(1 << 63);
                let (b, d) = (self.binary(Op::Xor, b, sign), self.binary(Op::Xor, d, sign));
                let (x, y) = (self.whole(a, b), self.whole(c, d));
                self.wide_compare(match p { IntSLT => IntULT, IntSGT => IntUGT, IntSLE => IntULE, _ => IntUGE }, x, y)
            }
        }
    }
    fn wide_checked(&mut self, op: OverflowOp, signed: bool, x: Val, y: Val) -> (Val, Val) {
        let (first, then) = match op {
            OverflowOp::Add => (Op::AddO, Op::AddC),
            OverflowOp::Sub => (Op::SubO, Op::SubB),
            OverflowOp::Mul => {
                let slot = self.alloca(Size::from_bytes(4), Align::from_bytes(4).unwrap());
                let name = if signed { "__rust_i128_mulo" } else { "__rust_u128_mulo" };
                let v = self.runtime(name, &[x, y, slot], T::Int(128));
                let o = self.load(T::Int(32), slot, Align::from_bytes(4).unwrap());
                let o = self.icmp(IntPredicate::IntNE, o, Val::bits(T::Int(32), 0));
                return (v, o);
            }
        };
        let (r, carry) = self.wide_sum(first, then, x, y);
        if !signed {
            return (r, carry);
        }
        // Overflow: the sign of the result fits neither side.
        let ((_, b), (_, d), (_, h)) = (self.halves(x), self.halves(y), self.halves(r));
        let p = self.binary(Op::Xor, h, b);
        let q = if first == Op::AddO { self.binary(Op::Xor, h, d) } else { self.binary(Op::Xor, b, d) };
        let o = self.binary(Op::And, p, q);
        (r, self.icmp(IntPredicate::IntSLT, o, Val::bits(T::I64, 0)))
    }

    /// Calls a function of compiler-builtins or libm.
    pub fn runtime(&mut self, name: &str, args: &[Val], ret: T) -> Val {
        #[cfg(target_os = "windows")]
        let name = if name == "bcmp" { "memcmp" } else { name };
        #[cfg(target_os = "windows")]
        if args.iter().any(|a| a.ty == T::Int(128)) || ret == T::Int(128) {
            self.refuse("a 128-bit runtime call on Windows");
            return Val::undef(ret);
        }
        let types: Vec<T> = args.iter().map(|a| a.ty).collect();
        let sig = self.plain_signature(&types, ret, NO_UNWIND);
        let f = Val::sym(self.outside(name, Kind::Function));
        self.call_with(SigId(sig), f, args)
    }
    /// The signature's number in this body.
    fn own_signature(&self, sig: SigId) -> (Ref, T) {
        let s = &self.cx.sigs.borrow()[sig.0 as usize];
        if let Some(why) = s.refused {
            self.refuse(why);
        }
        let mut f = self.cx.filling.borrow_mut();
        if let Some(&(_, r)) = f.sigs.iter().find(|x| x.0 == sig.0) {
            return (r, s.ret);
        }
        let r = f.draft.body.add_sig(s.conv, s.flags, &s.args, &s.results);
        f.sigs.push((sig.0, r));
        (r, s.ret)
    }
    fn arguments(&mut self, args: &[Val]) -> Vec<Ref> {
        let mut flat = Vec::with_capacity(args.len());
        args.iter().for_each(|&a| self.registers(a, &mut flat));
        flat.into_iter().map(|v| self.argument(v)).collect()
    }
    fn argument(&mut self, v: Val) -> Ref {
        if v.ty == T::Ptr { return self.pointer(v) }
        if self.machine(v.ty, "an argument").is_none() { return self.number(0) }
        self.operand(v)
    }
    fn callee(&mut self, f: Val) -> Ref {
        if let V::Sym(s, 0) = f.v { self.symbol(s) } else { self.pointer(f) }
    }
    /// Which of two results are truth values. LLVM says only of their lowest bit what it is: it gives a pair back without `zeroext`, which it does promise for one result and for arguments.
    fn truth(flat: &[Val]) -> [bool; 2] {
        [0, 1].map(|k| flat.len() == 2 && flat[k].ty == T::BOOL && !opt::tidy::plant(201))
    }
    pub fn call_with(&mut self, sig: SigId, f: Val, args: &[Val]) -> Val {
        let (sig, ret) = self.own_signature(sig);
        let (mut flat, mut words) = (self.cx.flat.take(), self.cx.words.take());
        flat.clear();
        words.clear();
        args.iter().for_each(|&a| self.registers(a, &mut flat));
        words.extend(flat.iter().map(|&v| self.argument(v).0));
        let f = self.callee(f);
        flat.clear();
        self.registers(Val::undef(ret), &mut flat);
        let [first, second] = [0, 1].map(|k| flat.get(k).and_then(|t| t.ty.machine()));
        let truth = Self::truth(&flat);
        let l = self.list(&words);
        self.cx.flat.replace(flat);
        self.cx.words.replace(words);
        let v = self.emit(Op::Call, first.unwrap_or(M::None), 0, f, sig, l);
        let second = second.map(|t| self.emit(Op::Second, t, 0, v, N, 0));
        let r = [first.map(|_| v), second];
        let r = [0, 1].map(|k| if truth[k] { r[k].map(|r| self.emit(Op::And, M::I8, 0, r, self.number(1), 0)) } else { r[k] });
        self.gather(ret, &mut r.into_iter().flatten())
    }

    /// Loads any type that registers can hold. `aux` without the alignment.
    fn load_as(&mut self, t: T, p: Val, align: Align, aux: u16) -> Val {
        #[cfg(feature = "native-only")]
        if t == T::F16 {
            let bits = self.load_as(T::Int(16), p, align, aux);
            return self.bitcast(bits, t);
        }
        if let Some(f) = self.fields(t) {
            let mut one = |&(o, t): &(u32, T)| {
                let q = self.step(p, o as i64);
                self.load_as(t, q, align.restrict_for_offset(Size::from_bytes(o)), aux)
            };
            if let [a, b] = &f[..] {
                let parts = [one(a), one(b)];
                return self.join(t, &parts);
            }
            let parts: Vec<Val> = f.iter().map(one).collect();
            return self.join(t, &parts);
        }
        if let T::Int(n) = t
            && !matches!(n, 1 | 8 | 16 | 32 | 64)
        {
            // A struct of 3, 5, 6 or 7 bytes: read exactly its bytes.
            let mut sum = Val::bits(t, 0);
            for (at, piece) in pieces(n.div_ceil(8)) {
                let q = self.step(p, at as i64);
                let v = self.load_as(T::Int(piece * 8), q, align.restrict_for_offset(Size::from_bytes(at)), aux);
                let wide = T::Int(if n <= 32 { 32 } else { 64 });
                let v = self.zext(v, wide);
                let v = self.binary(Op::Shl, v, Val::bits(wide, at as u128 * 8));
                sum = if at == 0 { v } else { self.binary(Op::Or, sum, v) };
            }
            return sum.retag(t);
        }
        if let T::Low(..) = t {
            let v = self.load_as(T::Int(t.bits()), p, align, aux);
            return self.bitcast(v, t);
        }
        let Some(m) = self.machine(t, "a load") else { return Val::undef(t) };
        let (a, c) = self.address(p);
        Val::at(t, self.emit(Op::Load, m, aux | log2(align) << Mem::ALIGN, a, N, c))
    }
    fn store_as(&mut self, v: Val, p: Val, align: Align, aux: u16) {
        if v.v == V::Undef {
            return;
        }
        #[cfg(feature = "native-only")]
        if v.ty == T::F16 {
            let bits = self.bitcast(v, T::Int(16));
            return self.store_as(bits, p, align, aux);
        }
        if let Some(f) = self.fields(v.ty) {
            for (k, &(o, _)) in f.iter().enumerate() {
                let x = self.part(v, &f, k);
                let q = self.step(p, o as i64);
                self.store_as(x, q, align.restrict_for_offset(Size::from_bytes(o)), aux);
            }
            return;
        }
        if let T::Int(n) = v.ty
            && !matches!(n, 1 | 8 | 16 | 32 | 64)
        {
            let wide = T::Int(if n <= 32 { 32 } else { 64 });
            for (at, piece) in pieces(n.div_ceil(8)) {
                let q = self.step(p, at as i64);
                let x = self.binary(Op::LShr, v.retag(wide), Val::bits(wide, at as u128 * 8));
                let x = self.trunc(x, T::Int(piece * 8));
                self.store_as(x, q, align.restrict_for_offset(Size::from_bytes(at)), aux);
            }
            return;
        }
        if let T::Low(..) = v.ty {
            let v = self.bitcast(v, T::Int(v.ty.bits()));
            return self.store_as(v, p, align, aux);
        }
        let Some(m) = self.machine(v.ty, "a store") else { return };
        let (a, c) = self.address(p);
        let b = self.operand(v);
        self.emit(Op::Store, m, aux | log2(align) << Mem::ALIGN, a, b, c);
    }
    /// A pointer and a constant number of bytes.
    pub fn step(&mut self, p: Val, by: i64) -> Val {
        match p.v {
            V::At(r, off) => match (off as i64 + by).try_into() {
                Ok(off) => Val { ty: T::Ptr, v: V::At(r, off) },
                Err(_) => {
                    let n = self.number(by);
                    let (a, c) = self.address(p);
                    Val::at(T::Ptr, self.emit(Op::Offset, M::Ptr, 0, a, n, c))
                }
            },
            V::Sym(s, off) => Val { ty: T::Ptr, v: V::Sym(s, off.wrapping_add(by)) },
            V::Bits(b) => Val::bits(T::Ptr, (b.get() as i64).wrapping_add(by) as u64 as u128),
            _ => p,
        }
    }
    fn path(&mut self, t: T, p: Val, by: &[Val], inside: bool) -> Val {
        let mut t = t;
        let mut p = self.step_by(p, by[0], self.size(t), inside);
        for &n in &by[1..] {
            match t {
                T::Shape(i) => match self.the_shape(i) {
                    Shape::Array(e, _) | Shape::Vector(e, _) => {
                        p = self.step_by(p, n, self.size(e), inside);
                        t = e;
                    }
                    _ => self.refuse("a step into a struct"),
                },
                _ => self.refuse("a step into a scalar"),
            }
        }
        p
    }
    /// A pointer and a number of elements of `size` bytes.
    /// `inside`: the program promises that the way does not leave the object. Constant steps in a `Val` always have that promise.
    fn step_by(&mut self, p: Val, n: Val, size: u64, inside: bool) -> Val {
        if let Some(b) = n.constant() {
            let shift = 64 - n.ty.bits().min(64);
            let n = ((b as u64) << shift) as i64 >> shift;
            let by = n.wrapping_mul(size as i64);
            if !inside && by != 0 && let V::At(..) = p.v {
                let (a, c) = self.address(p);
                let by = self.number(by);
                return Val::at(T::Ptr, self.emit(Op::Offset, M::Ptr, 0, a, by, c));
            }
            return self.step(p, by);
        }
        if size == 0 {
            return p;
        }
        let n = if n.ty == T::I64 { n } else { self.sext(n, T::I64) };
        let (n, scale) = match size {
            1 | 2 | 4 | 8 => (n, size.trailing_zeros() as u16),
            _ => (self.binary(Op::Mul, n, Val::bits(T::I64, size as u128)), 0),
        };
        let (a, c) = self.address(p);
        let b = self.operand(n);
        let v = Val::at(T::Ptr, self.emit(Op::Offset, M::Ptr, scale, a, b, c));
        if inside {
            self.know(v, |f| f.flags |= INSIDE);
        }
        v
    }
    fn convert(&mut self, op: Op, v: Val, to: T, aux: u16) -> Val {
        let (Some(from), Some(m)) = (self.machine(v.ty, op.name()), self.machine(to, op.name())) else { return Val::undef(to) };
        let a = if v.ty == T::Ptr { self.pointer(v) } else { self.operand(v) };
        Val::at(to, self.emit(op, m, aux, a, N, from as u32))
    }
    /// Every lane of `t` becomes `v`.
    pub fn splat(&mut self, v: Val, t: T) -> Val {
        if let Some(f) = self.fields(t) {
            if f.len() == 1 && f[0].1 == v.ty {
                return self.join(t, &[v]);
            }
            let one = self.splat(v, f[0].1);
            return self.join(t, &vec![one; f.len()]);
        }
        let Some(lane) = t.lane() else {
            self.refuse("a vector of an unusual size");
            return Val::undef(t);
        };
        if let Some(b) = v.constant() {
            let w = lane.bytes() * 8;
            return Val::bits(t, (0..128 / w).fold(0, |sum, k| sum | (b & (u128::MAX >> (128 - w))) << (k * w)));
        }
        let a = self.operand(v);
        Val::at(t, match lane {
            M::I8 | M::I16 | M::I32 => self.emit(Op::Splat, M::V128, 0, a, N, lane as u32),
            M::I64 => self.emit(Op::Join, M::V128, 0, a, a, 0),
            _ => {
                self.refuse(format!("a vector of {}", lane.name()));
                return Val::undef(t);
            }
        })
    }
    /// Compares lane by lane as signed numbers, or for being equal.
    pub fn lanes(&mut self, p: IntPredicate, x: Val, y: Val, to: T) -> Val {
        use IntPredicate::*;
        if let (Some(_), Some(f)) = (self.fields(x.ty), self.fields(to)) {
            let v: Vec<Val> = self.split(x).into_iter().zip(self.split(y)).zip(f.iter()).map(|((x, y), &(_, t))| self.lanes(p, x, y, t)).collect();
            return self.join(to, &v);
        }
        let lane = match x.ty.lane() {
            Some(m @ (M::I8 | M::I16 | M::I32)) if to.lane().is_some() => m,
            _ => {
                self.refuse(format!("a comparison of {}", self.kind_name(x.ty)));
                return Val::undef(to);
            }
        };
        let (c, x, y, not) = match p {
            IntEQ => (Cond::Eq, x, y, false),
            IntNE => (Cond::Eq, x, y, true),
            IntSGT => (Cond::SGt, x, y, false),
            IntSLT => (Cond::SGt, y, x, false),
            IntSLE => (Cond::SGt, x, y, true),
            IntSGE => (Cond::SGt, y, x, true),
            _ => {
                self.refuse("an unsigned comparison of a vector");
                return Val::undef(to);
            }
        };
        let (a, b) = (self.operand(x), self.operand(y));
        let v = Val::at(to, self.emit(Op::LaneCmp, M::V128, c as u16, a, b, lane as u32));
        if not { self.binary(Op::Xor, v, Val::bits(to, u128::MAX)) } else { v }
    }
    /// The top bit of every byte, and how many there are; at most 64.
    pub fn tops(&mut self, v: Val) -> (Val, u32) {
        if self.fields(v.ty).is_some() {
            let mut sum = Val::bits(T::I64, 0);
            let pieces = self.split(v);
            for (k, &p) in pieces.iter().enumerate() {
                let m = self.tops(p).0;
                let m = self.zext(m, T::I64);
                let m = self.binary(Op::Shl, m, Val::bits(T::I64, 16 * k as u128));
                sum = if k == 0 { m } else { self.binary(Op::Or, sum, m) };
            }
            return (sum, 16 * pieces.len() as u32);
        }
        let a = self.operand(v);
        let m = Val::at(T::Int(32), self.emit(Op::Tops, M::I32, 0, a, N, 0));
        if let T::Low(_, n) = v.ty { (self.binary(Op::And, m, Val::bits(T::Int(32), (1 << n) - 1)), n as u32) } else { (m, 16) }
    }
    /// Without optimization. Then vectors may be slow, and LLVM need not start for them.
    pub fn plain(&self) -> bool {
        self.tcx.sess.opts.optimize == rustc_session::config::OptLevel::No
    }
    /// A constant vector of `u32`.
    pub fn numbers(&mut self, which: Val) -> Option<Vec<u32>> {
        let mut index = vec![];
        self.registers(which, &mut index);
        index.iter().try_fold(vec![], |mut all, v| {
            let b = v.constant()?;
            all.extend((0..self.size(v.ty) / 4).map(|k| (b >> (32 * k)) as u32));
            Some(all)
        })
    }
    /// Whole registers of the inputs, or one lane everywhere. Nothing if it is neither.
    pub fn shuffle(&mut self, x: Val, y: Val, which: Val, to: T) -> Option<Val> {
        let mut from = vec![];
        self.registers(x, &mut from);
        self.registers(y, &mut from);
        let mut out = vec![];
        self.registers(Val::undef(to), &mut out);
        let (all, lane) = (self.numbers(which)?, out.first()?.ty.lane()?);
        if from.iter().any(|v| v.ty.lane() != Some(lane)) {
            return None;
        }
        let per = |v: &Val| self.size(v.ty) as u32 / lane.bytes();
        let (n, m) = (per(&from[0]), per(&out[0]));
        let mut made = vec![];
        for (o, c) in out.iter().zip(all.chunks(m as usize)) {
            let source = from.get((c[0] / n) as usize).copied();
            made.push(match source {
                Some(f) if m <= n && c[0] % n == 0 && c.iter().zip(c[0]..).all(|(&a, b)| a == b) => f.retag(o.ty),
                Some(f) if c.iter().all(|&a| a == c[0]) && lane.is_int() && c[0] % n * lane.bytes() < 8 => {
                    let a = self.operand(f);
                    let h = Val::at(T::I64, self.emit(Op::Half, M::I64, 0, a, N, 0));
                    let h = self.binary(Op::LShr, h, Val::bits(T::I64, (c[0] % n * lane.bytes() * 8) as u128));
                    let h = self.trunc(h, T::Int(lane.bytes() * 8));
                    self.splat(h, o.ty)
                }
                _ => return None,
            });
        }
        Some(if let [one] = made[..] { one.retag(to) } else { self.join(to, &made) })
    }
    fn int_to_float(&mut self, v: Val, to: T, signed: bool) -> Val {
        #[cfg(feature = "native-only")]
        if to == T::F16 {
            let n = self.int_to_float(v, T::F32, signed);
            return self.fptrunc(n, to);
        } else if to == T::F128 {
            return self.int_to_quad(v, signed);
        }
        if v.ty == T::Int(128) {
            let name = match (signed, to) {
                (true, T::F32) => "__floattisf",
                (true, _) => "__floattidf",
                (false, T::F32) => "__floatuntisf",
                (false, _) => "__floatuntidf",
            };
            return self.runtime(name, &[v], to);
        }
        let v = if v.ty == T::BOOL { v.retag(T::Int(8)) } else { v };
        self.convert(Op::IToF, v, to, signed as u16)
    }
    fn float_to_int(&mut self, v: Val, to: T, signed: bool) -> Val {
        #[cfg(feature = "native-only")]
        if v.ty == T::F16 {
            let n = self.fpext(v, T::F32);
            return self.float_to_int(n, to, signed);
        } else if v.ty == T::F128 {
            return self.quad_to_int(v, to, signed);
        }
        if to == T::Int(128) {
            let name = match (signed, v.ty) {
                (true, T::F32) => "__fixsfti",
                (true, _) => "__fixdfti",
                (false, T::F32) => "__fixunssfti",
                (false, _) => "__fixunsdfti",
            };
            return self.runtime(name, &[v], to);
        }
        self.convert(Op::FToI, v, to, signed as u16)
    }
    fn know(&self, v: Val, change: impl Fn(&mut Fact)) {
        if let V::At(r, 0) = v.v
            && let Operand::Value(n) = r.kind()
        {
            let b = &mut self.cx.filling.borrow_mut().draft.body;
            let mut f = b.fact(n);
            change(&mut f);
            b.know(n, f);
        }
    }
    /// What the signature of a known callee says about its result. As rustc's `abi.rs` tells LLVM.
    fn answers(&mut self, abi: Option<&FnAbi<'tcx, Ty<'tcx>>>, v: Val) {
        let Some(abi) = abi.filter(|_| self.tcx.sess.opts.optimize != rustc_session::config::OptLevel::No) else { return };
        let PassMode::Direct(a) = &abi.ret.mode else { return };
        if a.regular.contains(ArgAttribute::NonNull) || opt::tidy::plant(176) && v.ty == T::Ptr {
            self.nonnull_metadata(v);
        }
        if let BackendRepr::Scalar(s) = abi.ret.layout.backend_repr
            && matches!(s.primitive(), Primitive::Int(..))
            && !s.is_always_valid(self)
        {
            let r = s.valid_range(self);
            self.range_metadata(v, WrappingRange { end: r.end - opt::tidy::plant(177) as u128, ..r });
        }
    }
    fn fresh(&self, callee: Option<Instance<'tcx>>, v: Val) -> Val {
        let attrs = callee.filter(|i| self.tcx.def_kind(i.def_id()).has_codegen_attrs()).map(|i| self.tcx.codegen_instance_attrs(i.def));
        if attrs.is_some_and(|a| a.flags.intersects(CodegenFnAttrFlags::ALLOCATOR | CodegenFnAttrFlags::ALLOCATOR_ZEROED)) {
            self.know(v, |f| f.flags |= form::FRESH);
        }
        v
    }
    fn slot_mark(&mut self, op: Op, p: Val) {
        let V::At(r, 0) = p.v else { return };
        let Operand::Value(n) = r.kind() else { return };
        let i = self.cx.filling.borrow().draft.body.insts[n as usize];
        if i.op == Op::SlotAddr {
            self.emit(op, M::None, 0, N, N, i.c);
        }
    }
    fn copy(&mut self, to: Val, to_align: Align, from: Val, from_align: Align, size: Val, aux: u16) {
        if size.constant() == Some(0) {
            return;
        }
        let (a, b, c) = (self.pointer(to), self.pointer(from), self.operand(size));
        self.emit(Op::Copy, M::None, aux | log2(to_align) << Mem::ALIGN | log2(from_align) << Mem::ALIGN_FROM, a, b, c.0);
    }
    pub fn fence(&mut self, order: u16) {
        self.emit(Op::Fence, M::None, order, N, N, 0);
    }
    fn line(&self, at: BytePos) -> (u32, u32) {
        const N: usize = 1 << 13;
        let k = at.0 as usize % N;
        if let Some(&(p, l, c)) = LINES.with_borrow(|a| a.get(k).copied()).as_ref()
            && p == at.0 + 1
        {
            return (l, c);
        }
        let (l, c) = self.find_line(at);
        LINES.with_borrow_mut(|a| {
            a.resize(N, (0, 0, 0));
            a[k] = (at.0 + 1, l, c);
        });
        (l, c)
    }
    fn find_line(&self, at: BytePos) -> (u32, u32) {
        let mut last = self.cx.last_file.borrow_mut();
        if !last.as_ref().is_some_and(|f| f.start_pos <= at && at < f.end_position()) {
            *last = Some(self.tcx.sess.source_map().lookup_source_file(at));
        }
        let f = last.as_ref().unwrap();
        match f.lookup_line(f.relative_position(at)) {
            Some(l) => (l as u32 + 1, (f.relative_position(at) - f.lines()[l]).to_u32() + 1),
            None => (0, 0),
        }
    }
    fn scope(&self, s: Scope) -> u32 {
        let mut all = self.cx.scopes.borrow_mut();
        all.push(s);
        all.len() as u32 - 1
    }
    /// Calls `f(data)`; if it unwinds, calls `caught(data, exception)`. Says whether it unwound.
    pub fn catch(&mut self, f: Val, data: Val, caught: Val) -> Val {
        #[cfg(target_os = "windows")]
        {
            self.refuse("catching an exception on Windows");
            return Val::undef(T::BOOL);
        }
        if self.tcx.sess.opts.optimize != rustc_session::config::OptLevel::No || !self.tcx.sess.panic_strategy().unwinds() {
            return self.catch_here(f, data, caught);
        }
        // Stock has one function for it in each unit, which backtraces show unless it is inlined.
        let cx = self.cx;
        let sym = cx.outside("__rust_try", Kind::Function);
        let sig = cx.plain_signature(&[T::Ptr; 3], T::BOOL, 0);
        if cx.symbols.borrow()[sym as usize].linkage.is_none() {
            cx.symbols.borrow_mut()[sym as usize].linkage = Some((rustc_hir::attrs::Linkage::Internal, rustc_middle::mono::Visibility::Default));
            let (outer, parts) = (cx.filling.take(), cx.parts.take());
            cx.start(sym, sig);
            let p = cx.filling.borrow().params.clone();
            let mut bx = Bx { cx, block: 0, place: 0 };
            let r = bx.catch_here(p[0], p[1], p[2]);
            bx.ret(r);
            cx.finish();
            (*cx.filling.borrow_mut(), *cx.parts.borrow_mut()) = (outer, parts);
        }
        self.call_with(SigId(sig), Val::sym(sym), &[f, data, caught])
    }
    fn catch_here(&mut self, f: Val, data: Val, caught: Val) -> Val {
        #[cfg(target_os = "windows")]
        {
            self.refuse("catching an exception on Windows");
            return Val::undef(T::BOOL);
        }
        let one = SigId(self.plain_signature(&[T::Ptr], T::Void, 0));
        if !self.tcx.sess.panic_strategy().unwinds() {
            self.call_with(one, f, &[data]);
            return Val::bits(T::BOOL, 0);
        }
        // Both ways end in one block, whose parameter says which way it was.
        let (landing, after, fine) = (self.new_block(), self.new_block(), self.new_block());
        self.invoke_with(one, f, &[data], fine, landing);
        let end = |bx: &mut Self, v: u32| {
            let v = bx.number(v as i64);
            let l = bx.list(&[after, 1, v.0]);
            bx.emit(Op::Jump, M::None, 0, N, N, l);
        };
        self.block = fine;
        end(self, 0);
        self.block = landing;
        let e = self.landing(HANDLER).0;
        let two = SigId(self.plain_signature(&[T::Ptr, T::Ptr], T::Void, 0));
        self.call_with(two, caught, &[data, e]);
        end(self, 1);
        self.block = after;
        Val::at(T::BOOL, self.emit(Op::Param, M::I8, 0, N, N, 0))
    }
    fn invoke_with(&mut self, sig: SigId, f: Val, args: &[Val], then: u32, landing: u32) -> Val {
        if self.cx.sigs.borrow()[sig.0 as usize].flags & NO_UNWIND != 0 {
            let v = self.call_with(sig, f, args);
            self.br(then);
            return v;
        }
        #[cfg(target_os = "windows")]
        {
            // Unwinding leaves the call through the system unwinder; cleanups that do more than resume are refused once filled.
            let _ = landing;
            let v = self.call_with(sig, f, args);
            self.br(then);
            return v;
        }
        let (sig, ret) = self.own_signature(sig);
        let args = self.arguments(args);
        let f = self.callee(f);
        let mut flat = vec![];
        self.registers(Val::undef(ret), &mut flat);
        let r = self.cx.filling.borrow_mut().draft.invoke(self.block, f, sig, &args, then, landing, Self::truth(&flat), self.place);
        self.gather(ret, &mut r.into_iter().filter(|&r| r != N))
    }
}

/// Offset and size of the loads that cover `n` bytes.
fn pieces(n: u32) -> Vec<(u32, u32)> {
    let (mut at, mut out) = (0, vec![]);
    while at < n {
        let k = 1 << (n - at).ilog2();
        out.push((at, k));
        at += k;
    }
    out
}

const fn order(o: AtomicOrdering) -> u16 {
    match o {
        AtomicOrdering::Relaxed => form::order::RELAXED,
        AtomicOrdering::Release => form::order::RELEASE,
        AtomicOrdering::Acquire => form::order::ACQUIRE,
        AtomicOrdering::AcqRel => form::order::ACQ_REL,
        AtomicOrdering::SeqCst => form::order::SEQ_CST,
    }
}

const fn flags(f: MemFlags) -> u16 {
    if f.contains(MemFlags::VOLATILE) { Mem::VOLATILE } else { 0 }
}

impl<'tcx> BackendTypes for Bx<'_, 'tcx> {
    type Function = Fun;
    type BasicBlock = u32;
    type Funclet = ();
    type Value = Val;
    type Type = T;
    type FunctionSignature = SigId;
    type DIScope = u32;
    type DILocation = u32;
    type DIVariable = u32;
}
impl<'tcx> HasTyCtxt<'tcx> for Bx<'_, 'tcx> {
    fn tcx(&self) -> TyCtxt<'tcx> {
        self.cx.tcx
    }
}
impl HasDataLayout for Bx<'_, '_> {
    fn data_layout(&self) -> &TargetDataLayout {
        self.cx.data_layout()
    }
}
impl HasTargetSpec for Bx<'_, '_> {
    fn target_spec(&self) -> &Target {
        self.cx.target_spec()
    }
}
impl HasX86AbiOpt for Bx<'_, '_> {
    fn x86_abi_opt(&self) -> X86Abi {
        self.cx.x86_abi_opt()
    }
}
impl<'tcx> HasTypingEnv<'tcx> for Bx<'_, 'tcx> {
    fn typing_env(&self) -> ty::TypingEnv<'tcx> {
        self.cx.typing_env()
    }
}
impl<'tcx> LayoutOfHelpers<'tcx> for Bx<'_, 'tcx> {
    fn handle_layout_err(&self, err: LayoutError<'tcx>, span: Span, ty: Ty<'tcx>) -> ! {
        self.cx.handle_layout_err(err, span, ty)
    }
}
impl<'tcx> FnAbiOfHelpers<'tcx> for Bx<'_, 'tcx> {
    fn handle_fn_abi_err(&self, err: FnAbiError<'tcx>, span: Span, request: FnAbiRequest<'tcx>) -> ! {
        self.cx.handle_fn_abi_err(err, span, request)
    }
}

macro_rules! same_op {
    ($($name:ident = $op:ident),*) => { $(fn $name(&mut self, x: Val, y: Val) -> Val { self.binary(Op::$op, x, y) })* };
}

impl<'a, 'tcx> BuilderMethods<'a, 'tcx> for Bx<'a, 'tcx> {
    type CodegenCx = Cx<'tcx>;

    fn build(cx: &'a Cx<'tcx>, block: u32) -> Self {
        Bx { cx, block, place: 0 }
    }
    fn cx(&self) -> &Cx<'tcx> {
        self.cx
    }
    fn llbb(&self) -> u32 {
        self.block
    }
    fn set_span(&mut self, _: Span) {}
    fn append_block(cx: &'a Cx<'tcx>, f: Fun, _: &str) -> u32 {
        let new = cx.filling.borrow().sym != Some(f.sym);
        if new {
            cx.start(f.sym, f.sig);
            return 0;
        }
        cx.filling.borrow_mut().draft.block(false, false)
    }
    fn append_sibling_block(&mut self, _: &str) -> u32 {
        self.new_block()
    }
    fn switch_to_block(&mut self, b: u32) {
        self.block = b;
    }
    fn ret_void(&mut self) {
        let l = self.list(&[]);
        self.emit(Op::Return, M::None, 0, N, N, l);
    }
    fn ret(&mut self, v: Val) {
        let (mut flat, mut words) = (self.cx.flat.take(), self.cx.words.take());
        flat.clear();
        words.clear();
        self.registers(v, &mut flat);
        words.extend(flat.iter().map(|&a| self.argument(a).0));
        let l = self.list(&words);
        self.cx.flat.replace(flat);
        self.cx.words.replace(words);
        self.emit(Op::Return, M::None, 0, N, N, l);
    }
    fn br(&mut self, to: u32) {
        let l = self.list(&[to, 0]);
        self.emit(Op::Jump, M::None, 0, N, N, l);
    }
    fn cond_br(&mut self, c: Val, yes: u32, no: u32) {
        if let Some(b) = c.constant() {
            return self.br(if b != 0 { yes } else { no });
        }
        let c = self.operand(c);
        let l = self.list(&[yes, 0, no, 0]);
        self.emit(Op::Branch, M::None, 0, c, N, l);
    }
    fn switch(&mut self, v: Val, other: u32, cases: impl ExactSizeIterator<Item = (u128, u32)>) {
        if v.ty == T::Int(128) {
            for (n, to) in cases {
                let c = self.icmp(IntPredicate::IntEQ, v, Val::bits(v.ty, n));
                let next = self.new_block();
                self.cond_br(c, to, next);
                self.block = next;
            }
            return self.br(other);
        }
        let Some(m) = self.machine(v.ty, "a switch") else { return self.unreachable() };
        let a = self.operand(v);
        let mut l = vec![other, 0];
        for (n, to) in cases {
            let n = self.operand(Val::bits(v.ty, n));
            l.extend([n.0, to, 0]);
        }
        let l = self.list(&l);
        self.emit(Op::Switch, m, 0, a, N, l);
    }
    fn invoke(&mut self, sig: SigId, _: Option<&CodegenFnAttrs>, abi: Option<&FnAbi<'tcx, Ty<'tcx>>>, f: Val, slot: ReturnSlot<Val>, args: &[Val], then: u32, catch: u32, _: Option<&()>, callee: Option<Instance<'tcx>>) -> Val {
        let args = with_slot(slot, args);
        let r = self.invoke_with(sig, f, &args, then, catch);
        self.answers(abi.filter(|_| callee.is_some()), r);
        self.fresh(callee, r)
    }
    fn unreachable(&mut self) {
        self.emit(Op::Never, M::None, 0, N, N, 0);
    }
    /// Never reached, but rustc goes on: what follows lands in a block without a way in.
    fn unreachable_nonterminator(&mut self) {
        self.unreachable();
        self.block = self.new_block();
    }

    same_op!(add = Add, sub = Sub, mul = Mul, udiv = UDiv, exactudiv = UDiv, sdiv = SDiv, exactsdiv = SDiv, urem = URem, srem = SRem);
    same_op!(fadd = FAdd, fadd_fast = FAdd, fadd_algebraic = FAdd, fsub = FSub, fsub_fast = FSub, fsub_algebraic = FSub);
    same_op!(fmul = FMul, fmul_fast = FMul, fmul_algebraic = FMul, fdiv = FDiv, fdiv_fast = FDiv, fdiv_algebraic = FDiv);
    same_op!(shl = Shl, lshr = LShr, ashr = AShr, and = And, or = Or, xor = Xor);

    fn frem(&mut self, x: Val, y: Val) -> Val {
        #[cfg(feature = "native-only")]
        if x.ty == T::F16 {
            return self.runtime("fmodf16", &[x, y], T::F16);
        } else if x.ty == T::F128 {
            return self.runtime("fmodf128", &[x, y], T::F128);
        }
        self.runtime(if x.ty == T::F32 { "fmodf" } else { "fmod" }, &[x, y], x.ty)
    }
    fn frem_fast(&mut self, x: Val, y: Val) -> Val {
        self.frem(x, y)
    }
    fn frem_algebraic(&mut self, x: Val, y: Val) -> Val {
        self.frem(x, y)
    }
    fn neg(&mut self, v: Val) -> Val {
        self.binary(Op::Sub, Val::bits(v.ty, 0), v)
    }
    fn fneg(&mut self, v: Val) -> Val {
        #[cfg(feature = "native-only")]
        if matches!(v.ty, T::F16 | T::F128) {
            let bits = self.bitcast(v, T::Int(v.ty.bits()));
            let neg = self.xor(bits, Val::bits(bits.ty, 1 << (v.ty.bits() - 1)));
            return self.bitcast(neg, v.ty);
        }
        self.unary(Op::FNeg, 0, v)
    }
    fn not(&mut self, v: Val) -> Val {
        self.binary(Op::Xor, v, Val::bits(v.ty, u128::MAX))
    }
    fn checked_binop(&mut self, op: OverflowOp, ty: Ty<'tcx>, x: Val, y: Val) -> (Val, Val) {
        if x.ty == T::Int(128) {
            return self.wide_checked(op, ty.is_signed(), x, y);
        }
        let op = match op {
            OverflowOp::Add => Op::AddO,
            OverflowOp::Sub => Op::SubO,
            OverflowOp::Mul => Op::MulO,
        };
        self.double(op, ty.is_signed() as u16, x, y, None, T::BOOL)
    }
    fn from_immediate(&mut self, v: Val) -> Val {
        if v.ty == T::BOOL { v.retag(T::Int(8)) } else { v }
    }
    fn to_immediate_scalar(&mut self, v: Val, s: Scalar) -> Val {
        if s.is_bool() { v.retag(T::BOOL) } else { v }
    }

    fn alloca(&mut self, size: Size, align: Align) -> Val {
        let s = {
            let mut f = self.cx.filling.borrow_mut();
            f.draft.body.slots.push(Slot { size: Const::Bits(size.bytes()), align: Const::Bits(align.bytes()) });
            f.draft.body.slots.len() as u32 - 1
        };
        Val::at(T::Ptr, self.emit(Op::SlotAddr, M::Ptr, 0, N, N, s))
    }
    fn alloca_with_ty(&mut self, l: TyAndLayout<'tcx>) -> Val {
        self.alloca(l.size, l.align.abi)
    }
    fn load(&mut self, t: T, p: Val, align: Align) -> Val {
        self.load_as(t, p, align, 0)
    }
    fn volatile_load(&mut self, t: T, p: Val, align: Align) -> Val {
        self.load_as(t, p, align, Mem::VOLATILE)
    }
    fn atomic_load(&mut self, t: T, p: Val, o: AtomicOrdering, volatile: bool, size: Size) -> Val {
        if size.bytes() > 8 {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            if t == T::Int(128) && size.bytes() == 16 {
                return self.atomic_pair(p, crate::arm64_atomic::Pair::Load);
            }
            self.refuse("an atomic of 128 bits");
            return Val::undef(t);
        }
        self.load_as(t, p, Align::from_bytes(size.bytes()).unwrap(), order(o) | if volatile { Mem::VOLATILE } else { 0 })
    }
    fn load_operand(&mut self, place: PlaceRef<'tcx, Val>) -> OperandRef<'tcx, Val> {
        if place.layout.is_zst() {
            return OperandRef::zero_sized(place.layout);
        }
        let mut one = |s: Scalar, offset: Size| {
            let t = self.scalar_type(s);
            let p = self.step(place.val.llval, offset.bytes() as i64);
            let v = self.load(t, p, place.val.align.restrict_for_offset(offset));
            self.scalar_facts(v, s);
            self.to_immediate_scalar(v, s)
        };
        let val = match place.layout.backend_repr {
            _ if place.val.llextra.is_some() => OperandValue::Ref(place.val),
            BackendRepr::Scalar(s) => OperandValue::Immediate(one(s, Size::ZERO)),
            BackendRepr::ScalarPair { a, b, b_offset } => OperandValue::Pair(one(a, Size::ZERO), one(b, b_offset)),
            r if r.is_scalar_or_simd() => {
                let t = self.backend_type(place.layout);
                OperandValue::Immediate(self.load(t, place.val.llval, place.val.align))
            }
            _ => OperandValue::Ref(place.val),
        };
        OperandRef { val, layout: place.layout, move_annotation: None }
    }
    fn write_operand_repeatedly(&mut self, elem: OperandRef<'tcx, Val>, count: u64, dest: PlaceRef<'tcx, Val>) {
        let size = elem.layout.size.bytes();
        if count == 0 || size == 0 {
            return;
        }
        let start = self.pointer(dest.val.llval);
        let end = self.step(Val::at(T::Ptr, start), (count * size) as i64);
        let end = self.pointer(end);
        let (body, after) = (self.new_block(), self.new_block());
        let l = self.list(&[body, 1, start.0]);
        self.emit(Op::Jump, M::None, 0, N, N, l);
        self.block = body;
        let at = Val::at(T::Ptr, self.emit(Op::Param, M::Ptr, 0, N, N, 0));
        let align = dest.val.align.restrict_for_offset(elem.layout.size);
        elem.val.store(self, PlaceValue::new_sized(at, align).with_type(elem.layout));
        let next = self.step(at, size as i64);
        let next = self.pointer(next);
        let more = self.emit(Op::Cmp, M::Ptr, Cond::Ne as u16, next, end, 0);
        let l = self.list(&[body, 1, next.0, after, 0]);
        self.emit(Op::Branch, M::None, 0, more, N, l);
        self.block = after;
    }
    fn range_metadata(&mut self, v: Val, r: WrappingRange) {
        if let (Ok(lo), Ok(hi)) = (r.start.try_into(), r.end.try_into()) {
            self.know(v, |f| *f = Fact { lo, hi, flags: f.flags | RANGE, ..*f });
        }
    }
    fn nonnull_metadata(&mut self, v: Val) {
        self.know(v, |f| f.flags |= NOT_NULL);
    }
    /// Holds from here on only, but a fact belongs to the whole life of a value, so nothing is noted (review A1).
    fn assume_integer_range(&mut self, _: Val, _: T, _: WrappingRange) {}
    fn assume_nonnull(&mut self, _: Val) {}
    fn store(&mut self, v: Val, p: Val, align: Align) -> Val {
        self.store_with_flags(v, p, align, MemFlags::empty())
    }
    fn store_with_flags(&mut self, v: Val, p: Val, align: Align, f: MemFlags) -> Val {
        self.store_as(v, p, align, flags(f));
        Val::undef(T::Void)
    }
    fn atomic_store(&mut self, v: Val, p: Val, o: AtomicOrdering, volatile: bool, size: Size) {
        if size.bytes() > 8 {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            if v.ty == T::Int(128) && size.bytes() == 16 {
                let v = if v.v == V::Undef { Val::bits(v.ty, 0) } else { v };
                self.atomic_pair(p, crate::arm64_atomic::Pair::Update(Change::Xchg, v));
                return;
            }
            return self.refuse("an atomic of 128 bits");
        }
        // An undefined value is stored too: the store itself has a meaning for other threads.
        let v = if v.v == V::Undef { Val { ty: v.ty, v: V::Bits(Wide::new(0)) } } else { v };
        self.store_as(v, p, Align::from_bytes(size.bytes()).unwrap(), order(o) | if volatile { Mem::VOLATILE } else { 0 });
    }

    fn gep(&mut self, t: T, p: Val, by: &[Val]) -> Val {
        self.path(t, p, by, false)
    }
    fn inbounds_gep(&mut self, t: T, p: Val, by: &[Val]) -> Val {
        self.path(t, p, by, true)
    }
    fn inbounds_nuw_gep(&mut self, t: T, p: Val, by: &[Val]) -> Val {
        let size = self.size(t);
        let to = self.path(t, p, by, true);
        if by.len() == 1 && by[0].constant().is_none() && size > 0 {
            self.know(to, |f| f.flags |= AHEAD);
            if !matches!(size, 1 | 2 | 4 | 8) && let V::At(r, 0) = to.v {
                let index = match r.kind() {
                    Operand::Value(n) => self.cx.filling.borrow().draft.body.insts[n as usize].b,
                    _ => N,
                };
                self.know(Val::at(T::I64, index), |f| f.flags |= AHEAD);
            }
        }
        to
    }

    fn trunc(&mut self, v: Val, to: T) -> Val {
        if v.ty == to {
            return v;
        }
        if v.ty == T::Int(128) {
            let lo = self.halves(v).0;
            return self.trunc(lo, to);
        }
        if let Some(b) = v.constant() {
            return Val::bits(to, b);
        }
        if to == T::BOOL {
            return self.binary(Op::And, v, Val::bits(v.ty, 1)).narrow(self);
        }
        self.convert(Op::Trunc, v, to, 0)
    }
    fn sext(&mut self, v: Val, to: T) -> Val {
        self.intcast(v, to, true)
    }
    fn zext(&mut self, v: Val, to: T) -> Val {
        self.intcast(v, to, false)
    }
    fn fptoui_sat(&mut self, v: Val, to: T) -> Val {
        self.float_to_int(v, to, false)
    }
    fn fptosi_sat(&mut self, v: Val, to: T) -> Val {
        self.float_to_int(v, to, true)
    }
    fn fptoui(&mut self, v: Val, to: T) -> Val {
        self.float_to_int(v, to, false)
    }
    fn fptosi(&mut self, v: Val, to: T) -> Val {
        self.float_to_int(v, to, true)
    }
    fn uitofp(&mut self, v: Val, to: T) -> Val {
        self.int_to_float(v, to, false)
    }
    fn sitofp(&mut self, v: Val, to: T) -> Val {
        self.int_to_float(v, to, true)
    }
    fn fptrunc(&mut self, v: Val, to: T) -> Val {
        #[cfg(feature = "native-only")]
        if v.ty != to && (v.ty == T::F128 || to == T::F16) {
            return self.soft_cast(v, to);
        }
        if v.ty == to { v } else { self.convert(Op::FTrunc, v, to, 0) }
    }
    fn fpext(&mut self, v: Val, to: T) -> Val {
        #[cfg(feature = "native-only")]
        if v.ty != to && (v.ty == T::F16 || to == T::F128) {
            return self.soft_cast(v, to);
        }
        if v.ty == to { v } else { self.convert(Op::FExt, v, to, 0) }
    }
    fn ptrtoint(&mut self, v: Val, to: T) -> Val {
        let n = self.bitcast(v, T::I64);
        self.intcast(n, to, false)
    }
    fn inttoptr(&mut self, v: Val, to: T) -> Val {
        let n = self.intcast(v, T::I64, false);
        self.bitcast(n, to)
    }
    fn bitcast(&mut self, v: Val, to: T) -> Val {
        if v.ty == to || v.v == V::Undef || matches!(v.v, V::Bits(_)) || matches!(v.v, V::Sym(..)) && to == T::I64 {
            return v.retag(to);
        }
        if self.size(v.ty) != self.size(to) {
            self.refuse(format!("the bits of {} as {}", self.kind_name(v.ty), self.kind_name(to)));
            return Val::undef(to);
        }
        match (v.ty, to) {
            #[cfg(feature = "native-only")]
            (T::Int(16), T::F16) => {
                let b = self.zext(v, T::Int(32));
                self.convert(Op::Bits, b, T::F32, 0).retag(to)
            }
            #[cfg(feature = "native-only")]
            (T::F16, T::Int(16)) => {
                let b = self.convert(Op::Bits, v.retag(T::F32), T::Int(32), 0);
                self.trunc(b, to)
            }
            (T::Vector(_) | T::F128, T::Vector(_) | T::F128) | (T::Low(..), T::Low(..)) => v.retag(to),
            (T::Low(..), T::Int(16 | 32 | 64)) => {
                let a = self.operand(v);
                let lo = Val::at(T::I64, self.emit(Op::Half, M::I64, 0, a, N, 0));
                self.trunc(lo, to)
            }
            (T::Int(16 | 32 | 64), T::Low(..)) => {
                let v = self.zext(v, T::I64);
                let (lo, hi) = (self.operand(v), self.number(0));
                Val::at(to, self.emit(Op::Join, M::V128, 0, lo, hi, 0))
            }
            (T::Vector(_) | T::F128, T::Int(128)) => {
                let a = self.operand(v);
                let [lo, hi] = [0, 1].map(|k| Val::at(T::I64, self.emit(Op::Half, M::I64, k, a, N, 0)));
                self.whole(lo, hi)
            }
            (T::Int(128), T::Vector(_) | T::F128) => {
                let (lo, hi) = self.halves(v);
                let (lo, hi) = (self.operand(lo), self.operand(hi));
                Val::at(to, self.emit(Op::Join, M::V128, 0, lo, hi, 0))
            }
            _ if self.fields(v.ty).zip(self.fields(to)).is_some_and(|(a, b)| a.len() == b.len() && a.iter().chain(b.iter()).all(|x| matches!(x.1, T::Vector(_)))) => {
                let p: Vec<Val> = self.split(v).into_iter().zip(self.fields(to).unwrap().iter()).map(|(x, (_, t))| x.retag(*t)).collect();
                self.join(to, &p)
            }
            _ if self.plain() && [v.ty, to].iter().all(|t| t.machine().is_some() || self.fields(*t).is_some()) => {
                let at = self.alloca(Size::from_bytes(self.size(to)), Align::from_bytes(16).unwrap());
                self.store(v, at, Align::from_bytes(16).unwrap());
                self.load(to, at, Align::from_bytes(16).unwrap())
            }
            _ if v.ty.machine().is_none() || to.machine().is_none() || v.ty.lane().is_some() || to.lane().is_some() => {
                self.refuse(format!("the bits of {} as {}", self.kind_name(v.ty), self.kind_name(to)));
                Val::undef(to)
            }
            _ => self.convert(Op::Bits, v, to, 0),
        }
    }
    fn intcast(&mut self, v: Val, to: T, signed: bool) -> Val {
        let (from, wide) = (v.ty.bits(), to.bits());
        if from == wide {
            return v;
        }
        if from > wide {
            return self.trunc(v, to);
        }
        if v.v == V::Undef {
            return Val::undef(to);
        }
        if let Some(b) = v.constant() {
            let s = 128 - from;
            return Val::bits(to, if signed { ((b << s) as i128 >> s) as u128 } else { b });
        }
        if to == T::Int(128) {
            let lo = self.intcast(v, T::I64, signed);
            let hi = if signed { self.binary(Op::AShr, lo, Val::bits(T::I64, 63)) } else { Val::bits(T::I64, 0) };
            return self.whole(lo, hi);
        }
        if v.ty == T::BOOL {
            let byte = v.retag(T::Int(8));
            let n = if wide == 8 { byte } else { self.convert(Op::ZExt, byte, to, 0) };
            return if signed { self.neg(n) } else { n };
        }
        self.convert(if signed { Op::SExt } else { Op::ZExt }, v, to, 0)
    }
    fn pointercast(&mut self, v: Val, _: T) -> Val {
        v
    }

    fn icmp(&mut self, p: IntPredicate, x: Val, y: Val) -> Val {
        use IntPredicate::*;
        if x.ty == T::Int(128) {
            return self.wide_compare(p, x, y);
        }
        if let (Some(a), Some(b)) = (x.constant(), y.constant()) {
            let s = 128 - x.ty.bits();
            let (i, j) = ((a << s) as i128, (b << s) as i128);
            let r = match p {
                IntEQ => a == b,
                IntNE => a != b,
                IntUGT => a > b,
                IntUGE => a >= b,
                IntULT => a < b,
                IntULE => a <= b,
                IntSGT => i > j,
                IntSGE => i >= j,
                IntSLT => i < j,
                IntSLE => i <= j,
            };
            return Val::bits(T::BOOL, r as u128);
        }
        let c = match p {
            IntEQ => Cond::Eq,
            IntNE => Cond::Ne,
            IntUGT => Cond::UGt,
            IntUGE => Cond::UGe,
            IntULT => Cond::ULt,
            IntULE => Cond::ULe,
            IntSGT => Cond::SGt,
            IntSGE => Cond::SGe,
            IntSLT => Cond::SLt,
            IntSLE => Cond::SLe,
        };
        let Some(m) = self.machine(x.ty, "a comparison") else { return Val::undef(T::BOOL) };
        let (a, b) = (self.operand(x), self.operand(y));
        Val::at(T::BOOL, self.emit(Op::Cmp, m, c as u16, a, b, 0))
    }
    fn fcmp(&mut self, p: RealPredicate, x: Val, y: Val) -> Val {
        use RealPredicate::*;
        #[cfg(feature = "native-only")]
        if x.ty == T::F16 {
            let x = self.fpext(x, T::F32);
            let y = self.fpext(y, T::F32);
            return self.fcmp(p, x, y);
        } else if x.ty == T::F128 {
            return self.quad_compare(p, x, y);
        }
        let c = match p {
            RealPredicateFalse => return Val::bits(T::BOOL, 0),
            RealPredicateTrue => return Val::bits(T::BOOL, 1),
            RealOEQ => Cond::OEq,
            RealOGT => Cond::OGt,
            RealOGE => Cond::OGe,
            RealOLT => Cond::OLt,
            RealOLE => Cond::OLe,
            RealONE => Cond::ONe,
            RealORD => Cond::Ord,
            RealUNO => Cond::Uno,
            RealUEQ => Cond::UEq,
            RealUGT => Cond::FUGt,
            RealUGE => Cond::FUGe,
            RealULT => Cond::FULt,
            RealULE => Cond::FULe,
            RealUNE => Cond::UNe,
        };
        let Some(m) = self.machine(x.ty, "a comparison") else { return Val::undef(T::BOOL) };
        let (a, b) = (self.operand(x), self.operand(y));
        Val::at(T::BOOL, self.emit(Op::Cmp, m, c as u16, a, b, 0))
    }

    fn memcpy(&mut self, to: Val, to_align: Align, from: Val, from_align: Align, size: Val, f: MemFlags, _: Option<FncTree>) {
        self.copy(to, to_align, from, from_align, size, flags(f));
    }
    fn memmove(&mut self, to: Val, to_align: Align, from: Val, from_align: Align, size: Val, f: MemFlags) {
        self.copy(to, to_align, from, from_align, size, flags(f) | Mem::OVERLAP);
    }
    fn memset(&mut self, p: Val, byte: Val, size: Val, align: Align, f: MemFlags) {
        if size.constant() == Some(0) {
            return;
        }
        let (a, b, c) = (self.pointer(p), self.operand(byte), self.operand(size));
        self.emit(Op::Set, M::None, flags(f) | log2(align) << Mem::ALIGN, a, b, c.0);
    }
    fn vscale(&mut self, t: T) -> Val {
        self.refuse("a scalable vector");
        Val::undef(t)
    }
    fn select(&mut self, c: Val, x: Val, y: Val) -> Val {
        if let Some(b) = c.constant() {
            return if b != 0 { x } else { y };
        }
        if x == y {
            return x;
        }
        if self.fields(x.ty).is_some() {
            let v: Vec<Val> = self.split(x).into_iter().zip(self.split(y)).map(|(p, q)| self.select(c, p, q)).collect();
            return self.join(x.ty, &v);
        }
        let Some(m) = self.machine(x.ty, "select") else { return Val::undef(x.ty) };
        let (c, a, b) = (self.operand(c), self.operand(x), self.operand(y));
        Val::at(x.ty, self.emit(Op::Select, m, 0, c, a, b.0))
    }
    fn va_arg(&mut self, list: Val, t: T) -> Val {
        let (cursor, stride, limit) = match t {
            T::Int(32 | 64) | T::Ptr => (0, 8, 48),
            T::Int(128) => (0, 16, 48),
            T::F64 | T::F128 => (4, 16, 176),
            _ => {
                self.refuse("unsupported va_arg type");
                return Val::undef(t);
            }
        };
        let word = Align::from_bytes(8).unwrap();
        if cfg!(target_arch = "aarch64") {
            let mut arg = self.load(T::Ptr, list, word);
            let wide = matches!(t, T::Int(128) | T::F128);
            if wide {
                let addr = self.ptrtoint(arg, T::I64);
                let rounded = self.binary(Op::Add, addr, Val::bits(T::I64, 15));
                let aligned = self.binary(Op::And, rounded, Val::bits(T::I64, !15u64 as u128));
                arg = self.inttoptr(aligned, T::Ptr);
            }
            let next = self.step(arg, if wide { 16 } else { 8 });
            self.store(next, list, word);
            return self.load(t, arg, word);
        }
        let dword = Align::from_bytes(4).unwrap();
        let loc = self.step(list, cursor);
        let off = self.load(T::Int(32), loc, dword);
        // An i128 needs two GP registers. If only one remains, a later argument can still use it.
        let fits = self.icmp(IntPredicate::IntULE, off, Val::bits(off.ty, limit - stride));
        let source = self.alloca(Size::from_bytes(8), word);
        let (reg, stack, done) = (self.new_block(), self.new_block(), self.new_block());
        self.cond_br(fits, reg, stack);
        self.block = reg;
        let saved = self.step(list, 16);
        let base = self.load(T::Ptr, saved, word);
        let index = self.zext(off, T::I64);
        let arg = self.step_by(base, index, 1, true);
        self.store(arg, source, word);
        let next = self.binary(Op::Add, off, Val::bits(off.ty, stride));
        self.store(next, loc, dword);
        self.br(done);
        self.block = stack;
        let overflow = self.step(list, 8);
        let mut arg = self.load(T::Ptr, overflow, word);
        let wide = matches!(t, T::Int(128) | T::F128);
        if wide {
            let addr = self.ptrtoint(arg, T::I64);
            let rounded = self.binary(Op::Add, addr, Val::bits(T::I64, 15));
            let aligned = self.binary(Op::And, rounded, Val::bits(T::I64, !15u64 as u128));
            arg = self.inttoptr(aligned, T::Ptr);
        }
        self.store(arg, source, word);
        let next = self.step(arg, if wide { 16 } else { 8 });
        self.store(next, overflow, word);
        self.br(done);
        self.block = done;
        let address = self.load(T::Ptr, source, word);
        self.load(t, address, word)
    }
    fn extract_element(&mut self, v: Val, _: Val) -> Val {
        self.refuse("an element of a vector");
        Val::undef(self.element_type(v.ty))
    }
    fn vector_splat(&mut self, n: usize, v: Val) -> Val {
        let t = self.vector(v.ty, n as u64);
        self.splat(v, t)
    }
    fn extract_value(&mut self, v: Val, k: u64) -> Val {
        let k = k as usize;
        if let V::Parts(at, n) = v.v {
            if k < n as usize {
                return self.cx.parts.borrow()[at as usize + k];
            }
        } else if let Some(f) = self.fields(v.ty) && k < f.len() {
            return self.cx.part(v, &f, k);
        }
        self.refuse("a part of an aggregate");
        Val::undef(T::Void)
    }
    fn insert_value(&mut self, v: Val, x: Val, k: u64) -> Val {
        let mut p = self.split(v);
        if k as usize >= p.len() {
            self.refuse("a part of an aggregate");
            return v;
        }
        p[k as usize] = x;
        self.join(v.ty, &p)
    }

    fn set_personality_fn(&mut self, _: Fun) {}
    fn cleanup_landing_pad(&mut self, _: Fun) -> (Val, Val) {
        self.landing(CLEANUP)
    }
    fn filter_landing_pad(&mut self, _: Fun) {
        self.landing(HANDLER);
    }
    fn resume(&mut self, e: Val, _: Val) {
        #[cfg(target_os = "windows")]
        {
            let _ = e;
            self.refuse("unwinding on Windows");
            return;
        }
        let e = self.pointer(e);
        self.emit(Op::Resume, M::None, 0, e, N, 0);
    }
    fn cleanup_pad(&mut self, _: Option<Val>, _: &[Val]) {
        #[cfg(target_os = "windows")]
        return;
        #[cfg(not(target_os = "windows"))]
        self.refuse("a funclet");
    }
    fn cleanup_ret(&mut self, _: &(), _: Option<u32>) {
        #[cfg(target_os = "windows")]
        {
            self.emit(Op::Never, M::None, 0, N, N, 0);
            return;
        }
        #[cfg(not(target_os = "windows"))]
        self.refuse("a funclet");
    }
    fn catch_pad(&mut self, _: Val, _: &[Val]) {
        self.refuse("a funclet");
    }
    fn catch_switch(&mut self, _: Option<Val>, _: Option<u32>, _: &[u32]) -> Val {
        self.refuse("a funclet");
        Val::undef(T::Void)
    }
    fn get_funclet_cleanuppad(&self, _: &()) -> Val {
        Val::undef(T::Void)
    }

    fn atomic_cmpxchg(&mut self, p: Val, old: Val, new: Val, o: AtomicOrdering, failed: AtomicOrdering, weak: bool) -> (Val, Val) {
        let Some(m) = old.ty.machine() else {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            if old.ty == T::Int(128) {
                let value = self.atomic_pair(p, crate::arm64_atomic::Pair::Compare(old, new));
                return (value, self.icmp(IntPredicate::IntEQ, value, old));
            }
            self.refuse("an atomic of 128 bits");
            return (Val::undef(old.ty), Val::undef(T::BOOL));
        };
        let (a, b, c) = (self.pointer(p), self.operand(old), self.operand(new));
        let aux = order(o) | order(failed) << Atomic::FAILURE | if weak { Atomic::WEAK } else { 0 };
        let v = self.emit(Op::CmpXchg, m, aux, a, b, c.0);
        let s = self.emit(Op::Second, M::I8, 0, v, N, 0);
        (Val::at(old.ty, v), Val::at(T::BOOL, s))
    }
    fn atomic_rmw(&mut self, op: AtomicRmwBinOp, p: Val, v: Val, o: AtomicOrdering, ret_ptr: bool) -> Val {
        let how = match op {
            AtomicRmwBinOp::AtomicXchg => Change::Xchg,
            AtomicRmwBinOp::AtomicAdd => Change::Add,
            AtomicRmwBinOp::AtomicSub => Change::Sub,
            AtomicRmwBinOp::AtomicAnd => Change::And,
            AtomicRmwBinOp::AtomicNand => Change::Nand,
            AtomicRmwBinOp::AtomicOr => Change::Or,
            AtomicRmwBinOp::AtomicXor => Change::Xor,
            AtomicRmwBinOp::AtomicMax => Change::Max,
            AtomicRmwBinOp::AtomicMin => Change::Min,
            AtomicRmwBinOp::AtomicUMax => Change::UMax,
            AtomicRmwBinOp::AtomicUMin => Change::UMin,
        };
        let Some(m) = v.ty.machine() else {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            if v.ty == T::Int(128) && !ret_ptr {
                return self.atomic_pair(p, crate::arm64_atomic::Pair::Update(how, v));
            }
            self.refuse("an atomic of 128 bits");
            return Val::undef(v.ty);
        };
        let (a, b) = (self.pointer(p), self.operand(v));
        let r = Val::at(v.ty, self.emit(Op::Rmw, m, order(o) | (how as u16) << Atomic::CHANGE, a, b, 0));
        if ret_ptr { self.bitcast(r, T::Ptr) } else { r }
    }
    fn atomic_fence(&mut self, o: AtomicOrdering, scope: SynchronizationScope) {
        self.fence(order(o) | if matches!(scope, SynchronizationScope::SingleThread) { Atomic::WEAK } else { 0 });
    }
    fn set_invariant_load(&mut self, v: Val) {
        if let V::At(r, 0) = v.v
            && let Operand::Value(n) = r.kind()
        {
            let i = &mut self.cx.filling.borrow_mut().draft.body.insts[n as usize];
            if i.op == Op::Load {
                i.aux |= Mem::CONSTANT;
            }
        }
    }
    fn lifetime_start(&mut self, p: Val, _: Size) {
        self.slot_mark(Op::Live, p);
    }
    fn lifetime_end(&mut self, p: Val, _: Size) {
        self.slot_mark(Op::Dead, p);
    }
    fn call(&mut self, sig: SigId, _: Option<&CodegenFnAttrs>, abi: Option<&FnAbi<'tcx, Ty<'tcx>>>, f: Val, slot: ReturnSlot<Val>, args: &[Val], _: Option<&()>, callee: Option<Instance<'tcx>>) -> Val {
        // C's `main` calls `lang_start` by plain types. With its own signature the call can be inlined, which stock does too, so that a
        // backtrace has no line for it.
        let sig = match callee {
            Some(i) if abi.is_none() => SigId(self.cx.get_fn(i).sig),
            _ => sig,
        };
        let args = with_slot(slot, args);
        let r = self.call_with(sig, f, &args);
        self.answers(abi.filter(|_| callee.is_some()), r);
        self.fresh(callee, r)
    }
    fn tail_call(&mut self, _: SigId, _: Option<&CodegenFnAttrs>, _: &FnAbi<'tcx, Ty<'tcx>>, _: Val, _: ReturnSlot<Val>, _: &[Val], _: Option<&()>, _: Option<Instance<'tcx>>) {
        self.refuse("a tail call");
        self.unreachable();
    }
    fn apply_attrs_to_cleanup_callsite(&mut self, _: Val) {}
}

fn with_slot(slot: ReturnSlot<Val>, args: &[Val]) -> Cow<'_, [Val]> {
    match slot {
        ReturnSlot::Direct => args.into(),
        ReturnSlot::Indirect(p) => [&[p], args].concat().into(),
    }
}

impl Val {
    /// A value of any width that is known to be 0 or 1, as a truth value.
    fn narrow(self, bx: &mut Bx<'_, '_>) -> Val {
        if self.ty.bits() <= 8 { self.retag(T::BOOL) } else { bx.convert(Op::Trunc, self, T::Int(8), 0).retag(T::BOOL) }
    }
}

impl<'tcx> Bx<'_, 'tcx> {
    fn landing(&mut self, kind: u8) -> (Val, Val) {
        {
            let mut f = self.cx.filling.borrow_mut();
            let b = &mut f.draft.body.blocks[self.block as usize];
            b.landing = kind;
            b.cold = 1;
        }
        let e = self.emit(Op::Param, M::Ptr, 0, N, N, 0);
        (Val::at(T::Ptr, e), Val::undef(T::Int(32)))
    }
    fn scalar_type(&self, s: Scalar) -> T {
        self.cx.type_from_scalar(s)
    }
    fn scalar_facts(&mut self, v: Val, s: Scalar) {
        let r = s.valid_range(self);
        match s.primitive() {
            Primitive::Int(..) if !s.is_always_valid(self) => self.range_metadata(v, r),
            Primitive::Pointer(_) if r.start < r.end && !r.contains(0) => self.nonnull_metadata(v),
            _ => {}
        }
    }
    pub fn store_mode(&mut self, a: &ArgAbi<'tcx, Ty<'tcx>>, v: Val, dst: PlaceRef<'tcx, Val>) {
        match &a.mode {
            PassMode::Ignore => {}
            PassMode::Indirect { attrs, meta_attrs: None, .. } => {
                let align = attrs.pointee_align.unwrap_or(a.layout.align.abi);
                OperandValue::Ref(PlaceValue::new_sized(v, align)).store(self, dst);
            }
            PassMode::Cast { cast, .. } => {
                // The registers may hold more bytes than the value has.
                let size = cast.unaligned_size(self).bytes().min(a.layout.size.bytes());
                if size == cast.unaligned_size(self).bytes() {
                    return self.store_as(v, dst.val.llval, dst.val.align, 0);
                }
                let (n, align) = (cast.size(self), cast.align(self));
                let slot = self.alloca(n, align);
                self.lifetime_start(slot, n);
                self.store_as(v, slot, align, 0);
                self.copy(dst.val.llval, dst.val.align, slot, align, Val::bits(T::I64, size as u128), 0);
                self.lifetime_end(slot, n);
            }
            PassMode::Indirect { .. } => rustc_span::bug!("an unsized argument cannot be stored"),
            _ => OperandRef::from_immediate_or_packed_pair(self, v, a.layout).val.store(self, dst),
        }
    }
}

impl<'tcx> ArgAbiBuilderMethods<'tcx> for Bx<'_, 'tcx> {
    fn store_fn_arg(&mut self, a: &ArgAbi<'tcx, Ty<'tcx>>, idx: &mut usize, dst: PlaceRef<'tcx, Val>) {
        let mut next = || {
            *idx += 1;
            self.cx.filling.borrow().params.get(*idx - 1).copied().unwrap_or(Val::undef(T::Ptr))
        };
        match a.mode {
            PassMode::Ignore => {}
            PassMode::Pair(..) => {
                let v = OperandValue::Pair(next(), next());
                v.store(self, dst);
            }
            _ => {
                let v = next();
                self.store_mode(a, v, dst);
            }
        }
    }
    fn store_arg(&mut self, a: &ArgAbi<'tcx, Ty<'tcx>>, v: Val, dst: PlaceRef<'tcx, Val>) {
        self.store_mode(a, v, dst);
    }
}
impl AbiBuilderMethods for Bx<'_, '_> {
    fn get_param(&mut self, k: usize) -> Val {
        self.cx.filling.borrow().params.get(k).copied().unwrap_or(Val::undef(T::Ptr))
    }
}
impl StaticBuilderMethods for Bx<'_, '_> {
    fn get_static(&mut self, def: DefId) -> Val {
        let s = self.static_symbol(def);
        if self.cx.symbols.borrow()[s as usize].kind != Kind::Thread {
            return Val::sym(s);
        }
        let s = self.symbol(s);
        let mode = if self.tcx.sess.tls_model() == rustc_target::spec::TlsModel::InitialExec { form::TLS_INITIAL_EXEC } else { 0 };
        Val::at(T::Ptr, self.emit(Op::ThreadAddr, M::Ptr, mode, s, N, 0))
    }
}
impl<'tcx> CoverageInfoBuilderMethods<'tcx> for Bx<'_, 'tcx> {
    #[cfg(not(feature = "native-only"))]
    fn add_coverage(&mut self, _: Instance<'tcx>, _: &CoverageKind) {
        self.refuse("coverage");
    }
    #[cfg(feature = "native-only")]
    fn add_coverage(&mut self, instance: Instance<'tcx>, kind: &CoverageKind) {
        if let Some((symbol, index)) = crate::coverage::counter(self.cx, instance, kind) {
            let ptr = self.step(Val::sym(symbol), i64::from(index) * 8);
            self.atomic_rmw(AtomicRmwBinOp::AtomicAdd, ptr, Val::bits(T::I64, 1), AtomicOrdering::Relaxed, false);
        }
    }
}
impl<'tcx> AsmBuilderMethods<'tcx> for Bx<'_, 'tcx> {
    fn codegen_inline_asm(&mut self, template: &[InlineAsmTemplatePiece], operands: &[InlineAsmOperandRef<'tcx, Self>], options: InlineAsmOptions, _: &[Span], _: Instance<'_>, dest: Option<u32>, _: Option<(u32, Option<&()>)>) {
        if !self.assembly(template, operands, options) {
            let text: String = template.iter().map(|p| p.to_string()).collect();
            self.refuse(format!("assembly {:?}", text.chars().take(80).collect::<String>()));
        }
        // Without an explicit successor, rustc_codegen_ssa emits the terminator itself.
        match dest {
            Some(_) if options.contains(InlineAsmOptions::NORETURN) => self.unreachable(),
            Some(to) => self.br(to),
            None => {}
        }
    }
}

impl<'tcx> DebugInfoBuilderMethods<'tcx> for Bx<'_, 'tcx> {
    fn dbg_scope_fn(&mut self, instance: Instance<'tcx>, abi: &FnAbi<'tcx, Ty<'tcx>>, own: Option<Fun>) -> u32 {
        let s = self.scope(Scope::Function(self.cx.routine(instance, abi)));
        if own.is_some() {
            self.cx.filling.borrow_mut().scope = Some(s);
        }
        s
    }
    fn dbg_create_lexical_block(&mut self, _: BytePos, parent: u32) -> u32 {
        // Lexical blocks describe variable scopes. Source locations and inlined calls use their parent.
        if self.cx.full() { self.scope(Scope::Block { parent }) } else { parent }
    }
    fn dbg_location_clone_with_discriminator(&mut self, l: u32, _: u32) -> Option<u32> {
        Some(l)
    }
    fn dbg_loc(&mut self, scope: u32, inlined_at: Option<u32>, span: Span) -> u32 {
        let (at, inlined_at) = (span.lo(), inlined_at.unwrap_or(0));
        let last = self.cx.last_place.get();
        if (last.0, last.1, last.2) == (scope, inlined_at, at.0) {
            return last.3;
        }
        let (line, column) = self.line(at);
        let mut places = self.cx.places.borrow_mut();
        let mut call = inlined_at;
        if call != 0 {
            let last = self.cx.last_call.get();
            call = if last.0 == call { last.1 } else { *self.cx.calls.borrow_mut().entry(places[call as usize]).or_insert(call) };
            self.cx.last_call.set((inlined_at, call));
        }
        let n = places.len() as u32;
        places.push(Place { scope, inlined_at: call, line, column });
        self.cx.last_place.set((scope, inlined_at, at.0, n));
        n
    }
    fn extend_scope_to_file(&mut self, parent: u32, file: &SourceFile) -> u32 {
        self.scope(Scope::File { parent, file: self.file_name(file) })
    }
    fn create_dbg_var(&mut self, name: Symbol, ty: Ty<'tcx>, scope: u32, kind: VariableKind, span: Span) -> u32 {
        let argument = if let VariableKind::ArgumentVariable(n) = kind { n as u32 } else { 0 };
        let v = Variable { name, ty: self.cx.described(ty), scope, argument, line: self.line(span.lo()).0 };
        self.cx.variables.borrow_mut().insert_full(v).0 as u32
    }
    fn dbg_var_addr(&mut self, var: u32, at: u32, p: Val, offset: Size, more: &[Size], part: &Option<Range<Size>>) {
        let (mut a, off) = self.address(p);
        let (mut offset, mut more) = (off as i32 as i64 + offset.bytes() as i64, more.iter().map(|s| s.bytes()).collect::<Vec<_>>());
        let slot = {
            let f = self.cx.filling.borrow();
            matches!(a.kind(), Operand::Value(n) if f.draft.body.insts[n as usize].op == Op::SlotAddr)
        };
        if !slot && self.tcx.sess.opts.optimize == rustc_session::config::OptLevel::No {
            // An address that came as a parameter: only a slot has a place that is known everywhere.
            let align = self.tcx.data_layout.pointer_align().abi;
            let to = self.alloca(Size::from_bytes(8), align);
            self.store(Val::at(T::Ptr, a), to, align);
            a = self.address(to).0;
            more.insert(0, offset as u64);
            offset = 0;
        }
        self.watch(1, a, var, at, offset, more, part);
    }
    fn dbg_var_value(&mut self, var: u32, at: u32, v: Val, offset: Size, more: &[Size], part: &Option<Range<Size>>) {
        // Without an operand it says that the value is not known from here on.
        let known = more.is_empty() && offset == Size::ZERO && v.v != V::Undef && v.ty.machine().is_some();
        let a = if known { self.operand(v) } else { N };
        self.watch(0, a, var, at, 0, Vec::new(), part);
    }
    fn set_dbg_loc(&mut self, l: u32) {
        self.place = l;
    }
    fn clear_dbg_loc(&mut self) {
        self.place = 0;
    }
    fn insert_reference_to_gdb_debug_scripts_section_global(&mut self) {
        use rustc_hir::attrs::DebuggerVisualizerType::GdbPrettyPrinter;
        use rustc_structures::CrateType;
        let sess = self.tcx.sess;
        let leaf = self.tcx.crate_types().iter().any(|t| !matches!(t, CrateType::Rlib | CrateType::ProcMacro));
        if !leaf || sess.opts.debuginfo == rustc_session::config::DebugInfo::None || !sess.target.emit_debug_gdb_scripts {
            return;
        }
        // A file of rustc's own, then scripts as text: 1 or 4, the content, a zero.
        let mut all = b"\x01gdb_load_rust_pretty_printers.py\0".to_vec();
        let krate = self.tcx.crate_name(rustc_hir::def_id::LOCAL_CRATE);
        for (k, v) in rustc_codegen_ssa::base::collect_debugger_visualizers_transitive(self.tcx, GdbPrettyPrinter).iter().enumerate() {
            all.extend(format!("\x04pretty-printer-{krate}-{k}\n").bytes());
            all.extend_from_slice(&v.src);
            all.push(0);
        }
        *self.cx.scripts.borrow_mut() = all;
    }
    fn set_var_name(&mut self, _: Val, _: &str) {}
}
