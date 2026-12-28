#!/usr/bin/env bash
set -euo pipefail
rustc=${1:-rustc}
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cat >"$dir/generic.rs" <<'RS'
#![crate_type = "lib"]
#[no_mangle]
pub fn release(_: std::sync::RwLockReadGuard<'_, i32>) {}
RS
for level in 0 1 2 3 s z; do
    for mode in default yes no; do
        args=()
        if [[ $mode != default ]]; then args+=("-Zshare-generics=$mode"); fi
        RUSTC_BOOTSTRAP=1 "$rustc" "$dir/generic.rs" "-Copt-level=$level" \
            -Cno-prepopulate-passes --emit=llvm-ir -o "$dir/$mode.ll" "${args[@]}"
        grep '^define ' "$dir/$mode.ll" >"$dir/$mode.defs"
    done
    if cmp -s "$dir/yes.defs" "$dir/no.defs"; then
        echo "Inconclusive generic linkage probe at opt-level=$level" >&2
        exit 1
    fi
    case $level in
        2|3) expected=no ;;
        *) expected=yes ;;
    esac
    echo "opt-level=$level expects share-generics=$expected"
    diff -u "$dir/$expected.defs" "$dir/default.defs"
done
