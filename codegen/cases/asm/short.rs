#![feature(f16, portable_simd)]

use std::simd::Simd;

macro_rules! vectors {
    ($($name:ident: $t:ty, $n:literal;)*) => {
        $(
            #[cfg(provider)]
            #[inline(never)]
            pub fn $name(a: Simd<$t, $n>, b: Simd<$t, $n>) -> Simd<$t, $n> { a + b }
        )*

        #[cfg(not(provider))]
        fn main() {
            masked();
            for i in 0..47 {
                $(
                    let a = std::hint::black_box(std::array::from_fn(|j| (i + j + 7) as $t));
                    let b = std::hint::black_box(std::array::from_fn(|j| (3 * i + 2 * j + 4) as $t));
                    let c = short::$name(Simd::from_array(a), Simd::from_array(b));
                    assert_eq!(c.to_array(), std::array::from_fn(|j| a[j] + b[j]), stringify!($name));
                )*
            }
        }
    }
}

#[cfg(not(provider))]
fn masked() {
    use std::hint::black_box;
    use std::simd::{Mask, ptr::SimdMutPtr};
    let mut data = [7_u32, 8, 9];
    let base = data.as_mut_ptr();
    let mask = black_box(Mask::from_array([true, false, true, false]));
    let values = black_box(Simd::from_array([10, 20, 30, 40]));
    let addresses = black_box(Simd::from_array([base, std::ptr::null_mut(), base, base.wrapping_sub(1)]));
    unsafe {
        values.scatter_select_ptr(addresses, mask);
        assert_eq!(data, [30, 8, 9]);
        assert_eq!(Simd::gather_select_ptr(addresses.cast_const(), mask, values).to_array(), [30, 20, 30, 40]);
        values.store_select_ptr(base, mask.cast());
        assert_eq!(Simd::load_select_ptr(base, mask.cast(), Simd::splat(1)).to_array(), [10, 1, 30, 1]);
    }
    assert_eq!(data, [10, 8, 30]);
    let bits = black_box(0b11000110101);
    assert_eq!(Mask::<i32, 11>::from_bitmask(bits).to_bitmask(), bits);
}

vectors! {
    byte: u8, 1;
    word: u16, 1;
    dword: u32, 1;
    qword: u64, 1;
    half: f16, 1;
    single: f32, 1;
    double: f64, 1;
    pair: u8, 2;
    four: u8, 4;
    words: u16, 2;
    halves: f16, 2;
    singles: f32, 3;
    doubles: f64, 5;
}
