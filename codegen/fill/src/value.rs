//! What rustc's builder traits call a type and a value.
use std::rc::Rc;

use form::{Ref, Ty};

/// A backend type. Everything larger than a register is a list of registers with offsets, or just a size.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum T {
    Void,
    /// Width in bits. 1 is a truth value: an I8 that is 0 or 1. Odd widths come from structs of 3, 5, 6 or 7 bytes.
    Int(u32),
    Ptr,
    F16,
    F16B,
    F32,
    F64,
    F128,
    /// 16 bytes in a vector register, with the type of a lane.
    Vector(Ty),
    /// Lane type and number of live bytes in the low half of a vector register.
    Low(Ty, u8),
    /// An entry of `Cx::shapes`.
    Shape(u32),
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Shape {
    /// Offset and type of each part, and the size of the whole.
    Parts(Rc<[(u32, T)]>, u32),
    Array(T, u64),
    Vector(T, u64),
    Memory(u64),
}

/// 128 bits that need no more alignment than a word, which keeps a value at 32 bytes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Wide(u64, u64);
impl Wide {
    pub const fn new(b: u128) -> Wide {
        Wide(b as u64, (b >> 64) as u64)
    }
    pub const fn get(self) -> u128 {
        self.0 as u128 | (self.1 as u128) << 64
    }
}
const _: () = assert!(size_of::<Val>() == 32);

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Val {
    pub ty: T,
    pub v: V,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum V {
    Undef,
    Bits(Wide),
    /// A value of the function, and what must still be added to it. Only pointers have something to add: the next load, store or
    /// call takes it along, so walking through fields costs no instruction.
    At(Ref, i32),
    /// A symbol of the unit, and an offset.
    Sym(u32, i64),
    /// Start and length in `Cx::parts`.
    Parts(u32, u32),
}

impl T {
    pub const BOOL: T = T::Int(1);
    pub const I64: T = T::Int(64);
    /// The register type, if one register holds it.
    pub const fn machine(self) -> Option<Ty> {
        Some(match self {
            T::Int(1..=8) => Ty::I8,
            T::Int(9..=16) => Ty::I16,
            T::Int(17..=32) => Ty::I32,
            T::Int(33..=64) => Ty::I64,
            T::Ptr => Ty::Ptr,
            // SysV passes both in an XMM register. Half values use only its low 16 bits.
            #[cfg(feature = "native-only")]
            T::F16 => Ty::F32,
            #[cfg(feature = "native-only")]
            T::F128 => Ty::V128,
            T::F32 => Ty::F32,
            T::F64 => Ty::F64,
            T::Vector(_) | T::Low(..) => Ty::V128,
            _ => return None,
        })
    }
    pub const fn bits(self) -> u32 {
        match self {
            T::Int(n) => n,
            T::Ptr | T::F64 => 64,
            T::Low(_, bytes) => bytes as u32 * 8,
            T::F32 => 32,
            T::F16 | T::F16B => 16,
            T::F128 | T::Vector(_) => 128,
            _ => 0,
        }
    }
    /// The lane of a vector in one register.
    pub const fn lane(self) -> Option<Ty> {
        if let T::Vector(m) | T::Low(m, _) = self { Some(m) } else { None }
    }
    pub const fn is_int(self) -> bool {
        matches!(self, T::Int(_))
    }
    pub const fn lane_type(self) -> Option<Ty> {
        match self {
            // Half vectors use integer storage. Their arithmetic is lowered one lane at a time.
            T::F16 if cfg!(all(feature = "native-only", target_arch = "x86_64", target_os = "linux")) => Some(Ty::I16),
            T::F16 | T::F128 => None,
            _ => self.machine(),
        }
    }
}

impl Val {
    pub const fn undef(ty: T) -> Val {
        Val { ty, v: V::Undef }
    }
    pub const fn bits(ty: T, b: u128) -> Val {
        let w = ty.bits();
        Val { ty, v: V::Bits(Wide::new(if w == 0 || w >= 128 { b } else { b & ((1 << w) - 1) })) }
    }
    pub const fn at(ty: T, r: Ref) -> Val {
        Val { ty, v: V::At(r, 0) }
    }
    pub const fn sym(s: u32) -> Val {
        Val { ty: T::Ptr, v: V::Sym(s, 0) }
    }
    pub const fn retag(self, ty: T) -> Val {
        Val { ty, v: self.v }
    }
    pub const fn constant(self) -> Option<u128> {
        if let V::Bits(b) = self.v { Some(b.get()) } else { None }
    }
}
