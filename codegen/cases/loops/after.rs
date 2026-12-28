// Loops over a slice that lanes.rs takes 16 bytes at a time, with a value of the loop (length, counter, sum) read behind it.
// The way out can stand before the last block of the loop: that block once got the new name of the value and wrote out of bounds.
use std::hint::black_box;
#[inline(never)] fn a_replace(s: &str) -> String { s.replace('\\', "/") }
#[inline(never)] fn b_collect(s: &[u8]) -> Vec<u8> { s.iter().map(|&x| if x == b'\\' { b'/' } else { x }).collect() }
#[inline(never)] fn c_extend(s: &[u8], v: &mut Vec<u8>) { v.extend(s.iter().map(|&x| x.wrapping_mul(3) ^ 5)) }
#[inline(never)] fn d_index(s: &[u32], d: &mut [u32]) -> usize { let mut i = 0; let mut at = 7usize; loop { d[i & 127] = s[i] ^ 9; at += 1; i += 1; if i == s.len() { break } } at }
#[inline(never)] fn e_ptr(s: &[u16], d: &mut Vec<u16>) -> usize { let mut n = d.len(); let p = d.as_mut_ptr(); for &x in s { unsafe { *p.add(n) = x.wrapping_add(1) } n += 1 } unsafe { d.set_len(n) } n }
#[inline(never)] fn f_sum(s: &[u8]) -> (u64, usize) { let (mut t, mut n) = (0u64, 3usize); for &x in s { t += x as u64; n += 1 } (t, n) }
#[inline(never)] fn g_lower(s: &str) -> String { s.to_ascii_lowercase() }
#[inline(never)] fn h_zip(a: &[i32], b: &[i32]) -> Vec<i32> { a.iter().zip(b).map(|(x, y)| x.wrapping_sub(*y)).collect() }
fn main() { for only in 0..8 { for n in 1..71usize { let b: Vec<u8> = (0..n).map(|k| if k % 5 == 3 { b'\\' } else { b'A' + (k % 26) as u8 }).collect(); let s = std::str::from_utf8(&b).unwrap(); let s = black_box(s); let b = black_box(&b[..]);
  match only { 0 => println!("{n} {}", a_replace(s)), 1 => println!("{n} {:?}", b_collect(b)), 2 => { let mut v = vec![1, 2, 3]; c_extend(b, &mut v); println!("{n} {v:?}") }
   3 => { let w: Vec<u32> = b.iter().map(|&x| x as u32).collect(); let mut d = vec![0; 128]; let r = d_index(&w, &mut d); println!("{n} {r} {d:?}") }
   4 => { let w: Vec<u16> = b.iter().map(|&x| x as u16).collect(); let mut d = Vec::with_capacity(100); d.push(7); let r = e_ptr(&w, &mut d); println!("{n} {r} {d:?}") }
   5 => println!("{n} {:?}", f_sum(b)), 6 => println!("{n} {}", g_lower(s)), _ => { let w: Vec<i32> = b.iter().map(|&x| x as i32).collect(); println!("{n} {:?}", h_zip(&w, &w[..n / 2 + 1])) } } } } }
