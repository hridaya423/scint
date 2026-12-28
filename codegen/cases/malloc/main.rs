use std::alloc::*;
#[repr(align(64))] #[derive(Clone, Debug)] struct Wide(u8);
#[cfg(feature = "own")]
struct Counts;
#[cfg(feature = "own")]
static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(feature = "own")]
unsafe impl GlobalAlloc for Counts {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 { CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed); unsafe { System.alloc(l) } }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) { CALLS.fetch_add(1 << 32, std::sync::atomic::Ordering::Relaxed); unsafe { System.dealloc(p, l) } }
}
#[cfg(feature = "own")]
#[global_allocator]
static OWN: Counts = Counts;
fn main() {
    let mut all = 0u64;
    let n = std::env::args().count();
    for k in 0..300_000u64 { let v = Box::new(k + n as u64); all = all.wrapping_add(**std::hint::black_box(&v)); }
    for k in 0..30_000u64 { let mut v = vec![]; for j in 0..20 { v.push(k ^ j); } all = all.wrapping_add(std::hint::black_box(&v)[7]); }
    let w: Vec<Box<Wide>> = (0..100).map(|k| Box::new(Wide(k))).collect();
    assert!(w.iter().all(|w| (&**w as *const Wide as usize) % 64 == 0));
    let mut big = vec![Wide(3)]; for k in 0..50 { big.push(Wide(k)); } assert!(big.as_ptr() as usize % 64 == 0); all += big.iter().map(|w| w.0 as u64).sum::<u64>();
    for size in 1..200usize { for align in [1, 2, 4, 8, 16, 32, 64, 4096] { unsafe {
        let l = Layout::from_size_align(std::hint::black_box(size), std::hint::black_box(align)).unwrap();
        let p = alloc_zeroed(l); assert!(p as usize % align == 0 && (0..size).all(|i| *p.add(i) == 0));
        for i in 0..size { *p.add(i) = i as u8; }
        let q = realloc(p, l, size * 3); assert!(q as usize % align == 0 && (0..size).all(|i| *q.add(i) == i as u8));
        let l3 = Layout::from_size_align(size * 3, align).unwrap(); let q = realloc(q, l3, size / 2 + 1); assert!(q as usize % align == 0 && (0..size / 2 + 1).all(|i| *q.add(i) == i as u8 || i >= size));
        dealloc(q, Layout::from_size_align(size / 2 + 1, align).unwrap());
        let p = alloc(l); assert!(p as usize % align == 0); dealloc(p, l);
    } } }
    let z = vec![0u8; 1 << 20]; all += z.iter().map(|b| *b as u64).sum::<u64>();
    #[cfg(feature = "own")]
    println!("{:x}", CALLS.load(std::sync::atomic::Ordering::Relaxed));
    println!("{all}");
}
