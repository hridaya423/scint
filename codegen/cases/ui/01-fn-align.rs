//@ edition 2021, any opt-level. stock: prints "0 0", exit 0. ours (stable 20:20): non-zero remainders.
#![feature(fn_align, rustc_attrs)]
trait Test {
    #[rustc_align(4096)]
    fn foo(&self) {}
}
#[rustc_align(4096)]
fn bar() {}
fn main() {
    let a = <dyn Test>::foo as fn(&'static dyn Test) as usize & !1;
    let b = bar as fn() as usize;
    println!("{} {}", a % 4096, b % 4096);
}
