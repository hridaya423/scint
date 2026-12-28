use a::Say;
unsafe extern "C" {
    static environ: *const *const u8;
    fn toupper(c: i32) -> i32;
    fn dlopen(name: *const i8, flags: i32) -> *mut u8;
    fn dlsym(library: *mut u8, name: *const i8) -> *mut u8;
}
fn main() {
    println!("{} {}", a::next(), a::PLAIN.with(|t| t.get()));
    a::ZERO.set(a::ZERO.get() + 3);
    a::LAZY.with_borrow_mut(|v| v.push("second".into()));
    let other = std::thread::spawn(|| (a::next(), a::ZERO.get(), a::LAZY.with_borrow(|v| v.len()))).join().unwrap();
    println!("{} {:?} {other:?}", a::ZERO.get(), a::LAZY.take());
    println!("{} {}", a::TABLE[0](m::seven!(4)), a::TABLE[1](1));
    unsafe {
        a::COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        println!("{:?} {} {}", a::COUNT, !environ.is_null(), toupper(97));
    }
    println!("{}", (&3u32 as &dyn Say).say());
    println!("{:?}", std::panic::catch_unwind(|| [1, 2][std::hint::black_box(5)]).is_err());
    #[cfg(feature = "d")]
    println!("{} {} {}", d::add(1), d::SHARED.get(), d::text([1, 2]));
    let name = std::ffi::CString::new(std::env::args().nth(1).unwrap()).unwrap();
    unsafe {
        let library = dlopen(name.as_ptr(), 2);
        assert!(!library.is_null(), "the cdylib does not load");
        let next: extern "C" fn(i32) -> i32 = std::mem::transmute(dlsym(library, c"c_next".as_ptr()));
        println!("{} {} {:?}", next(1), next(1), *dlsym(library, c"c_table".as_ptr()).cast::<[u8; 3]>());
    }
}
