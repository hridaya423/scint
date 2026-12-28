#!/bin/bash
# flip.sh: A.1.8. In an incremental build a unit goes from us to LLVM and back while other things change. After each edit the
# program does what a clean build by stock does, and an unchanged tree makes no unit again.
here=$(cd "$(dirname "$0")" && pwd); d=$(mktemp -d); trap 'rm -rf "$d"' EXIT; cd $d; bad=0; export RUSTC_BOOTSTRAP=1 RUSTUP_TOOLCHAIN=1.100.0
r="rustc -Zcodegen-backend=$here/../fill/target/release/libfill.so"; mkdir -p src
sources() { # ASM NUMBER ATTRIBUTE FIELD
cat >src/a.rs <<R
use crate::b::*;
pub fn work(x: u64) -> u64 { let mut y = x; $( [ $1 = 1 ] && echo 'unsafe { std::arch::asm!("add {0}, 5", inout(reg) y) }' || echo 'y += 5' ); helper(y) + table()[(x % 4) as usize] + shape().b as u64 }
pub fn other(x: u64) -> u64 { helper(x) ^ NUMBER }
R
cat >src/b.rs <<R
pub const NUMBER: u64 = $2;
pub static TABLE: [u64; 4] = [$2, 1, $2 + 2, 3];
$3 pub fn helper(x: u64) -> u64 { x.rotate_left(3) ^ $2 }
#[inline] pub fn table() -> &'static [u64; 4] { &TABLE }
pub struct Shape { pub a: $4, pub b: u32 }
pub fn shape() -> Shape { Shape { a: 1, b: $2 } }
R
echo 'mod a; mod b; fn main() { for i in 0..5 { println!("{} {} {}", a::work(i), a::other(i), std::mem::offset_of!(b::Shape, b)); } }' >src/main.rs; }
step() { n=$1; shift; sources "$@"; rustc -Awarnings src/main.rs -o stock || exit 1
  for o in 0 1; do
    FILL_LOG=$d/log$n$o $r -Awarnings -Copt-level=$o -Cincremental=$d/inc$o src/main.rs -o ours$o || { echo "WRONG: no build at step $n"; bad=1; continue; }
    if [ "$(./stock)" = "$(./ours$o)" ]; then echo "same: step $n ($*) opt-level $o, $(grep -c ours log$n$o) units by us, $(grep -vc ours log$n$o) refused"; else echo "WRONG: step $n ($*) opt-level $o"; bad=1; fi
    FILL_LOG=$d/again$n$o $r -Awarnings -Copt-level=$o -Cincremental=$d/inc$o src/main.rs -o ours$o
    [ ! -s again$n$o ] || { echo "WRONG: step $n opt-level $o makes units again without a change:"; cat again$n$o; bad=1; }
  done; }
step 1 0 7 "" u8
step 2 1 7 "" u8
step 3 1 9 "" u8
step 4 1 9 "#[cold] #[inline(never)]" u8
step 5 1 9 "#[cold] #[inline(never)]" u64
step 6 0 9 "#[cold] #[inline(never)]" u64
step 7 0 11 "" u64
step 8 1 11 "" u8
step 9 0 13 "#[inline(always)]" u8
step 10 1 7 "" u8
exit $bad
