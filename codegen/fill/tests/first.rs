#![crate_type = "lib"]
#[unsafe(no_mangle)]
pub fn sum(v: &[u32]) -> u64 {
    let mut s = 0u64;
    for x in v {
        s += *x as u64;
    }
    s
}
#[unsafe(no_mangle)]
pub fn wide(a: i128, b: u32) -> Option<i128> {
    a.checked_add(3).map(|x| x << (b & 127))
}
#[unsafe(no_mangle)]
pub fn text(a: &str) -> Vec<String> {
    a.split(',').map(|x| x.trim().to_string()).collect()
}
#[unsafe(no_mangle)]
pub fn caught(f: fn(u8) -> [u8; 3]) -> [u8; 3] {
    std::panic::catch_unwind(|| f(3)).unwrap_or([1, 2, 3])
}
