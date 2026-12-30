//@ compile-flags: -Copt-level=0 -Cdebuginfo=2
use std::hint::black_box;

#[repr(align(65536))]
struct Block([u8; 65536]);

#[inline(never)]
fn check(a: &mut Block, b: &mut Block) {
    for block in [&mut *a, &mut *b] {
        assert_eq!(block.0.as_ptr() as usize % align_of::<Block>(), 0);
    }
    a.0[0] = 1;
    a.0[65535] = 2;
    b.0[0] = 3;
    b.0[65535] = 4;
}

fn main() {
    let mut a = Block([0; 65536]);
    let mut b = Block([0; 65536]);
    check(black_box(&mut a), black_box(&mut b));
    assert_eq!((a.0[0], a.0[65535], b.0[0], b.0[65535]), (1, 2, 3, 4));
}
