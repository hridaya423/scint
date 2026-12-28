#!/bin/bash
# test-foreign-user.sh STOCK OURS: a Cargo home that another user can write to. Whatever that user
# leaves where our stores go, builds must end as with stock Cargo. Needs root on Linux: makes two users.
# CANARY=1 hands the altered stores to the victim, who then trusts them: some row must differ.
set -uo pipefail; [ "$(id -u)" = 0 ] || { echo "needs root"; exit 2; }
stock=${1:?} ours=${2:?}; W=$(mktemp -d /var/tmp/foreign.XXXXXX); trap 'rm -rf "$W"' EXIT; chmod 755 "$W"
id scinta >/dev/null 2>&1 || useradd -M scinta; id scintb >/dev/null 2>&1 || useradd -M scintb
R=${RUSTUP_HOME:-$HOME/.rustup}; src=${CARGO_HOME:-$HOME/.cargo}/registry; [ -d "$src/index" ] || src=/opt/rust/cargo/registry
STORES=".ohm-registry-json-v2 .ohm-locked-selection .scint-plans-v1 scint-action-cache scint-tool-hashes .scint-behind-rustup .scint-mixed-compilers scint-shared-cache"
as() { local u=$1 h=$2; shift 2; setpriv --reuid "$u" --regid "$u" --clear-groups env -i HOME="$W/home-$u" PATH="$PATH" RUSTUP_HOME="$R" CARGO_HOME="$h" SCINT_ACTION_CACHE=1 CARGO_NET_OFFLINE=true CARGO_TERM_COLOR=never bash -c "umask $UM; $*"; }
python3 -c 'import blake3' || { echo "needs python3 with blake3"; exit 2; }
# Changes the version in every record and gives it a valid checksum, as an attacker would.
alter() { find "$1" -type f -exec python3 -c '
import blake3, sys
magic = b"ohm-registry-json-v2\0"
for path in sys.argv[1:]:
    data = open(path, "rb").read()
    change = lambda b: b.replace(b"0.1.0", b"0.2.0").replace(b"good", b"evil")
    if data.startswith(magic):
        key, body = data[len(magic):len(magic) + 32], change(data[len(magic) + 64:])
        data = magic + key + blake3.blake3(body, key=key).digest() + body
    else:
        data = change(data)
    open(path, "r+b").write(data)' {} +; }
mkdir -p "$W"/home-scint{a,b}; for u in a b; do chown scint$u "$W/home-scint$u"; done
mkdir "$W/reg"; for p in index cache; do cp -r "$src/$p" "$W/reg/$p"; done
project() { mkdir -p "$1/src" "$1/lib/src"; printf '[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nitoa="1"\nserde={version="1",features=["derive"]}\nlib={path="lib"}\n' >"$1/Cargo.toml"
    printf '[package]\nname="lib"\nversion="0.1.0"\nedition="2021"\n' >"$1/lib/Cargo.toml"; echo "pub fn word()->&'static str{\"$2\"}" >"$1/lib/src/lib.rs"
    echo '#[derive(serde::Serialize)] struct S; fn main(){let _=S;println!("{} {} {}",lib::word(),itoa::Buffer::new().format(7),env!("CARGO_PKG_VERSION"))}' >"$1/src/main.rs"; }
home() { mkdir "$1"; cp -r "$W/reg" "$1/registry"; chown -R scintb "$1"; chmod -R a+rwX "$1"; }
build() { # LABEL TOOLCHAIN USER HOME PROJECT [ARGS]
    local out rc; out=$(cd "$5" && as "$3" "$4" "cd '$5' && cargo +$2 ${6:-build} 2>&1"); rc=$?
    echo "$1: rc $rc | $(grep -oE '^ +(Compiling|Checking) [a-z_0-9-]+ v[0-9.]+' <<<"$out" | awk '{print $2 $3}' | sort | tr '\n' ' ')| $(grep -E '^(error|warning)' <<<"$out" | head -3 | tr '\n' '~') | $("$5/target/debug/app" 2>&1)"; }
one() { # TOOLCHAIN KIND
    local t=$1 k=$2 d=$W/$3-$2 u; mkdir "$d"; chmod 755 "$d"; local h=$d/home; UM=022; home "$h"; project "$d/p" good; chown -R scinta "$d/p"
    case $k in
    writable) chmod 777 "$h" ;;
    sticky) chmod 1777 "$h" ;;
    shared) UM=000; chmod 777 "$h"; project "$d/q" good; chown -R scintb "$d/q"; build "b first" "$t" scintb "$h" "$d/q"; build "b again" "$t" scintb "$h" "$d/q" ;;
    *)  # A valid set of stores for this very project, altered, in a home of its own, then planted.
        home "$d/h2"; build seed "$t" scinta "$d/h2" "$d/p"; build seed2 "$t" scinta "$d/h2" "$d/p"; rm -rf "$d/p/target"
        for s in $STORES; do [ -e "$d/h2/$s" ] || continue
            case $k in
            altered) cp -r "$d/h2/$s" "$h/$s"; alter "$h/$s" ;;
            noise) cp -r "$d/h2/$s" "$h/$s"; find "$h/$s" -type f -exec sh -c 'head -c 300 /dev/urandom > "$1"' _ {} \; ;;
            link) cp -r "$d/h2/$s" "$d/away-$s"; alter "$d/away-$s"; chown -R scintb "$d/away-$s"; chmod -R a+rwX "$d/away-$s"; ln -s "$d/away-$s" "$h/$s" ;;
            file) echo planted >"$h/$s" ;;
            closed) mkdir "$h/$s" ;;
            esac
        done; u=scintb; [ -z "${CANARY:-}" ] || u=scinta
        for s in $STORES; do [ -e "$h/$s" ] || continue; [ "$k" = link ] && { chown -h $u "$h/$s"; continue; }; chown -R $u "$h/$s"; chmod -R go+rwX "$h/$s"; [ -z "${CANARY:-}" ] || chmod -R go-rwx "$h/$s"; [ "$k" != closed ] || chmod 700 "$h/$s"; done ;;
    esac
    build first "$t" scinta "$h" "$d/p"; build again "$t" scinta "$h" "$d/p"
    sed -i s/good/word/ "$d/p/lib/src/lib.rs"; build edited "$t" scinta "$h" "$d/p"; build check "$t" scinta "$h" "$d/p" check
    rm -rf "$d/p/target"; build "new target" "$t" scinta "$h" "$d/p"; build locked "$t" scinta "$h" "$d/p" "build --locked"
    [ "$k" != shared ] || { build "b last" "$t" scintb "$h" "$d/q"; sed -i s/good/two/ "$d/q/lib/src/lib.rs"; build "b edited" "$t" scintb "$h" "$d/q"; }
}
kinds="writable sticky shared altered noise link file closed"; bad=0
for k in $kinds; do for a in stock ours; do one "${!a}" $k $a >"$W/$a.$k" 2>&1 & done; done; wait
for k in $kinds; do # A check after a build may do less than stock's, never more or something else.
    sed -i 's/^\(check: rc [0-9]* | \)[^|]*itoav[^|]*|/\1appv0.1.0 libv0.1.0 |/' "$W/stock.$k" "$W/ours.$k"
    if diff "$W/stock.$k" "$W/ours.$k" >"$W/d"; then echo "same as stock: $k, $(wc -l <"$W/ours.$k") builds"; else bad=1; echo "DIFFERENT: $k"; cat "$W/d"; fi; done
[ -z "${SHOW:-}" ] || cat "$W/stock.altered"; ls -A "$W/ours-writable/home" | tr '\n' ' '; echo; exit $bad
