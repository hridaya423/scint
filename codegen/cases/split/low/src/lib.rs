//! Refused functions (assembly, AVX) that share private things with functions of ours.
use std::arch::asm;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

static COUNT: AtomicU64 = AtomicU64::new(0);
static TABLE: [fn(u64) -> u64; 3] = [by_assembly, plain, both];
thread_local!(static LOCAL: std::cell::Cell<u64> = const { std::cell::Cell::new(5) });

#[inline]
pub fn by_assembly(x: u64) -> u64 {
    let y: u64;
    unsafe { asm!("lea {y}, [{x} + {x} * 2]", x = in(reg) x, y = out(reg) y) };
    COUNT.fetch_add(1, Relaxed);
    helper(y)
}
#[inline]
fn helper(x: u64) -> u64 {
    LOCAL.with(|l| l.set(l.get() + 1));
    x.wrapping_mul(31) ^ long(x)
}
#[inline(never)]
fn long(x: u64) -> u64 {
    COUNT.fetch_add(100, Relaxed);
    (0..x % 7).fold(x, |a, b| a.rotate_left(5) ^ b)
}
fn plain(x: u64) -> u64 {
    helper(x) + 1
}
fn both(x: u64) -> u64 {
    plain(by_assembly(x)).wrapping_add(generic(&[x, 2, 3]))
}
#[inline]
pub fn generic<T: Copy + Into<u64>>(v: &[T]) -> u64 {
    v.iter().fold(0u64, |a, &b| by_assembly(a ^ b.into()))
}
pub trait Shape {
    fn area(&self) -> u64;
    fn panics(&self, really: bool) -> u64 {
        let mut x = self.area();
        unsafe { asm!("inc {0}", inout(reg) x) };
        let guard = Guard;
        if really {
            panic!("asked {x}");
        }
        drop(guard);
        x
    }
}
struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        COUNT.fetch_add(10_000, Relaxed);
    }
}
pub struct Square(pub u64);
impl Shape for Square {
    fn area(&self) -> u64 {
        by_assembly(self.0) * self.0
    }
}
pub static SHAPES: [&(dyn Shape + Sync); 2] = [&Square(3), &Square(9)];

#[target_feature(enable = "avx2")]
fn sum_avx(v: &[u32]) -> u64 {
    use std::arch::x86_64::*;
    let mut s = _mm256_setzero_si256();
    let (c, r) = v.as_chunks::<8>();
    for c in c {
        s = _mm256_add_epi32(s, unsafe { _mm256_loadu_si256(c.as_ptr().cast()) });
    }
    let mut o = [0u32; 8];
    unsafe { _mm256_storeu_si256(o.as_mut_ptr().cast(), s) };
    COUNT.fetch_add(1_000_000, Relaxed);
    o.iter().chain(r).map(|&x| long(x as u64)).fold(0, u64::wrapping_add)
}
pub fn sum(v: &[u32]) -> u64 {
    if is_x86_feature_detected!("avx2") { unsafe { sum_avx(v) } } else { 0 }
}
pub fn table(k: usize, x: u64) -> u64 {
    TABLE[k % 3](x)
}
pub fn state() -> (u64, u64) {
    (COUNT.load(Relaxed), LOCAL.with(|l| l.get()))
}
std::arch::global_asm!(".globl low_answer", "low_answer: mov eax, 42", "ret");
unsafe extern "C" {
    safe fn low_answer() -> u32;
}
pub fn answer() -> u32 {
    low_answer()
}
pub fn main() {
    let v: Vec<u32> = (0..1003).collect();
    println!("{} {}", sum(&v), answer());
    for k in 0..6 {
        println!("{}", table(k, 1000 + k as u64));
    }
    println!("{} {}", generic(&[1u8, 2, 3]), generic(&[1u32, 2, 3]));
    for s in SHAPES {
        println!("{} {}", s.area(), s.panics(false));
        println!("{:?}", std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.panics(true))).unwrap_err().downcast_ref::<String>());
    }
    println!("{:?}", std::thread::spawn(|| (table(2, 7), state().1)).join().unwrap());
    println!("{:?}", state());
}
