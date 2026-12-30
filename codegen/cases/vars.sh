# vars.sh: what gdb says about our programs against stock's, at each line of vars/src/main.rs with STOP: where we are, parameters, locals.
# Needs gdb. Addresses are left out, and so are hash seeds.
command -v gdb >/dev/null || { echo "needs gdb: nothing was tested"; exit 1; }
so=$(realpath "${SO:-$(dirname "$0")/../fill/target/release/libfill.so}") || exit 1
cd "$(dirname "$0")/vars" || exit 1; t=${KEEP:-$(mktemp -d)}; [ "$KEEP" ] || trap 'rm -rf "$t"' EXIT; export RUSTUP_TOOLCHAIN=1.100.0; how=$1
etc=$(rustc --print sysroot)/lib/rustlib/etc
cat >$t/script.py <<'P'
import gdb, sys, functools
print = functools.partial(print, flush=True)
def do(c):
    try: print(gdb.execute(c, to_string=True).rstrip())
    except gdb.error as e: print(c, "->", e)
for c in ["pagination off", "width 0", "confirm off", "print pretty on"]: gdb.execute("set " + c)
lines = [k + 1 for k, l in enumerate(open("src/main.rs")) if "// STOP" in l]
for l in lines: do("break main.rs:%d" % l)
for f in ["vars::numbers", "vars::Generic<u16, 3>::last<u16, 3>", "vars::inner::deep::count"]: do("info line " + f)
for y in "Plain Data Wide Only Both Point Tuple Unit Tight Node Large inner::deep::Hidden".split():
    do("ptype vars::" + y); do("print sizeof(vars::%s)" % y)
def names():
    b = gdb.selected_frame().block()
    while b and not b.is_global and not b.is_static:
        for s in sorted({s.name for s in b if s.is_variable and not s.is_argument and s.name}):
            v = next(x for x in b if x.name == s)
            try: print(s, ":", v.type, "=", v.value(gdb.selected_frame()).format_string(symbols=False))
            except gdb.error as e: print(s, "->", e)
        if b.function: break
        b = b.superblock
print("run"); do("run")
for k in range(60):
    if not gdb.selected_inferior().pid: break
    print("== stop", k)
    for c in ["bt 4", "info args"]: do(c)
    names()
    do("up")
    if gdb.selected_frame().name() != "vars::run<vars::wait::{async_fn_env#0}>": do("info args"); names()
    for c in ["print vars::WORDS", "print vars::COUNT", "whatis vars::WORDS"]: do(c)
    if k == 0: do("info source")
    do("continue")
P
export CARGO_PROFILE_DEV_DEBUG=2
CARGO_TARGET_DIR="$t/l" cargo build -q $how || exit 1
FILL_LOG="$t/log" FILL_CHECK=1 RUSTC_BOOTSTRAP=1 CARGO_ENCODED_RUSTFLAGS="-Zcodegen-backend=$so" \
  CARGO_TARGET_DIR="$t/o" timeout -k 5 100 cargo build -q $how || exit 1
awk -F '\t' '$3 != "ours" { exit 1 } { count += $2 } END { if (!count) exit 1 }' "$t/log" || exit 1
see() {
  PYTHONPATH=$etc timeout -k 5 60 gdb -nx -batch -d $etc -iex "add-auto-load-safe-path $etc" -x $t/script.py $1 >$2.raw 2>&1
  sed -E "s/0x[0-9a-f]+/ADDR/g; s/^(Breakpoint [0-9]+ at).*(: file)/\1\2/; s/k[01]: [0-9]+/SEED/; s#$t/[lo]/#DIR/#; s/( and ends at).*/\1/; /^(Producer|Compiled with)/d; s/warning: \(Internal.*//; /^warning: \(Error: pc/,+1d; s/process [0-9]+/process/" $2.raw >$2
}
see $t/l/*/vars $t/a & see $t/o/*/vars $t/b & wait
python3 - $t/a $t/b "${how:-debug}" <<'P'
import sys, re, os
a, b = (open(f).read().split("\n") for f in sys.argv[1:3])
stops = sum(l.startswith("== stop") for l in a)
# Where stock has lost a value and we have it, that is no fault.
lost = lambda x, y: "<optimized out>" in x or (x.startswith("#") and re.sub(r"\w+=(\.\.\.|\"\w*\")", "", x) == re.sub(r"\w+=(\.\.\.|\"\w*\")", "", y))
bad = [(x, y) for x, y in zip(a, b) if x != y and not lost(x, y)]
if len(a) != len(b) or bad or stops < 10:
    print("differs: %d stops, %d and %d lines, %s" % (stops, len(a), len(b), sys.argv[3]))
    for x, y in bad[:int(os.environ.get("LINES_OUT", 15))]: print("  stock:", x, "\n  ours: ", y)
    sys.exit(1)
print("same: %d stops, %d lines, %s" % (stops, len(b), sys.argv[3]))
P
