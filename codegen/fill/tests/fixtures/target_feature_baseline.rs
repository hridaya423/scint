#[inline(never)]
#[target_feature(enable = "aes")]
unsafe fn aes_scalar(a: u32, b: u32) -> u32 {
    a.wrapping_mul(5).wrapping_add(b)
}

#[inline(never)]
#[target_feature(enable = "crc")]
unsafe fn crc_scalar(a: u32, b: u32) -> u32 {
    a.wrapping_mul(7).wrapping_add(b)
}

#[inline(never)]
#[target_feature(enable = "lse")]
unsafe fn lse_scalar(a: u32, b: u32) -> u32 {
    a.wrapping_mul(11).wrapping_add(b)
}

#[inline(never)]
#[target_feature(enable = "sha2")]
unsafe fn sha2_scalar(a: u32, b: u32) -> u32 {
    a.wrapping_mul(13).wrapping_add(b)
}

#[inline(never)]
#[target_feature(enable = "dotprod")]
unsafe fn dotprod_scalar(a: u32, b: u32) -> u32 {
    a.wrapping_mul(17).wrapping_add(b)
}

fn main() {
    let value = unsafe {
        aes_scalar(2, 3)
            .wrapping_add(crc_scalar(2, 3))
            .wrapping_add(lse_scalar(2, 3))
            .wrapping_add(sha2_scalar(2, 3))
            .wrapping_add(dotprod_scalar(2, 3))
    };
    println!("baseline {value}");
}
