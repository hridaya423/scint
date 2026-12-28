use std::cell::Cell;
thread_local! { pub static SEEN: Cell<u64> = const { Cell::new(7) }; }
pub static TABLE: [fn(u64) -> u64; 2] = [twice, third];
fn twice(x: u64) -> u64 { x * 2 }
fn third(x: u64) -> u64 { x / 3 }
#[inline(never)]
pub fn mix(x: u64) -> u64 { SEEN.with(|s| { s.set(s.get() + x); s.get() }) }
// Written by the crate that LLVM makes, called from here.
unsafe extern "Rust" { safe fn small_calls_back(x: u64) -> u64; }
#[inline(never)]
pub fn round(x: u64) -> u64 { small_calls_back(x) + 1 }
pub fn shown<T: std::fmt::Debug>(t: T) -> String { format!("{t:?}") }
