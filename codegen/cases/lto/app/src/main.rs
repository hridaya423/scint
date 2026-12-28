struct Told(&'static str);
impl Drop for Told { fn drop(&mut self) { println!("dropped {}", self.0); } }
unsafe extern "C" { fn qsort(p: *mut i32, n: usize, size: usize, f: extern "C" fn(*const i32, *const i32) -> i32); }
extern "C" fn order(a: *const i32, b: *const i32) -> i32 { unsafe { (*a).cmp(&*b) as i32 } }
fn main() {
    println!("{} {}", low::round(3), low::round(4));
    println!("{:?} {}", small::words("a \"b\" c"), small::c_calls(4));
    println!("{} {}", small::may_panic(0), small::may_panic(1));
    let mut v = [3, 1, 2];
    unsafe { qsort(v.as_mut_ptr(), 3, 4, order) };
    println!("{v:?} {}", std::thread::spawn(|| low::mix(1)).join().unwrap());
    let t = Told("outside");
    if std::env::args().count() > 1 {
        std::panic::set_hook(Box::new(|p| println!("panic: {p}")));
        let r = std::panic::catch_unwind(|| { let _t = Told("inside"); small::may_panic(2 + std::env::args().count()) });
        println!("{}", r.is_err());
    }
    drop(t);
}
