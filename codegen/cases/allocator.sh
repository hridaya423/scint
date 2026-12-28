# allocator.sh: the allocator's functions (always ours) against stock's: same symbols, bytes, relocations and unwind table, and programs that use them.
cd "$(dirname "$0")" || exit 1; t=$(mktemp -d); trap 'rm -rf $t' EXIT; export RUSTUP_TOOLCHAIN=1.100.0; so=$(cd .. && pwd)/fill/target/release/libfill.so; bad=0
cat >$t/plain.rs <<'P'
fn main() { let mut v = vec![1u64; 3]; v.extend(0..1000); println!("{}", v.iter().sum::<u64>()); }
P
cat >$t/own.rs <<'P'
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
struct A; static N: AtomicUsize = AtomicUsize::new(0);
unsafe impl GlobalAlloc for A {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 { N.fetch_add(1, Relaxed); unsafe { System.alloc(l) } }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) { unsafe { System.dealloc(p, l) } }
}
#[global_allocator] static G: A = A;
fn main() { let before = N.load(Relaxed); let b = std::hint::black_box(Box::new(5)); assert!(N.load(Relaxed) > before); println!("own {b}"); }
P
cat >$t/none.rs <<'P'
fn main() { let l = std::alloc::Layout::from_size_align(isize::MAX as usize - 63, 64).unwrap(); let p = std::hint::black_box(unsafe { std::alloc::alloc(std::hint::black_box(l)) }); assert!(p.is_null()); std::alloc::handle_alloc_error(l) }
P
cat >$t/lib.rs <<'P'
#[unsafe(no_mangle)] pub extern "C" fn sum(n: u64) -> u64 { (0..n).collect::<Vec<_>>().iter().sum() }
P
printf '#!/bin/sh\nmkdir -p kept; for a; do case $a in *.rcgu.o) cp "$a" kept/;; esac; done; exit 1\n' >$t/keep.sh; chmod +x $t/keep.sh
show() { for o in $1/*.rcgu.o; do nm $o 2>/dev/null | grep -q "no_alloc_shim_is_unstable_v2" && nm $o | grep -q "T .*no_alloc_shim_is_unstable_v2" || continue; objdump -dr $o | sed 1,3d; nm $o | sort -k3; readelf -sW $o | awk '$4!="SECTION" && $4!="FILE" && $8!="" {print $3, $4, $5, $6, $8}' | sort; objdump -Wf $o | sed 1,3d | grep -v DW_CFA_nop | awk '/FDE/ {print $4; next} {print}'; done; }
for f in "-Copt-level=0" "-Copt-level=0 -g" "-Copt-level=3" "-Copt-level=3 -Cpanic=abort" "-Copt-level=0 -Zdefault-visibility=hidden" "-Copt-level=0 -Zdefault-visibility=protected"; do for p in plain own none lib; do
 k=bin; [ $p = lib ] && k=cdylib
 for w in stock ours; do rm -rf $t/$w; mkdir $t/$w; b=; [ $w = ours ] && b=-Zcodegen-backend=$so
  RUSTC_BOOTSTRAP=1 timeout -k 5 60 rustc --edition 2024 --crate-type $k $f $b $t/$p.rs -o $t/$w/out 2>$t/$w.err || { cat $t/$w.err; bad=1; }
  # The objects: linked by nobody, so that they stay.
  (cd $t/$w && RUSTC_BOOTSTRAP=1 timeout -k 5 60 rustc --edition 2024 --crate-type $k $f $b -Clinker=$t/keep.sh $t/$p.rs -o $t/$w/none >/dev/null 2>&1); show $t/$w/kept >$t/$w.txt
  if [ $k = bin ]; then $t/$w/out >$t/$w.out 2>&1; echo "exit $?" >>$t/$w.out; else nm -D --defined-only $t/$w/out | awk '{print $2,$3}' >$t/$w.out; fi; done
 [ -s $t/stock.txt ] || { [ $p = own ] || { echo "no shim found: $p $f"; bad=1; }; }
 cmp -s $t/stock.txt $t/ours.txt && cmp -s $t/stock.out $t/ours.out || { echo "differs: $p $f"; diff $t/stock.txt $t/ours.txt | head -20; diff $t/stock.out $t/ours.out | head; bad=1; }
done; done; [ $bad = 0 ] && echo "allocator: same"; exit $bad
