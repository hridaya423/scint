#!/bin/bash
# Usage: scripts/test-own-repeat.sh TOOLCHAIN [ROUNDS=20]
# Own crates compile on several threads until they report something. The repeat that orders
# their messages must change nothing else: compare with stock. Linux x86-64 GNU only.
set -uo pipefail
TC=${1:?toolchain} ROUNDS=${2:-20} STOCK=${STOCK:-1.100.0}
exec python3 -I - "$TC" "$ROUNDS" "$STOCK" <<'PY'
import collections, json, os, pathlib, shutil, subprocess, sys, tempfile

candidate, rounds, stock = sys.argv[1], int(sys.argv[2]), sys.argv[3]
env = {k: v for k, v in os.environ.items() if k == "CARGO_HOME" or not (k.startswith(("CARGO_", "RUSTC", "SCINT_")) or k == "RUSTFLAGS")}
env.update(CARGO_NET_OFFLINE="true", SCINT_TARGET_SEED="0", SCINT_SHARED_CACHE="0", CARGO_TERM_COLOR="never", SCINT_DIAGNOSTIC_REPEAT="1")
root = pathlib.Path(tempfile.mkdtemp())
failed = False


def write(base, files):
    for name, text in files.items():
        path = base / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)


def package(name, deps="", extra=""):
    return f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n{extra}[dependencies]\n{deps}'


def workspace(name, members):
    base = root / name
    write(base, {"Cargo.toml": f'[workspace]\nresolver = "2"\nmembers = {json.dumps(list(members))}\n'})
    for member, (deps, source, extra) in members.items():
        write(base / member, {"Cargo.toml": package(member, "".join(f'{d} = {{ path = "../{d}" }}\n' for d in deps), extra),
                              "src/lib.rs": source})
    return base


def cargo(toolchain, base, *args):
    return subprocess.run(["cargo", "+" + toolchain, *args], cwd=base, env=env, capture_output=True, text=True, errors="replace")


def outcome(toolchain, base, command):
    """Exit status, each package's messages in order, what was compiled, and other output."""
    p = cargo(toolchain, base, command, "--keep-going", "--message-format=json", "--target-dir", "target")
    messages = collections.defaultdict(list)
    for line in p.stdout.splitlines():
        if not line.startswith("{"):
            continue
        record = json.loads(line)
        if record["reason"] == "compiler-message":
            messages[record["package_id"].rsplit("/", 1)[-1]].append(record["message"]["rendered"])
    compiled = sorted(line.split()[1] for line in p.stderr.splitlines() if line.lstrip().startswith(("Compiling", "Checking")))
    other = sorted(line for line in p.stderr.splitlines() if line.startswith("macro says"))
    return p.returncode, dict(messages), compiled, other


def check(label, wrong, total, detail=None):
    global failed
    print(f"{label:44} {wrong}/{total} differ from stock", flush=True)
    if wrong:
        failed = True
        if detail:
            print("  stock:", str(detail[0])[:600], "\n  got:  ", str(detail[1])[:600])


def compare(label, base, command, keep=(0, 1, 3)):
    shutil.rmtree(base / "target", ignore_errors=True)
    want = outcome(stock, base, command)
    wrong, detail = 0, None
    for _ in range(rounds):
        shutil.rmtree(base / "target", ignore_errors=True)
        # The first run starts on several threads, the second on what the first recorded.
        for _ in range(2 if want[0] else 1):
            got = outcome(candidate, base, command)
            if [got[i] for i in keep] != [want[i] for i in keep]:
                wrong, detail = wrong + 1, (want, got)
    check(label, wrong, rounds * (2 if want[0] else 1), detail)


filler = "".join(
    f"pub mod f{i} {{ pub async fn g(x: &u8) -> u8 {{ let h = async |z: u8| z + *x; let k = async move || *x; h(1).await + k().await }} }}\n"
    for i in range(60))
warns = "pub fn w() { let unused_one = 1; let mut unused_mut = 2; unused_mut = 3; }\nfn dead() {}\n"

# 1. Three crates that warn, in a chain.
chain = workspace("chain", {
    "a": ([], warns + "pub fn a() -> u8 { 1 }\n" + filler, ""),
    "b": (["a"], warns + "pub fn b() -> u8 { a::a() }\n" + filler, ""),
    "c": (["b"], warns + "pub fn c() -> u8 { b::b() }\n", "")})
for command in ("check", "build"):
    compare(f"three crates with warnings, {command}", chain, command)

# Functions that are not exported in metadata, so their borrow check comes after it.
plain = "".join(
    f"pub mod p{i} {{ pub fn g(x: u8) -> u8 {{ let mut v = vec![x]; v.push(x); let s: String = v.iter().map(|z| z.to_string()).collect(); s.len() as u8 }} }}\n"
    for i in range(400))

# 2. A crate that fails after its metadata is out: what depends on it must stay silent.
broken = workspace("broken", {
    "a": ([], plain + "pub fn a() -> u8 { 1 }\npub fn bad() { let mut v = vec![1u8]; let r = &v[0]; v.push(2); let _ = r; }\n", ""),
    "b": (["a"], warns + "pub fn b() -> u8 { a::a() }\n", ""),
    "c": (["a"], 'pub fn c() -> u8 { let x: u8 = ""; a::a() + x }\n', ""),
    "d": ([], warns, "")})
for command in ("check", "build"):
    compare(f"dependents of a failing crate, {command}", broken, command, keep=(0, 1))

# 3. Macros with side effects, used by a crate that warns.
macros = r'''use proc_macro::TokenStream;
use std::io::Write;
#[proc_macro]
pub fn append(_: TokenStream) -> TokenStream {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../appended");
    writeln!(std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap(), "x").unwrap();
    TokenStream::new()
}
#[proc_macro]
pub fn once(_: TokenStream) -> TokenStream {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../once");
    match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(_) => TokenStream::new(),
        Err(_) => "compile_error!(\"ran twice\");".parse().unwrap(),
    }
}
#[proc_macro]
pub fn say(_: TokenStream) -> TokenStream {
    eprintln!("macro says hello");
    TokenStream::new()
}
'''
for name in ("append", "once", "say"):
    base = workspace("macro-" + name, {
        "pm": ([], macros, "[lib]\nproc-macro = true\n"),
        "user": (["pm"], f"pm::{name}!();\n" + warns, "")})
    wrong, detail, writes = 0, None, []
    for i in range(rounds):
        for stale in (base / "appended", base / "once"):
            stale.unlink(missing_ok=True)
        shutil.rmtree(base / "target", ignore_errors=True)
        want = outcome(stock, base, "check")
        for stale in (base / "appended", base / "once"):
            stale.unlink(missing_ok=True)
        shutil.rmtree(base / "target", ignore_errors=True)
        got = outcome(candidate, base, "check")
        if (base / "appended").exists():
            writes.append(len((base / "appended").read_text().splitlines()))
        # Order may be the first run's when the second says something else.
        same = got[0] == want[0] and got[3] == want[3] and {k: sorted(v) for k, v in got[1].items()} == {k: sorted(v) for k, v in want[1].items()}
        if not same:
            wrong, detail = wrong + 1, (want, got)
    check(f"macro that {name}s: status, messages, output", wrong, rounds, detail)
    if writes:
        print(f"  the macro ran {sorted(set(writes))} times in one command")

# The setting that turns the repeat off: such a crate starts on one thread and runs macros once.
base = root / "macro-append"
(base / "appended").unlink()
shutil.rmtree(base / "target", ignore_errors=True)
env["SCINT_DIAGNOSTIC_REPEAT"] = "0"
outcome(candidate, base, "check")
env["SCINT_DIAGNOSTIC_REPEAT"] = "1"
runs = len((base / "appended").read_text().splitlines())
check(f"repeat turned off: macro ran {runs} time(s)", int(runs != 1), 1)
marks = len(list((base / "target").rglob("scint-reported")))
check(f"repeat turned off: {marks} marker(s) written", marks, 1)

# 4. Built on several threads, then edited: the same units rebuild as with stock.
def edited(toolchain, command):
    base = workspace("trap-" + toolchain, {
        "a": ([], filler + "pub fn a() -> u8 { 1 }\n", ""),
        "b": (["a"], filler + "pub fn b() -> u8 { a::a() }\n", ""),
        "c": (["b"], "pub fn c() -> u8 { b::b() }\n", "")})
    shutil.rmtree(base / "target", ignore_errors=True)
    outcome(toolchain, base, command)
    steps = []
    for value in (2, 3):
        path = base / "a/src/lib.rs"
        path.write_text(path.read_text().replace(f"pub fn a() -> u8 {{ {value - 1} }}", f"pub fn a() -> u8 {{ {value} }}"))
        steps.append(outcome(toolchain, base, command)[2])
    return steps


for command in ("check", "build"):
    want, wrong, detail = edited(stock, command), 0, None
    for _ in range(rounds):
        got = edited(candidate, command)
        if any(len(g) > len(w) for g, w in zip(got, want)):
            wrong, detail = wrong + 1, (want, got)
    check(f"units compiled after a body edit, {command}", wrong, rounds, detail)

# What a first build saved must still be usable by the next edit.
base = root / ("trap-" + candidate)
for command in ("check", "build"):
    shutil.rmtree(base / "target", ignore_errors=True)
    env.update(RUSTC_BOOTSTRAP="1", RUSTFLAGS="-Zincremental-info")
    cargo(candidate, base, command, "--target-dir", "target")
    path = base / "a/src/lib.rs"
    path.write_text(path.read_text().replace("pub fn a() -> u8 {", f"pub fn edited_{command}() {{}}\npub fn a() -> u8 {{"))
    p = cargo(candidate, base, command, "--target-dir", "target")
    del env["RUSTC_BOOTSTRAP"], env["RUSTFLAGS"]
    discarded = p.stderr.count("completely ignoring cache")
    check(f"saved state dropped by the first edit, {command}", discarded + p.returncode, 1, ("nothing discarded", p.stderr[-600:]))

leftovers = list(root.rglob("scint-repeat*"))
print(f"scratch directories left behind: {len(leftovers)}")
shutil.rmtree(root, ignore_errors=True)
sys.exit(bool(failed or leftovers))
PY
