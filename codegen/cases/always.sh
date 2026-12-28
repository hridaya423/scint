#!/bin/bash
# always.sh: output and backtraces without optimization, against stock: `#[inline(always)]` functions have no frame of their own.
here=$(cd "$(dirname "$0")" && pwd); d=$(mktemp -d); trap 'rm -rf "$d"' EXIT; export RUSTC_BOOTSTRAP=1 RUSTUP_TOOLCHAIN=1.100.0; unset OPT ALWAYS
so=${SO:-$here/../fill/target/release/libfill.so}; bad=0
for g in "-Cdebuginfo=0" "-Cdebuginfo=0 -Cstrip=debuginfo" "-Cdebuginfo=1" "-Cdebuginfo=2"; do for o in 0; do
  rustc --edition 2024 -Copt-level=$o $g -o $d/s $here/always/main.rs 2>/dev/null || exit 1
  FILL_LOG=$d/log rustc --edition 2024 -Copt-level=$o $g -Zcodegen-backend=$so -o $d/o $here/always/main.rs 2>/dev/null || exit 1
  for r in unset 1 full; do
    for k in s o; do
      (cd $d; cp $k bb; if [ $r = unset ]; then env -u RUST_BACKTRACE ./bb; else RUST_BACKTRACE=$r ./bb; fi >$k.t 2>&1; echo "exit $?" >>$k.t; sed -E 's/0x[0-9a-f]+//g; s/\([0-9]+\)//' $k.t >$k.u)
    done
    if cmp -s $d/s.u $d/o.u; then echo "same: opt-level $o $g, RUST_BACKTRACE $r"; else echo "WRONG: opt-level $o $g, RUST_BACKTRACE $r"; diff $d/s.u $d/o.u | head -12 | cut -c1-200; bad=1; fi
  done
done; done
exit $bad
