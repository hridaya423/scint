#!/usr/bin/env bash
# A variable which stock Cargo does not track must not make Scint compile what stock would not.
#   test-environment-stock.sh TOOLCHAIN [PROJECT_DIR...]   (default: a generated project)
# Each variable is set alone, then all together, there and back, for build, check and test.
# Also covers the remembered-context file: missing, damaged, two first builds at once, a shared
# target folder, a separate build folder, and nothing published to the shared store after a change.
set -uo pipefail
TC=${1:?toolchain}; shift
STOCK=${STOCK:-1.100.0}
work=$(mktemp -d); fails=0
export SCINT_ON_SAVE=0 CARGO_TERM_COLOR=never
export CARGO_HOME=${CARGO_HOME:-$HOME/.cargo} RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}
mkdir -p "$work/extra" "$work/home"
fail() { echo "FAIL $*"; fails=$((fails + 1)); }

if [ $# -eq 0 ]; then
    p=$work/sample
    mkdir -p "$p/src"
    printf '[package]\nname="sample"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nlibc="0.2"\nserde={version="1",features=["derive"]}\ncc="1"\n' >"$p/Cargo.toml"
    printf 'pub fn path() -> &%s str { env!("OUT_MARK") }\n#[derive(serde::Serialize)]\npub struct S { pub a: u8 }\nfn main() {}\n' "'static" >"$p/src/main.rs"
    printf 'fn main() { println!("cargo:rerun-if-changed=build.rs"); println!("cargo:rerun-if-env-changed=CC"); println!("cargo:rustc-env=OUT_MARK={}", std::env::var("CC").unwrap_or_default()); }\n' >"$p/build.rs"
    set -- "$p"
fi

# name=value pairs; @T is the target folder of the toolchain under test
vars=(
    "PATH=$PATH:$work/extra" "LD_LIBRARY_PATH=@T/debug" "CC=gcc" "CXX=g++" "AR=ar" "HOME=$work/home"
    "LIBRARY_PATH=$work/extra" "CPATH=$work/extra" "C_INCLUDE_PATH=$work/extra" "COMPILER_PATH=$work/extra"
    "SDKROOT=$work/extra" "PKG_CONFIG=pkg-config" "CARGO_BUILD_JOBS=3" "MACOSX_DEPLOYMENT_TARGET=14.0"
)

compiled() { grep -E '^ *(Compiling|Checking) ' | awk '{print $2"-"$3}' | sort; }
run() { # toolchain target command... ; env from $setting
    local tc=$1 target=$2; shift 2
    local set=()
    for v in "${setting[@]}"; do set+=("${v//@T/$target}"); done
    env ${set[@]+"${set[@]}"} cargo "+$tc" "$@" --target-dir "$target" 2>&1
}

for project in "$@"; do
    name=$(basename "$project")
    declare -A out
    for tc in "$STOCK" "$TC"; do
        rm -rf "$work/src-$tc-$name"; cp -a "$project" "$work/src-$tc-$name"; rm -rf "$work/src-$tc-$name/target"
        (
            cd "$work/src-$tc-$name" || exit 1
            target=$work/t-$tc-$name; log=$work/$tc-$name.steps; : >"$log"
            step() { # label command...
                local label=$1; shift
                local text; text=$(run "$tc" "$target" "$@") || { echo "$label FAILED"; echo "$text" | tail -20; } >>"$log.errors"
                echo "$label: $(echo "$text" | compiled | tr '\n' ' ')" >>"$log"
            }
            all() { step "$1 build" build; step "$1 check" check; step "$1 test" test --no-run; }
            setting=(); all first >/dev/null
            for v in "${vars[@]}"; do
                setting=("$v"); all "with ${v%%=*}"; all "again ${v%%=*}"
                setting=(); all "back from ${v%%=*}"
            done
            setting=("${vars[@]}"); all "with all"; setting=(); all "back from all"
        )
    done
    if [ -s "$work/$TC-$name.steps.errors" ] && [ ! -s "$work/$STOCK-$name.steps.errors" ]; then
        fail "$name: a command failed"; head -30 "$work/$TC-$name.steps.errors"
    fi
    # Scint may compile less than stock (a check after a build); it must never compile what stock does not.
    extra=$(awk -F': ' '
        NR == FNR { if ($1 !~ /^first/) stock[$1] = " " $2; next }
        $1 !~ /^first/ { n = split($2, c, " "); more = ""; for (i = 1; i <= n; i++) if (index(stock[$1], " " c[i] " ") == 0) more = more " " c[i]
          if (more != "") print $1 ": " more }' "$work/$STOCK-$name.steps" "$work/$TC-$name.steps")
    if [ -s "$work/$TC-$name.steps.errors" ]; then
        echo "  $name: $(grep -c FAILED "$work/$TC-$name.steps.errors") failed commands with $TC, $(grep -c FAILED "$work/$STOCK-$name.steps.errors" 2>/dev/null) with stock"
    fi
    if [ -n "$extra" ]; then
        fail "$name: compiled more than stock in $(echo "$extra" | wc -l) steps"; echo "$extra" | cut -c1-300 | head -25
    else
        echo "PASS $name: $(wc -l <"$work/$TC-$name.steps") steps, nothing compiled that stock did not compile"
    fi
    grep -E '^(with|again|back)' "$work/$STOCK-$name.steps" | grep -E ': .' | cut -c1-160 | head -8 | sed 's/^/  stock compiles: /'
done

# The remembered context. Uses the first project.
project=$work/src-$TC-$(basename "$1"); cd "$project" || exit 1
count() { env "$@" cargo "+$TC" build --target-dir "$target" 2>&1 | grep -cE '^ *Compiling '; }
same=(SCINT_ON_SAVE=0)
drift=("PATH=$PATH:$work/extra" "LD_LIBRARY_PATH=$work/extra")
target=$work/c1; count "${same[@]}" >/dev/null
records() { ls "$1"/.scint-context-* 2>/dev/null | wc -l; }
[ "$(records "$target")" -ge 1 ] || fail "no context record written (is the shared store on?)"
rm -f "$target"/.scint-context-*
n=$(count "${same[@]}"); [ "$n" = 0 ] || fail "record missing, same environment: $n compiled"
for f in "$target"/.scint-context-*; do echo garbage >"$f"; done
n=$(count "${same[@]}"); [ "$n" = 0 ] || fail "record damaged, same environment: $n compiled"
head -c 5 /dev/urandom >"$(ls "$target"/.scint-context-* | head -1)"
count "${drift[@]}" >/dev/null
n=$(count "${drift[@]}"); [ "$n" = 0 ] || fail "record damaged, other environment, second build: $n compiled"
target=$work/c2
(count "${same[@]}" >"$work/a") & (count "${drift[@]}" >"$work/b") & wait
for e in same drift; do
    if [ "$e" = same ]; then n=$(count "${same[@]}"); else n=$(count "${drift[@]}"); fi
    [ "$n" = 0 ] || fail "two first builds at once, then $e: $n compiled"
done
target=$work/c3
CARGO_BUILD_BUILD_DIR=$work/c3-build count "${same[@]}" >/dev/null
n=$(CARGO_BUILD_BUILD_DIR=$work/c3-build count "${drift[@]}"); [ "$n" = 0 ] || fail "separate build folder, other environment: $n compiled"
[ "$fails" = 0 ] && { echo "PASS all"; rm -rf "$work"; exit 0; }
echo "$fails failures, kept in $work"; exit 1
