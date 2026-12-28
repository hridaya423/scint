//! Ours (or stock's, to see that the test itself is right) and a C compiler, each in both roles.
use std::hint::black_box as hide; use kinds::*; use std::mem::transmute;
unsafe extern "C" { fn many(how: *const i8, ...) -> u64; fn snprintf(to: *mut u8, n: usize, how: *const i8, ...) -> i32; }
fn mix(x: u64) -> u64 { x.wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(23) }
macro_rules! kinds { ($($n:ident $t:ty;)*) => { $(mod $n { use super::*; #[link(name = "both", kind = "static")] unsafe extern "C" {
    #[link_name = concat!(stringify!($n), "_take")] pub safe fn take(t: $t) -> u64; #[link_name = concat!(stringify!($n), "_give")] pub safe fn give(x: u64) -> $t;
    #[link_name = concat!(stringify!($n), "_stack")] pub safe fn stack(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, x: $t, y: $t, z: $t) -> u64;
    #[link_name = concat!(stringify!($n), "_floats")] pub safe fn floats(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64, g: f64, h: f64, x: $t, y: $t, z: $t) -> u64;
    #[link_name = concat!(stringify!($n), "_pair")] pub safe fn pair(a: P<$t, u32>, b: P<u32, $t>) -> u64;
    #[link_name = concat!(stringify!($n), "_first")] pub safe fn first(x: u64) -> P<$t, u32>; #[link_name = concat!(stringify!($n), "_second")] pub safe fn second(x: u64) -> P<u32, $t>;
    #[link_name = concat!(stringify!($n), "_call_take")] pub safe fn call_take(f: usize, m: u64, x: u64) -> u64; #[link_name = concat!(stringify!($n), "_call_give")] pub safe fn call_give(f: usize, m: u64, x: u64) -> u64;
    #[link_name = concat!(stringify!($n), "_call_stack")] pub safe fn call_stack(f: usize, m: u64, x: u64) -> u64; #[link_name = concat!(stringify!($n), "_call_floats")] pub safe fn call_floats(f: usize, m: u64, x: u64) -> u64;
    #[link_name = concat!(stringify!($n), "_call_pair")] pub safe fn call_pair(f: usize, m: u64, x: u64) -> u64;
    #[link_name = concat!(stringify!($n), "_call_first")] pub safe fn call_first(f: usize, m: u64, x: u64) -> u64; #[link_name = concat!(stringify!($n), "_call_second")] pub safe fn call_second(f: usize, m: u64, x: u64) -> u64;
} })*
fn main() {
    $({
        // Ours calls C: the same drive as between two Rust compilers, with C's functions in the table.
        let mut t = sb::table::<$t>(); (t.c_take, t.c_give, t.c_stack, t.c_floats, t.c_pair, t.c_first, t.c_second) = ($n::take, $n::give, $n::stack, $n::floats, $n::pair, $n::first, $n::second);
        sb::drive::<$t>("ours calls C:", &t);
        // C calls ours, back through a pointer.
        let t = sb::table::<$t>(); type T = $t; let c = T::CLASS;
        let p = |l: &[(Class, At)]| { let mut v = vec![]; for &(c, at) in l { part(c, at, &mut v) } Some(v) };
        let w = (Class::Int(64, false), At::Arg); let one = p(&[w]);
        let on = match c { Class::Truth | Class::Int(..) => p(&[w, w, w, w, w, w, (c, At::Stack), (c, At::Stack), (c, At::Stack)]), Class::Float(_) => p(&[w, w, w, w, w, w, (c, At::Arg), (c, At::Arg), (c, At::Arg)]), _ => p(&[w; 6]) };
        for x in 0..64u64 { let m = mix(x ^ 77); let (v, u) = (T::make(m), T::make(m >> 5)); let e = x as f64;
            for (name, call, f, args, results, want) in [
                ("take", $n::call_take as extern "C" fn(usize, u64, u64) -> u64, t.c_take as usize, p(&[(c, At::CArg)]), one.clone(), v.see()),
                ("give", $n::call_give, t.c_give as usize, one.clone(), p(&[(c, At::Alone)]), $n::give(x).see()),
                ("stack", $n::call_stack, t.c_stack as usize, on.clone(), one.clone(), $n::stack(x, m, x, m, x, m, v, u, v)),
                ("floats", $n::call_floats, t.c_floats as usize, after_floats(c, At::CArg), one.clone(), $n::floats(e, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, v, u, v)),
                ("pair", $n::call_pair, t.c_pair as usize, joined(structure::<T>(true), structure::<T>(false)), one.clone(), $n::pair(P(v, 5), P(m as u32, u))),
                ("first", $n::call_first, t.c_first as usize, structure::<T>(true).and(one.clone()), structure::<T>(true), { let r = $n::first(x); r.0.see() ^ (r.1 as u64) << 20 }),
                ("second", $n::call_second, t.c_second as usize, structure::<T>(false).and(one.clone()), structure::<T>(false), { let r = $n::second(x); r.1.see() ^ (r.0 as u64) << 20 }),
            ] {
                let what = format!("C calls ours: {} {name}", stringify!($n));
                let got = call(f, m, x); if got != want { bad(format!("{what}: {got:#x}, not {want:#x}")) }
                for g in [!0, 0x5bd1_e995_9d1b_54a5] { let got = call(lay(f, args.as_deref(), results.as_deref(), g), m, x); if got != want { bad(format!("{what}, garbage: {got:#x}, not {want:#x}")) } kept(&what, args.as_deref(), results.as_deref()); }
            }
        }
    })*
    for x in 0..64u64 { sb::variadic(x, many, snprintf); }
    #[allow(static_mut_refs)] let (bad, n) = unsafe { (BAD.len(), CHECKED) };
    println!("{n} calls through the shim, {bad} wrong"); std::process::exit((bad != 0) as i32);
} } }
kinds! { bool bool; u8 u8; i8 i8; u16 u16; i16 i16; u32 u32; i32 i32; u64 u64; f32 f32; f64 f64; i128 i128; u128 u128; }
