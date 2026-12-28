# ui.sh: faults that rustc's own ui tests found, against stock: aligned functions, options that change code, vectors in memory, warnings twice.
cd "$(dirname "$0")/ui" || exit 1; t=$(mktemp -d); trap 'rm -rf $t' EXIT; export RUSTC_BOOTSTRAP=1 RUSTUP_TOOLCHAIN=1.100.0; bad=0
so=$(cd ../../fill/target/release && pwd)/libfill.so
one() {
  [ $2 = ours ] && b="-Zcodegen-backend=$so" || b=
  mkdir -p $t/$1/$2; FILL_LOG=$t/$1/log rustc --edition 2021 $3 $b -o $t/$1/$2/a $4 2>$t/$1/$2.txt; echo "rustc $?" >>$t/$1/$2.txt
  [ -x $t/$1/$2/a ] && { (cd $t/$1/$2; ./a) >>$t/$1/$2.txt 2>&1; echo "exit $?" >>$t/$1/$2.txt; }
}
k=0
check() { k=$((k+1)); one $k stock "$1" $2 2>/dev/null; one $k ours "$1" $2 2>/dev/null
  if cmp -s $t/$k/stock.txt $t/$k/ours.txt; then echo "same: $2 $1 ($(tail -1 $t/$k/ours.txt); LLVM: $(cut -f3 $t/$k/log | grep -v '^ours' | sort -u | paste -sd, -))"; else bad=1; echo "differs: $2 $1"; diff $t/$k/stock.txt $t/$k/ours.txt | head -8; fi; }
for o in "-Copt-level=0" "-Copt-level=3" "-Copt-level=0 -Cincremental=$t/inc"; do
  check "$o" 01-fn-align.rs; check "$o -Zmin-function-alignment=64" 01-fn-align.rs; check "$o -Zstack-protector=all" 02-stack-protector.rs
  check "$o" 03-simd-bitmask-ice.rs; check "$o -Zdeduplicate-diagnostics=no" 04-lint-twice.rs
done
for x in -Cforce-frame-pointers=yes -Crelocation-model=static -Zcf-protection=full -Zinstrument-mcount=no -Ztls-model=initial-exec "-g -Csplit-debuginfo=unpacked" "-g -Cdwarf-version=2" "-g -Cdwarf-version=5"; do check "$x" 04-lint-twice.rs; done
exit $bad
