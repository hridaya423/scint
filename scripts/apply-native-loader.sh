#!/usr/bin/env bash
set -euo pipefail
patches=$(cd "$(dirname "$0")/../toolchain/patches/v1" && pwd)
case "${1:?expected cargo or rustc}" in
    cargo) module=src/compiler/host_codegen_image.rs ;;
    rustc) module=compiler/rustc_interface/src/host_codegen_image.rs ;;
    *) exit 2 ;;
esac
test ! -e "$module"
git apply --index "$patches/native/$1-loader.patch"
cp "$patches/native/host_codegen_image.rs" "$module"
git add "$module"
if [[ $1 == cargo && $(uname -s) == Darwin ]]; then
    [[ $(git write-tree) == "$(awk '$1=="cargo-macos-loader" {print $2}' "$patches/TREES")" ]]
fi
# rustc and Cargo both use the reported commit to identify cached results.
stamp=$(git show -s --format=%cI HEAD)
export GIT_AUTHOR_DATE="$stamp" GIT_COMMITTER_DATE="$stamp"
export GIT_AUTHOR_NAME=Scint GIT_COMMITTER_NAME=Scint
export GIT_AUTHOR_EMAIL=scint@users.noreply.github.com GIT_COMMITTER_EMAIL=scint@users.noreply.github.com
revision=$(git commit-tree "$(git write-tree)" -p HEAD -m "Scint $1 for $(uname -sm)")
git checkout -q --detach "$revision"
