#!/usr/bin/env bash
# Compare joined native units with the serial path and run both against rustc.
set -euo pipefail
so=$(realpath "$SO")
export RUSTUP_TOOLCHAIN=1.100.0 RUSTC_BOOTSTRAP=1
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
cat >probe.rs <<'RS'
#![feature(core_intrinsics, linkage, thread_local)]
#![allow(internal_features)]

#[thread_local]
static INDEX: usize = 5;

unsafe extern "C" {
    #[linkage = "extern_weak"]
    static missing_here: *const u8;
}

#[inline(never)]
fn step<const N: u64>(word: u64) -> u64 {
    if word == u64::MAX {
        core::intrinsics::assert_zero_valid::<std::num::NonZeroU32>();
    }
    let table = std::hint::black_box(b"first repeated constant");
    let mask = std::hint::black_box(&[1u64, 5, 11, 9, 5, 6, 2, 3]);
    let mut low = (word as u32) ^ (N as u32);
    unsafe {
        core::arch::asm!("subl {rhs:e}, {lhs:e}", lhs = inout(reg) low,
                        rhs = in(reg) 7u32, options(att_syntax));
        assert!(missing_here.is_null());
    }
    word.rotate_left(low) ^ mask[INDEX] ^ u64::from(table[low as usize % table.len()]) ^ N
}

type Step = fn(u64) -> u64;
static TABLE: &[Step] = &[
RS
for ((i=0; i<384; i++)); do echo "step::<$i>,"; done >>probe.rs
cat >>probe.rs <<'RS'
];
fn main() {
    let mut value = std::hint::black_box(19);
    for f in std::hint::black_box(TABLE) {
        value = f(value);
    }
    println!("{value}");
}
RS
args=(--edition 2024 -O -Ccodegen-units=1 probe.rs)
rustc "${args[@]}" -o stock
expected=$(./stock)
for mode in off:0 off:1 off:line-tables-only thin:1 fat:1; do
    for jobs in 1 2 4 8; do
        FILL_LOG="$work/log" FILL_CHECK=1 rustc -Zcodegen-backend="$so" -Zthreads="$jobs" "${args[@]}" -Clto="${mode%:*}" -Cdebuginfo="${mode#*:}" -o probe
        test "$(./probe)" = "$expected"
        if ((jobs == 1)); then cp probe serial; else cmp serial probe; fi
    done
done
awk -F '\t' '$3 != "ours" {exit 1} $2 >= 384 {full++} END {if (full < 20) exit 1}' log
echo "Matched serial code and stock output across 20 builds ($expected)"
