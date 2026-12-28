#!/bin/bash
# linkers.sh: every linker on this machine takes our objects, with stock's result and stock's messages: a program, a macro crate, a cdylib and a dylib.
# GNU ld and gold look at types of names that lld ignores. WILD=/path/wild-ld adds Wild; OURS="cargo +NAME" tests a toolchain. NEED: linkers that must be there.
here=$(cd "$(dirname "$0")/.." && pwd); d=$(mktemp -d); trap 'rm -rf "$d"' EXIT; bad=0; cp -r $here/cases/linkers $d/p; cd $d/p; tried=; export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0}
lib=lib/rustlib/x86_64-unknown-linux-gnu/lib; sys=$(rustc --print sysroot)/$lib
[ -z "${OURS:-}" ] || sys=$sys:$(unset RUSTUP_TOOLCHAIN; rustc ${OURS#cargo } --print sysroot)/$lib
[ -z "${WILD:-}" ] || { mkdir $d/wild; ln -s $WILD $d/wild/ld; }
row() { # LINKER MODE
  local l=$1 m=$2 k= p=debug x= e=() w g t=$d/$1-$2
  g="-Clink-arg=-fuse-ld=$l"; [ $l != wild ] || g="-Clink-arg=-B$d/wild"
  [ $m = dev ] || { k=--release; p=release; }; [ $m != fat ] || e=(CARGO_PROFILE_RELEASE_LTO=fat FILL_LTO=1); [ $m != dylib ] || x=--features=d
  for w in stock ours; do local c=cargo; [ $w = stock ] || c=${OURS:-bash $here/cargo.sh}
    # Without RUSTUP_TOOLCHAIN `cargo +NAME` could not choose.
    ( [ $w = stock ] || [ -z "${OURS:-}" ] || unset RUSTUP_TOOLCHAIN
      env RUSTC_BOOTSTRAP=1 "${e[@]}" RUSTFLAGS="-Zunstable-options -Clinker=gcc -Clink-self-contained=-linker -Clinker-features=-lld $g" LOG=$t.log FILL_LOG=$t.log CARGO_TARGET_DIR=$t-$w $c build $k $x -p linkers -p c ) >$t-$w.err 2>&1
    echo "exit $?" >$t-$w.out; LD_LIBRARY_PATH=$t-$w/$p/deps:$t-$w/$p:$sys $t-$w/$p/linkers $t-$w/$p/libc.so >>$t-$w.out 2>/dev/null; echo "exit $?" >>$t-$w.out
  done
  if cmp -s $t-stock.out $t-ours.out && [ $(grep -c "exit 0" $t-ours.out) = 2 ] && [ $(grep -c "^warning" $t-stock.err) = $(grep -c "^warning" $t-ours.err) ] && grep -q 'ours$' $t.log && ! grep -qv 'ours$' $t.log
  then echo "same: $l $m"; else echo "WRONG: $l $m"; diff $t-stock.out $t-ours.out; grep -E "mismatch|undefined|^error|warning" $t-ours.err | cut -c1-250 | head -5; grep -v 'ours$' $t.log | sort -u | head -5; fi
}
for l in bfd gold lld mold wild; do
  if [ $l = wild ]; then [ -n "${WILD:-}" ] || continue; else command -v ld.$l >/dev/null || command -v $l >/dev/null || continue; fi
  tried="$tried $l"; for m in dev release fat dylib; do row $l $m >$d/$l-$m.row & done; wait; cat $d/$l-*.row
done
grep -q WRONG $d/*.row && bad=1; echo "linkers:$tried"; for n in ${NEED:-bfd lld}; do case "$tried " in *" $n "*) ;; *) echo "WRONG: no $n here"; bad=1;; esac; done
exit $bad
