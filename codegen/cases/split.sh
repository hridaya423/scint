# split.sh: refused functions beside ours, against LLVM's output. Debug, release, release with one unit, and with panics.
cd "$(dirname "$0")/split" || exit 1; bad=0; t=$(mktemp -d); trap 'rm -rf $t' EXIT
for how in "" "--release" "--release --config profile.release.codegen-units=1" "--release --config profile.release.opt-level=1" "--config profile.dev.incremental=false"; do
  k=$((k+1))
  for b in split more; do
    CARGO_TARGET_DIR=$t/l RUSTUP_TOOLCHAIN=1.100.0 cargo run -q --bin $b $how >$t/a 2>$t/err && [ -s $t/a ] || { echo "stock cannot build or run the test: $b $how"; tail -20 $t/err; exit 2; }
    LOG=$t/log CARGO_TARGET_DIR=$t/o$k timeout -k 5 100 bash ../../cargo.sh run -q --bin $b $how >$t/b 2>$t/err || { echo "fails: $b $how"; grep -vE "^warning" $t/err | head -20; bad=1; continue; }
    cmp $t/a $t/b && echo "same, $(wc -l <$t/b) lines: $b $how" || { bad=1; diff $t/a $t/b | head -6; }
  done
done
bash ../../share.sh $t/log; exit $bad
