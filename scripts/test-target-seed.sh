#!/usr/bin/env bash
set -euo pipefail

toolchain=${1:-scint}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export CARGO_HOME="$tmp/home" CARGO_TARGET_DIR="$tmp/target"
unset SCINT_TARGET_SEED SCINT_SHARED_CACHE
export SCINT_UNSAFE_TARGET_RESTORE=1
cd "$tmp"
mkdir src
printf '[package]\nname = "seed_probe"\nversion = "0.1.0"\nedition = "2024"\n' > Cargo.toml
echo 'fn main() { println!("first"); }' > src/main.rs

run() {
    cargo "+$toolchain" "$@" --offline
}

mkdir target external
printf 'stable' > target/stable
ln target/stable target/alias
printf 'independent' > target/independent
printf 'old' > target/mutable
printf 'external' > external/value
ln -s "$tmp/external" target/link
run build
seeds=("$CARGO_HOME"/scint-target-seeds/*)
[[ ${#seeds[@]} == 1 && -x ${seeds[0]}/debug/seed_probe ]]
seed=${seeds[0]}
[[ ! "$seed/stable" -ef target/stable ]]
if [[ ${2:-} == --expect-reuse && $(uname) == Linux ]]; then
    first=$(stat -c %i "$seed/independent")
fi
touch "$seed/probe"
run build
[[ -f "$seed/probe" ]] || { echo "Fresh build replaced snapshot" >&2; exit 1; }
run check
[[ -f "$seed/probe" ]] || { echo "Check displaced build snapshot" >&2; exit 1; }
echo 'fn main() { println!("checked"); }' > src/main.rs
run check
[[ -f "$seed/probe" && $("$seed/debug/seed_probe") == first ]]
mv target checked-target
run build
[[ $(target/debug/seed_probe) == checked ]]
unlink target/probe
[[ -L target/link && $(readlink target/link) == "$tmp/external" ]]
run check
touch "$seed/probe"
run check
[[ -f "$seed/probe" ]] || { echo "Fresh check replaced snapshot" >&2; exit 1; }

printf 'new' > target/mutable
touch -r "$seed/mutable" target/mutable
unlink target/link
mkdir target/link
cp -p external/value target/link/value
echo 'fn main() { println!("second"); }' > src/main.rs
run build
[[ ! -f "$seed/probe" && $("$seed/debug/seed_probe") == second ]]
[[ $(<"$seed/mutable") == new ]]
[[ ! "$seed/link/value" -ef external/value ]]
[[ ! "$seed/stable" -ef target/stable ]]
if [[ ${2:-} == --expect-reuse && $(uname) == Linux ]]; then
    [[ "$seed/stable" -ef "$seed/alias" ]]
    [[ $(stat -c %i "$seed/independent") == "$first" ]] || { echo "Unchanged file copied" >&2; exit 1; }
fi
mv target previous
run build
[[ $(target/debug/seed_probe) == second ]]
[[ ! target/stable -ef "$seed/stable" ]]
printf 'edited' > target/stable
[[ $(<"$seed/stable") == stable && $(<previous/stable) == stable ]]
if [[ ${2:-} == --expect-reuse && $(uname) == Linux ]]; then
    [[ target/stable -ef target/alias && $(<target/alias) == edited ]]
else
    [[ $(<target/alias) == stable || target/stable -ef target/alias ]]
fi
echo 'fn main() { let _: u8 = "wrong"; }' > src/main.rs
if run build 2>error.log; then exit 1; fi
grep -q E0308 error.log
[[ $("$seed/debug/seed_probe") == second ]]
echo "Fresh build/check, changed build, restore and failed build passed"
