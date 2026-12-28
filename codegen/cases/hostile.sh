# hostile.sh: single programs that were written to break a pass, against stock: debug, release, and fat and thin LTO, each with unwinding and with abort.
here=$(cd "$(dirname "$0")" && pwd); d=$(mktemp -d); trap 'rm -rf "$d"' EXIT; export RUSTUP_TOOLCHAIN=1.100.0; bad=0
for f in $here/hostile/*.rs; do
  n=$(basename $f .rs); mkdir -p $d/p/src; cp $f $d/p/src/main.rs; printf '[package]\nname = "p"\nversion = "0.0.0"\nedition = "2021"\n[workspace]\n' >$d/p/Cargo.toml; cd $d/p
  for how in "" "--release" "--release --config profile.release.lto=\"fat\"" "--release --config profile.release.lto=\"thin\""; do for p in unwind abort; do
    [ -z "$how" ] && k=dev || k=release; c="$how --config profile.$k.panic=\"$p\""
    CARGO_TARGET_DIR=$d/a cargo run -q $c >$d/1 2>$d/e1; r1=$?; [ -s $d/1 ] || { echo "stock prints nothing: $n $c"; tail -3 $d/e1; exit 2; }
    LOG=$d/log FILL_LTO=1 CARGO_TARGET_DIR=$d/b bash $here/../cargo.sh run -q $c >$d/2 2>$d/e2; r2=$?
    if [ $r1 = $r2 ] && cmp -s $d/1 $d/2; then echo "same, $(wc -l <$d/2) lines, exit $r2: $n $c"; else echo "WRONG: $n $c exits $r1 $r2"; diff $d/1 $d/2 | head -5; bad=1; fi; done; done
done
bash $here/../share.sh $d/log; grep -c panic $d/log | grep -qx 0 || { echo "WRONG: a panic in the code generator"; bad=1; }; exit $bad
