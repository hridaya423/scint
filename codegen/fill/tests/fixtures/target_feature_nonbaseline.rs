#[inline(never)]
#[target_feature(enable = "bti")]
pub unsafe fn bti_scalar(a: i32, b: i32) -> i32 {
    a.wrapping_mul(3).wrapping_add(b)
}
