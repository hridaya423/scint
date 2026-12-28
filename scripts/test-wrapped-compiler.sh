#!/usr/bin/env bash
# Scint behind a program that stands in front of rustc: full speed when the
# compiler that really runs is Scint's, stock behaviour otherwise.
# usage: test-wrapped-compiler.sh SCINT_TOOLCHAIN [STOCK_TOOLCHAIN]  (Linux)
set -euo pipefail
export LC_ALL=C

tc=${1:?usage: $0 SCINT_TOOLCHAIN [STOCK_TOOLCHAIN]}
stock_tc=${2:-1.100.0}
ours=$(rustup run "$tc" rustc --print sysroot)
stock=$(rustup run "$stock_tc" rustc --print sysroot)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export CARGO_HOME=$work/home CARGO_NET_OFFLINE=true CARGO_TERM_COLOR=never
unset RUSTC RUSTDOC RUSTFLAGS RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_TARGET_DIR \
    CARGO_BUILD_BUILD_DIR CARGO_INCREMENTAL RUSTUP_TOOLCHAIN
base_path=/usr/bin:/bin
export LOG=$work/log

fail() {
    echo "FAIL: $*" >&2
    [[ ! -f $work/out ]] || tail -30 "$work/out" >&2
    exit 1
}

# wrapper NAME BODY: a directory holding a rustc and rustdoc script. BODY is
# shell code that may change "$@" or $root before the real tool runs.
wrapper() {
    local tool
    mkdir -p "$work/w/$1"
    for tool in rustc rustdoc; do
        cat > "$work/w/$1/$tool" <<EOF
#!/usr/bin/env bash
printf '%s %s [%s]\n' $tool "\$*" "\${CARGO_SCINT_PROXY:+request}" >> "\$LOG"
root=$ours
$2
exec "\$root/bin/$tool" "\$@"
EOF
        chmod +x "$work/w/$1/$tool"
    done
}

wrapper plain ''
wrapper to-stock "root=$stock"
wrapper script-to-stock "[[ \" \$* \" != *' --crate-name build_script_build '* ]] || root=$stock"
wrapper leaf-to-stock "[[ \" \$* \" != *' --crate-name leaf '* ]] || root=$stock"
wrapper adds '[[ " $* " != *" --crate-name "* ]] || set -- "$@" --cfg added'
wrapper drops 'kept=(); for a; do if [[ $a == embed-bitcode=no ]]; then unset "kept[-1]"; else kept+=("$a"); fi; done; set -- "${kept[@]}"'
wrapper reorders '[[ " $* " != *" --crate-name "* ]] || set -- --cap-lints=warn "$@"'
wrapper clears "exec env -i HOME=\"\$HOME\" PATH=\"\$PATH\" \"\$root/bin/\$(basename \"\$0\")\" \"\$@\""

# fixture DIR: a package with a library, a build script and a binary.
fixture() {
    mkdir -p "$1/src/bin"
    cat > "$1/Cargo.toml" <<'EOF'
[package]
name = "p"
version = "0.1.0"
edition = "2024"
[lints.rust]
unexpected_cfgs = "allow"
[profile.dev]
debug = "line-tables-only"
EOF
    printf 'fn main() {}\n' > "$1/build.rs"
    printf '/// ```\n/// assert_eq!(p::word(), p::word());\n/// ```\npub fn word() -> &%sstatic str { m::WORD }\nmod m;\n#[test]\nfn t() {}\n' "'" > "$1/src/lib.rs"
    printf 'pub const WORD: &str = "one";\n' > "$1/src/m.rs"
    printf 'fn main() { println!("{}{}{}", p::word(), option_env!("SUFFIX").unwrap_or(""), if cfg!(added) { "+added" } else { "" }); }\n' > "$1/src/main.rs"
    printf 'fn main() { let unused = 1; }\n' > "$1/src/bin/leaf.rs"
}

# cargo_of TOOLCHAIN_ROOT WRAPPER args...: run that Cargo with the wrapper on PATH.
cargo_of() {
    local root=$1 name=$2
    shift 2
    PATH=$work/w/$name:$base_path "$root/bin/cargo" "$@" > "$work/out" 2>&1
}
scint() { cargo_of "$ours" "$@"; }

full() { # DIR: the last build used Scint's additions, including its linker.
    grep -q -- '--scint=' "$work/out" || fail "$1: no --scint flags"
    grep -aq 'Linker: Wild' "$work/$1/target/debug/p" || fail "$1: the compiler did not apply them"
}
off() { # DIR
    ! grep -q -- '--scint' "$work/out" || fail "$1: --scint flags"
    ! grep -aq 'Linker: Wild' "$work/$1/target/debug/p" || fail "$1: linked by Wild"
    ! grep -q '\[request\]' "$LOG" || fail "$1: a request reached a compiler"
}
flags_hidden() {
    ! grep -q -- '--scint' "$LOG" || fail "a --scint flag reached the wrapper's arguments"
}
new() { # NAME
    fixture "$work/$1"
    cd "$work/$1"
    : > "$LOG"
}

# The case from the report: a plain pass-through script.
new plain
scint plain build -v || fail "plain build"
full plain
flags_hidden
grep -q '\[request\]' "$LOG" || fail "plain: nothing travelled by environment"
[[ $(./target/debug/p) == one ]] || fail "plain: wrong output"
scint plain build -v || fail "plain rebuild"
grep -q 'Compiling' "$work/out" && fail "plain: not fresh"
for command in "check -v" "test" "run --bin p" "build --release" "doc" "rustc --lib -- -Cdebug-assertions=no" "check --all-targets"; do
    # shellcheck disable=SC2086
    scint plain $command || fail "plain: cargo $command"
done
flags_hidden
diff <(PATH=$work/w/plain:$base_path "$ours/bin/cargo" -vV) <(PATH=$base_path "$ours/bin/cargo" -vV) || fail "cargo -vV changed"
! PATH=$work/w/plain:$base_path rustc -vV | grep -q scint- || fail "rustc -vV changed outside Cargo"

# The same compiler named directly by environment or config.
new env
RUSTC=$work/w/plain/rustc RUSTDOC=$work/w/plain/rustdoc scint plain build -v || fail "RUSTC build"
full env
new config
mkdir .cargo
printf '[build]\nrustc = "%s"\n' "$work/w/plain/rustc" > .cargo/config.toml
scint plain build -v || fail "build.rustc build"
full config

# Freshness and diagnostics track stock Cargo behind a pass-through script.
fixture "$work/fresh-stock"
fixture "$work/fresh-scint"
both() { # LABEL: run `cargo run` with both and compare what a user sees.
    local stock_status=0 scint_status=0
    cd "$work/fresh-stock"
    PATH=$work/w/to-stock:$base_path "$stock/bin/cargo" run -q --bin p > "$work/stock.out" 2> "$work/stock.err" || stock_status=$?
    cd "$work/fresh-scint"
    PATH=$work/w/plain:$base_path "$ours/bin/cargo" run -q --bin p > "$work/scint.out" 2> "$work/scint.err" || scint_status=$?
    [[ $stock_status == "$scint_status" ]] || { cat "$work/scint.err" >&2; fail "$1: exit $scint_status, stock $stock_status"; }
    diff "$work/stock.out" "$work/scint.out" || fail "$1: program output differs"
    diff <(grep -E '^(error|warning)' "$work/stock.err" | sort) <(grep -E '^(error|warning)' "$work/scint.err" | sort) ||
        fail "$1: diagnostics differ"
}
both initial
for dir in "$work"/fresh-{stock,scint}; do echo 'pub const WORD: &str = "two two";' > "$dir/src/m.rs"; done
both edit
for dir in "$work"/fresh-{stock,scint}; do
    touch -r "$dir/src/m.rs" "$work/stamp"
    echo 'pub const WORD: &str = "six six";' > "$dir/src/m.rs"
    touch -r "$work/stamp" "$dir/src/m.rs"
done
# Stock trusts the mtime; Scint may too, or may notice the new content.
cd "$work/fresh-scint"
PATH=$work/w/plain:$base_path "$ours/bin/cargo" run -q --bin p > "$work/scint.out" 2>/dev/null || fail "same mtime edit"
grep -qxE 'two two|six six' "$work/scint.out" || fail "same mtime edit: $(cat "$work/scint.out")"
for dir in "$work"/fresh-{stock,scint}; do rm "$dir/src/m.rs"; done
both deleted
for dir in "$work"/fresh-{stock,scint}; do echo 'pub const WORD: &str = 1;' > "$dir/src/m.rs"; done
both malformed
for dir in "$work"/fresh-{stock,scint}; do echo 'pub const WORD: &str = "fixed";' > "$dir/src/m.rs"; done
both repaired
export SUFFIX=-env
both changed-env
unset SUFFIX

# A wrapper that sends some crates to another compiler: the same result as stock
# Cargo with that wrapper, and no diagnostic printed twice.
for name in script-to-stock leaf-to-stock; do
    fixture "$work/$name-stock"
    cd "$work/$name-stock"
    expected=0
    cargo_of "$stock" "$name" build || expected=$?
    new "$name"
    actual=0
    scint "$name" build || actual=$?
    [[ $expected == "$actual" ]] || fail "$name: exit $actual, stock $expected"
    if [[ $actual == 0 ]]; then
        [[ $(grep -c '^warning: unused variable' "$work/out") == 1 ]] || fail "$name: the warning is not printed once"
        [[ $(./target/debug/p) == one ]] || fail "$name: wrong output"
    fi
    flags_hidden
    # The directory is remembered, so later commands start without the proxy.
    "$ours/bin/cargo" clean -q
    : > "$LOG"
    scint "$name" build -v || [[ $expected != 0 ]] || fail "$name: second build"
    ! grep -q '\[request\]' "$LOG" || fail "$name: proxied again"
done

# Wrappers that change the arguments or the environment are not pass-through.
for name in adds drops reorders clears to-stock; do
    new "$name"
    scint "$name" build -v || fail "$name"
    if [[ $name == adds || $name == drops || $name == reorders ]]; then
        # The compiler says that it got other arguments, and Cargo takes the result as stock would.
        [[ $(grep -c '^ *Compiling p ' "$work/out") == 1 ]] || fail "$name: compiled twice"
        [[ $(grep -c '^warning: unused variable' "$work/out") == 1 ]] || fail "$name: the warning is not printed once"
        scint "$name" build -v || fail "$name again"
        ! grep -q '^ *Compiling' "$work/out" || fail "$name: not fresh"
    else
        off "$name"
    fi
    flags_hidden
    expected=one
    [[ $name != adds ]] || expected=one+added
    [[ $(./target/debug/p) == "$expected" ]] || fail "$name: wrong output"
done

# Edited between two commands.
wrapper edited ''
new edited
scint edited build -v || fail "edited: first"
full edited
wrapper edited "root=$stock"
"$ours/bin/cargo" clean -q
: > "$LOG"
scint edited build -v || fail "edited: stock"
off edited
wrapper edited ''
"$ours/bin/cargo" clean -q
scint edited build -v || fail "edited: restored"
full edited

# Explicit wrappers are invoked as stock Cargo invokes them.
printf '#!/usr/bin/env bash\necho "$* [${CARGO_SCINT_PROXY:+request}]" >> "$LOG"\nexec "$@"\n' > "$work/explicit"
chmod +x "$work/explicit"
for variable in RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER; do
    new "$variable"
    export "$variable=$work/explicit"
    scint plain build -v || fail "$variable"
    unset "$variable"
    # Both acknowledge each compile, like a script on PATH.
    full "$variable"
    flags_hidden
done

# A compiler log variable must not leak, nor the request, into proc macros or scripts.
new script-env
printf 'fn main() { for (k, _) in std::env::vars() { assert!(!k.starts_with("CARGO_SCINT"), "{k}"); }\n assert!(!std::env::var("CARGO_ENCODED_RUSTFLAGS").unwrap().contains("--scint")); }\n' > build.rs
scint plain build -v || fail "build script saw private state"

echo "PASS: wrapped compiler ($tc)"
