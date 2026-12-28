#[repr(C)]
#[derive(Copy, Clone)]
struct V2 {
    x: f32,
    y: f32,
}

#[inline(never)]
extern "C" fn make(x: f32, y: f32) -> V2 {
    V2 { x: x + 1.0, y: y + 2.0 }
}

#[inline(never)]
extern "C" fn sum(v: V2) -> f32 {
    v.x + v.y
}

fn main() {
    let v = make(1.5, 2.5);
    println!("hfa {:.2} {:.2} {:.2}", v.x, v.y, sum(v));
}
