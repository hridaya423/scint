#[linkme::distributed_slice(plug::ALL)]
static TWO: fn() -> &'static str = || "linkme two";
inventory::submit! { plug::Item("inventory two") }
#[unsafe(no_mangle)]
pub extern "C" fn maybe() -> i32 { 1 }
fn main() {
    let mut l: Vec<_> = plug::ALL.iter().map(|f| f()).collect(); l.sort(); println!("{l:?}");
    let mut l: Vec<_> = inventory::iter::<plug::Item>.into_iter().map(|i| i.0).collect(); l.sort(); println!("{l:?}");
    println!("{} {} {} {}", plug::EARLY.load(std::sync::atomic::Ordering::Relaxed), plug::through_c(3), plug::renamed(), mac::seven!());
}
