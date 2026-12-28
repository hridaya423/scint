#!/usr/bin/env bash
# CI caches and Docker layers keep a project's target folder and nothing else of ours.
# Such a copy must compile as many crates as stock does.
# Usage: test-target-only.sh TOOLCHAIN   STOCK=1.100.0
set -euo pipefail
candidate=${1:?usage: $0 TOOLCHAIN}
registry=${CARGO_HOME:-$HOME/.cargo}/registry
export RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}
cargo_shim=$(command -v cargo)
work=$(mktemp -d "${TMPDIR:-/tmp}/scint-target-only.XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/source/src" "$work/source/part/src"
cat >"$work/source/Cargo.toml" <<'EOF'
[package]
name = "kept"
version = "0.0.0"
edition = "2021"
[dependencies]
part = { path = "part" }
cfg-if = "=1.0.4"
memchr = "=2.8.3"
jobserver = "=0.1.35"
hashbrown = "=0.17.1"
[workspace]
EOF
printf '[package]\nname = "part"\nversion = "0.0.0"\nedition = "2021"\n[dependencies]\nequivalent = "=1.0.2"\n' >"$work/source/part/Cargo.toml"
printf 'pub fn one() -> u8 { 1 }\n' >"$work/source/part/src/lib.rs"
printf 'fn main() { println!("{}", part::one()) }\n#[test]\nfn t() {}\n' >"$work/source/src/main.rs"
# A second machine has the same HOME and Cargo home paths as the first, as CI and Docker do: Cargo's
# fingerprints hold the registry's absolute paths, so another path makes stock compile everything too.
machine() {
    rm -rf "$1"
    mkdir -p "$1/cargo" "$1/home"
    cp -a "$registry" "$1/cargo/registry"
}
compiled() {
    local machine=$1 project=$2 toolchain=$3
    shift 3
    (cd "$project" && HOME=$machine/home CARGO_HOME=$machine/cargo "$cargo_shim" "+$toolchain" "$@" --offline --message-format=json 2>"$machine.err") >"$machine.json" || {
        cat "$machine.err" >&2
        return 1
    }
    grep '"reason":"compiler-artifact"' "$machine.json" | grep -c '"fresh":false' || true
}
row() {
    local dir=$1 move=$2 toolchain destination counts=()
    shift 2
    for toolchain in "${STOCK:-1.100.0}" "$candidate"; do
        rm -rf "$dir"
        mkdir -p "$dir"
        machine "$dir/one"
        cp -a "$work/source" "$dir/project"
        compiled "$dir/one" "$dir/project" "$toolchain" "$@" >/dev/null
        mv "$dir/project" "$dir/kept"
        destination=$dir/project
        [ "$move" = same ] || destination=$dir/elsewhere
        machine "$dir/one"
        cp -a "$dir/kept" "$destination"
        rm -rf "$dir/kept"
        counts+=("$(compiled "$dir/one" "$destination" "$toolchain" "$@")")
    done
    echo "${counts[0]} ${counts[1]}"
}
rows=0
for command in "build" "build --release" "check" "test --no-run"; do
    for move in same moved; do
        row "$work/row$rows" "$move" $command >"$work/result$rows" &
        rows=$((rows + 1))
        [ $((rows % $(getconf _NPROCESSORS_ONLN))) -ne 0 ] || wait
    done
done
wait
failed=0
n=0
for command in "build" "build --release" "check" "test --no-run"; do
    for move in same moved; do
        stock= ours=
        read -r stock ours <"$work/result$n" || true
        n=$((n + 1))
        # A row where stock compiles anything cannot fail the candidate, so it proves nothing.
        if [ "$stock" != 0 ]; then
            verdict=VOID failed=1
        elif [ "$ours" = 0 ]; then
            verdict=ok
        else
            verdict=FAIL failed=1
        fi
        printf '%-4s %-16s %-5s compiled: stock %s, ours %s\n' "$verdict" "$command" "$move" "${stock:-?}" "${ours:-?}"
    done
done
exit $failed
