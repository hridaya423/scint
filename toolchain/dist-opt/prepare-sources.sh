#!/usr/bin/env bash
# usage: prepare-sources.sh NEW_DIRECTORY   (rust/, wild/ and training/ inside it)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
mkdir "${1:?pass a new directory outside a Cargo workspace}"
cd "$1"
if cargo +1.100.0 locate-project --workspace >/dev/null 2>&1; then
    echo "Use a directory outside a Cargo workspace. Otherwise bootstrap can select the enclosing workspace." >&2
    exit 1
fi
fetch() { git -C "$1" fetch -q --no-tags --no-recurse-submodules --depth=1 "https://github.com/$2.git" "$3"; }
export SCINT_RUST_SRC=$PWD/rust
git init -q rust
git init -q rust/src/tools/cargo
bash "$here/apply-all-scint-patches.sh"
loader="$here/../../scripts/apply-native-loader.sh"
(cd rust/src/tools/cargo && bash "$loader" cargo)
git -C rust update-index --cacheinfo "160000,$(git -C rust/src/tools/cargo rev-parse HEAD),src/tools/cargo"
(cd rust && bash "$loader" rustc)
backtrace=$(git -C rust ls-tree HEAD library/backtrace | awk '$2 == "commit" {print $3}')
[[ $backtrace =~ ^[a-f0-9]{40}$ ]]
git init -q rust/library/backtrace
fetch rust/library/backtrace rust-lang/backtrace-rs "$backtrace"
git -C rust/library/backtrace checkout -q --detach "$backtrace"
git init -q wild
fetch wild wild-linker/wild e856d81f6683cad80b9fe0ebf1a0c3c403c6fe11
git -C wild checkout -q --detach FETCH_HEAD
git -C wild apply "$here/../patches/v1/wild.patch"
bash "$here/check-shipped-sources.sh" - "$PWD/wild"
export TRAINING_DIR=$PWD/training
bash "$here/fetch-training.sh" "$TRAINING_DIR"
printf 'SCINT_RUST_SRC=%q\nWILD_SRC=%q\nTRAINING_DIR=%q\n' "$SCINT_RUST_SRC" "$PWD/wild" "$TRAINING_DIR"
