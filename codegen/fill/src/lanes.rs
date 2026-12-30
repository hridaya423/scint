//! Vector intrinsics lane by lane: the operands go to memory, each lane is a value like any other, and the result is read back whole.
//! Used without optimization and when the standalone backend has no matching vector instruction.
use rustc_codegen_ssa::common::{IntPredicate, RealPredicate};
use rustc_codegen_ssa::mir::operand::{OperandRef, OperandValue};
use rustc_codegen_ssa::mir::place::PlaceRef;
use rustc_codegen_ssa::traits::*;
use rustc_middle::ty::layout::{LayoutOf, TyAndLayout};
use rustc_middle::ty::Ty;
use rustc_span::{Symbol, sym};

use crate::bx::Bx;
use crate::value::{T, Val};

/// A vector in memory.
#[derive(Clone, Copy)]
struct Lanes<'tcx> {
    at: Val,
    n: u64,
    ty: Ty<'tcx>,
    lane: T,
    bytes: u64,
}

impl<'tcx> Bx<'_, 'tcx> {
    fn lanes_at(&mut self, at: Val, l: TyAndLayout<'tcx>) -> Lanes<'tcx> {
        let (n, ty) = l.ty.simd_size_and_type(self.tcx);
        let one = self.layout_of(ty);
        Lanes { at, n, ty, lane: self.backend_type(one), bytes: one.size.bytes() }
    }
    fn spill(&mut self, a: &OperandRef<'tcx, Val>) -> Lanes<'tcx> {
        let at = self.alloca(a.layout.size, a.layout.align.abi);
        a.val.store(self, PlaceRef::new_sized(at, a.layout));
        self.lanes_at(at, a.layout)
    }
    fn lane(&mut self, v: &Lanes<'tcx>, k: u64) -> Val {
        let p = self.step(v.at, (k * v.bytes) as i64);
        self.load(v.lane, p, rustc_abi::Align::from_bytes(v.bytes).unwrap())
    }
    fn put_lane(&mut self, v: &Lanes<'tcx>, k: u64, x: Val) {
        let p = self.step(v.at, (k * v.bytes) as i64);
        self.store(x, p, rustc_abi::Align::from_bytes(v.bytes).unwrap());
    }
    /// All ones or 0.
    fn mask(&mut self, c: Val, t: T) -> Val {
        self.select(c, Val::bits(t, u128::MAX), Val::bits(t, 0))
    }
    fn is_set(&mut self, v: Val) -> Val {
        self.icmp(IntPredicate::IntSLT, v, Val::bits(v.ty, 0))
    }
    /// The smaller or larger one; of two floats that which is a number.
    fn choose(&mut self, larger: bool, ty: Ty<'tcx>, x: Val, y: Val) -> Val {
        if ty.is_floating_point() {
            let c = self.fcmp(if larger { RealPredicate::RealOGT } else { RealPredicate::RealOLT }, x, y);
            let r = self.select(c, x, y);
            let none = self.fcmp(RealPredicate::RealUNO, y, y);
            return self.select(none, x, r);
        }
        let p = match (larger, ty.is_signed()) {
            (true, true) => IntPredicate::IntSGT,
            (true, false) => IntPredicate::IntUGT,
            (false, true) => IntPredicate::IntSLT,
            (false, false) => IntPredicate::IntULT,
        };
        let c = self.icmp(p, x, y);
        self.select(c, x, y)
    }
    fn two(&mut self, name: Symbol, ty: Ty<'tcx>, x: Val, y: Val) -> Option<Val> {
        let (float, signed) = (ty.is_floating_point(), ty.is_signed());
        Some(match name {
            sym::simd_add if float => self.fadd(x, y),
            sym::simd_add => self.add(x, y),
            sym::simd_sub if float => self.fsub(x, y),
            sym::simd_sub => self.sub(x, y),
            sym::simd_mul if float => self.fmul(x, y),
            sym::simd_mul => self.mul(x, y),
            sym::simd_div if float => self.fdiv(x, y),
            sym::simd_div if signed => self.sdiv(x, y),
            sym::simd_div => self.udiv(x, y),
            sym::simd_rem if float => self.frem(x, y),
            sym::simd_rem if signed => self.srem(x, y),
            sym::simd_rem => self.urem(x, y),
            sym::simd_and if !float => self.and(x, y),
            sym::simd_or if !float => self.or(x, y),
            sym::simd_xor if !float => self.xor(x, y),
            sym::simd_shl => self.shl(x, y),
            sym::simd_shr if signed => self.ashr(x, y),
            sym::simd_shr => self.lshr(x, y),
            sym::simd_saturating_add | sym::simd_saturating_sub => self.saturate(name == sym::simd_saturating_add, signed, ty, x, y),
            sym::simd_minimum_number_nsz => self.choose(false, ty, x, y),
            sym::simd_maximum_number_nsz => self.choose(true, ty, x, y),
            _ => return None,
        })
    }
    fn holds(&mut self, name: Symbol, ty: Ty<'tcx>, x: Val, y: Val) -> Option<Val> {
        use IntPredicate::*;
        use RealPredicate::*;
        let (f, s, u) = match name {
            sym::simd_eq => (RealOEQ, IntEQ, IntEQ),
            sym::simd_ne => (RealUNE, IntNE, IntNE),
            sym::simd_lt => (RealOLT, IntSLT, IntULT),
            sym::simd_le => (RealOLE, IntSLE, IntULE),
            sym::simd_gt => (RealOGT, IntSGT, IntUGT),
            sym::simd_ge => (RealOGE, IntSGE, IntUGE),
            _ => return None,
        };
        Some(if ty.is_floating_point() { self.fcmp(f, x, y) } else { self.icmp(if ty.is_signed() { s } else { u }, x, y) })
    }
    fn one(&mut self, name: Symbol, ty: Ty<'tcx>, x: Val) -> Option<Val> {
        if ty.is_floating_point() {
            if x.ty == T::F16 && !matches!(name, sym::simd_neg | sym::simd_fabs) {
                let wide = self.fpext(x, T::F32);
                let result = self.one(name, self.tcx.types.f32, wide)?;
                return Some(self.fptrunc(result, T::F16));
            }
            let f = |short, long| if x.ty == T::F32 { short } else { long };
            let call = match name {
                sym::simd_neg => return Some(self.fneg(x)),
                sym::simd_fsqrt => return Some(self.unary_bits(form::Op::Sqrt, 0, x)),
                sym::simd_fabs => {
                    let n = self.bitcast(x, T::Int(x.ty.bits()));
                    let n = self.and(n, Val::bits(n.ty, (1 << (x.ty.bits() - 1)) - 1));
                    return Some(self.bitcast(n, x.ty));
                }
                sym::simd_floor => f("floorf", "floor"),
                sym::simd_ceil => f("ceilf", "ceil"),
                sym::simd_trunc => f("truncf", "trunc"),
                sym::simd_round => f("roundf", "round"),
                sym::simd_round_ties_even => f("rintf", "rint"),
                sym::simd_fsin => f("sinf", "sin"),
                sym::simd_fcos => f("cosf", "cos"),
                sym::simd_fexp => f("expf", "exp"),
                sym::simd_fexp2 => f("exp2f", "exp2"),
                sym::simd_flog => f("logf", "log"),
                sym::simd_flog2 => f("log2f", "log2"),
                sym::simd_flog10 => f("log10f", "log10"),
                _ => return None,
            };
            return matches!(x.ty, T::F32 | T::F64).then(|| self.runtime(call, &[x], x.ty));
        }
        Some(match name {
            sym::simd_neg => self.neg(x),
            sym::simd_ctpop => self.count(sym::ctpop, x),
            sym::simd_ctlz => self.count(sym::ctlz, x),
            sym::simd_cttz => self.count(sym::cttz, x),
            sym::simd_bswap => self.count(sym::bswap, x),
            sym::simd_bitreverse => self.reverse(x),
            _ => return None,
        })
    }
    fn converted(&mut self, x: Val, from: Ty<'tcx>, to: Ty<'tcx>, t: T) -> Option<Val> {
        let numbers = |t: Ty<'tcx>| t.is_integral() || t.is_floating_point();
        if !numbers(from) || !numbers(to) {
            return None;
        }
        Some(match (from.is_floating_point(), to.is_floating_point()) {
            (false, false) => self.intcast(x, t, from.is_signed()),
            (false, true) if from.is_signed() => self.sitofp(x, t),
            (false, true) => self.uitofp(x, t),
            (true, false) if to.is_signed() => self.fptosi_sat(x, t),
            (true, false) => self.fptoui_sat(x, t),
            _ if t.bits() > x.ty.bits() => self.fpext(x, t),
            _ => self.fptrunc(x, t),
        })
    }

    fn masked_memory(&mut self, name: Symbol, args: &[OperandRef<'tcx, Val>]) -> OperandValue<Val> {
        let indirect = matches!(name, sym::simd_gather | sym::simd_scatter);
        let write = matches!(name, sym::simd_masked_store | sym::simd_scatter);
        let (data, mask) = if indirect { (&args[0], &args[2]) } else { (&args[2], &args[0]) };
        let lanes = self.spill(data);
        let mask = self.spill(mask);
        let ptrs = indirect.then(|| self.spill(&args[1]));
        // Disabled lanes may point outside an allocation. Scatter writes must stay in lane order.
        for k in 0..lanes.n {
            let (access, next) = (self.new_block(), self.new_block());
            let enabled = self.lane(&mask, k);
            let enabled = self.is_set(enabled);
            self.cond_br(enabled, access, next);
            self.block = access;
            let p = match ptrs {
                Some(v) => self.lane(&v, k),
                None => self.step(args[1].immediate(), (k * lanes.bytes) as i64),
            };
            if write {
                let x = self.lane(&lanes, k);
                self.store(x, p, rustc_abi::Align::ONE);
            } else {
                let x = self.load(lanes.lane, p, rustc_abi::Align::ONE);
                self.put_lane(&lanes, k, x);
            }
            self.br(next);
            self.block = next;
        }
        if write { OperandValue::ZeroSized } else { self.load_operand(PlaceRef::new_sized(lanes.at, data.layout)).val }
    }
    /// The intrinsic, or nothing if it is not one of these. Then nothing was made that matters.
    pub fn lane_by_lane(&mut self, name: Symbol, args: &[OperandRef<'tcx, Val>], layout: TyAndLayout<'tcx>) -> Option<OperandValue<Val>> {
        let simple = |b: &Self, l: TyAndLayout<'tcx>| {
            let e = l.ty.simd_size_and_type(b.tcx).1;
            let t = b.backend_type(b.layout_of(e));
            matches!(t, T::Int(8 | 16 | 32 | 64) | T::F16 | T::F32 | T::F64 | T::Ptr)
        };
        let vectors: Vec<bool> = args.iter().map(|a| a.layout.ty.is_simd()).collect();
        if args.iter().zip(&vectors).any(|(a, v)| *v && !simple(self, a.layout)) || layout.ty.is_simd() && !simple(self, layout) {
            return None;
        }
        if matches!(name, sym::simd_masked_load | sym::simd_masked_store | sym::simd_gather | sym::simd_scatter) {
            return Some(self.masked_memory(name, args));
        }
        // One value from a vector.
        if !layout.ty.is_simd() {
            if !*vectors.first()? {
                return None;
            }
            let v = self.spill(&args[0]);
            let r = match name {
                sym::simd_extract | sym::simd_extract_dyn => {
                    let k = self.intcast(args[1].immediate(), T::I64, false);
                    let by = self.mul(k, Val::bits(T::I64, v.bytes as u128));
                    let p = self.ptradd(v.at, by);
                    self.load(v.lane, p, rustc_abi::Align::from_bytes(v.bytes).unwrap())
                }
                sym::simd_bitmask if matches!(self.immediate_backend_type(layout), T::Int(w) if w as u64 >= v.n && w <= 64) => {
                    let mut sum = Val::bits(T::I64, 0);
                    for k in 0..v.n {
                        let x = self.lane(&v, k);
                        let c = self.is_set(x);
                        let c = self.zext(c, T::I64);
                        let c = self.shl(c, Val::bits(T::I64, k as u128));
                        sum = self.or(sum, c);
                    }
                    let to = self.immediate_backend_type(layout);
                    self.intcast(sum, to, false)
                }
                sym::simd_reduce_all | sym::simd_reduce_any => {
                    let mut all = self.lane(&v, 0);
                    for k in 1..v.n {
                        let x = self.lane(&v, k);
                        all = if name == sym::simd_reduce_all { self.and(all, x) } else { self.or(all, x) };
                    }
                    self.is_set(all)
                }
                _ => {
                    let (op, start) = match name {
                        sym::simd_reduce_add_ordered => (sym::simd_add, Some(args[1].immediate())),
                        sym::simd_reduce_mul_ordered => (sym::simd_mul, Some(args[1].immediate())),
                        sym::simd_reduce_add_unordered => (sym::simd_add, None),
                        sym::simd_reduce_mul_unordered => (sym::simd_mul, None),
                        sym::simd_reduce_and => (sym::simd_and, None),
                        sym::simd_reduce_or => (sym::simd_or, None),
                        sym::simd_reduce_xor => (sym::simd_xor, None),
                        sym::simd_reduce_min => (sym::simd_minimum_number_nsz, None),
                        sym::simd_reduce_max => (sym::simd_maximum_number_nsz, None),
                        _ => return None,
                    };
                    let (mut sum, first) = match start {
                        Some(s) => (s, 0),
                        None => (self.lane(&v, 0), 1),
                    };
                    for k in first..v.n {
                        let x = self.lane(&v, k);
                        sum = self.two(op, v.ty, sum, x)?;
                    }
                    sum
                }
            };
            return Some(OperandValue::Immediate(r));
        }
        let at = self.alloca(layout.size, layout.align.abi);
        let to = self.lanes_at(at, layout);
        let is = |k: usize| vectors.get(k) == Some(&true);
        match name {
            sym::simd_splat => {
                let v = args[0].immediate();
                (0..to.n).for_each(|k| self.put_lane(&to, k, v));
            }
            sym::simd_insert | sym::simd_insert_dyn => {
                args[0].val.store(self, PlaceRef::new_sized(at, layout));
                let k = self.intcast(args[1].immediate(), T::I64, false);
                let by = self.mul(k, Val::bits(T::I64, to.bytes as u128));
                let p = self.ptradd(at, by);
                self.store(args[2].immediate(), p, rustc_abi::Align::from_bytes(to.bytes).unwrap());
            }
            sym::simd_shuffle if is(0) && is(1) => {
                let OperandValue::Immediate(indices) = args[2].val else { return None };
                let which = self.numbers(indices)?;
                let (x, y) = (self.spill(&args[0]), self.spill(&args[1]));
                if which.len() as u64 != to.n || which.iter().any(|&w| w as u64 >= x.n + y.n) {
                    return None;
                }
                for (k, w) in which.into_iter().enumerate() {
                    let w = w as u64;
                    let v = if w < x.n { self.lane(&x, w) } else { self.lane(&y, w - x.n) };
                    self.put_lane(&to, k as u64, v);
                }
            }
            sym::simd_select if is(0) => {
                let (m, x, y) = (self.spill(&args[0]), self.spill(&args[1]), self.spill(&args[2]));
                for k in 0..to.n {
                    let c = self.lane(&m, k);
                    let c = self.is_set(c);
                    let (a, b) = (self.lane(&x, k), self.lane(&y, k));
                    let r = self.select(c, a, b);
                    self.put_lane(&to, k, r);
                }
            }
            sym::simd_select_bitmask if to.n <= 64 && matches!(args[0].layout.backend_repr, rustc_abi::BackendRepr::Scalar(_)) => {
                let m = self.intcast(args[0].immediate(), T::I64, false);
                let (x, y) = (self.spill(&args[1]), self.spill(&args[2]));
                for k in 0..to.n {
                    let c = self.lshr(m, Val::bits(T::I64, k as u128));
                    let c = self.trunc(c, T::BOOL);
                    let (a, b) = (self.lane(&x, k), self.lane(&y, k));
                    let r = self.select(c, a, b);
                    self.put_lane(&to, k, r);
                }
            }
            sym::simd_cast_ptr | sym::simd_expose_provenance | sym::simd_with_exposed_provenance => {
                let x = self.spill(&args[0]);
                for k in 0..to.n {
                    let v = self.lane(&x, k);
                    let v = self.bitcast(v, to.lane);
                    self.put_lane(&to, k, v);
                }
            }
            sym::simd_arith_offset => {
                let (x, offsets) = (self.spill(&args[0]), self.spill(&args[1]));
                let rustc_middle::ty::RawPtr(pointee, _) = *x.ty.kind() else { return None };
                let size = self.layout_of(pointee).size.bytes();
                for k in 0..to.n {
                    let p = self.lane(&x, k);
                    let count = self.lane(&offsets, k);
                    let by = self.mul(count, Val::bits(T::I64, size as u128));
                    let v = self.ptradd(p, by);
                    self.put_lane(&to, k, v);
                }
            }
            sym::simd_cast | sym::simd_as => {
                let x = self.spill(&args[0]);
                for k in 0..to.n {
                    let v = self.lane(&x, k);
                    let v = self.converted(v, x.ty, to.ty, to.lane)?;
                    self.put_lane(&to, k, v);
                }
            }
            sym::simd_fma | sym::simd_relaxed_fma if matches!(to.lane, T::F16 | T::F32 | T::F64) => {
                let all = [self.spill(&args[0]), self.spill(&args[1]), self.spill(&args[2])];
                let function = match to.lane { T::F16 => "fmaf16", T::F32 => "fmaf", _ => "fma" };
                for k in 0..to.n {
                    let v = all.map(|x| self.lane(&x, k));
                    let r = self.runtime(function, &v, to.lane);
                    self.put_lane(&to, k, r);
                }
            }
            _ if args.len() == 1 && is(0) => {
                let x = self.spill(&args[0]);
                for k in 0..to.n {
                    let v = self.lane(&x, k);
                    let v = self.one(name, x.ty, v)?;
                    self.put_lane(&to, k, v);
                }
            }
            _ if args.len() == 2 && is(0) && is(1) => {
                let (x, y) = (self.spill(&args[0]), self.spill(&args[1]));
                for k in 0..to.n {
                    let (a, b) = (self.lane(&x, k), self.lane(&y, k));
                    let v = match self.holds(name, x.ty, a, b) {
                        Some(c) => self.mask(c, to.lane),
                        None => self.two(name, x.ty, a, b)?,
                    };
                    self.put_lane(&to, k, v);
                }
            }
            _ => return None,
        }
        Some(self.load_operand(PlaceRef::new_sized(at, layout)).val)
    }

    /// `llvm.x86.*` whose work depends on the lanes.
    pub fn by_lanes(&mut self, name: &str, args: &[OperandRef<'tcx, Val>], layout: TyAndLayout<'tcx>) -> Option<OperandValue<Val>> {
        let shift = match name.strip_prefix("llvm.x86.avx2.")? {
            "permd" | "permps" => None,
            "psrlv.d" | "psrlv.d.256" | "psrlv.q" | "psrlv.q.256" | "psrav.d" | "psrav.d.256" => Some(false),
            "psllv.d" | "psllv.d.256" | "psllv.q" | "psllv.q.256" => Some(true),
            _ => return None,
        };
        let (x, y) = (self.spill(&args[0]), self.spill(&args[1]));
        let at = self.alloca(layout.size, layout.align.abi);
        let to = self.lanes_at(at, layout);
        for k in 0..to.n {
            let by = self.lane(&y, k);
            let v = match shift {
                None => {
                    let n = self.and(by, Val::bits(by.ty, 7));
                    let n = self.zext(n, T::I64);
                    let n = self.shl(n, Val::bits(T::I64, 2));
                    let p = self.ptradd(x.at, n);
                    self.load(x.lane, p, rustc_abi::Align::from_bytes(4).unwrap())
                }
                Some(_) if name.contains("psrav") => {
                    let v = self.lane(&x, k);
                    let small = self.icmp(IntPredicate::IntULT, by, Val::bits(by.ty, 31));
                    let by = self.select(small, by, Val::bits(by.ty, 31));
                    self.ashr(v, by)
                }
                Some(left) => {
                    let v = self.lane(&x, k);
                    let r = if left { self.shl(v, by) } else { self.lshr(v, by) };
                    let small = self.icmp(IntPredicate::IntULT, by, Val::bits(by.ty, by.ty.bits() as u128));
                    self.select(small, r, Val::bits(v.ty, 0))
                }
            };
            self.put_lane(&to, k, v);
        }
        Some(self.load_operand(PlaceRef::new_sized(at, layout)).val)
    }
}
