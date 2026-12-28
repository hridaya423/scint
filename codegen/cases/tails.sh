#!/bin/bash
# tails.sh: jump tables whose arms end in the same stores, against stock. Without the check, which would send a wrong function to LLVM.
here=$(cd "$(dirname "$0")" && pwd); d=$(mktemp -d); trap 'rm -rf "$d"' EXIT; export RUSTC_BOOTSTRAP=1 RUSTUP_TOOLCHAIN=1.100.0; unset OPT FILL_CHECK
r="-Zcodegen-backend=${SO:-$here/../fill/target/release/libfill.so}"; bad=0
rustc -Copt-level=0 $here/tails/main.rs -o $d/s && $d/s >$d/stock || exit 1
for o in 1 2 3 s; do
  rustc $r -Copt-level=$o $here/tails/main.rs -o $d/o && $d/o >$d/ours || exit 1
  if cmp -s $d/stock $d/ours; then echo "same: opt-level $o"; else echo "WRONG: opt-level $o"; diff $d/stock $d/ours | head -4 | cut -c1-200; bad=1; fi
done; exit $bad
