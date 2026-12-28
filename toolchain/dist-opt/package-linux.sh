#!/usr/bin/env bash
# usage: package-linux.sh DIST NEW_ARCHIVE.tar.gz
set -euo pipefail
[[ $# == 2 ]] || { echo "usage: $0 DIST NEW_ARCHIVE.tar.gz" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
dist=$(realpath "$1")
archive=$(realpath -m "$2")
src=$(realpath "${SCINT_RUST_SRC:?use the Rust checkout that built DIST}")
wild=$(realpath "${WILD_SRC:?use the Wild source checkout at its release revision}")
stock=$(rustc +1.100.0 --print sysroot)
host=x86_64-unknown-linux-gnu
[[ $archive == *.tar.gz && ! -e $archive && ! -L $2 ]]
[[ -z $(find "$dist" -type l -print -quit) ]]
[[ $("$dist/bin/rustc" --print sysroot) == "$dist" ]]
[[ -f $dist/lib/rustlib/src/rust/library/core/src/lib.rs ]]
bash "$here/check-llvm.sh" "$dist/lib" "$stock"
[[ $(git -C "$src" rev-parse HEAD:src/tools/cargo) == "$(git -C "$src/src/tools/cargo" rev-parse HEAD)" ]]
bash "$here/check-shipped-sources.sh" "$src" "$wild" "$dist"
[[ $("$dist/bin/wild-ld" --version) == *0.11.0* ]]
for tool in rustc cargo rustdoc; do
    version=$("$dist/bin/$tool" -vV)
    grep -Fxq 'release: 1.100.0' <<<"$version"
    grep -Fxq "host: $host" <<<"$version"
    if [[ $tool == cargo ]]; then checkout=$src/src/tools/cargo; else checkout=$src; fi
    grep -Fxq "commit-hash: $(git -C "$checkout" rev-parse HEAD)" <<<"$version"
done
for tool in clippy-driver cargo-clippy rustfmt cargo-fmt rust-gdb rust-lldb; do
    test -x "$dist/bin/$tool"
done
[[ $(ls "$dist/lib/rustlib/$host/scint/"libhostcodegen-*.so | wc -l) == 1 ]]
python3 "$here/../../scripts/check-scint-hints.py" "$dist/bin/rustc" "$src/src/tools/cargo"
mkdir -p "$(dirname "$archive")"
work=$(mktemp -d "$(dirname "$archive")/.package.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
name=scint-$host
root=$work/$name
mkdir -p "$root"
cp -a --reflink=auto "$dist" "$root/toolchain"
mkdir -p "$root/licenses"/{rust,wild} "$root/toolchain/share/doc/rust"
cp -r "$stock/share/doc/rust/"{COPYRIGHT*.html,licenses} "$root/toolchain/share/doc/rust/"
cp -r "$src/"{COPYRIGHT,LICENSE-*,LICENSES} "$root/licenses/rust/"
cp -r "$wild/"{LICENSE-*,LICENSES} "$root/licenses/wild/"
for tool in cargo rustfmt clippy; do
    mkdir "$root/licenses/$tool"
    cp "$src/src/tools/$tool"/LICENSE-* "$root/licenses/$tool/"
done
{
    for tool in rustc cargo rustdoc; do "$dist/bin/$tool" -vV; done
    "$dist/bin/wild-ld" --version
    git -C "$wild" rev-parse HEAD
    ldd --version | sed -n '1p'
} > "$root/BUILD-INFO"
cd "$root"
test -z "$(find . -type l -print -quit)"
LC_ALL=C find . -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum >../manifest
mv ../manifest FILES.sha256
cd ..
# Sorted here: tar 1.26 (CentOS 7) has no --sort.
LC_ALL=C find "$name" -print0 | LC_ALL=C sort -z |
    tar --no-recursion --null -T - --mtime=@0 --owner=0 --group=0 --numeric-owner \
        --mode='u+rwX,go+rX,go-w' -cf - | gzip -n -1 >package.tar.gz
ln package.tar.gz "$archive"
sha256sum "$archive"
