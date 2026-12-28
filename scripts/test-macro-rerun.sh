#!/usr/bin/env bash
# A proc macro or a build script can read inputs that no dep-info names, so a
# crate that can reach one must rebuild on a touched file as stock does. Only a
# crate with neither may trust unchanged bytes. usage: test-macro-rerun.sh TOOLCHAIN
set -euo pipefail
tc=${1:?pass a rustup toolchain name}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export SCINT_TARGET_SEED=0 CARGO_NET_OFFLINE=true CARGO_TERM_COLOR=never
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_TARGET_DIR
failures=0

fixture() {
    mkdir -p "$1"/{app,mid,plugin,plain,scripted}/src
    printf '[workspace]\nmembers=["app","mid","plugin","plain","scripted"]\nresolver="3"\n' >"$1/Cargo.toml"
    # Scint shares units between checkouts only below full debuginfo.
    printf '[profile.dev]\ndebug="line-tables-only"\n' >>"$1/Cargo.toml"
    local name
    for name in app mid plugin plain scripted; do
        printf '[package]\nname="%s"\nversion="0.1.0"\nedition="2024"\n' "$name" >"$1/$name/Cargo.toml"
    done
    printf '[dependencies]\nmid={path="../mid"}\nplain={path="../plain"}\nscripted={path="../scripted"}\n' >>"$1/app/Cargo.toml"
    printf '[dependencies]\nplugin={path="../plugin"}\n' >>"$1/mid/Cargo.toml"
    printf '[lib]\nproc-macro=true\n' >>"$1/plugin/Cargo.toml"
    cat >"$1/plugin/src/lib.rs" <<'RS'
use proc_macro::TokenStream;
#[proc_macro]
pub fn value(_: TokenStream) -> TokenStream {
    let env = std::env::var("HIDDEN").unwrap_or_default();
    let file = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../input")).unwrap_or_default();
    format!("{:?}", env + &file).parse().unwrap()
}
RS
    echo "pub fn mid() -> &'static str { plugin::value!() }" >"$1/mid/src/lib.rs"
    echo 'pub fn plain() -> u32 { 1 }' >"$1/plain/src/lib.rs"
    echo 'fn main() { println!("cargo::rustc-env=SEEN={}", std::env::var("HIDDEN").unwrap_or_default()); }' >"$1/scripted/build.rs"
    echo "pub fn seen() -> &'static str { env!(\"SEEN\") }" >"$1/scripted/src/lib.rs"
    echo 'fn main() { println!("{} {} {}", mid::mid(), plain::plain(), scripted::seen()); }' >"$1/app/src/main.rs"
}

# The crates Cargo compiled, then what the program prints.
step() {
    local toolchain=$1 dir=$2 value=$3
    (cd "$dir" && HIDDEN=$value cargo "+$toolchain" build 2>"$tmp/err") || { cat "$tmp/err"; return 1; }
    awk '$1 == "Compiling" { print $2 }' "$tmp/err" | sort | tr '\n' ' '
    printf '| '
    "${CARGO_TARGET_DIR:-$dir/target}/debug/app"
}

check() {
    local label=$1 expected=$2 actual=$3
    if [[ $expected == "$actual" ]]; then
        echo "ok   $label: $actual"
    else
        echo "FAIL $label: stock [$expected] scint [$actual]"
        failures=$((failures + 1))
    fi
}

for cache in 1 0; do
    export SCINT_SHARED_CACHE=$cache
    for touched in plain/src/lib.rs plugin/src/lib.rs mid/src/lib.rs scripted/src/lib.rs; do
        for toolchain in 1.100.0 "$tc"; do
            dir=$tmp/touch-$cache/$toolchain
            rm -rf "$dir" && fixture "$dir"
            step "$toolchain" "$dir" one >/dev/null
            sleep 1
            touch "$dir/$touched"
            step "$toolchain" "$dir" two >"$tmp/$toolchain.out"
        done
        expected=$(<"$tmp/1.100.0.out")
        check "cache=$cache touch $touched" "$expected" "$(<"$tmp/$tc.out")"
    done
done

# A second checkout that reuses the first one's target directory, shared or copied.
export SCINT_SHARED_CACHE=1
for hidden in env file; do
    for how in shared copied; do
        for toolchain in 1.100.0 "$tc"; do
            root=$tmp/$how-$hidden/$toolchain
            rm -rf "$root" && fixture "$root/one"
            first='' second=''
            if [[ $hidden == env ]]; then first=first second=second; else printf first >"$root/one/input"; fi
            [[ $how == shared ]] && export CARGO_TARGET_DIR=$root/target
            step "$toolchain" "$root/one" "$first" >/dev/null
            sleep 1
            fixture "$root/two"
            [[ $hidden == file ]] && printf second >"$root/two/input"
            [[ $how == copied ]] && cp -a "$root/one/target" "$root/two/target"
            step "$toolchain" "$root/two" "$second" >"$tmp/$toolchain.out"
            unset CARGO_TARGET_DIR
        done
        check "$how target, hidden $hidden" "$(sed 's/.*| //' "$tmp/1.100.0.out")" "$(sed 's/.*| //' "$tmp/$tc.out")"
    done
done

echo "$failures failures"
exit $((failures > 0))
