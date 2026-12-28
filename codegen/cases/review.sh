# review.sh: programs that the outside review found wrong, with stock and with ours at each opt-level and with OPT=0: same output, same exit.
cd "$(dirname "$0")/review" || exit 1; t=$(mktemp -d); trap 'rm -rf $t' EXIT; export RUSTC_BOOTSTRAP=1 RUSTUP_TOOLCHAIN=1.100.0; bad=0
so=$(cd ../../fill/target/release && pwd)/libfill.so
for f in *.rs; do n=${f%.rs}; link=
  [ ! -f $n.c ] || { cc -O2 -c $n.c -o $t/$n.o; link=-Clink-arg=$t/$n.o; }
  for flags in "-Copt-level=0" "-Copt-level=1" "-Copt-level=3 -Ccodegen-units=1"; do
    rustc --edition 2021 -Awarnings $flags $link $f -o $t/stock || bad=1; $t/stock >$t/stock.txt 2>&1; echo "exit $?" >>$t/stock.txt
    for o in "" 0 2; do rm -f $t/ours $t/log
      (if [ -n "$o" ]; then export OPT=$o; fi; FILL_LOG=$t/log rustc --edition 2021 -Awarnings $flags $link -Zcodegen-backend=$so $f -o $t/ours); timeout 10 $t/ours >$t/ours.txt 2>&1; echo "exit $?" >>$t/ours.txt
      llvm=$(cut -f3 $t/log | grep -vc '^ours')
      if cmp -s $t/stock.txt $t/ours.txt && { [ $llvm = 0 ] || [ $n = va-table ]; }; then echo "same: $n $flags OPT=$o$([ $llvm = 0 ] || echo ", units by LLVM: $llvm")"; else bad=1; echo "WRONG: $n $flags OPT=$o (units by LLVM: $llvm)"; diff $t/stock.txt $t/ours.txt | head -6; fi
    done
  done
done; exit $bad
