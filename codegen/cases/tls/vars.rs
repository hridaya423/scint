#![no_std]
#![feature(thread_local)]

#[thread_local]
static mut PRIVATE: u64 = 17;

unsafe extern "C" {
    #[thread_local]
    static mut SHARED: u64;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn bump(x: u64) -> u64 {
    unsafe {
        PRIVATE = PRIVATE.wrapping_add(x);
        SHARED = SHARED.wrapping_add(PRIVATE);
        SHARED
    }
}
