#!/bin/bash
# Constants of f16 and f128 in functions without a variable of that type: only those functions go to LLVM, not the whole crate.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd); t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0} RUSTC_BOOTSTRAP=1
mkdir -p "$t/src"; cd "$t"; printf '[package]\nname = "half"\nversion = "0.0.0"\nedition = "2024"\n[workspace]\n' >Cargo.toml
cat >src/main.rs <<'R'
#![feature(f16, f128)]
use std::hint::black_box;
#[inline(never)] fn whole() -> u32 { black_box(1.5_f16 as u32) }
#[inline(never)] fn bits() -> u16 { black_box(f16::MAX.to_bits()) }
#[inline(never)] fn wide() -> i64 { black_box(-7.25_f128 as i64) }
#[inline(never)] fn ours(n: u32) -> u32 { (0..n).map(|k| k.wrapping_mul(k)).sum() }
fn main() { println!("{} {} {} {}", whole(), bits(), wide(), ours(black_box(9))); }
R
for m in "" --release; do
  rm -f log; cargo run -q $m >a; LOG=$t/log CARGO_INCREMENTAL=0 bash "$here/cargo.sh" run -q $m >b; cmp a b || { echo "half: another output $m"; exit 1; }
  awk -F'\t' '$3 == "ours" { n += $2 } END { exit n < 2 }' log || { echo "half: the crate went to LLVM $m"; cat log; exit 1; }
done
echo "half: ok"
