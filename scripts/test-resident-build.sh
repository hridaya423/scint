#!/usr/bin/env bash
# Edit a small program while its finished compiler stays resident, build and run it, and compare every step with stock:
# exit code, messages, output, panic messages, full backtraces and what gdb shows.
# usage: test-resident-build.sh TOOLCHAIN
# Fails if no build was answered from memory, so a toolchain without the feature does not pass.
set -euo pipefail
[[ $# -eq 1 ]] || { echo "usage: $0 TOOLCHAIN" >&2; exit 2; }
candidate=$(rustup which --toolchain "$1" cargo); reference=$(rustup which --toolchain "${STOCK:-1.100.0}" cargo)
root=$(mktemp -d); export SCINT_RESIDENT_LOG=$root/log
trap 'rm -rf "$root"' EXIT
unset CARGO_TARGET_DIR RUSTFLAGS CARGO_ENCODED_RUSTFLAGS RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER
export CARGO_NET_OFFLINE=true CARGO_TERM_COLOR=never SCINT_TARGET_SEED=0 SCINT_SHARED_CACHE=0 SCINT_RESIDENT_BUILD=1
failures=0; answered=0; debugger=$(command -v gdb || true)
fail() { echo "FAIL: $*"; failures=$((failures + 1)); }
hits() { local n; n=$(grep -c '^answered' "$SCINT_RESIDENT_LOG" 2>/dev/null) || true; echo "${n:-0}"; }
settle() { # until the last session listens
    local i
    for ((i = 0; i < 300; i++)); do
        ((i < 60)) || [[ -e $SCINT_RESIDENT_LOG ]] || break
        tail -1 "$SCINT_RESIDENT_LOG" 2>/dev/null | grep -qE '^(ready|serves|warmed|not resident|answered)' && break
        sleep .01 # sleep-ok: waits for another process at most 3 s
    done
    sleep .2 # sleep-ok: the time between two saves
}
clean() { # DIRECTORY: removes what differs between any two builds
    sed -E "s#$1/#OUT/#g; s#[^ \"]*/library/(core|alloc|std)/src/#STD/\\1/#g; s/0x[0-9a-f]+/0x/g; s/\\([0-9]+\\) panicked/(N) panicked/; s/in [0-9.]+s/in T/; s/(process|LWP) [0-9]+/\\1 N/g; s/-[0-9a-f]{16}/-H/g"
}
build() { # DIRECTORY CARGO RESIDENT INCREMENTAL-LINK
    local code=0 a
    PATH=$(dirname "$2"):$PATH CARGO_TARGET_DIR=$root/$1 SCINT_RESIDENT=$3 WILD_INCREMENTAL=$4 timeout -k 10 120 "$2" build >"$1.out" 2>&1 || code=$?
    { echo "exit $code"; cat "$1.out"
      if [[ $code == 0 ]]; then
        for a in run index unwrap nested unwind; do
            code=0; RUST_BACKTRACE=full timeout 20 "$root/$1/debug/app" $a 2>&1 || code=$?; echo "$a: exit $code"
        done
        [[ -z $debugger ]] || timeout 60 "$debugger" -q -nx -batch -ex 'set debuginfod enabled off' -ex 'break app::shape::fails' \
            -ex 'break app::work' -ex 'run index' -ex 'info args' -ex 'info locals' -ex 'next' -ex 'info locals' -ex bt -ex c -ex bt \
            -ex 'info args' -ex 'info line app::shape::last' -ex 'info scope app::work' "$root/$1/debug/app" 2>&1 || true
      fi; } | clean "$root/$1"
}
step() { # NAME hit|miss|any [RESIDENT]
    local before after
    settle; before=$(hits)
    build candidate "$candidate" "${3:-1}" 1 >a; build reference "$reference" 0 0 >b
    cmp -s a b || { fail "$1 differs from stock"; diff a b | head -${LINES_SHOWN:-12}; }
    after=$(hits); answered=$((answered + after - before)); echo "$1: $([[ $after == "$before" ]] && echo "compiled as usual" || echo "answered")"
    [[ $2 != hit || $after != "$before" ]] || { fail "$1 was not answered from memory"; grep -vE '^(ready|serves|warmed|  time)' "$SCINT_RESIDENT_LOG" 2>/dev/null | tail -1 | cut -c1-300 || true; }
    [[ $2 != miss || $after == "$before" ]] || fail "$1 was answered from memory"
}
edit() { sed -i.bak "$1" "${2:-src/main.rs}"; rm -f "${2:-src/main.rs}.bak"; }

mkdir -p "$root/app/src"; cd "$root/app"
printf '[package]\nname = "app"\nversion = "0.1.0"\nedition = "2024"\n[workspace]\n' >Cargo.toml
cat >src/main.rs <<'R'
mod shape;
use std::sync::atomic::{AtomicU32, Ordering};
static CALLS: AtomicU32 = AtomicU32::new(0);
thread_local!(static SEEN: std::cell::Cell<u32> = const { std::cell::Cell::new(3) });
struct Loud(&'static str);
impl Drop for Loud {
    fn drop(&mut self) {
        println!("drop {}", self.0);
    }
}
#[inline(never)]
fn work(list: &[u32], at: usize) -> u32 {
    let factor = 2;
    CALLS.fetch_add(1, Ordering::Relaxed);
    let total: u32 = list.iter().map(|x| x * factor).sum();
    total + list[at]
}
fn generic<T: std::fmt::Debug>(value: T) -> String {
    format!("<{value:?}>")
}
fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let list = vec![1, 2, 3];
    let _loud = Loud("main");
    println!("{} {}", work(&list, 1), generic(7u8));
    println!("{}", shape::describe(&shape::all()));
    println!("{} {}", shape::quick(3), (0..9).map(shape::pick).collect::<String>());
    match mode.as_str() {
        "index" => println!("{}", work(&list, shape::fails(9))),
        "unwrap" => shape::unwraps(None),
        "nested" => { list.iter().for_each(|&x| if x == 3 { let _l = Loud("closure"); panic!("nested {x}") }) }
        "unwind" => println!("{:?}", std::panic::catch_unwind(|| shape::unwraps(None)).is_err()),
        _ => {}
    }
    println!("{} {}", CALLS.load(Ordering::Relaxed), SEEN.get());
}
R
{ cat <<'R'
use std::fmt::Display;
#[inline(always)]
pub fn quick(n: u32) -> u32 { n * 3 }
pub trait Shape { fn area(&self) -> u32; fn name(&self) -> String { "shape".into() } }
pub struct Square(u32);
pub struct Circle(u32);
impl Shape for Square { fn area(&self) -> u32 { self.0 * self.0 } }
impl Shape for Circle {
    fn area(&self) -> u32 { 3 * self.0 * self.0 }
    fn name(&self) -> String { "circle".into() }
}
pub fn all() -> Vec<Box<dyn Shape>> { vec![Box::new(Square(3)), Box::new(Circle(2))] }
pub fn describe(list: &[Box<dyn Shape>]) -> String {
    let mut text = String::new();
    for x in list {
        text += &format!("{} {};", x.name(), x.area());
    }
    text + &last(&many(3))
}
#[inline(never)]
pub fn fails(at: usize) -> usize {
    let far = at + 1;
    far * 2
}
pub fn pick(n: u32) -> String {
    match n {
        0 => "zero".into(), 1 => n.to_string(), 2 => format!("{n:?}"), 3 => "three".to_owned(), 4 => String::new(),
        5 => String::from("5"), 6 => many(n).to_string(), _ => last(&n),
    }
}
pub fn unwraps(value: Option<u32>) {
    let value = value.expect("a value");
    println!("{value}");
}
pub fn last<T: Display>(value: &T) -> String { let text = value.to_string(); text + "!" }
R
  for i in $(seq 40); do printf 'fn part%d(n: u32) -> u32 {\n    let half = n / 2;\n    if n == 1000 { panic!("part %d {half}") }\n    n.checked_add(%d).unwrap()\n}\n' $i $i $i; done
  echo 'pub fn many(n: u32) -> u32 {'; for i in $(seq 40); do echo "    let n = part$i(n);"; done; echo '    n'; echo '}'; } >src/shape.rs

step first miss
edit 's/let factor = 2;/let factor = 5;/'; step 'a constant' hit
edit 's/let factor = 5;/let factor = 4; let more = list.len();/; s/total + list\[at\]/total + list[at] + more as u32/'; step 'a new local' hit
edit 's/^    let factor/    \/\/ longer\n\n    let factor/'; step 'added lines' hit
edit 's/    let far = at + 1;/    let near = at;\n    let far = near + 2;/' src/shape.rs; step 'added lines above 40 functions' hit
edit 's/part 40 {half}/PART 40 {half}/; s/pub fn many(n: u32) -> u32 {/&\n    let n = if n == 77 { 1000 } else { n };/' src/shape.rs; step 'two functions' hit
edit 's/map(|x| x \* factor)/map(|x| { let y = x * factor; y + 1 })/'; step 'a closure' hit
edit 's/    CALLS.fetch_add/    println!("{}", generic([1u64, 2]));\n    CALLS.fetch_add/'; step 'a new instance' hit
edit 's/generic(\[1u64, 2\])/std::collections::BTreeMap::from([(1u8, "a")]).len()/'; step 'new library code' hit
edit 's/    CALLS.fetch_add/    { static OWN: AtomicU32 = AtomicU32::new(4); println!("{}", OWN.fetch_add(1, Ordering::Relaxed)); }\n&/'; step 'a static in a function' any
edit '/static OWN/d'; step 'without the static' any
edit 's/"three"/"THREE"/' src/shape.rs; step 'a jump table' hit
edit 's/n \* 3 }/n * 4 }/' src/shape.rs; step 'an always inlined function' any
edit 's/^pub fn quick/\/\/ moved\n&/' src/shape.rs; step 'a moved always inlined function' any
edit 's/"nested {x}"/"NESTED {x}"/'; step 'the main function' hit
edit 's/    fn area(&self) -> u32 { 3 \*/    fn area(\&self) -> u32 { 4 */' src/shape.rs; step 'a trait method' any
edit 's/        "unwrap" =>/        "other" => println!("{}", added(1)),\n&/'; echo 'fn added(n: u32) -> u32 { n + 1 }' >>src/main.rs; step 'a new function' any
edit 's/fn added(n: u32) -> u32 { n + 1 }/fn added(n: u64) -> u64 { n + 2 }/'; step 'another signature' any
edit 's/let factor = 4;/let factor: u32 = "4";/'; step 'an error' any
edit 's/let factor: u32 = "4";/let factor = 6;/'; step 'its repair' any
edit 's/let factor = 6;/let factor = 7;/'; step 'one more edit' hit
step 'a normal build over it' miss 0
edit 's/let factor = 7;/let factor = 8;/'; step 'a normal edited build' miss 0
step 'back to a session' any
edit 's/let factor = 8;/let factor = 9;/'; step 'an edit after that' any
[[ $answered -gt 0 ]] || fail 'no build was answered from memory'
[[ -n $debugger ]] || echo 'gdb is missing, its output was not compared'
echo "$answered answered, $failures failures"
[[ $failures -eq 0 ]]
