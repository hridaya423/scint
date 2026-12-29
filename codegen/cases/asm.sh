# asm.sh: our assembler against the system's, for every form it knows. Two encodings of the same instruction count as the same.
cd "$(dirname "$0")" || exit 1; t=$(mktemp -d); trap 'rm -rf $t' EXIT; rustc +1.100.0 --edition 2024 -o $t/a asm/main.rs 2>&1 | grep -E "^error" -A5; [ -x $t/a ] || exit 1
$t/a list >$t/l; $t/a code >$t/c; grep -c . $t/l; paste -d'|' $t/l $t/c | grep unknown && exit 1
norm() { objdump -d -M intel --no-show-raw-insn $1 | perl -ne 's/^ *([0-9a-f]+):\s*// or next; my $a = hex $1; s/^(j\w+)\s+0x([0-9a-f]+).*/"$1 " . (hex($2) - $a)/e; print' | sed 's/ *#.*//; s/\brex //; s/\s\+/ /g'; }
{ echo ".intel_syntax noprefix"; cat $t/l; } >$t/s.s; as $t/s.s -o $t/s.o || exit 1
{ echo; sed 's/\(..\)/0x\1,/g; s/,$//; s/^/.byte /' $t/c; } >$t/o.s; as $t/o.s -o $t/o.o || exit 1
# The order of xchg means nothing.
swap() { awk '/^xchg/ {split($2, a, ","); if (a[1] > a[2]) $2 = a[2] "," a[1]} {print}'; }
norm "$t/s.o" | swap >"$t/1"
norm "$t/o.o" | swap >"$t/2"
if ! cmp -s "$t/1" "$t/2"; then diff "$t/1" "$t/2" | head -20; exit 1; fi
echo "asm: same"
so=${SO:-$(cd .. && pwd)/fill/target/release/libfill.so}
for flags in "-Copt-level=0" "-Copt-level=0 -g" "-Copt-level=0 -Coverflow-checks=off" "-Copt-level=3"; do
    read -ra opts <<<"$flags"
    for arm in stock ours; do
        backend=()
        if [[ $arm == ours ]]; then backend=(-Zcodegen-backend="$so"); fi
        RUSTC_BOOTSTRAP=1 FILL_LOG="$t/log" rustc +1.100.0 --edition 2024 "${opts[@]}" "${backend[@]}" asm/inline.rs -o "$t/$arm" || exit 1
        # The fixture ends with an exit_group syscall and deliberately returns 7.
        rc=0
        "$t/$arm" >"$t/$arm.out" 2>"$t/$arm.err" || rc=$?
        if [[ $rc != 7 ]]; then cat "$t/$arm.err" >&2; exit 1; fi
    done
    [[ $(wc -l <"$t/stock.out") -gt 15 ]] || exit 1
    diff -u "$t/stock.out" "$t/ours.out" || exit 1
    echo "inline $flags: same, $(wc -l <"$t/ours.out") lines, LLVM: $(grep -v ours "$t/log" | cut -f3 | sort | uniq -c | tr -s ' \n' ' ')"
    rm -f "$t/log"
done
