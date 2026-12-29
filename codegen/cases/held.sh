#!/bin/bash
# The address of a slot goes into a variable that can also lead to another one, and a call writes through it (join.rs, HELD; random program 4708725).
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
so=$(realpath "${SO:-$here/fill/target/release/libfill.so}")
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
cd "$t"
export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0} RUSTC_BOOTSTRAP=1
cat >p.rs <<'R'
use std::hint::black_box as hide;
#[inline(never)]
fn poke(p: *mut u32) {
    unsafe { *p = (*p).wrapping_add(1000) }
}
#[inline(never)]
fn copy(x: u32, n: u32) -> u64 {
    let mut s = 0u64;
    let mut la = [x; 4];
    let mut lb = [x ^ 5; 4];
    let mut lc = [7u32; 4];
    let (a, b, c) = ((&raw mut la).cast::<u32>(), (&raw mut lb).cast::<u32>(), (&raw mut lc).cast::<u32>());
    unsafe {
        let mut p = c;
        *(a as *mut [u32; 4]) = *(b as *const [u32; 4]);
        for _ in 0..n {
            poke(p.add(1));
            p = a;
            s = s * 3 ^ *b.add(1) as u64;
        }
        for j in 0..4 {
            s = s * 3 ^ *a.add(j) as u64 ^ (*b.add(j) as u64) << 9 ^ (*c.add(j) as u64) << 19;
        }
    }
    s
}
fn main() {
    for n in [0, 1, 2, 5, 8] {
        println!("{n} {}", copy(hide(29), hide(n)));
    }
}
R
rustc -Copt-level=3 p.rs -o stock
./stock >want
for o in 0 1 2 3; do
    FILL_LOG="$t/used-$o" rustc -Copt-level="$o" -Zcodegen-backend="$so" p.rs -o ours
    awk -F '\t' '$3 != "ours" { exit 1 } { n += $2 } END { if (!n) exit 1 }' "used-$o"
    ./ours | cmp - want
    echo "opt-level $o matched stock"
done
