//! Vector intrinsics as instructions of the processor, 16 bytes at a time, for optimized programs. Only what takes a few instructions:
//! the rest is refused, and LLVM makes the function.
use form::vector::{LIST, Needs, number};
use form::{Op, Ty as M};
use rustc_codegen_ssa::common::IntPredicate;
use rustc_codegen_ssa::mir::operand::{OperandRef, OperandValue};
use rustc_codegen_ssa::traits::*;
use rustc_middle::ty::layout::TyAndLayout;
use rustc_middle::ty::Ty;
use rustc_span::{Symbol, sym};

use crate::bx::Bx;
use crate::value::{T, Val};

/// Whether the machine part has `Op::Vec`. Until then nothing here is used: a unit that has one goes to LLVM as a whole.
pub const READY: bool = true;
/// Keep AVX and AVX2 off in the default build until text search performance is verified.
pub const V256: bool = cfg!(all(feature = "native-only", target_arch = "x86_64"));
const ZERO: u128 = 0;
const N: form::Ref = form::Ref::NONE;

impl<'tcx> Bx<'_, 'tcx> {
    /// One instruction. Its result has the type `t`, a whole vector.
    fn vec(&mut self, name: &str, t: T, a: Val, b: Val, c: u32) -> Val {
        let (a, b) = (self.operand(a), self.operand(b));
        Val::at(t, self.emit(Op::Vec, M::V128, number(name), a, b, c))
    }
    fn vec1(&mut self, name: &str, t: T, a: Val, c: u32) -> Val {
        let a = self.operand(a);
        Val::at(t, self.emit(Op::Vec, M::V128, number(name), a, a, c))
    }
    /// Whether this function may use instructions that not every x86-64 has.
    fn has(&self, n: Needs) -> bool {
        self.cx.filling.borrow().draft.body.needs & n.bit() != 0
    }
    /// The vectors of 16 bytes that make up this one, if it is made of such.
    fn whole_vectors(&self, v: Val) -> Option<Vec<Val>> {
        let p = if v.ty.lane().is_some() { vec![v] } else { self.split(v) };
        (!p.is_empty() && p.iter().all(|x| matches!(x.ty, T::Vector(_)))).then_some(p)
    }
    fn from_vectors(&mut self, t: T, p: &[Val]) -> Val {
        if let [one] = p { one.retag(t) } else { self.join(t, p) }
    }
    fn piece_types(&self, t: T) -> Option<Vec<T>> {
        let p = if t.lane().is_some() { vec![t] } else { self.fields(t)?.iter().map(|f| f.1).collect() };
        p.iter().all(|x| matches!(x, T::Vector(_))).then_some(p)
    }
    /// All eight indices address both halves. Integer and float permutations copy the same 32 bits.
    pub fn permute32(&mut self, data: Val, index: Val, ret: T) -> Option<Val> {
        if !V256 || !self.has(Needs::Avx2) {
            return None;
        }
        let mut wide = |v| {
            let [lo, hi] = <[Val; 2]>::try_from(self.whole_vectors(v)?).ok()?;
            let (lo, hi) = (self.operand(lo), self.operand(hi));
            Some(self.emit(Op::Join, M::V256, 0, lo, hi, 0))
        };
        let (a, b) = (wide(index)?, wide(data)?);
        let result = self.emit(Op::Vec, M::V256, number("vpermd"), a, b, 0);
        let [lo, hi] = <[T; 2]>::try_from(self.piece_types(ret)?).ok()?;
        let halves = [(lo, 0), (hi, 1)].map(|(ty, i)| {
            Val::at(ty, self.emit(Op::Vec, M::V128, number("vextracti128"), result, result, i))
        });
        Some(self.join(ret, &halves))
    }
    /// The same for every two pieces.
    fn each(&mut self, t: T, x: Val, y: Val, mut f: impl FnMut(&mut Self, T, Val, Val) -> Option<Val>) -> Option<Val> {
        let (p, q, to) = (self.whole_vectors(x)?, self.whole_vectors(y)?, self.piece_types(t)?);
        if p.len() != q.len() || p.len() != to.len() {
            return None;
        }
        let made = p.into_iter().zip(q).zip(to).map(|((x, y), t)| f(self, t, x, y)).collect::<Option<Vec<_>>>()?;
        Some(self.from_vectors(t, &made))
    }

    fn arithmetic(&mut self, name: Symbol, lane: M, signed: bool, t: T, x: Val, y: Val) -> Option<Val> {
        let pick = |b: &'static str, w, d, q| match lane { M::I8 => b, M::I16 => w, M::I32 => d, _ => q };
        let simple = match (name, lane) {
            (sym::simd_add, M::F32) => "addps",
            (sym::simd_add, M::F64) => "addpd",
            (sym::simd_sub, M::F32) => "subps",
            (sym::simd_sub, M::F64) => "subpd",
            (sym::simd_mul, M::F32) => "mulps",
            (sym::simd_mul, M::F64) => "mulpd",
            (sym::simd_div, M::F32) => "divps",
            (sym::simd_div, M::F64) => "divpd",
            (sym::simd_add, _) => pick("paddb", "paddw", "paddd", "paddq"),
            (sym::simd_sub, _) => pick("psubb", "psubw", "psubd", "psubq"),
            (sym::simd_saturating_add, M::I8 | M::I16) => if signed { pick("paddsb", "paddsw", "", "") } else { pick("paddusb", "paddusw", "", "") },
            (sym::simd_saturating_sub, M::I8 | M::I16) => if signed { pick("psubsb", "psubsw", "", "") } else { pick("psubusb", "psubusw", "", "") },
            (sym::simd_mul, M::I8) => {
                // In each word, keep the low byte of one product and form the other already shifted by eight.
                let mask = Val::bits(t, u128::MAX / 0xffff * 0xff);
                let even = self.vec("pmullw", t, x, y, 0);
                let even = self.binary(Op::And, even, mask);
                let hi = self.vec1("psrlw", t, x, 8);
                let odd = self.vec("pandn", t, mask, y, 0);
                let odd = self.vec("pmullw", t, hi, odd, 0);
                return Some(self.binary(Op::Or, even, odd));
            }
            (sym::simd_mul, M::I16) => "pmullw",
            (sym::simd_mul, M::I32) if self.has(Needs::Sse41) => "pmulld",
            (sym::simd_mul, M::I32) => {
                // The even lanes and the odd ones, then the low halves of the products together.
                let even = self.vec("pmuludq", t, x, y, 0);
                let (x, y) = (self.vec1("psrlq", t, x, 32), self.vec1("psrlq", t, y, 32));
                let odd = self.vec("pmuludq", t, x, y, 0);
                let (even, odd) = (self.vec1("pshufd", t, even, 0b1000), self.vec1("pshufd", t, odd, 0b1000));
                return Some(self.vec("punpckldq", t, even, odd, 0));
            }
            (sym::simd_mul, M::I64) => {
                let low = self.vec("pmuludq", t, x, y, 0);
                let (p, q) = (self.vec1("psrlq", t, x, 32), self.vec1("psrlq", t, y, 32));
                let (p, q) = (self.vec("pmuludq", t, p, y, 0), self.vec("pmuludq", t, x, q, 0));
                let high = self.vec("paddq", t, p, q, 0);
                let high = self.vec1("psllq", t, high, 32);
                return Some(self.vec("paddq", t, low, high, 0));
            }
            _ => return None,
        };
        Some(self.vec(simple, t, x, y, 0))
    }

    /// Shifts by numbers that are known here and the same in every lane, or else by whatever `form::late` finds after the optimizer.
    fn shift(&mut self, left: bool, signed: bool, lane: M, t: T, x: Val, by: Val) -> Option<Val> {
        let w = lane.bytes() * 8;
        #[cfg(target_arch = "aarch64")]
        if matches!(lane, M::I8 | M::I16 | M::I32 | M::I64) {
            let name = match (left, signed) { (true, _) => "lshl", (_, false) => "lshr", _ => "lsar" };
            return Some(self.vec(&format!("{name}{w}"), t, x, by, 0));
        }
        if lane == M::I8 {
            // Each byte in the lower half of two, or for signed ones in the upper half first.
            let wide = T::Vector(M::I16);
            let zero = Val::bits(t, 0);
            let mut made = [zero; 2];
            for (r, unpack) in made.iter_mut().zip(["punpcklbw", "punpckhbw"]) {
                let n = self.vec(unpack, wide, by, zero, 0);
                let v = self.vec(unpack, wide, x, if signed && !left { x } else { zero }, 0);
                let v = if signed && !left { self.vec1("psraw", wide, v, 8) } else { v };
                let v = self.shift(left, signed, M::I16, wide, v, n)?;
                *r = self.binary(Op::And, v, Val::bits(wide, u128::MAX / 0xffff * 0xff));
            }
            return Some(self.vec("packuswb", t, made[0], made[1], 0));
        }
        let known = by.constant().map(|all| (all, all & ((1 << w) - 1))).filter(|&(all, one)| (0..128 / w).all(|k| all >> (k * w) & ((1 << w) - 1) == one) && one < w as u128);
        let Some((_, one)) = known else {
            let name = match (left, signed) { (true, _) => "lshl", (_, false) => "lshr", _ => "lsar" };
            return Some(self.vec(&format!("{name}{w}"), t, x, by, 0));
        };
        if (left, signed, lane) == (false, true, M::I64) {
            return Some(self.vec("lsar64", t, x, by, 0));
        }
        let name = match (left, signed, lane) {
            (true, _, M::I16) => "psllw",
            (true, _, M::I32) => "pslld",
            (true, _, M::I64) => "psllq",
            (false, false, M::I16) => "psrlw",
            (false, false, M::I32) => "psrld",
            (false, false, M::I64) => "psrlq",
            (false, true, M::I16) => "psraw",
            (false, true, M::I32) => "psrad",
            _ => return None,
        };
        Some(self.vec1(name, t, x, one as u32))
    }

    fn compare(&mut self, name: Symbol, lane: M, signed: bool, t: T, x: Val, y: Val) -> Option<Val> {
        if lane.is_float() {
            let (n, x, y) = match name {
                sym::simd_eq => (0, x, y),
                sym::simd_lt => (1, x, y),
                sym::simd_le => (2, x, y),
                sym::simd_gt => (1, y, x),
                sym::simd_ge => (2, y, x),
                sym::simd_ne => (4, x, y),
                _ => return None,
            };
            return Some(self.vec(if lane == M::F32 { "cmpps" } else { "cmppd" }, t, x, y, n));
        }
        if !matches!(lane, M::I8 | M::I16 | M::I32) {
            return None;
        }
        let p = match name {
            sym::simd_eq => IntPredicate::IntEQ,
            sym::simd_ne => IntPredicate::IntNE,
            sym::simd_lt => IntPredicate::IntSLT,
            sym::simd_le => IntPredicate::IntSLE,
            sym::simd_gt => IntPredicate::IntSGT,
            sym::simd_ge => IntPredicate::IntSGE,
            _ => return None,
        };
        if signed || matches!(name, sym::simd_eq | sym::simd_ne) {
            return Some(self.lanes(p, x, y, t));
        }
        // With the top bit of both changed, the order of signed numbers is that of unsigned ones.
        let top = self.splat(Val::bits(T::Int(lane.bytes() * 8), 1 << (lane.bytes() * 8 - 1)), x.ty);
        let (x, y) = (self.binary(Op::Xor, x, top), self.binary(Op::Xor, y, top));
        Some(self.lanes(p, x, y, t))
    }

    /// `m` has ones in the lanes that come from `x`, else zeros.
    fn choose_lanes(&mut self, t: T, m: Val, x: Val, y: Val) -> Val {
        let m = m.retag(t);
        let a = self.binary(Op::And, x.retag(t), m);
        let b = self.vec("pandn", t, m, y.retag(t), 0);
        self.binary(Op::Or, a, b)
    }

    /// Sixteen bytes out of two vectors: `which` counts through both; nothing means any value.
    fn bytes_of(&mut self, t: T, x: Val, y: Val, which: &[Option<u8>; 16]) -> Option<Val> {
        let fits = |f: &dyn Fn(usize) -> usize| which.iter().enumerate().all(|(k, w)| w.is_none_or(|w| w as usize == f(k)));
        let zero = |v: Val| v.constant() == Some(ZERO);
        if fits(&|k| k) {
            return Some(x);
        }
        if fits(&|k| k + 16) {
            return Some(y);
        }
        let first = which.iter().flatten().all(|w| *w < 16);
        if which.iter().flatten().all(|w| *w >= 16) {
            return self.bytes_of(t, y, x, &which.map(|w| w.map(|w| w - 16)));
        }
        // Moved by whole bytes, with zeros behind.
        for n in 1..16 {
            if zero(y) && which.iter().enumerate().all(|(k, w)| w.is_none_or(|w| if k + n < 16 { w as usize == k + n } else { w >= 16 })) {
                return Some(self.vec1("psrldq", t, x, n as u32));
            }
            if zero(y) && which.iter().enumerate().all(|(k, w)| w.is_none_or(|w| if k >= n { w as usize == k - n } else { w >= 16 })) {
                return Some(self.vec1("pslldq", t, x, n as u32));
            }
            if zero(x) && which.iter().enumerate().all(|(k, w)| w.is_none_or(|w| if k >= n { w as usize == k - n + 16 } else { w < 16 })) {
                return Some(self.vec1("pslldq", t, y, n as u32));
            }
        }
        // Halves of both, lane after lane.
        for (n, low, high) in [(1, "punpcklbw", "punpckhbw"), (2, "punpcklwd", "punpckhwd"), (4, "punpckldq", "punpckhdq"), (8, "punpcklqdq", "punpckhqdq")] {
            for (name, from) in [(low, 0), (high, 8)] {
                for (a, b, p, q) in [(x, y, 0, 16), (y, x, 16, 0), (x, x, 0, 0)] {
                    if fits(&|k| { let (pair, at) = (k / (2 * n), k % (2 * n)); from + pair * n + at % n + if at < n { p } else { q } }) {
                        return Some(self.vec(name, t, a, b, 0));
                    }
                }
            }
        }
        // The number of each lane of `n` bytes, if the bytes stay together.
        let lanes = |n: usize| -> Option<Vec<Option<u8>>> {
            which.chunks(n).map(|c| {
                let start = c.iter().enumerate().find_map(|(k, w)| w.map(|w| w as i32 - k as i32));
                let Some(s) = start else { return Some(None) };
                (s >= 0 && s as usize % n == 0 && c.iter().enumerate().all(|(k, w)| w.is_none_or(|w| w as i32 == s + k as i32))).then_some(Some((s as usize / n) as u8))
            }).collect()
        };
        let code = |l: &[Option<u8>]| l.iter().enumerate().fold(0u32, |c, (k, w)| c | (w.unwrap_or(k as u8) as u32 & 3) << (2 * k));
        if let Some(l) = lanes(4) {
            if first {
                return Some(self.vec1("pshufd", t, x, code(&l)));
            }
            let from = |w: &Option<u8>, high: bool| w.is_none_or(|w| (w >= 4) == high);
            if l[..2].iter().all(|w| from(w, false)) && l[2..].iter().all(|w| from(w, true)) {
                return Some(self.vec("shufps", t, x, y, code(&l)));
            }
            if l[..2].iter().all(|w| from(w, true)) && l[2..].iter().all(|w| from(w, false)) {
                return Some(self.vec("shufps", t, y, x, code(&l)));
            }
        }
        if first && let Some(l) = lanes(2) {
            let stays = |l: &[Option<u8>], at: u8| l.iter().zip(at..).all(|(w, k)| w.is_none_or(|w| w == k));
            let within = |l: &[Option<u8>], high: bool| l.iter().all(|w| w.is_none_or(|w| (w >= 4) == high));
            if within(&l[..4], false) && stays(&l[4..], 4) {
                return Some(self.vec1("pshuflw", t, x, code(&l[..4])));
            }
            if within(&l[4..], true) && stays(&l[..4], 0) {
                return Some(self.vec1("pshufhw", t, x, code(&l[4..])));
            }
            if within(&l[..4], false) && within(&l[4..], true) {
                let v = self.vec1("pshuflw", t, x, code(&l[..4]));
                return Some(self.vec1("pshufhw", t, v, code(&l[4..])));
            }
        }
        // Each byte stays in its place, from one or the other.
        if which.iter().enumerate().all(|(k, w)| w.is_none_or(|w| w as usize % 16 == k)) {
            let m = which.iter().enumerate().fold(0u128, |m, (k, w)| m | if w.is_none_or(|w| w < 16) { 255 << (8 * k) } else { 0 });
            return Some(self.choose_lanes(t, Val::bits(t, m), x, y));
        }
        #[cfg(target_arch = "aarch64")]
        for n in 1..16 {
            if fits(&|k| k + n) || (x == y && fits(&|k| (k + n) % 16)) {
                return Some(self.vec("ext16b", t, x, y, n as u32));
            }
            if fits(&|k| (k + n + 16) % 32) {
                return Some(self.vec("ext16b", t, y, x, n as u32));
            }
        }
        if !self.has(Needs::Ssse3) {
            return None;
        }
        for n in 1..16 {
            if fits(&|k| k + n) {
                return Some(self.vec("palignr", t, y, x, n as u32));
            }
            if fits(&|k| (k + n + 16) % 32) {
                return Some(self.vec("palignr", t, x, y, n as u32));
            }
        }
        let mask = |from: u8| which.iter().enumerate().fold(0u128, |m, (k, w)| m | (match w { Some(w) if *w / 16 == from => *w as u128 % 16, _ => 128 }) << (8 * k));
        let a = self.vec("pshufb", t, x, Val::bits(t, mask(0)), 0);
        if first {
            return Some(a);
        }
        let b = self.vec("pshufb", t, y, Val::bits(t, mask(1)), 0);
        Some(self.binary(Op::Or, a, b))
    }
    /// A shuffle, if each 16 bytes of the result come from at most two vectors.
    pub fn shuffle_bytes(&mut self, x: Val, y: Val, which: &[u32], to: T) -> Option<Val> {
        if !READY {
            return None;
        }
        let (mut from, out) = (self.whole_vectors(x)?, self.piece_types(to)?);
        let one = from.len();
        from.extend(self.whole_vectors(y)?);
        let n = out[0].lane()?.bytes() as usize;
        if from.len() != 2 * one || which.len() != out.len() * 16 / n {
            return None;
        }
        let mut made = vec![];
        for (t, c) in out.iter().zip(which.chunks(16 / n)) {
            let mut used: Vec<usize> = vec![];
            let mut bytes = [None; 16];
            for (k, &w) in c.iter().enumerate() {
                let (v, at) = (w as usize * n / 16, w as usize * n % 16);
                if v >= from.len() {
                    return None;
                }
                let v = from[..v].iter().position(|p| *p == from[v]).unwrap_or(v);
                let place = used.iter().position(|u| *u == v).unwrap_or_else(|| {
                    used.push(v);
                    used.len() - 1
                });
                if place > 1 {
                    return None;
                }
                (0..n).for_each(|b| bytes[k * n + b] = Some((16 * place + at + b) as u8));
            }
            let (a, b) = (from[used[0]].retag(*t), from[*used.get(1).unwrap_or(&used[0])].retag(*t));
            made.push(self.bytes_of(*t, a, b, &bytes)?);
        }
        Some(self.from_vectors(to, &made))
    }

    /// Between lanes of other widths. The order of the pieces stays.
    fn cast(&mut self, from: Ty<'tcx>, x: Val, t: T) -> Option<Val> {
        let (p, out) = (self.whole_vectors(x), self.piece_types(t)?);
        let (a, b) = (self.element_type(x.ty).machine()?, self.element_type(t).machine()?);
        if a == b && !a.is_float() {
            return Some(self.from_vectors(t, &p?));
        }
        if (a, b) == (M::I32, M::F32) && from.is_signed() {
            let made: Vec<Val> = p?.into_iter().zip(out).map(|(v, t)| self.vec1("cvtdq2ps", t, v, 0)).collect();
            return Some(self.from_vectors(t, &made));
        }
        let (n, m) = (a.bytes(), b.bytes());
        if a.is_float() || b.is_float() {
            return None;
        }
        if m == 2 * n {
            // Eight bytes that become sixteen have the wanted lanes in their low half.
            let p = match x.ty {
                T::Low(l, 8) => vec![x.retag(T::Vector(l))],
                _ => p?,
            };
            let (low, high) = match n { 1 => ("punpcklbw", "punpckhbw"), 2 => ("punpcklwd", "punpckhwd"), _ => ("punpckldq", "punpckhdq") };
            let mut made = vec![];
            for v in p {
                let zero = Val::bits(v.ty, 0);
                let top = if from.is_signed() {
                    if n > 4 { return None }
                    self.lanes(IntPredicate::IntSGT, zero, v, v.ty)
                } else {
                    zero
                };
                for name in [low, high] {
                    if let Some(&t) = out.get(made.len()) {
                        made.push(self.vec(name, t, v, top, 0));
                    }
                }
            }
            return (made.len() == out.len()).then(|| self.from_vectors(t, &made));
        }
        if n == 4 && m < 4 {
            // To two bytes, as signed numbers that `packssdw` leaves as they are; from there as below.
            let p = p?;
            if p.len() != (4 / m) as usize * out.len() || p.len() % 2 != 0 {
                return None;
            }
            let t2 = T::Vector(M::I16);
            let mut made = vec![];
            for c in p.chunks(2) {
                let mut two = [c[0], c[1]];
                for v in &mut two {
                    let w = self.vec1("pslld", c[0].ty, *v, 16);
                    *v = self.vec1("psrad", c[0].ty, w, 16);
                }
                made.push(self.vec("packssdw", t2, two[0], two[1], 0));
            }
            if m == 1 {
                let low = Val::bits(t2, u128::MAX / 0xffff * 0xff);
                let half: Vec<Val> = made.iter().map(|v| self.binary(Op::And, *v, low)).collect();
                made = half.chunks(2).zip(&out).map(|(c, t)| self.vec("packuswb", *t, c[0], c[1], 0)).collect();
            }
            let made: Vec<Val> = made.into_iter().zip(out).map(|(v, t)| v.retag(t)).collect();
            return Some(self.from_vectors(t, &made));
        }
        if (n, m) == (2, 1) {
            let p = p?;
            if p.len() != 2 * out.len() {
                return None;
            }
            let mut made = vec![];
            for (c, t) in p.chunks(2).zip(out) {
                let low = Val::bits(c[0].ty, u128::MAX / 0xffff * 0xff);
                let (a, b) = (self.binary(Op::And, c[0], low), self.binary(Op::And, c[1], low));
                made.push(self.vec("packuswb", t, a, b, 0));
            }
            return Some(self.from_vectors(t, &made));
        }
        None
    }

    /// Lane `k` of a vector.
    fn take_lane(&mut self, v: Val, k: u64) -> Option<Val> {
        let e = self.element_type(v.ty);
        let n = self.size(e);
        let p = if v.ty.lane().is_some() { vec![v] } else { self.split(v) };
        let &x = p.get((k * n / 16) as usize)?;
        x.ty.lane()?;
        let at = k * n % 16;
        let a = self.operand(x);
        let h = Val::at(T::I64, self.emit(Op::Half, M::I64, (at / 8) as u16, a, N, 0));
        let h = if at % 8 == 0 { h } else { self.binary(Op::LShr, h, Val::bits(T::I64, (at % 8 * 8) as u128)) };
        let h = self.trunc(h, T::Int(n as u32 * 8));
        Some(self.bitcast(h, e))
    }
    fn put_in_lane(&mut self, v: Val, k: u64, x: Val) -> Option<Val> {
        let n = self.size(self.element_type(v.ty));
        let mut p = self.whole_vectors(v)?;
        let (i, at) = ((k * n / 16) as usize, k * n % 16);
        let t = p.get(i)?.ty;
        let x = self.bitcast(x, T::Int(n as u32 * 8));
        let a = self.operand(p[i]);
        let mut h = [0, 1].map(|k| Val::at(T::I64, self.emit(Op::Half, M::I64, k, a, N, 0)));
        let half = &mut h[(at / 8) as usize];
        *half = if n == 8 {
            x
        } else {
            let (bits, by) = ((1u64 << (8 * n)) - 1, at % 8 * 8);
            let rest = self.binary(Op::And, *half, Val::bits(T::I64, !(bits << by) as u128));
            let x = self.zext(x, T::I64);
            let x = self.binary(Op::Shl, x, Val::bits(T::I64, by as u128));
            self.binary(Op::Or, rest, x)
        };
        let (lo, hi) = (self.operand(h[0]), self.operand(h[1]));
        p[i] = Val::at(t, self.emit(Op::Join, M::V128, 0, lo, hi, 0));
        Some(self.from_vectors(v.ty, &p))
    }

    /// The intrinsic, or nothing if it is not one of these. Then nothing was made that matters.
    pub fn fast(&mut self, name: Symbol, args: &[OperandRef<'tcx, Val>], layout: TyAndLayout<'tcx>) -> Option<Val> {
        if !READY || args.iter().any(|a| !matches!(a.val, OperandValue::Immediate(_))) {
            return None;
        }
        let first = args.first()?;
        let x = first.immediate();
        if !first.layout.ty.is_simd() {
            return None;
        }
        let ty = first.layout.ty.simd_size_and_type(self.tcx).1;
        let lane = self.element_type(x.ty).machine()?;
        let signed = ty.is_signed();
        let t = self.immediate_backend_type(layout);
        let y = args.get(1).map(|a| a.immediate());
        let arch = self.tcx.sess.target.arch.desc();
        #[cfg(target_arch = "aarch64")]
        if arch == "aarch64" && matches!(lane, M::I8 | M::I16 | M::I32 | M::I64) {
            return match name {
                sym::simd_cast | sym::simd_as => {
                    let op = match (x.ty, t) {
                        (T::Vector(M::I16), T::Low(M::I8, 8)) => "xtn16",
                        (T::Vector(M::I32), T::Low(M::I16, 8)) => "xtn32",
                        (T::Vector(M::I64), T::Low(M::I32, 8)) => "xtn64",
                        _ => return None,
                    };
                    Some(self.vec1(op, t, x, 0))
                }
                sym::simd_shl | sym::simd_shr => self.each(t, x, y?, |b, t, x, y| {
                    b.shift(name == sym::simd_shl, signed, lane, t, x, y)
                }),
                sym::simd_add | sym::simd_sub | sym::simd_saturating_add | sym::simd_saturating_sub =>
                    self.each(t, x, y?, |b, t, x, y| b.arithmetic(name, lane, signed, t, x, y)),
                _ => None,
            };
        }
        if !arch.starts_with("x86") {
            return None;
        }
        match name {
            sym::simd_extract => self.take_lane(x, y?.constant()? as u64),
            sym::simd_insert => self.put_in_lane(x, y?.constant()? as u64, args.get(2)?.immediate()),
            sym::simd_shl | sym::simd_shr => self.each(t, x, y?, |b, t, x, y| b.shift(name == sym::simd_shl, signed, lane, t, x, y)),
            sym::simd_eq | sym::simd_ne | sym::simd_lt | sym::simd_le | sym::simd_gt | sym::simd_ge => self.each(t, x, y?, |b, t, x, y| b.compare(name, lane, signed, t, x, y)),
            sym::simd_select if self.size(x.ty) == self.size(t) => {
                let (m, a, b, to) = (self.whole_vectors(x)?, self.whole_vectors(y?)?, self.whole_vectors(args.get(2)?.immediate())?, self.piece_types(t)?);
                let made: Vec<Val> = (0..to.len()).map(|k| self.choose_lanes(to[k], m[k], a[k], b[k])).collect();
                Some(self.from_vectors(t, &made))
            }
            sym::simd_cast | sym::simd_as => self.cast(ty, x, t),
            sym::simd_fabs if matches!(lane, M::F32 | M::F64) => {
                let bits = lane.bytes() * 8;
                let mask = Val::bits(T::Int(bits), (1 << (bits - 1)) - 1);
                self.each(t, x, x, |b, t, x, _| {
                    let mask = b.splat(mask, t);
                    Some(b.binary(Op::And, x, mask))
                })
            }
            sym::simd_floor | sym::simd_ceil | sym::simd_trunc | sym::simd_round_ties_even
                if matches!(lane, M::F32 | M::F64) && self.has(Needs::Sse41) => {
                let mode = match name { sym::simd_floor => 1, sym::simd_ceil => 2, sym::simd_trunc => 3, _ => 0 };
                let op = if lane == M::F32 { "roundps" } else { "roundpd" };
                self.each(t, x, x, |b, t, x, _| Some(b.vec1(op, t, x, mode | 8)))
            }
            sym::simd_fsqrt => self.each(t, x, x, |b, t, x, _| Some(b.vec1(if lane == M::F32 { "sqrtps" } else { "sqrtpd" }, t, x, 0))),
            sym::simd_reduce_or | sym::simd_reduce_and if lane == M::I64 => {
                let mut all = vec![];
                for v in self.whole_vectors(x)? {
                    let a = self.operand(v);
                    all.extend([0, 1].map(|k| Val::at(T::I64, self.emit(Op::Half, M::I64, k, a, N, 0))));
                }
                let op = if name == sym::simd_reduce_or { Op::Or } else { Op::And };
                all.into_iter().reduce(|a, b| self.binary(op, a, b))
            }
            sym::simd_bitmask if matches!(x.ty, T::Vector(M::I16 | M::I32)) && matches!(t, T::Int(_)) => {
                let zero = Val::bits(x.ty, 0);
                let v = if lane == M::I32 { self.vec("packssdw", x.ty, x, zero, 0) } else { x };
                let v = self.vec("packsswb", x.ty, v, zero, 0);
                let m = self.tops(v).0;
                Some(self.intcast(m, t, false))
            }
            _ if args.len() == 2 => self.each(t, x, y?, |b, t, x, y| b.arithmetic(name, lane, signed, t, x, y)),
            _ => None,
        }
    }
    /// An instruction that has the same name for the processor, with the number that follows it. Wider vectors do the same to each 16 bytes.
    pub fn by_name(&mut self, name: &str, args: &[Val], c: u32, ret: T) -> Option<Val> {
        if !READY {
            return None;
        }
        let v = LIST.iter().find(|v| v.name == name)?;
        let known = self.cx.filling.borrow().draft.body.needs;
        if v.bits(M::V128, 0) & !known != 0 {
            return None;
        }
        let once = v.shape == form::vector::Shape::Shift;
        let split = args.iter().map(|&a| self.whole_vectors(a)).collect::<Option<Vec<_>>>()?;
        let to = self.piece_types(ret)?;
        if split.iter().enumerate().any(|(k, s)| s.len() != if once && k == 1 { 1 } else { to.len() }) {
            return None;
        }
        let made: Vec<Val> = (0..to.len()).map(|k| {
            let a = split[0][k];
            let b = split.get(1).map_or(a, |s| if once { s[0] } else { s[k] });
            self.vec(name, to[k], a, b, c)
        }).collect();
        Some(self.from_vectors(ret, &made))
    }
}

/// The bit of `Body::needs` for a target feature. Inlining must preserve the original
/// feature boundary even when an operation uses narrower instructions.
pub fn needs(feature: &str) -> u32 {
    match feature {
        "ssse3" => Needs::Ssse3.bit(),
        "sse4.1" => Needs::Sse41.bit(),
        "aes" => Needs::Aes.bit(),
        "pclmulqdq" => Needs::Clmul.bit(),
        "sha" => Needs::Sha.bit(),
        "avx" => Needs::Avx.bit(),
        "avx2" => Needs::Avx2.bit(),
        "avx512f" if V256 => Needs::Avx512f.bit(),
        "vpclmulqdq" if V256 => Needs::Vpclmulqdq.bit(),
        _ => 0,
    }
}
