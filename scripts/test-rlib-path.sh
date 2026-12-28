#!/usr/bin/env bash
# A tool may hand the .rlib that Cargo's JSON names for a registry crate straight to rustc.
# Usage: test-rlib-path.sh TOOLCHAIN   STOCK=1.100.0
set -euo pipefail
candidate=${1:?usage: $0 TOOLCHAIN}
work=$(mktemp -d "${TMPDIR:-/tmp}/scint-rlib.XXXXXX")
trap 'rm -rf "$work"' EXIT
failed=0
for toolchain in "${STOCK:-1.100.0}" "$candidate"; do
    for profile in dev release; do
        project=$work/$toolchain-$profile
        cargo +1.100.0 new -q --name app "$project"
        printf 'cfg-if = "=1.0.4"\n' >>"$project/Cargo.toml"
        rlib=$(cd "$project" && cargo "+$toolchain" build -q --profile "$profile" --message-format=json |
            grep -o '"[^"]*libcfg_if[^"]*\.rlib"' | head -1 | tr -d '"')
        printf 'fn main() { cfg_if::cfg_if! { if #[cfg(unix)] { println!("unix") } else { println!("other") } } }\n' >"$project/use.rs"
        if (cd "$project" && rustc "+$toolchain" --edition 2021 --extern "cfg_if=$rlib" use.rs -o use >use.log 2>&1) &&
            [ "$("$project/use")" = unix ]; then
            echo "ok   $toolchain $profile"
        else
            echo "FAIL $toolchain $profile"
            head -5 "$project/use.log"
            failed=1
        fi
    done
done
exit $failed
