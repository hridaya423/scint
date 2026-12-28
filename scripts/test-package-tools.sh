#!/usr/bin/env bash
# usage: test-package-tools.sh PACKAGE.tar.gz
# Every tool of the unpacked package resolves all its symbols against the shipped compiler library, and each
# runs once from an empty home. A driver exchanged after linking (BOLT) must not leave a tool behind.
set -euo pipefail
pkg=$(realpath "$1")
d=$(mktemp -d)
trap 'rm -rf "$d"' EXIT
mkdir "$d/pk" "$d/home"
# The C compiler the machine links with; a build box may keep it outside /usr/bin.
ccdir=$(dirname "$(command -v cc)")
tar xzf "$pkg" -C "$d/pk"
t=$(echo "$d"/pk/*/toolchain)
n=0
while IFS= read -r -d '' f; do
    head -c4 "$f" | grep -q ELF || continue
    readelf -d "$f" 2>/dev/null | grep -q 'NEEDED.*librustc_driver' || continue
    r=$(LD_LIBRARY_PATH="$t/lib" ldd -r "$f" 2>&1)
    if grep -E 'undefined symbol|not found' <<<"$r"; then echo "FAIL unresolved: ${f#"$t"/}"; exit 1; fi
    grep -q "librustc_driver.* => $t/" <<<"$r" || { echo "FAIL not the shipped library: ${f#"$t"/}"; grep librustc_driver <<<"$r"; exit 1; }
    echo "linked ok ${f#"$t"/}"
    n=$((n + 1))
done < <(find "$t/bin" "$t/libexec" -type f -print0 2>/dev/null)
((n >= 3)) || { echo "FAIL only $n tools link the compiler library"; exit 1; }
run() {
    env -i HOME="$d/home" PATH="$t/bin:$ccdir:/usr/bin:/bin" "$@" >"$d/log" 2>&1 || { echo "FAIL $*"; tail -30 "$d/log"; exit 1; }
    echo "ok $*"
}
# A Cargo built without its commit takes itself for a dev build and accepts every -Z flag (203).
env -i HOME="$d/home" PATH="$t/bin:$ccdir:/usr/bin:/bin" cargo -vV | grep '^commit-hash: [0-9a-f]\{40\}$' || { echo "FAIL cargo has no commit hash"; exit 1; }
run cargo new -q --lib "$d/p"
printf '/// ```\n/// assert_eq!(p::two(), 2);\n/// ```\npub fn two() -> u32 {\n    2\n}\n' >"$d/p/src/lib.rs"
cd "$d/p"
for c in "check" "build" "build --release" "test" "test --doc" "doc" "clippy -- -D warnings" "fmt --check"; do
    read -ra a <<<"$c"
    run cargo "${a[@]}"
done
grep -q 'two' target/doc/p/index.html
if env -i HOME="$d/home" PATH="$t/bin:$ccdir:/usr/bin:/bin" cargo check -Zohm-worktree-seeds >"$d/log" 2>&1; then echo "FAIL -Z accepted on stable"; exit 1; fi
echo "ok -Z refused"
echo PACKAGE-TOOLS-PASS
