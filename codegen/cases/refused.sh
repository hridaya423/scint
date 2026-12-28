#!/bin/bash
# refused.sh: what happens to a function whose form a pass breaks. Each pass is broken in turn, then all of them: without LTO, with thin and with
# fat LTO, and while a library writes its forms. The program must be right, the user must see nothing, and the log must say who made the function.
# TIMES=1 also compares the running time with stock's.
here=$(cd "$(dirname "$0")/.." && pwd); d=$(mktemp -d); trap 'rm -rf $d' EXIT; bad=0
export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0} CARGO_INCREMENTAL=0 CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
cp -r $here/cases/refused $d/src; cd $d/src/run; cargo generate-lockfile -q --offline
passes=$(sed -n 's/.*check("\([a-z0-9 ]*\)", .*/\1/p' $here/opt/src/lib.rs $here/opt/src/unit.rs; grep -oE 'check(_late)?\("[a-z0-9]*"' $here/fill/src/emit.rs | cut -d'"' -f2; echo ways; echo loops)
passes=$(echo "$passes" | grep -v ' ' | sort -u)
CARGO_TARGET_DIR=$d/stock cargo build -q --release || exit 1; want=$($d/stock/release/run)
# Milliseconds, best of 5.
ms() { for i in 1 2 3 4 5; do s=$(date +%s%N); $1 20000 >/dev/null; echo $((($(date +%s%N) - s) / 1000000)); done | sort -n | head -1; }
one() { # LTO WHEN PASS
  n=$1-$2-$3; p=$d/$n; rm -f $d/$n.log*
  FILL_LTO=1 FILL_BREAK=$2:$3:8hot_loop CARGO_PROFILE_RELEASE_LTO=$1 LOG=$d/$n.log CARGO_TARGET_DIR=$p bash $here/cargo.sh build -q --release >$p.out 2>&1; c=$?
  got=$($p/release/run 2>&1); w=$(grep -vE 'ours$|AVX' $d/$n.log | cut -f2-); say=
  [ $c = 0 ] && [ "$got" = "$want" ] || say="exit $c, '$got' instead of '$want'"
  [ ! -s $p.out ] || say="$say, the user sees: $(head -3 $p.out)"
  # Broken in the join: only this one function, and it is ours. Otherwise LLVM has the unit.
  if [ -n "$w" ] && [ $1 != off ] && [ $2 = form ]; then echo "$w" | grep -qv "^1	made again" && say="$say, not made again: $(echo "$w" | head -3)"; fi
  [ -n "$w" ] || [ $3 != all ] || say="$say, nothing in the log"
  [ -z "$say" ] || echo "WRONG $n: $say"
  t=; [ -n "$TIMES" ] && [ -z "$say" ] && t="$(ms $p/release/run) ms, stock $(ms $d/stock/release/run)"
  [ -z "$TIMES" ] || echo "$n: ${t} $([ -n "$w" ] && echo "$w" | head -1 | cut -c1-150)"
  [ -z "$w" ] || echo hit >$d/$n.hit; rm -rf $p; }
for l in off thin fat; do for w in form store; do [ $l$w = offstore ] && continue
  for p in $passes all; do while [ $(jobs -rp | wc -l) -ge $([ -n "$TIMES" ] && echo 1 || nproc) ]; do wait -n; done; one $l $w $p & done; wait
  echo "$l, $w, without effect: $(for p in $passes all; do [ -e $d/$l-$w-$p.hit ] || echo -n "$p "; done)"
  echo "$l, $w: $(ls $d/$l-$w-*.hit | wc -l) of $(echo $passes all | wc -w) faults had to be repaired"; done; done >$d/all
cat $d/all; grep -q WRONG $d/all && bad=1; exit $bad
