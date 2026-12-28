#!/bin/bash
# neon.sh: faults of the second outside review. Address ranges after --gc-sections (A.1.5), a function's alignment (A.1.6),
# trials that tested nothing (A.1.7), no optimizer at opt-level 0 (A.2.1), more than 65,280 sections (A.4).
export FILL_VARS=1 # what we write for optimized code, although such crates go to LLVM for now
here=$(cd "$(dirname "$0")" && pwd); d=$(mktemp -d); trap 'rm -rf "$d"' EXIT; bad=0; export RUSTC_BOOTSTRAP=1 RUSTUP_TOOLCHAIN=1.100.0; unset OPT
r="rustc -Zcodegen-backend=$here/../fill/target/release/libfill.so"; R=$here/neon
say() { if [ "$2" = "$3" ] || { [ "$1" != "${1#dropped}" ] && [ "$3" -le "$2" ]; }; then echo "same: $1 ($3)"; else echo "WRONG: $1: stock $2, ours $3"; bad=1; fi; }
# Pieces of a unit's address ranges that lie at 0 or 1 and are not empty: what the linker dropped.
errors() { llvm-dwarfdump --debug-info "$1" | awk '/DW_TAG_compile_unit/{u=1} /DW_TAG_/&&!/compile_unit/{u=0} u&&/\[0x000000000000000[01], /{gsub(/[\[),]/,""); if($1!=$2)n++} END{print n+0}'; }
(for v in 4 5; do for o in 0 2; do
  rustc -g -Copt-level=$o -Zdwarf-version=$v $R/ranges.rs -o $d/s$v$o && $r -g -Copt-level=$o -Zdwarf-version=$v $R/ranges.rs -o $d/o$v$o
done; done) 2>$d/err || cat $d/err
for v in 4 5; do for o in 0 2; do say "dropped functions in a unit's ranges, DWARF $v, opt-level $o" "$(errors $d/s$v$o)" "$(errors $d/o$v$o)"; done; done
rustc -Copt-level=2 $R/fn_align.rs -o $d/a 2>/dev/null; $r -Copt-level=2 $R/fn_align.rs -o $d/b 2>/dev/null; say "a function's alignment" "$($d/a)" "$($d/b)"
OPT_LOG=$d/trials $r -Copt-level=2 $R/trial.rs -o $d/t 2>/dev/null
say "trials that made no code, of $(grep -c '^1 ' $d/trials)" 0 "$(awk '$1==1 && $4==0' $d/trials | wc -l)"
OPT_LOG=$d/dev $r $R/fn_align.rs -o $d/c 2>/dev/null; say "functions inlined at opt-level 0" 0 "$(awk '{n+=$7} END{print n+0}' $d/dev)"
{ for i in $(seq 40000); do echo "#[inline(never)] fn f$i(x: u32) -> u32 { x.wrapping_mul($i) ^ S$i.load(std::sync::atomic::Ordering::Relaxed) } static S$i: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new($i);"; done
  echo "fn main() { let all: Vec<fn(u32) -> u32> = vec!["; seq -f 'f%.0f,' 40000; echo "]; println!(\"{}\", all.iter().fold(7, |a, f| f(a))); }"; } >$d/many.rs
rustc -Awarnings -Ccodegen-units=1 $d/many.rs -o $d/m1 & FILL_LOG=$d/log $r -Awarnings -Ccodegen-units=1 -Csave-temps=no $d/many.rs -o $d/m2; wait
say "40,000 functions and variables in one unit" "$($d/m1)" "$($d/m2)"; grep -v ours $d/log
exit $bad
