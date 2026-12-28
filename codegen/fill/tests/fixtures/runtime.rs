use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};

thread_local! {
    static COUNT: Cell<u32> = const { Cell::new(7) };
}

struct Guard<'a> {
    log: &'a mut Vec<&'static str>,
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.log.push("dropped");
    }
}

#[inline(never)]
fn tls_bump(n: u32) -> u32 {
    COUNT.with(|c| {
        let v = c.get() + n;
        c.set(v);
        v
    })
}

#[inline(never)]
fn panic_with_guard(log: &mut Vec<&'static str>, x: i64) -> i64 {
    let _g = Guard { log };
    if x > 0 {
        panic!("boom {}", x);
    }
    x
}

#[inline(never)]
fn run_panic(log: &mut Vec<&'static str>) -> bool {
    let r = catch_unwind(AssertUnwindSafe(|| panic_with_guard(log, 3)));
    r.is_err()
}

fn main() {
    assert_eq!(tls_bump(1), 8);
    assert_eq!(tls_bump(5), 13);
    let main_thread = COUNT.with(|c| c.get());
    let child = std::thread::spawn(|| {
        let first = tls_bump(10);
        let second = tls_bump(10);
        (first, second)
    })
    .join()
    .unwrap();
    assert_eq!(child, (17, 27));
    assert_eq!(COUNT.with(|c| c.get()), main_thread);

    let mut log = Vec::new();
    let caught = run_panic(&mut log);
    assert!(caught);
    assert_eq!(log, vec!["dropped"]);
    println!("runtime ok tls={} log={:?}", main_thread, log);
}
