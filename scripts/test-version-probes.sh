#!/usr/bin/env bash
set -euo pipefail
cd "${1:-.}"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export SCINT_TARGET_SEED=0 SCINT_SHARED_CACHE=0 CARGO_TARGET_DIR="$tmp/target"
unset RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_CACHE_RUSTC_INFO
CARGO_NET_OFFLINE=false CARGO_TARGET_DIR="$tmp/fetch" "${CARGO:-cargo}" fetch --locked -q ||
    { echo "crate missing: the workspace's dependencies could not be fetched" >&2; exit 1; }
probe() {
    strace -f -s 512 -e execve -o "$tmp/log" "${CARGO:-cargo}" check --locked --offline -q
    separate=$(grep -cE '/rustc", \["[^"]+", "-vV"\].* = 0$' "$tmp/log" || :)
    fused=$(grep -cE '(/rustc|/proc/self/fd/[0-9]+)", \["[^"]+", "--scint-version-and-print", .* = 0$' "$tmp/log" || :)
    echo "$1: $separate separate, $fused fused"
    (( separate == $2 && fused == $3 ))
}
probe cold 0 1
probe warm 0 0
CARGO_CACHE_RUSTC_INFO=0 probe disabled 4 0
cat >"$tmp/wrapper" <<'SH'
#!/bin/sh
if [ "$2" = -vV ]; then echo version >>"$LOG"; fi
exec "$@"
SH
chmod +x "$tmp/wrapper"
export LOG="$tmp/versions"
for var in RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER; do
    export "$var=$tmp/wrapper"
    : >"$LOG"
    CARGO_TARGET_DIR="$tmp/$var" "${CARGO:-cargo}" check --locked --offline -q
    test "$(wc -l <"$LOG")" -ge 2
    unset "$var"
done
printf '#!/bin/sh\necho broken-compiler >&2\nexit 42\n' >"$tmp/broken"
chmod +x "$tmp/broken"
if RUSTC="$tmp/broken" "${CARGO:-cargo}" check --locked --offline 2>"$tmp/error"; then exit 1; fi
grep -q broken-compiler "$tmp/error"
