#!/usr/bin/env bash
# usage: check-shipped-sources.sh RUST_ROOT|- WILD_SRC|- [PACKAGED_TOOLCHAIN [STOCK_RUST_SRC]]
# Fails when a patched tree differs from the one recorded in toolchain/patches/v1/TREES.
set -euo pipefail
trees=$(cd "$(dirname "$0")" && pwd)/../patches/v1/TREES
fail=0
want() { awk -v n="$1" '$1 == n {print $2}' "$trees"; }
same() { if [[ $2 == "$(want "$1")" ]]; then echo "same $1 $2"; else echo "DIFFERS $1: got $2, shipped $(want "$1")" >&2; fail=1; fi; }
if [[ $1 != - ]]; then
    suffix=
    if [[ -n ${3:-} ]]; then suffix=-linux-loader; fi
    same "rustc$suffix" "$(git -C "$1" ls-tree -r HEAD | grep -v $'\tsrc/tools/cargo$' | git hash-object --stdin)"
    same "cargo$suffix" "$(git -C "$1/src/tools/cargo" rev-parse 'HEAD^{tree}')"
fi
if [[ $2 != - ]]; then
    idx=$(mktemp -u)
    wild=$(export GIT_INDEX_FILE=$idx; git -C "$2" read-tree HEAD && git -C "$2" add -A . && git -C "$2" write-tree)
    rm -f "$idx"
    same wild "$wild"
fi
if [[ -n ${3:-} ]]; then
    src=$3/lib/rustlib/src/rust n=0 bad=0
    while IFS= read -r f; do
        n=$((n + 1))
        from=$1
        # install-rust-src.sh copies libunwind from rust-src. Standalone builds have no LLVM checkout.
        if [[ -n ${4:-} && $f == ./src/llvm-project/libunwind/* ]]; then from=$4; fi
        cmp -s "$src/$f" "$from/$f" || { echo "DIFFERS packaged source $f" >&2; bad=$((bad + 1)); }
    # The bootstrap adds library/vendor (the crates.io sources Cargo.lock pins) and the config that points at it.
    done < <(cd "$src" && find . -type f ! -path "./library/vendor/*" ! -path "./library/.cargo/config.toml")
    echo "packaged source: $n files (vendored crates and their config not compared), $bad differ"
    [[ $n -gt 0 && $bad == 0 ]] || fail=1
fi
exit $fail
