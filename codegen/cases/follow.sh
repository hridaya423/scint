#!/bin/bash
# The check of the machine code accepts blocks that only jump on behind a switch, and a read behind its slot that never runs, and a switch on a constant; it finds
# a switch whose cases go to the wrong places. Needs the check built in (CHECK=1 bash build.sh); without it, says so and stops.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd); t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; cd "$t"
export RUSTUP_TOOLCHAIN=${RUSTUP_TOOLCHAIN:-1.100.0} RUSTC_BOOTSTRAP=1 FILL_CHECK=1
so=$here/fill/target/release/libfill.so
grep -q "jumps for a case that was already decided" "$so" || { echo "SKIPPED: the check is not built in"; exit 0; }
cat >p.rs <<'R'
use std::hint::black_box as b;
#[derive(Clone, Copy)]
enum V<'a> { A(&'a [u8; 2]), B([u8; 2]), C(&'a [u8; 2]), D }
#[inline(never)] fn led(v: V) -> u8 { let own; let x: &[u8; 2] = match v { V::A(x) => x, V::B(y) => { own = y; &own } V::C(x) => x, V::D => &[1, 9] }; if x[0] == 1 { x[1] } else { 0 } }
#[inline(never)] fn few(x: u64) -> u32 { match x { 3 => 10, 90 => 20, 7_000_000_000 => 30, _ => 40 } }
#[inline(never)] fn many(x: i16, y: u32) -> u32 { match x { -3 => y + 1, -2 => y * 3, -1 => y ^ 5, 0 => y - 7, 1 => y / 3, 2 => y << 3, 3 => y | 64, 4 => !y, 700 => y + 9, 900 => y * 11, _ => y } }
#[inline(never)] fn fill(o: &mut [u32; 3]) -> usize { o[0] = b(4); o[1] = b(5); o[2] = b(6); b(3) }
#[inline(never)] fn behind() -> u32 { let mut o = [0; 3]; let n = fill(&mut o); let mut s = [0u32; 5]; let mut k = 0; for x in &o[..n] { s[k] = x * 3; k += 1; } s.iter().sum() }
#[inline(always)] fn way(x: i32, o: &mut [u32; 5]) { match x { 0 => o[0] += 1, 1 => o[1] += 1, 2 => o[2] += 1, 3 => o[3] += 1, _ => o[4] += 1 } }
#[inline(never)] fn fixed(o: &mut [u32; 5]) { way(1, o); way(3, o); way(3, o); way(-9, o) }
fn main() {
    let (p, q) = ([1u8, 7], [1u8, 8]);
    println!("{} {} {} {}", led(b(V::A(&p))), led(b(V::B(q))), led(b(V::C(&q))), led(b(V::D)));
    println!("{:?}", [3, 4, 90, 91, 7_000_000_000, 7_000_000_001].map(|x| few(b(x))));
    println!("{:?}", [-4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 700, 701, 900, 901].map(|x| many(b(x), b(1000))));
    println!("{}", behind());
    let mut o = [0; 5]; fixed(&mut o); println!("{o:?}");
}
R
rustc -Copt-level=3 p.rs -o stock; ./stock >want
for o in 0 3; do
  rm -f log; FILL_LOG=$t/log rustc -Copt-level=$o -Zcodegen-backend="$so" p.rs -o p; ./p >got; cmp want got || { echo "WRONG result at opt-level $o"; exit 1; }
  ! grep -v ours log || { echo "opt-level $o: refused"; exit 1; }
  for k in 181 182 183 184; do
    rm -f log; FILL_PLANT=$k FILL_LOG=$t/log rustc -Copt-level=$o -Zcodegen-backend="$so" p.rs -o p
    grep -q "wrong machine code" log || { echo "opt-level $o: mistake $k is not found"; exit 1; }
  done
done
echo "cases of switches are followed, 4 mistakes found"
