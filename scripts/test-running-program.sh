#!/bin/bash
# While a program from `cargo run` or `cargo test` runs, no other command on the same
# target may wait unless stock waits too, edits, rebuilds and cleans beside it end as with stock, and
# the program holds none of our locks.
# Usage: test-running-program.sh TOOLCHAIN
set -euo pipefail
toolchain=${1:?usage: $0 TOOLCHAIN}
root=$(rustup run "$toolchain" rustc --print sysroot)
stock=$(rustup run "${STOCK:-1.100.0}" rustc --print sysroot)
work=$(mktemp -d "${TMPDIR:-/tmp}/scint-running.XXXXXX")
# A background check may still be storing its certificate.
trap 'rm -rf "$work" 2>/dev/null || { sleep 2; rm -rf "$work"; }' EXIT
python3 -I - "$work" "$stock" "$root" <<'PYTHON'
import concurrent.futures, fcntl, os, pathlib, re, signal, subprocess, sys, time

work, *roots = sys.argv[1:]
FAILURES = []
SOURCE = '''/// ```
/// if std::env::var_os("LONG").is_some() { app::wait() }
/// ```
pub fn wait() {
    std::fs::write(std::env::var_os("LONG").unwrap(), "x").unwrap();
    std::thread::sleep(std::time::Duration::from_secs(300));
}
#[test] fn long() { if std::env::var_os("LONG").is_some() { wait() } }
#[test] fn quick() {}
'''
STARTS = {
    "run": ["run"], "run again": ["run"], "run --release": ["run", "--release"],
    "test --lib": ["test", "--lib"], "test": ["test"], "test --doc": ["test", "--doc"],
    "test --test it": ["test", "--test", "it"], "bench": ["bench", "--bench", "speed"],
}
COMMANDS = [["build"], ["check"], ["run"], ["test", "quick"], ["doc"], ["build", "--release"],
            ["edit"], ["build"], ["edit"], ["run"], ["edit"], ["test", "quick"], ["edit"], ["check"],
            ["clean", "--doc"], ["clean", "-p", "app"], ["build"], ["clean"], ["build"], ["clean"]]

def one(start, name, root):
    base = pathlib.Path(work, start.replace(" ", "-"), name)
    app = base / "app"
    for directory in ("src", "tests", "benches"):
        (app / directory).mkdir(parents=True)
    (app / "Cargo.toml").write_text('[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n[[bench]]\nname="speed"\nharness=false\n')
    (app / "benches/speed.rs").write_text('fn main(){if std::env::var_os("LONG").is_some(){app::wait()}}')
    (app / "src/lib.rs").write_text(SOURCE)
    (app / "src/main.rs").write_text('fn main(){if std::env::var_os("LONG").is_some(){app::wait()}}')
    (app / "tests/it.rs").write_text('#[test] fn it(){if std::env::var_os("LONG").is_some(){app::wait()}}')
    env = {"PATH": f"{root}/bin:/usr/local/bin:/usr/bin:/bin", "HOME": str(base), "CARGO_HOME": str(base / "cargo"),
           "CARGO_NET_OFFLINE": "true", "SCINT_COMMAND_CERTIFICATE": "explain", "CARGO_TERM_COLOR": "never"}
    cargo = f"{root}/bin/cargo"
    ready = base / "ready"
    hit = None
    if start == "run again":
        for _ in range(4):
            text = subprocess.run([cargo, "run"], cwd=app, env={**env}, capture_output=True, text=True).stderr
            time.sleep(0.5)
        # The value is part of the key, so the long run needs its own certificate.
        for _ in range(4):
            process = subprocess.Popen([cargo, "run"], cwd=app, env={**env, "LONG": str(ready)},
                                       stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, start_new_session=True, text=True)
            wait_for(ready, process)
            os.killpg(process.pid, signal.SIGKILL)
            hit = "scint:" not in process.communicate()[1]
            ready.unlink()
            time.sleep(0.5)
    process = subprocess.Popen([cargo, *STARTS[start]], cwd=app, env={**env, "LONG": str(ready)},
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    wait_for(ready, process)
    held = []
    for path in [app / "target/.ohm-build-lock"]:
        if path.exists():
            with open(path, "r+") as file:
                # The linker's own child can hold a lock for some milliseconds after a build.
                for attempt in range(20):
                    try:
                        fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        break
                    except BlockingIOError:
                        time.sleep(0.05)
                else:
                    held.append(path.name[:8])
    results = []
    for turn, command in enumerate(COMMANDS):
        if command == ["edit"]:
            (app / "src/lib.rs").write_text(SOURCE + f"pub const N: u32 = {turn};\n")
            continue
        begin = time.time()
        try:
            done = subprocess.run([cargo, *command], cwd=app, env=env, capture_output=True, text=True, timeout=15)
            code, blocked = done.returncode, "Blocking" in done.stderr
            if code:
                blocked = done.stderr[-300:]
        except subprocess.TimeoutExpired as error:
            code, blocked = "waits", True
        results.append((" ".join(command), code, blocked, time.time() - begin))
        if process.poll() is not None:
            FAILURES.append(f"{start} {name}: the program ended")
            break
    os.killpg(process.pid, signal.SIGKILL)
    process.wait()
    return results, held, hit

def wait_for(ready, process):
    deadline = time.time() + 60
    while not ready.exists():
        if time.time() > deadline or process.poll() is not None:
            raise Exception("the program did not start")
        time.sleep(0.01)

def pair(start):
    try:
        (stock, _, _), (ours, held, hit) = [one(start, name, root) for name, root in zip("ab", roots)]
    except Exception as error:
        FAILURES.append(f"{start}: {error}")
        return
    bad = [f"{b[0]}: {b[1]} {b[2]} after {b[3]:.1f} s, stock {a[1]} {a[2]} after {a[3]:.1f} s"
           for a, b in zip(stock, ours) if a[1] != b[1] or (a[2] != b[2] and b[3] > a[3] + 0.5)]
    brief = [b[0] for a, b in zip(stock, ours) if b[2] is True and a[2] is False and b[3] <= a[3] + 0.5]
    if start == "run again" and os.path.exists(f"{roots[1]}/libexec/cargo") and not hit:
        bad.append("the program was not started from a certificate")
    if ".ohm-bui" in held:
        bad.append("the target lock is held")
    # `cargo run` becomes the program, which gets no lock of ours, as with stock.
    if start.startswith("run") and held:
        bad.append(f"the program got locks: {held}")
    slowest = max(ours, key=lambda r: r[3])
    print(f"{start}: hit {hit}, held {held}, slowest {slowest[0]} {slowest[3]:.2f} s, stock's slowest {max(r[3] for r in stock):.2f} s, brief lock messages {brief}", flush=True)
    FAILURES.extend(f"{start}: {text}" for text in bad)

with concurrent.futures.ThreadPoolExecutor(8) as pool:
    list(pool.map(pair, STARTS))
for failure in FAILURES:
    print("FAIL", failure)
print(f"{len(FAILURES)} failures")
sys.exit(bool(FAILURES))
PYTHON
