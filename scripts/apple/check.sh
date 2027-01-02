#!/usr/bin/env bash
set -euo pipefail
[[ $(uname -sm) == 'Darwin arm64' && $# == 1 && -f $1 ]]
backend=$1
here=$(cd "$(dirname "$0")" && pwd)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export RUSTC_BOOTSTRAP=1
tc=$(rustc +1.100.0 --print sysroot)
for flag in '' -Zunstable-options; do
    "$tc/bin/rustc" $flag --print cfg >"$scratch/stock"
    "$tc/bin/rustc" $flag "-Zcodegen-backend=$backend" --print cfg >"$scratch/scint"
    diff -u "$scratch/stock" "$scratch/scint"
done
sysctl hw.cpufamily >&2
"$tc/bin/rustc" --print target-cpus | grep 'native *-' >&2
for cpu in generic apple-m{1..5} native; do
    for flag in '' -Zunstable-options; do
        "$tc/bin/rustc" $flag -Ctarget-cpu="$cpu" --print cfg >"$scratch/stock"
        "$tc/bin/rustc" $flag -Ctarget-cpu="$cpu" "-Zcodegen-backend=$backend" --print cfg >"$scratch/scint"
        diff -u "$scratch/stock" "$scratch/scint"
    done
done
for target in aarch64-apple-darwin aarch64-unknown-linux-gnu; do
    for tool in stock scint; do
        flags=(--color=never)
        if [[ $tool == scint ]]; then flags+=("-Zcodegen-backend=$backend"); fi
        "$tc/bin/rustc" "${flags[@]}" --target "$target" --print target-features |
            awk 'NR>1 && !NF {end=1} NR>1 && !end {print $1}' >"$scratch/$tool-features"
    done
    diff -u "$scratch/"{stock,scint}-features
done
cat > "$scratch/first.rs" <<'RS'
use std::sync::atomic::{AtomicU32, Ordering};
static READY: AtomicU32 = AtomicU32::new(0);
extern "C" fn init() { READY.fetch_add(1, Ordering::Relaxed); }
#[used]
#[link_section = "__DATA,__mod_init_func"]
static FIRST: extern "C" fn() = init;
#[used]
#[link_section = "__DATA,__mod_init_func,mod_init_funcs"]
static SECOND: extern "C" fn() = init;

#[used]
static KEEP: u64 = 0x7836_4ccc_352b_e729;

#[inline(never)]
fn weighted(a: u64, b: u64, c: u64) -> u64 {
    a.wrapping_mul(9).wrapping_add(b.wrapping_mul(3)).wrapping_add(c.wrapping_mul(4)) >> 4
}

fn main() {
    assert_eq!(READY.load(Ordering::Relaxed), 2);
    for n in 0..4096u64 {
        let a = std::hint::black_box(n);
        assert_eq!(weighted(a, 15, 6), (9 * n + 69) / 16);
    }
}
RS
cd "$scratch"
"$tc/bin/rustc" "-Zcodegen-backend=$backend" -Ctarget-cpu=native -O -Cembed-bitcode=no first.rs
./first
cat > leaf.rs <<'RS'
#[no_mangle]
pub extern "C" fn add(x: u64, y: u64) -> u64 { x.wrapping_add(y) }
RS
for force in no yes; do
    "$tc/bin/rustc" "-Zcodegen-backend=$backend" -Cforce-frame-pointers="$force" -O -Cembed-bitcode=no --crate-type=lib --emit=obj leaf.rs
    xcrun llvm-objdump --macho --unwind-info leaf.o > unwind
    if [[ $force == no ]]; then
        grep -q '0x02000000' unwind
    else
        grep -q '0x04000000' unwind
    fi
done
"$tc/bin/rustc" "-Zcodegen-backend=$backend" -O -Ccodegen-units=1 -Cembed-bitcode=no --crate-type=lib --emit=obj "$here/folding.rs"
cc -Wall -Werror -O2 folding.o -x c -o folding - <<'C'
#include <stdint.h>
extern uint64_t (*const TABLE[])(uint64_t);
extern uint64_t first(uint64_t), second(uint64_t);
int main(void) {
    for (uint64_t i = 0; i < 4096; ++i) {
        uint64_t n = i * UINT64_C(0xd262c1c1fd04287b);
        uint64_t x = (n << 9) | (n >> 55);
        if (first(n) != (x ^ 0x7eed) || second(n) != (x ^ 0x7eed) ||
            TABLE[0](n) != first(n) || TABLE[1](n) != second(n) || TABLE[2](n) != (x ^ 0x7eee))
            return 1;
    }
}
C
./folding
cat > optimized.rs <<'RS'
#[no_mangle]
#[inline(never)]
pub fn scale(factor: u32) -> u32 {
    let mut product = factor * 3;
    std::hint::black_box(&mut product);
    product + 1
}
fn main() { assert_eq!(scale(std::hint::black_box(7)), 22); }
RS
"$tc/bin/rustc" "-Zcodegen-backend=$backend" -O -g -Ccodegen-units=1 -Cembed-bitcode=no --emit=obj,link optimized.rs
./optimized
xcrun dwarfdump --verify optimized.o
xcrun dwarfdump --debug-info optimized.o > optimized.dwarf
grep -q 'DW_AT_name.*"factor"' optimized.dwarf
grep -A5 'DW_AT_name.*"product"' optimized.dwarf > product.dwarf
grep -q 'DW_AT_location.*DW_OP_fbreg' product.dwarf
cc -Wall -Werror -O2 -c "$here/aggregates.c" -o aggregates.o
for level in 0 3; do
    FILL_LOG="$scratch/log" "$tc/bin/rustc" "-Zcodegen-backend=$backend" -Copt-level=$level -Cembed-bitcode=no first.rs
    ./first
    grep -q $'\tours$' log
    if grep -v $'\tours$' log; then exit 1; fi
    "$tc/bin/rustc" "-Zcodegen-backend=$backend" -Copt-level=$level -Cembed-bitcode=no -Clink-arg=aggregates.o "$here/aggregates.rs"
    ./aggregates
    "$tc/bin/rustc" "-Zcodegen-backend=$backend" -Copt-level=$level -Cembed-bitcode=no "$here/neon.rs"
    ./neon
    "$tc/bin/rustc" "-Zcodegen-backend=$backend" -Copt-level=$level -Cembed-bitcode=no "$here/memory.rs"
    ./memory
    "$tc/bin/rustc" "-Zcodegen-backend=$backend" -Copt-level=$level -Cembed-bitcode=no --edition=2021 "$here/crc.rs"
    ./crc
    "$tc/bin/rustc" "-Zcodegen-backend=$backend" -Copt-level=$level -Cembed-bitcode=no "$here/instructions.rs"
    ./instructions
    "$tc/bin/rustc" -Copt-level=$level "$here/fp16.rs" -o stock-fp16
    "$tc/bin/rustc" -Copt-level=$level "-Zcodegen-backend=$backend" "$here/fp16.rs" -o scint-fp16
    ./stock-fp16 >stock.bin
    ./scint-fp16 >scint.bin
    test -s stock.bin
    cmp stock.bin scint.bin
    for lse in +lse -lse; do
        "$tc/bin/rustc" "-Zcodegen-backend=$backend" -Copt-level=$level -Cembed-bitcode=no \
            -Ctarget-feature="$lse" --edition=2021 "$here/atomics.rs"
        ./atomics
    done
    "$tc/bin/rustc" "-Zcodegen-backend=$backend" -Copt-level=$level -Cembed-bitcode=no --edition=2021 "$here/unsized.rs"
    ./unsized
    rm log
done

# A library must keep its own jump-table policy when the consumer requests the opposite.
cat >switches_main.rs <<'RS'
fn main() {
    for i in (0..=10).chain([u32::MAX]) {
        println!("{} {}", switches::dispatch(i, i.wrapping_mul(86341)), switches::lookup(i));
    }
}
RS
switches="$here/../../codegen/cases/shipped/switches.rs"
"$tc/bin/rustc" --edition 2024 --crate-type rlib "$switches"
"$tc/bin/rustc" --edition 2024 --extern switches=libswitches.rlib switches_main.rs -o reference
./reference > expected
native=("$tc/bin/rustc" "-Zcodegen-backend=$backend" --edition 2024 -O)
for tables in yes no; do
    "${native[@]}" -Cjump-tables="$tables" --crate-type rlib "$switches"
    app=no
    if [[ $tables == no ]]; then app=yes; fi
    for mode in off thin fat; do
        "${native[@]}" -Clto="$mode" -Cjump-tables="$app" --extern switches=libswitches.rlib switches_main.rs -o switches
        ./switches | cmp expected -
        xcrun llvm-objdump -d --disassemble-symbols=_dispatch,_lookup switches > switches.s
        grep -q '<_dispatch>:' switches.s
        grep -q '<_lookup>:' switches.s
        if grep -Eq '[[:space:]]br[[:space:]]+x[0-9]+' switches.s; then test "$tables" = yes; else test "$tables" = no; fi
        if grep -Eq '[[:space:]]ldrh[[:space:]].*\[x[0-9]+, x' switches.s; then test "$tables" = yes; else test "$tables" = no; fi
    done
done
