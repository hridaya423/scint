#!/bin/bash
# Usage: scripts/test-macro-receipts.sh TOOLCHAIN
# `check` after `build` must reuse units whose unreviewed macros the compiler proved pure,
# with stock's diagnostics, and check everything else again. Linux x86-64 GNU only.
set -uo pipefail
TC=${1:?toolchain}
STOCK=${STOCK:-1.100.0}
export CARGO_NET_OFFLINE=true CARGO_TERM_COLOR=never SCINT_SHARED_CACHE=0 SCINT_TARGET_SEED=0
unset RUSTFLAGS CARGO_TARGET_DIR RUST_BACKTRACE RUST_LIB_BACKTRACE CARGO_INCREMENTAL CARGO_BUILD_INCREMENTAL SEEN
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
failed=0
fail() { echo "FAIL: $1"; failed=1; }

project() { # name, macro body
    rm -rf "$T/$1" && mkdir -p "$T/$1"/{src,helper/src,pm/src} && cd "$T/$1" || exit 2
    printf '[package]\nname="app"\nversion="0.0.0"\nedition="2021"\n[workspace]\nmembers=["helper","pm"]\n[dependencies]\nhelper={path="helper"}\npm={path="pm"}\n' > Cargo.toml
    printf '[package]\nname="helper"\nversion="0.0.0"\nedition="2021"\n[dependencies]\npm={path="../pm"}\n' > helper/Cargo.toml
    printf '[package]\nname="pm"\nversion="0.0.0"\nedition="2021"\n[lib]\nproc-macro=true\n' > pm/Cargo.toml
    cat > pm/src/lib.rs <<EOF2
use proc_macro::TokenStream;
#[proc_macro]
pub fn answer(_: TokenStream) -> TokenStream {
    $2
}
EOF2
    echo 'pub fn word() -> u32 { let unused = 1; pm::answer!() }' > helper/src/lib.rs
    echo 'fn main() { let spare = 2; println!("{}", helper::word() + pm::answer!()); }' > src/main.rs
    echo good > data.txt
}
PURE='"1".parse().unwrap()'
FILE='let data = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../data.txt")).unwrap();
    if data.trim() == "bad" { "compile_error!(\"bad data\")".parse().unwrap() } else { "1".parse().unwrap() }'
ENV='if std::env::var("SEEN").is_ok_and(|v| v == "bad") { "compile_error!(\"bad env\")".parse().unwrap() } else { "1".parse().unwrap() }'

run() { # toolchain, label, command...
    local tc=$1 label=$2
    shift 2
    cargo "+$tc" "$@" --message-format=json > "$T/$label.json" 2> "$T/$label.err"
    echo "exit=$?" > "$T/$label.out"
    python3 -I - "$T/$label.json" >> "$T/$label.out" <<'EOF2'
import json, sys
seen = set()
for line in open(sys.argv[1]):
    m = json.loads(line)
    if m["reason"] == "compiler-message":
        seen.add("diag " + m["message"]["rendered"].strip())
print("\n".join(sorted(seen)))
EOF2
}
same() { diff "$T/stock-$1.out" "$T/new-$1.out" > "$T/diff" || { fail "$case: $1 differs from stock"; head -20 "$T/diff"; }; }
# Crates of this project which `check` compiled.
checked() { grep -o 'Running `.*--crate-name [a-z_]*' "$T/verbose" | awk '{print $NF}' | sort | tr '\n' ' '; }

reuse() { # label, expected crates, build arguments, check arguments
    # A path which never had an ordinary check, whose plan hint would outlive `target`.
    project "reuse-$1" "$body"
    cargo "+$TC" build -q $3 > "$T/verbose" 2>&1 || { fail "$1: build failed"; tail -5 "$T/verbose"; }
    cargo "+$TC" check -v $3 > "$T/verbose" 2>&1 || { fail "$1: check failed"; tail -5 "$T/verbose"; }
    local got
    got=$(checked)
    [ "$got" = "$2" ] || fail "$1: checked '$got', expected '$2'"
    cargo "+$TC" build -v $3 2>&1 | grep -q 'Running `\|Compiling\|Dirty' && fail "$1: build after check is not fresh"
    echo "$1: checked '$got'"
}

case=pure body=$PURE
for tc in "$STOCK" "$TC"; do
    arm=new
    [ "$tc" = "$STOCK" ] && arm=stock
    project $arm "$body"
    run $tc $arm-build1 build
    run $tc $arm-check1 check
    echo 'pub fn word() -> u32 { let other = 1; pm::answer!() }' > helper/src/lib.rs
    run $tc $arm-edit check
    echo 'pub fn word() -> u32 { "no" }' > helper/src/lib.rs
    run $tc $arm-broken check
    run $tc $arm-build2 build
    echo 'pub fn word() -> u32 { pm::answer!() }' > helper/src/lib.rs
    run $tc $arm-repair check
done
for step in build1 check1 edit broken build2 repair; do same $step; done
reuse pure "" "" ""

# Allocator housekeeping must not look like a clock read by the macro.
body='let pages: Vec<_> = (0..1024).map(|_| vec![42u8; 4096]).collect();
      std::hint::black_box(pages);
      "1".parse().unwrap()'
reuse allocations "" ""
body='std::hint::black_box(std::time::SystemTime::now()); "1".parse().unwrap()'
reuse clock "app helper " ""
body=$PURE

# Refused settings. Every unit that loaded a macro is checked again.
reuse release "app helper " --release
CARGO_INCREMENTAL=0 reuse CARGO_INCREMENTAL=0 "app helper " ""
CARGO_BUILD_INCREMENTAL=false reuse build.incremental=false "app helper " ""
# A macro which looks at these has that in its receipt; test-backtrace-receipts.sh compares all cases with stock.
for name in RUST_BACKTRACE RUST_LIB_BACKTRACE; do
    export $name=1
    reuse $name "" ""
    unset $name
done

# A macro that reads anything else must run again, and see the change.
for kind in file env; do
    case=$kind
    [ $kind = file ] && body=$FILE || body=$ENV
    for tc in "$STOCK" "$TC"; do
        arm=new
        [ "$tc" = "$STOCK" ] && arm=stock
        project $arm "$body"
        run $tc $arm-build1 build
        run $tc $arm-check1 check
        if [ $kind = file ]; then echo bad > data.txt; run $tc $arm-changed check; else SEEN=bad run $tc $arm-changed check; fi
    done
    for step in build1 check1; do same $step; done
    # An ordinary stock check can miss an undeclared macro input on a repeat.
    # Compare the reused result to stock with a fresh target directory.
    if [ $kind = file ]; then
        CARGO_TARGET_DIR="$T/fresh-$kind" run "$STOCK" stock-fresh check
    else
        CARGO_TARGET_DIR="$T/fresh-$kind" SEEN=bad run "$STOCK" stock-fresh check
    fi
    grep -q '^exit=101$' "$T/stock-fresh.out" || fail "$kind: expected a compiler error"
    diff "$T/stock-fresh.out" "$T/new-changed.out" || fail "$kind: stale macro output"
    reuse "$kind" "" "" ""
    # Changed between `build` and the first `check`, which stock compiles from scratch.
    for tc in "$STOCK" "$TC"; do
        arm=new
        [ "$tc" = "$STOCK" ] && arm=stock
        project "late-$kind-$arm" "$body"
        cargo "+$tc" build -q > "$T/verbose" 2>&1 || fail "$kind: build failed"
        if [ $kind = file ]; then echo bad > data.txt; run $tc $arm-late check; else SEEN=bad run $tc $arm-late check; fi
        grep -q "bad $([ $kind = file ] && echo data || echo env)" "$T/$arm-late.out" || fail "$kind: $arm result is stale"
    done
done

# A receipt which names variables holds only while each has the same value.
named() { # label, expected crates, SEEN at build, SEEN at check ("-" for unset)
    local tc arm
    for tc in "$STOCK" "$TC"; do
        arm=new
        [ "$tc" = "$STOCK" ] && arm=stock
        project "named-$1-$arm" "$body"
        [ -n "${setup:-}" ] && eval "$setup"
        if [ "$3" = - ]; then cargo "+$tc" build -q; else SEEN=$3 cargo "+$tc" build -q; fi > "$T/verbose" 2>&1 || fail "$1: build failed"
        [ -n "${change:-}" ] && eval "$change"
        if [ "$4" = - ]; then run $tc $arm-named check -v; else SEEN=$4 run $tc $arm-named check -v; fi
    done
    diff "$T/stock-named.out" "$T/new-named.out" > "$T/diff" || { fail "$1: differs from stock"; head -20 "$T/diff"; }
    cp "$T/new-named.err" "$T/verbose"
    local got
    got=$(checked)
    [ "$got" = "$2" ] || fail "$1: checked '$got', expected '$2'"
    echo "$1: checked '$got'"
}
case=named
body='let seen = std::env::var("SEEN").unwrap_or_default();
    if seen == "bad" { "compile_error!(\"bad env\")".parse().unwrap() } else { "1".parse().unwrap() }'
named same-value "" ok ok
named same-unset "" - -
named changed "app helper " ok other
named changed-to-bad "helper " ok bad  # `app` is never reached
named set-then-unset "app helper " ok -
named unset-then-set "app helper " - ok
named empty-is-not-unset "app helper " "" -
body='let _ = std::env::var("CARGO_MANIFEST_DIR"); let _ = std::env::var("CARGO_PKG_NAME"); "1".parse().unwrap()'
named cargo-variables "" - -
# A name and a file in one receipt.
body='let _ = std::env::var("SEEN"); let _ = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../data.txt")); "1".parse().unwrap()'
named variable-and-file "" ok ok
change='echo bad > data.txt'
named variable-and-file-changed "app helper " ok ok
change=
# Listing every variable leaves no names to compare.
body='let _ = std::env::vars().count(); "1".parse().unwrap()'
named context "app helper " - -
body='let _ = std::env::var("PINNED"); "1".parse().unwrap()'
# A variable from the shell, which Cargo never sets, in one command and not the other.
body='let _ = std::env::var("STRUM_DEBUG"); "1".parse().unwrap()'
setup='unset STRUM_DEBUG'
change='export STRUM_DEBUG=1'
named shell-variable-added "app helper " - -
unset STRUM_DEBUG
setup='export STRUM_DEBUG=1'
change='unset STRUM_DEBUG'
named shell-variable-removed "app helper " - -
change=
body='let _ = std::env::var("PINNED"); "1".parse().unwrap()'
setup='mkdir .cargo; printf "[env]\nPINNED=\"a\"\n" > .cargo/config.toml'
change='printf "[env]\nPINNED=\"b\"\n" > .cargo/config.toml'
named config-env-changed "app helper " - -
setup='echo "fn main() { println!(\"cargo::rustc-env=PINNED=a\"); }" > helper/build.rs'
change=
# The recorded script output is usable only while the script stays fresh.
named build-script "" - -
body='if std::env::var("PINNED").is_ok_and(|v| v == "b") {
    "compile_error!(\"changed script\")".parse().unwrap()
} else { "1".parse().unwrap() }'
change='sed -i s/PINNED=a/PINNED=b/ helper/build.rs'
named changed-script "build_script_build helper " - -
grep -q "error: changed script" "$T/new-named.out" || fail "reused a stale build script"
change=
setup=

[ "$failed" = 0 ] && echo "PASS"
exit "$failed"
