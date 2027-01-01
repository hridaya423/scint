//! Intrinsics. What is missing here has a body in core that is used instead, or sends the function to LLVM.
use form::{Atomic, Op, order};
use rustc_abi::{Align, BackendRepr, Size};
use rustc_codegen_ssa::common::IntPredicate;
use rustc_codegen_ssa::mir::IntrinsicResult;
use rustc_codegen_ssa::mir::operand::{OperandRef, OperandValue};
use rustc_codegen_ssa::mir::place::PlaceValue;
use rustc_codegen_ssa::traits::*;
use rustc_codegen_ssa::{MemFlags, RetagInfo};
use rustc_middle::ty::layout::{LayoutOf, TyAndLayout};
use rustc_middle::ty::{self, Instance};
use rustc_span::{Span, Symbol, sym};

use crate::bx::Bx;
use crate::value::{T, Val};

impl<'tcx> Bx<'_, 'tcx> {
    fn n(&self, t: T, v: u64) -> Val {
        Val::bits(t, v as u128)
    }
    /// Bit operations whose result has the operand's width.
    pub fn count(&mut self, name: Symbol, v: Val) -> Val {
        let t = v.ty;
        let promised = matches!(name, sym::ctlz_nonzero | sym::cttz_nonzero) as u16;
        let op = match name {
            sym::ctlz | sym::ctlz_nonzero => Op::Clz,
            sym::cttz | sym::cttz_nonzero => Op::Ctz,
            sym::ctpop => Op::Pop,
            _ => Op::Swap,
        };
        if op == Op::Swap && t == T::Int(8) {
            return v;
        }
        if t != T::Int(128) {
            return self.unary_bits(op, promised, v);
        }
        let (lo, hi) = self.halves(v);
        let (l, h) = (self.unary_bits(op, 0, lo), self.unary_bits(op, 0, hi));
        match op {
            Op::Swap => self.whole(h, l),
            Op::Pop => {
                let s = self.add(l, h);
                self.zext(s, t)
            }
            _ => {
                // The half that decides, and the other one if that is 0.
                let (first, a, b) = if op == Op::Clz { (hi, h, l) } else { (lo, l, h) };
                let none = self.icmp(IntPredicate::IntEQ, first, self.n(T::I64, 0));
                let b = self.add(b, self.n(T::I64, 64));
                let r = self.select(none, b, a);
                self.zext(r, t)
            }
        }
    }
    pub fn reverse(&mut self, v: Val) -> Val {
        if v.ty == T::Int(128) {
            let (lo, hi) = self.halves(v);
            let (l, h) = (self.reverse(lo), self.reverse(hi));
            return self.whole(h, l);
        }
        let mut v = self.count(sym::bswap, v);
        for (by, mask) in [(4, 0x0f0f_0f0f_0f0f_0f0f), (2, 0x3333_3333_3333_3333), (1, 0x5555_5555_5555_5555)] {
            let (by, mask) = (self.n(v.ty, by), self.n(v.ty, mask));
            let h = self.lshr(v, by);
            let h = self.and(h, mask);
            let l = self.and(v, mask);
            let l = self.shl(l, by);
            v = self.or(h, l);
        }
        v
    }
    fn rotate(&mut self, left: bool, v: Val, by: Val) -> Val {
        if v.ty == T::Int(128) {
            let by = self.intcast(by, T::Int(128), false);
            let mask = self.n(T::Int(128), 127);
            let by = self.and(by, mask);
            let back = self.sub(self.n(T::Int(128), 128), by);
            let back = self.and(back, mask);
            let (a, b) = if left { (self.shl(v, by), self.lshr(v, back)) } else { (self.lshr(v, by), self.shl(v, back)) };
            return self.or(a, b);
        }
        self.binary(if left { Op::RotL } else { Op::RotR }, v, by)
    }
    pub fn saturate(&mut self, add: bool, signed: bool, ty: ty::Ty<'tcx>, x: Val, y: Val) -> Val {
        let t = x.ty;
        let (r, over) = self.checked_binop(if add { OverflowOp::Add } else { OverflowOp::Sub }, ty, x, y);
        let limit = if !signed {
            Val::bits(t, if add { u128::MAX } else { 0 })
        } else {
            // The largest number plus the sign bit of `x`: it is the smallest if `x` is negative.
            let w = t.bits() as u64;
            let sign = self.ashr(x, self.n(t, w - 1));
            self.xor(sign, Val::bits(t, (1 << (w - 1)) - 1))
        };
        self.select(over, limit, r)
    }
    fn libm(&self, name: Symbol) -> Option<(&'static str, &'static str)> {
        Some(match name {
            sym::floorf32 | sym::floorf64 => ("floorf", "floor"),
            sym::ceilf32 | sym::ceilf64 => ("ceilf", "ceil"),
            sym::truncf32 | sym::truncf64 => ("truncf", "trunc"),
            sym::roundf32 | sym::roundf64 => ("roundf", "round"),
            sym::round_ties_even_f32 | sym::round_ties_even_f64 => ("rintf", "rint"),
            sym::powf32 | sym::powf64 => ("powf", "pow"),
            sym::powif32 | sym::powif64 => ("__powisf2", "__powidf2"),
            sym::fmaf32 | sym::fmaf64 => ("fmaf", "fma"),
            sym::sin => ("sinf", "sin"),
            sym::cos => ("cosf", "cos"),
            sym::exp => ("expf", "exp"),
            sym::exp2 => ("exp2f", "exp2"),
            sym::log => ("logf", "log"),
            sym::log2 => ("log2f", "log2"),
            sym::log10 => ("log10f", "log10"),
            _ => return None,
        })
    }
    /// A vector of at most 64 bytes, each a lane.
    fn bytes(&self, v: Val) -> bool {
        self.size(v.ty) <= 64 && self.element_type(v.ty) == T::Int(8)
    }
    /// Whether SSE2 compares these lanes at once.
    fn quick(&self, name: Symbol, l: &TyAndLayout<'tcx>) -> bool {
        let e = l.ty.simd_size_and_type(self.tcx).1;
        let small = matches!(self.backend_type(self.layout_of(e)), T::Int(8 | 16 | 32));
        small && l.size.bytes() >= 8 && (e.is_signed() || matches!(name, sym::simd_eq | sym::simd_ne))
    }
    fn as_int(&mut self, v: Val) -> Val {
        self.bitcast(v, T::Int(v.ty.bits()))
    }
}

impl<'tcx> IntrinsicCallBuilderMethods<'tcx> for Bx<'_, 'tcx> {
    fn codegen_intrinsic_call(&mut self, instance: Instance<'tcx>, args: &[OperandRef<'tcx, Val>], layout: TyAndLayout<'tcx>, place: Option<PlaceValue<Val>>, _: Span) -> IntrinsicResult<'tcx, Val> {
        let name = self.tcx.item_name(instance.def_id());
        let in_memory = |l: &TyAndLayout<'tcx>| !l.is_zst() && matches!(l.backend_repr, BackendRepr::Memory { .. });
        let scalar_lanes = |l: &TyAndLayout<'tcx>| {
            if !l.ty.is_simd() {
                return in_memory(l);
            }
            let (n, lane) = l.ty.simd_size_and_type(self.tcx);
            in_memory(l) || n == 1 || l.size.bytes() < 8 || lane == self.tcx.types.f16
        };
        if name.as_str().starts_with("simd_") && args.iter().map(|a| &a.layout).chain([&layout]).any(scalar_lanes) {
            if cfg!(feature = "native-only") && args.iter().all(|a| !in_memory(&a.layout) || a.layout.ty.is_simd())
                && let Some(v) = self.lane_by_lane(name, args, layout)
            {
                return IntrinsicResult::Operand(v);
            }
            self.refuse(format!("the intrinsic {name} on scalar lanes"));
            return IntrinsicResult::Operand(OperandValue::poison(self, layout));
        }
        let arg = |k: usize| args[k].immediate();
        let float = args.first().is_some_and(|a| matches!(a.layout.backend_repr, BackendRepr::Scalar(_)) && a.layout.ty.is_floating_point());
        let v = match name {
            #[cfg(feature = "native-only")]
            sym::va_arg => self.va_arg(arg(0), self.immediate_backend_type(layout)),
            #[cfg(feature = "native-only")]
            sym::va_copy => {
                let to = place.unwrap();
                self.memcpy(to.llval, to.align, arg(0), layout.align.abi, self.const_usize(layout.size.bytes()), MemFlags::empty(), None);
                return IntrinsicResult::WroteIntoPlace;
            }
            #[cfg(feature = "native-only")]
            sym::va_end => return IntrinsicResult::Operand(OperandValue::ZeroSized),
            #[cfg(feature = "native-only")]
            sym::fmaf16 | sym::fmaf128 | sym::fmuladdf16 | sym::fmuladdf128 => {
                let t = arg(0).ty;
                self.runtime(if t == T::F16 { "fmaf16" } else { "fmaf128" }, &[arg(0), arg(1), arg(2)], t)
            }
            #[cfg(feature = "native-only")]
            sym::floorf16 | sym::floorf128 | sym::ceilf16 | sym::ceilf128 | sym::truncf16 | sym::truncf128 |
            sym::sqrtf16 | sym::sqrtf128 | sym::roundf16 | sym::roundf128 => {
                self.runtime(name.as_str(), &[arg(0)], arg(0).ty)
            }
            #[cfg(feature = "native-only")]
            sym::round_ties_even_f16 | sym::round_ties_even_f128 => {
                let t = arg(0).ty;
                self.runtime(if t == T::F16 { "roundevenf16" } else { "roundevenf128" }, &[arg(0)], t)
            }
            _ if float && matches!(arg(0).ty, T::F32 | T::F64) && self.libm(name).is_some() => {
                let (short, long) = self.libm(name).unwrap();
                let all: Vec<Val> = args.iter().map(|a| a.immediate()).collect();
                let t = arg(0).ty;
                self.runtime(if t == T::F32 { short } else { long }, &all, t)
            }
            sym::sqrtf32 | sym::sqrtf64 => self.unary_bits(Op::Sqrt, 0, arg(0)),
            sym::fabs if matches!(arg(0).ty, T::F32 | T::F64 | T::F16 | T::F128) => {
                let t = arg(0).ty;
                let n = self.as_int(arg(0));
                let n = self.and(n, Val::bits(n.ty, (1 << (t.bits() - 1)) - 1));
                self.bitcast(n, t)
            }
            sym::copysignf32 | sym::copysignf64 | sym::copysignf16 | sym::copysignf128 => {
                let t = arg(0).ty;
                let (x, y) = (self.as_int(arg(0)), self.as_int(arg(1)));
                let sign = 1u128 << (t.bits() - 1);
                let (x, y) = (self.and(x, Val::bits(x.ty, sign - 1)), self.and(y, Val::bits(y.ty, sign)));
                let n = self.or(x, y);
                self.bitcast(n, t)
            }
            sym::ctlz | sym::ctlz_nonzero | sym::cttz | sym::cttz_nonzero | sym::ctpop => {
                let r = self.count(name, arg(0));
                let to = self.immediate_backend_type(layout);
                self.intcast(r, to, false)
            }
            sym::bswap => self.count(name, arg(0)),
            sym::bitreverse => self.reverse(arg(0)),
            sym::rotate_left | sym::rotate_right => self.rotate(name == sym::rotate_left, arg(0), arg(1)),
            sym::saturating_add | sym::saturating_sub => {
                let ty = args[0].layout.ty;
                self.saturate(name == sym::saturating_add, ty.is_signed(), ty, arg(0), arg(1))
            }
            sym::catch_unwind => self.catch(arg(0), arg(1), arg(2)),
            sym::ptr_mask => {
                let p = self.bitcast(arg(0), T::I64);
                let p = self.and(p, arg(1));
                self.bitcast(p, T::Ptr)
            }
            sym::volatile_load | sym::unaligned_volatile_load => {
                let align = if name == sym::volatile_load { layout.align.abi } else { Align::ONE };
                let p = arg(0);
                match layout.backend_repr {
                    _ if layout.is_zst() => return IntrinsicResult::Operand(OperandValue::ZeroSized),
                    BackendRepr::Scalar(s) => {
                        let t = self.backend_type(layout);
                        let v = self.volatile_load(t, p, align);
                        self.to_immediate_scalar(v, s)
                    }
                    BackendRepr::ScalarPair { a, b, b_offset } => {
                        let (t, u) = (self.scalar_pair_element_backend_type(layout, 0, false), self.scalar_pair_element_backend_type(layout, 1, false));
                        let x = self.volatile_load(t, p, align);
                        let q = self.step(p, b_offset.bytes() as i64);
                        let y = self.volatile_load(u, q, align.restrict_for_offset(b_offset));
                        return IntrinsicResult::Operand(OperandValue::Pair(self.to_immediate_scalar(x, a), self.to_immediate_scalar(y, b)));
                    }
                    _ => {
                        let Some(to) = place else {
                            self.refuse("a volatile load without a place");
                            return IntrinsicResult::Operand(OperandValue::poison(self, layout));
                        };
                        let n = self.const_usize(layout.size.bytes());
                        self.memcpy(to.llval, to.align, p, align, n, MemFlags::VOLATILE, None);
                        return IntrinsicResult::WroteIntoPlace;
                    }
                }
            }
            sym::raw_eq => {
                let l = self.layout_of(instance.args.type_at(0));
                let (n, align) = (l.size.bytes(), l.align.abi);
                match n {
                    0 => self.const_bool(true),
                    1 | 2 | 4 | 8 | 16 => {
                        let t = T::Int(n as u32 * 8);
                        let (x, y) = (self.load(t, arg(0), align), self.load(t, arg(1), align));
                        self.icmp(IntPredicate::IntEQ, x, y)
                    }
                    _ => {
                        let r = self.runtime("bcmp", &[arg(0), arg(1), self.n(T::I64, n)], T::Int(32));
                        self.icmp(IntPredicate::IntEQ, r, self.n(T::Int(32), 0))
                    }
                }
            }
            sym::simd_and | sym::simd_or | sym::simd_xor => {
                let op = if name == sym::simd_and { Op::And } else if name == sym::simd_or { Op::Or } else { Op::Xor };
                self.binary(op, arg(0), arg(1))
            }
            sym::simd_splat if !self.plain() || matches!(arg(0).ty, T::Int(_)) => {
                let to = self.backend_type(layout);
                self.splat(arg(0), to)
            }
            sym::simd_eq | sym::simd_ne | sym::simd_lt | sym::simd_le | sym::simd_gt | sym::simd_ge if !self.plain() && !crate::vectors::READY || self.quick(name, &args[0].layout) => {
                let signed = args[0].layout.ty.simd_size_and_type(self.tcx).1.is_signed();
                let p = match name {
                    sym::simd_eq => IntPredicate::IntEQ,
                    sym::simd_ne => IntPredicate::IntNE,
                    sym::simd_lt if signed => IntPredicate::IntSLT,
                    sym::simd_le if signed => IntPredicate::IntSLE,
                    sym::simd_gt if signed => IntPredicate::IntSGT,
                    sym::simd_ge if signed => IntPredicate::IntSGE,
                    _ => IntPredicate::IntULT,
                };
                let to = self.backend_type(layout);
                self.lanes(p, arg(0), arg(1), to)
            }
            sym::simd_shuffle => {
                let to = self.backend_type(layout);
                match self.shuffle(arg(0), arg(1), arg(2), to) {
                    Some(v) => v,
                    None => {
                        if !self.plain() && let Some(which) = self.numbers(arg(2)) && let Some(v) = self.shuffle_bytes(arg(0), arg(1), &which, to) {
                            return IntrinsicResult::Operand(OperandValue::Immediate(v));
                        }
                        if (self.plain() || cfg!(feature = "native-only")) && let Some(v) = self.lane_by_lane(name, args, layout) {
                            return IntrinsicResult::Operand(v);
                        }
                        self.refuse("a shuffle");
                        Val::undef(to)
                    }
                }
            }
            sym::simd_bitmask if self.bytes(arg(0)) && matches!(self.immediate_backend_type(layout), T::Int(_)) => {
                let m = self.tops(arg(0)).0;
                let to = self.immediate_backend_type(layout);
                self.intcast(m, to, false)
            }
            // The lanes are all ones or 0, as the intrinsic demands.
            sym::simd_reduce_all | sym::simd_reduce_any if self.bytes(arg(0)) => {
                let (m, n) = self.tops(arg(0));
                let (p, n) = if name == sym::simd_reduce_all { (IntPredicate::IntEQ, u64::MAX >> (64 - n)) } else { (IntPredicate::IntNE, 0) };
                self.icmp(p, m, self.n(m.ty, n))
            }
            sym::compare_bytes => self.runtime("memcmp", &[arg(0), arg(1), arg(2)], T::Int(32)),
            sym::black_box => {
                let to = place.unwrap().with_type(layout);
                args[0].val.store(self, to);
                // Memory that others can reach may change here, and so may the value itself.
                self.fence(order::SEQ_CST | Atomic::WEAK);
                if layout.size > Size::ZERO {
                    let n = self.const_usize(layout.size.bytes());
                    self.memcpy(to.val.llval, to.val.align, to.val.llval, to.val.align, n, MemFlags::VOLATILE, None);
                }
                self.fence(order::SEQ_CST | Atomic::WEAK);
                return IntrinsicResult::WroteIntoPlace;
            }
            _ => {
                if !self.plain() && name.as_str().starts_with("simd_") && let Some(v) = self.fast(name, args, layout) {
                    return IntrinsicResult::Operand(OperandValue::Immediate(v));
                }
                if (self.plain() || cfg!(feature = "native-only")) && name.as_str().starts_with("simd_") && let Some(v) = self.lane_by_lane(name, args, layout) {
                    return IntrinsicResult::Operand(v);
                }
                if self.tcx.intrinsic(instance.def_id()).is_none_or(|i| i.must_be_overridden) {
                    let of = args.first().filter(|a| a.layout.ty.is_simd()).map_or(String::new(), |a| format!(" of {:?}", a.layout.ty.simd_size_and_type(self.tcx)));
                    self.refuse(format!("the intrinsic {name}{of}"));
                    return IntrinsicResult::Operand(OperandValue::poison(self, layout));
                }
                return IntrinsicResult::Fallback(Instance::new_raw(instance.def_id(), instance.args));
            }
        };
        IntrinsicResult::Operand(OperandValue::Immediate(v))
    }
    fn codegen_llvm_intrinsic_call(&mut self, instance: Instance<'tcx>, args: &[OperandRef<'tcx, Val>], _: bool) -> Val {
        let name = self.tcx.symbol_name(instance).name;
        // A prefetch is a hint in both debug and optimized code.
        if name == "llvm.prefetch.p0" {
            return Val::undef(T::Void);
        }
        if name == "llvm.x86.sse2.pause" {
            self.emit(Op::Pause, form::Ty::None, 0, form::Ref::NONE, form::Ref::NONE, 0);
            return Val::undef(T::Void);
        }
        let ret = self.tcx.fn_sig(instance.def_id()).instantiate(self.tcx, instance.args).skip_norm_wip().skip_binder().output();
        let l = self.layout_of(ret);
        let t = self.immediate_backend_type(l);
        #[cfg(target_arch = "aarch64")]
        if let Some(instr) = name.strip_prefix("llvm.aarch64.") {
            if let Some(v) = self.arm_register_call(instr, args, t) {
                return v;
            }
            if instr == "isb" && args.len() == 1 && args[0].immediate().constant() == Some(15) {
                self.fence(order::SEQ_CST | Atomic::ISB);
                return Val::undef(T::Void);
            }
            let operation = match instr {
                "neon.umaxp.v16i8" => Some("umaxp16b"),
                "neon.tbl1.v16i8" => Some("tbl16b"),
                "neon.sqdmulh.v8i16" => Some("sqdmulh8h"),
                "neon.sqdmulh.v4i32" => Some("sqdmulh4s"),
                "neon.sqdmulh.v2i32" => Some("sqdmulh2s"),
                _ => None,
            };
            if let (Some(op), [a, b]) = (operation, args)
                && let (OperandValue::Immediate(x), OperandValue::Immediate(y)) = (a.val, b.val)
                && [t, x.ty, y.ty].iter().all(|t| t.machine() == Some(form::Ty::V128))
            {
                let (x, y) = (self.operand(x), self.operand(y));
                return Val::at(t, self.emit(Op::Vec, form::Ty::V128, form::vector::number(op), x, y, 0));
            }
        }
        // Beside these a call costs little.
        let slow = matches!(name.strip_prefix("llvm.x86."), Some("xgetbv" | "rdtsc" | "rdtscp")) || name.starts_with("llvm.x86.rdrand.") || name.starts_with("llvm.x86.rdseed.");
        let slow = slow || crate::vectors::READY && matches!(name, "llvm.x86.sse3.ldu.dq" | "llvm.x86.avx.ldu.dq.256" | "llvm.x86.avx.vzeroupper" | "llvm.x86.avx.vzeroall");
        if self.plain() || slow || crate::vectors::READY {
            if self.plain() && let Some(OperandValue::Immediate(v)) = self.by_lanes(name, args, l) {
                return v;
            }
            if args.iter().all(|a| matches!(a.val, OperandValue::Immediate(_))) {
                let values: Vec<Val> = args.iter().map(|a| a.immediate()).collect();
                let v = if self.plain() || slow { self.instruction(name, &values, t) } else { self.vector_instruction(name.strip_prefix("llvm.").unwrap_or(name), &values, t) };
                if let Some(v) = v {
                    return v;
                }
            }
        }
        self.refuse(format!("the instruction {name}"));
        Val::undef(t)
    }
    fn abort(&mut self) {
        // rustc goes on after it, although nothing is reached.
        self.emit(Op::Trap, form::Ty::None, 0, form::Ref::NONE, form::Ref::NONE, 0);
        self.block = self.new_block();
    }
    /// What std says can never happen, with its checks turned off, ends the way here. rustc goes on after it.
    fn assume(&mut self, v: Val) {
        if self.tcx.sess.opts.optimize == rustc_session::config::OptLevel::No {
            return;
        }
        match v.constant() {
            Some(0) => self.unreachable_nonterminator(),
            Some(_) => {}
            None => {
                let (yes, no) = (self.new_block(), self.new_block());
                self.cond_br(v, yes, no);
                self.block = no;
                self.unreachable();
                self.block = yes;
            }
        }
    }
    fn expect(&mut self, v: Val, _: bool) -> Val {
        v
    }
    fn type_checked_load(&mut self, _: Val, _: u64, _: &[u8]) -> Val {
        self.refuse("a checked vtable");
        Val::undef(T::Ptr)
    }
    fn va_start(&mut self, list: Val) {
        if !cfg!(feature = "native-only") {
            self.refuse("a function with variable arguments");
            return;
        }
        let start = self.emit(Op::VaList, form::Ty::Ptr, 0, form::Ref::NONE, form::Ref::NONE, 0);
        let align = Align::from_bytes(8).unwrap();
        if cfg!(target_arch = "aarch64") {
            self.store(Val::at(T::Ptr, start), list, align);
        } else {
            self.memcpy(list, align, Val::at(T::Ptr, start), align, self.const_usize(24), MemFlags::empty(), None);
        }
    }
    fn retag_mem(&mut self, _: Val, _: &RetagInfo<Val>) {}
    fn retag_reg(&mut self, p: Val, _: &RetagInfo<Val>) -> Val {
        p
    }
}
