#!/bin/bash
# frame.sh: A13. At every instruction of a function that probes its stack in a loop, gdb finds the caller. Needs gdb.
export FILL_VARS=1 # what we write for optimized code, although such crates go to LLVM for now
command -v gdb >/dev/null || { echo "needs gdb: nothing was tested"; exit 1; }
here=$(cd "$(dirname "$0")" && pwd); d=$(mktemp -d); trap 'rm -rf "$d"' EXIT; c=0
for o in 0 1 3; do
  RUSTC_BOOTSTRAP=1 rustc +1.100.0 -g -Copt-level=$o -Zcodegen-backend="$here/../fill/target/release/libfill.so" "$here/frame/p.rs" -o "$d/p$o" || exit 1
  out=$(timeout -k 5 60 gdb -q -batch -x "$here/frame/g.py" "$d/p$o" 2>&1); echo "opt-level $o: $(grep '^steps' <<<"$out")"
  grep -q '^GOOD' <<<"$out" || { echo "WRONG at opt-level $o"; grep -m5 'BAD\|rror' <<<"$out"; c=1; }
done
exit $c
