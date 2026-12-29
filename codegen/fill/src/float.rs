//! Scalar half and quad operations for the x86-64 SysV ABI.
use crate::bx::Bx;
use crate::value::{T, Val};
use form::Op;
use rustc_codegen_ssa::common::{IntPredicate, RealPredicate};
use rustc_codegen_ssa::traits::BuilderMethods;

impl<'tcx> Bx<'_, 'tcx> {
    pub fn soft_binary(&mut self, op: Op, x: Val, y: Val) -> Val {
        let name = match op {
            Op::FAdd => "__addtf3",
            Op::FSub => "__subtf3",
            Op::FMul => "__multf3",
            Op::FDiv => "__divtf3",
            _ => {
                self.refuse(format!("{} of {}", op.name(), self.kind_name(x.ty)));
                return Val::undef(x.ty);
            }
        };
        if x.ty == T::F128 {
            return self.runtime(name, &[x, y], x.ty);
        }
        let x = self.fpext(x, T::F32);
        let y = self.fpext(y, T::F32);
        let r = self.binary(op, x, y);
        self.fptrunc(r, T::F16)
    }

    pub fn soft_cast(&mut self, v: Val, to: T) -> Val {
        let name = match (v.ty, to) {
            (T::F16, T::F32) => "__extendhfsf2",
            (T::F16, T::F64) => "__extendhfdf2",
            (T::F16, T::F128) => "__extendhftf2",
            (T::F32, T::F128) => "__extendsftf2",
            (T::F64, T::F128) => "__extenddftf2",
            (T::F32, T::F16) => "__truncsfhf2",
            (T::F64, T::F16) => "__truncdfhf2",
            (T::F128, T::F16) => "__trunctfhf2",
            (T::F128, T::F32) => "__trunctfsf2",
            (T::F128, T::F64) => "__trunctfdf2",
            _ => {
                self.refuse("an unsupported float conversion");
                return Val::undef(to);
            }
        };
        self.runtime(name, &[v], to)
    }

    pub fn int_to_quad(&mut self, v: Val, signed: bool) -> Val {
        let (name, bits) = match (signed, v.ty.bits()) {
            (true, 128) => ("__floattitf", 128),
            (true, 64) => ("__floatditf", 64),
            (true, _) => ("__floatsitf", 32),
            (false, 128) => ("__floatuntitf", 128),
            (false, 64) => ("__floatunditf", 64),
            (false, _) => ("__floatunsitf", 32),
        };
        let n = self.intcast(v, T::Int(bits), signed);
        self.runtime(name, &[n], T::F128)
    }

    pub fn quad_to_int(&mut self, v: Val, to: T, signed: bool) -> Val {
        use IntPredicate::*;
        let name = match (signed, to.bits()) {
            (true, 128) => "__fixtfti",
            (true, 64) => "__fixtfdi",
            (true, _) => "__fixtfsi",
            (false, 128) => "__fixunstfti",
            (false, 64) => "__fixunstfdi",
            (false, _) => "__fixunstfsi",
        };
        let t = T::Int(to.bits().max(32));
        let mut n = self.runtime(name, &[v], t);
        if t != to {
            let top = 1u128 << (to.bits() - signed as u32);
            let high = Val::bits(t, top - 1);
            let over = self.icmp(if signed { IntSGT } else { IntUGT }, n, high);
            n = self.select(over, high, n);
            if signed {
                let low = Val::bits(t, top.wrapping_neg());
                let under = self.icmp(IntSLT, n, low);
                n = self.select(under, low, n);
            }
            n = self.trunc(n, to);
        }
        n
    }

    pub fn quad_compare(&mut self, p: RealPredicate, x: Val, y: Val) -> Val {
        use IntPredicate::*;
        use RealPredicate::*;
        // __letf2 returns a positive value for unordered operands, __getf2 a negative one.
        let (name, test) = match p {
            RealPredicateFalse => return Val::bits(T::BOOL, 0),
            RealPredicateTrue => return Val::bits(T::BOOL, 1),
            RealOEQ => ("__eqtf2", IntEQ),
            RealUNE => ("__netf2", IntNE),
            RealOGT => ("__getf2", IntSGT),
            RealULE => ("__getf2", IntSLE),
            RealOGE => ("__getf2", IntSGE),
            RealULT => ("__getf2", IntSLT),
            RealOLT => ("__letf2", IntSLT),
            RealUGE => ("__letf2", IntSGE),
            RealOLE => ("__letf2", IntSLE),
            RealUGT => ("__letf2", IntSGT),
            RealORD => ("__unordtf2", IntEQ),
            RealUNO => ("__unordtf2", IntNE),
            RealONE | RealUEQ => {
                let eq = self.quad_compare(RealOEQ, x, y);
                let uno = self.quad_compare(RealUNO, x, y);
                let either = self.or(eq, uno);
                return if matches!(p, RealUEQ) { either } else { self.not(either) };
            }
        };
        let result = self.runtime(name, &[x, y], T::I64);
        self.icmp(test, result, Val::bits(T::I64, 0))
    }
}
