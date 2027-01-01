#[inline(never)]
extern "C" fn fold_a(n: u64) -> u64 { n.rotate_left(9) ^ 0x7eed }

#[inline(never)]
extern "C" fn fold_b(n: u64) -> u64 { n.rotate_left(9) ^ 0x7eed }

#[inline(never)]
extern "C" fn distinct(n: u64) -> u64 { n.rotate_left(9) ^ 0x7eee }

#[no_mangle]
pub static TABLE: [extern "C" fn(u64) -> u64; 3] = [fold_a, fold_b, distinct];

#[no_mangle]
pub extern "C" fn first(n: u64) -> u64 { n.rotate_left(9) ^ 0x7eed }

#[no_mangle]
pub extern "C" fn second(n: u64) -> u64 { n.rotate_left(9) ^ 0x7eed }
