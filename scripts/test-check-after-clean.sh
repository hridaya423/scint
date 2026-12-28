#!/bin/bash
# Usage: scripts/test-check-after-clean.sh TOOLCHAIN
# Removing `target` must not leave `check` compiling what the following `build` built,
# and the top-level dep-info file must list the paths stock Cargo lists.
set -uo pipefail
TC=${1:?toolchain}
STOCK=${STOCK:-1.100.0}
export CARGO_NET_OFFLINE=true CARGO_TERM_COLOR=never SCINT_SHARED_CACHE=0 SCINT_TARGET_SEED=0
unset RUSTFLAGS CARGO_TARGET_DIR RUST_BACKTRACE RUST_LIB_BACKTRACE CARGO_INCREMENTAL CARGO_BUILD_INCREMENTAL
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
failed=0
fail() { echo "FAIL: $1"; failed=1; }

mkdir -p "$T/app/src" "$T/app/helper/src" && cd "$T/app" || exit 2
printf '[package]\nname="app"\nversion="0.0.0"\nedition="2021"\n[workspace]\nmembers=["helper"]\n[dependencies]\nhelper={path="helper"}\n' > Cargo.toml
printf '[package]\nname="helper"\nversion="0.0.0"\nedition="2021"\n' > helper/Cargo.toml
echo 'pub fn word() -> &'"'"'static str { include_str!("../data.txt") }' > helper/src/lib.rs
echo one > helper/data.txt
echo 'fn main() { println!("{}", helper::word()); }' > src/main.rs

for tc in "$STOCK" "$TC"; do
    rm -rf target
    cargo "+$tc" build -q || fail "$tc: build"
    tr ' ' '\n' < target/debug/app.d | sort > "$T/$tc.d"
done
diff "$T/$STOCK.d" "$T/$TC.d" || fail "dep-info differs from stock"

rm -rf target
cargo "+$TC" check -q || fail "check"
rm -rf target
cargo "+$TC" build -q || fail "build"
n=$(cargo "+$TC" check -v 2>&1 | grep -c 'Running `')
[ "$n" = 0 ] || fail "after removing target, check ran $n processes"
cargo "+$TC" build -v 2>&1 | grep -q 'Running `\|Compiling\|Dirty' && fail "build after check is not fresh"

[ "$failed" = 0 ] && echo PASS
exit "$failed"
