#!/usr/bin/env bash
# usage: package-linux.sh [--standalone] DIST NEW_ARCHIVE.tar.gz
set -euo pipefail
native=false
if [[ ${1:-} == --standalone ]]; then native=true; shift; fi
[[ $# == 2 ]] || { echo "usage: $0 [--standalone] DIST NEW_ARCHIVE.tar.gz" >&2; exit 2; }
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
[[ $(git -C "$src" rev-parse HEAD:src/tools/cargo) == "$(git -C "$src/src/tools/cargo" rev-parse HEAD)" ]]
driver=$(git -C "$src" rev-parse HEAD)
if $native; then
    read -r _ driver _ < "$dist/lib/rustlib/$host/scint-native"
    [[ -z $(find "$dist" \( -name 'libLLVM*' -o -name 'libhostcodegen*' \) -print -quit) ]]
    cmp "$dist/bin/wild-ld" "$dist/lib/rustlib/$host/bin/wild-ld/ld.bfd"
    tools="$dist/lib/rustlib/$host/bin"
    [[ $("$tools/gcc-ld/ld.lld" --version) == *'LLD 23.1.5 '* ]]
    if readelf -d "$tools/rust-lld" | grep -q NEEDED; then
        echo "Expected a standalone rust-lld" >&2
        exit 1
    fi
    for file in LLD LLVM zlib1g-dev libzstd-dev libc6; do
        [[ -s $dist/share/doc/lld/$file.txt ]]
    done
    for tool in gnm gstrip; do
        helper="$tools/collect-tools/$tool"
        [[ -x $helper ]]
        cmp "$here/collect-tool.sh" "$helper"
    done
    for tool in rustc cargo rustdoc clippy-driver cargo-clippy rustfmt cargo-fmt wild-ld; do
        deps=$(ldd -r "$dist/bin/$tool")
        if grep -Eq 'libLLVM|not found|undefined symbol' <<<"$deps"; then echo "$deps" >&2; exit 1; fi
    done
else
    [[ -f $dist/lib/rustlib/src/rust/library/core/src/lib.rs ]]
    bash "$here/check-llvm.sh" "$dist/lib" "$stock"
    [[ $(ls "$dist/lib/rustlib/$host/scint/"libhostcodegen-*.so | wc -l) == 1 ]]
    bash "$here/check-shipped-sources.sh" "$src" "$wild" "$dist"
fi
[[ $("$dist/bin/wild-ld" --version) == *0.11.0* ]]
for tool in rustc cargo rustdoc; do
    version=$("$dist/bin/$tool" -vV)
    grep -Fxq 'release: 1.100.0' <<<"$version"
    grep -Fxq "host: $host" <<<"$version"
    want=$driver
    if [[ $tool == cargo ]]; then want=$(git -C "$src/src/tools/cargo" rev-parse HEAD); fi
    grep -Fxq "commit-hash: $want" <<<"$version"
done
python3 "$here/../../scripts/check-scint-hints.py" "$dist/bin/rustc" "$src/src/tools/cargo"
mkdir -p "$(dirname "$archive")"
work=$(mktemp -d "$(dirname "$archive")/.package.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
name=scint-$host
root=$work/$name
mkdir -p "$root"
cp -a --reflink=auto "$dist" "$root/toolchain"
if $native; then
    install -m644 -t "$root" "$here"/../../{LICENSE,NOTICE}
    install -Dm644 "$src/compiler/rustc/mimalloc/LICENSE" "$root/licenses/mimalloc/LICENSE"
    bash "$here/install-rust-src.sh" "$root/toolchain" --standalone
    bash "$here/check-shipped-sources.sh" "$src" "$wild" "$root/toolchain" "$stock/lib/rustlib/src/rust"
    install -m755 "$src"/src/etc/rust-{gdb,gdbgui,lldb} "$root/toolchain/bin/"
    install -d "$root/toolchain/lib/rustlib/etc"
    install -m644 -t "$root/toolchain/lib/rustlib/etc" "$src"/src/etc/{rust_types,gdb_load_rust_pretty_printers,{gdb,lldb}_{lookup,providers}}.py
fi
for tool in clippy-driver cargo-clippy rustfmt cargo-fmt rust-gdb rust-lldb; do
    test -x "$root/toolchain/bin/$tool"
done
mkdir -p "$root/licenses"/{rust,wild} "$root/toolchain/share/doc/rust"
cp -r "$stock/share/doc/rust/"{COPYRIGHT*.html,licenses} "$root/toolchain/share/doc/rust/"
cp -r "$src/"{COPYRIGHT,LICENSE-*,LICENSES} "$root/licenses/rust/"
cp -r "$wild/"{LICENSE-*,LICENSES} "$root/licenses/wild/"
for tool in cargo rustfmt clippy; do
    mkdir "$root/licenses/$tool"
    cp "$src/src/tools/$tool"/LICENSE-* "$root/licenses/$tool/"
done
{
    if $native; then
        printf 'Scint source, driver and code generator: '
        cat "$dist/lib/rustlib/$host/scint-native"
    fi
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
