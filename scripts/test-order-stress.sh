#!/usr/bin/env bash
# Many warnings and errors of different kinds across modules, on several frontend threads:
# messages and exit status must equal stock's every time, human and JSON.
# Usage: test-order-stress.sh TOOLCHAIN [REPEATS] [STOCK]
set -eu
TC=$1 ROUNDS=${2:-50} STOCK=${3:-1.100.0}
here=$(cd "$(dirname "$0")" && pwd)
"$here/who-ran.sh" cargo "+$TC"; STOCK=1 "$here/who-ran.sh" cargo "+$STOCK"
exec python3 -I - "$TC" "$ROUNDS" "$STOCK" <<'PY'
import collections, concurrent.futures, itertools, json, os, pathlib, shutil, subprocess, sys, tempfile
candidate, rounds, stock = sys.argv[1], int(sys.argv[2]), sys.argv[3]
env = {k: v for k, v in os.environ.items() if k == "CARGO_HOME" or not (k.startswith(("CARGO_", "RUSTC", "SCINT_")) or k == "RUSTFLAGS")}
env.update(CARGO_NET_OFFLINE="true", SCINT_TARGET_SEED="0", SCINT_SHARED_CACHE="0", SCINT_DIAGNOSTIC_REPEAT="1", CARGO_TERM_COLOR="never")
MODULES = 24

def warnings(i):
    return f"""use std::fmt::Debug;
pub fn unused_{i}() {{ let a = {i}; let mut b = 0; }}
fn dead_{i}() {{}}
#[allow(dead_code)] fn kept_{i}() -> u32 {{ let BadName = 1; BadName }}
pub fn old_{i}() {{ crate::gone(); }}
pub fn must_{i}() {{ crate::important(); }}
pub fn after_{i}() -> u32 {{ return 1; 2 }}
pub fn generated_{i}() {{ crate::twice!(); crate::twice!(); }}
pub struct S{i} {{ never: u32 }}
"""

ROOT = """#[deprecated] pub fn gone() {}
#[must_use] pub fn important() -> u32 { 0 }
#[macro_export] macro_rules! twice { () => {{ let unused_in_macro = 0; }} }
"""

CASES = {
    "warnings": lambda i: warnings(i),
    "one-warning": lambda i: "pub fn f() { let lonely = 1; }\n" if i == 17 else f"pub fn f() -> u32 {{ {i} }}\n",
    "one-from-macro": lambda i: "pub fn f() { crate::twice!(); }\n" if i == 11 else "pub fn f() {}\n",
    # One macro argument used twice makes two identical warnings, and the second is deduplicated.
    "one-deduplicated": lambda i: "#[deprecated] pub struct Old;\nmacro_rules! both { ($t:ty) => { pub fn a(_: $t) {} pub fn b(_: $t) {} }; }\nboth!(Old);\n" if i == 5 else "pub fn f() {}\n",
    "one-error": lambda i: 'pub fn f() -> u32 { "x" }\n' if i == 9 else f"pub fn f() -> u32 {{ {i} }}\n",
    "type-errors": lambda i: warnings(i) + f'pub fn bad_{i}() -> u32 {{ "x" }}\n',
    "borrow-errors": lambda i: warnings(i) + f"pub fn moved_{i}(v: Vec<u8>) -> usize {{ let w = v; v.len() + w.len() }}\n",
    "resolve-errors": lambda i: warnings(i) + (f"pub fn lost_{i}() {{ missing_{i}(); let x: Missing = 0; }}\n" if i % 5 == 0 else ""),
    "mixed-errors": lambda i: warnings(i) + [
        f'pub fn m_{i}() {{ let x: u8 = 256; }}\n',
        f"pub fn m_{i}(a: &u8) -> &'static u8 {{ a }}\n",
        f"pub struct R{i} {{ r: R{i} }}\n",
        f"pub const C{i}: u8 = 1 - 2;\n"][i % 4],
}

def write(base, case):
    shutil.rmtree(base, ignore_errors=True)
    (base / "src").mkdir(parents=True)
    (base / "Cargo.toml").write_text('[package]\nname = "p"\nversion = "0.1.0"\nedition = "2024"\n[workspace]\n')
    (base / "src/lib.rs").write_text(ROOT + "".join(f"pub mod m{i};\n" for i in range(MODULES)))
    for i in range(MODULES):
        (base / f"src/m{i}.rs").write_text(CASES[case](i))

def run(toolchain, base, command, form, threads):
    shutil.rmtree(base / "target", ignore_errors=True)
    args = ["cargo", "+" + toolchain, command] + (["--message-format=json"] if form == "json" else [])
    extra = {"XDG_CACHE_HOME": str(base / "cache"), **({"SCINT_FRONTEND_THREADS": str(threads)} if threads else {})}
    p = subprocess.run(["timeout", "-k", "5", "120", *args], cwd=base, env=env | extra, capture_output=True, text=True, errors="replace")
    if form == "json":
        out = [json.dumps(m["message"], sort_keys=True) for m in map(json.loads, p.stdout.splitlines()) if m["reason"] == "compiler-message"]
    else:
        out = [l for l in p.stderr.splitlines() if not l.lstrip().startswith(("Blocking ", "Compiling ", "Checking ", "Finished ", "Locking "))]
    return p.returncode, out

top = pathlib.Path(tempfile.mkdtemp(prefix="scint-stress."))
matrix = list(itertools.product(CASES, ("check", "build"), ("human", "json"), (8, 16)))
free = list(range(int(os.environ.get("WORKERS", max(1, os.cpu_count() // 8)))))

def one(entry):
    case, command, form, threads = entry
    n = free.pop()
    try:
        base = top / f"w{n}" / "p"
        write(base, case)
        want = run(stock, base, command, form, 0)
        assert want[1], f"stock printed nothing for {case}"
        times = rounds if command == "check" else max(1, rounds // 5)
        bad = []
        for _ in range(times):
            got = run(candidate, base, command, form, threads)
            if got != want:
                bad.append(got)
        return entry, len(bad), times, want, bad[:1]
    finally:
        free.append(n)

failed = total = 0
with concurrent.futures.ThreadPoolExecutor(len(free)) as pool:
    for (case, command, form, threads), bad, times, want, first in pool.map(one, matrix):
        total += times
        failed += bad
        print(f"{case:15} {command:5} {form:5} {threads:2} threads  {bad}/{times} differ from stock (exit {want[0]}, {len(want[1])} lines)", flush=True)
        if first:
            got = first[0]
            at = next((i for i, (a, b) in enumerate(zip(want[1], got[1])) if a != b), min(len(want[1]), len(got[1])))
            print(f"    exit {got[0]}, {len(got[1])} lines; first difference at {at}\n    stock: {want[1][at:at + 2]}\n    got:   {got[1][at:at + 2]}"[:900])
shutil.rmtree(top, ignore_errors=True)
print(f"{total} runs, {failed} differ")
sys.exit(1 if failed else 0)
PY
