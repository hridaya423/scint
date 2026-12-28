//! Prints what it computes. Run by the interpreter of the form and by LLVM's code; the output must be the same.
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};
use std::fmt::{self, Display, Write};
use std::hint::black_box as b;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicPtr, Ordering::*};

/// hashbrown's groups of 16 and core's search for short needles use vectors.
fn vectors() {
    let mut m = std::collections::HashMap::new();
    for i in 0..3000u64 {
        m.insert(i.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40, i);
    }
    for i in (0..3000u64).step_by(3) {
        assert_eq!(m.remove(&(i.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40)), Some(i));
    }
    m.retain(|_, v| *v % 5 != 0);
    for i in 0..500u64 {
        *m.entry(i % 97).or_insert(i) += i;
    }
    let mut all: Vec<_> = m.iter().map(|(k, v)| (*k, *v)).collect();
    all.sort();
    println!("{} {:?} {:?}", all.len(), &all[..5], all.iter().fold(7u64, |s, x| s.wrapping_mul(31).wrapping_add(x.0 ^ x.1)));
    let mut words = std::collections::HashSet::new();
    let text = "the quick brown fox jumps over the lazy dog while the cat sleeps under the old wooden table near the window";
    text.split(' ').for_each(|w| { words.insert(w.to_string()); });
    let mut words: Vec<_> = words.into_iter().collect();
    words.sort();
    println!("{words:?}");
    let long = text.repeat(7);
    for w in ["fox", "window", "tablecloth", "windowthe", "qu", "zebra", "old wooden"] {
        print!("{} {:?} ", long.contains(w), long.find(w));
    }
    println!();
}

fn main() {
    if std::env::args().any(|a| a == "threads") {
        return threads_and_pairs();
    }
    vectors();
    integers();
    wide();
    floats();
    bits();
    small_structs();
    enums();
    text();
    collections();
    traits();
    drops();
    panics();
    atomics();
    slices();
    closures();
}

macro_rules! ints {
    ($($t:ident)*) => { $({
        let all = [0 as $t, 1, 2, 7, 100, $t::MAX, $t::MIN, $t::MAX / 3, $t::MIN / 2 + 5, !5];
        let mut h = 17u128;
        let mut mix = |x: u128| h = h.wrapping_mul(0x1_0000_01b3).wrapping_add(x) ^ (h >> 71);
        for &x in &all {
            for &y in &all {
                let (x, y) = (b(x), b(y));
                mix(x.wrapping_add(y) as u128); mix(x.wrapping_sub(y) as u128); mix(x.wrapping_mul(y) as u128);
                for o in [x.checked_add(y), x.checked_sub(y), x.checked_mul(y), x.checked_div(y), x.checked_rem(y), x.checked_shl(y as u32), x.checked_shr(y as u32), x.checked_pow(y as u32 & 3)] {
                    mix(o.map_or(99, |v| v as u128));
                }
                mix(x.saturating_add(y) as u128); mix(x.saturating_sub(y) as u128); mix(x.saturating_mul(y) as u128);
                mix((x < y) as u128 | ((x <= y) as u128) << 1 | ((x == y) as u128) << 2 | ((x > y) as u128) << 3);
                mix(x.cmp(&y) as i8 as u128); mix(x.min(y) as u128); mix(x.max(y) as u128);
                mix((x & y) as u128); mix((x | y) as u128); mix((x ^ y) as u128);
                mix(x.rotate_left(y as u32 & 255) as u128); mix(x.rotate_right(y as u32 & 255) as u128);
                mix(x.abs_diff(y) as u128); mix(x.wrapping_shl(y as u32) as u128); mix(x.wrapping_shr(y as u32) as u128);
            }
            let x = b(x);
            mix(x.leading_zeros() as u128); mix(x.trailing_zeros() as u128); mix(x.count_ones() as u128);
            mix(x.swap_bytes() as u128); mix(x.reverse_bits() as u128); mix(x as u8 as u128); mix(x as i16 as u128);
            mix(x as i64 as u128); mix(x as u32 as u128); mix((x as f64).to_bits() as u128); mix((x as f32).to_bits() as u128);
            mix((x as f64 * 1.5) as $t as u128); mix((x as f32 * -0.3) as $t as u128);
            mix(x.wrapping_neg() as u128); mix(x.isqrt_or() as u128);
        }
        println!("{} {:x} {} {:?} {:o} {:+}", stringify!($t), h, $t::MIN, $t::MAX, $t::MAX / 2, $t::MAX / 5);
    })* };
}
trait Root { fn isqrt_or(self) -> Self; }
macro_rules! root { ($($t:ident)*) => { $(impl Root for $t { #[allow(unused_comparisons)] fn isqrt_or(self) -> $t { if self < 0 { 3 } else { self.isqrt() } } })* } }
root!(u8 u16 u32 u64 u128 usize i8 i16 i32 i64 i128 isize);

fn integers() {
    ints!(u8 u16 u32 u64 usize i8 i16 i32 i64 isize);
}
fn wide() {
    ints!(u128 i128);
    let f = (1..=33u128).product::<u128>();
    println!("{f} {:?} {}", "340282366920938463463374607431768211455".parse::<u128>(), i128::MIN);
    match b(f) { 8683317618811886495518194401280000000 => println!("33!"), _ => println!("no") }
}
fn floats() {
    let all = [0.0f64, -0.0, 1.0, -1.5, 3.7, 1e300, -1e-300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 2.5, 0.1];
    for x in all {
        let x = b(x);
        println!("{x} {x:?} {x:.3} {x:e} {} {} {} {} {} {}", x.floor(), x.ceil(), x.round(), x.trunc(), x.abs(), x.sqrt());
        println!("{} {} {} {} {}", x as f32, x as i32, x as u8, x.round_ties_even(), x.is_sign_negative());
        for y in all {
            let y = b(y);
            print!("{}{}{}{}{}{} ", (x < y) as u8, (x <= y) as u8, (x == y) as u8, (x != y) as u8, (x > y) as u8, (x >= y) as u8);
            print!("{:?} {} {} {} {} {} ", x.partial_cmp(&y), x + y, x * y, x / y, x % y, x.min(y).max(0.5).copysign(y));
        }
        println!();
    }
    println!("{:?} {:?} {:?}", "3.14159".parse::<f64>(), "1e400".parse::<f32>(), "x".parse::<f64>());
}
fn bits() {
    let mut x = 0x9e3779b97f4a7c15u64;
    for k in 0..200u32 {
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        let (a, c) = (x as u32, (x >> 32) as i32);
        if k % 40 == 0 {
            println!("{} {} {} {} {}", a.leading_zeros(), c.trailing_zeros(), a.rotate_left(k), c >> (k % 32), (x as i128 * c as i128) >> (k % 128));
        }
    }
    println!("{x:#018x}");
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
struct S3([u8; 3]);
#[derive(Clone, Copy, Debug, PartialEq, Default)]
struct Mixed { a: u8, b: f32, c: u16 }
#[derive(Clone, Copy, Debug, PartialEq, Default)]
struct Big { a: [u64; 5], b: u8 }
#[inline(never)] fn s3(x: S3) -> S3 { S3([x.0[2], x.0[0], x.0[1]]) }
#[inline(never)] fn s5(x: [u8; 5]) -> [u8; 5] { [x[4], x[3], x[2], x[1], x[0]] }
#[inline(never)] fn s7(x: (u32, u8)) -> (u8, u32) { (x.1, x.0) }
#[inline(never)] fn mixed(x: Mixed, y: bool) -> Mixed { Mixed { a: x.a + y as u8, b: x.b * 2.0, c: !x.c } }
#[inline(never)] fn big(mut x: Big, k: usize) -> Big { x.a[k] += 1; x.b = k as u8; x }
extern "C" fn c_big(x: Big, y: Mixed, z: (f64, u32), w: i128) -> Mixed { Mixed { a: x.b, b: y.b + z.0 as f32, c: w as u16 + z.1 as u16 } }
#[repr(C)] #[derive(Clone, Copy, Debug)] struct C12([u32; 3]);
#[repr(C)] #[derive(Clone, Copy, Debug)] struct Cfi { a: f32, b: f32, c: u16 }
extern "C" fn c_pair(x: (f64, f64), y: C12, z: Cfi, w: S3) -> (f64, i64) { (x.0 - x.1 + z.a as f64 / z.b as f64, y.0[1] as i64 + z.c as i64 + w.0[2] as i64) }
extern "C" fn c_12(y: C12, x: Cfi) -> C12 { C12([y.0[2], y.0[0] + x.c as u32, y.0[1]]) }
fn small_structs() {
    println!("{:?} {:?} {:?}", s3(b(S3([1, 2, 3]))), s5(b([1, 2, 3, 4, 5])), s7(b((70000, 9))));
    println!("{:?}", mixed(b(Mixed { a: 1, b: 2.5, c: 3 }), b(true)));
    let x = big(b(Big { a: [1, 2, 3, 4, 5], b: 0 }), b(3));
    println!("{x:?} {}", x == big(x, 0));
    println!("{:?}", c_big(x, b(Mixed { a: 1, b: 2.5, c: 3 }), b((4.5, 6)), b(-7)));
    println!("{:?}", c_pair(b((1.5, 0.25)), C12([1, b(2), 3]), b(Cfi { a: 1.0, b: 4.0, c: 9 }), b(S3([4, 5, 6]))));
    println!("{:?}", c_12(C12([1, b(2), 3]), b(Cfi { a: 1.0, b: 4.0, c: 9 })));
    let f: extern "C" fn(C12, Cfi) -> C12 = b(c_12);
    println!("{:?}", f(C12([7, 8, 9]), Cfi { a: 0.0, b: 0.0, c: 1 }));
}
#[derive(Clone, Debug, PartialEq, PartialOrd)]
enum Tree { Leaf, Num(i64), Text(String), Pair(Box<Tree>, Box<Tree>), Opt(Option<Option<bool>>, char) }
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(i16)]
enum Tag { A = -300, B = 5, C = 1000 }
fn weight(t: &Tree) -> u64 {
    match t {
        Tree::Leaf => 1,
        Tree::Num(n @ -5..=5) => 2 + n.unsigned_abs(),
        Tree::Num(n) => n.unsigned_abs(),
        Tree::Text(s) => s.len() as u64 * 10,
        Tree::Pair(a, c) => weight(a) * 3 + weight(c),
        Tree::Opt(o, c) => *c as u64 + match o { None => 100, Some(None) => 200, Some(Some(true)) => 300, Some(Some(false)) => 400 },
    }
}
fn enums() {
    let mut t = Tree::Leaf;
    for k in 0..12i64 {
        let n = match k % 5 {
            0 => Tree::Num(k * k - 10),
            1 => Tree::Text(format!("t{k}")),
            2 => Tree::Opt([None, Some(None), Some(Some(true)), Some(Some(false))][k as usize % 4], char::from_u32(0x1f600 + k as u32).unwrap()),
            _ => Tree::Leaf,
        };
        t = Tree::Pair(Box::new(t), Box::new(n));
    }
    println!("{} {t:?}", weight(&t));
    println!("{} {:?}", t.clone() == t, t.partial_cmp(&Tree::Num(3)));
    let mut tags = [Tag::C, Tag::A, Tag::B];
    tags.sort();
    println!("{tags:?} {:?} {}", tags.map(|t| t as i16 as i64), std::mem::size_of::<Option<Tag>>());
    let r: Result<u8, std::num::ParseIntError> = "300".parse();
    println!("{r:?} {:?} {:?}", "12".parse::<u8>(), "".parse::<i32>());
}
struct Table<'a>(&'a [(&'a str, f32)]);
impl Display for Table<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (n, v) in self.0 { write!(f, "[{n:>8}|{v:<8.2}|{:^7}]", n.len())?; }
        f.write_char('.')
    }
}
fn text() {
    let s = "Zwölf Boxkämpfer jagen Viktor quer über den großen Sylter Deich, 1234567890 😀";
    println!("{} {} {}", s.to_uppercase(), s.to_lowercase(), s.chars().rev().collect::<String>());
    println!("{:?}", s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::len).collect::<Vec<_>>());
    println!("{:?} {:?} {:?}", s.find("jagen"), s.rfind('e'), s.replace("e", "(e)"));
    println!("{:?} {}", s.char_indices().filter(|c| c.1.is_ascii_digit()).map(|c| c.0).sum::<usize>(), s.bytes().fold(0u32, |a, x| a.wrapping_mul(31) + x as u32));
    println!("{}", Table(&[("a", 1.0), ("longer", -2.345), ("ß", 1e6)]));
    println!("{:?} {:?}", String::from_utf8(vec![0xff, 65]), String::from_utf8_lossy(&[65, 0xf0, 0x9f, 66]));
    println!("{:?}", "a=1;b=2;;c".split(';').map(|p| p.split_once('=')).collect::<Vec<_>>());
    println!("{:?} {:?}", "\t tab\\\"\u{7f}é", 'ß'.to_uppercase().collect::<String>());
    let mut o = String::new();
    for (k, l) in "one\ntwo\r\nthree".lines().enumerate() { let _ = write!(o, "{k}:{l},"); }
    println!("{o} {:08.3} {:#b} {:#X} {:5}| {:<5}| {:^5}| {:>+5}", 3.14159, 10, 255, 42, 42, 42, 42);
}
fn collections() {
    let mut m = BTreeMap::new();
    let mut x = 12345u32;
    for k in 0..500 { x = x.wrapping_mul(1103515245).wrapping_add(12345); *m.entry(x % 97).or_insert(0u64) += k; }
    for k in (0..97).step_by(3) { m.remove(&k); }
    println!("{} {:?} {:?}", m.len(), m.range(10..20).collect::<Vec<_>>(), m.iter().next_back());
    let s: BTreeSet<_> = m.values().map(|v| v % 10).collect();
    println!("{s:?}");
    let mut h: BinaryHeap<_> = m.keys().copied().collect();
    println!("{:?} {:?}", h.pop(), h.pop());
    let mut d: VecDeque<i32> = (0..10).collect();
    d.rotate_left(3); d.push_front(-1); d.pop_back();
    println!("{d:?}");
    let mut v: Vec<(u32, String)> = m.keys().map(|k| (k * 7919 % 101, format!("{k}"))).collect();
    v.sort(); println!("{:?}", &v[..5]);
    v.sort_unstable_by(|a, c| c.1.cmp(&a.1)); println!("{:?}", &v[..5]);
    v.dedup_by_key(|e| e.0 / 10); v.retain(|e| e.0 % 2 == 0); v.truncate(9); println!("{v:?}");
    let mut n: Vec<u32> = (0..300).map(|k| k * 7919 % 1009).collect();
    n.sort_unstable(); println!("{:?} {:?} {}", n.binary_search(&500), n.iter().max(), n.windows(2).all(|w| w[0] <= w[1]));
    println!("{:?}", n.chunks(100).map(|c| c.iter().sum::<u32>()).collect::<Vec<_>>());
}
trait Shape { fn area(&self) -> f64; fn name(&self) -> String { format!("shape {}", self.area()) } }
struct Square(f64);
struct Circle { r: f64 }
impl Shape for Square { fn area(&self) -> f64 { self.0 * self.0 } }
impl Shape for Circle { fn area(&self) -> f64 { 3.0 * self.r * self.r } fn name(&self) -> String { "circle".into() } }
impl Drop for Circle { fn drop(&mut self) { println!("drop circle {}", self.r); } }
fn traits() {
    let all: Vec<Box<dyn Shape>> = vec![Box::new(Square(2.0)), Box::new(Circle { r: 1.5 }), Box::new(Square(0.5))];
    println!("{} {:?}", all.iter().map(|s| s.area()).sum::<f64>(), all.iter().map(|s| s.name()).collect::<Vec<_>>());
    let r: Rc<dyn Shape> = Rc::new(Circle { r: 9.0 });
    let q = r.clone();
    drop(r);
    println!("{} {}", q.name(), Rc::strong_count(&q));
    let a: Box<dyn std::any::Any> = Box::new(5u16);
    println!("{:?} {:?}", a.downcast_ref::<u16>(), a.downcast_ref::<u32>());
}
struct Loud<'a>(&'a RefCell<Vec<u32>>, u32);
impl Drop for Loud<'_> { fn drop(&mut self) { self.0.borrow_mut().push(self.1); } }
fn drops() {
    let log = RefCell::new(vec![]);
    for k in 0..6 {
        let _a = Loud(&log, k);
        let c = Loud(&log, k + 10);
        if k == 1 { continue }
        if k == 4 { drop(c); break }
        let moved = if k % 2 == 0 { Some(c) } else { None };
        let _v = vec![Loud(&log, k + 20), Loud(&log, k + 30)];
        drop(moved);
    }
    println!("{:?}", log.borrow());
}
#[inline(never)] fn may_fail(k: u32, l: &RefCell<Vec<u32>>) -> u32 {
    let _x = Loud(l, k);
    let _y = [Loud(l, k + 1), Loud(l, k + 2)];
    if k == 3 { resume_unwind(Box::new(format!("three {k}"))) }
    if k == 5 { resume_unwind(Box::new(5u8)) }
    k * 2
}
fn panics() {
    let log = RefCell::new(vec![]);
    for k in 0..7 {
        match catch_unwind(AssertUnwindSafe(|| { let _o = Loud(&log, 100 + k); may_fail(k, &log) + 1 })) {
            Ok(v) => println!("ok {v}"),
            Err(e) => println!("caught {:?} {:?}", e.downcast_ref::<String>(), e.downcast_ref::<u8>()),
        }
    }
    println!("{:?}", log.borrow());
}
fn atomics() {
    let (a, c, d) = (AtomicU8::new(250), AtomicU32::new(7), AtomicU64::new(1 << 40));
    println!("{} {} {}", a.fetch_add(10, SeqCst), c.fetch_max(9, Relaxed), d.fetch_xor(3, AcqRel));
    println!("{:?} {:?} {}", c.compare_exchange(9, 1, SeqCst, Relaxed), c.compare_exchange(9, 2, AcqRel, Acquire), c.swap(4, Release));
    let f = AtomicBool::new(true);
    println!("{} {} {}", f.fetch_and(false, SeqCst), f.fetch_or(true, SeqCst), f.load(Acquire));
    let (mut x, mut y) = (1, 2);
    let p = AtomicPtr::new(&mut x);
    println!("{}", unsafe { *p.swap(&mut y, SeqCst) + *p.load(SeqCst) });
    println!("{:?} {:?} {:?}", a, c.fetch_update(SeqCst, SeqCst, |v| v.checked_sub(5)), d);
    thread_local!(static T: Cell<u32> = const { Cell::new(4) });
    T.set(T.get() + 1);
    println!("{}", T.get());
}
fn slices() {
    let mut a = [[0u16; 7]; 5];
    for i in 0..5 { for j in 0..7 { a[i][j] = (i * 10 + j) as u16; } }
    a.swap(1, 3); a[2].reverse(); a[4].copy_within(1..4, 3); a[0].fill(9);
    println!("{a:?} {}", a[b(4)] == a[b(4)]);
    let (l, r) = a.split_at_mut(2);
    std::mem::swap(&mut l[0], &mut r[2]);
    println!("{:?} {:?}", a.concat().iter().rposition(|&v| v == 9), a[0] < a[1]);
    let s = b([3u8; 40]);
    println!("{} {} {:?}", s == [3; 40], s[..17] == [3; 16][..], s.iter().zip(1..41).map(|(x, y)| *x as i32 * y).rev().take(3).collect::<Vec<_>>());
    println!("{:?} {:?}", a.get(b(9)), a[1].get(2..5));
    let z = [(); 3]; println!("{} {:?}", z.len(), [String::new(), "x".repeat(3)]);
}
fn closures() {
    let mut n = 0;
    let mut add = |k: i32| { n += k; n };
    add(3); add(4);
    let fs: Vec<Box<dyn Fn(i32) -> i32>> = (1..4).map(|k| Box::new(move |x| x * k + n) as Box<dyn Fn(i32) -> i32>).collect();
    println!("{n} {:?}", fs.iter().map(|f| f(10)).collect::<Vec<_>>());
    let f: fn(&str) -> usize = b(str::len);
    println!("{} {:?}", f("four"), (1..=4).flat_map(|k| (0..k).map(move |j| k * j)).filter(|v| v % 2 == 0).collect::<Vec<_>>());
    fn fib(n: u32) -> u64 { if n < 2 { n as u64 } else { fib(n - 1) + fib(n - 2) } }
    println!("{}", fib(b(18)));
}

/// Two faults that ripgrep's tests found: a truth value out of a returned pair, turned round; and a caught panic on a thread, where
/// only the tables can tell that somebody catches.
fn threads_and_pairs() {
    #[inline(never)]
    fn both(x: u64) -> (bool, bool) {
        (x & 1 == 1, x & 2 == 2)
    }
    for x in 0..4 {
        let (a, b) = both(std::hint::black_box(x));
        println!("{x}: {}", if a && !b { "only a" } else if !a { "not a" } else { "both" });
    }
    std::panic::set_hook(Box::new(|_| {}));
    let r = std::thread::spawn(|| {
        let v = vec![String::from("dropped on the way")];
        v[std::hint::black_box(3)].len()
    });
    println!("thread caught: {}", r.join().is_err());
    thread_local!(static COUNT: std::cell::Cell<u32> = const { std::cell::Cell::new(7) });
    COUNT.set(COUNT.get() + 1);
    let other = std::thread::spawn(|| COUNT.get()).join().unwrap();
    println!("own copies: {} {other}", COUNT.get());
}
