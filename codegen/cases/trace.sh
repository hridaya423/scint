# trace.sh: backtraces of our functions against stock's: names, files, lines, inlined calls. Columns are not printed by std's short form for frames of std.
cd "$(dirname "$0")/trace" || exit 1; bad=0; t=$(mktemp -d); trap 'rm -rf $t' EXIT; export RUST_BACKTRACE=1
for how in "" "--release" "--release --config profile.release.debug=1" "--release --config profile.release.debug=\"line-tables-only\"" "--release --config profile.release.opt-level=1"; do
  k=$((k+1))
  CARGO_TARGET_DIR=$t/l RUSTUP_TOOLCHAIN=1.100.0 cargo run -q $how >$t/a 2>&1; [ $(wc -l <$t/a) -gt 40 ] || { cat $t/a; exit 2; }
  LOG=$t/log CARGO_TARGET_DIR=$t/o timeout -k 5 100 bash ../../cargo.sh run -q $how >$t/b 2>&1
  sed -i -E "s/\([0-9]+\) panicked/panicked/" $t/a $t/b
  cmp -s $t/a $t/b && echo "same, $(wc -l <$t/b) lines: $how" || { bad=1; echo "differs: $how"; diff $t/a $t/b | head -${LINES_OUT:-30}; }
  [ "$(command -v llvm-dwarfdump)" ] && for f in $t/o/*/trace; do llvm-dwarfdump --verify $f 2>&1 | grep -iE "^error|No errors" | sort | uniq -c | head -4; done
done
exit $bad
