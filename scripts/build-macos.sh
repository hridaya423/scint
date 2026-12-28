#!/usr/bin/env bash
set -euo pipefail
[[ $(uname -sm) == 'Darwin arm64' && $# == 1 ]] || { echo "Usage on Apple Silicon: $0 NEW_DIRECTORY" >&2; exit 2; }
patches=$(cd "$(dirname "$0")/../toolchain/patches/v1" && pwd)
mkdir "$1"
cd "$1"
git init -q
git fetch -q --depth=1 https://github.com/rust-lang/cargo.git 3acc79c0c841844675bc53a605922dbfc441e750
git checkout -q --detach FETCH_HEAD
git apply --index "$patches/cargo.patch"
[[ $(git write-tree) == "$(awk '$1=="cargo" {print $2}' "$patches/TREES")" ]]
git apply --index "$patches/cargo-macos.patch"
[[ $(git write-tree) == "$(awk '$1=="cargo-macos" {print $2}' "$patches/TREES")" ]]
bash "$patches/../../../scripts/apply-native-loader.sh" cargo
export OPENSSL_STATIC=1 OPENSSL_DIR=${OPENSSL_DIR:-$(brew --prefix openssl@4)}
export CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_PROFILE_RELEASE_STRIP=debuginfo
export RUSTFLAGS="--remap-path-prefix=$HOME/.cargo=/cargo --remap-path-prefix=$PWD=/scint/cargo --remap-path-prefix=$HOME=/build"
CFG_RELEASE_CHANNEL=stable cargo +1.100.0 build --release --locked --features vendored-libgit2 --bin cargo
target/release/cargo -vV
