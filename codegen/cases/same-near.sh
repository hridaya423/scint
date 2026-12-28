#!/bin/bash
# same-near.sh: functions that are equal but for one thing never share their code. Random bodies (COUNT), with a planted mistake for each
# comparison that the test must find, then random programs (PROGRAMS, from SEED): stock, SAME=0 and with sharing give the same output.
here=$(cd "$(dirname "$0")" && pwd); d=$(mktemp -d); trap 'rm -rf "$d"' EXIT; export RUSTC_BOOTSTRAP=1 RUSTUP_TOOLCHAIN=1.100.0; cd $d; bad=0
rustc --edition 2024 -O -Awarnings --crate-type rlib --crate-name form $here/../form/src/lib.rs -o libform.rlib || exit 1
export LD_LIBRARY_PATH=$(rustc --print sysroot)/lib
bodies() { rustc --edition 2024 -O -Awarnings --extern form=libform.rlib bodies.rs -o bodies$1 2>err$1 || { cat err$1; return 2; }; ./bodies$1 ${SEED:-1} $2 >out$1; }
cp $here/same-near/bodies.rs .; cp $here/../fill/src/same.rs same.rs; cp same.rs right.rs
bodies 0 ${COUNT:-400000}; rc=$?; cat out0; [ $rc = 0 ] || { echo "WRONG: bodies"; bad=1; }
# What each mistake changes ~ into what ~ the kind that must show it.
while IFS='~' read -r from to kind; do
  FROM=$from TO=$to python3 - <<'P' || { echo "WRONG: no place for the mistake: $kind"; bad=1; continue; }
import os,sys
s=open("right.rs").read(); f=os.environ["FROM"]
if s.count(f)!=1: sys.exit(1)
open("same.rs","w").write(s.replace(f,os.environ["TO"]))
P
  bodies 1 40000; rc=$?; [ $rc = 1 ] && grep -q "^$kind: .* [1-9][0-9]* wrongly" out1 && echo "mistake found: $kind" || { echo "WRONG: mistake not found: $kind (rc $rc)"; bad=1; }
done <<'M'
Kind::Int(v) => self.out.extend([2, v as u32])~Kind::Int(_) => self.out.extend([2, 0])~constant
Const::Bits(v) => self.wide(3, v)~Const::Bits(v) => self.wide(3, v as u32 as u64)~wide constant
Sym::Global(g) => self.wide(5, same.get(g as usize).map_or(g, |s| *s as u64))~Sym::Global(_) => self.wide(5, 0)~callee
Sym::Global(g) => self.wide(5, same.get(g as usize).map_or(g, |s| *s as u64))~Sym::Global(_) => self.wide(5, 0)~location
Sym::Global(g) if g == own as u64 =>~Sym::Global(_) => self.out.push(4), Sym::Global(g) if g == own as u64 =>~itself
self.wide(7, size)~{ let _ = size; }~slot size
self.wide(8, align)~{ let _ = align; }~slot alignment
self.out.extend([align, b.needs, ~let _ = align; self.out.extend([b.needs, ~function alignment
self.out.extend([align, b.needs, ~self.out.extend([align, ~needs
if f != form::Fact::default() {~if false {~fact
 | (a.flags as u32) << 24~~argument flag
 | (a.align as u32) << 16~~argument place
s.conv as u32, s.flags as u32~s.conv as u32~signature flag
self.out.push(i.c);~{}~memory
self.out.extend_from_slice(&l[at..k]);~{}~edge
k.cold as u32, ~~cold
M
r="rustc -Zcodegen-backend=$here/../fill/target/release/libfill.so"
one() { python3 $here/same-near/programs.py $1 >p$1.rs; for o in 2 3; do f="-Awarnings --edition 2024 -Copt-level=$o -Ccodegen-units=1 -Cdebuginfo=$(($1 % 3)) p$1.rs"
  rustc $f -o s$1 && SAME=0 $r $f -o n$1 && $r $f -o y$1 || { echo "WRONG: program $1 opt-level $o did not compile"; continue; }
  for w in s n y; do ./$w$1 >$w$1.out 2>$w$1.err || echo "WRONG: program $1 opt-level $o: $w ended with $?"; done
  cmp -s s$1.out y$1.out || echo "WRONG: program $1 opt-level $o differs from stock"; cmp -s n$1.out y$1.out || echo "WRONG: program $1 opt-level $o differs from SAME=0"
  grep -q =1 n$1.err && echo "WRONG: shared with SAME=0"; sed "s/^/ours /" y$1.err; sed "s/^/stock /" s$1.err; rm -f [sny]$1; done; }
s=${SEED:-1}; for k in $(seq $s $((s + ${PROGRAMS:-24} - 1))); do one $k >log$k 2>&1 & while [ $(jobs -rp | wc -l) -ge $(nproc) ]; do wait -n; done; done; wait
cat log* | grep -E '^(ours|stock)' | sort | uniq -c; cat log* | grep -vE '^(ours|stock)' | head -20; grep -q WRONG log* && bad=1
exit $bad
