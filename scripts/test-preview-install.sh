#!/usr/bin/env bash
# test-preview-install.sh ARCHIVE [ORIGINAL_ARCHIVE] runs offline with isolated rustup and Cargo homes.
set -euo pipefail
installer="$(dirname "$(realpath "$0")")/install-preview.sh"
export ARCHIVE="$(realpath "$1")"
original=${2:+$(realpath "$2")}
stock=$(rustc +1.100.0 --print sysroot)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
unset RUSTUP_TOOLCHAIN RUSTC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
export RUSTUP_HOME="$tmp/rustup" CARGO_HOME="$tmp/cargo" HOME="$tmp/home space"
export XDG_DATA_HOME="$HOME/data" XDG_CACHE_HOME="$HOME/cache" CARGO_TARGET_DIR="$tmp/target"
export RUSTUP_NO_UPDATE_CHECK=1 RUSTUP_AUTO_INSTALL=0 CARGO_NET_OFFLINE=true
mkdir -p "$HOME" "$tmp/bin" "$tmp/app/src" "$RUSTUP_HOME/toolchains"
ln -s "$stock" "$RUSTUP_HOME/toolchains/$(basename "$stock")"
rustup default 1.100.0
before=$(rustc -vV)
name=scint-0.1.0
link="$RUSTUP_HOME/toolchains/$name"
old="$XDG_DATA_HOME/scint/0.1.0-x86_64-unknown-linux-gnu"
cat >"$tmp/bin/curl" <<'CURL'
#!/bin/sh
set -eu
while [ "$1" != -o ]; do shift; done
test "$3" = 'https://github.com/hridaya423/scint/releases/download/v0.1.0/scint-0.1.0-x86_64-unknown-linux-gnu.tar.gz'
case "${DOWNLOAD:-ok}" in
    ok) cp "$ARCHIVE" "$2" ;;
    corrupt) printf truncated >"$2" ;;
    offline) exit 22 ;;
esac
CURL
chmod +x "$tmp/bin/curl"
export PATH="$tmp/bin:$PATH"
cd "$tmp/app"
cat >Cargo.toml <<'TOML'
[workspace]
[package]
name = "preview"
version = "0.1.0"
edition = "2024"
[profile.dev]
debug = "line-tables-only"
[profile.dev.package."*"]
debug = false
TOML
cat >build.rs <<'RS'
fn main() {
    let info = std::process::Command::new(std::env::var_os("RUSTC").unwrap())
        .arg("-vV").output().unwrap();
    let text = std::str::from_utf8(&info.stdout).unwrap();
    let driver = text.lines().find_map(|s| s.strip_prefix("commit-hash: ")).unwrap();
    println!("cargo:rustc-env=DRIVER={driver}");
}
RS
echo 'fn main() { println!("{}", env!("DRIVER")); }' >src/main.rs
check_driver() {
    cargo "+$name" build --offline --release
    test "$("$CARGO_TARGET_DIR/release/preview")" = "$1"
}
rustup toolchain link "$name" "$stock"
if sh "$installer" >"$tmp/conflict" 2>&1; then exit 1; fi
grep -q 'Another toolchain' "$tmp/conflict"
test "$link" -ef "$stock"
rustup toolchain uninstall "$name"
if [[ -n "$original" ]]; then
    echo "6cbdae05cb72bf78e3cb1bfa07a52c83d1ca5aea9fe6c0fc53cdfffc492850e9  $original" | sha256sum -c -
    mkdir -p "$old"
    tar xzf "$original" --strip-components=1 -C "$old"
    rustup toolchain link "$name" "$old/toolchain"
    check_driver dd3a593ff73c177f4777407993b2d3513e092797
fi
if DOWNLOAD=corrupt sh "$installer" >"$tmp/damaged" 2>&1; then exit 1; fi
grep -q 'FAILED' "$tmp/damaged"
if [[ -n "$original" ]]; then
    test "$link" -ef "$old/toolchain"
else
    test ! -L "$link"
fi
sh <"$installer"
check_driver cd621c132e2c6936d172bdeb8889aa5137befcf0
current=$(readlink -f "$link")
test "$current" != "$old/toolchain"
DOWNLOAD=offline sh "$installer"
test "$link" -ef "$current"
rustup toolchain uninstall "$name"
DOWNLOAD=offline sh "$installer"
test "$link" -ef "$current"
test "$(rustc -vV)" = "$before"
if [[ -n "$original" ]]; then (cd "$old" && sha256sum -c --quiet FILES.sha256); fi
echo "Preview installer passed"
