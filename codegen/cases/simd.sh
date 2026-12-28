#!/bin/bash
# simd.sh: 4,000 small functions with vector intrinsics do the same through us as through LLVM, optimized.
here=$(cd "$(dirname "$0")" && pwd); d=$(mktemp -d); trap 'rm -rf "$d"' EXIT; export RUSTC_BOOTSTRAP=1 RUSTUP_TOOLCHAIN=1.100.0; cd $d
python3 $here/simd.py >a.rs; rustc -Awarnings a.rs -o stock 2>err || { head -40 err; exit 1; }
FILL_LOG=$d/log rustc -Zcodegen-backend=$here/../fill/target/release/libfill.so -Awarnings -Copt-level=3 a.rs -o ours 2>err || { head -40 err; exit 1; }
./stock >stock.txt; ./ours >ours.txt || { echo "WRONG: ends with $?"; exit 1; }
[ -z "$KEEP" ] || { mkdir -p $KEEP; cp a.rs log *.txt $KEEP/; }
if cmp -s stock.txt ours.txt; then echo "same: $(wc -l <ours.txt) lines"; else echo "WRONG: $(diff stock.txt ours.txt | grep -c '^>') lines"; diff stock.txt ours.txt | grep '^>' | awk '{print $2}' | uniq | head -${N:-12} | while read k; do grep "fn f$k(" a.rs; grep "^$k " stock.txt | head -1; grep "^$k " ours.txt | head -1; done; exit 1; fi
