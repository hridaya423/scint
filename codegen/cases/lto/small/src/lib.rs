#[unsafe(no_mangle)]
pub fn small_calls_back(x: u64) -> u64 { low::mix(x) ^ 1 }
#[inline(never)]
pub fn words(s: &str) -> Vec<String> { s.split(' ').map(low::shown).collect() }
#[inline(never)]
pub fn may_panic(k: usize) -> u64 { low::TABLE[k](90) }
#[unsafe(no_mangle)]
pub extern "C" fn c_calls(x: i32) -> i32 { x + 1 }
