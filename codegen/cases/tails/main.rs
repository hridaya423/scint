// A jump table's entry stood for the jump behind a removed copy of equal stores and ran the stores that were kept.
#![allow(dead_code)]
#[derive(Debug, Clone, PartialEq)] enum R { A(u64, u64, u64), D([u64; 4]) }
#[derive(Debug, Clone, PartialEq)] enum X { Far(u64), Two(u32, u8) }
#[derive(Debug, Clone)] struct O { w: [u64; 6], n: u32, f: bool, r: Result<R, X>, p: (u64, u32) }
#[inline(never)] fn step(a: u64, n: u64) -> Result<u64, X> { if a % n == 1 { Err(X::Far(n)) } else { Ok(a / n) } }
fn one(k: u32, mut a: u64, b: u64, o: &mut O) -> Result<R, X> {
    for k in [k, k.wrapping_add(1), k / 2, 5] {
        match (k >> 1) & 15 {
            3 => { a ^= 7; o.r = Ok(R::A(a.wrapping_add(1), k as u64, k as u64)); o.f = false; }
            4 | 7 => { o.r = Ok(R::A(a.wrapping_add(1), k as u64, k as u64)); o.f = false; continue; }
            5 => {}
            6 => { o.w[1] = b >> 3; }
            _ => { return Err(X::Far(a)); }
        }
    }
    Err(X::Far(a))
}
fn two(k: u32, a: u64, mut b: u64, o: &mut O) -> Result<R, X> {
    for k in [k, k.wrapping_add(1), k / 2, 5] {
        match (k >> 2) & 15 { 0 | 3 | 7 => { o.w[0] = 5; } 5 => { o.w[0] = 5; continue; } 8 => { b = step(k as u64, 3)?; } _ => {} }
    }
    o.p = (b >> 3, 2);
    Ok(R::D([a, 0, 0, 1]))
}
fn main() {
    for f in [one, two] {
        for k in (0..80).chain([u32::MAX]) {
            for (a, b) in [(0, 1), (223885497121, 48), (31, u64::MAX)] {
                let mut o = O { w: [9; 6], n: 9, f: true, r: Err(X::Two(9, 9)), p: (9, 9) };
                let r = std::hint::black_box(f)(k, a, b, &mut o);
                println!("{k} {r:?} {o:?}");
            }
        }
    }
}
