#!/bin/bash
# Usage: scripts/test-shared-host.sh TOOLCHAIN
# `check` after `build` must reuse libraries that build scripts or proc macros share with the
# program, with stock's diagnostics and exit codes, and leave the next `build` fresh.
set -uo pipefail
TC=${1:?toolchain}
STOCK=${STOCK:-1.100.0}
export CARGO_NET_OFFLINE=${CARGO_NET_OFFLINE:-true} CARGO_TERM_COLOR=never SCINT_SHARED_CACHE=0 SCINT_TARGET_SEED=0
unset RUSTFLAGS CARGO_TARGET_DIR RUST_BACKTRACE RUST_LIB_BACKTRACE
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
failed=0
fail() { echo "FAIL: $1"; failed=1; }

project() { # name, variant
    rm -rf "$T/$1" && mkdir -p "$T/$1/src" "$T/$1/shared/src" && cd "$T/$1" || exit 2
    printf '[package]\nname="app"\nversion="0.0.0"\nedition="2021"\n[workspace]\nmembers=["shared"]\n' > Cargo.toml
    printf '[dependencies]\nshared={path="shared"}\nitoa="1"\n' >> Cargo.toml
    printf '[package]\nname="shared"\nversion="0.0.0"\nedition="2021"\n[dependencies]\n' > shared/Cargo.toml
    echo 'pub fn word() -> &'"'"'static str { "one" }' > shared/src/lib.rs
    echo 'fn main() { println!("{}{}", shared::word(), itoa::Buffer::new().format(1)); }' > src/main.rs
    case $2 in
    no-script) ;;
    macro)
        printf 'serde={version="=1.0.228",features=["derive"]}\nunicode-ident="1"\n' >> Cargo.toml
        echo '#[derive(serde::Serialize)] struct S; fn main() { let _ = (S, shared::word(), unicode_ident::is_xid_start('"'"'a'"'"'), itoa::Buffer::new().format(1)); }' > src/main.rs
        # Releases on the audited macro list; a newer one is not reused at all.
        for pin in proc-macro2:1.0.107 quote:1.0.47 syn:2.0.119 unicode-ident:1.0.24; do
            cargo "+$STOCK" update -q -p "${pin%:*}" --precise "${pin#*:}" || exit 2
        done
        ;;
    *)
        printf '[build-dependencies]\nshared={path="shared"}\nitoa="1"\n' >> Cargo.toml
        cat > build.rs <<'EOF'
fn main() {
    println!("cargo:rerun-if-env-changed=SEEN");
    let seen = format!(
        "{} {} {} {}",
        std::env::var("DEBUG").unwrap(),
        std::env::var("OPT_LEVEL").unwrap(),
        std::env::var("SEEN").unwrap_or_default(),
        shared::word()
    );
    println!("cargo:warning=env {seen}");
    println!("cargo:rustc-env=BUILT={seen}");
    let _ = itoa::Buffer::new().format(1);
}
EOF
        echo 'fn main() { let unused = 1; println!("{}{}{}", env!("BUILT"), shared::word(), itoa::Buffer::new().format(1)); }' > src/main.rs
        ;;
    esac
    # The shared library's own build script is given DEBUG and OPT_LEVEL too.
    if [ "$2" = shared-script ]; then
        cat > shared/build.rs <<'EOF2'
fn main() {
    let seen = format!("{} {}", std::env::var("DEBUG").unwrap(), std::env::var("OPT_LEVEL").unwrap());
    println!("cargo:warning=shared {seen}");
    println!("cargo:rustc-env=SHARED={seen}");
}
EOF2
        echo 'pub fn word() -> &'"'"'static str { env!("SHARED") }' > shared/src/lib.rs
    fi
    case $2 in
    no-debug) printf '[profile.dev]\ndebug=false\n' >> Cargo.toml ;;
    override-opt) printf '[profile.dev.build-override]\nopt-level=2\n' >> Cargo.toml ;;
    override-debug) printf '[profile.dev.build-override]\ndebug=true\n' >> Cargo.toml ;;
    dev-opt) printf '[profile.dev]\nopt-level=1\n' >> Cargo.toml ;;
    esac
}

# Diagnostics and exit code of one command, comparable across toolchains.
run() { # toolchain, label, command...
    local tc=$1 label=$2
    shift 2
    cargo "+$tc" "$@" --message-format=json > "$T/$label.json" 2> "$T/$label.err"
    echo "exit=$?" > "$T/$label.out"
    python3 -I - "$T/$label.json" >> "$T/$label.out" <<'EOF'
import json, sys
seen = set()
for line in open(sys.argv[1]):
    m = json.loads(line)
    if m["reason"] == "compiler-message":
        seen.add("diag " + m["message"]["rendered"].strip())
    if m["reason"] == "build-script-executed":
        seen.add("env " + " ".join(f"{k}={v}" for k, v in m["env"]))
print("\n".join(sorted(seen)))
EOF
    grep '^warning: .*@' "$T/$label.err" | sort >> "$T/$label.out"
}

same() { # step
    diff "$T/stock-$1.out" "$T/new-$1.out" > "$T/diff" || { fail "$case: $1 differs from stock"; head -20 "$T/diff"; }
}

compiled() { grep -c 'Running `' "$T/verbose" || true; }

sequence() { # toolchain, arm
    project "$2" "$case"
    run "$1" "$2-check0" check
    run "$1" "$2-build1" build
    run "$1" "$2-check1" check
    run "$1" "$2-build2" build
    cargo "+$1" build -v > "$T/$2-fresh" 2>&1
    run "$1" "$2-check2" check
    case $case in
    no-script | macro) ;;
    *) SEEN=changed run "$1" "$2-env" check ;;
    esac
    printf 'pub fn word() -> &'"'"'static str { 1 }\n' > shared/src/lib.rs
    run "$1" "$2-broken" check
    printf 'pub fn word() -> &'"'"'static str { "two" }\n' > shared/src/lib.rs
    run "$1" "$2-repair" check
    run "$1" "$2-build3" build
    ./target/debug/app > "$T/$2-program" 2>&1 || true
    cargo "+$1" build -v > "$T/$2-fresh3" 2>&1
}

for case in no-script build-script shared-script macro no-debug override-debug override-opt dev-opt; do
    sequence "$STOCK" stock
    sequence "$TC" new
    grep -qx exit=0 "$T/new-build1.out" || { fail "$case: build failed"; tail -5 "$T/new-build1.err"; }
    for step in check0 build1 check1 build2 check2 broken repair build3; do same "$step"; done
    [ -f "$T/stock-env.out" ] && { same env; rm "$T/stock-env.out" "$T/new-env.out"; }
    cmp -s "$T/stock-program" "$T/new-program" || fail "$case: program output differs"
    for f in new-fresh new-fresh3; do
        grep -q 'Running `\|Compiling\|Dirty' "$T/$f" && fail "$case: build after check is not fresh"
    done
    # A fresh directory, so that no earlier `check` left anything to reuse.
    project new "$case"
    cargo "+$TC" build -q > "$T/verbose" 2>&1 || { fail "$case: build failed"; tail -5 "$T/verbose"; }
    cargo "+$TC" check -v > "$T/verbose" 2>&1 || { fail "$case: check failed"; tail -5 "$T/verbose"; }
    grep -q Finished "$T/verbose" || fail "$case: check did not finish"
    n=$(compiled)
    cargo "+$TC" build -v 2>&1 | grep -q 'Running `\|Compiling\|Dirty' && fail "$case: build after first check is not fresh"
    echo "$case: check after build ran $n processes"
    case $case in
    no-script | build-script | shared-script | no-debug | override-debug | override-opt | dev-opt)
        [ "$n" = 0 ] || fail "$case: not reused" ;;
    macro)
        # Without macro receipts the root, which uses an uncertified macro, is checked as before.
        { [ "$n" = 0 ] || { [ "$n" = 1 ] && grep -q 'Running `.*--crate-name app ' "$T/verbose"; }; } ||
            fail "$case: dependencies not reused" ;;
    esac
done

# A backtrace can show the debug info of the shared copy, so the host copy stays separate.
for name in RUST_BACKTRACE RUST_LIB_BACKTRACE; do
    case=build-script
    project new "$case"
    cargo "+$TC" build -q > /dev/null 2>&1
    env "$name=1" cargo "+$TC" check -v > "$T/verbose" 2>&1 || fail "$name: check failed"
    [ "$(compiled)" != 0 ] || fail "$name: shared copy was reused"
done

[ "$failed" = 0 ] && echo "PASS"
exit "$failed"
