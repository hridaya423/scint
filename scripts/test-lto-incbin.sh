#!/usr/bin/env bash
# with LTO, a dependency's assembly reads a file, a build script prints native link arguments;
# the file changes, target is deleted: the program must be the new one, as with stock.
# Usage: test-lto-incbin.sh TOOLCHAIN     STOCK=1.100.0
set -uo pipefail
candidate=${1:?usage: $0 TOOLCHAIN}
export CARGO_TERM_COLOR=never
work=$(mktemp -d "${TMPDIR:-/tmp}/scint-incbin.XXXXXX")
trap 'rm -rf "$work"' EXIT
project() { # folder, lto, where the build script is, what it prints
    local dir=$1 lto=$2 where=$3 line=$4
    rm -rf "$dir"
    mkdir -p "$dir/src" "$dir/dep/src"
    printf '[package]\nname="app"\nversion="0.0.0"\nedition="2021"\n[dependencies]\ndep={path="dep"}\n[profile.release]\nlto=%s\n[workspace]\n' "$lto" >"$dir/Cargo.toml"
    printf '[package]\nname="dep"\nversion="0.0.0"\nedition="2021"\n' >"$dir/dep/Cargo.toml"
    printf 'fn main() { println!("cargo::rerun-if-changed=build.rs"); println!("cargo::%s"); }\n' "$line" >"$dir/$where/build.rs"
    cat >"$dir/dep/src/lib.rs" <<'EOF'
std::arch::global_asm!(
    ".pushsection .rodata.data,\"a\"",
    ".globl scint_data",
    "scint_data:",
    concat!(".incbin \"", env!("CARGO_MANIFEST_DIR"), "/data\""),
    ".popsection"
);
extern "C" {
    static scint_data: u8;
}
pub fn first() -> char {
    unsafe { std::ptr::read_volatile(&scint_data) as char }
}
EOF
    echo 'fn main() { println!("{}", dep::first()) }' >"$dir/src/main.rs"
}
failed=0
rows=0
for lto in true '"thin"' '"off"'; do
    for script in "dep rustc-link-lib=m" ". rustc-link-arg=-lm" ". rustc-link-search=/usr/lib"; do
        for stores in default 1; do
            read -r where line <<<"$script"
            outputs=()
            for toolchain in "${STOCK:-1.100.0}" "$candidate"; do
                project "$work/p" "$lto" "$where" "$line"
                (
                    cd "$work/p" || exit 2
                    export CARGO_HOME=$work/home-$rows-$toolchain
                    [ "$stores" = default ] || export SCINT_ACTION_CACHE=$stores
                    seen=
                    for value in 1 2 3; do
                        printf '%s' "$value" >dep/data
                        rm -rf target
                        seen+=$(cargo "+$toolchain" run -q --release 2>"$work/err" || { head -3 "$work/err" >&2; echo x; })
                        sleep 1
                    done
                    echo "$seen"
                ) >"$work/out"
                outputs+=("$(cat "$work/out")")
            done
            rows=$((rows + 1))
            if [ "${outputs[0]}" = 123 ] && [ "${outputs[1]}" = 123 ]; then
                verdict=ok
            else
                verdict=FAIL failed=1
            fi
            printf '%-4s lto=%-6s %-30s stores=%-7s stock %s, ours %s\n' "$verdict" "$lto" "$line" "$stores" "${outputs[0]}" "${outputs[1]}"
        done
    done
done
exit $failed
