#[repr(C)]
#[derive(Clone, Copy)]
struct Three(f32, f32, f32);

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Four(f64, f64, f64, f64);

#[repr(C)]
#[derive(Debug, PartialEq)]
struct Two(u64, u64);

unsafe extern "C" {
    fn rotate(call: extern "C" fn(Three, Four) -> Four, t: Three, f: Four) -> Four;
    fn spilled(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64, t: Three, g: f64, q: Four) -> f64;
    fn words(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64, t: Two, after: u32) -> Two;
    fn extras(tag: u8, first: f64, ...) -> f64;
}

extern "C" fn offset(t: Three, f: Four) -> Four {
    Four(f.0 + t.0 as f64, f.1 + t.1 as f64, f.2 + t.2 as f64, f.3)
}

fn main() {
    let t = Three(0.25, 1.5, 5.0);
    let q = Four(10.0, 20.0, 30.0, 40.0);
    unsafe {
        assert_eq!(rotate(offset, t, q), Four(40.0, 10.25, 21.5, 35.0));
        assert_eq!(spilled(1., 2., 3., 4., 5., 6., t, 7., q), -1138.25);
        assert_eq!(words(1, 2, 3, 4, 5, 6, 7, Two(60, 70), 99), Two(76, 181));
        assert_eq!(extras(255, 1.25, -10i32, 3.75f64, 17u64), 259.5);
    }
}
