#!/usr/bin/env bash
set -euo pipefail
[[ $# == 2 ]] || { echo "usage: $0 ARCHIVE TRUSTED_SHA256" >&2; exit 2; }
archive=$(realpath "$1")
here=$(cd "$(dirname "$0")" && pwd)
[[ $2 =~ ^[0-9a-f]{64}$ && $(sha256sum "$archive" | cut -d' ' -f1) == "$2" ]]
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
tar xzf "$archive"
mv scint-x86_64-unknown-linux-gnu 'relocated preview'
base="$tmp/relocated preview"
(cd "$base" && sha256sum --check --quiet FILES.sha256)
if [[ -f $base/toolchain/lib/rustlib/x86_64-unknown-linux-gnu/scint-native ]]; then
    test -s "$base/LICENSE"
    test -s "$base/NOTICE"
    test -s "$base/licenses/mimalloc/LICENSE"
    grep -Fq "$(cat "$base/toolchain/lib/rustlib/x86_64-unknown-linux-gnu/scint-native")" "$base/BUILD-INFO"
fi
stock=$(rustc +1.100.0 --print sysroot)
export RUSTUP_HOME=$tmp/rustup CARGO_HOME=$tmp/cargo
export SCINT_TARGET_SEED=0 SCINT_SHARED_CACHE=0
unset RUSTUP_TOOLCHAIN RUSTC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
unset CARGO_TARGET_DIR CARGO_BUILD_BUILD_DIR RUSTC_BOOTSTRAP
mkdir -p "$RUSTUP_HOME/toolchains" "$CARGO_HOME" app/src
ln -s "$stock" "$RUSTUP_HOME/toolchains/$(basename "$stock")"
rustup default 1.100.0
rustup toolchain link scint "$base/toolchain"
cd app
cat >Cargo.toml <<'TOML'
[workspace]
[package]
name = "relocated"
edition = "2024"
version = "0.1.0"
[profile.dev]
debug = "line-tables-only"
[profile.dev.package."*"]
debug = false
TOML
cat >src/main.rs <<'RS'
fn main() {
    println!("ready");
}

#[test]
fn runs() {
    std::fs::write("ran", std::env::var("TOKEN").unwrap()).unwrap();
}
RS
cli() { cargo +scint "$@"; }
[[ $(rustc +scint --print sysroot) == "$base/toolchain" ]]
bash "$here/test-rust-src-paths.sh" "$base/toolchain"
cli generate-lockfile --offline
cli build --offline --locked -v >log 2>&1 || { cat log; exit 1; }
grep -q -- '--scint=public-api-hash' log
[[ $(target/debug/relocated) == ready ]]
cli build --release --offline --locked
[[ $(target/release/relocated) == ready ]]
cli check --locked --offline
for token in cold warm; do
    TOKEN=$token cli test --offline --locked
    [[ $(cat ran) == "$token" ]]
done
cargo +scint clippy --offline --locked -- -D warnings
cargo +scint fmt --check
cargo +scint doc --no-deps --offline --locked
test -s target/doc/relocated/index.html
# rustup sets the loader path, masking the unset case for direct Cargo users.
echo 'fn main() { assert_eq!(env!("LD_LIBRARY_PATH"), ""); }' >src/main.rs
env -u LD_LIBRARY_PATH RUSTC="$base/toolchain/bin/rustc" "$base/toolchain/bin/cargo" build --offline --locked --target-dir direct
direct/debug/relocated
echo 'const _: bool = 42;' >>src/main.rs
rc=0
cli check --locked --offline --message-format=json >events 2>err || rc=$?
[[ $rc == 101 ]]
grep -q '"code":"E0308"' events
echo 'Relocated Linux toolchain passed'
