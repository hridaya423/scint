#!/usr/bin/env bash
# What Cargo prints, saves and writes must not depend on the frontend thread count.
# Cases run side by side, a quarter as many as the machine has CPUs (WORKERS overrides);
# each worker has its own workspace and target at paths of equal length.
# usage: test-warning-order.sh TOOLCHAIN [COMPILES] [THREADS]
set -euo pipefail
[[ $# -ge 1 ]] || { echo "usage: $0 TOOLCHAIN [COMPILES] [THREADS]" >&2; exit 2; }
exec python3 -I - "$1" "${2:-200}" "${3:-8}" "${STOCK:-1.100.0}" "${WORKERS:-0}" <<'PY'
import collections, difflib, itertools, json, os, pathlib, re, shutil, subprocess, sys, tempfile, threading
from concurrent.futures import ThreadPoolExecutor

candidate, compiles, threads, stock = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4]
workers = int(sys.argv[5]) or max((os.cpu_count() or 4) // 4, 1)
env = {k: v for k, v in os.environ.items() if k == "CARGO_HOME" or not (k.startswith(("CARGO_", "RUSTC", "SCINT_")) or k == "RUSTFLAGS")}
env.update(CARGO_NET_OFFLINE="true", SCINT_ADAPTIVE_THREADS="0", SCINT_TARGET_SEED="0", SCINT_SHARED_CACHE="0", CARGO_TERM_COLOR="never")

def modules(count, body):
    files = {"src/lib.rs": "".join(f"mod m{i};\n" for i in range(count))}
    files.update({f"src/m{i}.rs": body(i) for i in range(count)})
    return files

dead = lambda i: "".join(f"fn f{i}_{j}() {{}}\nconst C{i}_{j}: u8 = {j};\nstruct S{i}_{j};\n" for j in range(6))
types = lambda i: "".join(
    f'pub fn f{j}() -> u8 {{ let x: u8 = "no"; missing_{j}(x) }}\npub fn g{j}(v: u8) {{ v.nothing(); }}\n' for j in range(6))
members = {
    "dead": dead,
    "lints": lambda i: "".join(
        f"pub fn f{j}(a: u8) {{ let unused{j} = 1; let mut b{j} = a; let _ = b{j}; let BadName{j} = 2; let _ = BadName{j}; }}\n"
        for j in range(8)),
    "types": types,
    "borrows": lambda i: "".join(
        f"pub fn f{j}() {{ let mut v = vec![1]; let a = &v[0]; v.push(2); let _ = *a; }}\n"
        f"pub fn g{j}(s: String) -> usize {{ let t = s; s.len() + t.len() }}\n" for j in range(6)),
    # Queries reach the same items from several modules, so another thread may run one first.
    "shared": lambda i: f"""pub fn f() {{ let x = crate::m{(i + 1) % 12}::g(); let y = 1; }}
pub fn g() -> impl Sized {{ let unused = crate::m{(i + 5) % 12}::C; 0u8 }}
pub const C: u8 = {{ let z = 3; 4 }};
fn dead{i}() {{}}
""",
    # Warnings found while metadata is encoded must still interleave with errors as in stock.
    "mixed": lambda i: f"""pub const C: u8 = {{ let z = 3; 4 }};
pub struct R(pub Option<Box<R>>, pub std::cell::Cell<u8>);
pub fn h(r: R) {{ fn need<T: Sync>(_: T) {{}} need(r); }}
""",
}
dependencies = {
    "broken": types,
    "incompat": lambda i: "".join(
        f"pub mod a{j} {{ macro_rules! m {{ () => {{ 0u8; }} }} pub fn f() -> u8 {{ m!() }} }}\n"
        f'extern "C" {{ pub static VOID{j}: std::convert::Infallible; }}\n' for j in range(4)),
    "warns": dead,
}

def write(root, files):
    for name, text in files.items():
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        (root / name).write_text(text)

def manifest(name, extra=""):
    return f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n{extra}'

def run(tool, args, cwd, env=env):
    """Exit status, then each package's messages in the order they were printed."""
    p = subprocess.run(["cargo", f"+{tool}", *args], cwd=cwd, env=env, capture_output=True, text=True)
    packages = collections.defaultdict(list)
    for line in p.stdout.splitlines():
        d = json.loads(line)
        if d.get("reason") == "compiler-message":
            packages[d["target"]["name"]].append(d["message"]["rendered"])
    return p, (p.returncode, tuple((k, tuple(v)) for k, v in sorted(packages.items())))

def fresh(root):
    shutil.rmtree(root, ignore_errors=True)
    root.mkdir()
    return root

def own_workspace(root):
    ws = root / "ws"
    write(ws, {"Cargo.toml": "[workspace]\nresolver = \"2\"\nmembers = [%s]\n" % ", ".join(f'"{m}"' for m in members)})
    for name, body in members.items():
        write(ws / name, {"Cargo.toml": manifest(name), **modules(12, body)})
    return ws

def consumer(root, name):
    app = root / f"use-{name}"
    write(app, {"Cargo.toml": manifest(f"use-{name}", f'[workspace]\n[dependencies]\n{name} = "0.1.0"\n'),
                "src/lib.rs": "",
                ".cargo/config.toml": '[source.crates-io]\nreplace-with = "v"\n[source.v]\ndirectory = "vendor"\n',
                f"vendor/{name}/.cargo-checksum.json": '{"files":{}}'})
    write(app / "vendor" / name, {"Cargo.toml": manifest(name), **modules(12, dependencies[name])})
    return app

def compare(label, project, extra, count, per_run, report_too, root):
    """A fresh check, then the replay of its saved messages."""
    cwd = own_workspace(root) if project is None else consumer(root, project)
    expected, wrong, notes = None, 0, []
    target = root / "target"
    def saved_report(tool):
        p = subprocess.run(["cargo", f"+{tool}", "report", "future-incompatibilities"], cwd=cwd,
                           env=env | {"CARGO_TARGET_DIR": str(target)}, capture_output=True, text=True)
        return p.stdout.replace(str(root), "ROOT")
    for i in range(-1, count):
        tool = stock if i < 0 else candidate
        shutil.rmtree(target, ignore_errors=True)
        args = ["check", "--keep-going", "--message-format=json", "--target-dir", str(target), *extra]
        got = [run(tool, args, cwd)[1] for _ in range(2)]
        if report_too:
            got.append(saved_report(tool))
        if expected is None:
            expected = got
            assert got[0][1] or report_too, f"{label}: stock printed nothing"
            assert got[0] == got[1], f"{label}: stock's replay differs from its build"
            if report_too:
                assert got[2], f"{label}: stock saved no report"
        else:
            if got != expected and not wrong and os.environ.get("SHOW"):
                for n, (a, b) in enumerate(zip(expected, got)):
                    if a != b:
                        x = json.dumps(a, indent=0).replace("\\n", "\n").splitlines()
                        y = json.dumps(b, indent=0).replace("\\n", "\n").splitlines()
                        notes.append(f"-- {label}, step {n}\n" + "\n".join(list(difflib.unified_diff(x, y, lineterm=""))[:40]))
            wrong += got != expected
    return {"wrong": wrong * per_run, "total": count * per_run, "notes": notes}

def parallel_was_used(root):
    """The dependencies above must really have been compiled in parallel."""
    p = run(candidate, ["check", "-v", "--message-format=json", "--target-dir", str(root / "target")], consumer(root, "warns"))[0]
    used = [int(n) for n in re.findall(r"--crate-name warns .*--scint=threads=(\d+)", p.stderr)]
    return {"used": used}

# A dependency that reports something is compiled twice. Crates that started on the first
# .rmeta must still find that crate afterwards: inc <- mid0..3 <- a binary that uses all.
mids = [f"mid{i}" for i in range(4)]
filler = "".join(
    f"pub mod a{i} {{ pub async fn g(x: &u8) -> u8 {{ let h = async |z: u8| z + *x; let k = async move || *x; h(1).await + k().await }} }}\n"
    for i in range(40))

def diamond(root, name, inc):
    app = root / name
    packages = mids + ["inc", "other"]
    files = {"Cargo.toml": manifest(name, "[workspace]\n[dependencies]\n" + "".join(f'{m} = "0.1.0"\n' for m in packages)),
             "src/main.rs": 'fn main() { println!("{}", inc::fi() + other::f()' + "".join(f" + {m}::f()" for m in mids) + ") }\n",
             ".cargo/config.toml": '[source.crates-io]\nreplace-with = "v"\n[source.v]\ndirectory = "vendor"\n'}
    for member in packages:
        deps = '[dependencies]\ninc = "0.1.0"\n' if member in mids else ""
        files[f"vendor/{member}/.cargo-checksum.json"] = '{"files":{}}'
        files[f"vendor/{member}/Cargo.toml"] = manifest(member, deps)
        files[f"vendor/{member}/src/lib.rs"] = "pub fn f() -> u8 { inc::fi() }\n" if member in mids else "pub fn f() -> u8 { 1 }\n"
    files["vendor/inc/src/lib.rs"] = inc
    write(app, files)
    return app

def leftovers(root):
    return len(list((root / "target").rglob("scint-repeat*")))

def repeated(extra, count, root):
    app = diamond(root, "use-twice", "macro_rules! m { () => { 0u8; } } pub fn fi() -> u8 { m!() }\n" + filler)
    broken, rebuilt, notes = 0, 0, []
    for i in range(count):
        shutil.rmtree(root / "target", ignore_errors=True)
        args = ["build", "--message-format=json", "--target-dir", str(root / "target")]
        p = run(candidate, args, app, env | extra)[0]
        if p.returncode:
            broken += 1
            if broken == 1:
                notes.append("\n".join(l for l in p.stderr.splitlines() if l.startswith("error")))
            continue
        rebuilt += "Compiling" in run(candidate, args, app, env | extra)[0].stderr
    return {"wrong": broken, "total": count, "rebuilt": rebuilt, "notes": notes, "leftovers": leftovers(root)}

def failing_dependency(extra, count, root):
    app = diamond(root, "use-broken", "pub fn fi() -> u8 { 0 }\npub fn bad() { let mut v = vec![1u8]; let r = &v[0]; v.push(2); let _ = r; }\n" + filler)
    write(app, {"vendor/other/src/lib.rs": 'pub fn f() -> u8 { let x: u8 = ""; x }\n'})
    def outcome(toolchain, env):
        args = ["build", "--keep-going", "--target-dir", str(root / "target")]
        p = run(toolchain, args, app, env)[0]
        return p.returncode, sorted(l for l in p.stderr.splitlines() if l.startswith(("error", "warning")))
    want, differ = outcome(stock, env), []
    for i in range(count):
        shutil.rmtree(root / "target", ignore_errors=True)
        differ += [got for got in (outcome(candidate, env | extra), outcome(candidate, env | extra)) if got != want]
    notes = [f"stock: {want} \ngot:   {differ[0]}"] if differ else []
    return {"wrong": len(differ), "total": 2 * count, "notes": notes, "leftovers": leftovers(root)}

def outputs(name, count, root):
    """Outputs of one compiler at 1 and at THREADS threads."""
    src = root / "out" / name
    write(src, modules(12, members.get(name) or dependencies[name]))
    seen = collections.Counter()
    for i in range(-1, count):
        out = src / "o"
        shutil.rmtree(out, ignore_errors=True)
        p = subprocess.run(["rustc", f"+{candidate}", "--edition=2021", f"--crate-name={name}", "--crate-type=lib",
                            "--emit=dep-info,metadata,link", "--error-format=json", "--json=artifacts", "--cap-lints=allow",
                            f"--scint=threads={1 if i < 0 else threads}", "--out-dir", str(out), "src/lib.rs"],
                           cwd=src, env=env, capture_output=True)
        got = (p.returncode, p.stderr) + tuple((f.name, f.read_bytes()) for f in sorted(out.iterdir()))
        if i < 0:
            expected = got
        else:
            seen[tuple(x for x, y in zip(range(len(got)), expected) if got[x] != y)] += 1
    wrong = sum(n for diff, n in seen.items() if diff)
    return {"wrong": wrong, "total": sum(seen.values()), "seen": dict(seen)}

# Each Scint flag Cargo gives a crate whose warnings are shown, alone and together, at one thread.
warnings = lambda i: f"pub const C: u8 = {{ let z = 3; 4 }};\npub fn f() {{ let y = 1; }}\nfn dead{i}() {{}}\npub async fn a(x: u8) {{ let mut w = x; }}\n"
errors = lambda i: (f'pub const D: u8 = "no";\npub fn h(x: std::cell::Cell<u8>) {{ fn need<T: Sync>(_: T) {{}} need(x); }}\n'
                    "pub fn b() { let mut v = vec![1]; let a = &v[0]; v.push(2); let _ = *a; }\n"
                    "pub fn g<const N: u8>() { const { assert!(N > 5) } }\npub fn use_g() { g::<3>() }\n")
cases = {"warnings": warnings, "errors": errors, "both": lambda i: warnings(i) + errors(i)}
def own_flags(root):
    ws, flags = own_workspace(root), set()
    for command in ("check", "build"):
        shutil.rmtree(root / "target", ignore_errors=True)
        p = run(candidate, [command, "-v", "--message-format=json", "--target-dir", str(root / "target"), "-p", "dead"], ws)[0]
        line = next(l for l in p.stderr.splitlines() if "--crate-name dead " in l)
        flags |= set(re.findall(r"--scint[= ](?!threads)([\w=:.-]+)", line))
    # Early metadata reorders messages; a crate runs with it only while a repeat without it
    # provides the order, which the other cases cover.
    return sorted(flags - {"ohm-early-metadata"})

def audit(label, chosen, root):
    for name, body in cases.items():
        write(root / "flags" / name, modules(4, body))
    wrong, total, notes = 0, 0, []
    for name in cases:
        for emit in ("metadata", "link"):
            for form in ("human", "json"):
                for incremental in (False, True):
                    results = []
                    for tool, extra in ((stock, []), (candidate, ["--scint=threads=1", *(f"--scint={f}" for f in chosen)])):
                        out = root / "flags-out"
                        shutil.rmtree(out, ignore_errors=True)
                        args = ["rustc", f"+{tool}", "--edition=2021", "--crate-name=probe", "--crate-type=lib",
                                f"--emit={emit}", f"--error-format={form}", "--out-dir", str(out / "o"), "src/lib.rs", *extra]
                        if incremental:
                            args.append(f"-Cincremental={out / 'inc'}")
                        passes = []
                        for _ in range(2 if incremental else 1):
                            p = subprocess.run(args, cwd=root / "flags" / name, env=env, capture_output=True, text=True)
                            rows = p.stderr if form == "human" else [json.loads(l)["rendered"] for l in p.stderr.splitlines() if l.startswith("{")]
                            passes.append((p.returncode, rows))
                        results.append(passes)
                    assert results[0][0][1], f"stock printed nothing for {name}"
                    total += 1
                    if results[0] != results[1]:
                        wrong += 1
                        if os.environ.get("SHOW"):
                            notes.append(f"  {label}: {name} {emit} {form} incremental={incremental}")
    return {"wrong": wrong, "total": total, "notes": notes}

local = threading.local()
numbers = itertools.count()

def in_worker(top, task, *args):
    if not hasattr(local, "name"):
        local.name = f"w{next(numbers):02}"
    return task(*args, fresh(top / local.name))

def split(total):
    """`total` runs in one share per worker."""
    share, rest = divmod(total, workers)
    return [n for n in (share + (i < rest) for i in range(workers)) if n]

failed = False
with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(workers) as pool:
    top = pathlib.Path(tmp)
    def submit(task, *args):
        return pool.submit(in_worker, top, task, *args)

    def merged(futures):
        results, total = [f.result() for f in futures], collections.Counter()
        for r in results:
            for note in r.get("notes", []):
                print(note)
            total.update({k: v for k, v in r.items() if k in ("wrong", "total", "rebuilt", "leftovers")})
        return total

    def report(label, futures):
        global failed
        r = merged(futures)
        print(f"{label:34} {r['wrong']}/{r['total']} differ from stock", flush=True)
        failed |= bool(r["wrong"]) or bool(r["leftovers"])

    own = max(compiles // len(members), 1)
    jobs = [(label, [submit(compare, label, project, extra, n, per_run, report_too) for n in split(count)])
            for label, project, extra, count, per_run, report_too in [
                ("own crates, build and replay", None, [], own, len(members), False),
                ("own crates, -vv", None, ["-vv"], max(own // 4, 1), len(members), False),
                ("dependency with errors", "broken", [], compiles, 1, False),
                ("dependency, future-incompat", "incompat", [], compiles, 1, True),
                ("dependency warnings, -vv", "warns", ["-vv"], compiles, 1, False)]]
    used = submit(parallel_was_used)
    count = max(compiles // 10, 3)
    # Registry crates get public-api-hash=no, so dependents record the whole crate hash.
    diamonds = [(label, [submit(repeated, extra, n) for n in split(count)],
                 [submit(failing_dependency, extra, n) for n in split(count)])
                for label, extra in (("", {}), (", full crate hashes", {"RUSTFLAGS": "--scint=public-api-hash=no"}))]
    emitted = [(name, [submit(outputs, name, n) for n in split(max(compiles // 5, 1))]) for name in ("dead", "lints", "warns")]
    flags = submit(own_flags).result()
    print("flags for own crates:", " ".join(flags))
    assert flags, "no Scint flags found"
    audits = [(f"flag {label}", [submit(audit, label, chosen)]) for label, chosen in [(f, [f]) for f in flags] + [("all together", flags)]]

    for label, futures in jobs:
        report(label, futures)
    used = used.result()["used"]
    print(f"threads for a dependency: {used}")
    failed |= not used or max(used) < 2
    for label, twice, broke in diamonds:
        r = merged(twice)
        print(f"{'repeated dependency' + label:34} {r['wrong']}/{r['total']} builds fail, {r['rebuilt']} rebuild when unchanged", flush=True)
        failed |= bool(r["wrong"] or r["rebuilt"] or r["leftovers"])
        r = merged(broke)
        print(f"{'failing dependency' + label:34} {r['wrong']}/{r['total']} runs differ from stock", flush=True)
        failed |= bool(r["wrong"] or r["leftovers"])
    stray = sum(f.result()["leftovers"] for _, twice, broke in diamonds for f in twice + broke)
    print(f"scratch directories left behind: {stray}")
    for name, futures in emitted:
        results = [f.result() for f in futures]
        wrong, total = sum(r["wrong"] for r in results), sum(r["total"] for r in results)
        seen = [r["seen"] for r in results if r["wrong"]]
        print(f"{'outputs of ' + name:34} {wrong}/{total} differ from 1 thread {seen if wrong else ''}", flush=True)
        failed |= bool(wrong)
    for label, futures in audits:
        report(label, futures)
sys.exit(1 if failed else 0)
PY
