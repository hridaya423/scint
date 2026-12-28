//@ -Copt-level=3. stock: prints "ok". ours (stable 20:20): "has overflowed its stack", SIGABRT (temporaries never removed).
const LEN: usize = 1 << 15;
fn main() {
    let t = std::thread::Builder::new().stack_size(LEN / 2);
    let h = t.spawn(|| {
        let v = vec![unsafe { std::mem::zeroed::<[u8; LEN]>() }];
        std::hint::black_box(v.len());
    });
    h.unwrap().join().unwrap();
    println!("ok");
}
