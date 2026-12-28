#!/usr/bin/env bash
# usage: test-instructions.sh TOOLCHAIN   `cargo check -j1` of crates whose constant evaluation the compiler's
# profile must cover needs fewer user instructions than stock 1.100.0. Needs gcc and a hardware counter.
set -euo pipefail
tc=${1:?usage: $0 toolchain}
here=$(cd "$(dirname "$0")/.." && pwd)
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
gcc -O2 -o "$root/icount" "$here/scripts/icount.c"
bash "$here/scripts/assert-scint-on.sh" "$tc"
fail=0
for crate in zlib-rs=0.6.9 zmij=1; do
    name=${crate%=*}
    for T in 1.100.0 "$tc"; do
        arm=$root/$name-$T
        CARGO_HOME=$arm/home cargo +1.100.0 new -q "$arm/project"
        cd "$arm/project"
        # A toolchain's first build also pays for work done once, such as hashing it for the store.
        CARGO_HOME=$arm/home cargo "+$T" check -q --offline
        CARGO_HOME=$arm/home cargo +1.100.0 add -q "$name@=${crate#*=}" 2>/dev/null ||
            CARGO_HOME=$arm/home cargo +1.100.0 add -q "$name@${crate#*=}"
        CARGO_HOME=$arm/home cargo +1.100.0 fetch -q
        CARGO_HOME=$arm/home "$root/icount" cargo "+$T" check -q -j1 --offline >/dev/null 2>"$arm/err" ||
            { cat "$arm/err"; echo "FAIL $name $T: check failed"; exit 1; }
        n=$(tail -1 "$arm/err")
        [[ $n =~ ^[0-9]+$ && $n -gt 0 ]] || { echo "FAIL no hardware instruction counter here"; exit 1; }
        [[ $T == 1.100.0 ]] && stock=$n || ours=$n
    done
    echo "$name: stock $stock ours $ours ($(awk "BEGIN{printf \"%.3f\", $ours/$stock}"))"
    ((ours < stock)) || { echo "FAIL $name: not below stock"; fail=1; }
done
exit $fail
