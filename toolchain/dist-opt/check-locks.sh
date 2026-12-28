#!/usr/bin/env bash
# usage: check-locks.sh RUST_SOURCE WILD_SOURCE CARGO_BINARY STOCK_CARGO
# The package is built from the locks of the upstream releases; only entries our own dependencies need are added.
set -euo pipefail
rust=$1 wild=$2 cargo=$3 stock=$4 here=$(cd "$(dirname "$0")" && pwd)
base=0ef1bc386059596dada8fb65b50425aab2ea637a
ours_new="cobs-0.3.0 embedded-io-0.4.0 embedded-io-0.6.1 junction-2.1.0 libmimalloc-sys-0.1.49 mimalloc-0.1.52 object-0.38.1 postcard-1.2.0 toml-spanner-1.0.3"
fail() { echo "LOCK CHECK FAIL: $*" >&2; exit 1; }
tracked() { git -C "$1" ls-files --error-unmatch Cargo.lock >/dev/null 2>&1 || fail "$1/Cargo.lock is missing or untracked"
    git -C "$1" diff --quiet HEAD -- Cargo.lock || fail "$1/Cargo.lock differs from its commit"; }
packages() { awk -F'"' '/^name = /{n=$2} /^version = /{if(n!=""){print n"-"$2; n=""}}' | LC_ALL=C sort; }
only_adds() { # OLD NEW ALLOWED_PACKAGES LABEL
    local d; d=$(diff <(packages <"$1") <(packages <"$2") || :)
    ! grep -q '^<' <<<"$d" || fail "$4: upstream versions are gone: $(grep '^<' <<<"$d" | tr '\n' ' ')"
    [[ $(sed -n 's/^> //p' <<<"$d" | tr '\n' ' ') == "${3:+$3 }" ]] || fail "$4: added packages are not the listed ones: $(sed -n 's/^> //p' <<<"$d" | tr '\n' ' ')"
    ! diff "$1" "$2" | grep -q '^<' || fail "$4: lines of the upstream lock were removed or changed"
}
tracked "$rust/src/tools/cargo"; tracked "$rust"; tracked "$wild"
only_adds "$here/cargo-official-1.100.0.lock" "$rust/src/tools/cargo/Cargo.lock" "$ours_new" cargo
only_adds <(git -C "$rust" show "$base:Cargo.lock") "$rust/Cargo.lock" "" rustc
git -C "$rust" diff --quiet "$base" HEAD -- library/Cargo.lock || fail "library/Cargo.lock differs from upstream"
git -C "$wild" diff --quiet HEAD -- Cargo.lock || fail "Wild's lock differs from upstream"
libs() { "$1" -vV | grep -E '^(libgit2|libcurl|ssl):'; }
[[ $(libs "$cargo") == "$(libs "$stock")" ]] || fail "library versions: ours $(libs "$cargo" | tr '\n' ' ') stock $(libs "$stock" | tr '\n' ' ')"
echo LOCK-CHECK-PASS
