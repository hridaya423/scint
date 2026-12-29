use std::sync::atomic::{AtomicBool, Ordering};

static READY: AtomicBool = AtomicBool::new(false);

#[used]
#[unsafe(link_section = ".init_array")]
static START: extern "C" fn() = init;

#[unsafe(link_section = ".text.startup")]
extern "C" fn init() {
    READY.store(true, Ordering::Relaxed);
}

#[inline(never)]
#[unsafe(no_mangle)]
#[unsafe(link_section = ".alpha")]
pub fn first(x: i32) -> i32 { x + 1 }

#[inline(never)]
#[unsafe(no_mangle)]
#[unsafe(link_section = ".beta")]
pub fn second(x: i32) -> i32 { x + 1 }

fn main() {
    assert!(READY.load(Ordering::Relaxed));
    let x = std::hint::black_box(41);
    assert_eq!((first(x), second(x)), (42, 42));
}
