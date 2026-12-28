#!/bin/bash
# same.sh: equal functions share one code. The program does what stock's does, both names lead to it, nearly equal ones stay apart,
# a debugger's tables stay valid, and nothing is shared at opt-level 0 and 1.
here=$(cd "$(dirname "$0")" && pwd); d=$(mktemp -d); trap 'rm -rf "$d"' EXIT; export RUSTC_BOOTSTRAP=1 RUSTUP_TOOLCHAIN=1.100.0; cd $d; bad=0
cat >a.rs <<'R'
use std::hint::black_box as bb;
#[no_mangle] #[inline(never)] pub extern "C" fn one(x: u32) -> u32 { bb(x).wrapping_mul(7) ^ 3 }
#[no_mangle] #[inline(never)] pub extern "C" fn two(x: u32) -> u32 { bb(x).wrapping_mul(7) ^ 3 }
#[no_mangle] #[inline(never)] pub extern "C" fn other(x: u32) -> u32 { bb(x).wrapping_mul(7) ^ 4 }
#[no_mangle] #[inline(never)] pub extern "C" fn signed(x: i32) -> i32 { bb(x) / 5 }
#[no_mangle] #[inline(never)] pub extern "C" fn unsigned(x: u32) -> u32 { bb(x) / 5 }
// Callers of equal functions, equal themselves once those are one.
#[no_mangle] #[inline(never)] pub extern "C" fn up_one(x: u32) -> u32 { one(x) + one(x + 1) }
#[no_mangle] #[inline(never)] pub extern "C" fn up_two(x: u32) -> u32 { two(x) + two(x + 1) }
#[no_mangle] #[inline(never)] pub extern "C" fn mixed(x: u32) -> u32 { one(x) + other(x + 1) }
// Each calls itself.
#[no_mangle] #[inline(never)] pub extern "C" fn own_a(x: u32) -> u32 { if bb(x) < 2 { x } else { own_a(x - 1) * own_a(x - 2) + 1 } }
#[no_mangle] #[inline(never)] pub extern "C" fn own_b(x: u32) -> u32 { if bb(x) < 2 { x } else { own_b(x - 1) * own_b(x - 2) + 1 } }
#[inline(never)] fn grow<T: Clone + Default>(v: &mut Vec<T>, n: usize) { for _ in 0..n { v.push(T::default()); } bb(v.len()); }
#[inline(never)] fn stop<T: std::fmt::Debug>(v: Option<T>) -> T { v.expect("nothing here") }
struct A(u64); struct B(u64); struct C(u64);
impl Drop for A { fn drop(&mut self) { println!("A {}", self.0) } }
impl Drop for B { fn drop(&mut self) { println!("B {}", self.0) } }
trait Say { fn say(&self) -> u64; fn more(&self) -> u64; }
impl Say for A { #[inline(never)] fn say(&self) -> u64 { bb(self.0) + 1 } fn more(&self) -> u64 { self.0 * 2 } }
impl Say for B { #[inline(never)] fn say(&self) -> u64 { bb(self.0) + 1 } fn more(&self) -> u64 { self.0 * 3 } }
impl Say for C { #[inline(never)] fn say(&self) -> u64 { bb(self.0) + 1 } fn more(&self) -> u64 { self.0 * 2 } }
static TABLE: [extern "C" fn(u32) -> u32; 6] = [one, two, other, up_one, up_two, mixed];
fn main() {
    for f in TABLE { println!("{}", bb(f)(5)); }
    println!("{} {} {} {}", signed(-9), unsigned(4000000000), own_a(6), own_b(7));
    let (mut a, mut b, mut c) = (vec![1u32], vec![1i32], vec![1f32]); grow(&mut a, 3); grow(&mut b, 4); grow(&mut c, 5); println!("{a:?} {b:?} {c:?}");
    let all: [Box<dyn Say>; 3] = [Box::new(A(1)), Box::new(B(2)), Box::new(C(3))]; for x in bb(&all) { println!("{} {}", x.say(), x.more()); }
    println!("{} {}", stop(Some(3u32)), stop(Some(4i32)));
    std::panic::set_hook(Box::new(|i| println!("{}", i.location().unwrap())));
    println!("{:?}", std::panic::catch_unwind(|| stop::<i32>(bb(None))).is_err());
}
R
r="rustc -Zcodegen-backend=$here/../fill/target/release/libfill.so"
at() { nm $1 | awk -v n=$2 '$3==n{print $1}'; }
pairs() { for p in one=two one=other signed=unsigned up_one=up_two one=mixed own_a=own_b; do [ $(at $1 ${p%=*}) = $(at $1 ${p#*=}) ] && echo -n "$p "; done; echo; }
for o in 0 1 2 3 s z; do for g in 0 1 2; do for u in 1 16; do f="-Awarnings -Copt-level=$o -Cdebuginfo=$g -Ccodegen-units=$u a.rs"
  rustc $f -o stock 2>err && $r $f -o ours 2>>err || { cat err; exit 1; }
  ./stock >1 2>&1; ./ours >2 2>&1; cmp -s 1 2 || { echo "WRONG: opt-level $o debuginfo $g units $u"; diff 1 2 | head -5; bad=1; }
  $r $f -o ours2 2>/dev/null; cmp -s ours ours2 || { echo "WRONG: not the same twice"; bad=1; }
  [ $g$u = 01 -o $u = 16 ] || { $r $f --emit=obj -o x.o; llvm-dwarfdump --verify x.o >v 2>&1; } || { echo "WRONG: tables, opt-level $o debuginfo $g"; grep error v | head -3; bad=1; }
  s=$(pairs stock); w=$(pairs ours); [ $u = 16 ] || { [ "$s" = "$w" ] && echo "same: opt-level $o debuginfo $g: $w" || echo "other: opt-level $o debuginfo $g: ours $w, stock $s"; }
  case "$o$u $w" in [01]*=*|*one=other*|*signed=*|*one=mixed*) echo "WRONG: shared $w"; bad=1;; [23sz]1*one=two*up_one=up_two*own_a=own_b*|[01]*|*16*) ;; *) echo "WRONG: not shared, only $w"; bad=1;; esac
done; done; done; exit $bad
