#!/bin/bash
# Backtraces of a program with LTO and line tables against stock's: calls inlined across crates of the workspace, of a registry and of std, two
# crates whose files have the same relative path, and paths that the user has rewritten. A crate that our join cannot take is LLVM's as a whole.
export FILL_VARS=1 # what we write for optimized code, although such crates go to LLVM for now
set -u
here=$(cd "$(dirname "$0")/.." && pwd); t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0} FILL_LTO=1
cp -r "$here/cases/lines" "$t/p"; cd "$t/p"; bad=0
# What calls `app::main` stands in std's compiled code, or stock put it into C's `main`, which has no lines. In a program that has lines only in parts,
# what else was inlined shows: only frames of crates that have lines count then.
frames() { awk -v part="${name##* }" '/^ *[0-9]+: /{held=$0; name=$0; sub(/^ *[0-9]+: */,"",name); if(!skip && part!="without") print; next} /^ +at /{if(!skip && part=="without" && $0 !~ /rustc|libc|nptl|sysdeps/) print name; if(!skip && (part!="without" || $0 !~ /rustc|libc|nptl|sysdeps/)) print; if(held ~ /[ :](app(\[[0-9a-f]+\])?::)?main$/ && /main[.]rs:/) skip=1; next} {skip=0; print}'; }
one() { # NAME JOINS FLAGS CARGO'S ARGUMENTS
  local name=$1 joins=$2 flags=$3 n; shift 3; n=$((++k)); mkdir "$t/$n"
  RUSTFLAGS="$flags" CARGO_TARGET_DIR=$t/$n/s cargo build --release "$@" >"$t/$n/s.out" 2>&1 & 
  RUSTFLAGS="$flags" LOG=$t/$n/log CARGO_TARGET_DIR=$t/$n/o bash "$here/cargo.sh" build --release "$@" >"$t/$n/o.out" 2>&1 || { echo "$name: does not build"; tail -20 "$t/$n/o.out"; bad=1; }
  wait
  for w in s o; do for how in 1 full; do RUST_BACKTRACE=$how "$t/$n/$w/release/app" 2>&1 | sed -E 's/\([0-9]+\) panicked/panicked/; s/0x[0-9a-f]+/ADDR/g'; done | frames >"$t/$n/$w.run"; done
  [ "$(grep -c 'lib.rs' "$t/$n/s.run")" -gt 10 ] || { echo "$name: stock shows no lines"; head -20 "$t/$n/s.run"; bad=1; }
  if [ "${name##* }" = kept ] || cmp -s "$t/$n/s.run" "$t/$n/o.run"; then echo "$name: same, $(wc -l <"$t/$n/o.run") lines, $(stat -c %s "$t/$n/s/release/app" "$t/$n/o/release/app" | tr '\n' ' ')"; else echo "$name: DIFFERS"; diff "$t/$n/s.run" "$t/$n/o.run" | head -${LINES_OUT:-30}; bad=1; fi
  [ "$(grep -c '^lto.*ours$' "$t/$n/log")" = "$joins" ] || { echo "$name: not $joins joins"; bad=1; }
  if grep -aE 'panic in|not optimized|simple generator' "$t/$n/log"; then bad=1; fi
  # The linker drops parts of std's compiled code, and the lines of these point nowhere; with stock's LTO there are none. So nothing is dropped here.
  # A join without functions would be a program that LLVM made after all.
  [ "$joins" = 0 ] || awk -F'\t' '$1=="lto" && $2>20{ok=1} END{exit !ok}' "$t/$n/log" || { echo "$name: nothing in the join"; cat "$t/$n/log"; bad=1; }
  if [ "${name##* }" = kept ]; then llvm-dwarfdump --verify "$t/$n/o/release/app" >"$t/$n/v" 2>&1 || { echo "$name: llvm-dwarfdump complains"; grep -i "^error" "$t/$n/v" | sed 's/0x[0-9a-f]*//g' | sort | uniq -c | head -5; bad=1; }; fi
}
k=0; L=line-tables-only; p() { echo "--config profile.release.$1"; }
one "line tables, fat" 1 "" $(p debug=\"$L\")
one "debug = 1, fat" 1 "" $(p debug=1)
one "debug = 1, thin" 1 "" $(p debug=1) $(p lto=\"thin\")
one "abort" 1 "" $(p debug=\"$L\") $(p panic=\"abort\")
one "level 2" 1 "" $(p debug=1) $(p opt-level=2)
one "one crate without" 1 "" $(p debug=1) --config 'profile.release.package.far.debug=0'
one "only the program without" 1 "" $(p debug=0) --config 'profile.release.package.far.debug=1' --config 'profile.release.package.farther.debug="line-tables-only"' --config 'profile.release.package.near.debug=1'
one "all debug info, fat" 1 "" $(p debug=2)
one "all debug info, thin" 1 "" $(p debug=2) $(p lto=\"thin\")
one "all debug info, everything kept" 1 "-Clink-dead-code" $(p debug=2)
one "everything kept" 1 "-Clink-dead-code" $(p debug=1)
one "DWARF 5" 1 "-Cdwarf-version=5" $(p debug=1)
one "prefix to an absolute path" 1 "--remap-path-prefix=$PWD=/elsewhere" $(p debug=1)
one "prefix to a relative path" 0 "--remap-path-prefix=$PWD/vendor=v --remap-path-prefix=$PWD=w" $(p debug=1)
one "prefix to nothing" 0 "--remap-path-prefix=$PWD=" $(p debug=\"$L\")
export RUSTC_BOOTSTRAP=1
for how in object all none; do n=0; [ $how = none ] && n=1; one "trim-paths = $how" $n "" -Ztrim-paths $(p debug=1) --config "profile.release.trim-paths=\"$how\""; done
exit $bad
