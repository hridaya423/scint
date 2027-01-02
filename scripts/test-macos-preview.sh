#!/bin/bash
# Test a release archive in a private rustup home. Only the download is local.
set -euo pipefail
[[ $(uname -sm) == 'Darwin arm64' && ( $# == 1 || $# == 2 ) ]]
original=
if [[ $# == 2 ]]; then
    original="$(cd "$(dirname "$2")" && pwd)/$(basename "$2")"
fi
installer=$(cd "$(dirname "$0")" && pwd)/install-macos.sh
export ARCHIVE="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
stock=$(rustc +1.100.0 --print sysroot)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
unset RUSTUP_TOOLCHAIN RUSTC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
export RUSTUP_HOME="$tmp/rustup" CARGO_HOME="$tmp/cargo" HOME="$tmp/home space"
export XDG_DATA_HOME="$HOME/data" XDG_CACHE_HOME="$HOME/cache" CARGO_TARGET_DIR="$tmp/target"
export RUSTUP_NO_UPDATE_CHECK=1 RUSTUP_AUTO_INSTALL=0 CARGO_NET_OFFLINE=true
mkdir -p "$HOME" "$tmp/bin" "$tmp/app/src" "$RUSTUP_HOME/toolchains"
ln -s "$stock" "$RUSTUP_HOME/toolchains/$(basename "$stock")"
cd "$tmp/app"
rustup default 1.100.0
before=$(rustc -vV)
name=scint-0.1.0
link="$RUSTUP_HOME/toolchains/$name"
cat >"$tmp/bin/curl" <<'CURL'
#!/bin/sh
set -eu
while [ "$1" != -o ]; do shift; done
test "$3" = 'https://github.com/hridaya423/scint/releases/download/v0.1.0/scint-0.1.0-aarch64-apple-darwin.tar.gz'
case "${DOWNLOAD:-ok}" in
    ok) cp "$ARCHIVE" "$2" ;;
    corrupt) printf truncated >"$2" ;;
    offline) exit 22 ;;
esac
CURL
chmod +x "$tmp/bin/curl"
export PATH="$tmp/bin:$PATH"
reject() {
    if sh "$installer" >"$tmp/log" 2>&1; then exit 1; fi
    grep -Fq "$1" "$tmp/log" || { cat "$tmp/log"; exit 1; }
    test "$link" -ef "$2"
}
rustup toolchain link "$name" "$stock"
reject "Another toolchain" "$stock"
rustup toolchain uninstall "$name"

if [[ -n "$original" ]]; then
    old="$XDG_DATA_HOME/scint/0.1.0-aarch64-apple-darwin-2f211a9a"
    printf '%s  %s\n' 52a29e5aad0a7a11c09fe3fb7664504f2db437c3ab1aad7a81fad82ade67d5ee "$original" | shasum -a 256 -s -c -
    mkdir -p "$old"
    tar -xzf "$original" -C "$old" --strip-components=1
    rustup toolchain link "$name" "$old/toolchain"
    mv "$old/FILES.sha256" "$old/saved"
    printf 'unmanaged\n' >"$old/FILES.sha256"
    reject "Another toolchain" "$old/toolchain"
    mv "$old/saved" "$old/FILES.sha256"
    DOWNLOAD=corrupt reject "Archive checksum mismatch" "$old/toolchain"
else
    if DOWNLOAD=corrupt sh "$installer" >"$tmp/damaged" 2>&1; then exit 1; fi
    grep -q 'Archive checksum mismatch' "$tmp/damaged"
    test ! -L "$link"
fi

sh <"$installer"
current=$(readlink "$link")
if [[ -n "$original" ]]; then
    [[ ! "$link" -ef "$old/toolchain" ]]
    (cd "$old" && shasum -a 256 -s -c FILES.sha256)
fi
DOWNLOAD=offline sh "$installer"
test "$link" -ef "$current"
read -r std driver key <"$link/lib/rustlib/aarch64-apple-darwin/scint-native"
test "$std" = "$driver"
rustc "+$name" -vV | grep -Fx "commit-hash: $driver"
cargo "+$name" -vV | grep -Fx 'host: aarch64-apple-darwin'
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
[profile.release]
debug = true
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
cat >src/lib.rs <<'RS'
/// ```
/// assert_eq!(preview::double(21), 42);
/// ```
pub fn double(n: usize) -> usize { n * 2 }
RS
echo 'fn main() { println!("{} {}", env!("DRIVER"), preview::double(21)); }' >src/main.rs
cargo "+$name" check
cargo "+$name" test
cargo "+$name" run --release | grep -Fx "$driver 42"
echo 'pub fn bad() { let _: usize = false; }' >>src/lib.rs
if cargo "+$name" check >"$tmp/failure" 2>&1; then exit 1; fi
grep -q 'E0308' "$tmp/failure"
sed -i '' '$d;s/n \* 2/n * 3/' src/lib.rs
cargo "+$name" run --release | grep -Fx "$driver 63"
rustup toolchain uninstall "$name"
DOWNLOAD=offline sh "$installer"
test "$link" -ef "$current"
printf 'x' >>"$link/lib/rustlib/aarch64-apple-darwin/scint-native"
if DOWNLOAD=offline sh "$installer" >"$tmp/changed" 2>&1; then exit 1; fi
grep -q 'Installed files do not match' "$tmp/changed"
test "$(rustc -vV)" = "$before"
echo "Mac preview installation passed"
