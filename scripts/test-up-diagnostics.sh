#!/usr/bin/env bash
set -euo pipefail
candidate=${1:?candidate toolchain}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
# Another Cargo on this machine would add its lock line to the compared stderr.
export CARGO_HOME=$tmp/cargo-home
export SCINT_TARGET_SEED=0 SCINT_SHARED_CACHE=0 CARGO_TERM_COLOR=never
mkdir -p main/src helper/src
printf '[workspace]\nmembers=["main","helper"]\nresolver="3"\n' > Cargo.toml
for pkg in main helper; do
    printf '[package]\nname="msrv_%s"\nversion="0.1.0"\nedition="2024"\nrust-version="1.9876.0"\n' "$pkg" > "$pkg/Cargo.toml"
done
echo 'pub fn value() -> u8 { 17 }' > helper/src/lib.rs
echo 'fn main() {assert_eq!(msrv_helper::value(),17);}' > main/src/main.rs
printf '[dependencies]\nmsrv_helper={path="../helper"}\n' >> main/Cargo.toml
cargo +1.100.0 generate-lockfile --offline
for pkg in msrv_helper msrv_main; do
    for mode in check 'check --all-targets' build; do
        read -r -a args <<< "$mode"
        for tc in 1.100.0 "$candidate"; do
            export CARGO_TARGET_DIR="$tmp/target-$tc"
            status=0
            cargo "+$tc" "${args[@]}" --offline --locked -p "$pkg" 2>"$tc.log" || status=$?
            test "$status" = 101
            grep -q '1.9876.0' "$tc.log"
            cargo "+$tc" "${args[@]}" --offline --locked -p "$pkg" --ignore-rust-version -q
        done
        diff -u 1.100.0.log "$candidate.log"
    done
done
"$tmp/target-$candidate/debug/msrv_main"
