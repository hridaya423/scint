#[inline]
pub fn through(v: &[u32], at: usize) -> u32 {
    farther::each(v, |x| {
        // A line of its own.
        x + farther::deep::pick(v, at)
    })
}
pub struct Holder<T>(pub Vec<T>);
impl<T: Clone> Holder<T> {
    #[inline]
    pub fn take(&self, at: usize) -> T {
        self.0.get(at).cloned().unwrap()
    }
}
pub trait Act {
    fn act(&self, at: usize) -> u32;
}
impl Act for Holder<u32> {
    fn act(&self, at: usize) -> u32 {
        self.take(at) + farther::deep::stand(&self.0, at)
    }
}
