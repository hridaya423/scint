#!/usr/bin/env bash
# Usage: test-wsl-path.sh TOOLCHAIN. Run in WSL 2 with strace for the drive probe.
set -euo pipefail
tc=${1:?supply a rustup toolchain name}
tools=$(rustup run "$tc" rustc --print sysroot)/lib/rustlib/x86_64-unknown-linux-gnu/bin/collect-tools
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
mkdir -p "first dir" second project/src

# GCC searches the GNU name in both paths before trying the plain name.
cat >show <<'EOF'
#!/bin/sh
printf '%s\n' "$0" "$@"
exit 37
EOF
chmod +x show
for tool in nm strip; do
    invoke() {
        local rc=0
        COMPILER_PATH="$tools:$1" PATH="$2" "$tools/g$tool" "a b" "*.o" >got || rc=$?
        [[ $rc == 37 ]]
        printf '%s\n' "$3" "a b" "*.o" >expected
        diff -u expected got
    }
    cp show "first dir/$tool"
    cp show "second/g$tool"
    invoke "first dir" second "second/g$tool"
    cp show "first dir/g$tool"
    invoke "first dir" second "first dir/g$tool"
    rm "first dir/g$tool" "second/g$tool"
    invoke "first dir" second "first dir/$tool"
    cp show "g$tool"
    invoke "first dir" second: "./g$tool"
    rm "g$tool"
done

mount=$(awk '$5 ~ "^/mnt/[a-z]$" && / - 9p / {print $5; exit}' /proc/self/mountinfo)
if [[ -z $mount ]]; then
    echo "PASS GNU tool forwarding. Drive probes require a WSL 2 mount."
    exit 0
fi
command -v strace >/dev/null
cd project
export CARGO_HOME=$work/home CARGO_TARGET_DIR=$work/target
export XDG_CACHE_HOME=$work/cache CARGO_NET_OFFLINE=true
unset RUSTC RUSTFLAGS CARGO_ENCODED_RUSTFLAGS RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER SCINT_ACTION_CACHE
sentinel="$mount/scint-unused-path-$$"
export PATH="$PATH:$sentinel"
cat >Cargo.toml <<'EOF'
[package]
name = "wsl-probe"
version = "0.0.0"
edition = "2024"

[profile.dev]
debug = "line-tables-only"

[profile.dev.package."*"]
debug = false
EOF
echo 'fn main() { println!("ok"); }' >src/main.rs
probe() {
    strace -qq -f -s 512 -e trace=%file -o "$work/trace" cargo "+$tc" "$@"
    if grep -F "$sentinel/" "$work/trace" | grep -E '/(gnm|gstrip|clang|clang\+\+|xcrun|cc|ld|ld\.bfd|ld\.lld)"'; then
        echo 'Scint searched the Windows drive for an unused tool' >&2
        exit 1
    fi
}
probe build
[[ $("$CARGO_TARGET_DIR/debug/wsl-probe") == ok ]]
probe check
probe check
cat >"$work/explicit" <<'EOF'
#!/bin/sh
printf '%s\n' "$@" >"$CARGO_TARGET_DIR/explicit.args"
printf '%s\n' "$PATH" >"$CARGO_TARGET_DIR/explicit.path"
exec cc "$@"
EOF
chmod +x "$work/explicit"
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="$work/explicit" cargo "+$tc" build
grep -Fq "$sentinel" "$CARGO_TARGET_DIR/explicit.path"
if grep -E 'collect-tools|wild-ld' "$CARGO_TARGET_DIR/explicit.args"; then
    echo 'Scint changed explicit linker arguments' >&2
    exit 1
fi
echo "PASS GNU tool forwarding, WSL lookup, PATH inheritance and explicit linker"
