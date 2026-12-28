#[repr(C)]
#[derive(Copy, Clone)]
struct Mixed {
    a: i64,
    b: f64,
}

#[inline(never)]
extern "C" fn consume(m: Mixed) -> f64 {
    m.a as f64 + m.b
}

fn main() {
    println!("mixed {:.1}", consume(Mixed { a: 7, b: 2.5 }));
}
