#[inline(always)]
pub fn always(x: u32) -> u32 {
    let y = x + 1;
    small(y, 3)
}
#[inline]
pub fn small(x: u32, by: u32) -> u32 {
    if x > 100 { x } else { super::deep::<u8>(x, by) }
}
pub trait Work {
    fn work(&self, x: u32) -> u32;
}
impl Work for Vec<u32> {
    fn work(&self, x: u32) -> u32 {
        self.iter().map(|&v| always(v + x)).sum()
    }
}
