#!/usr/bin/env bash
# test-wrapper-changes.sh STOCK OURS (218): after each change to RUSTC_WRAPPER, the same compiles as stock.
# Two known differences, both right and one compile more than stock: "no wrapper" (F10), and "wrapper that changes the program"
# (our shortcuts go off because the compiler no longer gets our arguments; stock keeps the old program). Anything else fails.
set -uo pipefail
run() { # TOOLCHAIN
    local w; w=$(mktemp -d); export CARGO_HOME=$w/home RUSTC_WRAPPER=$w/bin/w; unset CARGO_TARGET_DIR RUSTC RUSTC_WORKSPACE_WRAPPER
    mkdir -p "$w/home" "$w/bin" "$w/p/src"; cd "$w/p"; echo 'fn main() {}' >src/main.rs
    printf '[package]\nname = "p"\nversion = "0.1.0"\nedition = "2024"\n' >Cargo.toml; touch -d 2026-01-01 "$w/stamp"
    wrapper() { printf '#!/bin/sh\n# %s\nexec "$@"\n' "$2" >"$1"; chmod +x "$1"; [ "${3-}" = new ] || touch -r "$w/stamp" "$1"; }
    step() { local out rc; out=$(cargo "+$1" build 2>&1); rc=$?; echo "$2: rc $rc, compiled $(grep -c 'Compiling p ' <<<"$out")"; }
    wrapper "$w/bin/w" A; step "$1" first; sleep 2.2; step "$1" unchanged; step "$1" "unchanged again"
    for e in $(find "$w/home/scint-tool-hashes" -type f 2>/dev/null); do printf '%s\n%064d' "$(head -1 "$e")" 0 >"$e"; done; step "$1" "altered entry"
    wrapper "$w/n" B; mv "$w/n" "$w/bin/w"; step "$1" "replaced, same size and mtime"
    wrapper "$w/bin/w" C; step "$1" "edited, same size and mtime"
    wrapper "$w/bin/w" longer new; step "$1" "edited, new size and mtime"
    wrapper "$w/one" D; wrapper "$w/two" E; ln -s "$w/one" "$w/bin/l"; export RUSTC_WRAPPER=$w/bin/l; step "$1" "other wrapper path"
    ln -sfn "$w/two" "$w/bin/l"; step "$1" "symlink repointed"
    printf '#!/bin/sh\nexec "$@" --cfg changed\n' >"$w/two"; step "$1" "wrapper that changes the program"
    unset RUSTC_WRAPPER; step "$1" "no wrapper"
}
d=$(mktemp -d); (run "$1") >"$d/stock" 2>&1 & (run "$2") >"$d/ours" 2>&1 & wait
cat "$d/stock"
grep -q '^no wrapper: rc 0' "$d/stock" || { echo "FAIL stock run incomplete"; exit 1; }
if diff <(grep -vE '^(no wrapper|wrapper that changes the program):' "$d/stock") <(grep -vE '^(no wrapper|wrapper that changes the program):' "$d/ours") && grep -q '^no wrapper: rc 0' "$d/ours" && grep -q '^wrapper that changes the program: rc 0' "$d/ours"; then echo "PASS same as stock except the two known rows"; else diff "$d/stock" "$d/ours"; echo FAIL; exit 1; fi
