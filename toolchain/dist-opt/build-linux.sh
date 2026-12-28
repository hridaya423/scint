#!/usr/bin/env bash
# usage: build-linux.sh NEW_BUILD_DIRECTORY   (build-portable.sh sets up the glibc 2.17 machine and calls this)
set -euo pipefail
[[ $# == 1 ]] || { echo "usage: $0 NEW_BUILD_DIRECTORY" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
[[ $(uname -sm) == "Linux x86_64" ]] || { echo "The Linux package targets x86-64" >&2; exit 2; }
for tool in python3 cargo rustc rustup git cc c++ ld.lld pkg-config make ninja; do
    command -v "$tool" >/dev/null || { echo "Missing build tool $tool" >&2; exit 1; }
done
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS RUSTC RUSTDOC RUSTC_BOOTSTRAP RUSTUP_TOOLCHAIN
unset RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_TARGET_DIR CARGO_BUILD_BUILD_DIR CARGO_BUILD_TARGET
rustup component add --toolchain 1.100.0 rust-src llvm-tools clippy rustfmt rust-docs
stock=$(rustc +1.100.0 --print sysroot)
work=$(realpath -m "$1")
cargo +1.100.0 fetch --locked --manifest-path "$repo/codegen/fill/Cargo.toml"
bash "$here/prepare-sources.sh" "$work"
export SCINT_RUST_SRC=$work/rust WILD_SRC=$work/wild TRAINING_DIR=$work/training
export SCINT_BUILD_DIR=$work/rust/build/pgo WILD_LD=$work/tools/release/wild
cd "$work"
cargo +1.100.0 build --release --locked --manifest-path "$WILD_SRC/Cargo.toml" \
    --target-dir tools -p wild-linker --bin wild
bash "$here/build-pgo-bolt-scint.sh" 2>&1 | tee bootstrap.log
dist=$(sed -n 's/^SCINT_DIST=//p' bootstrap.log)
bash "$here/build-generator.sh" "$dist" "$SCINT_BUILD_DIR" "$work/generator"
archive=$work/scint-x86_64-unknown-linux-gnu.tar.gz
docs=$work/scint-docs-x86_64-unknown-linux-gnu.tar.gz
bash "$here/package-linux.sh" "$dist" "$work/base.tar.gz"
bash "$here/add-stock-files.sh" "$work/base.tar.gz" "$SCINT_BUILD_DIR/x86_64-unknown-linux-gnu/stage2" "$stock" "$archive" "$docs"
bash "$here/check-locks.sh" "$SCINT_RUST_SRC" "$WILD_SRC" "$dist/bin/cargo" "$stock/bin/cargo"
for f in "$archive" "$docs"; do (cd "$work" && sha256sum "${f##*/}" >"$f.sha256"); done
bash "$repo/scripts/test-package.sh" "$archive" "$docs"
printf 'Verified package %s\n' "$archive"
