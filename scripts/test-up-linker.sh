#!/usr/bin/env bash
set -euo pipefail
# Usage: test-up-linker.sh NEW_DIRECTORY CANDIDATE_TOOLCHAIN
mkdir "${1:?new scratch directory}"
cd "$1"
candidate=${2:?candidate toolchain}
export SCINT_SHARED_CACHE=0 SCINT_TARGET_SEED=0 CARGO_INCREMENTAL=0 CARGO_TEST_DISABLE_NIGHTLY=1
unset RUSTFLAGS RUSTC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_ENCODED_RUSTFLAGS __CARGO_TEST_CHANNEL_OVERRIDE_DO_NOT_USE_THIS
mkdir src .cargo
cat > Cargo.toml <<'TOML'
[workspace]
[package]
name="probe"
version="0.1.0"
edition="2021"
TOML
echo 'fn main() {}' > build.rs
echo 'fn main() { println!("linked"); }' > src/main.rs
cat > driver <<'DRIVER'
#!/bin/sh
echo "$0 $*" >> "$TRACE"
exec cc "$@"
DRIVER
chmod +x driver
ln -s driver host-cc
ln -s driver target-cc
triple=x86_64-unknown-linux-gnu
cargo +1.100.0 generate-lockfile --offline
order=(1.100.0 "$candidate")
failed=0
run_case() {
    local tc=$1 mode=$2 CARGO_TARGET_DIR TRACE RUSTFLAGS RUSTUP_TOOLCHAIN
    local __CARGO_TEST_CHANNEL_OVERRIDE_DO_NOT_USE_THIS compiler log args suffix status start output line
    compiler=$(rustup which --toolchain "$tc" rustc)
    RUSTUP_TOOLCHAIN=$(basename "${compiler%/bin/rustc}")
    export RUSTUP_TOOLCHAIN
    export CARGO_TARGET_DIR="$PWD/$tc-$mode" TRACE="$PWD/$tc-$mode.trace"
    log="$tc-$mode.log"
    : > .cargo/config.toml
    : > "$TRACE"
    args=(build --locked --offline -v)
    suffix=debug/probe
    case $mode in
      default|stable|target) ;;
      *) export __CARGO_TEST_CHANNEL_OVERRIDE_DO_NOT_USE_THIS=nightly
         args+=(-Ztarget-applies-to-host -Zhost-config) ;;
    esac
    case $mode in
      target|explicit) args+=(--target "$triple"); suffix=$triple/$suffix ;;
    esac
    case $mode in
      host|both|explicit|extra)
        printf '[host]\nlinker="%s/host-cc"\n' "$PWD" >> .cargo/config.toml ;;
    esac
    case $mode in
      stable|target|nightly|both|explicit|flags)
        printf "[target.'cfg(unix)']\nlinker=\"%s/target-cc\"\n" "$PWD" >> .cargo/config.toml ;;
      missing) printf "[target.'cfg(unix)']\nlinker=\"absent-linker-probe\"\n" >> .cargo/config.toml ;;
    esac
    if [[ $mode == flags ]]; then
      echo 'rustflags=["--cfg","one","--cfg","two","--cfg","three"]' >> .cargo/config.toml
      echo 'fn main() { assert!(cfg!(all(one,two,three))); println!("linked"); }' > src/main.rs
      args[0]=rustc
      args+=(-- "-Clink-arg=-Wl,--as-needed")
    else
      echo 'fn main() { println!("linked"); }' > src/main.rs
    fi
    if [[ $mode == identical ]]; then
      export RUSTFLAGS="-Clink-arg=-fuse-ld=bfd"
      args[0]=rustc
      args+=(-- "-Clinker=$PWD/target-cc")
    fi
    if [[ $mode == extra ]]; then
      args[0]=rustc
      args+=(-- "-Clinker=$PWD/target-cc")
    fi
    status=0
    start=$(date +%s%N)
    cargo "${args[@]}" > "$log" 2>&1 || status=$?
    echo "$tc $mode exit=$status ms=$(( ($(date +%s%N)-start)/1000000 ))"
    if grep -q 'panicked at' "$log"; then return 1; fi
    if [[ $mode == missing ]]; then
      [[ $status == 101 ]] && grep -q 'absent-linker-probe.*not found' "$log"
      return $?
    fi
    [[ $status == 0 ]] || return 1
    output=$("$CARGO_TARGET_DIR/$suffix") || return 1
    [[ $output == linked ]] || return 1
    case $mode in
      host|both|explicit|extra) grep -q 'host-cc .*build_script_build' "$TRACE" || return 1 ;;
    esac
    case $mode in
      default|host) ;;
      *) grep -q 'target-cc .*/probe\.' "$TRACE" || return 1 ;;
    esac
    if [[ $mode == nightly || $mode == flags || $mode == both || $mode == explicit ]]; then
      if grep -q 'target-cc .*build_script_build' "$TRACE"; then return 1; fi
    fi
    if [[ $tc != 1.100.0 ]]; then
      grep -q -- '--scint=public-api-hash' "$log" || return 1
      case $mode in
        identical)
          line=$(grep -- '--crate-name probe ' "$log") || return 1
          [[ $line == *-fuse-ld=bfd* && $line != *wild-ld* ]] || return 1 ;;
        default|host) grep -- '--crate-name probe ' "$log" | grep -q -- '-fuse-ld=bfd' || return 1 ;;
        *) if grep -- '--crate-name probe ' "$log" | grep -q -- '-fuse-ld=bfd'; then return 1; fi ;;
      esac
    fi
}
for mode in default stable target nightly flags host both explicit extra identical missing; do
  for tc in "${order[@]}"; do
    run_case "$tc" "$mode" || { echo "FAIL $tc $mode"; failed=1; }
  done
  order=("${order[1]}" "${order[0]}")
done
# Neither distribution needs a second installed standard library for this fixture.
printf '#![feature(no_core)]\n#![no_core]\n' > src/lib.rs
printf "[target.'cfg(unix)']\nlinker=\"%s/target-cc\"\n" "$PWD" > .cargo/config.toml
for tc in "${order[@]}"; do
  compiler=$(rustup which --toolchain "$tc" rustc)
  RUSTUP_TOOLCHAIN=$(basename "${compiler%/bin/rustc}")
  export RUSTUP_TOOLCHAIN
  export CARGO_TARGET_DIR="$PWD/$tc-multi" TRACE="$PWD/$tc-multi.trace"
  log="$tc-multi.log"
  if RUSTC_BOOTSTRAP=probe __CARGO_TEST_CHANNEL_OVERRIDE_DO_NOT_USE_THIS=nightly \
    cargo build --lib -v --locked --offline -Ztarget-applies-to-host -Zhost-config \
    --target "$triple" --target wasm32-unknown-unknown > "$log" 2>&1 &&
    [[ -s $CARGO_TARGET_DIR/$triple/debug/libprobe.rlib &&
       -s $CARGO_TARGET_DIR/wasm32-unknown-unknown/debug/libprobe.rlib ]] &&
    ! grep -- '--crate-name probe ' "$log" | grep -q -- 'wild-ld'; then
    echo "$tc multi ok"
  else
    echo "FAIL $tc multi"
    failed=1
  fi
done
# Switching ownership changes which flags survive a late explicit linker.
# Clear the parent configuration inherited by the nested project.
: > .cargo/config.toml
mkdir ownership
cp Cargo.toml Cargo.lock ownership/
cd ownership
cat > driver <<'DRIVER'
#!/bin/sh
for arg in "$@"; do
  if [ "$arg" = -fuse-ld=bfd ]; then
    exec cc "$@" -Wl,--defsym=explicit_linker_marker=1
  fi
done
exec cc "$@"
DRIVER
chmod +x driver
mkdir src
echo 'fn main() {}' > src/main.rs
wild=$(rustc +"$candidate" --print sysroot)/lib/rustlib/$triple/bin/wild-ld
for tc in "${order[@]}"; do
  compiler=$(rustup which --toolchain "$tc" rustc)
  RUSTUP_TOOLCHAIN=$(basename "${compiler%/bin/rustc}")
  export RUSTUP_TOOLCHAIN
  export CARGO_TARGET_DIR="$PWD/$tc" TRACE="$PWD/$tc.trace"
  for mode in generated explicit repeat restored; do
    unset RUSTFLAGS
    if [[ $mode == explicit || $mode == repeat ]]; then
      export RUSTFLAGS="-Clinker-features=-lld -Clink-self-contained=-linker -Clink-arg=-B$wild -Clink-arg=-fuse-ld=bfd"
    fi
    log="$tc-$mode.log"
    cargo rustc --locked --offline -v -- "-Clinker=$PWD/driver" > "$log" 2>&1
    if [[ $mode == repeat ]]; then
      grep -q 'Fresh probe' "$log" || exit 1
    fi
    nm "$CARGO_TARGET_DIR/debug/probe" > "$tc-$mode.symbols"
    if grep -q ' explicit_linker_marker$' "$tc-$mode.symbols"; then
      observed=explicit
    else
      observed=generated
    fi
    case $mode in
      explicit|repeat) expected=explicit ;;
      *) expected=generated ;;
    esac
    if [[ $observed != "$expected" ]]; then
      echo "FAIL $tc ownership $mode observed $observed"
      failed=1
    fi
    echo "$tc ownership $mode checked"
  done
done
exit "$failed"
