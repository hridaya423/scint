#!/bin/bash
# The contract at the border between two compilers' code. A = stock at each level, B = ours at each level, each calls the other.
# SO=our library. STOCK=1 also runs stock against stock, which must be right too, or the contract written down in kinds.rs is wrong.
# RARE=1: f16 and f128 instead, where a part of our side is LLVM's.
set -u; here=$(cd "$(dirname "$0")" && pwd); d=$(mktemp -d); cd "$d"; ours="-Zcodegen-backend=$SO"; bad=0
R="rustc --edition 2024 -Cembed-bitcode=no -Coverflow-checks=off -Awarnings ${RARE:+--cfg rare}"
$R -O --crate-type rlib $here/contract/kinds.rs || exit 2
for l in 0 1 2 3; do mkdir a$l b$l s$l
  $R -Copt-level=$l --crate-type rlib --crate-name sa --extern kinds=libkinds.rlib $here/contract/side.rs -o a$l/libsa.rlib &
  $R -Copt-level=$l --crate-type rlib --crate-name sb --extern kinds=libkinds.rlib $here/contract/side.rs -o s$l/libsb.rlib &
  FILL_LOG=$d/log$l $R -Copt-level=$l "$ours" --crate-type rlib --crate-name sb --extern kinds=libkinds.rlib $here/contract/side.rs -o b$l/libsb.rlib &
done; wait
for l in 0 1 2 3; do
  [ -e a$l/libsa.rlib ] && [ -e s$l/libsb.rlib ] && [ -e b$l/libsb.rlib ] || { echo "a side does not compile"; exit 2; }
  # Without this the whole test may compare LLVM with LLVM.
  awk -F'\t' -v l=$l '$3=="ours"{n+=$2} $3!="ours"{m+=$2; w=$3} END{print "level " l ": " n+0 " functions ours, " m+0 " by LLVM " w; exit !(n>100 && !m)}' log$l || [ -n "${RARE:-}" ] || { echo "not all of our side is ours"; bad=1; }
done
for sides in ${STOCK:+s} b; do for a in 0 1 2 3; do for b in 0 1 2 3; do
  $R --extern kinds=libkinds.rlib --extern sa=a$a/libsa.rlib --extern sb=$sides$b/libsb.rlib -L . $here/contract/main.rs -o x$sides$a$b || { bad=1; continue; }
  ./x$sides$a$b 2> err$sides$a$b > out; c=$?; [ $c = 0 ] || bad=1
  echo "stock $a, $([ $sides = b ] && echo ours || echo stock) $b: exit $c, $(cat out)"; [ $c = 0 ] || sed 's/: 0x.*//;s/ gave.*//' err$sides$a$b | sort | uniq -c | sort -rn | head -${SHOW:-6}
done; done; done
# The same with C on the other side, each C compiler at three levels.
[ -n "${RARE:-}" ] || for cc in gcc clang; do command -v $cc >/dev/null || { echo "no $cc: C part not done"; bad=1; continue; }; for o in 0 2 3; do
  $cc -O$o -fno-strict-aliasing -w -c $here/contract/both.c -o both.o && rm -f libboth.a && ar rc libboth.a both.o || { bad=1; continue; }
  for sides in ${STOCK:+s} b; do for b in 0 1 2 3; do
    $R --extern kinds=libkinds.rlib --extern sb=$sides$b/libsb.rlib -L . $here/contract/c.rs -o xc 2>errc || { head -5 errc; bad=1; continue; }
    ./xc 2>errc >out; c=$?; [ $c = 0 ] || bad=1
    echo "$cc $o, $([ $sides = b ] && echo ours || echo stock) $b: exit $c, $(cat out)"; [ $c = 0 ] || sed 's/: 0x.*//;s/ gave.*//' errc | sort | uniq -c | sort -rn | head -${SHOW:-6}
  done; done; done; done
rm -rf "$d"; exit $bad
