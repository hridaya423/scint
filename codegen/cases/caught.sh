#!/bin/bash
# A panic of our generator gives the function to LLVM. The user sees no message and no rustc-ice file; the log has the place.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd); t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; cd "$t"
export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0} RUSTC_BOOTSTRAP=1 FILL_LOG=$t/log
for w in "the code generator" filling; do for o in 0 3; do
  FILL_BREAK=breaks_here; [ "$w" = filling ] && FILL_BREAK=fill:breaks_here; export FILL_BREAK
  rm -f log; rustc -Copt-level=$o -Zcodegen-backend="$here/fill/target/release/libfill.so" "$here/cases/caught/main.rs" -o p 2>err || { echo "$w, opt-level $o does not build"; cat err; exit 1; }
  [ ! -s err ] || { echo "$w, opt-level $o prints:"; head -5 err; exit 1; }
  ls | grep -q rustc-ice && { echo "$w, opt-level $o leaves a rustc-ice file"; exit 1; }
  grep -q "a panic in $w: lib.rs:[0-9]*: FILL_BREAK" log || { echo "$w, opt-level $o: the log does not say it"; cat log; exit 1; }
  [ "$(./p)" = 6 ] || { echo "WRONG result: $w, opt-level $o"; exit 1; }
done; done
echo "caught panics are silent"
