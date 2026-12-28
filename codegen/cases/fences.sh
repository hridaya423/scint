#!/bin/bash
# fences.sh: a SeqCst store and a SeqCst fence must keep a later load behind an earlier store. Two threads each write one place and read the other's; both may never read the old value.
# Relaxed stores without a fence do show it, which proves that this machine can. Levels 0 and 3.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd); so=${SO:-$here/fill/target/release/libfill.so}; t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0} RUSTC_BOOTSTRAP=1
cat >"$t/f.rs" <<'R'
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering::*, fence};
#[repr(align(128))] struct Far<T>(T);
static X: Far<AtomicU32> = Far(AtomicU32::new(0)); static Y: Far<AtomicU32> = Far(AtomicU32::new(0));
static P: Far<AtomicU8> = Far(AtomicU8::new(0)); static Q: Far<AtomicU8> = Far(AtomicU8::new(0));
static GO: [Far<AtomicU32>; 2] = [const { Far(AtomicU32::new(0)) }; 2]; static R: [Far<AtomicU32>; 2] = [const { Far(AtomicU32::new(0)) }; 2];
#[inline(never)] fn none(a: &AtomicU32, b: &AtomicU32, _: &AtomicU8, _: &AtomicU8) -> u32 { a.store(1, Relaxed); b.load(Relaxed) }
#[inline(never)] fn fenced(a: &AtomicU32, b: &AtomicU32, _: &AtomicU8, _: &AtomicU8) -> u32 { a.store(1, Relaxed); fence(SeqCst); b.load(Relaxed) }
#[inline(never)] fn stored(a: &AtomicU32, b: &AtomicU32, _: &AtomicU8, _: &AtomicU8) -> u32 { a.store(1, SeqCst); b.load(SeqCst) }
#[inline(never)] fn small(_: &AtomicU32, _: &AtomicU32, a: &AtomicU8, b: &AtomicU8) -> u32 { a.store(1, SeqCst); b.load(SeqCst) as u32 }
fn both_old(f: fn(&AtomicU32, &AtomicU32, &AtomicU8, &AtomicU8) -> u32, n: u32) -> u32 {
    let mut seen = 0;
    for k in 0..2 { GO[k].0.store(0, SeqCst); R[k].0.store(0, SeqCst) }
    std::thread::scope(|s| {
        for me in 0..2 { s.spawn(move || for k in 1..=n {
            let mut spins = 0u32; while GO[me].0.load(Acquire) != k { spins += 1; if spins > 20000 { std::thread::yield_now() } }
            let r = if me == 0 { f(&X.0, &Y.0, &P.0, &Q.0) } else { f(&Y.0, &X.0, &Q.0, &P.0) };
            R[me].0.store(k * 2 + r, Release);
        }); }
        for k in 1..=n {
            X.0.store(0, SeqCst); Y.0.store(0, SeqCst); P.0.store(0, SeqCst); Q.0.store(0, SeqCst);
            GO[0].0.store(k, Release); GO[1].0.store(k, Release);
            let r = [0, 1].map(|m| { let mut spins = 0u32; loop { let r = R[m].0.load(Acquire); if r / 2 == k { break r & 1 } spins += 1; if spins > 20000 { std::thread::yield_now() } } });
            seen += (r == [0, 0]) as u32;
        }
    });
    seen
}
fn main() {
    let n = 400_000;
    println!("none {} fenced {} stored {} small {}", both_old(none, n), both_old(fenced, n), both_old(stored, n), both_old(small, n));
}
R
for l in 0 3; do rustc --edition 2021 -Copt-level=$l -Zcodegen-backend="$so" -o "$t/f" "$t/f.rs"; r=$("$t/f"); echo "level $l: $r"
 case "$r" in *" fenced 0 stored 0 small 0") ;; *) echo "fences: a load went ahead"; exit 1;; esac
 case "$r" in "none 0 "*) echo "fences: this machine never showed it, nothing proven"; exit 0;; esac; done
echo "fences: ok"
