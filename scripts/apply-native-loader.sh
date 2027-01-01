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
install -m 0644 "$patches/native/host_codegen_image.rs" "$module"
git add "$module"
case "$(uname -sm)" in
    'Darwin arm64') platform=macos ;;
    'Linux x86_64') platform=linux ;;
    *) echo "Unsupported build host $(uname -sm)" >&2; exit 2 ;;
esac
if [[ $platform == macos && $1 == cargo ]]; then
    git apply --index "$patches/native/cargo-apple.patch"
fi
tree=$(git write-tree)
actual=$tree
if [[ $1 == rustc ]]; then
    actual=$(git ls-tree -r "$tree" | grep -v $'\tsrc/tools/cargo$' | git hash-object --stdin)
fi
key=$1-$platform-loader
expected=$(awk -v key="$key" '$1 == key {print $2}' "$patches/TREES")
[[ $actual == "$expected" ]] || { echo "$key is $actual, expected $expected" >&2; exit 1; }
# rustc and Cargo both use the reported commit to identify cached results.
stamp=$(git show -s --format=%cI HEAD)
export GIT_AUTHOR_DATE="$stamp" GIT_COMMITTER_DATE="$stamp"
export GIT_AUTHOR_NAME=Scint GIT_COMMITTER_NAME=Scint
export GIT_AUTHOR_EMAIL=scint@users.noreply.github.com GIT_COMMITTER_EMAIL=scint@users.noreply.github.com
parent=HEAD
if [[ $1 == rustc ]]; then
    # Bootstrap on GitHub Actions looks up CI LLVM at HEAD^1. Keep the entire
    # Scint compiler delta in one commit on top of the pinned upstream revision.
    parent=$(git rev-parse HEAD^1)
    [[ $parent == 0ef1bc386059596dada8fb65b50425aab2ea637a ]]
fi
revision=$(git commit-tree "$tree" -p "$parent" -m "Scint $1 for $(uname -sm)")
git checkout -q --detach "$revision"
