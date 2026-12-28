//! Small instructions that disappear when their operands are known.
use form::*;

/// Number of the planted mistake that is switched on; see tests/flow.rs.
#[cfg(feature = "plant")]
pub static PLANT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub const PLANTS: u32 = 14;
// 15 to 17: tests/data.rs; 18 to 20: tests/table.rs; 21 to 24: tests/pick.rs; 25: tests/three.rs; 26 and 27: tests/peek.rs; 28 and 29: tests/near.rs; 30: tests/data.rs; 37: tests/ranges.rs; 38 and 39: tests/wide.rs; 40: tests/flow.rs; 41 and 42: tests/real.rs; 43: tests/turn.rs; 44: tests/inline.rs; 45 to 49 and 65: tests/join.rs; 50 to 59: 203's; 60 to 62: tests/bytes.rs; 66 to 72: tests/slots.rs; 73: tests/floats.rs; 50 to 56: tests/lanes.rs; 57 to 59: tests/sides.rs; 74 and 75: tests/group.rs; 80 to 97 and 130 to 159: 203's; 100 to 103: tests/order.rs; 104 to 107 and 116 to 118: tests/memory.rs; 108 to 111: tests/match3.rs; 112 to 115: tests/span.rs; 119: tests/idle.rs; 120 to 124 and 127: tests/twins.rs; 125 and 126: tests/down.rs; 201 to 203: cases/contract, where two compilers' code meets.
#[cfg(feature = "plant")]
pub fn plant(k: u32) -> bool {
    PLANT.load(std::sync::atomic::Ordering::Relaxed) == k
}
#[cfg(not(feature = "plant"))]
pub const fn plant(_: u32) -> bool {
    false
}

pub fn known(b: &Body, r: Ref) -> Option<u64> {
    match r.kind() {
        Kind::Int(v) => Some(v as i64 as u64),
        Kind::Const(c) => match b.consts[c as usize] {
            Const::Bits(v) => Some(v),
            _ => None,
        },
        _ => None,
    }
}

pub const fn low(bytes: u32) -> u64 {
    if bytes >= 8 { u64::MAX } else { (1 << (8 * bytes)) - 1 }
}

/// Adds instructions to a body and remembers the source line that they belong to.
pub struct Out<'a> {
    pub body: &'a mut Body,
    pub place: u32,
}

impl Out<'_> {
    pub fn push(&mut self, op: Op, ty: Ty, aux: u16, a: Ref, b: Ref, c: u32) -> Ref {
        self.body.push(Inst { op, ty, aux, a, b, c }, self.place)
    }
    /// A constant of `bytes` bytes, written with its sign, which gives short immediates.
    pub fn int(&mut self, v: u64, bytes: u32) -> Ref {
        let s = 64 - 8 * bytes.min(8);
        self.body.int((v << s) as i64 >> s)
    }
    fn two(&mut self, op: Op, a: Ref, b: u64) -> Ref {
        let b = self.int(b, 8);
        self.push(op, Ty::I64, 0, a, b, 0)
    }
    pub fn shl(&mut self, a: Ref, bits: u32) -> Ref {
        match known(self.body, a) {
            _ if bits == 0 => a,
            Some(v) => self.int(v << bits, 8),
            None => self.two(Op::Shl, a, bits as u64),
        }
    }
    pub fn shr(&mut self, a: Ref, bits: u32) -> Ref {
        match known(self.body, a) {
            _ if bits == 0 => a,
            Some(v) => self.int(v >> bits, 8),
            None => self.two(Op::LShr, a, bits as u64),
        }
    }
    pub fn and(&mut self, a: Ref, m: u64) -> Ref {
        match known(self.body, a) {
            _ if m == u64::MAX => a,
            Some(v) => self.int(v & m, 8),
            None => self.two(Op::And, a, m),
        }
    }
    pub fn or(&mut self, a: Ref, b: Ref) -> Ref {
        match (known(self.body, a), known(self.body, b)) {
            (Some(0), _) => b,
            (_, Some(0)) => a,
            (Some(x), Some(y)) => self.int(x | y, 8),
            _ => self.push(Op::Or, Ty::I64, 0, a, b, 0),
        }
    }
    /// The bits of `v`, of type `ty`, as an I64 with zeros above.
    pub fn widen(&mut self, v: Ref, ty: Ty) -> Ref {
        if let Some(x) = known(self.body, v) {
            return self.int(x & low(ty.bytes()), 8);
        }
        match ty {
            Ty::I64 => v,
            Ty::Ptr | Ty::F64 => self.push(Op::Bits, Ty::I64, 0, v, Ref::NONE, ty as u32),
            Ty::F32 => {
                let i = self.push(Op::Bits, Ty::I32, 0, v, Ref::NONE, Ty::F32 as u32);
                self.push(Op::ZExt, Ty::I64, 0, i, Ref::NONE, Ty::I32 as u32)
            }
            _ => self.push(Op::ZExt, Ty::I64, 0, v, Ref::NONE, ty as u32),
        }
    }
    /// The low bytes of the I64 `v` as `ty`.
    pub fn narrow(&mut self, v: Ref, ty: Ty) -> Ref {
        if let Some(x) = known(self.body, v) {
            return self.int(x, ty.bytes());
        }
        match ty {
            Ty::I64 => v,
            Ty::Ptr | Ty::F64 => self.push(Op::Bits, ty, 0, v, Ref::NONE, Ty::I64 as u32),
            Ty::F32 => {
                let i = self.push(Op::Trunc, Ty::I32, 0, v, Ref::NONE, Ty::I64 as u32);
                self.push(Op::Bits, Ty::F32, 0, i, Ref::NONE, Ty::I32 as u32)
            }
            _ => self.push(Op::Trunc, ty, 0, v, Ref::NONE, Ty::I64 as u32),
        }
    }
    /// The same bits as another type of the same size.
    pub fn view(&mut self, v: Ref, from: Ty, to: Ty) -> Ref {
        if from == to || known(self.body, v).is_some() {
            return v;
        }
        if let Kind::Value(n) = v.kind() {
            let i = self.body.insts[n as usize];
            if i.op == Op::Bits && Ty::ALL[i.c as usize] == to {
                return i.a;
            }
        }
        self.push(Op::Bits, to, 0, v, Ref::NONE, from as u32)
    }
    /// The address `n` bytes behind another.
    pub fn behind(&mut self, p: Ref, n: u32) -> Ref {
        if n == 0 { p } else { self.push(Op::Offset, Ty::Ptr, 0, p, Ref::int(0).unwrap(), n) }
    }
    /// An address must be a value or a symbol.
    pub fn address(&mut self, r: Ref) -> Ref {
        match r.kind() {
            Kind::Int(_) | Kind::Const(_) => self.push(Op::Bits, Ty::Ptr, 0, r, Ref::NONE, Ty::I64 as u32),
            _ => r,
        }
    }
    pub fn join(&mut self, low: Ref, high: Ref) -> Ref {
        if let (Kind::Value(l), Kind::Value(h)) = (low.kind(), high.kind()) {
            let (l, h) = (self.body.insts[l as usize], self.body.insts[h as usize]);
            if (l.op, l.aux, h.op, h.aux) == (Op::Half, 0, Op::Half, 1) && l.a == h.a {
                return l.a;
            }
        }
        self.push(Op::Join, Ty::V128, 0, low, high, 0)
    }
}
