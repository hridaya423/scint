use std::hint::black_box;
use std::ptr;

#[inline(never)]
fn move_bytes<const N: usize>(data: &mut [u8], src: usize, dst: usize) {
    let base = data.as_mut_ptr();
    unsafe { ptr::copy(base.add(src), base.add(dst), N) }
}

#[inline(never)]
fn copy_bytes<const N: usize>(dst: &mut [u8], src: &[u8]) {
    unsafe { ptr::copy_nonoverlapping(src.as_ptr(), dst.as_mut_ptr(), N) }
}

#[inline(never)]
fn fill<const N: usize>(dst: &mut [u8], byte: u8) {
    unsafe { ptr::write_bytes(dst.as_mut_ptr(), byte, N) }
}

fn exercise<const N: usize>(original: &[u8; 256]) {
    for (src, dst) in [(1, 1), (1, 2), (2, 1), (3, 16), (32, 5), (3, 83)] {
        let mut a = *original;
        move_bytes::<N>(&mut a, src, dst);
        let mut b = [0; 256];
        copy_bytes::<N>(&mut b[dst..], &original[src..]);
        let mut c = *original;
        let byte = black_box(0xc3);
        fill::<N>(&mut c[dst..], byte);
        for i in 0..256 {
            let inside = i >= dst && i < dst + N;
            let x = if inside { original[src + (i - dst)] } else { 0 };
            assert_eq!(a[i], if inside { x } else { original[i] });
            assert_eq!(b[i], x);
            assert_eq!(c[i], if inside { byte } else { original[i] });
        }
    }
}

fn main() {
    let original = black_box(std::array::from_fn(|i| (i * 41 + 17) as u8));
    macro_rules! sizes {
        ($($n:literal),*) => { $(exercise::<$n>(&original);)* };
    }
    sizes!(
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
        24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44,
        45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65,
        71, 72, 73, 80, 88, 96, 104, 112, 119, 120, 121, 127, 128, 129
    );
}
