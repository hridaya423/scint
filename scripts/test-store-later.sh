#!/bin/bash
# Results are stored after their compile, by a thread nobody waits for. Whatever happens in between,
# a later build with the store has to give the same files as one without it.
# test-store-later.sh TOOLCHAIN PROJECT (dependencies, several seconds to build)
set -u; tc=$1; t=$(mktemp -d ${TMPDIR:-/tmp}/later.XXXX); bad=0; P=$t/p; H=$t/h; cp -r "$2" "$P"; rm -rf "$P/target"
ok() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1: $2"; bad=$((bad+1)); fi; }
new() { rm -rf "$H" "$P/target"; mkdir -p "$H"; ln -s "$CARGO_HOME/registry" "$H/registry"; }
c() { (cd "$P"; exec env CARGO_HOME="$H" CARGO_NET_OFFLINE=true SCINT_ACTION_TRACE=1 CARGO_INCREMENTAL=0 "${W[@]}" cargo +$tc "$@"); }
again() { rm -rf "$P/target" "$H/scint-shared-cache"; c build 2>"$t/log"; }
files() { (cd "$t"; find p/target h/scint-shared-cache -type f \( -name '*.rlib' -o -name '*.rmeta' -o -name '*.so' -o -perm -100 \) 2>/dev/null | sort | xargs sha256sum); }
names() { (cd "$t"; find p/target h/scint-shared-cache -type f 2>/dev/null | grep -vE '\.lock$|sqlite|/\.ohm|\.timestamp|-gc-' | sort); }
hits() { grep -o 'action cache: [0-9]*' "$t/log" | grep -o '[0-9]*$'; }
left() { perl -e "select undef,undef,undef,1"; ps -eo pid,args | grep "$t" | grep -v grep | wc -l; }
W=(); new; W=(SCINT_ACTION_CACHE=0); c build 2>/dev/null; files > "$t/want"; names > "$t/wantn"; W=()
echo "     $(wc -l < "$t/want") files to compare"
new; c build 2>"$t/first"; files > "$t/got"; names > "$t/gotn"
ok "same files as without the store" "cmp -s $t/want $t/got"; ok "same names" "cmp -s $t/wantn $t/gotn"
again; files > "$t/got"; ok "restored files are the same ($(hits) hits)" "cmp -s $t/want $t/got && [ $(hits) -gt 10 ]"
# two cores and a busy machine: most results wait for a long time
W=(taskset -c 0,1); for i in 1 2 3 4; do taskset -c 0,1 perl -e 'my $e=time+60; 1 while time<$e' & done; busy=$(jobs -p)
new; W=(taskset -c 0,1 env SCINT_ACTION_CACHE=0); c build 2>/dev/null; files > "$t/want2"; W=(taskset -c 0,1); new; c build 2>"$t/first"; ok "busy: $(grep -c 'action stored' "$t/first") of $(grep -c 'action miss' "$t/first") stored" true
again; files > "$t/got"; ok "busy: restored files are the same ($(hits) hits)" "cmp -s $t/want2 $t/got"
new; (c build --keep-going 2>"$t/first") & p=$!
for i in $(seq 1 30); do perl -e 'select undef,undef,undef,.15'; f=$(find "$P/target" "$H/scint-shared-cache" -name '*.rlib' 2>/dev/null | shuf -n1); [ -n "$f" ] || continue
 case $((i%3)) in 0) printf x >> "$f";; 1) cp "$f" "$f.n"; printf y >> "$f.n"; mv "$f.n" "$f";; 2) printf z > "$f.n"; cat "$f" >> "$f.n"; cp -p "$f.n" "$f.m"; cat "$f" "$f.n" > "$f.m"; mv "$f.m" "$f"; rm "$f.n";; esac; done; wait $p
again; files > "$t/got"; ok "outputs changed, replaced or deleted while they waited ($(hits) hits)" "cmp -s $t/want2 $t/got"
kill $busy 2>/dev/null; wait 2>/dev/null; W=()
for s in INT KILL TERM; do for d in .7 1.3 1.9 2.6 3.5; do new; (cd "$P"; exec setsid env CARGO_HOME="$H" CARGO_NET_OFFLINE=true cargo +$tc build) 2>/dev/null & p=$!; perl -e "select undef,undef,undef,$d"; kill -$s -- -$p 2>/dev/null; wait $p 2>/dev/null
 a=$(left); again; files > "$t/got"; sed 's/ .*//' "$t/want" >/dev/null; cmp -s "$t/want" "$t/got" && [ "$a" = 0 ] || { echo "FAIL $s after $d s: $a processes left"; bad=$((bad+1)); }; done; echo "ok   killed with $s at five moments"; done
f=$(find "$P/src" -name lib.rs | head -1); cp "$f" "$t/lib.rs"; echo 'fn broken( {' >> "$f"; new; c build 2>"$t/fail"; ok "a build that fails" "grep -q 'could not compile' $t/fail"; cp "$t/lib.rs" "$f"; again; files > "$t/got"; ok "after it the same files ($(hits) hits)" "cmp -s $t/want $t/got"
echo "// edited while it waits" >> "$f"; new; (c build 2>/dev/null) & p=$!; perl -e 'select undef,undef,undef,3'; for i in 1 2 3 4 5 6 7 8 9; do echo "pub fn e$i() {}" >> "$f"; perl -e 'select undef,undef,undef,.3'; done; wait $p; cp "$t/lib.rs" "$f"; again; files > "$t/got"; ok "source edited during the build ($(hits) hits)" "cmp -s $t/want $t/got"
ok "no temporary files left" "[ $(find "$H/scint-action-cache" -path '*/v1/tmp/*' -type f | wc -l) = 0 ]"; ok "nothing left running" "[ $(left) = 0 ]"
[ -n "${KEEP:-}" ] || rm -rf "$t"; echo "$bad failures"; exit $((bad>0))
