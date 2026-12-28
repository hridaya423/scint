//! Data of the unit that never changes: a load from it is a number or the address of a symbol. Source: our own.
use form::*;

const NO: u32 = u32::MAX;

#[derive(Clone, Default)]
pub struct Data {
    /// By symbol: where its bytes and its places stand, and its alignment.
    of: Vec<[u32; 5]>,
    bytes: Vec<u8>,
    places: Vec<(u32, u32, i64)>,
    /// The symbols of `memcmp` and `bcmp`.
    compare: Vec<u32>,
    /// The symbols of the library's functions that round, with how.
    round: Vec<(u32, crate::round::Way)>,
    /// Symbols that may have no definition anywhere, so that their address is 0 and somebody asks for that.
    weak: Vec<u32>,
}
#[derive(PartialEq, Debug)]
pub enum Found {
    Number(u64),
    Address(u32, i32),
}

impl Data {
    pub fn clear(&mut self) {
        self.of.clear();
        self.bytes.clear();
        self.places.clear();
        self.compare.clear();
        self.round.clear();
        self.weak.clear();
    }
    /// `places`: offset, symbol, what to add; 8 bytes each. Only for data that nobody writes and that no other definition can replace.
    pub fn add(&mut self, sym: u32, bytes: &[u8], places: &[(u32, u32, i64)], align: u64) {
        if self.of.len() <= sym as usize {
            self.of.resize(sym as usize + 1, [NO; 5]);
        }
        let (b, p) = (self.bytes.len(), self.places.len());
        self.bytes.extend_from_slice(bytes);
        self.places.extend_from_slice(places);
        self.places[p..].sort_unstable();
        self.of[sym as usize] = [b as u32, self.bytes.len() as u32, p as u32, self.places.len() as u32, align as u32];
    }
    pub fn weak(&mut self, sym: u32) {
        self.weak.push(sym);
    }
    pub fn compares(&mut self, sym: u32) {
        self.compare.push(sym);
    }
    /// Is this symbol a function that compares bytes?
    pub fn is_compare(&self, s: Sym) -> bool {
        matches!(s, Sym::Global(g) if self.compare.iter().any(|&c| c as u64 == g))
    }
    pub fn rounds(&mut self, sym: u32, way: crate::round::Way) {
        self.round.push((sym, way));
    }
    pub fn rounding(&self, s: Sym) -> Option<crate::round::Way> {
        let Sym::Global(g) = s else { return None };
        self.round.iter().find(|r| r.0 as u64 == g).map(|r| r.1)
    }
    /// Its length and alignment.
    pub fn size(&self, s: Sym) -> Option<(u64, u64)> {
        let Sym::Global(g) = s else { return None };
        self.of.get(g as usize).filter(|x| x[0] != NO).map(|x| ((x[1] - x[0]) as u64, x[4] as u64))
    }
    pub fn read(&self, s: Sym, at: i64, ty: Ty) -> Option<Found> {
        let Sym::Global(g) = s else { return None };
        let &[from, to, first, last, _] = self.of.get(g as usize)?;
        if from == NO || ty.is_float() || !matches!(ty.bytes(), 1 | 2 | 4 | 8) {
            return None;
        }
        let (at, n) = (usize::try_from(at).ok()?, ty.bytes() as usize);
        let bytes = self.bytes[from as usize..to as usize].get(at..at.checked_add(n)?)?;
        let places = &self.places[first as usize..last as usize];
        let next = places.partition_point(|p| p.0 as usize + 8 <= at);
        if let Some(&(o, sym, add)) = places.get(next).filter(|p| (p.0 as usize) < at + n && !crate::tidy::plant(16)) {
            return if o as usize == at && ty == Ty::Ptr && !self.weak.contains(&sym) { Some(Found::Address(sym, i32::try_from(add).ok()?)) } else { None };
        }
        Some(Found::Number(bytes.iter().rev().fold(0, |x, &b| x << 8 | b as u64)))
    }
}
