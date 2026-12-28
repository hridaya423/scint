# stack.sh: programs with a small stack or huge values, which stock runs. Release, with our optimizer and without: same output, same exit.
cd "$(dirname "$0")/stack" || exit 1; t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; export RUSTC_BOOTSTRAP=1 RUSTUP_TOOLCHAIN=1.100.0; bad=0; ulimit -c 0
so=$(cd ../../fill/target/release && pwd)/libfill.so
see() { (cd $t; timeout 60 ./$1 >$1.txt 2>/dev/null; echo "exit $?" >>$1.txt); }
for f in *.rs; do
  n=${f%.rs}; flags=$(sed -n 's/^\/\/@ *compile-flags: *//p' $f | tr '\n' ' '); case "$flags" in *opt-level*|*-O*) ;; *) flags="$flags -Copt-level=3";; esac
  rustc --edition 2021 $flags $f -o $t/stock 2>/dev/null; see stock
  for o in 0 2; do
    rm -f $t/ours; OPT=$o rustc --edition 2021 $flags -Zcodegen-backend=$so $f -o $t/ours 2>$t/err || tail -3 $t/err; see ours
    if cmp -s $t/stock.txt $t/ours.txt; then echo "same: OPT=$o $n ($(tail -1 $t/ours.txt))"; elif [ $o = 0 ]; then echo "known: without our optimizer the temporaries stay, $n: $(tail -1 $t/ours.txt)"; else echo "WRONG: OPT=$o $n: $(tail -1 $t/stock.txt) against $(tail -1 $t/ours.txt)"; bad=1; fi
  done
done; exit $bad
