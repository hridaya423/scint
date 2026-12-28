use std::cell::Cell;
thread_local! {
    pub static SHARED: Cell<u32> = const { Cell::new(100) };
}
#[inline]
pub fn add(n: u32) -> u32 {
    SHARED.set(SHARED.get() + n);
    SHARED.get()
}
pub fn text<T: std::fmt::Debug>(t: T) -> String {
    format!("<{t:?}>")
}
