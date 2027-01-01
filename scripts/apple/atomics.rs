#![feature(integer_atomics)]
use std::sync::atomic::{AtomicI128, AtomicU128, Ordering::*};

fn exercise(x: u128, y: u128) {
    let a = AtomicU128::new(x);
    macro_rules! change {
        ($op:ident, $result:expr) => {{
            a.store(x, Release);
            assert_eq!(a.$op(y, AcqRel), x);
            assert_eq!(a.load(Acquire), $result);
        }};
    }
    change!(fetch_add, x.wrapping_add(y));
    change!(fetch_sub, x.wrapping_sub(y));
    change!(fetch_or, x | y);
    change!(fetch_and, x & y);
    change!(fetch_nand, !(x & y));
    change!(fetch_xor, x ^ y);
    change!(fetch_min, x.min(y));
    change!(fetch_max, x.max(y));
    change!(swap, y);
    assert_eq!(a.compare_exchange(!y, x, SeqCst, Acquire), Err(y));
    assert_eq!(a.compare_exchange(y, x, SeqCst, SeqCst), Ok(y));
    assert_eq!(a.load(Relaxed), x);
    let (x, y) = (x as i128, y as i128);
    let a = AtomicI128::new(x);
    assert_eq!(a.fetch_min(y, SeqCst), x);
    assert_eq!(a.swap(x, SeqCst), x.min(y));
    assert_eq!(a.fetch_max(y, Relaxed), x);
    assert_eq!(a.load(SeqCst), x.max(y));
}

fn main() {
    let values = [0, 1, u64::MAX as u128, 1 << 64, 1 << 127, u128::MAX, 0x1234_5678_9abc_def0_1234_5678_9abc_def0];
    for x in values {
        for y in values {
            exercise(std::hint::black_box(x), std::hint::black_box(y));
        }
    }
    let a = AtomicU128::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..4096 {
                    let old = a.fetch_add((1 << 64) | 1, SeqCst);
                    assert_eq!(old >> 64, old as u64 as u128);
                }
            });
        }
    });
    assert_eq!(a.load(SeqCst), (16384 << 64) | 16384);
}
