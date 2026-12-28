#!/usr/bin/env bash
# Prints which Cargo and rustc a command really runs, and fails if either is stock's.
#
#   who-ran.sh CARGO [ARG...]     for example: who-ran.sh cargo +scint-b14
#
# Call it from a test with the same environment and the same Cargo command as the test itself,
# before the first result is counted. STOCK=1 turns the check around, for the stock side of a comparison.
# It builds a new, empty crate, because `rustc --version` does not show which rustc Cargo starts.
set -euo pipefail
stock_rustc=${STOCK_COMMIT:-0ef1bc386059596dada8fb65b50425aab2ea637a} # rust 1.100.0
[[ $# -ge 1 ]] || { sed -n 2,9p "$0" >&2; exit 2; }
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
mkdir "$work/src"; : >"$work/src/lib.rs"
printf '[package]\nname = "who_ran"\nversion = "0.0.0"\nedition = "2021"\n[workspace]\n' >"$work/Cargo.toml"
cd "$work"
cargo_version=$("$@" -vV)
output=$(CARGO_TARGET_DIR=$work/target SCINT_ACTION_CACHE=0 SCINT_SHARED_CACHE=0 "$@" check -v --offline 2>&1) || { echo "$output" >&2; exit 1; }
rustc=$(sed -nE 's/^ *Running `(.*[ \/])?([^ `]*rustc) --crate-name who_ran .*/\1\2/p' <<<"$output" | head -1)
[[ -n $rustc ]] || { echo "who-ran: no rustc command in the output:"; echo "$output"; } >&2
[[ -n $rustc ]] || exit 1
rustc=${rustc##* }; rustc=$(command -v "$rustc")
commit=$("$rustc" -vV | sed -n 's/^commit-hash: //p')
threads=$(grep -oE 'threads=[0-9]+' <<<"$output" | head -1 || true)
echo "who-ran: cargo $(sed -n 's/^commit-hash: //p' <<<"$cargo_version" | cut -c1-9), rustc $rustc ${commit:0:9}, ${threads:-no thread option}"
if [[ -n ${STOCK:-} ]]; then
    [[ $commit == "$stock_rustc" ]] || { echo "who-ran: this is not stock's rustc" >&2; exit 1; }
else
    [[ -n $commit && $commit != "$stock_rustc" ]] || { echo "who-ran: stock's rustc ran, not ours" >&2; exit 1; }
fi
