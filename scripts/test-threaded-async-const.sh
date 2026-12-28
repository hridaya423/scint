#!/usr/bin/env bash
# with two or more front-end threads the compiler crashed on an async closure in a const argument.
# Usage: test-threaded-async-const.sh TOOLCHAIN     STOCK=1.100.0 RUNS=20
set -uo pipefail
candidate=${1:?usage: $0 TOOLCHAIN}
export CARGO_TERM_COLOR=never CARGO_INCREMENTAL=0
work=$(mktemp -d "${TMPDIR:-/tmp}/scint-async.XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/src"
printf '[package]\nname="app"\nversion="0.0.0"\nedition="2021"\n[workspace]\n' >"$work/Cargo.toml"
echo 'pub fn f<const N: u8>() -> u8 { N } pub fn g() -> u8 { f::<{ let _c = async || {}; 5 }>() }' >"$work/src/lib.rs"
cd "$work" || exit 2
failed=0
run() { # label, toolchain, extra environment...
    local label=$1 toolchain=$2 crashed=0 rest
    shift 2
    for _ in $(seq "${RUNS:-20}"); do
        rm -rf target
        env "$@" CARGO_HOME="$work/home" cargo "+$toolchain" check -q >out 2>&1 || crashed=$((crashed + 1))
    done
    if [ $crashed = 0 ]; then echo "ok   $label: ${RUNS:-20} checks"; else
        echo "FAIL $label: $crashed of ${RUNS:-20} checks failed"
        grep -m3 -E "^error|panicked" out
        failed=1
    fi
}
run "stock" "${STOCK:-1.100.0}" A=1
run "$candidate default" "$candidate" A=1
run "$candidate 8 threads" "$candidate" RUSTC_BOOTSTRAP=1 RUSTFLAGS=-Zthreads=8
exit $failed
