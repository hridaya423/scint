#!/usr/bin/env bash
# rustc goes serial for a check of a crate whose saved graph is small. It recognises Cargo's
# automatic thread number by its text, so a new default in Cargo silently turns this off.
# Linux with strace. Usage: test-small-check-path.sh TOOLCHAIN
set -eu
rustc="$1/bin/rustc"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
echo 'pub fn f() -> u32 { 1 }' > lib.rs

threads_started() {
    CARGO_CRATE_NAME=x strace -f -qq -e trace=clone,clone3 -o trace "$rustc" \
        --scint=ohm-shared-stages --scint=public-api-hash "--scint=threads=$1" --scint=ohm-caller-local-cgus \
        --edition=2024 --crate-type=lib --crate-name=x --emit=metadata -Cmetadata=abc \
        -Cincremental="$work/incremental-$2" --out-dir="$work" lib.rs >/dev/null
    grep -c 'CLONE_THREAD' trace || true
}

failed=0
for threads in 4 8; do
    threads_started 1 "serial$threads" >/dev/null
    serial=$(threads_started 1 "serial$threads")
    first=$(threads_started "$threads" "$threads")
    second=$(threads_started "$threads" "$threads")
    echo "threads=$threads: started serial=$serial without a graph=$first with a small graph=$second"
    [ "$first" -gt "$serial" ] && [ "$second" -eq "$serial" ] || failed=1
done
[ "$failed" -eq 0 ] && echo PASS || { echo FAIL; exit 1; }
