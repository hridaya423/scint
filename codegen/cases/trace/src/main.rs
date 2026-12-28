mod other;
use other::Work;
use std::hint::black_box;

#[inline(never)]
fn deep<T: Default>(x: u32, by: u32) -> u32 {
    if x == black_box(9) {
        let v: Vec<u32> = Vec::new();
        return v[x as usize];
    }
    if x == black_box(8) {
        None::<u32>.unwrap();
    }
    if x == black_box(7) {
        println!("{}", std::backtrace::Backtrace::force_capture());
    }
    x * by
}
fn main() {
    let w: Box<dyn Work + Send> = Box::new(vec![1, 2, 3]);
    println!("{}", w.work(5));
    for add in [6, 7] {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| w.work(add)));
        println!("{}", r.is_err());
    }
    std::thread::Builder::new().name("t".into()).spawn(move || w.work(8)).unwrap().join().unwrap_err();
}
