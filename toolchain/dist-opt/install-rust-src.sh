#!/usr/bin/env bash
set -euo pipefail
[[ $# == 1 || ( $# == 2 && $2 == --standalone ) ]] || {
    echo "usage: $0 DIST [--standalone]" >&2
    exit 2
}
dist=$(realpath "$1")
src=$(realpath "${SCINT_RUST_SRC:?use the Rust checkout that built DIST}")
rustc=$dist/bin/rustc
version=$("$rustc" -vV)
commit=$(git -C "$src" rev-parse HEAD)
[[ $("$rustc" --print sysroot) == "$dist" ]]
driver=$commit
if [[ ${2:-} == --standalone ]]; then
    # The native compiler reports a build identity that includes its generator and bootstrap.
    read -r checkout driver key < "$dist/lib/rustlib/x86_64-unknown-linux-gnu/scint-native"
    [[ $checkout == "$commit" && $driver =~ ^[0-9a-f]{40}$ ]]
    grep -Fxq "codegen $key" "$(dirname "$0")/../patches/v1/TREES"
fi
grep -Fxq "commit-hash: $driver" <<<"$version"
grep -Fxq 'release: 1.100.0' <<<"$version"
[[ $(cat "$src/src/version") == 1.100.0 ]]
backtrace=$(git -C "$src" rev-parse "$commit:library/backtrace")
[[ $(git -C "$src/library/backtrace" rev-parse HEAD) == "$backtrace" ]]
changes=$(git -C "$src" status --porcelain --untracked-files=all -- library)
backtrace_changes=$(git -C "$src/library/backtrace" status --porcelain --untracked-files=all)
[[ -z $changes$backtrace_changes ]] || { echo "Expected an unmodified library at $commit" >&2; exit 1; }
stock=$(rustc +1.100.0 --print sysroot)/lib/rustlib/src/rust
[[ -f $stock/library/Cargo.lock ]] || { echo "Install the 1.100.0 rust-src component before packaging" >&2; exit 1; }
cmp "$src/library/Cargo.lock" "$stock/library/Cargo.lock"
base=$dist/lib/rustlib/src
[[ -z $(find "$dist" -type l -print -quit) && ! -e $base/rust ]]
mkdir -p "$base"
work=$(mktemp -d "$base/.src.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
# Package the compiler's actual library. Stock supplies only its locked dependencies.
git -C "$src" archive "$commit" library | tar -xf - -C "$work"
git -C "$src/library/backtrace" archive "$backtrace" | tar -xf - -C "$work/library/backtrace" --exclude=crates
cp -a "$stock/library/"{vendor,.cargo} "$work/library/"
mkdir -p "$work/src/llvm-project"
cp -a "$stock/src/llvm-project/libunwind" "$work/src/llvm-project/"
chmod 755 "$work"
[[ -z $(find "$work" -type l -print -quit) ]]
mv -T "$work" "$base/rust"
