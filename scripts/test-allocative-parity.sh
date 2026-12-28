#!/usr/bin/env bash
set -euo pipefail

registry="${CARGO_HOME:-$HOME/.cargo}/registry/src"
if [[ -z ${ALLOCATIVE_BUILD_RS:-} ]] && ! compgen -G "$registry/index.crates.io-*/allocative-0.3.6/build.rs" >/dev/null; then
    fetch=$(mktemp -d)
    mkdir "$fetch/src" && : >"$fetch/src/lib.rs"
    printf '[package]\nname="fetch"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nallocative="=0.3.6"\n' >"$fetch/Cargo.toml"
    CARGO_NET_OFFLINE=false cargo +1.100.0 fetch -q --manifest-path "$fetch/Cargo.toml" || echo "crate missing: allocative 0.3.6 could not be fetched" >&2
    rm -rf "$fetch"
fi
scripts=("$registry"/index.crates.io-*/allocative-0.3.6/build.rs)
build=${ALLOCATIVE_BUILD_RS:-${scripts[0]}}
[[ -f $build ]] || { echo "crate missing: allocative 0.3.6 ($build)" >&2; exit 1; }
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
for toolchain in "${1:-1.100.0}" "${2:-scint}"; do
    compiler=$(rustup which --toolchain "$toolchain" rustc)
    "$compiler" --version
    "$compiler" "$build" -o "$dir/build-script"
    cfg=$(RUSTC="$compiler" "$dir/build-script")
    echo "build.rs: ${cfg:-<empty>}"
    flags=()
    case "$cfg" in
        cargo:rustc-cfg=rust_nightly) flags=(--cfg rust_nightly) ;;
        '') ;;
        *) exit 1 ;;
    esac
    "$compiler" "${flags[@]}" --crate-type lib --emit metadata -o "$dir/probe.rmeta" - <<'RS'
#![cfg_attr(rust_nightly, feature(never_type))]
pub trait Allocative {}
impl Allocative for std::convert::Infallible {}
#[cfg(rust_nightly)]
impl Allocative for ! {}
RS
done
