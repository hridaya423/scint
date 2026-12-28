// Structs that are built in pieces and copied, and values with ranges: what stock accepts must print the same.
use std::cmp::Ordering;
use std::hint::black_box as bb;
use std::mem::{ManuallyDrop, MaybeUninit, transmute};
use std::num::{NonZeroI8, NonZeroU16, NonZeroU64};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

static DROPS: AtomicU32 = AtomicU32::new(0);
#[derive(Clone, Debug, PartialEq)]
struct Loud(u32);
impl Drop for Loud {
    fn drop(&mut self) {
        DROPS.store(DROPS.load(Relaxed).wrapping_mul(7).wrapping_add(self.0), Relaxed);
    }
}

// Padding between and behind the fields.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
struct Gaps { a: u8, b: u32, c: u8, d: u64, e: u16 }
#[inline(never)]
fn gaps(v: &mut Vec<Gaps>, n: u64) {
    let mut g = Gaps { a: n as u8, b: n as u32 * 3, c: 9, d: !n, e: 77 };
    if n % 3 == 0 { g.c = 1; }
    v.push(g);
    g.d = 5;
    v.push(g);
}

// One place seen as two types, written through one and read through the other, whole and in parts.
#[derive(Clone, Copy)]
#[repr(C)]
union Both { whole: [u64; 3], parts: [u16; 12], bytes: [u8; 24] }
#[inline(never)]
fn unions(out: &mut [Both; 2], n: u64, k: usize) -> u64 {
    let mut u = Both { whole: [n, n + 1, n + 2] };
    unsafe {
        u.parts[k % 12] = 0xabcd;
        out[0] = u;
        u.bytes[(k + 5) % 24] = 0x11;
        out[1] = u;
        out[0].whole[k % 3] ^ out[1].whole[(k + 1) % 3]
    }
}

// Never written on one way, and not read on that way.
#[inline(never)]
fn maybe(to: &mut MaybeUninit<[u64; 4]>, n: u64, all: bool) -> u64 {
    let mut m: MaybeUninit<[u64; 4]> = MaybeUninit::uninit();
    let p = m.as_mut_ptr() as *mut u64;
    unsafe {
        p.write(n);
        p.add(2).write(n * 2);
        if all { p.add(1).write(3); p.add(3).write(4); }
        *to = m;
        let q = to.as_ptr() as *const u64;
        q.read() + q.add(2).read() + if all { q.add(1).read() * q.add(3).read() } else { 0 }
    }
}
// Bytes copied as MaybeUninit keep what was written, also where a struct would have padding.
#[inline(never)]
fn raw_padding(n: u8) -> [u8; 32] {
    let mut a = [MaybeUninit::<u8>::new(n); 32];
    a[2] = MaybeUninit::new(n ^ 0xff);
    let b: MaybeUninit<Gaps> = unsafe { std::mem::transmute_copy(&a) };
    let _ = bb(&b);
    unsafe { transmute(bb(a)) }
}

struct Three { a: Loud, b: Loud, c: Loud, n: u64 }
#[inline(never)]
fn moved(t: Three, how: u8) -> (Option<Loud>, u64) {
    let Three { a, n, .. } = Three { n: t.n + 1, a: Loud(t.a.0 + 1), b: t.b.clone(), c: t.c.clone() };
    match how { 0 => (Some(a), n), 1 => { drop(a); (None, n) } _ => (Some(t.b.clone()), n + 1) }
}
#[inline(never)]
fn made(n: u32, bad: u32) -> Loud {
    if n == bad { panic!("no {n}") }
    Loud(n)
}
// The struct is only half there when the panic comes, and what was there before stays as it was.
#[inline(never)]
fn halfway(keep: &mut Three, bad: u32) {
    *keep = Three { a: made(1, bad), b: made(2, bad), c: made(3, bad), n: bad as u64 };
}
#[inline(never)]
fn grows(v: &mut Vec<Three>, bad: u32) {
    v.push(Three { a: made(4, bad), b: made(5, bad), c: made(6, bad), n: v.len() as u64 });
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(i8)]
enum Around { Less = -2, Zero = 0, More = 3 }
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(u16)]
enum Far { A = 1, B = 500, C = 65535 }
#[derive(Clone, Copy, Debug, PartialEq)]
enum Nest { X(bool), Y(Option<bool>), Z(Option<Option<Ordering>>), W }
#[inline(never)]
fn around(a: Around) -> i32 { let n = a as i8 as i32; if n < 0 { n * 10 } else if n > 2 { n + 100 } else { 7 } }
#[inline(never)]
fn pick_around(n: u8) -> Around { match n { 0 => Around::Less, 1 => Around::Zero, _ => Around::More } }
#[derive(Clone, Copy)]
#[repr(u8)]
enum Up { A = 1, B = 2, C = 3 }
#[inline(never)]
fn pick_up(n: u8) -> Up { match n { 0 => Up::A, 1 => Up::B, _ => Up::C } }
#[inline(never)]
fn find(v: &[u8], n: u8) -> Option<&u8> { v.iter().find(|x| **x == n) }
#[inline(never)]
fn results(v: &[u8], n: u8) -> i32 { (if pick_around(n) as i8 > 2 { 40 } else { 2 }) + (if pick_up(n) as u8 > 2 { 1000 } else { 0 }) + if find(v, n).is_none() { 100 } else { 0 } }
#[inline(never)]
fn negative(v: &[()]) -> bool { (v.len() as isize) < 0 }
#[inline(never)]
fn far(f: Far, g: Option<Far>) -> u32 { (f as u16 as u32) * 2 + g.map_or(1, |g| g as u32) + (g == Some(f)) as u32 }
#[inline(never)]
fn order(o: Ordering, p: Option<Ordering>) -> i32 { (o as i32) * 3 + p.map_or(50, |p| p as i32) + (o != Ordering::Less) as i32 }
#[inline(never)]
fn nest(n: Nest) -> u32 { match n { Nest::X(b) => b as u32, Nest::Y(None) => 2, Nest::Y(Some(b)) => 3 + b as u32, Nest::Z(None) => 5, Nest::Z(Some(None)) => 6, Nest::Z(Some(Some(o))) => (8 + o as i32) as u32, Nest::W => 10 } }
#[inline(never)]
fn give(n: u8) -> Nest { [Nest::X(false), Nest::X(true), Nest::Y(None), Nest::Y(Some(true)), Nest::Z(None), Nest::Z(Some(None)), Nest::Z(Some(Some(Ordering::Less))), Nest::W][n as usize % 8] }
#[inline(never)]
fn truth(b: bool, c: Option<bool>) -> u32 { let x: u8 = unsafe { transmute(b) }; x as u32 * 100 + c.map_or(9, |c| c as u32) + (b as u32 ^ 1) }
#[inline(never)]
extern "C" fn c_truth(b: bool, n: i32) -> bool { b == (n > 3) }
#[inline(never)]
fn letter(c: char, d: Option<char>) -> u32 { (c as u32).wrapping_add(d.map_or(0x11_0000, |d| d as u32)) + (c > '\u{d7ff}') as u32 }
#[inline(never)]
fn to_letter(n: u32) -> char { unsafe { char::from_u32_unchecked(n) } }
#[inline(never)]
fn to_truth(n: u8) -> bool { unsafe { transmute::<u8, bool>(n & 1) } }
#[inline(never)]
fn never_zero(a: NonZeroU64, b: Option<NonZeroI8>, c: Option<NonZeroU16>) -> i64 { a.get().leading_zeros() as i64 + b.map_or(1000, |b| b.get() as i64) + c.map_or(-5, |c| c.get() as i64) }
#[inline(never)]
fn lengths(a: &[()], b: &[[u64; 5]], c: &str) -> usize { a.len().wrapping_add(1) ^ b.len() ^ c.len() << 3 }
// Two types through one pointer to a function: rustc calls them compatible.
#[inline(never)]
fn plain(n: u64) -> u64 { if n == 0 { 11 } else { n } }
#[inline(never)]
fn strict(n: Option<NonZeroU64>) -> u64 { n.map_or(12, |n| n.get()) }

#[inline(never)]
fn swap(v: &mut [Gaps; 3], i: usize, j: usize) { let t = v[i]; v[i] = v[j]; v[j] = t; }
#[inline(never)]
fn itself(g: &mut Gaps, k: bool) { let mut t = *g; t.a += 1; let u = if k { t } else { *g }; g.d = 8; *g = u; }
#[inline(never)]
fn once(x: &[u8], y: u8) -> (usize, u8) { let mut n = 0; let mut last = 0; for (a, b) in x.iter().filter(|a| **a != 7).zip([y]) { n += (*a == b) as usize + 1; last = *a; } (n, last) }

fn main() {
    std::panic::set_hook(Box::new(|p| println!("{p}")));
    let mut v = vec![];
    (0..5).for_each(|n| gaps(&mut v, bb(n)));
    println!("{v:?}");
    let mut two = [Both { whole: [0; 3] }; 2];
    for k in 0..14 { let x = unions(&mut two, bb(0x0123_4567_89ab_cdef), bb(k)); println!("{x:x} {:x?} {:x?}", unsafe { two[0].bytes }, unsafe { two[1].parts }); }
    let mut m = MaybeUninit::new([90; 4]);
    println!("{} {}", maybe(&mut m, bb(5), bb(false)), maybe(&mut m, bb(6), bb(true)));
    println!("{:?} {:?}", raw_padding(bb(3)), unsafe { m.assume_init() });
    for how in 0..3 { let r = moved(Three { a: Loud(1), b: Loud(2), c: Loud(3), n: 4 }, bb(how)); println!("{r:?}"); drop(r); println!("{}", DROPS.load(Relaxed)); }
    let mut keep = Three { a: Loud(11), b: Loud(12), c: Loud(13), n: 14 };
    let mut list = vec![];
    for bad in 0..8 {
        let r = catch_unwind(AssertUnwindSafe(|| { halfway(&mut keep, bb(bad)); grows(&mut list, bb(bad)); }));
        println!("{} {} {} {} {} {} {}", r.is_ok(), keep.a.0, keep.b.0, keep.c.0, keep.n, list.len(), DROPS.load(Relaxed));
    }
    println!("{:?}", list.iter().map(|t| (t.a.0, t.b.0, t.c.0, t.n)).collect::<Vec<_>>());
    let _still = ManuallyDrop::new(keep);
    for a in [Around::Less, Around::Zero, Around::More] { println!("{}", around(bb(a))); }
    for n in [-2i8, 0, 3] { println!("{:?}", bb(unsafe { transmute::<i8, Around>(bb(n)) })); }
    for n in 0..4 { println!("{}", results(bb(&[1, 3]), bb(n))); }
    for f in [Far::A, Far::B, Far::C] { for g in [None, Some(Far::A), Some(Far::C)] { println!("{}", far(bb(f), bb(g))); } }
    for o in [Ordering::Less, Ordering::Equal, Ordering::Greater] { for p in [None, Some(Ordering::Less), Some(Ordering::Greater)] { println!("{}", order(bb(o), bb(p))); } }
    for n in 0..8 { let x = give(bb(n)); println!("{x:?} {}", nest(x)); }
    for b in [false, true] { for c in [None, Some(false), Some(true)] { println!("{} {} {}", truth(bb(b), bb(c)), c_truth(bb(b), bb(2)), c_truth(bb(b), bb(9))); } }
    for n in 0..6u8 { println!("{}", truth(to_truth(bb(n)), Some(to_truth(bb(n / 2))))); }
    for c in ['\0', 'a', '\u{d7ff}', '\u{e000}', '\u{10ffff}'] { println!("{} {}", letter(bb(c), bb(None)), letter(to_letter(bb(c as u32)), bb(Some(c)))); }
    for a in [1, 1 << 40, u64::MAX] { println!("{} {}", never_zero(NonZeroU64::new(bb(a)).unwrap(), NonZeroI8::new(bb(-128)), None), never_zero(NonZeroU64::new(bb(a)).unwrap(), None, NonZeroU16::new(bb(65535)))); }
    let units = vec![(); usize::MAX];
    println!("{} {}", lengths(bb(&units), bb(&[[0; 5]; 4]), bb("four")), lengths(bb(&[]), bb(&[]), bb("")));
    println!("{} {}", negative(bb(&units)), negative(bb(&[])));
    let f: fn(u64) -> u64 = unsafe { transmute(strict as fn(Option<NonZeroU64>) -> u64) };
    let g: fn(Option<NonZeroU64>) -> u64 = unsafe { transmute(plain as fn(u64) -> u64) };
    for n in [0, 1, u64::MAX] { println!("{} {}", bb(f)(bb(n)), bb(g)(NonZeroU64::new(bb(n)))); }
    let mut three = [v[0], v[2], v[4]];
    swap(&mut three, bb(0), bb(2)); swap(&mut three, bb(1), bb(1));
    itself(&mut three[0], bb(true)); itself(&mut three[1], bb(false));
    println!("{three:?} {:?} {:?} {:?}", once(bb(&[7, 7, 3, 4]), bb(3)), once(bb(&[7, 7]), bb(3)), once(bb(&[]), bb(3)));
    drop(list);
    println!("{}", DROPS.load(Relaxed));
}
