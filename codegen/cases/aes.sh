#!/bin/bash
# AES, GCM and CRC-32 through the processor's AES and carry-less multiplication, each length from 0 to 300: published answers, a slow way
# bit by bit, and stock's output. Nothing of it may be left to LLVM.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd); t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0}
grep -qw aes /proc/cpuinfo && grep -qw pclmulqdq /proc/cpuinfo || { echo "this processor has no AES or carry-less multiplication: nothing was tested"; exit 1; }
mkdir "$t/src"; cp "$here/cases/aes/main.rs" "$t/src/"; cd "$t"
printf '[package]\nname = "gcm"\nversion = "0.0.0"\nedition = "2024"\n[dependencies]\naes-gcm = "=0.10.3"\ncrc32fast = "=1.4.2"\n[profile.fat]\ninherits = "release"\nlto = true\n[workspace]\n' >Cargo.toml
cargo build -q --release; target/release/gcm >stock.txt; [ "$(wc -l <stock.txt)" = 301 ]
for p in dev release fat; do
  rm -f log; d=$p; [ $p = dev ] && d=debug
  FILL_LTO=1 LOG=$t/log CARGO_TARGET_DIR=$t/ours bash "$here/cargo.sh" build -q --profile $p
  ours/$d/gcm >ours.txt || { echo "WRONG $p: ends with $?"; exit 1; }
  cmp stock.txt ours.txt || { echo "WRONG $p"; exit 1; }
  ! grep -a -e "-llvm" -e "simple generator" -e "not optimized" log || { echo "$p: functions left to LLVM or a caught panic"; exit 1; }
done
echo "AES, GCM, CRC-32: 301 lengths as stock, debug, release and fat LTO, nothing at LLVM"
