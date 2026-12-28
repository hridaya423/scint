#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
# usage: test-toolchain.sh TOOLCHAIN [LOGS]   JOBS=1 runs every step on its own
tc=${1:?pass the rustup toolchain name}
jobs=${JOBS:-4}
logs=${2:-bench-results/parity-$tc}
mkdir -p "$logs"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
dist=$(rustc "+$tc" --print sysroot)
unset RUSTC RUSTC_BOOTSTRAP RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER RUSTUP_TOOLCHAIN
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS SCINT_UNSAFE_TARGET_RESTORE SCINT_TARGET_SEED SCINT_SHARED_CACHE
cargo +1.100.0 build --release --offline --locked -p scint -p scint-harness
run() {
    local label=$1
    shift
    if "$@" >"$logs/$label.log" 2>&1; then
        echo "PASS $label"
    else
        : >"$scratch/failed"
        printf 'FAIL %s\n%s\n' "$label" "$(tail -12 "$logs/$label.log")"
    fi
}
beside() {
    while (( $(jobs -rp | wc -l) >= jobs )); do wait -n || true; done
    run "$@" &
}
# These steps count threads, processes or CPU time, or compare durations, so nothing runs beside them.
alone=" compiler-startup compiler-select worker-start uv-warm warm-default steady-watch watch-cost jobserver \
parallel-budget orphan-worker new-output broker-cpu root-budget dual-speed "
# The longest step goes first, so the others fill the time beside it.
for name in warning-order \
            channel-parity build-check-reuse compiler-startup compiler-select clean-parity debug-parity \
            stack-probes target-discovery fuse-queries worker-start stable-macros uv-warm relink warm-default \
            explicit-host steady-watch watch-cost jobserver build-layout rebuild-report package-install \
            lto-reuse lto-eligible cache-identity target-config artifact-dep schedule-order check-build full-tests \
            parallel-budget orphan-worker metadata-roundtrip check-proof cutoff-json cutoff-guard \
            metadata-validation linked-macro new-output first-ruff macro-load \
            incremental-correct upstream-llvm trait-diagnostics release-repeat host-tail clause-query typeck-load \
            dep-output broker-cpu host-profile-events help-identity coroutine-state \
            root-budget distinct-artifacts print-build doctest-runtime dual-speed recheck-scope probe-identity \
            stock-freshness compiler-equivalence \
            linker-failure incremental-order macro-rerun async-release; do
    [[ $alone == *" $name "* ]] || beside "$name" bash "scripts/test-$name.sh" "$tc"
done
beside rustc-abi bash scripts/test-rustc-abi.sh "$dist/bin/rustc"
beside rust-src-paths bash scripts/test-rust-src-paths.sh "$dist"
beside argv bash scripts/test-up-argv.sh "$tc" "$scratch/argv"
beside verbose-flags bash scripts/test-verbose-flags.sh "$tc" "$scratch/verbose"
beside rpath-order bash scripts/test-rpath-order.sh "$tc" "$scratch/rpath"
beside output-slots bash scripts/test-output-slots.sh "$scratch/slots" "$tc"
beside clean-layout bash scripts/test-up-clean.sh "$tc"
beside diagnostics bash scripts/test-up-diagnostics.sh "$tc"
beside host-linker bash scripts/test-up-linker.sh "$scratch/linker" "$tc"
beside lld-default bash scripts/test-lld-default.sh "$scratch/lld" "$tc"
beside launcher bash scripts/test-launcher-parity.sh target/release/scint "$dist"
beside registry bash scripts/test-registry-freshness.sh 1.100.0 "$tc"
beside allocative bash scripts/test-allocative-parity.sh 1.100.0 "$tc"
beside stock-canary target/release/scint-harness canary --toolchain 1.100.0
beside canary target/release/scint-harness canary --toolchain "$tc"
wait
for name in $alone; do
    run "$name" bash "scripts/test-$name.sh" "$tc"
done
run interruption bash scripts/test-up-interruption.sh "$scratch/interrupt" "$tc"
run seed bash scripts/test-target-seed.sh "$tc" --expect-reuse
run probes env RUSTUP_TOOLCHAIN="$tc" bash scripts/test-version-probes.sh .
[[ ! -e $scratch/failed ]]
