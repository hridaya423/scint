#!/usr/bin/env bash
set -euo pipefail
mkdir "${1:?new scratch directory}"
cd "$1"
tc=${2:?toolchain}
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS RUSTC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER CARGO_TARGET_DIR
mkdir src 'custom path'
printf '[workspace]\n[package]\nname="route"\nversion="0.1.0"\nedition="2021"\n' >Cargo.toml
printf '[profile.dev]\ndebug="line-tables-only"\n[profile.dev.package."*"]\ndebug=false\n' >>Cargo.toml
echo 'fn main() { println!("linked"); }' >src/main.rs
cat >'custom path/driver' <<'SH'
#!/bin/sh
echo invoked >> "$TRACE"
exec cc "$@"
SH
chmod +x 'custom path/driver'
export TRACE="$PWD/custom.log"
bin=lib/rustlib/x86_64-unknown-linux-gnu/bin
root=$(rustc "+$tc" --print sysroot)
cmp "$root/$bin/rust-lld" "$(rustc +1.100.0 --print sysroot)/$bin/rust-lld"
route() {
    local name=$1 expected=$2 artifact=$3
    shift 3
    strace -f -s 4096 -e execve -o "$name.trace" "$@"
    test "$("$artifact")" = linked
    grep -F "execve(\"$expected\"" "$name.trace" | grep -q ' = 0$'
    if [[ $expected != */rust-lld ]]; then
        ! grep -Fq '/bin/rust-lld"' "$name.trace" || return 1
    fi
    echo "$name $expected"
}
lld="$root/$bin/rust-lld"
for driver in default cc gcc /usr/bin/cc /usr/bin/gcc; do
    opts=()
    if [[ $driver != default ]]; then opts+=("-Clinker=$driver"); fi
    expected=$lld
    if [[ $driver == *gcc ]]; then expected=/usr/bin/ld; fi
    route "${driver//\//_}" "$expected" ./app rustc "+$tc" src/main.rs -o app "${opts[@]}"
done
route disabled /usr/bin/ld ./app rustc "+$tc" src/main.rs -o app -Clinker-features=-lld
route bfd /usr/bin/ld.bfd ./app rustc "+$tc" src/main.rs -o app -Clink-arg=-fuse-ld=bfd
route lto "$lld" ./app rustc "+$tc" src/main.rs -o app -O -Clto=fat
for mode in custom flags gcc missing; do
    export CARGO_TARGET_DIR="$PWD/$mode-target"
    case $mode in
        custom) export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="$PWD/custom path/driver"; expected=$lld ;;
        flags) unset CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER; export RUSTFLAGS='-C link-arg=-Wl,--defsym=route_marker=42'; expected=$lld ;;
        gcc) unset RUSTFLAGS; export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/usr/bin/gcc; expected=/usr/bin/ld ;;
        missing) export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="$PWD/no-driver"
            if cargo "+$tc" build --offline 2>missing.log; then exit 1; fi
            grep -q 'no-driver.*not found' missing.log
            continue ;;
    esac
    route "cargo-$mode" "$expected" "$CARGO_TARGET_DIR/debug/route" cargo "+$tc" build --offline
done
grep -qx invoked "$TRACE"
nm flags-target/debug/route > symbols.txt
grep -Eq '^0*2a A route_marker$' symbols.txt
