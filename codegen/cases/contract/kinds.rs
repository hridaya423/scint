//! What both sides share: the kinds of values, the table of functions one side gives to the other, and the shim between them.
#![feature(f16, f128)]
#![allow(improper_ctypes_definitions, improper_ctypes)]
use std::cmp::Ordering;
use std::num::NonZeroU8;

#[derive(Clone, Copy)]
pub enum Class { Truth, Int(u32, bool), Float(u32), Wide }
use Class::*;
pub trait Kind: Copy + 'static { const CLASS: Class; const NAME: &'static str; fn make(x: u64) -> Self; fn see(self) -> u64; }
#[derive(Clone, Copy, PartialEq, Debug)] pub enum Two { A, B }
#[derive(Clone, Copy, PartialEq, Debug)] #[repr(i8)] pub enum Three { M = -1, Z = 0, P = 1 }
macro_rules! kind { ($($t:ty, $n:literal, $c:expr, |$x:ident| $m:expr, |$s:ident| $e:expr;)*) => { $(impl Kind for $t {
    const CLASS: Class = $c; const NAME: &'static str = $n;
    #[inline(always)] fn make($x: u64) -> Self { $m }
    #[inline(always)] fn see(self) -> u64 { let $s = self; $e }
})* } }
const LIST: [u64; 4] = [11, 22, 33, 44];
kind! {
    bool, "bool", Truth, |x| x & 1 != 0, |s| s as u64 * 1000 + if s { 7 } else { 3 } + LIST[s as usize];
    Two, "two-variant enum", Truth, |x| if x & 1 != 0 { Two::B } else { Two::A }, |s| s as u64 * 1000 + match s { Two::A => 5, Two::B => 9 } + LIST[s as usize];
    Three, "three-variant enum", Int(8, true), |x| match x % 3 { 0 => Three::M, 1 => Three::Z, _ => Three::P }, |s| (s as i8 as i64 as u64).wrapping_mul(1000) + match s { Three::M => 5, Three::Z => 9, Three::P => 1 };
    Ordering, "Ordering", Int(8, true), |x| (x & 0xff).cmp(&(x >> 8 & 0xff)), |s| (s as i64 as u64).wrapping_mul(1000) + if s.is_lt() { 5 } else if s.is_eq() { 6 } else { 7 };
    Option<bool>, "Option<bool>", Int(8, false), |x| if x & 2 != 0 { Some(x & 1 != 0) } else { None }, |s| match s { None => 1, Some(k) => 10 + k as u64 };
    Option<Two>, "Option<enum>", Int(8, false), |x| if x & 2 != 0 { Some(Two::make(x)) } else { None }, |s| match s { None => 1, Some(k) => 10 + k as u64 };
    NonZeroU8, "NonZeroU8", Int(8, false), |x| NonZeroU8::new(x as u8 | 1).unwrap(), |s| s.get() as u64 * 3 + (s.get() > 100) as u64;
    Option<NonZeroU8>, "Option<NonZeroU8>", Int(8, false), |x| NonZeroU8::new(x as u8 & 3), |s| match s { None => 1, Some(k) => 10 + k.get() as u64 };
    u8, "u8", Int(8, false), |x| x as u8, |s| s as u64 * 3 + (s > 100) as u64 + LIST[(s & 3) as usize];
    i8, "i8", Int(8, true), |x| x as i8, |s| (s as i64 as u64).wrapping_mul(3).wrapping_add((s < 0) as u64);
    u16, "u16", Int(16, false), |x| x as u16, |s| s as u64 * 3 + (s > 1000) as u64;
    i16, "i16", Int(16, true), |x| x as i16, |s| (s as i64 as u64).wrapping_mul(3).wrapping_add((s < 0) as u64);
    char, "char", Int(32, false), |x| char::from_u32(x as u32 & 0xffff ^ 0x18000).unwrap_or('x'), |s| s as u64 * 3 + (s > 'z') as u64;
    Option<char>, "Option<char>", Int(32, false), |x| if x & 1 != 0 { Some(char::make(x)) } else { None }, |s| match s { None => 1, Some(k) => 10 + k as u64 };
    u32, "u32", Int(32, false), |x| x as u32, |s| s as u64 * 3 + (s > 1000) as u64;
    i32, "i32", Int(32, true), |x| x as i32, |s| (s as i64 as u64).wrapping_mul(3).wrapping_add((s < 0) as u64);
    u64, "u64", Int(64, false), |x| x, |s| s.wrapping_mul(3);
    &'static u64, "&u64", Int(64, false), |x| &LIST[(x & 3) as usize], |s| *s;
    Option<&'static u64>, "Option<&u64>", Int(64, false), |x| LIST.get((x & 7) as usize).map(|k| { let k: &'static u64 = &LIST[(k / 11 - 1) as usize]; k }), |s| match s { None => 1, Some(k) => *k };
    f16, "f16", Float(16), |x| f16::from_bits(x as u16 & 0x7bff), |s| s.to_bits() as u64 * 3 + (s > 1.0) as u64;
    f32, "f32", Float(32), |x| f32::from_bits(x as u32 & 0x7f7f_ffff), |s| s.to_bits() as u64 * 3 + (s > 1.0) as u64;
    f64, "f64", Float(64), |x| f64::from_bits(x & 0x7fef_ffff_ffff_ffff), |s| (s.to_bits()).wrapping_mul(3) + (s > 1.0) as u64;
    f128, "f128", Float(128), |x| f128::from_bits((x as u128) << 50 | x as u128), |s| { let b = s.to_bits(); (b >> 64) as u64 ^ b as u64 };
    i128, "i128", Wide, |x| (x as i128) << 40 | 5 , |s| (s >> 64) as u64 ^ (s as u64).wrapping_mul(3);
    u128, "u128", Wide, |x| (x as u128).wrapping_mul(0x1_0000_0000_0000_0001), |s| (s >> 64) as u64 ^ (s as u64).wrapping_mul(3);
}
#[derive(Clone, Copy)] #[repr(C)] pub struct P<A, B>(pub A, pub B);
pub trait Object<T> { fn take(&self, t: T) -> u64; fn give(&self, x: u64) -> T; fn first(&self, x: u64) -> P<T, u32>; fn second(&self, x: u64) -> P<u32, T>; fn maybe(&self, x: u64) -> Option<T>; }
/// Its drop glue reads the value.
pub struct Held<T: Kind>(pub T, pub &'static std::cell::Cell<u64>);
impl<T: Kind> Drop for Held<T> { fn drop(&mut self) { self.1.set(self.1.get().wrapping_mul(31).wrapping_add(self.0.see())) } }

macro_rules! table { ($($f:ident: fn($($a:ty),*) -> $r:ty,)*) => {
    pub struct Table<T: Kind> { $(pub $f: fn($($a),*) -> $r,)*
        pub c_take: extern "C" fn(T) -> u64, pub c_give: extern "C" fn(u64) -> T, pub c_floats: extern "C" fn(f64, f64, f64, f64, f64, f64, f64, f64, T, T, T) -> u64, pub c_stack: extern "C" fn(u64, u64, u64, u64, u64, u64, T, T, T) -> u64,
        pub c_pair: extern "C" fn(P<T, u32>, P<u32, T>) -> u64, pub c_first: extern "C" fn(u64) -> P<T, u32>, pub c_second: extern "C" fn(u64) -> P<u32, T>,
        pub object: &'static dyn Object<T>, pub back: fn(&mut dyn FnMut(T) -> P<u32, T>, &dyn Fn(u64) -> P<T, T>, u64) -> u64, pub hold: fn(u64, &'static std::cell::Cell<u64>) -> Box<dyn std::any::Any> }
} }
table! {
    take: fn(T) -> u64, give: fn(u64) -> T,
    take_first: fn(P<T, u32>) -> u64, take_second: fn(P<u32, T>) -> u64, take_both: fn(P<T, T>) -> u64,
    first: fn(u64) -> P<T, u32>, second: fn(u64) -> P<u32, T>, both: fn(u64) -> P<T, T>, first_wide: fn(u64) -> P<T, u64>, second_float: fn(u64) -> P<f32, T>,
    stack: fn(u64, u64, u64, u64, u64, u64, T, T, T) -> u64,
    hidden_in: fn([T; 9]) -> u64, hidden_out: fn(u64) -> [T; 9], small_in: fn([T; 3]) -> u64, small_out: fn(u64) -> [T; 3],
    maybe: fn(u64) -> Option<T>, floats: fn(f64, f64, f64, f64, f64, f64, f64, f64, T, T, T) -> u64,
    take_maybe: fn(Option<T>) -> u64, result: fn(u64) -> Result<T, T>, take_result: fn(Result<T, T>) -> u64,
}

#[repr(C)] #[derive(Default, Clone, Copy)]
pub struct Shim { target: usize, back: usize, ints: [u64; 9], floats: [[u64; 2]; 8], out: [u64; 2], fout: [[u64; 2]; 2], pub seen: [u64; 9], pub gave: [u64; 2], saved: [u64; 6], pub broken: u64 }
#[unsafe(no_mangle)] pub static mut CONTRACT_SHIM: Shim = Shim { target: 0, back: 0, ints: [0; 9], floats: [[0; 2]; 8], out: [0; 2], fout: [[0; 2]; 2], seen: [0; 9], gave: [0; 2], saved: [0; 6], broken: 0 };
// Offsets: target 0, back 8, ints 16, floats 88, out 216, fout 232, seen 264, gave 336, saved 352, broken 400.
std::arch::global_asm!(r#"
.globl contract_shim
.type contract_shim,@function
contract_shim:
  lea r11, [rip + CONTRACT_SHIM]
  pop qword ptr [r11 + 8]
  mov [r11+264], rdi
  mov [r11+272], rsi
  mov [r11+280], rdx
  mov [r11+288], rcx
  mov [r11+296], r8
  mov [r11+304], r9
  mov rax, [rsp]
  mov [r11+312], rax
  mov rax, [rsp+8]
  mov [r11+320], rax
  mov rax, [rsp+16]
  mov [r11+328], rax
  xor rdi, [r11+16]
  xor rsi, [r11+24]
  xor rdx, [r11+32]
  xor rcx, [r11+40]
  xor r8, [r11+48]
  xor r9, [r11+56]
  mov rax, [r11+64]
  xor [rsp], rax
  mov rax, [r11+72]
  xor [rsp+8], rax
  mov rax, [r11+80]
  xor [rsp+16], rax
  .irp n,0,1,2,3,4,5,6,7
  movdqu xmm15, [r11+88+16*\n]
  pxor xmm\n, xmm15
  .endr
  mov [r11+352], rbx
  mov [r11+360], rbp
  mov [r11+368], r12
  mov [r11+376], r13
  mov [r11+384], r14
  mov [r11+392], r15
  mov rax, -0x0123456789abcdf
  mov r10, rax
  call [r11]
  lea r11, [rip + CONTRACT_SHIM]
  mov [r11+336], rax
  mov [r11+344], rdx
  xor rax, [r11+216]
  xor rdx, [r11+224]
  movdqu xmm15, [r11+232]
  pxor xmm0, xmm15
  movdqu xmm15, [r11+248]
  pxor xmm1, xmm15
  .irp r,rbx,rbp,r12,r13,r14,r15
  .endr
  cmp rbx, [r11+352]
  jne 2f
  cmp rbp, [r11+360]
  jne 2f
  cmp r12, [r11+368]
  jne 2f
  cmp r13, [r11+376]
  jne 2f
  cmp r14, [r11+384]
  jne 2f
  cmp r15, [r11+392]
  je 3f
2: inc qword ptr [r11+400]
3: .irp n,2,3,4,5,6,7,8,9,10,11,12,13,14,15
  pcmpeqb xmm\n, xmm\n
  .endr
  push qword ptr [r11+8]
  mov rcx, -0x5a5a5a5a5a5a5a
  mov rsi, rcx
  mov rdi, rcx
  mov r8, rcx
  mov r9, rcx
  mov r10, rcx
  mov r11, rcx
  ret
.size contract_shim, .-contract_shim
"#);
unsafe extern "C" { fn contract_shim(); }
/// One value in a register: its bits, and how many bits of the register the other side may rely on.
#[derive(Clone, Copy)] pub enum Part { Int { bits: u32, signed: bool, sure: u32 }, Float(u32), /** A whole word with these bits open. */ Open(u64), /** A float on the stack. */ Slot(u32) }
#[derive(Clone, Copy, PartialEq)] pub enum At { Arg, CArg, Alone, Half, Stack }
pub fn part(c: Class, at: At, to: &mut Vec<Part>) {
    match c {
        Truth => to.push(Part::Int { bits: if at == At::Half { 1 } else { 8 }, signed: false, sure: match at { At::Arg | At::CArg => 32, At::Half => 1, _ => 8 } }),
        Int(bits, signed) => to.push(Part::Int { bits, signed, sure: if at == At::CArg { bits.max(32) } else { bits } }),
        Float(b) => to.push(if at == At::Stack { Part::Slot(b) } else { Part::Float(b) }),
        Wide => for _ in 0..2 { to.push(Part::Int { bits: 64, signed: false, sure: 64 }) },
    }
}
/// `Option<T>` or `Result<T, T>` as rustc lays it out, `None` if it lives in memory.
pub fn either<T: Kind>(size: usize, at: At) -> Option<Vec<Part>> {
    let (of, mut v) = (size_of::<T>(), vec![]);
    if size == of { part(if matches!(T::CLASS, Truth) { Int(8, false) } else { T::CLASS }, at, &mut v); return Some(v) }
    if size > 16 { return None }
    // The mark is as wide as the value. Only one of 8 bits with two values counts as a truth value. The other half may be nothing at all.
    part(if of == 1 { Truth } else { Int(of as u32 * 8, false) }, at, &mut v);
    match T::CLASS { Float(b) => v.push(Part::Float(b)), _ => v.push(Part::Open(if of == 8 { 0 } else { !0 << (of * 8) })) }
    Some(v)
}
/// A C structure of a `T` and a `u32`, in this order or the other: whole words with holes.
pub fn structure<T: Kind>(first: bool) -> Option<Vec<Part>> {
    let of = size_of::<T>() as u32;
    Some(match (T::CLASS, of) {
        (Wide, _) | (_, 16) => return None,
        (Float(64), _) => if first { vec![Part::Float(64), Part::Open(!0 << 32)] } else { vec![Part::Open(!0 << 32), Part::Float(64)] },
        (_, 8) => if first { vec![Part::Open(0), Part::Open(!0 << 32)] } else { vec![Part::Open(!0 << 32), Part::Open(0)] },
        (_, 4) => vec![Part::Open(0)],
        _ => vec![Part::Open(if first { (1 << 32) - (1 << (of * 8)) } else { !0 << (32 + of * 8) })],
    })
}
pub fn joined(a: Option<Vec<Part>>, b: Option<Vec<Part>>) -> Option<Vec<Part>> { let mut a = a?; a.extend(b?); Some(a) }
fn high(sure: u32, g: u64) -> u64 { if sure >= 64 { 0 } else { g << sure } }
pub static mut BAD: Vec<String> = vec![];
pub static mut CHECKED: u64 = 0;
#[allow(static_mut_refs)]
pub fn bad(s: String) { unsafe { if BAD.len() < 40 { eprintln!("BAD {s}") } BAD.push(s) } }
/// Puts the shim before `target`. `None`: nothing is known of these registers, they stay as they are.
#[allow(static_mut_refs)]
pub fn lay(target: usize, args: Option<&[Part]>, results: Option<&[Part]>, g: u64) -> usize {
    let mut s = Shim { target, ..Shim::default() };
    let g = g | 1;
    if let Some(args) = args {
        let (mut i, mut f, mut stack) = (0, 0, 6);
        s.ints[..6].fill(g); s.floats.fill([g, g]);
        for p in args { match *p { Part::Open(m) => { s.ints[i] = m & g; i += 1 } Part::Slot(b) => { s.ints[stack] = high(b, g); stack += 1 } Part::Int { sure, .. } => { s.ints[i] = high(sure, g); i += 1 } Part::Float(b) => { s.floats[f] = [high(b, g), if b == 128 { 0 } else { g }]; f += 1 } } }
    }
    if let Some(results) = results {
        let (mut i, mut f) = (0, 0);
        s.out = [g; 2]; s.fout = [[g; 2]; 2];
        for p in results { match *p { Part::Slot(_) => unreachable!(), Part::Open(m) => { s.out[i] = m & g; i += 1 } Part::Int { sure, .. } => { s.out[i] = high(sure, g); i += 1 } Part::Float(b) => { s.fout[f] = [high(b, g), if b == 128 { 0 } else { g }]; f += 1 } } }
    }
    unsafe { CONTRACT_SHIM = s; }
    contract_shim as *const () as usize
}
/// The arguments of `floats`: whole numbers still go to registers, floats from the ninth on to the stack.
pub fn after_floats(c: Class, at: At) -> Option<Vec<Part>> {
    let mut v = vec![Part::Float(64); 8];
    for _ in 0..3 { part(c, if matches!(c, Float(_)) { At::Stack } else { at }, &mut v) }
    Some(v)
}
/// Whether caller and callee kept their promises about the bits above a value.
#[allow(static_mut_refs)]
pub fn kept(what: &str, args: Option<&[Part]>, results: Option<&[Part]>) {
    let s = unsafe { CONTRACT_SHIM };
    unsafe { CHECKED += 1 }
    if s.broken != 0 { bad(format!("{what}: a register that belongs to the caller is lost")) }
    for (who, parts, regs) in [("caller", args, &s.seen[..]), ("callee", results, &s.gave[..])] {
        let mut i = 0;
        for p in parts.unwrap_or(&[]) { if let Part::Open(_) = p { i += 1 } if let Part::Int { bits, signed, sure } = *p {
            let v = regs[i]; i += 1;
            let low = v << (64 - bits);
            let full = if signed { (low as i64 >> (64 - bits)) as u64 } else { low >> (64 - bits) };
            if (full ^ v) << (64 - sure) != 0 { bad(format!("{what}: {who} gave {v:#x} in place {i}, sure of {sure} bits")) }
        } }
    }
}
