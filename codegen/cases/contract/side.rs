//! One side. Compiled twice, by two compilers: each gives its functions to the other and calls the other's.
#![feature(f16, f128)]
#![allow(improper_ctypes_definitions)]
use kinds::*; use std::cmp::Ordering; use std::num::NonZeroU8; use std::hint::black_box as hide; use std::cell::Cell; use std::mem::transmute;
#[inline(always)] fn mix(x: u64) -> u64 { x.wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(23) }
fn take<T: Kind>(t: T) -> u64 { t.see() }
fn give<T: Kind>(x: u64) -> T { T::make(mix(x)) }
fn take_first<T: Kind>(p: P<T, u32>) -> u64 { p.0.see() ^ (p.1 as u64) << 20 }
fn take_second<T: Kind>(p: P<u32, T>) -> u64 { p.1.see() ^ (p.0 as u64) << 20 }
fn take_both<T: Kind>(p: P<T, T>) -> u64 { p.1.see() ^ p.0.see() << 20 }
fn first<T: Kind>(x: u64) -> P<T, u32> { let m = mix(x); P(T::make(m), (m >> 9) as u32) }
fn second<T: Kind>(x: u64) -> P<u32, T> { let m = mix(x); P((m >> 9) as u32, T::make(m)) }
fn both<T: Kind>(x: u64) -> P<T, T> { let m = mix(x); P(T::make(m), T::make(m >> 7)) }
fn first_wide<T: Kind>(x: u64) -> P<T, u64> { let m = mix(x); P(T::make(m), m >> 9) }
fn second_float<T: Kind>(x: u64) -> P<f32, T> { let m = mix(x); P(if m & 2 != 0 { 1.5 } else { 2.5 }, T::make(m)) }
fn stack<T: Kind>(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, x: T, y: T, z: T) -> u64 { a ^ b << 1 ^ c << 2 ^ d << 3 ^ e << 4 ^ f << 5 ^ x.see() ^ y.see() << 9 ^ z.see() << 18 }
fn hidden_in<T: Kind>(t: [T; 9]) -> u64 { t.iter().fold(0, |a, t| a * 31 ^ t.see()) }
fn hidden_out<T: Kind>(x: u64) -> [T; 9] { let m = mix(x); std::array::from_fn(|k| T::make(m >> k)) }
fn small_in<T: Kind>(t: [T; 3]) -> u64 { t[0].see() ^ t[1].see() << 9 ^ t[2].see() << 18 }
fn small_out<T: Kind>(x: u64) -> [T; 3] { let m = mix(x); [T::make(m), T::make(m >> 3), T::make(m >> 5)] }
fn maybe<T: Kind>(x: u64) -> Option<T> { let m = mix(x); if m & 1 != 0 { Some(T::make(m >> 8)) } else { None } }
fn take_maybe<T: Kind>(t: Option<T>) -> u64 { t.is_some() as u64 * 100 ^ match t { Some(t) => t.see() << 8, None => 1 } }
fn result<T: Kind>(x: u64) -> Result<T, T> { let m = mix(x); if m & 1 != 0 { Ok(T::make(m >> 8)) } else { Err(T::make(m >> 5)) } }
fn take_result<T: Kind>(t: Result<T, T>) -> u64 { t.is_ok() as u64 * 100 ^ match t { Ok(t) => t.see() << 8, Err(t) => t.see() << 9 } }
fn floats<T: Kind>(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64, g: f64, h: f64, x: T, y: T, z: T) -> u64 { (a + b + c + d + e + f + g + h).to_bits() ^ x.see() ^ y.see() << 9 ^ z.see() << 18 }
extern "C" fn c_floats<T: Kind>(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64, g: f64, h: f64, x: T, y: T, z: T) -> u64 { floats(a, b, c, d, e, f, g, h, x, y, z) }
extern "C" fn c_take<T: Kind>(t: T) -> u64 { t.see() }
extern "C" fn c_give<T: Kind>(x: u64) -> T { T::make(mix(x)) }
extern "C" fn c_stack<T: Kind>(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, x: T, y: T, z: T) -> u64 { stack(a, b, c, d, e, f, x, y, z) }
extern "C" fn c_pair<T: Kind>(p: P<T, u32>, q: P<u32, T>) -> u64 { take_first(p) ^ take_second(q) << 7 }
extern "C" fn c_first<T: Kind>(x: u64) -> P<T, u32> { first(x) }
extern "C" fn c_second<T: Kind>(x: u64) -> P<u32, T> { second(x) }
struct Thing<T>(std::marker::PhantomData<T>);
impl<T: Kind> Object<T> for Thing<T> {
    fn take(&self, t: T) -> u64 { t.see() } fn give(&self, x: u64) -> T { T::make(mix(x)) }
    fn first(&self, x: u64) -> P<T, u32> { first(x) } fn second(&self, x: u64) -> P<u32, T> { second(x) } fn maybe(&self, x: u64) -> Option<T> { maybe(x) }
}
fn back<T: Kind>(f: &mut dyn FnMut(T) -> P<u32, T>, g: &dyn Fn(u64) -> P<T, T>, x: u64) -> u64 { let P(a, b) = f(T::make(mix(x))); let P(c, d) = g(x); a as u64 ^ b.see() << 3 ^ c.see() << 9 ^ d.see() << 14 }
fn hold<T: Kind>(x: u64, to: &'static Cell<u64>) -> Box<dyn std::any::Any> { Box::new(Held(T::make(mix(x)), to)) }
struct Tidy<'a>(&'a Cell<u64>);
impl Drop for Tidy<'_> { fn drop(&mut self) { self.0.set(self.0.get() + 1) } }

fn parts(c: &[(Class, At)]) -> Vec<Part> { let mut v = vec![]; for &(c, at) in c { part(c, at, &mut v) } v }
pub fn table<T: Kind>() -> Table<T> { Table { take, give, take_first, take_second, take_both, first, second, both, first_wide, second_float, stack, hidden_in, hidden_out, small_in, small_out, maybe, take_maybe, result, take_result, floats, c_floats,
    c_take, c_give, c_stack, c_pair, c_first, c_second, object: Box::leak(Box::new(Thing(std::marker::PhantomData))), back, hold: hold::<T> } }

#[inline(never)]
pub fn drive<T: Kind>(who: &str, t: &Table<T>) {
    let tidied = Cell::new(0u64);
    let n = T::NAME;
    macro_rules! same { ($what:expr, $got:expr, $want:expr) => { let (g, w): (u64, u64) = ($got, $want); if g != w { bad(format!("{who} {n} {}: {g:#x}, not {w:#x}", $what)) } } }
    // Each call: as it is, with something to drop around it, and both again through the shim with two sorts of garbage.
    macro_rules! call { ($name:ident, $ty:ty, $args:expr, $results:expr, ($($a:expr),*), |$r:ident| $see:expr) => { {
        let want: u64 = { let $r = $name::<T>($($a),*); $see };
        let f: $ty = hide(t.$name);
        same!(stringify!($name), { let $r = f($($a),*); $see }, want);
        same!(concat!(stringify!($name), ", unwinds"), { let _t = Tidy(&tidied); let $r = f($($a),*); $see }, want);
        let (args, results): (Option<Vec<Part>>, Option<Vec<Part>>) = ($args, $results);
        for g in [!0, 0x5bd1_e995_9d1b_54a5] {
            let s: $ty = hide(unsafe { transmute::<usize, $ty>(lay(f as usize, args.as_deref(), results.as_deref(), g)) });
            same!(concat!(stringify!($name), ", garbage"), { let $r = s($($a),*); $see }, want);
            kept(&format!("{who} {n} {}", stringify!($name)), args.as_deref(), results.as_deref());
            let s: $ty = hide(unsafe { transmute::<usize, $ty>(lay(f as usize, args.as_deref(), results.as_deref(), g)) });
            same!(concat!(stringify!($name), ", garbage, unwinds"), { let _t = Tidy(&tidied); let $r = s($($a),*); $see }, want);
        }
    } } }
    let c = T::CLASS; let word = (Class::Int(64, false), At::Arg); let half = (Class::Int(32, false), At::Half); let half_arg = (Class::Int(32, false), At::Arg);
    let one = || Some(parts(&[word]));
    let large = |k: usize| k > 16;
    for x in 0..64u64 {
        let x = hide(x); let m = mix(x ^ 99); let v = || T::make(hide(m)); let w = || T::make(hide(m >> 5));
        call!(take, fn(T) -> u64, Some(parts(&[(c, At::Arg)])), one(), (v()), |r| r);
        call!(give, fn(u64) -> T, one(), Some(parts(&[(c, At::Alone)])), (x), |r| r.see());
        call!(take_first, fn(P<T, u32>) -> u64, Some(parts(&[(c, At::Arg), half_arg])), one(), (P(v(), m as u32)), |r| r);
        call!(take_second, fn(P<u32, T>) -> u64, Some(parts(&[half_arg, (c, At::Arg)])), one(), (P(m as u32, v())), |r| r);
        call!(take_both, fn(P<T, T>) -> u64, Some(parts(&[(c, At::Arg), (c, At::Arg)])), one(), (P(v(), w())), |r| r);
        call!(first, fn(u64) -> P<T, u32>, if large(size_of::<P<T, u32>>()) { None } else { one() }, if large(size_of::<P<T, u32>>()) { None } else { Some(parts(&[(c, At::Half), half])) }, (x), |r| r.0.see() ^ (r.1 as u64) << 20);
        call!(second, fn(u64) -> P<u32, T>, if large(size_of::<P<u32, T>>()) { None } else { one() }, if large(size_of::<P<u32, T>>()) { None } else { Some(parts(&[half, (c, At::Half)])) }, (x), |r| r.1.see() ^ (r.0 as u64) << 20);
        call!(both, fn(u64) -> P<T, T>, if large(size_of::<P<T, T>>()) { None } else { one() }, if large(size_of::<P<T, T>>()) { None } else { Some(parts(&[(c, At::Half), (c, At::Half)])) }, (x), |r| r.1.see() ^ r.0.see() << 20);
        call!(first_wide, fn(u64) -> P<T, u64>, if large(size_of::<P<T, u64>>()) { None } else { one() }, if large(size_of::<P<T, u64>>()) { None } else { Some(parts(&[(c, At::Half), word])) }, (x), |r| r.0.see() ^ r.1 << 20);
        call!(second_float, fn(u64) -> P<f32, T>, if large(size_of::<P<f32, T>>()) { None } else { one() }, if large(size_of::<P<f32, T>>()) { None } else { Some(parts(&[(Class::Float(32), At::Half), (c, At::Half)])) }, (x), |r| r.1.see() ^ (r.0.to_bits() as u64) << 20);
        // From the seventh whole number on the stack, where only the bits of the type itself count.
        let on_stack = if matches!(c, Class::Truth | Class::Int(..)) { Some(parts(&[word, word, word, word, word, word, (c, At::Stack), (c, At::Stack), (c, At::Stack)])) } else if let Class::Float(_) = c { Some(parts(&[word, word, word, word, word, word, (c, At::Arg), (c, At::Arg), (c, At::Arg)])) } else { Some(parts(&[word; 6])) };
        call!(stack, fn(u64, u64, u64, u64, u64, u64, T, T, T) -> u64, on_stack.clone(), one(), (x, m, x, m, x, m, v(), w(), v()), |r| r);
        call!(c_stack, extern "C" fn(u64, u64, u64, u64, u64, u64, T, T, T) -> u64, on_stack.clone(), one(), (x, m, x, m, x, m, v(), w(), v()), |r| r);
        call!(hidden_in, fn([T; 9]) -> u64, Some(parts(&[word])), one(), ([v(), w(), v(), v(), w(), w(), v(), w(), v()]), |r| r);
        call!(hidden_out, fn(u64) -> [T; 9], Some(parts(&[word, word])), one(), (x), |r| hidden_in(r));
        let small = size_of::<[T; 3]>() as u32 * 8;
        let packed = if small <= 64 { (Class::Int(small, false), At::Half) } else { word };
        call!(small_in, fn([T; 3]) -> u64, Some(parts(&[packed])), one(), ([v(), w(), v()]), |r| r);
        call!(small_out, fn(u64) -> [T; 3], if small <= 64 { one() } else { None }, if small <= 64 { Some(parts(&[packed])) } else { None }, (x), |r| small_in(r));
        call!(maybe, fn(u64) -> Option<T>, if size_of::<Option<T>>() > 16 { None } else { one() }, either::<T>(size_of::<Option<T>>(), At::Half), (x), |r| take_maybe(r));
        call!(take_maybe, fn(Option<T>) -> u64, either::<T>(size_of::<Option<T>>(), At::Arg), one(), (if m & 1 != 0 { Some(w()) } else { None }), |r| r);
        call!(result, fn(u64) -> Result<T, T>, if size_of::<Result<T, T>>() > 16 { None } else { one() }, either::<T>(size_of::<Result<T, T>>(), At::Half), (x), |r| take_result(r));
        call!(take_result, fn(Result<T, T>) -> u64, either::<T>(size_of::<Result<T, T>>(), At::Arg), one(), (if m & 1 != 0 { Ok(w()) } else { Err(v()) }), |r| r);
        let e = x as f64;
        call!(floats, fn(f64, f64, f64, f64, f64, f64, f64, f64, T, T, T) -> u64, after_floats(c, At::Arg), one(), (e, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, v(), w(), v()), |r| r);
        call!(c_floats, extern "C" fn(f64, f64, f64, f64, f64, f64, f64, f64, T, T, T) -> u64, after_floats(c, At::CArg), one(), (e, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, v(), w(), v()), |r| r);
        call!(c_take, extern "C" fn(T) -> u64, Some(parts(&[(c, At::CArg)])), one(), (v()), |r| r);
        call!(c_give, extern "C" fn(u64) -> T, one(), Some(parts(&[(c, At::Alone)])), (x), |r| r.see());
        call!(c_pair, extern "C" fn(P<T, u32>, P<u32, T>) -> u64, joined(structure::<T>(true), structure::<T>(false)), one(), (P(v(), 5), P(m as u32, w())), |r| r);
        call!(c_first, extern "C" fn(u64) -> P<T, u32>, structure::<T>(true).and(one()), structure::<T>(true), (x), |r| r.0.see() ^ (r.1 as u64) << 20);
        call!(c_second, extern "C" fn(u64) -> P<u32, T>, structure::<T>(false).and(one()), structure::<T>(false), (x), |r| r.1.see() ^ (r.0 as u64) << 20);
        let (o, mine) = (hide(t.object), Thing::<T>(std::marker::PhantomData));
        same!("vtable take", o.take(v()), mine.take(v()));
        same!("vtable give", o.give(x).see(), mine.give(x).see());
        same!("vtable first", take_first(o.first(x)), take_first(mine.first(x)));
        same!("vtable second", take_second(o.second(x)), take_second(mine.second(x)));
        same!("vtable maybe", take_maybe(o.maybe(x)), take_maybe(mine.maybe(x)));
        let run = |b: fn(&mut dyn FnMut(T) -> P<u32, T>, &dyn Fn(u64) -> P<T, T>, u64) -> u64| { let mut seen = 0; let r = b(&mut |k| { seen ^= k.see(); second(x ^ 3) }, &|y| both(y ^ m), x); r ^ seen << 5 };
        same!("closures", run(hide(t.back)), run(back));
        let cell: &'static Cell<u64> = Box::leak(Box::new(Cell::new(0)));
        drop((hide(t.hold))(x, cell)); let theirs = cell.replace(0);
        drop(hold::<T>(x, cell));
        same!("drop glue", theirs, cell.get());
    }
    if tidied.get() == 0 { bad(format!("{who} {n}: nothing was dropped")) }
}
pub type Many = unsafe extern "C" fn(*const i8, ...) -> u64; pub type Print = unsafe extern "C" fn(*mut u8, usize, *const i8, ...) -> i32;
/// Calls through C's `...`: small values made from wide ones, more of each sort than there are registers.
#[inline(never)]
pub fn variadic(x: u64, many: Many, print: Print) {
    let (many, print, m) = (hide(many), hide(print), mix(hide(x))); let d = (m >> 40) as f64 / 8.0; let e = (m as u8) as f32;
    let (b, c, h, i, u) = (m & 1 != 0, m as i8, (m >> 3) as u16, m as i32, (m >> 7) as u32);
    let want = [b as u64, c as i64 as u64, h as u64, i as i64 as u64, u as u64, m, d.to_bits(), x, c as i64 as u64, b as u64, h as u64, (e as f64).to_bits(), d.to_bits(), d.to_bits(), d.to_bits(), d.to_bits(), d.to_bits(), d.to_bits(), (e as f64).to_bits(), i as i64 as u64].iter().fold(0u64, |a, v| a.wrapping_mul(31).wrapping_add(*v));
    let got = unsafe { many(c"bchiuldpcbhddddddddi".as_ptr(), b as i32, c as i32, h as i32, i, u, m, d, &x as *const u64, c as i32, b as i32, h as i32, e as f64, d, d, d, d, d, d, e as f64, i) };
    if got != want { bad(format!("variadic many: {got:#x}, not {want:#x}")) }
    let mut to = [0u8; 300];
    let n = unsafe { print(to.as_mut_ptr(), 300, c"%d %hhd %hu %d %u %llu %.3f %c %d %.1f %x".as_ptr(), b as i32, c as i32, h as i32, i, u, m, d, 65 + (m & 7) as i32, c as i32, e as f64, u) };
    let want = format!("{} {c} {h} {i} {u} {m} {d:.3} {} {c} {e:.1} {u:x}", b as i32, (65 + (m & 7) as u8) as char);
    if to[..n as usize] != *want.as_bytes() { bad(format!("variadic print: {}, not {want}", String::from_utf8_lossy(&to[..n as usize]))) }
}
// Our generator leaves every unit with one of the two rare floats in a signature to LLVM, so they get a build of their own.
#[cfg(not(rare))]
pub fn all() -> (Table<bool>, Table<Two>, Table<Three>, Table<Ordering>, Table<Option<bool>>, Table<Option<Two>>, Table<NonZeroU8>, Table<Option<NonZeroU8>>, Table<u8>, Table<i8>, Table<u16>, Table<i16>, Table<char>, Table<Option<char>>, Table<u32>, Table<i32>, Table<u64>, Table<&'static u64>, Table<Option<&'static u64>>, Table<f32>, Table<f64>, Table<i128>, Table<u128>) { (table(), table(), table(), table(), table(), table(), table(), table(), table(), table(), table(), table(), table(), table(), table(), table(), table(), table(), table(), table(), table(), table(), table()) }
#[cfg(not(rare))]
pub fn run(who: &str, all: &(Table<bool>, Table<Two>, Table<Three>, Table<Ordering>, Table<Option<bool>>, Table<Option<Two>>, Table<NonZeroU8>, Table<Option<NonZeroU8>>, Table<u8>, Table<i8>, Table<u16>, Table<i16>, Table<char>, Table<Option<char>>, Table<u32>, Table<i32>, Table<u64>, Table<&'static u64>, Table<Option<&'static u64>>, Table<f32>, Table<f64>, Table<i128>, Table<u128>)) {
    drive::<bool>(who, &all.0);
    drive::<Two>(who, &all.1);
    drive::<Three>(who, &all.2);
    drive::<Ordering>(who, &all.3);
    drive::<Option<bool>>(who, &all.4);
    drive::<Option<Two>>(who, &all.5);
    drive::<NonZeroU8>(who, &all.6);
    drive::<Option<NonZeroU8>>(who, &all.7);
    drive::<u8>(who, &all.8);
    drive::<i8>(who, &all.9);
    drive::<u16>(who, &all.10);
    drive::<i16>(who, &all.11);
    drive::<char>(who, &all.12);
    drive::<Option<char>>(who, &all.13);
    drive::<u32>(who, &all.14);
    drive::<i32>(who, &all.15);
    drive::<u64>(who, &all.16);
    drive::<&'static u64>(who, &all.17);
    drive::<Option<&'static u64>>(who, &all.18);
    drive::<f32>(who, &all.19);
    drive::<f64>(who, &all.20);
    drive::<i128>(who, &all.21);
    drive::<u128>(who, &all.22);
}
#[cfg(rare)]
pub fn all() -> (Table<f16>, Table<f128>, Table<bool>) { (table(), table(), table()) }
#[cfg(rare)]
pub fn run(who: &str, all: &(Table<f16>, Table<f128>, Table<bool>)) {
    drive::<f16>(who, &all.0);
    drive::<f128>(who, &all.1);
    drive::<bool>(who, &all.2);
}
