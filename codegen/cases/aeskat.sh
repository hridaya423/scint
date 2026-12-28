#!/bin/bash
# aeskat.sh: AES-256-GCM gives OpenSSL's answers for lengths 0 to 300 at every place in memory: with the instructions picked at run time,
# without them, and with them allowed everywhere. In debug and optimized. aeskat/tags.py made the answers.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd); t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0}
mkdir "$t/src"; cp "$here"/cases/aeskat/{main.rs,tags.txt} "$t/src/"; cd "$t"
printf '[package]\nname = "kat"\nversion = "0.0.0"\nedition = "2024"\n[dependencies]\naes-gcm = "=0.10.3"\n[workspace]\n' >Cargo.toml
for mode in dev release; do for way in pick soft all; do
  case $way in pick) flags=;; soft) flags="--cfg aes_force_soft --cfg polyval_force_soft";; all) flags="-Ctarget-feature=+aes,+pclmulqdq,+ssse3";; esac
  d=$t/$mode-$way; RUSTFLAGS=$flags LOG=$d.log CARGO_TARGET_DIR=$d bash "$here/cargo.sh" build -q --profile $mode
  p=$(echo "$d"/{debug,release}/kat); for p in $p; do [ -x "$p" ] || continue
    for pick in hard soft; do echo "$mode $way: $(PICK=$pick "$p")" || { echo "$mode $way $pick: failed"; PICK=$pick "$p" | head; exit 1; }; done; done
done; done | tee "$t/said"
[ "$(grep -c "24080 answers, 0 wrong" "$t/said")" = 12 ] || { echo WRONG; exit 1; }
