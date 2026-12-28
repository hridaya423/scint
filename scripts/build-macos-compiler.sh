#!/usr/bin/env bash
set -euo pipefail
[[ $(uname -sm) == 'Darwin arm64' && $# == 1 ]] || { echo "Usage on Apple Silicon: $0 NEW_DIRECTORY" >&2; exit 2; }
repo=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$(dirname "$1")"
mkdir "$1"
cd "$1"
export SCINT_RUST_SRC="$PWD/rust"
git init -q rust
git init -q rust/src/tools/cargo
bash "$repo/toolchain/dist-opt/apply-all-scint-patches.sh"
cd rust
git apply --index "$repo/toolchain/patches/v1/rustc-macos.patch"
git apply --index "$repo/toolchain/patches/v1/native/rustc-apfs.patch"
git -C src/tools/cargo apply --index "$repo/toolchain/patches/v1/cargo-macos.patch"
[[ $(git -C src/tools/cargo write-tree) == "$(awk '$1=="cargo-macos" {print $2}' "$repo/toolchain/patches/v1/TREES")" ]]
(cd src/tools/cargo && bash "$repo/scripts/apply-native-loader.sh" cargo)
git update-index --cacheinfo "160000,$(git -C src/tools/cargo rev-parse HEAD),src/tools/cargo"
bash "$repo/scripts/apply-native-loader.sh" rustc
git submodule update --init --depth 1 library/backtrace
llvm=$(git rev-parse HEAD:src/llvm-project)
git init -q src/llvm-project
git -C src/llvm-project remote add origin https://github.com/rust-lang/llvm-project.git
git -C src/llvm-project config remote.origin.promisor true
git -C src/llvm-project config remote.origin.partialclonefilter blob:none
git -C src/llvm-project fetch -q --depth=1 --filter=blob:none origin "$llvm"
git -C src/llvm-project sparse-checkout set compiler-rt/lib/builtins compiler-rt/include compiler-rt/lib/profile
git -C src/llvm-project checkout -q --detach "$llvm"
rustup toolchain install 1.100.0 --profile minimal --component rustfmt --no-self-update
stock=$(rustc +1.100.0 --print sysroot)
cat > bootstrap.toml <<TOML
change-id = 162423
[llvm]
download-ci-llvm = true
[build]
cargo = "$stock/bin/cargo"
rustc = "$stock/bin/rustc"
rustfmt = "$stock/bin/rustfmt"
submodules = false
extended = true
tools = ["rustdoc", "clippy", "rustfmt", "rust-analyzer-proc-macro-srv"]
[rust]
channel = "stable"
download-rustc = false
incremental = false
optimize = true
codegen-units = 16
codegen-units-std = 16
debuginfo-level = 0
debuginfo-level-std = 0
deny-warnings = false
lld = false
remap-debuginfo = true
TOML
stage=${SCINT_STAGE:-1}
[[ $stage == 1 || $stage == 2 ]]
df -h .
options=()
if [[ ${SCINT_PGO:-0} == 1 ]]; then
    stage=2
    bash "$repo/scripts/train-macos-compiler.sh" 2>&1 | tee "$repo/bootstrap.log"
    options=(--set build.profiler=true --set "pgo.rustc.use=$PWD/../pgo/rustc.profdata")
fi
python3 x.py build --stage "$stage" ${options[@]+"${options[@]}"} compiler/rustc library src/tools/rustdoc src/tools/clippy \
    src/tools/rustfmt rust-analyzer-proc-macro-srv 2>&1 | tee -a "$repo/bootstrap.log"
host=aarch64-apple-darwin
dist="$PWD/build/$host/stage$stage"
for tool in rustc rustdoc clippy-driver cargo-clippy rustfmt cargo-fmt; do
    "$dist/bin/$tool" --version
done
"$dist/bin/rustc" --scint=public-api-hash --print sysroot
"$dist/bin/rustc" -vV | grep -Fx "commit-hash: $(git rev-parse HEAD)"
for path in "$dist/lib/rustlib/"{src,rustc-src}/rust; do
    if [[ -L $path ]]; then unlink "$path"; fi
done
mkdir ../toolchain
cp -RL "$dist/bin" "$dist/lib" "$dist/libexec" ../toolchain/
cd ..
COPYFILE_DISABLE=1 tar -czf "$repo/scint-compiler.tar.gz" toolchain
shasum -a 256 "$repo/scint-compiler.tar.gz"
