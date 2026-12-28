#!/usr/bin/env bash
# Async functions behave as with stock at every optimization level: values across awaits, drop order at the
# end, at cancellation in each state and at a panic, and the size of every future.
# usage: test-async-release.sh TOOLCHAIN     (STOCK, default 1.100.0; JOBS builds at once, default 4)
set -euo pipefail
[[ $# -eq 1 ]] || { echo "usage: $0 TOOLCHAIN" >&2; exit 2; }
candidate=$1 stock=${STOCK:-1.100.0} jobs=${JOBS:-4}
root=$(mktemp -d); trap 'rm -rf "$root"' EXIT
unset CARGO_TARGET_DIR RUSTFLAGS CARGO_ENCODED_RUSTFLAGS RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER
export CARGO_NET_OFFLINE=true CARGO_TERM_COLOR=never SCINT_TARGET_SEED=0 SCINT_SHARED_CACHE=0
mkdir -p "$root"/{parts,app}/src
cat >"$root/Cargo.toml" <<'X'
[workspace]
members = ["parts", "app"]
resolver = "3"
X
cat >"$root/parts/Cargo.toml" <<'X'
[package]
name = "parts"
version = "0.1.0"
edition = "2024"
[lints.rust]
unexpected_cfgs = "allow"
X
cat >"$root/app/Cargo.toml" <<'X'
[package]
name = "app"
version = "0.1.0"
edition = "2024"
[dependencies]
parts = { path = "../parts" }
X
cat >"$root/parts/src/lib.rs" <<'X'
use std::{cell::RefCell, fmt::Debug, future::Future, marker::PhantomPinned, pin::Pin, task::{Context, Poll}};
thread_local!(static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) });
pub fn log(text: impl Into<String>) { LOG.with(|l| l.borrow_mut().push(text.into())) }
pub fn take() -> String { LOG.with(|l| std::mem::take(&mut *l.borrow_mut())).join(" ") }

pub struct Noisy<T: Debug>(pub &'static str, pub T);
impl<T: Debug> Drop for Noisy<T> { fn drop(&mut self) { log(format!("-{}{:?}", self.0, self.1)) } }

/// Pending `n` times, waking itself each time.
pub struct Yield(pub u32);
impl Future for Yield {
    type Output = u32;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<u32> {
        if self.0 == 0 { return Poll::Ready(7) }
        self.0 -= 1;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

/// Both futures polled in turn; the first one ready wins, the other is dropped with this value.
pub enum Either<A, B> { Left(A), Right(B) }
pub struct Select<A, B>(pub Pin<Box<A>>, pub Pin<Box<B>>);
impl<A: Future, B: Future> Future for Select<A, B> {
    type Output = Either<A::Output, B::Output>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if let Poll::Ready(v) = self.0.as_mut().poll(cx) { return Poll::Ready(Either::Left(v)) }
        self.1.as_mut().poll(cx).map(Either::Right)
    }
}

/// Holds a pointer to itself, so any move after the first poll is visible.
pub struct Own { value: u64, me: *const u64, _pin: PhantomPinned }
impl Own {
    pub fn new(value: u64) -> Self { Own { value, me: std::ptr::null(), _pin: PhantomPinned } }
    pub fn tie(self: Pin<&mut Self>) { unsafe { let s = self.get_unchecked_mut(); s.me = &s.value; } }
    pub fn read(self: Pin<&mut Self>) -> Option<u64> { (self.me == &raw const self.value).then(|| unsafe { *self.me }) }
}

pub async fn keep<T: Clone + Debug>(value: T, times: u32) -> Vec<T> {
    let first = Noisy("first", value.clone());
    let mut all = vec![value.clone()];
    let second = Noisy("second", times);
    for i in 0..times {
        let step = Noisy("step", i);
        Yield(1 + i % 2).await;
        all.push(first.1.clone());
        if step.1 == 2 { continue }
        Yield(0).await;
    }
    Yield(second.1).await;
    all.push(value);
    all
}

pub async fn moved<T: Debug>(value: T, early: bool) -> usize {
    let a = Noisy("a", value);
    #[cfg(not(broken))]
    let b = Noisy("b", 1u8);
    let c = Noisy("c", [2u16; 3]);
    #[cfg(broken)]
    let b = Noisy("b", 1u8);
    if early { drop(a); Yield(1).await; } else { Yield(1).await; let inner = a; Yield(1).await; log(format!("in{:?}", inner.1)); }
    let (x, y) = (b, c);
    Yield(1).await;
    drop(y);
    Yield(1).await;
    x.1 as usize
}

pub async fn call<F: AsyncFn(u32) -> R, R: Debug>(f: F, n: u32) -> Vec<R> {
    let mut out = Vec::new();
    for i in 0..n { out.push(f(i).await); Yield(1).await; }
    out
}

pub async fn fallible<T: Debug>(value: T, fail: bool) -> Result<T, String> {
    let _guard = Noisy("guard", 0);
    let text = String::from("failed");
    Yield(1).await;
    if fail { return Err(text) }
    let _late = Noisy("late", text);
    Yield(1).await;
    Ok(value)
}
X
cat >"$root/app/src/main.rs" <<'X'
use parts::*;
use std::{fmt::Debug, future::Future, mem::size_of_val, panic::{AssertUnwindSafe, catch_unwind}, pin::{Pin, pin},
    sync::{Arc, atomic::{AtomicU32, Ordering::SeqCst}}, task::{Context, Poll, Wake}};

struct Count(AtomicU32);
impl Wake for Count { fn wake(self: Arc<Self>) { self.0.fetch_add(1, SeqCst); } }

/// Runs the future to its end, then again cancelled after 0, 1, 2, ... polls.
fn each<F: Future>(name: &str, make: impl Fn() -> F) where F::Output: Debug {
    println!("{name}: size {}", size_of_val(&make()));
    take();
    let mut stop = u32::MAX;
    loop {
        let wakes = Arc::new(Count(AtomicU32::new(1)));
        let waker = wakes.clone().into();
        let mut cx = Context::from_waker(&waker);
        let mut future = Box::pin(make());
        let mut polls = 0;
        let end = loop {
            if polls == stop { break "cancelled".to_string() }
            assert_eq!(wakes.0.swap(0, SeqCst), 1, "{name}: not woken exactly once");
            polls += 1;
            log(format!("|{polls}"));
            match catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(&mut cx))) {
                Ok(Poll::Ready(v)) => break format!("ready {v:?}"),
                Ok(Poll::Pending) => {}
                Err(_) => {
                    let again = catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(&mut cx).is_ready()));
                    break format!("panicked, again {:?}", again.map_err(|e| e.downcast_ref::<&str>().map(|s| s.to_string()).or(e.downcast_ref::<String>().cloned())))
                }
            }
        };
        log("|drop");
        drop(future);
        println!("  {end} after {polls}: {}", take());
        stop = if stop == u32::MAX { polls } else { stop };
        if stop == 0 { break }
        stop -= 1;
    }
}

async fn nested(n: u32) -> u32 {
    let _outer = Noisy("outer", n);
    let v = keep([n; 2], 2).await;
    let w = moved(String::from("s"), n % 2 == 0).await;
    v.len() as u32 + w as u32 + keep('x', 1).await.len() as u32
}
fn deep(n: u32) -> Pin<Box<dyn Future<Output = u32>>> {
    Box::pin(async move { if n == 0 { return Yield(1).await } let _d = Noisy("deep", n); let r = deep(n - 1).await; Yield(n % 2).await; r + n })
}
async fn boom(at: u32) -> u32 {
    let _a = Noisy("pa", at);
    for i in 0..3 { let _b = Noisy("pb", i); Yield(1).await; let _c = Noisy("pc", i); if i == at { panic!("at {i}") } }
    Yield(1).await
}
async fn borrows() -> (u64, usize) {
    let mut data = [1u64, 2, 3]; let text = String::from("kept"); let held = Noisy("held", 5);
    let sum = async { let mut s = 0; for d in data.iter_mut() { Yield(1).await; *d *= 2; s += *d; } s + held.1 };
    let sum = sum.await;
    let part = &text[1..]; Yield(1).await;
    (sum + data[2], part.len())
}
async fn pinned() -> [Option<u64>; 3] {
    let mut own = pin!(Own::new(41)); own.as_mut().tie(); let _pad = Noisy("pad", 0u8);
    let a = own.as_mut().read(); Yield(1).await; let b = own.as_mut().read(); Yield(2).await; [a, b, own.as_mut().read()]
}
async fn select(left: u32, right: u32) -> String {
    let l = async move { let _l = Noisy("l", left); Yield(left).await; left };
    let r = async move { let _r = Noisy("r", right); Yield(right).await; format!("r{right}") };
    // Both sides wake, so drive them through one counter of our own.
    match Quiet(Select(Box::pin(l), Box::pin(r))).await { Either::Left(v) => format!("left {v}"), Either::Right(v) => v }
}
struct Quiet<F>(F);
impl<F: Future + Unpin> Future for Quiet<F> {
    type Output = F::Output;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let inner = Arc::new(Count(AtomicU32::new(0))); let waker = inner.clone().into();
        let r = Pin::new(&mut self.0).poll(&mut Context::from_waker(&waker));
        if r.is_pending() { assert!(inner.0.load(SeqCst) > 0); cx.waker().wake_by_ref() } r
    }
}
async fn arms(v: Option<Box<u32>>) -> u32 {
    match v { Some(b) if *b > 3 => { Yield(1).await; *b } Some(b) => { let c = Noisy("arm", *b); Yield(2).await; c.1 * 2 } None => Yield(1).await }
}
async fn closures() -> Vec<String> {
    let name = String::from("n"); let seen = std::cell::Cell::new(0);
    let f = async |i: u32| { let _g = Noisy("cl", i); Yield(i).await; seen.set(seen.get() + i); format!("{name}{i}") };
    let mut v = call(&f, 3).await; v.push(seen.get().to_string()); v
}

fn main() {
    std::panic::set_hook(Box::new(|_| {}));
    each("keep string", || keep(String::from("v"), 4));
    each("keep zero", || keep((), 1));
    each("moved early", || moved(vec![1, 2], true));
    each("moved late", || moved(Box::new(3), false));
    each("nested odd", || nested(3));
    each("nested even", || nested(2));
    each("deep", || deep(5));
    for at in 0..4 { each(&format!("boom {at}"), move || boom(at)); }
    each("borrows", borrows);
    each("pinned", pinned);
    each("select left", || select(2, 5));
    each("select right", || select(4, 1));
    each("fallible ok", || fallible([9u128; 4], false));
    each("fallible err", || fallible('e', true));
    for n in [0, 2, 9] { each(&format!("arms {n}"), move || arms((n > 0).then(|| Box::new(n)))); }
    each("closures", closures);
}
X
# output of one build: toolchain, opt level, "1" or "16" units or "fat", name, extra flags
one() {
    local dir=$root/t-$4 lto=false units=$3
    [[ $3 == fat ]] && lto=fat units=1
    (cd "$root" && CARGO_PROFILE_RELEASE_OPT_LEVEL=$2 CARGO_PROFILE_RELEASE_CODEGEN_UNITS=$units CARGO_PROFILE_RELEASE_LTO=$lto \
        RUSTFLAGS=${5:-} CARGO_TARGET_DIR=$dir CARGO_BUILD_JOBS=2 cargo "+$1" build --release) >"$dir.log" 2>&1 ||
        { echo "build failed: $4"; tail -30 "$dir.log"; } >"$dir.out"
    [[ -s $dir.out ]] || "$dir/release/app" >"$dir.out" 2>&1 || echo "exit $?" >>"$dir.out"
    rm -rf "$dir"
}
export -f one; export root
(cd "$root" && cargo "+$stock" generate-lockfile)
{
    for opt in 0 1 3; do for units in 1 16 fat; do
        printf '%s\n' "$stock $opt $units stock-$opt-$units" "$candidate $opt $units new-$opt-$units"
    done; done
    echo "$candidate 3 16 broken --cfg=broken"
} | xargs -P "$jobs" -L1 bash -c 'one "$@"' _
same() { grep -q 'closures: size' "$1" && ! grep -q '^exit' "$1" && cmp -s "$1" "$2"; }
bad=0
for opt in 0 1 3; do for units in 1 16 fat; do
    s=$root/t-stock-$opt-$units.out n=$root/t-new-$opt-$units.out
    same "$s" "$n" || { bad=1; echo "FAIL: opt $opt, units $units"; diff "$s" "$n" | head -12 || true; }
done; done
s=$root/t-stock-3-16.out
# The comparison itself must notice a changed drop order and a changed line.
grep -q 'closures: size' "$root/t-broken.out" || { echo "FAIL: the broken program did not run"; head -20 "$root/t-broken.out"; exit 1; }
if same "$s" "$root/t-broken.out"; then echo "FAIL: a changed drop order went unnoticed"; exit 1; fi
sed '/^moved late/s/size [0-9]*/size 1/' "$s" >"$root/line.out"
if same "$s" "$root/line.out"; then echo "FAIL: a changed line went unnoticed"; exit 1; fi
[[ $bad == 0 ]] || exit 1
echo "PASS: 9 builds, $(grep -c ': size' "$s") futures, $(grep -c ' after ' "$s") runs per build, same as $stock; drop order and line changes are noticed"
