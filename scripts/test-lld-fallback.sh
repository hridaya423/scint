#!/usr/bin/env bash
# usage: test-lld-fallback.sh TOOLCHAIN
# On a machine without a system ld.lld, a build script's -fuse-ld=lld must reach the bundled LLD as in stock,
# and a project that asks for nothing must still be linked by Wild.
set -euo pipefail
tc=${1:?toolchain}
! command -v ld.lld >/dev/null || { echo "cannot test: this machine has a system ld.lld" >&2; exit 2; }
export SCINT_SHARED_CACHE=0 SCINT_TARGET_SEED=0
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_TARGET_DIR
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
for name in asks plain; do cargo "+$tc" new -q "$work/$name"; done
echo 'fn main() { println!("cargo:rustc-link-arg=-fuse-ld=lld"); }' >"$work/asks/build.rs"
for name in asks plain; do (cd "$work/$name" && cargo "+$tc" build -q && ./target/debug/$name >/dev/null); done
asks=$(readelf -p .comment "$work/asks/target/debug/asks")
plain=$(readelf -p .comment "$work/plain/target/debug/plain")
grep -q 'LLD 23' <<<"$asks" || { echo "FAIL -fuse-ld=lld did not reach the bundled LLD: $asks"; exit 1; }
grep -q 'Wild' <<<"$plain" || { echo "FAIL a plain project is not linked by Wild: $plain"; exit 1; }
echo "PASS lld-fallback"
