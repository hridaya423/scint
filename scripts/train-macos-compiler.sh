#!/usr/bin/env bash
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
pgo="$PWD/../pgo"
mkdir -p "$pgo"
rustup component add llvm-tools --toolchain 1.100.0
while read -r name repository commit edit rest; do
    case "$name" in fd|mini-redis) ;; *) continue ;; esac
    git init -q "$pgo/$name"
    git -C "$pgo/$name" fetch -q --depth=1 "https://github.com/$repository.git" "$commit"
    git -C "$pgo/$name" checkout -q --detach "$commit"
    test -f "$pgo/$name/Cargo.lock" || cargo +1.100.0 generate-lockfile --manifest-path "$pgo/$name/Cargo.toml"
    cargo +1.100.0 fetch --locked --manifest-path "$pgo/$name/Cargo.toml"
done < "$repo/toolchain/dist-opt/training.txt"
python3 "$repo/toolchain/dist-opt/train-native.py" "$pgo"
