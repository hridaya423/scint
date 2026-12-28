// A program with its own allocator: with LTO every allocation must still go through it, counted and marked.
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box as bb;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
struct Marks;
static N: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
unsafe impl GlobalAlloc for Marks {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 { N[0].fetch_add(1, Relaxed); let p = unsafe { System.alloc(l) }; unsafe { p.write_bytes(0xa5, l.size()) }; p }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) { N[1].fetch_add(1, Relaxed); unsafe { p.write_bytes(0x5a, l.size()); System.dealloc(p, l) } }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 { N[2].fetch_add(1, Relaxed); unsafe { System.alloc_zeroed(l) } }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 { N[3].fetch_add(1, Relaxed); unsafe { System.realloc(p, l, n) } }
}
#[global_allocator]
static A: Marks = Marks;
#[repr(align(128))]
struct Wide([u8; 200]);
fn main() {
    let at = || [0, 1, 2, 3].map(|k| N[k].load(Relaxed));
    let from = at();
    let v: Vec<u8> = bb(Vec::with_capacity(16));
    let raw = unsafe { std::slice::from_raw_parts(v.as_ptr().cast::<std::mem::MaybeUninit<u8>>(), 16) };
    let marked = raw.iter().all(|x| unsafe { x.assume_init() } == 0xa5);
    let z = bb(vec![0u8; 1000]);
    let mut g = vec![1u64]; for n in 0..100 { g.push(bb(n)); }
    let w = bb(Box::new(Wide([3; 200])));
    let aligned = (&raw const *w).addr() % 128 == 0;
    let s: usize = z.iter().map(|x| *x as usize).sum::<usize>() + g.len() + w.0[7] as usize;
    drop((v, z, g, w));
    let to = at();
    println!("{marked} {aligned} {s} {:?}", [0, 1, 2, 3].map(|k| to[k] - from[k]));
}
