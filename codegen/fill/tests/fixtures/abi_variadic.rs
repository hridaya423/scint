use std::ffi::CStr;

extern "C" {
    fn snprintf(s: *mut u8, n: usize, fmt: *const u8, ...) -> i32;
}

fn main() {
    let mut buf = [0u8; 64];
    let fmt = b"value=%d\0";
    let n = unsafe { snprintf(buf.as_mut_ptr(), buf.len(), fmt.as_ptr(), 42i32) };
    let text = unsafe { CStr::from_ptr(buf.as_ptr() as *const _) }.to_str().unwrap();
    println!("{} {}", n, text);
}
