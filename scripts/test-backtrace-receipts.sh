#!/usr/bin/env bash
# test-backtrace-receipts.sh STOCK OURS: a check after a build, with RUST_BACKTRACE or RUST_LIB_BACKTRACE
# changed in between and macros that see it, must end as with stock Cargo.
set -uo pipefail; stock=${1:?} ours=${2:?}; export CARGO_TERM_COLOR=never; unset CARGO_TARGET_DIR; W=$(mktemp -d); trap 'rm -rf "$W"' EXIT
mk() { mkdir -p $1/src $1/pm/src; cd $1; printf '[package]\nname="app"\nversion="0.0.0"\nedition="2021"\n[workspace]\nmembers=["pm"]\n[dependencies]\npm={path="pm"}\n' >Cargo.toml; printf '[package]\nname="pm"\nversion="0.0.0"\nedition="2021"\n[lib]\nproc-macro=true\n' >pm/Cargo.toml
 printf 'use proc_macro::TokenStream;\n#[proc_macro] pub fn answer(_: TokenStream) -> TokenStream { let on: bool = { %s }; if on { "compile_error!(\\"seen on\\")".parse().unwrap() } else { "1".parse().unwrap() } }\n' "$2" >pm/src/lib.rs; echo 'fn main() { let spare = 2; println!("{}", pm::answer!()); }' >src/main.rs; }
row() { n=$1; body=$2; v=$3; for tc in "$stock" "$ours"; do d=$W/$n-$v/$tc; mk $d "$body"
  for turn in "-:-" "-:1" "-:0" "0:1" "-:full" "0:0"; do rm -rf target; b=${turn%:*}; c=${turn#*:}; e() { [ "$1" = - ] && env -u $v "${@:2}" || env $v=$1 "${@:2}"; }
   e $b cargo +$tc build -q >/dev/null 2>&1; br=$?; e $c cargo +$tc check >c.log 2>&1; r=$?; r2=$(e $c cargo +$tc check 2>&1 | grep -c 'Checking'); echo "$n $v build=$b check=$c: build $br, check $r, $(grep -c 'seen on' c.log) errors, $(grep -c 'unused variable' c.log) warnings, again checks $r2"; done > $W/$n-$v.$([ "$tc" = "$stock" ] && echo stock || echo ours); done; }
A='std::env::var("RUST_BACKTRACE").is_ok_and(|v| v != "0")'; B='std::backtrace::Backtrace::capture().status() == std::backtrace::BacktraceStatus::Captured'; C='std::env::var("RUST_LIB_BACKTRACE").is_ok_and(|v| v != "0")'; D='std::panic::catch_unwind(|| panic!("x")).is_ok()'
for v in RUST_BACKTRACE RUST_LIB_BACKTRACE; do (row env "$A" $v) & (row capture "$B" $v) & (row libenv "$C" $v) & (row panic "$D" $v) & done; wait
bad=0; for f in "$W"/*.stock; do diff "$f" "${f%.stock}.ours" || bad=1; done
echo "$(cat "$W"/*.stock | wc -l) rows, $([ $bad = 0 ] && echo same as stock || echo DIFFERENT)"; exit $bad
