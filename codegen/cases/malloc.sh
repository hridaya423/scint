#!/bin/bash
# The allocator's functions inside a program with LTO: every path of alloc, alloc_zeroed, realloc and dealloc, small and large
# alignments, sizes below the alignment, std's allocator and the program's own. Same output as stock.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd); t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0} FILL_LTO=1 LOG=$t/log
mkdir -p "$t/src"; cp "$here/cases/malloc/main.rs" "$t/src/"; cd "$t"
printf '[package]\nname = "al"\nversion = "0.0.0"\nedition = "2024"\n[features]\nown = []\n[workspace]\n[profile.release]\nlto = true\n' >Cargo.toml
for f in "" "--features own"; do
  CARGO_TARGET_DIR=stock cargo build -q --release $f; CARGO_TARGET_DIR=ours bash "$here/cargo.sh" build -q --release $f
  stock/release/al >a; ours/release/al >b; cmp a b || { echo "malloc: another output with '$f'"; exit 1; }
done
grep -q '^lto.*ours$' log || { echo "malloc: the join was not ours"; exit 1; }
echo "malloc: ok"
