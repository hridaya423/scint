#!/usr/bin/env bash
set -euo pipefail
[[ $# == 1 ]] || { echo "usage: $0 DIST" >&2; exit 2; }
dist=$(realpath "$1")
rustc=$dist/bin/rustc
version=$("$rustc" -vV)
commit=$(awk '/^commit-hash:/ {print $2}' <<<"$version")
host=$(awk '/^host:/ {print $2}' <<<"$version")
[[ $commit =~ ^[0-9a-f]{40}$ && $("$rustc" --print sysroot) == "$dist" ]]
[[ -z $(find "$dist/lib/rustlib/src" -type l -print -quit) ]]
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
mkdir -p bare/lib/rustlib library/core/src/ops
ln -s "$dist/lib/rustlib/$host" bare/lib/rustlib/
echo 'struct Foo; fn main() { let mut a = Foo; a += Foo; }' >diag.rs
probe() {
    local log=$1
    shift
    if "$rustc" --color=never diag.rs "$@" 2>"$log"; then exit 1; else test $? = 1; fi
    grep -Fq 'error[E0368]' "$log"
    grep -F 'arith.rs:' "$log"
}
file=library/core/src/ops/arith.rs
src=$dist/lib/rustlib/src/rust
probe bare.log --sysroot "$work/bare"
grep -Fq " --> /rustc/$commit/$file:768:0" bare.log
if grep -Fq 'pub const trait AddAssign' bare.log; then exit 1; fi
probe installed.log
grep -Fq " --> $src/$file:768:1" installed.log
grep -Fq '768 | pub const trait AddAssign<Rhs = Self> {' installed.log
probe remapped.log --remap-path-prefix="$src=/source"
grep -Fq " --> /source/$file:768:1" remapped.log
for kind in bogus matching; do
    if [[ $kind == bogus ]]; then echo bogus >"$file"; else cp "$src/$file" "$file"; fi
    probe retry.log --sysroot "$work/bare"
    cmp bare.log retry.log
    probe retry.log
    cmp installed.log retry.log
done

echo 'fn main() { std::thread::spawn(|| panic!("worker panic")).join().unwrap(); }' >panic.rs
"$rustc" -g panic.rs
if RUST_BACKTRACE=full ./panic 2>trace; then exit 1; else test $? = 101; fi
grep -Fq "at $work/panic.rs:1:" trace
grep -Fq "at $src/library/std/src/thread/lifecycle.rs:" trace
grep -Fq "at /rustc/$commit/library/std/src/sys/backtrace.rs:" trace

echo 'fn main() { let _ = vec![1] + vec![2]; }' >vec.rs
if "$rustc" --color=never vec.rs 2>vec.log; then exit 1; else test $? = 1; fi
grep -Fq " --> $src/library/alloc/src/vec/mod.rs:442:1" vec.log
grep -Fq '442 | / pub struct Vec<' vec.log
grep -Fq '445 | | > {' vec.log
