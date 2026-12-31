#!/usr/bin/env bash
# A library that uses a macro starts on its dependencies' metadata, as with stock Cargo, and still rebuilds after a dependency was really rebuilt.
# usage: test-metadata-start.sh TOOLCHAIN   (Linux; about half a minute)
set -euo pipefail
export RUSTUP_TOOLCHAIN=${1:?rustup toolchain} SCINT_SHARED_CACHE=0 SCINT_TARGET_SEED=0 CARGO_TERM_COLOR=never
# Enable the interface pipeline even on runners with fewer than 16 cores.
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-16}
root=$(mktemp -d); trap 'rm -rf "$root"' EXIT; cd "$root"
mkdir -p src m/src slow/src mid/src
for p in m slow mid; do printf '[package]\nname="%s"\nversion="0.1.0"\nedition="2024"\n' "$p" >"$p/Cargo.toml"; done
printf '[lib]\nproc-macro=true\n' >>m/Cargo.toml
printf '[dependencies]\nslow={path="../slow"}\n' >>mid/Cargo.toml
printf '[package]\nname="user"\nversion="0.1.0"\nedition="2024"\n[dependencies]\nm={path="m"}\nmid={path="mid"}\n' >Cargo.toml
cat >>Cargo.toml <<'TOML'
[profile.dev]
debug = "line-tables-only"
[profile.dev.package."*"]
debug = false
TOML
cat >m/src/lib.rs <<'RS'
#[proc_macro]
pub fn read(_: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../observed");
    std::fs::read_to_string(file).unwrap().trim().parse().unwrap()
}
RS
echo 'pub const SEEN: usize = m::read!();' >src/lib.rs
echo 'pub fn mid() -> usize { slow::f1(String::new()) }' >mid/src/lib.rs
# Code generation continues long after the metadata.
awk 'BEGIN { for (i=0; i<18500; i++) print "pub fn f" i "(s: String) -> usize { s.len() + " i " }" }' >slow/src/lib.rs
cat >slow/build.rs <<'RS'
fn main() {
    println!("cargo:rerun-if-changed=input");
    std::fs::copy("input", "../observed").unwrap();
}
RS
echo 1 >slow/input
cargo generate-lockfile --offline -q
bad=0; fail() { echo "FAIL $*"; bad=1; }
ran() { grep -oE 'Running `[^`]*--crate-name [a-z_]+' "$1.log" | sed 's/.* //' | grep -v build_script | sort | tr '\n' ' '; }
build() { cargo build --offline --locked -v "${flags[@]}" >"$1.log" 2>&1; }
for mode in ${MODES:-dev release}; do
    flags=(); [ $mode = dev ] || flags=(--release)
    export CARGO_TARGET_DIR=$root/target-$mode; dir=$CARGO_TARGET_DIR
    echo 1 >slow/input
    cargo build --offline --locked --timings "${flags[@]}" >cold.log 2>&1
    python3 - "$dir/cargo-timings/cargo-timing.html" <<'PY' || fail "$mode: user waited for slow"
import json, re, sys
units = json.loads(re.search(r'const UNIT_DATA = (\[.*?\]);\n', open(sys.argv[1]).read(), re.S).group(1))
at = {u['name']: u for u in units if u['mode'] == 'todo' and not u['target'].strip()}
end = at['slow']['start'] + at['slow']['duration']
print(f"user starts at {at['user']['start']}, slow ends at {end:.2f}")
sys.exit(not at['user']['start'] < end)
PY
    for i in 1 2 3; do build again; [ -z "$(ran again)" ] || fail "$mode: repeat $i rebuilt $(ran again)"; done

    # Same metadata, new build of the dependency: the macro reads what its script wrote.
    echo 2 >slow/input; build script; echo "$mode after script: $(ran script)"
    grep -q ' user ' <<<" $(ran script)" || fail "$mode: user not rebuilt after the script"
    build again; [ -z "$(ran again)" ] || fail "$mode: repeat after script rebuilt $(ran again)"

    # The same, but the dependency alone is rebuilt by an earlier command.
    echo 3 >slow/input; cargo build --offline --locked -v -p slow "${flags[@]}" >alone.log 2>&1
    build later; echo "$mode after slow alone: $(ran later)"
    grep -q ' user ' <<<" $(ran later)" || fail "$mode: user not rebuilt after slow alone"
    build again; [ -z "$(ran again)" ] || fail "$mode: repeat after slow alone rebuilt $(ran again)"

    # Killed after the user finished and while the dependency still generates code.
    rm -rf "$dir"; echo 1 >slow/input; sub=debug; [ $mode = dev ] || sub=release
    setsid cargo build --offline --locked -v "${flags[@]}" >killed.log 2>&1 & pid=$!
    hit=no
    for _ in $(seq 3000); do
        if compgen -G "$dir/$sub/libuser.rlib" >/dev/null || find "$dir" -name 'libuser*.rlib' 2>/dev/null | grep -q .; then hit=yes; break; fi
        kill -0 $pid 2>/dev/null || break
    done
    kill -9 -- -$pid 2>/dev/null || true; wait $pid 2>/dev/null || true
    if find "$dir" -name 'libslow*.rlib' | grep -q .; then hit=late; fi
    echo 4 >slow/input
    build recover; echo "$mode killed ($hit), then: $(ran recover)"
    [ $hit = yes ] || fail "$mode: kill came too late to test anything ($hit)"
    grep -q ' slow ' <<<" $(ran recover)" || fail "$mode: slow not redone"
    grep -q ' user ' <<<" $(ran recover)" || fail "$mode: user kept what it read before the kill"
    build again; [ -z "$(ran again)" ] || fail "$mode: repeat after kill rebuilt $(ran again)"
done
[ $bad = 0 ] && echo "metadata start: ok"
exit $bad
