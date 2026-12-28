#!/bin/bash
# Fails unless Cargo of each given toolchain really builds with all of Scint's defaults. Without a message Cargo
# leaves them all off, or, if bin/ has no rustdoc or a program stands in front of the compiler, runs in proxy mode:
# the compiler flags are there, but the stores, target seeds, reuse for check and early starts are off.
# Usage: assert-scint-on.sh TOOLCHAIN...    Run it in the environment and directory of the gate or timing.
set -euo pipefail
[ $# -gt 0 ] || { echo "usage: $0 TOOLCHAIN..." >&2; exit 2; }
work=$(mktemp -d "${TMPDIR:-/tmp}/scint-on.XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/src"
printf '[package]\nname = "probe"\nversion = "0.1.0"\nedition = "2021"\n[workspace]\n' >"$work/Cargo.toml"
echo 'fn main() {}' >"$work/src/main.rs"
bad=0
for name; do
    if ! out=$(CARGO_LOG=cargo=debug cargo "+$name" build -v --offline --manifest-path "$work/Cargo.toml" --target-dir "$work/target" 2>&1); then
        echo "$out" >&2; echo "FAIL $name: the probe does not build" >&2; bad=1
    elif grep -q 'Scint compiler proven behind' <<<"$out"; then
        echo "FAIL $name: PROXY MODE, only the compiler flags are on. Is there a rustdoc beside rustc, or a wrapper?" >&2; bad=1
    elif ! grep -q 'DEBUG.*cargo::' <<<"$out"; then
        echo "FAIL $name: Cargo wrote no log, so its state is unknown" >&2; bad=1
    elif grep -q 'Running.*--scint=' <<<"$out"; then
        echo "ok   $name: Scint is on"
    else
        echo "FAIL $name: Scint is OFF, this toolchain builds like stock Cargo" >&2; bad=1
    fi
    rm -rf "$work/target"
done
exit $bad
