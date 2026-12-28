#!/usr/bin/env bash
# test-clippy-reuse.sh TOOLCHAIN [PROJECT...]: clippy shares dependencies with check and says what stock says.
# STOCK is a stock 1.100.0 toolchain directory with clippy (default: rustup's).
set -uo pipefail

tc=$(cd "$1" && pwd)
shift
stock=${STOCK:-$(rustc +1.100.0 --print sysroot)}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
unset RUSTC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_TARGET_DIR RUSTUP_TOOLCHAIN RUSTFLAGS
failed=0
ok() { echo "PASS $*"; }
bad() { echo "FAIL $*"; failed=$((failed + 1)); }

sample() {
    mkdir -p "$1/src" "$1/dep/src"
    printf '[package]\nname = "s"\nversion = "0.1.0"\nedition = "2024"\n\n[features]\nextra = []\n\n[dependencies]\ndep = { path = "dep" }\nitoa = "1"\n\n[workspace]\nexclude = ["dep"]\n' >"$1/Cargo.toml"
    printf '[package]\nname = "dep"\nversion = "0.1.0"\nedition = "2024"\n' >"$1/dep/Cargo.toml"
    echo 'pub fn value() -> Vec<u32> { vec![1] }' >"$1/dep/src/lib.rs"
    cat >"$1/src/main.rs" <<'RS'
fn main() {
    let v = dep::value();
    if v.len() == 0 {
        println!("{}", itoa::Buffer::new().format(1));
    }
    let unused = 3;
    let mut n = 0;
    for i in 0..v.len() {
        n += v[i];
    }
    #[cfg(feature = "extra")]
    let _ = v.iter().map(|x| x.clone()).count();
    println!("{}", n);
}

#[cfg(test)]
mod tests {
    #[test]
    fn t() {
        let x = &&1;
        assert_eq!(*x == &1, true);
    }
}
RS
}

# TOOL ORDER...: each command's compiled units, then its diagnostics, in a fresh copy of $project.
run_in() {
    local tool=$1
    shift
    rm -rf "$work/w" "$work/home-$tool"
    cp -a "$project" "$work/w"
    (
        cd "$work/w" || exit 1
        export CARGO_HOME=$work/home-$tool PATH=$tool_dir/bin:$PATH
        cargo fetch -q 2>/dev/null
        for c in "$@"; do
            # shellcheck disable=SC2086
            out=$(cargo $c 2>&1)
            status=$?
            echo "== $c: status $status, units $(grep -E '^ +(Checking|Compiling) ' <<<"$out" | awk '{print $2, $3}' | sort | tr '\n' ' ')"
            grep -E '^(warning|error)|^ +--> ' <<<"$out" | grep -vE 'generated [0-9]+ warnings?|^warning: build failed|could not compile' | sed "s#$tool_dir/#TOOLCHAIN/#g" | sort
        done
        if grep -q -- '--fix' <<<"$*"; then cat src/main.rs 2>/dev/null; fi
    )
}

[[ $# -gt 0 ]] || { sample "$work/sample"; set -- "$work/sample"; }
for project in "$@"; do
    project=$(cd "$project" && pwd)
    name=${project##*/}
    orders=(
        "check;clippy;clippy;check;build;clippy"
        "clippy;check;build"
        "clippy -- -D warnings;check"
        "check;clippy --all-targets;test --no-run"
        "check;clippy --all-features;check --all-features"
        "build;clippy --release"
    )
    [[ $name != sample ]] || orders+=("check;clippy --fix --allow-no-vcs;clippy;check")
    for order in "${orders[@]}"; do
        IFS=';' read -ra commands <<<"$order"
        tool_dir=$stock && run_in stock "${commands[@]}" >"$work/stock.out"
        tool_dir=$tc && run_in scint "${commands[@]}" >"$work/scint.out"
        if diff "$work/stock.out" "$work/scint.out" >"$work/diff"; then
            ok "$name: $order"
        else
            bad "$name: $order"
            head -20 "$work/diff" | cut -c1-300
        fi
    done
    if [[ $name == sample ]]; then
        printf 'msrv = "1.0"\n' >"$project/clippy.toml"
        tool_dir=$stock && run_in stock check clippy >"$work/stock.out"
        tool_dir=$tc && run_in scint check clippy >"$work/scint.out"
        diff "$work/stock.out" "$work/scint.out" >"$work/diff" && ok "sample: clippy.toml" || { bad "sample: clippy.toml"; head "$work/diff"; }
        rm "$project/clippy.toml"
    fi
done
echo "$failed failed"
[[ $failed == 0 ]]
