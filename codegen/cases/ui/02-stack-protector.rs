//@ -Zstack-protector=all -Copt-level=2. stock: "*** stack smashing detected ***", SIGABRT. ours (stable 20:20): option ignored, no canary.
#[inline(never)]
unsafe fn fill(p: *mut usize, n: usize) {
    for i in 0..n {
        p.add(i).write_volatile(0);
    }
}
#[inline(never)]
fn victim() {
    let mut x = [0usize; 2];
    unsafe { fill(x.as_mut_ptr(), std::hint::black_box(4)) };
    std::hint::black_box(&x);
}
fn main() {
    victim();
    println!("returned");
}
