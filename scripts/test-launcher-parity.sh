#!/usr/bin/env bash
set -euo pipefail
scint=$(realpath "${1:?pass launcher path}")
dist=$(realpath "${2:?pass linked distribution}")
unset RUSTUP_TOOLCHAIN
home=$(rustup show home)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
export RUSTUP_HOME=$tmp/rustup-home
mkdir -p "$RUSTUP_HOME/toolchains" direct unrelated src .cargo
for tc in 1.99.0 1.100.0; do
    ln -s "$home/toolchains/$tc-"* "$RUSTUP_HOME/toolchains/"
done
rustup default 1.100.0 >/dev/null
rustup toolchain link scint "$dist"
printf '[package]\nname="probe"\nversion="0.1.0"\nedition="2024"\n' > Cargo.toml
echo 'pub fn probe() {}' > src/lib.rs
printf '[alias]\nstyle="fmt"\nlint="clippy"\nprobealias="probe"\n' > .cargo/config.toml
cat >cargo-probe <<'SH'
#!/bin/sh
echo "$RUSTUP_TOOLCHAIN:$*"
SH
chmod +x cargo-probe
export PATH="$tmp:$PATH"
failed=0
compare() {
    local expected=0 actual=0
    cargo "$@" >ref 2>&1 || expected=$?
    "$scint" "$@" >got 2>&1 || actual=$?
    if [[ $expected != "$actual" ]] || ! diff -u ref got; then
        echo "FAIL $* ($expected vs $actual)"
        failed=1
    fi
}
check_sysroot() {
    python3 - "$dist" <<'PY'
import json, sys
from pathlib import Path
outputs = json.loads(Path("target/.rustc_info.json").read_bytes())["outputs"].values()
if not any(sys.argv[1] in result["stdout"].splitlines() for result in outputs if result["success"]):
    raise SystemExit(f"Cargo did not probe the linked sysroot {sys.argv[1]}")
PY
}
for cmd in fmt clippy style lint probe probealias; do compare "$cmd" --version; done
compare --color never --offline probealias check
compare --config 'alias.custom="probe"' custom b
compare --color
compare --config
compare --unknown build
compare check --unknown
compare +1.100.0 -Vv
diff -u <(cargo +scint -Vv) <("$scint" -Vv)
diff -u <(cargo +1.100.0 -Vv) <("$scint" --toolchain 1.100.0 -Vv)
echo 'fn main() { println!("{}", env!("RUSTUP_TOOLCHAIN")); }' > src/main.rs
for cmd in b c t r d; do
    "$scint" clean -q
    test ! -e target/debug
    "$scint" --offline --color never --config 'build.jobs=1' -q "$cmd"
    check_sysroot
done
test "$("$scint" --color=never r -q)" = scint
echo 1.99.0 > rust-toolchain
compare -Vv
rm rust-toolchain
cargo +1.100.0 rustdoc -q --lib
"$scint" rustdoc -q --lib
RUSTUP_TOOLCHAIN=1.99.0 compare check -q
ln -s "$(rustup which cargo)" direct/cargo
ln -s "$(command -v rustup)" direct/rustup
PATH="$tmp/direct:$PATH" compare -V
PATH="$tmp/direct:$PATH" compare check -q
rustup override set --path unrelated 1.99.0
rustup show active-toolchain
"$scint" build -q
check_sysroot
rustup default 1.99.0 >/dev/null
compare fmt --version
compare clippy --version
rustup override set 1.99.0
compare check -q
compare fmt --version
echo 1.100.0 > rust-toolchain
compare check -q
exit "$failed"
