#!/bin/bash
# SHA-256 through the processor's instructions: the same digest as stock's, and no call for a single instruction.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd); t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0}
grep -qw sha_ni /proc/cpuinfo || { echo "this processor has no SHA instructions: nothing was tested"; exit 1; }
mkdir "$t/src"; printf '[package]\nname = "sha"\nversion = "0.0.0"\nedition = "2024"\n[workspace]\n' >"$t/Cargo.toml"; cp "$here/cases/sha/main.rs" "$t/src/"
cd "$t"; cargo build -q --release; LOG=$t/log CARGO_TARGET_DIR=$t/ours bash "$here/cargo.sh" build -q --release
target/release/sha >a; ours/release/sha >b; cmp a b
calls=$(objdump -d --no-show-raw-insn ours/release/sha | grep -c 'call.*mm_sha256' || true)
[ "$calls" = 0 ] || { echo "WRONG: $calls calls for one instruction each"; exit 1; }
echo "sha256: $(cat b), no calls"
