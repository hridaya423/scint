#!/usr/bin/env bash
# Users mix compilers: our Cargo with stock's rustc or an earlier one of ours, through RUSTC, switching
# between them in one target folder. Every step must run the same program as stock Cargo's.
# Usage: test-compiler-mix.sh OURS OTHER...   (toolchain names; OTHER are compilers, e.g. 1.100.0)
set -uo pipefail
ours=${1:?usage: $0 OURS OTHER...}
shift
[ $# -gt 0 ] || set -- 1.100.0
export CARGO_TERM_COLOR=never
# Otherwise small results are stored only when a processor is idle, and a wrong hit is luck.
export SCINT_ACTION_CACHE=1
work=$(mktemp -d "${TMPDIR:-/tmp}/scint-mix.XXXXXX")
trap 'rm -rf "$work"' EXIT
# The library is found either by search path or only by the path in `#[link]`, which dep-info handles apart.
value() { printf 'int value(void) { return %s; }\n' "$2" >"$1/v.c" && cc -c "$1/v.c" -o "$1/v.o" && rm -f "$1/libvalue.a" && ar crs "$1/libvalue.a" "$1/v.o" && mkdir -p "$1/../libsub" && cp "$1/libvalue.a" "$1/../libsub/value.a"; }
project() {
    mkdir -p "$1/src" "$1/part/src" "$1/sub"
    printf '[package]\nname="app"\nversion="0.0.0"\nedition="2021"\n[dependencies]\npart={path="part"}\n[workspace]\n' >"$1/Cargo.toml"
    printf '[package]\nname="part"\nversion="0.0.0"\nedition="2021"\n' >"$1/part/Cargo.toml"
    echo 'pub fn word() -> &'"'"'static str { "one" }' >"$1/part/src/lib.rs"
    printf 'fn main() { let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap(); println!("cargo::rustc-link-search={dir}/sub"); println!("cargo::rustc-link-search={dir}"); }\n' >"$1/build.rs"
    printf '#[link(name = "value", kind = "static")]\nextern "C" { fn value() -> i32; }\nfn main() { println!("{} {}", part::word(), unsafe { value() }) }\n' >"$1/src/main.rs"
    value "$1/sub" 1
}
sequence() { # cargo toolchain, compiler toolchain, folder, link name
    local cargo=$1 other=$2 dir=$3 own mixed
    project "$dir"
    sed -i.bak "s#name = \"value\"#name = \"$4\"#" "$dir/src/main.rs"
    # A search path to the folder itself would show Cargo the changed library.
    [ "$4" = value ] || sed -i.bak 's#println!("cargo::rustc-link-search={dir}/sub"); ##' "$dir/build.rs"
    cd "$dir" || exit 2
    own=$(rustc "+$cargo" --print sysroot)/bin/rustc
    mixed=$(rustc "+$other" --print sysroot)/bin/rustc
    step() { local name=$1 rustc=$2 profile=$3 out; sleep 1; out=$(RUSTC=$rustc cargo "+$cargo" run -q --profile "$profile" 2>/dev/null) || out="exit $?"; echo "$profile $name: $out"; }
    for profile in dev release; do
        step first "$own" $profile
        step "other compiler" "$mixed" $profile
        echo 'pub fn word() -> &'"'"'static str { "two" }' >part/src/lib.rs
        step "edit, other compiler" "$mixed" $profile
        step "own compiler" "$own" $profile
        value sub 2
        step "native library changed" "$own" $profile
        step "other compiler" "$mixed" $profile
        cargo "+$cargo" clean -q
        step "cleaned" "$mixed" $profile
        value sub 3
        cargo "+$cargo" clean -q
        step "library changed, cleaned, own" "$own" $profile
        echo 'pub fn word() -> &'"'"'static str { "one" }' >part/src/lib.rs
        value sub 1
        step "everything back" "$mixed" $profile
    done
}
failed=0
for other in "$@"; do for name in value sub/value; do
    rm -rf "$work/$other-stock" "$work/$other-ours"
    # Stock Cargo with stock rustc on both sides is the reference for what the program must print.
    (sequence "${STOCK:-1.100.0}" "${STOCK:-1.100.0}" "$work/$other-stock" "$name") >"$work/$other.stock"
    (sequence "$ours" "$other" "$work/$other-ours" "$name") >"$work/$other.ours"
    if diff "$work/$other.stock" "$work/$other.ours" >"$work/diff" && ! grep -q exit "$work/$other.stock"; then
        echo "ok   $ours cargo with $other's rustc, library $name: $(wc -l <"$work/$other.ours" | tr -d ' ') runs as stock"
    else
        echo "FAIL $ours cargo with $other's rustc, library $name"
        cat "$work/diff"
        grep exit "$work/$other.stock" | head -3
        failed=1
    fi
done; done
exit $failed
