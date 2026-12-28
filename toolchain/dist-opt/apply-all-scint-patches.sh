#!/usr/bin/env bash
# Applies toolchain/patches/v1 to the upstream commits of Rust 1.100.0 and its Cargo and records the result as
# one commit each. Author, date and message are fixed, so every run produces the same two commit ids.
set -euo pipefail
export LC_ALL=C
here=$(cd "$(dirname "$0")" && pwd)
patches=$here/../patches/v1
root=${SCINT_RUST_SRC:?set SCINT_RUST_SRC to the Rust checkout}
root=$(cd "$root" && pwd)
cargo=$root/src/tools/cargo
upstream=0ef1bc386059596dada8fb65b50425aab2ea637a
# Both paths must be dedicated disposable checkouts, not parent repositories.
for dir in "$root" "$cargo"; do
    [[ $(git -C "$dir" rev-parse --show-toplevel) -ef "$dir" ]] || exit 1
    git -C "$dir" diff --quiet --ignore-submodules=all
    git -C "$dir" diff --cached --quiet
done
fetch() { git -C "$1" fetch -q --no-tags --no-recurse-submodules --depth=1 "https://github.com/$2.git" "$3"; }
git -C "$root" cat-file -e "$upstream^{commit}" 2>/dev/null || fetch "$root" rust-lang/rust "$upstream"
stock_cargo=$(git -C "$root" ls-tree "$upstream" src/tools/cargo | awk '$2 == "commit" {print $3}')
[[ $stock_cargo =~ ^[a-f0-9]{40}$ ]]
git -C "$cargo" cat-file -e "$stock_cargo^{commit}" 2>/dev/null || fetch "$cargo" rust-lang/cargo "$stock_cargo"
git -C "$root" checkout -q -f --detach "$upstream"
git -C "$cargo" checkout -q -f --detach "$stock_cargo"
git -C "$root" apply --index "$patches/rustc.patch"
git -C "$cargo" apply --index "$patches/cargo.patch"
# rustc and Cargo keep their commit in the keys of compiled and incremental results.
stamp=$(git -C "$root" show -s --format=%cI "$upstream")
revision() (
    export GIT_AUTHOR_DATE="$stamp" GIT_COMMITTER_DATE="$stamp" GIT_AUTHOR_NAME=Scint GIT_COMMITTER_NAME=Scint
    export GIT_AUTHOR_EMAIL=scint@users.noreply.github.com GIT_COMMITTER_EMAIL=scint@users.noreply.github.com
    git -C "$1" commit-tree "$(git -C "$1" write-tree)" -p "$2" -m "$3"
)
cargo_id=$(revision "$cargo" "$stock_cargo" "Scint Cargo based on $stock_cargo")
git -C "$cargo" checkout -q --detach "$cargo_id"
git -C "$root" update-index --cacheinfo "160000,$cargo_id,src/tools/cargo"
compiler_id=$(revision "$root" "$upstream" "Scint based on Rust 1.100.0")
git -C "$root" checkout -q --detach "$compiler_id"
bash "$here/check-shipped-sources.sh" "$root" -
