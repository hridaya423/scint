#!/usr/bin/env bash
set -euo pipefail
tc=${1:?candidate rustup toolchain}
mkdir "${2:?new scratch directory}"
cd "$2"
export SCINT_SHARED_CACHE=0 SCINT_TARGET_SEED=0
unset RUSTFLAGS RUSTDOCFLAGS RUSTC RUSTDOC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_ENCODED_RUSTFLAGS CARGO_TARGET_DIR
compiler=$(rustup which --toolchain "$tc" rustc)
RUSTUP_TOOLCHAIN=$(basename "${compiler%/bin/rustc}")
export RUSTUP_TOOLCHAIN
mkdir src
printf '[package]\nname="order_probe"\nversion="0.1.0"\nedition="2021"\n' > Cargo.toml
echo 'fn main() { println!("{}", cfg!(debug_assertions)); }' > src/main.rs
echo 'fn main() { println!("cargo::rerun-if-changed=build.rs"); }' > build.rs
cargo generate-lockfile --offline
run() {
    cargo "$@" --offline --locked -v
}
run build > cold 2>&1
grep -E 'rustc --crate-name order_probe --edition=2021 src/main.rs .*--scint=public-api-hash' cold
grep -E 'rustc --crate-name build_script_build .*--scint=public-api-hash' cold
[[ $(target/debug/order_probe) == true ]]
run build > warm 2>&1
grep 'Fresh order_probe' warm
! grep -q 'Running ' warm || exit 1
RUSTFLAGS='-Cdebug-assertions=no --scint=public-api-hash=no' run build > flags 2>&1
grep -E 'rustc --crate-name order_probe .*--scint=public-api-hash .*debug-assertions=no .*--scint=public-api-hash=no' flags
[[ $(target/debug/order_probe) == false ]]
cargo rustc --locked --offline -v -- -Cdebug-assertions=no --scint=public-api-hash=no -- > cli 2>&1
grep -E 'rustc --crate-name order_probe .*--scint=public-api-hash .*debug-assertions=no .*--scint=public-api-hash=no --' cli
[[ $(target/debug/order_probe) == false ]]
printf '%s\n' '-Cdebug-assertions=yes' '--' > user.args
cargo rustc --locked --offline -v -- @user.args > response 2>&1
grep -F " '@user.args'\`" response
[[ $(target/debug/order_probe) == true ]]
if cargo rustc --locked --offline -- --invalid-user-option > invalid 2>&1; then exit 1; fi
grep -F 'invalid-user-option' invalid
SCINT_ZYGOTE=0 CARGO_TARGET_DIR=direct strace -f -s 2048 -e execve -o direct.trace cargo build --locked --offline -v > direct.log 2>&1
grep -E 'rustc", "--crate-name", "order_probe", "--edition=2021".*"--scint=public-api-hash"' direct.trace
! grep -q -- '--scint-worker' direct.trace || exit 1
[[ $(direct/debug/order_probe) == true ]]
RUSTDOCFLAGS='--cfg user_doc' strace -f -s 2048 -e execve -o doc.trace cargo doc --no-deps --locked --offline -v > doc.log 2>&1
grep -E 'rustdoc", "--edition=2021", "--crate-type", "bin", "--crate-name", "order_probe", "src/main.rs".*"--cfg", "user_doc"' doc.trace
grep -E 'rustdoc --edition=2021 --crate-type bin --crate-name order_probe src/main.rs .*--cfg user_doc' doc.log
test -s target/doc/order_probe/index.html
cat > wrapper <<'WRAP'
#!/bin/sh
echo "$*" >> "$PROBE_LOG"
exec "$@"
WRAP
chmod +x wrapper
export PROBE_LOG=$PWD/observed
for key in RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER; do
    env "$key=$PWD/wrapper" CARGO_TARGET_DIR="$key" cargo build --locked --offline -v > "$key.log" 2>&1
    grep 'rustc --crate-name order_probe ' observed
    ! grep -q -- '--scint' observed || exit 1
    mv observed "$key.argv"
done
RUSTC=$(rustup which --toolchain 1.100.0 rustc) CARGO_TARGET_DIR=stock run build > stock.log 2>&1
grep 'rustc --crate-name order_probe ' stock.log
! grep -q -- '--scint' stock.log || exit 1
RUSTFLAGS='--cfg from_rustflags' cargo rustc --locked --offline -v -- --cfg cargo_rustc -C strip=symbols > precedence 2>&1
grep -E -- '--scint=ohm-check-relink-inputs .*--cfg cargo_rustc -C strip=symbols --cfg from_rustflags' precedence
echo 'compile_error!("stale output");' >> src/main.rs
if run build > changed 2>&1; then exit 1; fi
grep 'error: stale output' changed
