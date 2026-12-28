#!/usr/bin/env bash
# usage: build-generator.sh DIST BUILD_DIR WORK_DIRECTORY
# Builds our code generator's library with the compiler it is shipped with and installs it into DIST. rustc loads
# exactly this file, named after its own commit, so a new compiler needs a new library.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
dist=$(realpath "$1") build=$(realpath "$2") work=$(realpath -m "$3")
host=x86_64-unknown-linux-gnu L=lib/rustlib/x86_64-unknown-linux-gnu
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
python3 "$here/build-backend.py" "$work/tc" "$dist/bin/cargo" "$work/generator" --release
install -Dm644 -t "$dist/$L/scint" "$work/generator"/libhostcodegen-*.so
ls "$dist/$L/scint/"
