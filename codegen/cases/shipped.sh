#!/bin/bash
# shipped.sh: the library as in the package: no variable changes its code, and LTO is on by itself.
here=$(cd "$(dirname "$0")/.." && pwd); t=$(mktemp -d); trap 'rm -rf $t' EXIT; bad=0; export RUSTC_BOOTSTRAP=1 RUSTUP_TOOLCHAIN=1.100.0
(cd $here/fill && FILL_HASH=$(cat $(ls ../*/src/*.rs | LC_ALL=C sort) | sha256sum | cut -c1-16) CARGO_TARGET_DIR=$here/fill/target/shipped cargo build --release --features shipped) >$t/build 2>&1 || { tail -20 $t/build; exit 1; }
so=$here/fill/target/shipped/release/libfill.so; dev=$here/fill/target/release/libfill.so
switches=$(sed -n 's/^switches="\(.*\)"$/\1/p' $here/cargo.sh)
unset $switches
for o in 0 2 3; do
  s="rustc --edition 2024 -Copt-level=$o -Ccodegen-units=1 --emit=obj --crate-name p $here/cases/always/main.rs"
  $s -Zcodegen-backend=$dev -o $t/dev.o 2>/dev/null || exit 1
  $s -Zcodegen-backend=$so -o $t/a.o 2>/dev/null || exit 1
  (for v in $switches; do case $v in OPT) export OPT=$((o ? 0 : 2));; *) export $v=1;; esac; done; FILL_LOG=$t/log $s -Zcodegen-backend=$so -o $t/b.o 2>/dev/null) || exit 1
  cmp $t/a.o $t/b.o && cmp $t/a.o $t/dev.o && echo "same: opt-level $o" || { echo "WRONG: opt-level $o"; bad=1; }
done
grep -vE 'ours$|AVX|called by those' $t/log && bad=1
rustc --edition 2024 -O --crate-type rlib -Clinker-plugin-lto -Zcodegen-backend=$so --crate-name l -o $t/libl.rlib $here/cases/shipped/lib.rs || exit 1
objdump -h $t/libl.rlib 2>/dev/null | grep -q scint.form && echo "forms for LTO" || { echo "WRONG: no form for LTO"; bad=1; }
rustc --edition 2024 -O -Clto=fat -Zcodegen-backend=$so --extern l=$t/libl.rlib -o $t/m $here/cases/shipped/main.rs && [ "$($t/m)" = "42 [1, 4, 9]" ] && echo "LTO program right" || { echo "WRONG: LTO program"; bad=1; }
exit $bad
