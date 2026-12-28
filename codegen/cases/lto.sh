#!/bin/bash
# LTO through our join beside stock: fat and thin, unwinding and abort, each crate at opt-level 3 or at s. No warning or error may appear that
# stock does not have, the programs print the same, and a program that is all s has stock's bytes.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd); t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0} FILL_LTO=1 LOG=$t/log
cp -r "$here/cases/lto/." "$t/"; cd "$t"; bad=0
one() { # NAME LTO PANIC LEVELS(low small app) [FILL_BREAK]
  local name=$1 l=$4; { printf '[workspace]\nmembers = ["low", "small", "app"]\nresolver = "3"\n[profile.release]\nlto = "%s"\npanic = "%s"\n' $2 $3; set -- $l
    [ "$1$2$3" = sss ] && echo 'opt-level = "s"' || { [ $1 = 3 ] || echo '[profile.release.package.low]
opt-level = "s"'; [ $2 = 3 ] || echo '[profile.release.package.small]
opt-level = "s"'; [ $3 = 3 ] || echo '[profile.release.package.app]
opt-level = "s"'; }; } >Cargo.toml
  rm -rf t; mkdir t; : >log
  CARGO_TARGET_DIR=$t/t/s cargo build --release >t/s.out 2>&1
  CARGO_TARGET_DIR=$t/t/o bash "$here/cargo.sh" build --release >t/o.out 2>&1 || { echo "$name: does not build"; cat t/o.out; bad=1; return; }
  for w in s o; do grep -v "Compiling\|Blocking\|Finished\|Locking" t/$w.out >t/$w.said || true; for a in "" x; do { t/$w/release/app $a; } >>t/$w.run 2>/dev/null || echo "status $?" >>t/$w.run; done; done
  cmp -s t/s.said t/o.said || { echo "$name: other messages"; cat t/o.said; bad=1; }
  cmp -s t/s.run t/o.run || { echo "WRONG $name"; diff t/s.run t/o.run | head; bad=1; }
  if [ "$l" = "s s s" ]; then cmp -s t/s/release/app t/o/release/app || { echo "$name: not stock's bytes"; bad=1; }; else grep -q "^lto" log || { echo "$name: not through our join"; bad=1; }; fi
  echo "$name $(stat -c %s t/s/release/app t/o/release/app | tr '\n' ' ') $(grep -a "^lto" log | cut -f2- | tr '\n\t' '; ')"
}
for l in fat thin; do for p in unwind abort; do for v in "3 3 3" "s s s" "3 s 3" "s 3 3" "3 3 s" "s s 3" "3 s s" "s 3 s"; do one "$l $p $v" $l $p "$v"; done; done; done
export FILL_BREAK=round; one "a panic in the join" fat unwind "3 3 3"; grep -q "made again .*: a panic in the code generator" log || { echo "FILL_BREAK did nothing"; bad=1; }
exit $bad
