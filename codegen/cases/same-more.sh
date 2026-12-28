#!/bin/bash
# same-more.sh: equal functions share their code: comparisons of their addresses, and backtraces through them, beside stock's;
# the same bytes at 1, 4 and 8 front-end threads.
here=$(cd "$(dirname "$0")" && pwd); d=$(mktemp -d); trap 'rm -rf "$d"' EXIT; export RUSTC_BOOTSTRAP=1 RUSTUP_TOOLCHAIN=1.100.0; cd $d; bad=0
cat >p.rs <<'R'
use std::hint::black_box as bb;
#[inline(never)] fn one(x: u32) -> u32 { bb(x).wrapping_mul(7) ^ 3 }
#[inline(never)] fn two(x: u32) -> u32 { bb(x).wrapping_mul(7) ^ 3 }
#[inline(never)] fn third(x: u32) -> u32 { bb(x).wrapping_mul(7) ^ 5 }
#[inline(never)] fn size<T>(x: &[T]) -> usize { bb(x.len()) + 1 }
type F = fn(u32) -> u32;
static ALL: [F; 3] = [one, two, third];
trait T { fn a(&self) -> u32; } struct X; struct Y; impl T for X { fn a(&self) -> u32 { bb(1) } } impl T for Y { fn a(&self) -> u32 { bb(1) } }
#[inline(never)] fn eq(a: F, b: F) -> bool { a as usize == b as usize }
fn main() {
    println!("known: {} {}", one as F as usize == two as F as usize, one as F as usize == third as F as usize);
    println!("hidden: {} {}", bb(one as F) as usize == bb(two as F) as usize, bb(one as F) as usize == bb(third as F) as usize);
    println!("called: {} {} {}", eq(one, two), eq(one, one), eq(two, third));
    println!("table: {} {}", ALL[bb(0)] as usize == ALL[bb(1)] as usize, ALL[bb(0)] as usize == ALL[bb(2)] as usize);
    println!("itself: {} {}", bb(one as F) as usize == one as F as usize, bb(two as F) as usize == two as F as usize);
    println!("generic: {}", bb(size::<u32> as fn(&[u32]) -> usize) as usize == bb(size::<i32> as fn(&[i32]) -> usize) as usize);
    println!("match: {}", match bb(two as F) { f if f as usize == one as F as usize => "one", f if f as usize == two as F as usize => "two", _ => "none" });
    let (x, y): (Box<dyn T>, Box<dyn T>) = (Box::new(X), Box::new(Y)); println!("{}", bb(&x).a() + bb(&y).a());
    println!("{}", one(1) + two(2) + third(3));
}
R
cat >b.rs <<'R'
use std::hint::black_box as bb;
#[inline(never)] fn show() { let t = std::backtrace::Backtrace::force_capture().to_string(); println!("{}", t.lines().filter(|l| !l.contains("/rustc/") && !l.contains("backtrace")).collect::<Vec<_>>().join("\n")); }
#[inline(never)] fn first(x: u32) -> u32 { if bb(x) > 2 { show(); } bb(x) + 1 }
#[inline(never)] fn second(x: u32) -> u32 { if bb(x) > 2 { show(); } bb(x) + 1 }
#[inline(never)] fn up_first(x: u32) -> u32 { first(bb(x)) * 3 }
#[inline(never)] fn up_second(x: u32) -> u32 { second(bb(x)) * 3 }
#[inline(never)] fn kind<T: Copy>(v: &[T]) -> usize { if bb(v.len()) > 1 { show(); } bb(v.len()) }
fn main() { println!("{} {}", up_first(bb(3)), up_second(bb(4))); println!("{} {}", kind(bb(&[1u32, 2][..])), kind(bb(&[1i32, 2][..]))); second(bb(9)); first(bb(8)); }
R
r="rustc -Zcodegen-backend=$here/../fill/target/release/libfill.so"; export RUST_BACKTRACE=1
for o in 1 2 3 s; do for g in 0 line-tables-only 1 2; do for p in p b; do
  f="-Awarnings -Copt-level=$o -Cdebuginfo=$g -Ccodegen-units=1 $p.rs"; rustc $f -o stock || exit 1; $r $f -o ours || exit 1; ./stock >1 2>&1; ./ours >2 2>&1
  if cmp -s 1 2; then echo "same: $p opt-level $o debuginfo $g"; else echo "WRONG: $p opt-level $o debuginfo $g"; diff 1 2 | head -${N:-12}; bad=1; fi
done; done; done
for p in p b; do for t in 1 4 8; do $r -Awarnings -Copt-level=3 -Cdebuginfo=1 -Zthreads=$t $p.rs -o t$t; done; cmp t1 t4 && cmp t1 t8 && echo "same: $p at 1, 4 and 8 threads" || { echo "WRONG: $p differs between thread counts"; bad=1; }; done
exit $bad
