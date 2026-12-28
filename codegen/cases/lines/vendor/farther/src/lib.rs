//! Its file has the same relative path as that of `far`.
pub mod deep {
    #[inline]
    pub fn pick(v: &[u32], at: usize) -> u32 {
        v[at]
    }
    #[inline(never)]
    pub fn stand(v: &[u32], at: usize) -> u32 {
        pick(v, at + 1) + 1
    }
    #[inline(never)]
    pub fn fall(v: &[u32], at: usize) -> u32 {
        v[..at + 3].len() as u32
    }
}

#[inline]
pub fn each<F: FnMut(u32) -> u32>(v: &[u32], mut f: F) -> u32 {
    v.iter().map(|x| f(*x)).sum()
}
