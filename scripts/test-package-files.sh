#!/usr/bin/env bash
# The package has the files of stock's default rustup components, plus rust-src and llvm-tools; every difference is named here.
# usage: test-package-files.sh STOCK_SYSROOT PACKAGE.tar.gz [DOCS.tar.gz...]   (rustup profile default plus rust-src)
set -euo pipefail
export LC_ALL=C
stock=${1:?stock sysroot}; shift; : "${1:?package}"
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
norm() { sed -E 's/(librustc_driver|libstd|-)[0-9a-f]{16}\./\1HASH./' | sort -u; }
for c in rustc cargo rust-std rustfmt clippy rust-docs rust-src llvm-tools; do
    m=$(ls "$stock"/lib/rustlib/manifest-$c-* "$stock"/lib/rustlib/manifest-$c "$stock"/lib/rustlib/manifest-$c-preview-* 2>/dev/null | head -1) ||:
    [[ $m ]] || { echo "FAIL stock has no component $c"; exit 1; }
    while IFS=: read -r kind path; do
        if [[ $kind == dir ]]; then (cd "$stock" && find "$path" -type f -o -type l); else echo "$path"; fi
    done <"$m"
done | norm >"$work/stock"
for p in "$@"; do tar tzf "$p"; done | grep -v '/$' | sed 's|^[^/]*/toolchain/||' | norm >"$work/ours"
# Extra: Wild and its linker names, our code generator's library, the launcher and package records, licences,
# git dot files in rust-src.
extra='^(share/doc/lld/(LLVM|LLD|libc6|libzstd-dev|zlib1g-dev)\.txt|bin/wild-ld|lib/rustlib/[^/]+/bin/collect-tools/g(nm|strip)|lib/rustlib/[^/]+/bin/wild-ld/ld\.(bfd|lld)|lib/rustlib/[^/]+/scint/libhostcodegen-[0-9a-f]{12}-HASH\.so|lib/rustlib/src/.*/\.git(ignore|attributes|modules)|scint-[^/]+/(bin/scint|BUILD-INFO|FILES(-docs)?\.sha256|licenses/.*))$'
missing=${MISSING_ALLOWED:-'^$'}
bad=$({ comm -23 "$work/stock" "$work/ours" | grep -Ev "$missing" | sed 's/^/missing /'; comm -13 "$work/stock" "$work/ours" | grep -Ev "$extra" | sed 's/^/extra /'; } || :)
if [[ $bad ]]; then echo "$bad" | head -80; echo "FAIL package files: $(echo "$bad" | wc -l) unnamed differences"; exit 1; fi
echo PACKAGE-FILES-PASS
