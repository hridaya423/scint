#!/usr/bin/env bash
# A macro that lists a folder the build script watches must see files added, changed and removed, as with stock.
# usage: test-folder-macro.sh TOOLCHAIN [STOCK]
set -euo pipefail
ours=${1:?usage: $0 TOOLCHAIN [STOCK]} stock=${2:-1.100.0}
export CARGO_TERM_COLOR=never CARGO_TERM_QUIET=false
root=$(mktemp -d)
trap 'rm -rf "${root:?}"' EXIT

make_project() {
    mkdir -p "$1"/{src,mac/src,migrations}
    printf '[workspace]\nmembers = ["mac"]\n[package]\nname = "app"\nversion = "0.1.0"\nedition = "2021"\n[dependencies]\nmac = { path = "mac" }\n' >"$1/Cargo.toml"
    printf 'fn main() { println!("cargo:rerun-if-changed=migrations"); }\n' >"$1/build.rs"
    printf 'fn main() { println!("{:?}", mac::list!()); }\n' >"$1/src/main.rs"
    printf '[package]\nname = "mac"\nversion = "0.1.0"\nedition = "2021"\n[lib]\nproc-macro = true\n' >"$1/mac/Cargo.toml"
    cat >"$1/mac/src/lib.rs" <<'EOF'
#[proc_macro]
pub fn list(_: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let dir = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("migrations");
    let mut all: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| {
        let e = e.unwrap();
        format!("{}={}", e.file_name().to_string_lossy(), std::fs::read_to_string(e.path()).unwrap())
    }).collect();
    all.sort();
    format!("{:?}", all.join(",")).parse().unwrap()
}
EOF
    echo one >"$1/migrations/1.sql"
}

fail=0
for command in "build" "build --release" "check"; do
    for tc in "$stock" "$ours"; do
        dir="$root/$tc"
        rm -rf "$dir"
        make_project "$dir"
        : >"$dir.out"
        for step in none add change remove none; do
            sleep 0.05 # sleep-ok: file times must differ between steps
            case $step in
                add) echo two >"$dir/migrations/2.sql" ;;
                change) echo TWO >"$dir/migrations/2.sql" ;;
                remove) rm "$dir/migrations/2.sql" ;;
            esac
            if [[ $command == check ]]; then
                (cd "$dir" && cargo +"$tc" check 2>&1 | grep -cE '^ +(Checking|Compiling) app ' || true) >>"$dir.out"
            else
                (cd "$dir" && cargo +"$tc" $command -q && ./target/*/app) >>"$dir.out"
            fi
        done
    done
    if diff "$root/$stock.out" "$root/$ours.out" >"$root/diff"; then
        echo "ok   $command: $(tr '\n' ' ' <"$root/$ours.out")"
    else
        echo "FAIL $command"; cat "$root/diff"; fail=1
    fi
done
exit $fail
