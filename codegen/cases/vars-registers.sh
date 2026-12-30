#!/usr/bin/env bash
# Inspect every instruction so stale locations after a register write fail the test.
set -euo pipefail
so=$(realpath "$SO")
export RUSTUP_TOOLCHAIN=1.100.0 RUSTC_BOOTSTRAP=1
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
cat >probe.rs <<'RS'
#[unsafe(no_mangle)]
#[inline(never)]
pub fn mix(left: u64, right: u64, long_argument: u64) -> u64 {
    let product = left * right;
    let intermediate = product ^ long_argument;
    let shifted = intermediate << 13;
    shifted + product
}

fn main() {
    let [a, b, c] = std::hint::black_box([13, 37, 71]);
    assert_eq!(mix(a, b, c), 3457505);
}
RS
cat >check.py <<'PY'
import gdb

def run(command):
    gdb.execute(command, to_string=True)

run('set language c')
run('break *mix')
run('set language auto')
run('run')
expected = dict(left=13, right=37, long_argument=71, product=481, intermediate=422, shifted=3457024)
seen = set()
for step in range(64):
    frame = gdb.newest_frame()
    if frame.name() != 'probe::mix':
        break
    block = frame.block()
    while block and not block.is_static:
        for symbol in block:
            if symbol.name in expected and (symbol.is_argument or symbol.is_variable):
                value = symbol.value(frame)
                if not value.is_optimized_out:
                    assert int(value) == expected[symbol.name], (frame.pc(), symbol.name, value)
                    seen.add(symbol.name)
        block = block.superblock
    run('stepi')
assert seen == set(expected), seen
print('GDB verified', len(seen), 'variables across', step, 'instructions')
PY
for version in 4 5; do
    for mode in off unpacked packed; do
        mkdir "$mode-$version"
        cd "$mode-$version"
        FILL_LOG="$PWD/native.log" rustc --edition 2024 -O -Cdebuginfo=2 -Cdwarf-version="$version" -Ccodegen-units=1 \
            -Zcodegen-backend="$so" -Csplit-debuginfo="$mode" --emit=obj,link ../probe.rs
        awk -F '\t' '$3 != "ours" { exit 1 } { n += $2 } END { if (!n) exit 1 }' native.log
        ./probe
        files=(probe.o)
        case "$mode" in
            packed) rm -f ./*.dwo; files+=(probe.dwp) ;;
            unpacked) files+=(./*.dwo) ;;
        esac
        for file in "${files[@]}"; do
            test -s "$file"
            if [[ -n ${DWARFDUMP:-} ]]; then "$DWARFDUMP" --verify "$file"; fi
        done
        timeout 30 gdb -nx -batch -x ../check.py probe
        cd ..
    done
done
