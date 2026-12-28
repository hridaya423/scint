thread_local! {
    static OWN: std::cell::Cell<i32> = const { std::cell::Cell::new(40) };
}
#[unsafe(no_mangle)]
pub static c_table: [u8; 3] = [1, 2, 3];
#[unsafe(no_mangle)]
pub extern "C" fn c_next(by: i32) -> i32 {
    OWN.set(OWN.get() + by);
    OWN.get() + a::next() as i32
}
