#!/usr/bin/env bash
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
host=aarch64-apple-darwin
build="$PWD/build/$host"
pgo="$PWD/../pgo"
mkdir -p "$pgo/raw"
rustup toolchain install 1.100.0 --profile minimal --component llvm-tools --no-self-update
tools=$(rustc +1.100.0 --print sysroot)/lib/rustlib/$host/bin
profdata="$tools/llvm-profdata"
test -x "$profdata"
python3 x.py build --stage 2 --set build.profiler=true --set "pgo.rustc.generate=$pgo/raw" compiler/rustc library
compiler="$build/stage2/bin/rustc"
"$compiler" --scint=public-api-hash --print sysroot
train() {
    RUSTC="$compiler" LLVM_PROFILE_FILE="$pgo/raw/%8m.profraw" \
        cargo +1.100.0 "$@" --locked --manifest-path "$pgo/$name/Cargo.toml"
}
while read -r name repository commit edit rest; do
    case "$name" in fd|mini-redis) ;; *) continue ;; esac
    git init -q "$pgo/$name"
    git -C "$pgo/$name" fetch -q --depth=1 "https://github.com/$repository.git" "$commit"
    git -C "$pgo/$name" checkout -q --detach "$commit"
    test -f "$pgo/$name/Cargo.lock" || cargo +1.100.0 generate-lockfile --manifest-path "$pgo/$name/Cargo.toml"
    train check
    train build
    printf '\n#[allow(dead_code)] fn scint_training_edit() {}\n' >> "$pgo/$name/$edit"
    train build
    train build --release
done < "$repo/toolchain/dist-opt/training.txt"
"$profdata" merge -o "$pgo/rustc.profdata" "$pgo/raw"
"$profdata" show "$pgo/rustc.profdata"
test -s "$pgo/rustc.profdata"
shasum -a 256 "$pgo/rustc.profdata"
