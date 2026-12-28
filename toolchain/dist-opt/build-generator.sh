#!/usr/bin/env bash
# usage: build-generator.sh DIST BUILD_DIR WORK_DIRECTORY
# Builds our code generator's library with the compiler it is shipped with and installs it into DIST. rustc loads
# exactly this file, named after its own commit, so a new compiler needs a new library.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
dist=$(realpath "$1") build=$(realpath "$2") work=$(realpath -m "$3")
host=x86_64-unknown-linux-gnu L=lib/rustlib/x86_64-unknown-linux-gnu
want=$(awk '$1 == "codegen" {print $2}' "$here/../patches/v1/TREES")
got=$(cd "$repo/codegen" && cat $(ls */src/*.rs | LC_ALL=C sort) | sha256sum | cut -c1-16)
[[ $got == "$want" ]] || { echo "codegen/ is $got, TREES records $want" >&2; exit 1; }
# "generated" needs a call that only a rustc with the matching patch has, so TREES names the features.
features=$(awk '$1 == "codegen-features" {print $2}' "$here/../patches/v1/TREES")
rm -rf "$work" && mkdir -p "$work/parts"
# The toolchain that compiles the library: the package's compiler plus rustc-dev and rust-std of the same build.
cp -a "$dist" "$work/tc"
rm -rf "$work/tc/lib/rustlib/src"
rm -rf "$work/tc/$L/lib" "$work/tc/$L/scint"
for component in rustc-dev rust-std; do tar xzf "$build/dist/$component-1.100.0-$host.tar.gz" -C "$work/parts"; done
for c in "$work"/parts/*/*/; do cp -a "$c." "$work/tc/"; done
rm -f "$work/tc/manifest.in"
cp -a "$dist"/lib/librustc_driver* "$work/tc/lib/"
for f in "$work"/tc/lib/libLLVM*; do ln -sfn "../../../${f##*/}" "$work/tc/$L/lib/"; done
cp -a "$repo/codegen" "$work/src"
# One unit with fat LTO: the same objects as the plain build, about 0.5% fewer instructions.
(cd "$work/src" && FILL_HASH=$got RUSTC_BOOTSTRAP=1 SCINT_CODEGEN=0 CARGO_TARGET_DIR="$work/target" \
    CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 RUSTFLAGS=-Zdylib-lto \
    RUSTC="$work/tc/bin/rustc" "$dist/bin/cargo" build --release --features "${features:?}" --manifest-path fill/Cargo.toml)
so=$work/target/release/libfill.so
commit=$("$dist/bin/rustc" -vV | sed -n 's/^commit-hash: //p' | cut -c1-12)
install -Dm644 "$so" "$dist/$L/scint/libhostcodegen-$commit-$(sha256sum <"$so" | cut -c1-16).so"
ls "$dist/$L/scint/"
