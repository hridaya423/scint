#[inline(never)]
fn compute(a: i64, b: i64) -> i64 {
    let sum = a + b;
    let prod = sum * 3;
    prod
}

#[inline(never)]
fn main() {
    let x = 14i64;
    let y = 27i64;
    let result = compute(x, y);
    println!("debug result {}", result);
}
