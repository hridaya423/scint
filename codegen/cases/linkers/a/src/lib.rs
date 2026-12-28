use std::cell::{Cell, RefCell};
thread_local! {
    pub static PLAIN: Cell<u32> = const { Cell::new(5) };
    pub static ZERO: Cell<u64> = const { Cell::new(0) };
    pub static LAZY: RefCell<Vec<String>> = RefCell::new(vec!["first".into()]);
}
pub static TABLE: [fn(u32) -> u32; 2] = [twice, |x| x + 1];
pub static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub fn twice(x: u32) -> u32 {
    x * 2
}
#[inline]
pub fn next() -> u32 {
    PLAIN.with(|t| {
        t.set(t.get() + 1);
        t.get()
    })
}
pub trait Say {
    fn say(&self) -> String;
}
impl Say for u32 {
    fn say(&self) -> String {
        format!("number {self}")
    }
}
