#!/usr/bin/env bash
set -euo pipefail
tc=${1:?candidate rustup toolchain}
mkdir "${2:?new scratch directory}"
cd "$2"
export SCINT_SHARED_CACHE=0 SCINT_TARGET_SEED=0 SCINT_ZYGOTE=0 CARGO_INCREMENTAL=0
unset RUSTFLAGS RUSTC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_ENCODED_RUSTFLAGS CARGO_TARGET_DIR
compiler=$(rustup which --toolchain "$tc" rustc)
RUSTUP_TOOLCHAIN=$(basename "${compiler%/bin/rustc}")
export RUSTUP_TOOLCHAIN
mkdir src
cat > Cargo.toml <<'TOML'
[workspace]
[package]
name = "verbose_probe"
version = "0.1.0"
edition = "2021"
[profile.release]
lto = "thin"
TOML
echo 'fn main() { println!("compiled"); }' > src/main.rs
cargo generate-lockfile --offline
strace -f -s 4096 -e execve -o trace cargo build --offline --locked -v > debug.log 2>&1
grep -E -- '--crate-type bin --emit=dep-info,link -C embed-bitcode=no -C debuginfo=2 .*--scint=public-api-hash .*--out-dir [^ ]+ --force-warn=unused_crate_dependencies`$' debug.log
grep -E -- '"--crate-type", "bin", "--emit=dep-info,link", "-C", "embed-bitcode=no", "-C", "debuginfo=2".*"--scint=public-api-hash".*"--out-dir", "[^"]+", "--force-warn=unused_crate_dependencies"\]' trace
[[ $(target/debug/verbose_probe) == compiled ]]
cargo build --release --offline --locked -v > release.log 2>&1
grep -E -- '--emit=dep-info,link -C opt-level=3 -C lto=thin .*--scint=public-api-hash' release.log
[[ $(target/release/verbose_probe) == compiled ]]
CARGO_PROFILE_RELEASE_CODEGEN_UNITS=2 cargo test --release --no-run --locked --offline -v > test.log 2>&1
grep -E -- '--emit=dep-info,link -C opt-level=3 -C lto=thin -C codegen-units=2 --test .*--scint=public-api-hash' test.log
