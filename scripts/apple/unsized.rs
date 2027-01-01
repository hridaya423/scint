#![feature(unsized_fn_params)]
#![allow(internal_features)]

#[inline(never)]
fn take_slice(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64, values: [u32]) -> u64 {
    a + b + c + d + e + f + g + values.iter().map(|&x| u64::from(x)).sum::<u64>()
}

#[inline(never)]
fn take_object(value: dyn Fn() -> i64) -> i64 {
    value()
}

fn main() {
    let values: Box<[u32]> = vec![5, 10, 17].into_boxed_slice();
    assert_eq!(take_slice(1, 2, 3, 4, 5, 6, 7, *values), 60);
    let input = std::hint::black_box(123);
    let f: Box<dyn Fn() -> i64> = Box::new(move || input - 19);
    assert_eq!(take_object(*f), 104);
}
