#!/usr/bin/env bash
# Fetches the projects in training.txt at their commits, with the recorded lock files, and their crates.
set -euo pipefail
[[ $# == 1 ]] || { echo "usage: $0 TRAINING_DIRECTORY" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1"
cd "$1"
while read -r name repository commit edit _; do
    [[ $name == \#* || -z $name ]] && continue
    if [[ ! -d $name ]]; then
        git init -q "$name"
        git -C "$name" fetch -q --no-tags --depth=1 "https://github.com/$repository.git" "$commit"
        git -C "$name" checkout -q --detach FETCH_HEAD
    fi
    [[ $(git -C "$name" rev-parse HEAD) == "$commit" && -f $name/$edit ]] || { echo "$name: wrong commit or no $edit" >&2; exit 1; }
    if [[ -f $here/training-locks/$name.lock ]]; then
        cp "$here/training-locks/$name.lock" "$name/Cargo.lock"
    elif [[ ! -f $name/Cargo.lock ]]; then
        cargo +1.100.0 generate-lockfile --manifest-path "$name/Cargo.toml"
    fi
    CARGO_NET_OFFLINE=false cargo +1.100.0 fetch -q --locked --manifest-path "$name/Cargo.toml"
done <"$here/training.txt"
