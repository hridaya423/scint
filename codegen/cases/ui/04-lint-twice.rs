//@ -Zdeduplicate-diagnostics=no, -Copt-level=0. stock: the warning once, "1 warning emitted".
//@ ours (stable 20:20): twice, "2 warnings emitted" (unit lowered by us, refused for the tail call, lowered again by LLVM).
#![feature(explicit_tail_calls)]
#![allow(incomplete_features)]
fn b(x: u8) -> u8 {
    x
}
#[track_caller]
fn c(x: u8) -> u8 {
    x
}
fn a(x: u8) -> u8 {
    become c(x);
}
fn main() {
    println!("{}", a(b(1)));
}
