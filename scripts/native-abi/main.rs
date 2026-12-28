#[repr(C)]
struct Triple {
    x: f64,
    y: f64,
    z: f64,
}

#[repr(C)]
struct Mixed {
    bits: u64,
    value: f64,
    tag: u32,
}

unsafe extern "C" {
    fn roundtrip(
        callback: extern "C" fn(Mixed, Triple, i8, u16) -> Triple,
        t: Triple,
        a: u64,
        b: f64,
        c: u64,
        d: f64,
        e: i8,
        f: u16,
        g: u64,
        h: f64,
        i: u64,
    ) -> Mixed;
}

extern "C" fn callback(m: Mixed, t: Triple, e: i8, f: u16) -> Triple {
    Triple {
        x: t.x * m.value + f64::from(e),
        y: t.y + f64::from(f) + f64::from(m.tag),
        z: t.z + (m.bits & 255) as f64,
    }
}

#[inline(never)]
fn unwind(count: &std::cell::Cell<usize>) {
    struct Guard<'a>(&'a std::cell::Cell<usize>);
    impl Drop for Guard<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    let _guard = Guard(count);
    panic!("caught");
}

fn main() {
    for n in 0..257_u64 {
        let a = std::hint::black_box(n | (1 << 62));
        let bits = a ^ 55 ^ 333 ^ 999;
        let t = Triple {
            x: 2.0,
            y: 3.5,
            z: 9.0,
        };
        let r = unsafe { roundtrip(callback, t, a, 0.25, 55, 3.5, -73, 60001, 333, 1.5, 999) };
        assert_eq!(r.bits, bits + 9 + (bits & 255));
        assert_eq!(
            r.value,
            11.0 - 73.0 + 3.5 + 60001.0 + f64::from(0xfeed1234u32)
        );
        assert_eq!(r.tag, 0xfeed1234);
    }
    let count = std::cell::Cell::new(0);
    std::panic::set_hook(Box::new(|_| {}));
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unwind(&count))).is_err());
    assert_eq!(count.get(), 1);
    println!("257 ABI calls and unwind passed");
}
