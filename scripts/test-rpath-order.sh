#!/usr/bin/env bash
set -euo pipefail
# Linux x86_64. Usage: test-rpath-order.sh TOOLCHAIN NEW_DIRECTORY
tc=${1:?rustup toolchain}
mkdir "${2:?new scratch directory}"
cd "$2"
export SCINT_SHARED_CACHE=0 SCINT_TARGET_SEED=0 SCINT_ZYGOTE=0
unset RUSTFLAGS RUSTC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_ENCODED_RUSTFLAGS CARGO_TARGET_DIR LD_LIBRARY_PATH
mkdir src helper helper/src
cat > Cargo.toml <<'TOML'
[workspace]
[package]
name = "rpath_probe"
version = "0.1.0"
edition = "2021"
[dependencies]
helper = { path = "helper" }
[profile.dev]
rpath = true
[profile.release]
rpath = true
TOML
cat > helper/Cargo.toml <<'TOML'
[package]
name = "helper"
version = "0.1.0"
edition = "2021"
[lib]
crate-type = ["dylib"]
TOML
echo '#[inline(never)] pub fn value() -> u32 { std::hint::black_box(42) }' > helper/src/lib.rs
echo 'fn main() { println!("{} {}", helper::value(), cfg!(debug_assertions)); }' > src/main.rs
cat > runner <<'SH'
#!/bin/sh
echo "runner $1"
exec "$@"
SH
cat > linker <<'SH'
#!/bin/sh
echo "$*" >> "$LINK_LOG"
exec cc "$@"
SH
chmod +x runner linker
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="$PWD/runner"
cargo "+$tc" generate-lockfile --offline
for mode in default custom; do
    export CARGO_TARGET_DIR="$PWD/$mode" LINK_LOG="$PWD/$mode.link"
    unset CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER
    if [[ $mode == custom ]]; then
        export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="$PWD/linker"
    fi
    for profile in debug release; do
        args=()
        expected='42 true'
        if [[ $profile == release ]]; then
            args+=(--release)
            expected='42 false'
        fi
        log=$mode.$profile

        strace -f -s 8192 -e execve -o "$log.trace" cargo "+$tc" run --locked --offline -v "${args[@]}" > "$log" 2>&1
        for name in helper rpath_probe; do
            grep -E -- "--crate-name $name .* -C rpath --out-dir " "$log"
            grep -E -- "\"--crate-name\", \"$name\".*\"-C\", \"rpath\", \"--out-dir\"" "$log.trace"
        done
        grep -F 'runner ' "$log"
        grep -Fx "$expected" "$log"
        binaries=("$CARGO_TARGET_DIR/$profile/build/rpath_probe/"*/out/rpath_probe)
        [[ ${#binaries[@]} == 1 ]]
        bin=${binaries[0]}
        [[ $("$bin") == "$expected" ]]
        readelf -d "$bin" > "$log.dynamic"
        grep -E '\((RUNPATH|RPATH)\).*[$]ORIGIN' "$log.dynamic"
        grep -E '\(NEEDED\).*libhelper.*\.so' "$log.dynamic"
        if [[ $mode == custom ]]; then grep -F "$profile/" "$LINK_LOG" | grep -F rpath_probe >/dev/null; fi
        cargo "+$tc" build --locked --offline -v "${args[@]}" > "$log.warm" 2>&1
        grep -F 'Fresh rpath_probe' "$log.warm"
    done
done
