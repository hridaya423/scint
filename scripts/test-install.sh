#!/usr/bin/env bash
# test-install.sh PACKAGE.tar.gz: run as a user who has rustup. Installs, uses, switches and removes Scint.
# It changes this user's profile and rustup toolchains: use a throwaway account.
set -uo pipefail

archive=$(realpath "$1")
here=$(cd "$(dirname "$0")" && pwd)
sha=$(sha256sum "$archive" | cut -d' ' -f1)
work=$(mktemp -d)
failed=0
ok() { echo "PASS $*"; }
bad() { echo "FAIL $*"; failed=$((failed + 1)); }
check() { local name=$1; shift; if "$@" >"$work/log" 2>&1; then ok "$name"; else bad "$name"; tail -8 "$work/log"; fi; }
login() { bash -lc "cd '$PWD' && $*"; }
who() { login "cargo -V" 2>&1 | tail -1; }
project() { mkdir -p "$1" && cargo new -q --vcs none "$1/p" >/dev/null 2>&1 && echo "$1/p"; }

cd "$work" || exit 1
[[ ! -e ~/.scint ]] || { echo "Scint is already installed for this user"; exit 2; }
stock_version=$(cargo -V)
stable_version=$(cargo +stable -V)
rustup toolchain list >"$work/toolchains.before"
for f in ~/.profile ~/.bashrc; do cp "$f" "$work/$(basename "$f").before" 2>/dev/null; done

check "install" sh "$here/install.sh" install "$archive" "$sha"
check "install again" sh "$here/install.sh" install "$archive" "$sha"
check "a wrong hash is refused" bash -c "! sh '$here/install.sh' install '$archive' $(printf '%064d' 0)"
p=$(project "$work/a")
cd "$p" || exit 1
[[ $(who) == "cargo 1.100.0"* ]] && ok "plain cargo is Scint: $(who)" || bad "plain cargo is $(who)"
check "build and run" login "cargo run -q"
check "test" login "cargo test -q"
check "clippy is Scint's" login "cargo clippy -V | grep -q '0.1.100' && cargo clippy -q"
check "fmt" login "cargo fmt --check"
check "doc" login "cargo doc -q"
[[ $(login "cargo +stable -V") == "$stable_version" ]] && ok "+stable is stock" || bad "+stable: $(login "cargo +stable -V")"
[[ $(login "SCINT=0 cargo -V") == "$stock_version" ]] && ok "SCINT=0 is stock" || bad "SCINT=0"

rustup toolchain install -q 1.99.0 --profile minimal >/dev/null 2>&1
printf '[toolchain]\nchannel = "1.99.0"\n' >rust-toolchain.toml
[[ $(who) == "cargo 1.99.0"* ]] && ok "rust-toolchain.toml keeps its version" || bad "pinned: $(who)"
printf '[toolchain]\nchannel = "stable"\ncomponents = [\n  "clippy",\n]\n' >rust-toolchain.toml
[[ $(who) == "cargo 1.100.0"* ]] && ok "a file asking for stable uses Scint" || bad "stable file: $(who)"
echo nightly >rust-toolchain && rm rust-toolchain.toml
[[ $(who) != "cargo 1.100.0"* ]] && ok "a file asking for nightly does not" || bad "nightly file: $(who)"
rm rust-toolchain
mkdir sub
rustup override set 1.99.0 >/dev/null 2>&1
[[ $(cd sub && login "cargo -V") == "cargo 1.99.0"* ]] && ok "rustup override keeps its version" || bad "override: $(who)"
rustup override unset >/dev/null 2>&1
[[ $(who) == "cargo 1.100.0"* ]] && ok "override removed: Scint again" || bad "after override: $(who)"

check "rustup target add" login "rustup target add wasm32-unknown-unknown"
check "build for an added target" login "cargo build -q --target wasm32-unknown-unknown"
printf '[build]\ntarget = "wasm32-unknown-unknown"\n' >config.tmp && mkdir -p .cargo && mv config.tmp .cargo/config.toml
check "config target without a Scint std" login "cargo build -q"
rm -r .cargo
check "rustup component add" login "rustup component add llvm-tools"
miri_scint=$(login "cargo miri --version" 2>&1)
miri_stock=$(login "SCINT=0 cargo miri --version" 2>&1)
[[ $miri_scint == "$miri_stock" ]] && ok "miri says what stock says" || bad "miri: $miri_scint / $miri_stock"

# Switching in one target folder, both directions, without cargo clean.
s=$(project "$work/s")
cd "$s" || exit 1
mkdir -p dep/src
printf '[package]\nname = "dep"\nversion = "0.1.0"\nedition = "2024"\n' >dep/Cargo.toml
echo 'dep = { path = "dep" }' >>Cargo.toml
echo 'fn main() { println!("{} {}", dep::value(), env!("CARGO_PKG_VERSION")) }' >src/main.rs
step=0
for tool in scint stock scint stock stock scint scint stock; do
    step=$((step + 1))
    # Every other step edits, the rest must still give the current source.
    case $step in 1 | 3 | 4 | 6 | 8) echo "pub fn value() -> u32 { $step }" >dep/src/lib.rs; want=$step ;; esac
    off=1; [[ $tool == scint ]] || off=0
    for profile in "" --release; do
        got=$(login "SCINT=$off cargo run -q $profile" 2>&1)
        [[ $got == "$want 0.1.0" ]] && ok "switch step $step $tool ${profile:-dev}: $got" || bad "switch step $step $tool ${profile:-dev}: $got, expected $want"
    done
    got=$(login "SCINT=$off cargo test -q" 2>&1) || bad "switch step $step $tool test: $got"
done
# An old source time after a switch must not leave the other tool's binary in place.
echo 'pub fn value() -> u32 { 100 }' >dep/src/lib.rs
login "cargo run -q" >/dev/null 2>&1
echo 'pub fn value() -> u32 { 200 }' >dep/src/lib.rs
login "SCINT=0 cargo run -q" >/dev/null 2>&1
got=$(login "cargo run -q" 2>&1)
[[ $got == "200 0.1.0" ]] && ok "Scint after stock's newer source: $got" || bad "stale after switch: $got"

check "clean" login "scint-setup clean"
check "off" login "scint-setup off"
[[ $(who) == "$stock_version" ]] && ok "off is stock" || bad "off: $(who)"
check "on" login "scint-setup on"
[[ $(who) == "cargo 1.100.0"* ]] && ok "on is Scint" || bad "on: $(who)"
if command -v sccache >/dev/null; then check "sccache" login "cargo clean -q && RUSTC_WRAPPER=sccache cargo build -q"; fi
if login "cargo nextest --version" >/dev/null 2>&1; then check "nextest" login "cargo nextest run --no-tests=pass"; fi
check "no network" login "unshare -rn true && cargo clean -q && unshare -rn cargo build -q"
check "no process stays behind" bash -c '! pgrep -u "$(id -u)" -x "scintd|scint|cargo|rustc"'

check "remove" login "scint-setup remove"
[[ $(who) == "$stock_version" ]] && ok "removed: stock" || bad "after remove: $(who)"
[[ ! -e ~/.scint ]] && ok "no folder left" || bad "~/.scint left"
! compgen -G "$HOME/.cargo/scint-*" >/dev/null && ok "no cache left" || bad "caches left: $(echo ~/.cargo/scint-*)"
rustup toolchain list | grep -vE '^(1\.99|nightly)' | diff - <(grep -vE '^(1\.99|nightly)' "$work/toolchains.before") && ok "rustup as before" || bad "rustup changed"
for f in ~/.profile ~/.bashrc; do
    diff "$f" "$work/$(basename "$f").before" >/dev/null && ok "$(basename "$f") as before" || bad "$(basename "$f") changed"
done
check "stock builds the folder afterwards" login "cargo run -q"
echo "$failed failed"
[[ $failed == 0 ]]
