#!/bin/bash
set -euo pipefail
toolchain=${1:-scint-rc1}
tmp=$(mktemp -d "${TMPDIR:-/tmp}/scint-mac.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
cargo "+$toolchain" -V | grep -E '^cargo 1\.100\.0 \((683074907|97c55e94c|eae2bad35|82732297a) '
rustc "+$toolchain" -vV | tee version
grep -q '^host: aarch64-apple-darwin$' version
if [[ $toolchain != scint-rc1 ]]; then
    sysroot=$(rustc "+$toolchain" --scint=public-api-hash --print sysroot)
    "$sysroot/lib/rustlib/aarch64-apple-darwin/bin/rust-objcopy" --version
    if grep -q '^commit-hash: 0ef1bc386' version; then exit 1; fi
fi
mkdir -p src dep/src
cat > Cargo.toml <<'TOML'
[workspace]
members = ["dep"]
[package]
name = "probe"
version = "0.1.0"
edition = "2024"
[dependencies]
dep = { path = "dep" }
[profile.dev]
debug = "line-tables-only"
[profile.dev.package."*"]
debug = false
TOML
printf '[package]\nname="dep"\nversion="0.1.0"\nedition="2024"\n' >dep/Cargo.toml
echo 'pub fn n() -> usize { 11 }' >dep/src/lib.rs
echo 'fn main() { println!("cargo:rerun-if-changed=input"); println!("cargo:rustc-env=INPUT={}", std::fs::read_to_string("input").unwrap()); }' >build.rs
echo alpha >input
cat >src/main.rs <<'RS'
fn main() {
    println!("{} {}", dep::n(), env!("INPUT"));
}
#[test]
fn works() {
    assert_eq!(dep::n(), 11);
}
RS
c() { cargo "+$toolchain" "$@"; }
c generate-lockfile --offline
c build -vv --locked --offline >log 2>&1 || { tail -12 log; exit 1; }
if [[ $toolchain != scint-rc1 ]]; then
    grep -F -- '--crate-name dep ' log | grep -Fq -- '--scint=public-api-hash'
    grep -oE -- '--scint=[a-zA-Z0-9-]+' log | sort -u
fi
[[ $(target/debug/probe) == '11 alpha' ]]
c build -v --locked --offline
c check --offline
c test --offline --locked -q
echo 'pub fn n() -> usize { 42 }' >dep/src/lib.rs
[[ $(c run --offline -q) == '42 alpha' ]]
echo beta >input
[[ $(c run --offline -q) == '42 beta' ]]
[[ $(cargo +1.100.0 run --offline --target-dir stock -q) == '42 beta' ]]
echo "Library edit and build-script input matched stock"
echo 'pub fn n() -> usize { true }' >dep/src/lib.rs
rc=0
c check --offline --message-format=json >events 2>errors || rc=$?
[[ $rc == 101 ]]
grep -q '"code":"E0308"' events
echo "E0308 exit 101"
echo 'pub fn n() -> usize { 11 }' >dep/src/lib.rs
c check --offline
[[ $(c run --offline -q) == '11 beta' ]]
c test --release --offline -q
c clippy --offline -- -D warnings
c doc --no-deps --offline
test -s target/doc/probe/index.html
c fmt --all
c fmt --all --check
file target/debug/probe | grep arm64
du -sh target
echo 'RC1 Mac smoke PASS'
