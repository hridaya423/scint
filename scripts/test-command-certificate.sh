#!/bin/bash
# Compare a toolchain that has command certificates with stock on the same warm
# sequences, and audit the certificate of a traced command.
# STOCK=NAME compares with that toolchain instead, status lines included.
# Usage: test-command-certificate.sh TOOLCHAIN [CASE...]
set -euo pipefail
toolchain=${1:?usage: $0 TOOLCHAIN [CASE...]}
shift
root=$(rustup run "$toolchain" rustc --print sysroot)
[[ -e $root/shim ]] || { echo "NOT RUN $toolchain: the command certificate entry is not in this package"; exit 0; }
stock=$(rustup run "${STOCK:-1.100.0}" rustc --print sysroot)
for name in cargo rustc rustdoc rustup; do
    test "$root/shim/$name" -ef "$root/shim/cargo" || { echo "$toolchain has no shim/$name" >&2; exit 1; }
done
test -x "$root/libexec/cargo" || { echo "$toolchain has no front executable" >&2; exit 1; }
work=$(mktemp -d "${TMPDIR:-/tmp}/scint-certificate.XXXXXX")
cleanup() {
    # Watchers started below this folder still use it, and their overlay folders have no permissions.
    local p
    for p in $(pgrep -x cargo); do
        if tr '\0' '\n' 2>/dev/null <"/proc/$p/environ" | grep -qF "HOME=$work/"; then
            kill "$p" 2>/dev/null || true
            timeout 10 tail --pid="$p" -f /dev/null || true
        fi
    done
    chmod -R u+rwX "$work"
    rm -rf "$work"
}
trap cleanup EXIT
python3 -I - "$work" "$stock" "$root" "$@" <<'PYTHON'
import concurrent.futures, ctypes, fcntl, json, os, pathlib, re, shutil, signal, stat, struct, subprocess, sys, threading, time

work, stock_root, ours_root, *wanted = sys.argv[1:]
FAILURES = []
STRICT = "STOCK" in os.environ
EVERY = "EVERY" in os.environ
# Under load a missing certificate is counted, and only a wrong answer fails.
LOADED, LATE = "LOADED" in os.environ, []
THREAD = threading.local()

def late(text):
    if not LOADED or not re.search(
            "did not use a certificate|never used a certificate|no certificate|no background check|was seen only", text):
        return False
    LATE.append(text)
    print(f"LATE {text}", flush=True)
    return True

class Arm:
    """One disposable copy of a fixture for one Cargo."""
    def __init__(self, case, name, root):
        self.name, self.root = name, root
        self.base = pathlib.Path(work, case, name)
        self.home = self.base / "home"
        self.app = self.base / "x" / "app"
        self.app.mkdir(parents=True, exist_ok=True)
        self.home.mkdir(exist_ok=True)
        self.env = {
            "PATH": f"{root}/bin:/usr/local/bin:/usr/bin:/bin", "HOME": str(self.home),
            "CARGO_HOME": str(self.home / ".cargo"), "CARGO_NET_OFFLINE": "true",
            "SCINT_COMMAND_CERTIFICATE": "explain", **dict(x.split("=", 1) for x in os.environ.get("EXTRA", "").split(",") if x),
        }

    def start(self, *args, cwd=None, program=None, **env):
        full = {**self.env, **{k: v for k, v in env.items() if v is not None}}
        return subprocess.Popen(
            [program or f"{self.root}/bin/cargo", *args], cwd=cwd or self.app, env=full,
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)

    def finish(self, process):
        out, err = process.communicate(timeout=120)
        lines = err.decode().splitlines(True)
        notes = [l[7:].strip() for l in lines if l.startswith("scint: ")]
        err = "".join(l for l in lines if not l.startswith("scint: "))
        return process.returncode, self.plain(out.decode()), self.plain(err), notes

    def stored(self):
        store = self.home / ".cargo/.scint/commands"
        found = {}
        for path in store.iterdir() if store.exists() else ():
            try:
                found[path.name] = path.read_bytes()
            except FileNotFoundError:
                pass
        return found

    def plain(self, text):
        text = text.replace(str(self.base), "BASE").replace(self.root, "ROOT")
        text = re.sub(r"\b\d{8}T\d{9}Z", "TIME", text)
        text = re.sub(r"\b(\d+m )?\d+\.\d\ds\b", "TIME", text)
        text = re.sub(r"[0-9a-f]{16}", "HASH", text)
        text = re.sub(r"\[\d+(,\d+){9,}\]", "BYTES", text)
        text = re.sub(r"\d+ms\b", "TIME", text)
        # This toolchain keeps workspace units one level deeper than upstream.
        text = text.replace("/build/workspaces/HASH/v2-HASH/", "/build/")
        text = re.sub(r"/proc/\d+/", "/proc/ID/", text)
        text = re.sub(r"\(\d+\) panicked", "(ID) panicked", text)
        text = text.replace("warning: build failed, waiting for other jobs to finish...\n", "")
        return text

class Case:
    def __init__(self, name):
        self.name = name
        self.stock, self.ours = Arm(name, "a", stock_root), Arm(name, "b", ours_root)
        self.arms = [self.stock, self.ours]
        for arm in self.arms:
            self.package(arm.app)

    def package(self, path, extra=""):
        (path / "src").mkdir(parents=True, exist_ok=True)
        (path / "Cargo.toml").write_text(
            f'[package]\nname="{path.name}"\nversion="0.1.0"\nedition="2021"\n{extra}')
        (path / "src/main.rs").write_text('fn main(){println!("A")}\n')

    def each(self, action):
        for arm in self.arms:
            action(arm.app)

    def write(self, name, text):
        def action(app):
            path = app / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
        self.each(action)

    def check(self, ok, text):
        if not ok and late(f"{self.name}: {text}"):
            return
        if not ok:
            FAILURES.append(f"{self.name}: {text}")
            print(f"FAIL {self.name}: {text}", flush=True)

    def run(self, *args, hit=None, code=None, out=None, err=None, **env):
        """Both arms must agree. `hit` states whether a certificate was used."""
        before = self.ours.stored() if hit else {}
        started = [arm.start(*args, **env) for arm in self.arms]
        a, b = [arm.finish(p) for arm, p in zip(self.arms, started)]
        label = " ".join(args)
        self.check(a[0] == b[0], f"`{label}` exits {b[0]}, stock {a[0]}\n{b[2]}")
        self.check(a[1] == b[1], f"`{label}` stdout\n--- stock\n{a[1]}--- ours\n{b[1]}")
        self.check(self.order(a[2]) == self.order(b[2]), f"`{label}` stderr\n--- stock\n{a[2]}--- ours\n{b[2]}")
        used = b[0] == 0 and not b[3]
        if hit is not None:
            self.check(used == hit, f"`{label}` {'used' if used else 'did not use'} a certificate {b[3]}")
            if hit and not used:
                print(f"miss reason: {changed_entries(before, self.ours.stored())}", flush=True)
        if code is not None:
            self.check(b[0] == code, f"`{label}` exits {b[0]}, expected {code}")
        for want, text in ((out, b[1]), (err, b[2])):
            if want is not None:
                self.check(want in text, f"`{label}` lacks {want!r}\n{text}")
        return b

    @staticmethod
    def order(text):
        # Concurrent units report in either order.
        # A detached linker of the previous command may still hold its lock.
        lines = sorted(l for l in text.splitlines() if not l.startswith("    Blocking "))
        if STRICT:
            return lines
        # Work that this toolchain reuses is not announced, with or without
        # certificates, and it repeats configuration warnings less predictably.
        return sorted({l for l in lines if not re.match(
            r" *(Compiling|Checking|Fresh|Dirty|Documenting|Removed) | *Running `[^`]*\brustc ", l)})

    def warm(self, *args, **env):
        """Repeat until the command hits. The first hit is at the latest the fourth run."""
        for _ in range(4):
            time.sleep(0.05)
            if self.run(*args, **env)[3] == []:
                return
        self.check(False, f"`{' '.join(args)}` never used a certificate")

def settle(seconds=0.05):
    time.sleep(seconds)
    # The checks run at idle priority. A miss after they ended is one they declined.
    if LOADED or seconds >= 1:
        drain()

def drain():
    end = time.time() + 12
    quiet = 0
    while time.time() < end and quiet < 3:
        quiet = 0 if checks(starting=True) else quiet + 1
        time.sleep(0.01)

def checks(starting=False):
    """The background checks of this thread's case, and orphans that are about to become one."""
    found = []
    for task in pathlib.Path("/proc/self/task").iterdir():
        try:
            for child in (task / "children").read_text().split():
                env = pathlib.Path(f"/proc/{child}/environ").read_bytes()
                name = pathlib.Path(f"/proc/{child}/comm").read_text().strip()
                mark = b"SCINT_CERTIFY=" in env or starting and name == "cargo"
                if mark and f"{THREAD.base}/".encode() in env:
                    found.append(int(child))
        except OSError:
            pass
    return found

def basic(case):
    for args in (["build"], ["check"], ["test", "--no-run"], ["metadata", "--format-version=1"],
                 ["tree"], ["doc"], ["run", "--", "x y", ""], ["build", "--message-format=json"],
                 ["build", "-q"], ["check", "-v"], ["check", "-vv"], ["build", "--release"]):
        case.warm(*args)
        case.run(*args, hit=True, code=0)

def edits(case):
    main = "src/main.rs"
    case.warm("run")
    case.write(main, 'fn main(){println!("B")}\n')
    case.run("run", hit=False, out="B")
    case.warm("run")
    def same_time(app):
        # The size and both settable times stay as they were.
        path = app / main
        old = path.stat()
        path.write_text('fn main(){println!("C")}\n')
        os.utime(path, ns=(old.st_atime_ns, old.st_mtime_ns))
    same_time(case.ours.app)
    code, out, *_ , notes = case.ours.finish(case.ours.start("run"))
    case.check(notes != [], "a same-size edit with a restored time used the certificate")
    case.each(lambda app: os.utime(app / main))
    case.write(main, 'fn main(){println!("C")}\n')
    case.run("run", hit=False, out="C")
    case.write(main, "fn main(){ let x: u8 = \"\"; }\n")
    case.run("run", code=101, err="E0308")
    case.run("run", code=101, err="E0308")
    case.write(main, 'fn main(){println!("D")}\n')
    case.run("run", hit=False, out="D")
    case.warm("run")
    case.run("run", hit=True, out="D")
    case.each(lambda app: (app / main).unlink())
    case.run("run", code=101)

def targets_202a(case):
    case.warm("check")
    case.write("src/bin/new.rs", 'compile_error!("new bin");')
    case.run("check", code=101, err="new bin")
    case.each(lambda app: shutil.rmtree(app / "src/bin"))
    case.warm("check")
    case.write("src/m/mod.rs", "")
    case.write("src/main.rs", "mod m; fn main(){}")
    case.warm("check")
    case.write("src/m.rs", "")
    settle()
    case.each(lambda app: os.utime(app / "src/main.rs"))
    case.run("check", code=101, err="E0761")
    case.each(lambda app: (app / "src/m.rs").unlink())
    case.run("check", code=0)
    case.warm("check")
    for name in ("tests/t.rs", "examples/e.rs", "benches/b.rs", "build.rs"):
        case.warm("test", "--no-run")
        case.write(name, 'compile_error!("found it");')
        case.run("test", "--no-run") if name.startswith("benches") else \
            case.run("test", "--no-run", code=101, err="found it")
        case.each(lambda app: (app / name).unlink())

def includes_202b(case):
    for macro, name in (("include_str", "v"), ("include_bytes", "v w")):
        case.write("src/main.rs", f'fn main(){{println!("{{:?}}",({macro}!("../p/{name}"),option_env!("OPT")))}}')
        def layout(app):
            for directory, text in (("one", "A"), ("two", "B")):
                (app.parent / directory).mkdir(exist_ok=True)
                (app.parent / directory / name).write_text(text)
                os.utime(app.parent / directory / name, (1.6e9, 1.6e9))
            if (app / "p").is_symlink():
                (app / "p").unlink()
            (app / "p").symlink_to("../one")
        case.each(layout)
        case.warm("run")
        def retarget(app):
            (app / "p").unlink()
            (app / "p").symlink_to("../two")
        case.each(retarget)
        code, *_, notes = case.ours.finish(case.ours.start("run"))
        case.check(notes != [], "a retargeted link used the certificate")
        case.each(lambda app: os.utime(app / "src/main.rs"))
        case.run("run", hit=False, out='B' if macro == "include_str" else "66")
        case.warm("run")
        case.run("run", OPT="", hit=False, out='Some("")')
        case.run("run", OPT="x", hit=False, out='Some("x")')
        case.run("run", out="None")
        case.each(lambda app: (app.parent / "two" / name).unlink())
        case.run("run", code=101)

def config_202c(case):
    case.write("src/main.rs", '#[cfg(blocked)] compile_error!("blocked");\nfn main(){}')
    case.write(".cargo/config.toml", 'include=[{path="opt.toml",optional=true}]')
    case.warm("check")
    case.write(".cargo/opt.toml", 'include=["nested.toml"]')
    case.run("check", code=101)
    case.write(".cargo/nested.toml", '[build]\nrustflags=["--cfg","blocked"]')
    case.run("check", code=101, err="blocked")
    case.write(".cargo/nested.toml", 'include=["opt.toml"]')
    case.run("check", code=101)
    case.each(lambda app: shutil.rmtree(app / ".cargo"))
    case.warm("check")
    case.write("../.cargo/config.toml", "malformed = [")
    case.run("check", code=101)
    case.each(lambda app: shutil.rmtree(app.parent / ".cargo"))
    case.warm("check")
    case.write(".cargo/config", "malformed = [")
    case.run("check", code=101)
    case.each(lambda app: shutil.rmtree(app / ".cargo"))
    case.write("override.toml", "")
    override = ("--config", 'include=["override.toml"]', "check")
    case.warm(*override)
    case.write("override.toml", '[build]\nrustflags=["--cfg","blocked"]')
    case.run(*override, code=101, err="blocked")
    case.warm("check")
    case.each(lambda app: (app.parents[1] / "home/.cargo/config.toml").write_text("[build]\njobs='x'\n"))
    case.run("check", code=101)

def outputs_202d(case):
    case.warm("build")
    case.each(lambda app: (app / "target/debug/app").unlink())
    case.run("build", hit=False)
    case.each(lambda app: subprocess.run([app / "target/debug/app"], check=True, stdout=subprocess.DEVNULL))
    case.write(".cargo/config.toml", '[build]\ntarget-dir="dist"\nbuild-dir="{workspace-root}/obj/{workspace-path-hash}"')
    case.warm("build")
    case.each(lambda app: (app / "dist/debug/app").unlink())
    case.run("build", hit=False)
    for arm in case.arms:
        case.check((arm.app / "dist/debug/app").is_file(), f"{arm.name} did not restore the output")
    case.warm("build")
    case.run("clean", "-p", "app")
    case.run("build", hit=False)
    case.warm("build")
    case.run("build", CARGO_BUILD_BUILD_DIR="{bad}", code=101)
    case.write(".cargo/config.toml", '[build]\ntarget-dir="dist"\nbuild-dir="{cargo-cache-home}/obj/{workspace-path-hash}"')
    case.warm("build")
    def second_home(arm):
        arm.env["CARGO_HOME"] = str(arm.base / "home/second")
    for arm in case.arms:
        second_home(arm)
    case.run("build", hit=False)
    # A stored result may stand in for the compiler, but it must be this program.
    for text in ("", 'fn main(){println!("second")}\n'):
        if text:
            case.write("src/main.rs", text)
            case.run("build", hit=False)
        shown = [subprocess.run([arm.app / "dist/debug/app"], capture_output=True, check=True).stdout for arm in case.arms]
        case.check(shown[0] == shown[1] and (not text or shown[0] == b"second\n"), f"the programs differ: {shown}")

def export_202e(case):
    case.warm("build")
    case.run("build", "--artifact-dir", "export", code=101)
    case.write(".cargo/config.toml", '[build]\nartifact-dir="export"')
    case.run("build", hit=False)

def wrappers_202f(case):
    def forward(arm):
        path = arm.base / "wrap"
        path.write_text('#!/bin/sh\necho "$*" >>"$LOG"\nexec "$@"\n')
        path.chmod(0o755)
        return path
    for variables in (["RUSTC_WRAPPER"], ["RUSTC_WORKSPACE_WRAPPER"], ["RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"]):
        for arm in case.arms:
            wrapper = forward(arm)
            arm.env = {k: v for k, v in arm.env.items() if not k.startswith("RUSTC")}
            arm.env.update({v: str(wrapper) for v in variables}, LOG=str(arm.base / "log"))
        case.warm("check")
        before = (case.ours.base / "log").read_text()
        case.run("check", hit=True)
        case.check(before == (case.ours.base / "log").read_text(), "a hit called the wrapper")
        for arm in case.arms:
            (arm.base / "wrap").write_text(
                '#!/bin/sh\ncase "$*" in *"--crate-name app"*) exit 42;; esac\nexec "$@"\n')
            os.utime(arm.app / "src/main.rs")
        case.run("check", code=101)
        case.run("check", code=0, hit=False, RUSTC_WRAPPER="", RUSTC_WORKSPACE_WRAPPER="")
        case.write("src/main.rs", f'fn main(){{println!("{len(variables)}{variables[0]}")}}\n')
    for arm in case.arms:
        arm.env = {k: v for k, v in arm.env.items() if not k.startswith("RUSTC")}
        (arm.base / "first").mkdir()
        arm.env["PATH"] = f"{arm.base}/first:{arm.env['PATH']}"
    case.warm("check")
    for arm in case.arms:
        (arm.base / "first/rustc").write_text("#!/bin/sh\nexit 9\n")
        (arm.base / "first/rustc").chmod(0o755)
    case.run("check", code=101)

def processes_202g(case):
    case.write("build.rs", '''fn main(){println!("cargo::rerun-if-env-changed=X");
if std::env::var("X").as_deref()==Ok("B"){std::fs::write("../ready","").unwrap();std::fs::read("../release").unwrap();}}''')
    case.write("src/main.rs", 'fn main(){println!("{:?}",option_env!("X"))}\n')
    case.warm("build", X="A")
    for second in (["build"], ["clean", "-p", "app"]):
        for arm in case.arms:
            gate = arm.app.parent / "release"
            ready = arm.app.parent / "ready"
            ready.unlink(missing_ok=True)
            os.mkfifo(gate)
            first = arm.start("build", X="B")
            deadline = time.time() + 30
            while not ready.exists() and time.time() < deadline:
                time.sleep(0.01)
            case.check(ready.exists(), f"{arm.name}: the script never started")
            waiting = arm.start(*second, X="A")
            blocked = lambda: any("->" in line and f" {waiting.pid} " in line
                                  for line in pathlib.Path("/proc/locks").read_text().splitlines())
            while waiting.poll() is None and not blocked() and time.time() < deadline:
                time.sleep(0.01)
            time.sleep(0.3)
            case.check(waiting.poll() is None, f"{arm.name}: `{second[0]}` did not wait for the build")
            gate.write_text("x")
            for process in (first, waiting):
                code, _, err, _ = arm.finish(process)
                case.check(code == 0, f"{arm.name}: exits {code}\n{err}")
                if process is waiting:
                    case.check("Blocking waiting for file lock" in err, f"{arm.name}: did not report the wait\n{err}")
            gate.unlink()
            if second[0] == "build":
                shown = subprocess.run([arm.app / "target/debug/app"], capture_output=True, text=True).stdout
                case.check(shown == 'Some("A")\n', f"{arm.name}: shows {shown}")
            else:
                case.check(not (arm.app / "target/debug/app").exists(), f"{arm.name}: clean left the output")
        case.run("build", X="A")
        case.warm("build", X="A")
    ours = case.ours
    # A build that ends before the signal may leave a valid certificate.
    for delay in (0.05, 0.03, 0.02, 0.01, 0.005, 0.002):
        case.each(lambda app: os.utime(app / "src/main.rs"))
        killed = ours.start("build", X="A")
        time.sleep(delay)
        killed.send_signal(signal.SIGKILL)
        killed.communicate()
        if killed.returncode:
            break
    case.check(killed.returncode, "every build ended before it could be killed")
    case.run("build", X="A", hit=False)

def effects_202h(case):
    case.write("src/main.rs", 'fn main(){}\n#[test] fn t(){assert!(!std::path::Path::new("../fail").exists())}\n')
    for _ in range(3):
        case.run("test", code=0, hit=False)
        settle()
    case.write("../fail", "")
    case.run("test", code=101)
    case.each(lambda app: (app.parent / "fail").unlink())
    case.write("src/main.rs", "fn main(){let unused=1;}\n")
    case.warm("check", "--message-format=json")
    result = case.run("check", "--message-format=json", hit=True)
    messages = [json.loads(line) for line in result[1].splitlines()]
    case.check([m["reason"] for m in messages] == ["compiler-message", "compiler-artifact", "build-finished"],
               "the JSON stream changed")
    case.check(messages[1]["fresh"], "the artifact is not fresh")
    case.warm("check")
    case.run("check", hit=True, err="unused variable")
    for _ in range(3):
        case.run("check", "--timings", hit=False)
        settle()
    case.warm("check", "--locked")
    case.each(lambda app: (app / "Cargo.lock").unlink())
    case.run("check", "--locked", code=101)
    case.run("check", code=0)
    case.write("src/main.rs", 'fn main(){println!("{:?}",(std::env::var("SHOW"),std::env::args().skip(1).collect::<Vec<_>>()));std::process::exit(7)}\n')
    settle()
    for _ in range(4):
        case.run("run", "--", "q", SHOW="1", code=7, out='(Ok("1"), ["q"])')
        settle()
    seen = []
    for level in ("3", "4"):
        code, out, _, notes = case.ours.finish(case.ours.start("run", "--", "q", SHOW="1", SHLVL=level))
        seen.append((code, notes))
    case.check(seen == [(7, []), (7, [])], f"a changed SHLVL lost the certificate {seen}")

def workspace(case):
    """Globs, path dependencies and scripts that watch directories."""
    def action(app):
        (app / "Cargo.toml").write_text('[workspace]\nmembers=["m/*"]\nresolver="2"\n')
        shutil.rmtree(app / "src")
        for name in ("one", "two"):
            self = app / "m" / name
            case.package(self)
        (app / "m/one/Cargo.toml").write_text(
            '[package]\nname="one"\nversion="0.1.0"\nedition="2021"\n[dependencies]\ntwo={path="../two"}\n')
        (app / "m/two/src/main.rs").rename(app / "m/two/src/lib.rs")
        (app / "m/two/src/lib.rs").write_text('pub const N:&str=include_str!(concat!(env!("OUT_DIR"),"/n"));')
        (app / "m/two/data").mkdir()
        (app / "m/two/data/a").write_text("1")
        (app / "m/two/build.rs").write_text(
            'fn main(){println!("cargo::rerun-if-changed=data");println!("cargo::rerun-if-env-changed=OLDPWD");let n=std::fs::read_dir("data").unwrap().count();'
            'std::fs::write(std::path::Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("n"),n.to_string()).unwrap()}')
        (app / "m/one/src/main.rs").write_text('fn main(){println!("n={}",two::N)}')
    case.each(action)
    # The script asks for a variable that the key leaves out.
    for _ in range(4):
        case.run("run", hit=False, out="n=1")
        settle()
    case.each(lambda app: (app / "m/two/build.rs").write_text((app / "m/two/build.rs").read_text().replace("OLDPWD", "OTHER")))
    case.warm("run")
    case.write("m/two/data/b", "2")
    case.run("run", hit=False, out="n=2")
    case.warm("run")
    case.run("run", OTHER="1", hit=False)
    case.warm("check", "--workspace")
    case.each(lambda app: case.package(app / "m/three"))
    case.write("m/three/src/main.rs", 'compile_error!("third");')
    case.run("check", "--workspace", code=101, err="third")

def damage(case):
    """A broken certificate is a miss."""
    case.warm("check")
    ours = case.ours
    stored = list((ours.home / ".cargo/.scint/commands").iterdir())
    good = {path: path.read_bytes() for path in stored}
    for change in (lambda b: b"", lambda b: b[:40], lambda b: b[:len(b) // 16 * 8], lambda b: b + bytes(8),
                   lambda b: b[:200] + bytes([b[200] ^ 1]) + b[201:], lambda b: bytes(len(b)), lambda b: b[:-9] + b"x" * 9):
        drain()
        for path, data in good.items():
            path.write_bytes(change(data))
        code, _, _, notes = ours.finish(ours.start("check"))
        kept = [path.name for path, data in good.items() if path.read_bytes() == change(data)]
        case.check(code == 0 and notes != [], f"a damaged certificate was used: {code} {notes}, still damaged: {kept}")
    case.warm("check")
    code, _, err, notes = ours.finish(ours.start("check", SCINT_COMMAND_CERTIFICATE="0"))
    case.check(code == 0, err)

def damage_all(case):
    """With no background check, no damaged file is ever used, wherever the damage is.
    EVERY=1 changes every single byte. Otherwise the header, one entry and a sample."""
    lanes = 16 if EVERY else 4
    def lane(number):
        home, app = case.ours.base / f"home{number}", case.ours.base / f"y/app{number}"
        case.package(app)
        env = {**case.ours.env, "CARGO_HOME": str(home), "SCINT_RESIDENT": "0"}
        def check():
            code, _, err, notes = case.ours.finish(case.ours.start("check", cwd=app, **env))
            if code:
                raise Exception(err)
            return notes == []
        if not any(check() for _ in range(6)):
            raise Exception("no certificate")
        path, = (home / ".scint/commands").iterdir()
        return path, path.read_bytes(), check
    with concurrent.futures.ThreadPoolExecutor(lanes) as pool:
        made = list(pool.map(lane, range(lanes)))
        path, good, check = made[0]
        # The header is followed by a key of any length, entries, locks, writes and text.
        sections = HEADER.unpack_from(good)
        parts = sorted({at for at in sections[5:15:2]} | {HEADER.size})
        spots = set(range(HEADER.size)) | {at + i for at in parts for i in range(ENTRY.size)}
        spots |= set(range(0, len(good), 997)) | set(range(len(good) - 16, len(good)))
        if EVERY:
            spots = set(range(max(len(data) for _, data, _ in made)))
        cuts = {0, 1, 8, 15, 16, 24, HEADER.size - 1, HEADER.size, len(good) - 1, *parts}
        jobs = [("byte", at) for at in sorted(spots)] + [("cut", at) for at in sorted(cuts)]
        jobs += [("zero", at) for at in parts] + [("longer", n) for n in (1, 8, 4096)] + [("project", n) for n in range(1, lanes)]
        def work_on(number):
            path, good, check = made[number]
            used, tried = [], 0
            for kind, at in jobs[number::lanes]:
                if kind == "byte":
                    if at >= len(good):
                        continue
                    data = good[:at] + bytes([good[at] ^ (1 << at % 8)]) + good[at + 1:]
                elif kind == "cut":
                    data = good[:at]
                elif kind == "zero":
                    data = good[:at] + bytes(min(64, len(good) - at)) + good[at + 64:]
                elif kind == "longer":
                    data = good + bytes(at)
                else:
                    data = made[(number + at) % lanes][1]
                if data == good:
                    continue
                path.write_bytes(data)
                tried += 1
                if check():
                    used.append((kind, at))
            # The control: the undamaged file is used.
            path.write_bytes(good)
            return used, tried, check()
        results = list(pool.map(work_on, range(lanes)))
    for used, _, control in results:
        case.check(not used, f"damaged certificates were used: {used[:20]}")
        case.check(control, "the undamaged certificate is not used")
    print(f"  damage: {sum(r[1] for r in results)} damaged files of {len(good)} bytes, "
          f"{sum(len(r[0]) for r in results)} used", flush=True)

def late_check(case):
    """A check that ends late replaces a damaged certificate by a valid one. Without it the damage stays a miss."""
    ours = case.ours
    for released in (True, False):
        watcher = watch(case, "check")
        watcher.command.communicate()
        for _ in range(4):
            time.sleep(0.05)
            if ours.finish(ours.start("check"))[3] == []:
                break
        store = ours.home / ".cargo/.scint/commands"
        path, = (p for p in store.iterdir() if not p.name.endswith("-"))
        good = path.read_bytes()
        bad = good[:200] + bytes([good[200] ^ 1]) + good[201:]
        path.write_bytes(bad)
        before = path.stat().st_ino
        if released:
            watcher.end()
            now = path.read_bytes()
            valid = certificate(now) and now != bad and path.stat().st_ino != before
            case.check(valid, "the held check did not replace the file")
        else:
            os.kill(watcher.pid, signal.SIGKILL)
            os.wait4(watcher.pid, 0)
            case.check(path.read_bytes() == bad, "the damage did not stay")
        notes = ours.finish(ours.start("check"))[3]
        case.check((notes == []) == released, f"released {released}: notes {notes}")
        print(f"  late check {'released' if released else 'killed'}: "
              f"{'the new file' if released else 'nothing'} used, notes {notes}", flush=True)
        drain()

def sockets(folder, names):
    """The background watcher listens on a socket, which cannot be copied."""
    return [n for n in names if stat.S_ISSOCK(os.lstat(os.path.join(folder, n)).st_mode)]

def traced(command, trace, **options):
    """Runs a command under strace -f until it has ended and nothing it started still changes files.
    The background watcher lives for minutes, so it is named and ended here."""
    tracer = subprocess.Popen(["strace", "-f", *command], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, **options)
    size, quiet, watchers = -1, 0, set()
    while tracer.poll() is None and quiet < 20:
        time.sleep(0.1)
        now = trace.stat().st_size if trace.exists() else 0
        text = trace.read_text(errors="replace") if now != size else text
        ended = text and f"{text.split(None, 1)[0]} +++ exited" in re.sub(r" +", " ", text)
        size, quiet = now, quiet + 1 if ended and now == size else 0
    for entry in pathlib.Path("/proc").iterdir():
        try:
            if entry.name.isdigit() and f"TracerPid:\t{tracer.pid}\n" in (entry / "status").read_text():
                watchers.add(entry.name)
                os.kill(int(entry.name), signal.SIGTERM)
        except OSError:
            pass
    tracer.wait(60)
    return watchers

def writers(case):
    """After a command has ended, only its check still changes Cargo's home."""
    ours = case.ours
    case.write("build.rs", 'fn main(){println!("cargo::rerun-if-changed=data")}')
    case.write("data/x", "")
    trace, found, ended_watchers = ours.base / "trace", {}, 0
    for turn in range(4):
        os.utime(ours.app / "src/main.rs")
        home = ours.home / ".cargo"
        if turn and home.exists():
            aside = home.with_name("aside")
            home.rename(aside)
            shutil.copytree(aside, home, symlinks=True, ignore=sockets)
            shutil.rmtree(aside)
        trace.unlink(missing_ok=True)
        watchers = traced(["-y", "-s", "300", "-o", str(trace), "-e",
                        "trace=execve,exit_group,openat,open,creat,rename,renameat,renameat2,mkdir,mkdirat,unlink,unlinkat,link,linkat,symlink,symlinkat",
                        f"{ours.root}/bin/cargo", "build"], trace, cwd=ours.app, env=ours.env)
        ended_watchers += len(watchers)
        lines = trace.read_text(errors="replace").splitlines()
        main, checkers, ended = lines[0].split()[0], set(), False
        for line in lines:
            pid, call = line.split(None, 1)
            if 'execve("/proc/self/exe"' in call:
                checkers.add(pid)
            if pid == main and call.startswith("+++ exited"):
                ended = True
            changes = re.match(r"(creat|rename|mkdir|unlink|link|symlink)", call) or "O_CREAT" in call or "O_WRONLY" in call or "O_RDWR" in call
            if ended and changes and f'"{home}' in call and " = -1 " not in call:
                who = "watcher" if pid in watchers else "check" if pid in checkers else f"process {pid}"
                found.setdefault(who, set()).add(re.sub(r"[0-9a-f]{32}", "NAME", re.search(rf'"{re.escape(str(home))}([^"]*)"', call)[1]))
    case.check(set(found) <= {"check", "watcher"}, f"others write to Cargo's home after the end: {found}")
    case.check("check" in found, "no late write was seen")
    print(f"  watchers ended while traced: {ended_watchers}", flush=True)
    print(f"  opened for writing or changed after the command ended: {found}", flush=True)
    # The same with a held check: the store comes back after it was deleted.
    for released in (True, False):
        watcher = watch(case, "build")
        watcher.command.communicate()
        shutil.rmtree(home / ".scint")
        if released:
            watcher.end()
        else:
            os.kill(watcher.pid, signal.SIGKILL)
            os.wait4(watcher.pid, 0)
        back = (home / ".scint").exists()
        case.check(back == released, f"released {released}: the store exists: {back}")
        print(f"  deleted store, check {'released' if released else 'killed'}: {'back' if back else 'gone'}", flush=True)
        ours.finish(ours.start("build"))
        drain()

def streams(case):
    """A closed pipe and a full device behave as in stock."""
    case.warm("build")
    case.warm("metadata", "--format-version=1")
    results = []
    for arm in case.arms:
        for _ in range(3):
            settle()
            with open("/dev/full", "w") as full:
                process = subprocess.run([f"{arm.root}/bin/cargo", "metadata", "--format-version=1"], cwd=arm.app,
                                         env=arm.env, stdout=full, stderr=subprocess.PIPE, text=True)
            read, write = os.pipe()
            os.close(read)
            closed = subprocess.run([f"{arm.root}/bin/cargo", "metadata", "--format-version=1"], cwd=arm.app,
                                    env=arm.env, stdout=write, stderr=subprocess.PIPE, text=True)
            os.close(write)
        results.append([(p.returncode, re.sub("(?m)^scint: .*\n", "", p.stderr)) for p in (process, closed)])
    case.check(results[0] == results[1], f"stock {results[0]}, ours {results[1]}")

HEADER, ENTRY = struct.Struct("=QQQqqIIIIIIIIII"), struct.Struct("=QQQqqIIIIII")

def certificate(data):
    header = HEADER.unpack_from(data)
    at, count = header[7], header[8]
    entries = {}
    for index in range(count):
        *_, path, kind = ENTRY.unpack_from(data, at + index * ENTRY.size)
        name = data[path:data.index(b"\0", path)].decode()
        entries.setdefault(name, set()).add(kind)
    return entries

def identities(data):
    header = HEADER.unpack_from(data)
    entries = [ENTRY.unpack_from(data, header[7] + index * ENTRY.size) for index in range(header[8])]
    return {data[e[9]:data.index(b"\0", e[9])].decode(): (e[1], e[2], e[4] * 10**9 + e[6]) for e in entries}

def changed_entries(before, after):
    """What differs between the certificates before and after a miss."""
    found = []
    for name, new in after.items():
        old = before.get(name)
        if old == new:
            continue
        if old is None or name.endswith("-"):
            found.append((name, "new", new[-200:] if name.endswith("-") else ""))
            continue
        a, b = identities(old), identities(new)
        found.append((name, "window", HEADER.unpack_from(old)[3:5], HEADER.unpack_from(new)[3:5], "now", int(time.time()),
                      [(path, a.get(path), b.get(path)) for path in sorted({*a, *b}) if a.get(path) != b.get(path)][:12]))
    return found or "no certificate changed: a lock was held or the command differs"

def audit(case):
    """Every path in a trace of the real Cargo must be in its certificate."""
    case.write("Cargo.toml", '[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nd={path="d"}\n')
    case.each(lambda app: case.package(app / "d"))
    case.each(lambda app: (app / "d/src/main.rs").rename(app / "d/src/lib.rs"))
    case.write("d/src/lib.rs", "")
    case.write("d/build.rs", 'fn main(){println!("cargo::rerun-if-changed=src")}')
    ours = case.ours
    for args in (["build"], ["check"], ["test", "--no-run"], ["doc"], ["metadata", "--format-version=1"], ["tree"], ["run"]):
        case.warm(*args)
        store = ours.home / ".cargo/.scint/commands"
        for path in store.iterdir():
            path.unlink(missing_ok=True)
        trace = ours.base / "trace"
        settle()
        process = subprocess.run(
            ["strace", "-f", "-y", "-s", "4096", "-o", trace, "-e",
             "trace=%file,getdents64,flock,connect", f"{ours.root}/bin/cargo", *args],
            cwd=ours.app, env=ours.env, capture_output=True, text=True)
        stored = list(store.iterdir())
        case.check(process.returncode == 0 and len(stored) == 1, f"{args}: no certificate\n{process.stderr}")
        if len(stored) != 1:
            continue
        entries = certificate(stored[0].read_bytes())
        # Where resolution failed, the missing path stands for its parents.
        absent = [path for path, kinds in entries.items() if any(kind & 2 for kind in kinds)]
        lines = trace.read_text().splitlines()
        # The front and the dynamic loader run before Cargo's main, the program after.
        execs = [i for i, line in enumerate(lines) if "execve(" in line]
        begin = next(i for i, line in enumerate(lines) if i > execs[1] and '"/proc/self/exe"' in line and "readlink(" in line)
        end = execs[2] if len(execs) > 2 else len(lines)
        end = next((i for i in range(begin, end) if ".scint/commands" in lines[i]), end)
        # Building the certificate examines every entry again.
        seen = 0
        for line in lines[begin:end]:
            for match in re.finditer(r'(?:AT_FDCWD(?:<[^>]*>)?, |\d+<([^>]*)>, |\()"([^"]+)"', line):
                directory, name = match.groups()
                path = name if name.startswith("/") else f"{directory or ours.app}/{name}"
                # Records of the last use expire the certificate instead.
                if re.match(r"/(proc|sys|dev)/", path) or re.search(
                        r"/\.scint/launch/[^/]*$|/\.global-cache[^/]*$|/\.ohm-gc-v1/cache\.sqlite[^/]*$|/\.ohm-target-last-use-v1$", path):
                    continue
                seen += 1
                case.check(path in entries or ("EINVAL" in line or "ENOENT" in line) and any(a.startswith(path + "/") for a in absent),
                           f"{args}: {path} is not in the certificate\n{line}")
            if "getdents64(" in line:
                path = re.search(r"getdents64\(\d+<([^>]*)>", line)[1]
                case.check(any(not kind & 4 for kind in entries.get(path, ())), f"{args}: the entries of {path} are not compared")
        case.check(seen > 30, f"{args}: the trace has only {seen} paths")
        print(f"  audit {' '.join(args)}: {seen} accesses, {len(entries)} paths", flush=True)

def mutations(case):
    """Changing any one certified path, or creating any absent one, must miss."""
    ours, tried, renewed = case.ours, 0, 0
    store = ours.home / ".cargo/.scint/commands"
    case.write("build.rs", 'fn main(){println!("cargo::rerun-if-changed=data")}')
    case.write("data/x", "")
    ours.finish(ours.start("build"))
    def fresh():
        for path in store.iterdir() if store.exists() else ():
            path.unlink(missing_ok=True)
        for _ in range(4):
            settle()
            # The background check may store it before this command does.
            if ours.finish(ours.start("build"))[3] in ([], ["stored a certificate"]):
                return certificate(next(p for p in store.iterdir() if not p.name.endswith("-")).read_bytes())
        raise Exception("no certificate")
    entries = fresh()
    mine = sorted(p for p in entries if p.startswith(f"{ours.base}/"))
    for name in mine:
        path = pathlib.Path(name)
        kinds, exists = entries[name], os.path.lexists(path)
        if not exists:
            if not path.parent.is_dir():
                continue
            path.write_text("")
            undo = path.unlink
        elif path.is_dir() and not path.is_symlink():
            if all(kind & 4 for kind in kinds):
                aside = path.with_name(path.name + ".aside")
                path.rename(aside)
                shutil.copytree(aside, path, symlinks=True, ignore=sockets)
                undo = lambda: (shutil.rmtree(path), aside.rename(path))
            else:
                (path / "zz-new").write_text("")
                undo = (path / "zz-new").unlink
        elif path.is_symlink():
            target = os.readlink(path)
            path.unlink(missing_ok=True)
            path.symlink_to(target + "/.")
            undo = lambda: (path.unlink(), path.symlink_to(target))
        else:
            # Neither the size nor the settable times change.
            old = path.stat()
            data = path.read_bytes()
            path.write_bytes(data)
            os.utime(path, ns=(old.st_atime_ns, old.st_mtime_ns))
            undo = lambda: None
        tried += 1
        code, *_, notes = ours.finish(ours.start("build"))
        if code == 0 and notes == [] and exists and not path.is_dir() and not path.is_symlink():
            # A check that was still due may have certified the changed state meanwhile.
            now = path.stat()
            stored = [identities(f.read_bytes()).get(name) for f in store.iterdir() if not f.name.endswith("-")]
            if [(now.st_ino, now.st_size, now.st_ctime_ns)] == stored:
                renewed += 1
                notes = ["renewed"]
        case.check(code != 0 or notes != [], f"a change of {name} used the certificate")
        drain()
        undo()
        fresh()
    case.check(tried > 60, f"only {tried} paths were changed")
    print(f"  mutations: {tried} of {len(mine)} paths, {renewed} certified again meanwhile", flush=True)

def rustup(case):
    """The shim before rustup follows every rule by which rustup selects a toolchain."""
    proxy = pathlib.Path(shutil.which("rustup")).resolve().parent
    default = 'version = "12"\ndefault_toolchain = "%s"\nprofile = "minimal"\n[overrides]\n'
    for arm in case.arms:
        links = arm.home / "rustup/toolchains"
        links.mkdir(parents=True)
        # Both arms select from the same two toolchains. Only one has the shim.
        (links / "ours").symlink_to(ours_root)
        (links / "stock").symlink_to(stock_root)
        arm.env.update(RUSTUP_HOME=str(arm.home / "rustup"), RUSTUP_AUTO_INSTALL="0",
                       PATH=f"{proxy}:/usr/local/bin:/usr/bin:/bin")
        arm.root = "/nonexistent"
    ours = case.ours
    ours.env["PATH"] = f"{ours_root}/shim:{ours.env['PATH']}"
    case.write("src/main.rs", """fn main(){
let mut v:Vec<_>=std::env::vars().filter(|(k,_)|k!="PATH").map(|(k,v)|format!("{k}={v}")).collect(); v.sort(); println!("{v:#?}");
for f in std::fs::read_dir("/proc/self/fd").unwrap(){let f=f.unwrap().path();let n=f.file_name().unwrap().to_str().unwrap().parse::<u32>().unwrap();if n>2{println!("fd {:?}",std::fs::read_link(f))}}}""")

    def settings(text):
        for arm in case.arms:
            (arm.home / "rustup/settings.toml").write_text(text.replace("BASE", str(arm.base)))

    def go(*args, **env):
        settle()
        started = [subprocess.Popen(["cargo", *args], executable=shutil.which("cargo", path=arm.env["PATH"]),
                                    cwd=arm.app, env={**arm.env, **env}, stdin=subprocess.DEVNULL,
                                    stdout=subprocess.PIPE, stderr=subprocess.PIPE) for arm in case.arms]
        a, b = [arm.finish(p) for arm, p in zip(case.arms, started)]
        label = f"cargo {' '.join(args)} {env}"
        for x, y, what in zip(a, b, ("exit", "stdout", "stderr")):
            if what == "stderr":
                x, y = case.order(x), case.order(y)
            if isinstance(x, str):
                x, y = x.splitlines(), y.splitlines()
            if isinstance(x, list) and x != y:
                x, y = [l for l in x if l not in y], [l for l in y if l not in x]
            case.check(x == y, f"`{label}` {what}: rustup {x}, shim {y}")
        return b

    notes = []

    def skips(*args, **env):
        """Whether this command is answered without another Cargo or rustup."""
        settle()
        trace = ours.base / "trace"
        last = subprocess.run(["strace", "-f", "-e", "trace=execve", "-o", trace, f"{ours_root}/shim/cargo", *args],
                              cwd=ours.app, env={**ours.env, **env}, capture_output=True, text=True)
        notes[len(notes):] = re.findall("(?m)^scint: .*", last.stderr)
        return len(re.findall(r'execve\("[^"]*/cargo"', trace.read_text())) == 1

    def warm(*args, want=True, **env):
        notes.clear()
        for _ in range(4):
            go(*args, **env)
        # The program of a direct path has a different argv[0], and so another key.
        for _ in range(3):
            if skips(*args, **env):
                return case.check(want, f"`cargo {args}` {env} skipped rustup")
        case.check(not want, f"`cargo {args}` {env} never skipped rustup {notes} "
                   f"{[p.read_text() for p in (ours.home / '.cargo/.scint/commands').glob('*-')]}")

    def uses(name, *args, **env):
        code, out, err, _ = go(*args, **env)
        case.check(f'"RUSTUP_TOOLCHAIN={name}"' in out, f"`{args}` {env} did not use {name}\n{out}{err}")

    settings(default % "ours")
    warm("run")
    warm("run", "--", "x y", "")
    uses("stock", "+stock", "run")
    uses("stock", "run", RUSTUP_TOOLCHAIN="stock")
    uses("ours", "run")
    settings(default % "stock")
    uses("stock", "run")
    settings(default % "ours")
    warm("run")
    for name, text in (("rust-toolchain.toml", 'toolchain.channel="stock"'), ("../rust-toolchain", "stock"),
                       ("../../rust-toolchain.toml", 'toolchain.channel="stock"')):
        case.write(name, text)
        uses("stock", "run")
        case.each(lambda app: (app / name).unlink())
        uses("ours", "run")
        warm("run")
    settings(default % "ours" + '"BASE/x" = "stock"\n')
    uses("stock", "run")
    settings(default % "stock" + '"BASE/x" = "ours"\n')
    uses("ours", "run")
    warm("run")
    case.write("rust-toolchain", "ours")
    warm("run")
    case.write("rust-toolchain.toml", 'toolchain.channel="ours"')
    warm("run", want=False)
    case.each(lambda app: (app / "rust-toolchain").unlink())
    warm("run")
    warm("+ours", "build")
    warm("+stock", "run", want=False)

    # A choice that changes for a moment during the check has no lasting effect.
    for _ in range(20):
        os.utime(ours.app / "src/main.rs")
        watcher = Watcher(ours, "run", program=f"{ours_root}/shim/cargo")
        watcher.command.communicate()
        if watcher.pid:
            break
    case.check(watcher.pid is not None, "no background check was seen")
    if watcher.pid:
        case.write("rust-toolchain.toml", 'toolchain.channel="stock"')
        settle()
        watcher.end()
        case.write("rust-toolchain.toml", 'toolchain.channel="ours"')
        hits = []
        for _ in range(4):
            time.sleep(0.3)
            hits.append(skips("run"))
        case.check(hits[-1], f"a brief change of the toolchain has a lasting effect {hits}")

    # A wrapper has effects of its own, so it must run every time.
    for arm in case.arms:
        wrapper = arm.home / "wrap/cargo"
        wrapper.parent.mkdir()
        wrapper.write_text(f'#!/bin/sh\necho wrapped >&2\nexec {proxy}/cargo "$@"\n')
        wrapper.chmod(0o755)
    def wrapped(arm):
        path = arm.env["PATH"].replace(str(proxy), f"{arm.home}/wrap:{proxy}")
        return path
    kept = [arm.env["PATH"] for arm in case.arms]
    for arm in case.arms:
        arm.env["PATH"] = wrapped(arm)
    for _ in range(5):
        case.check("wrapped" in go("run")[2], "the wrapper did not run")
    for arm, path in zip(case.arms, kept):
        arm.env["PATH"] = path

    # Every path that rustup examines is in the certificate.
    store = ours.home / ".cargo/.scint/commands"
    drain()
    shim = f"r{ours_root}/shim\0".encode()
    refused = lambda data: HEADER.unpack_from(data)[4] == 0
    files = [path.read_bytes() for path in store.iterdir() if not path.name.endswith("-")]
    behind = [data for data in files if shim in data and f"{ours.home}/wrap:".encode() in data]
    case.check(all(map(refused, behind)), "a command behind a wrapper has a usable certificate")
    print(f"  wrapper: {len(behind)} refusals stored", flush=True)
    for path in store.iterdir():
        path.unlink(missing_ok=True)
    trace = ours.base / "trace"
    settle()
    subprocess.run(["strace", "-f", "-y", "-s", "4096", "-o", trace, "-e", "trace=%file,getdents64",
                    f"{ours_root}/shim/cargo", "build"], cwd=ours.app, env=ours.env, capture_output=True)
    keys = [path for path in store.iterdir() if shim in path.read_bytes() and not refused(path.read_bytes())]
    case.check(len(keys) == 1, f"{len(keys)} certificates for the shim, stored: "
               f"{[(p.name, p.stat().st_size, p.read_bytes()[-200:] if p.name.endswith('-') else '') for p in store.iterdir()]}, "
               f"seconds since each searched directory changed: "
               f"{[(len(p.parts), round(time.time() - p.stat().st_mtime, 2)) for p in ours.app.parents]}")
    if keys:
        entries, seen = certificate(keys[0].read_bytes()), 0
        lines = trace.read_text().splitlines()
        execs = [i for i, line in enumerate(lines) if "execve(" in line]
        for line in lines[execs[1]:execs[2]]:
            for match in re.finditer(r'(?:AT_FDCWD(?:<[^>]*>)?, |\d+<([^>]*)>, |\()"([^"]+)"', line):
                path = match[2] if match[2].startswith("/") else f"{match[1] or ours.app}/{match[2]}"
                if re.match(r"/(proc|sys|dev)/", path) or re.search(r"\.so(\.|$)|/openssl\.cnf$", path):
                    continue
                seen += 1
                case.check(path in entries, f"rustup: {path} is not in the certificate\n{line}")
        case.check(seen > 15, f"rustup: the trace has only {seen} paths")
        print(f"  audit rustup: {seen} accesses", flush=True)

    for arm in case.arms:
        (arm.home / "rustup/toolchains/ours").unlink()
    code = go("build")[0]
    case.check(code != 0, "a removed toolchain was used")

def children(parent):
    listed = pathlib.Path(f"/proc/{parent}/task/{parent}/children")
    if listed.exists():
        return listed.read_text().split()
    # Some kernels are built without that file.
    found = []
    # The child is younger than its parent and exists for a moment only.
    for name in (name for name in os.listdir("/proc") if name.isdigit() and int(name) > parent):
        try:
            if pathlib.Path(f"/proc/{name}/stat").read_text().rsplit(")", 1)[1].split()[1] == str(parent):
                found.append(name)
        except OSError:
            pass
    return found

class Watcher:
    """The background check of one command, stopped as soon as it exists."""
    def __init__(self, arm, *args, program=None, **options):
        self.pid = None
        options = {"stdin": subprocess.DEVNULL, "stdout": subprocess.PIPE, "stderr": subprocess.PIPE, **options}
        process = subprocess.Popen([program or f"{arm.root}/bin/cargo", *args], cwd=arm.app, env=arm.env, **options)
        while self.pid is None and process.poll() is None:
            try:
                for child in children(process.pid):
                    if b"SCINT_CERTIFY=" in pathlib.Path(f"/proc/{child}/environ").read_bytes():
                        self.pid = int(child)
                        self.signal(signal.SIGSTOP)
            except (OSError, ProcessLookupError):
                pass
        self.command = process

    def signal(self, number):
        os.kill(self.pid, number)

    def advance(self, seconds):
        """Whether the check still runs after this time."""
        self.signal(signal.SIGCONT)
        time.sleep(seconds)
        self.signal(signal.SIGSTOP)
        return pathlib.Path(f"/proc/{self.pid}/stat").read_text().rsplit(")", 1)[1].split()[0] != "Z"

    def end(self):
        self.signal(signal.SIGCONT)
        return os.wait4(self.pid, 0)[2]

def new_home(case):
    """In a new Cargo home the first two commands each make a folder for a cache."""
    for _ in range(2):
        case.run("tree", code=0)
        settle()

def check_inputs(case):
    """The cache of check inputs, kept for larger packages, neither delays nor feeds a certificate."""
    filler = "".join(f"pub fn f{i}() -> u32 {{ {i} }} // {'x' * 40}\n" for i in range(700))
    source = lambda word: f'{filler}fn main(){{println!("{word}")}}\n'
    cache = "target/.cargo-check-inputs"
    case.write("src/main.rs", "#![allow(dead_code)]\n" + source("A"))
    new_home(case)
    for args in (["check"], ["check", "--message-format=json"], ["check", "--release"]):
        case.run(*args, hit=False, code=0)
        settle(1)
        # A later mode finds fresh units, and Cargo itself then fills the cache.
        case.check(args != ["check"] or not (case.ours.app / cache).exists(),
                   "a check in the background wrote the cache")
        case.run(*args, hit=True, code=0)
    # Cargo itself still fills and uses it, and losing it changes no answer.
    case.run("check", code=0, SCINT_COMMAND_CERTIFICATE="0")
    if STRICT:
        case.check((case.ours.app / cache).is_dir(), "Cargo no longer keeps the cache")
    case.run("check", code=0)
    settle(1)
    case.run("check", hit=True, code=0)
    shutil.rmtree(case.ours.app / cache, ignore_errors=True)
    case.run("check", code=0)
    for word in ("B", "C"):
        case.write("src/main.rs", "#![allow(dead_code)]\n" + source(word).replace("{ 7 }", "{ 8 }"))
        case.run("check", hit=False, code=0)
        settle(1)
        case.run("check", hit=True, code=0)
    case.write("src/main.rs", source("D").replace("{ 7 }", '{ "" }'))
    case.run("check", code=101, err="E0308")

def watch(case, *args, **options):
    """Change something, so that the next command works and starts a check."""
    for _ in range(20):
        os.utime(case.ours.app / "src/main.rs")
        watcher = Watcher(case.ours, *args, **options)
        if watcher.pid:
            return watcher
        watcher.command.communicate()
        settle()
    raise Exception("no background check was seen")

def look_at_check(case):
    ours = case.ours
    master, slave = os.openpty()
    fcntl.ioctl(slave, 0x5414, struct.pack("HHHH", 40, 100, 0, 0))
    watcher = watch(case, "build", stdin=slave, stdout=slave, stderr=slave, start_new_session=True)
    os.close(slave)
    watcher.command.wait()
    proc = pathlib.Path(f"/proc/{watcher.pid}")
    stages = 0
    for _ in range(200):
        try:
            held = [os.readlink(proc / "cwd"), *(os.readlink(proc / "fd" / str(fd)) for fd in range(3))]
        except OSError:
            break
        case.check(held == ["/", "/dev/null", "/dev/null", "/dev/null"], f"the check holds {held}")
        case.check(proc.joinpath("stat").read_text().rsplit(")", 1)[1].split()[4] == "0", "the check has a terminal")
        locks = [l for l in pathlib.Path("/proc/locks").read_text().splitlines() if f" {watcher.pid} " in l]
        case.check(not locks, f"the check holds {locks}")
        stages += 1
        if stages == 3:
            # Reading the other end reports the hangup only when nobody has the terminal.
            try:
                while os.read(master, 65536):
                    pass
            except OSError as error:
                case.check(error.errno == 5, str(error))
            begin = time.time()
            code, *_ = ours.finish(ours.start("build"))
            spent = time.time() - begin
            begin = time.time()
            ours.finish(ours.start("build", SCINT_COMMAND_CERTIFICATE="0"))
            plain = time.time() - begin
            case.check(code == 0 and spent < 2 + 3 * plain,
                       f"with a stopped check the next command took {spent:.2f} s, without certificates {plain:.2f} s, exit {code}")
        if not watcher.advance(0.0005):
            break
    usage = watcher.end()
    print(f"  background: {stages} stops, {1000 * (usage.ru_utime + usage.ru_stime):.1f} ms CPU, "
          f"{usage.ru_maxrss // 1024} MB, {usage.ru_oublock * 512} bytes written", flush=True)
    os.close(master)
    return stages

def background(case):
    """The check holds nothing that anyone could wait for, and never delays a command."""
    ours = case.ours
    ours.finish(ours.start("build"))
    # A quick check can end between two looks.
    seen = 0
    for _ in range(8):
        seen = max(seen, look_at_check(case))
        if seen > 5:
            break
    case.check(seen > 5, f"the check was seen only {seen} times")

    # An edit during a check must not stop the next check.
    watcher = watch(case, "build")
    watcher.command.communicate()
    case.write("src/main.rs", 'fn main(){println!("during")}\n')
    watcher.end()
    case.run("build", hit=False)
    settle(1)
    case.run("build", hit=True)

    # Commands and edits in immediate succession.
    for index in range(15):
        case.write("src/main.rs", f'fn main(){{println!("{index}")}}\n')
        for _ in range(3):
            case.run("run", code=0, out=f"{index}\n")

def during_build(case):
    """Edits between the compilation of a crate and the end of the first build."""
    case.write("Cargo.toml", '[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n[build-dependencies]\nd={path="d"}\n[dependencies]\nd={path="d"}\n')
    case.each(lambda app: case.package(app / "d"))
    case.each(lambda app: (app / "d/src/main.rs").unlink())
    case.write("build.rs", """fn main(){println!("cargo::rerun-if-changed=build.rs");println!("cargo::rerun-if-changed=turn");
if std::path::Path::new("../release").exists(){std::fs::write("../ready",d::N).unwrap();std::fs::read("../release").unwrap();}}""")
    case.write("src/main.rs", 'fn main(){println!("{} {:?}",d::N,option_env!("CARGO_PKG_DESCRIPTION"))}\n')
    edits = {
        "source": lambda app: (app / "d/src/lib.rs").write_text('pub const N:&str="new";'),
        "manifest": lambda app: (app / "Cargo.toml").write_text((app / "Cargo.toml").read_text().replace("edition", 'description="new"\nedition')),
        "target": lambda app: ((app / "src/bin").mkdir(), (app / "src/bin/x.rs").write_text('compile_error!("new");')),
        "config": lambda app: ((app / ".cargo").mkdir(), (app / ".cargo/config.toml").write_text('build.rustflags=["--cfg","new"]\n[broken')),
    }
    for turn, (name, edit) in enumerate(edits.items()):
        case.write("d/src/lib.rs", f'pub const N:&str="old{turn}";')
        case.write("turn", str(turn))
        running = []
        for arm in case.arms:
            (arm.app.parent / "ready").unlink(missing_ok=True)
            os.mkfifo(arm.app.parent / "release")
            running.append(arm.start("build"))
        for arm in case.arms:
            deadline = time.time() + 60
            while not (arm.app.parent / "ready").exists() and time.time() < deadline:
                time.sleep(0.005)
            case.check((arm.app.parent / "ready").exists(), f"{name}: the script never started")
        case.each(edit)
        for arm, process in zip(case.arms, running):
            (arm.app.parent / "release").write_text("x")
            code, _, err, _ = arm.finish(process)
            case.check(code == 0, f"{arm.name} {name}: {err}")
            (arm.app.parent / "release").unlink()
        time.sleep(0.3)
        wrong = name in ("target", "config")
        result = case.run("run", "--bin", "app") if not wrong else case.run("build", code=101)
        if not wrong:
            case.check("new" in result[1], f"an edit of the {name} during the build was missed\n{result[1]}")
        for path in ("src/bin", ".cargo"):
            case.each(lambda app: shutil.rmtree(app / path, ignore_errors=True))

def during_check(case):
    """Edits at every stage of the background check. The next answer must be the one
    that Cargo gives without certificates."""
    ours, app = case.ours, case.ours.app
    manifest = '[package]\nname="d"\nversion="0.1.%d"\nedition="2021"\n'
    (app / "Cargo.toml").write_text(
        '[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nd={path="p/d"}\n')
    for version, name in enumerate(("one", "two")):
        case.package(app / name / "d")
        (app / name / "d/src/main.rs").rename(app / name / "d/src/lib.rs")
        (app / name / "d/Cargo.toml").write_text(manifest % version)

    def rewrite():
        path = app / "p/d/Cargo.toml"
        old, text = path.stat(), path.read_text()
        path.write_text(text.replace("0.1.0", "0.1.9") if "0.1.0" in text else re.sub(r"0\.1\.\d", "0.1.0", text))
        os.utime(path, ns=(old.st_atime_ns, old.st_mtime_ns))
    def swap():
        (app / "p").rename(app / "aside")
        (app / "two").rename(app / "p")
        (app / "aside").rename(app / "two")
    def retarget():
        target = "two" if os.readlink(app / "p") == "one" else "one"
        (app / "q").symlink_to(target)
        (app / "q").rename(app / "p")
    def create():
        (app / "src/bin").mkdir()
        (app / "src/bin/x.rs").write_text("fn main(){}")
    def remove():
        shutil.rmtree(app / "src/bin")

    command = ["metadata", "--format-version=1"]
    store = ours.home / ".cargo/.scint/commands"
    def answer(**env):
        return ours.finish(ours.start(*command, **env))
    ours.finish(ours.start("build"))
    for name, change, undo, link in (("rewrite", rewrite, rewrite, False), ("swap", swap, swap, False),
                                     ("retarget", retarget, retarget, True), ("create", create, remove, False)):
        if (app / "p").is_symlink():
            (app / "p").unlink()
        if link:
            (app / "p").rename(app / "one")
            (app / "p").symlink_to("one")
        elif not (app / "p").exists():
            (app / "one").rename(app / "p")
        answer()
        middle = tried = stored = steps = 0
        # On a busy machine fewer checks are still running when they are interrupted.
        latest = time.monotonic() + 120
        while steps < 60 or middle < 10 and time.monotonic() < latest:
            step = steps % 60
            steps += 1
            settle()
            for path in store.iterdir() if store.exists() else ():
                path.unlink(missing_ok=True)
            # A lock file that must be written makes the command start a check.
            (app / "Cargo.lock").unlink()
            watcher = Watcher(ours, *command)
            watcher.command.communicate()
            if watcher.pid is None:
                continue
            tried += 1
            middle += watcher.advance(step * 0.0005)
            change()
            watcher.end()
            stored += any(path.stat().st_size and not path.name.endswith("-")
                          for path in (store.iterdir() if store.exists() else ()))
            given, right = answer(), answer(SCINT_COMMAND_CERTIFICATE="0")
            case.check(given[:2] == right[:2], f"{name} after {step / 2} ms gives an old answer {given[3]}")
            undo()
        case.check(middle >= 10, f"{name}: only {middle} of {tried} checks were interrupted")
        print(f"  {name}: {middle} of {tried} checks interrupted, {stored} certificates", flush=True)

def guard(case):
    """The background check never compiles, runs or writes anything, whatever stopped the recording."""
    case.write("build.rs", """use std::io::Write;fn main(){println!("cargo::rerun-if-env-changed=OLDPWD");println!("cargo::rerun-if-env-changed=X");
std::fs::File::options().append(true).create(true).open("../scripts").unwrap().write_all(b"x").unwrap();}""")
    case.write("src/main.rs", """fn main(){}
#[test] fn t(){use std::io::Write;std::fs::File::options().append(true).create(true).open("../tests").unwrap().write_all(b"x").unwrap();}""")
    def counts():
        settle()
        drain()
        return [[len((arm.app.parent / name).read_text()) for name in ("scripts", "tests")] for arm in case.arms]
    for turn in range(6):
        # The check sees a source that the command did not.
        case.run("test", X=str(turn // 2), code=0)
        case.each(lambda app: os.utime(app / "src/main.rs"))
        a, b = counts()
        case.check(a == b, f"scripts and tests ran {b} times, on stock {a}")
    for turn in range(6):
        case.run("build", X="0", code=0)
        case.write("src/main.rs", f"fn main(){{}} // {turn}\n")
        before = case.ours.app.joinpath("target/debug/app").stat()
        a, b = counts()
        after = case.ours.app.joinpath("target/debug/app").stat()
        case.check(before == after, "the check built the program")
        case.check(a == b, f"scripts and tests ran {b} times, on stock {a}")

def without_landlock():
    """Make this process and its children see a kernel without Landlock."""
    # Load the call number. If it is 444, fail with ENOSYS, otherwise allow.
    program = struct.pack("=HBBIHBBIHBBIHBBI", 0x20, 0, 0, 0, 0x15, 0, 1, 444, 6, 0, 0, 0x50026, 6, 0, 0, 0x7fff0000)
    space = ctypes.create_string_buffer(program)
    header = struct.pack("@HxxxxxxQ", 4, ctypes.addressof(space))
    libc = ctypes.CDLL(None)
    if libc.prctl(38, 1, 0, 0, 0) or libc.prctl(22, 2, header, 0, 0):
        os._exit(99)

def no_landlock(case):
    """Without the kernel's barrier there is no background check, and a repeat still hits."""
    ours = case.ours
    def go(*args):
        process = subprocess.Popen([f"{ours.root}/bin/cargo", *args], cwd=ours.app, env=ours.env, preexec_fn=without_landlock,
                                   stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        result = ours.finish(process)
        case.check(not checks(), "a check started")
        case.check(result[0] == 0, f"exits {result[0]}: {result[2]}")
        settle(0.3)
        return result[3]
    new_home(case)
    notes = [go("build") for _ in range(3)]
    case.check(notes[0] != [] and notes[1] == ["stored a certificate"] and notes[2] == [], f"notes {notes}")

def after_restore(case):
    """The first edit after a full build that the stores answered."""
    for args in (["build"], ["check"]):
        case.run(*args, code=0)
    for n, before in enumerate((["build"], ["check", "build"], ["check"], ["build", "test --no-run"], ["build", "check"])):
        case.write("src/main.rs", 'fn main(){println!("A")}\n')
        case.each(lambda app: shutil.rmtree(app / "target"))
        for command in before:
            case.run(*command.split(), code=0)
        case.write("src/main.rs", f'fn main(){{let unused = 1; println!("{n} edited")}}\n')
        case.run(*before[-1].split(), code=0, err="unused variable")
        case.run("run", code=0, out=f"{n} edited")
        case.write("src/main.rs", 'fn main(){ let x: u8 = ""; }\n')
        case.run(*before[-1].split(), code=101, err="E0308")

def leases(case):
    """A program started from a certificate holds the same locks as one that Cargo starts: none since 218-10."""
    ours = case.ours
    case.write("src/main.rs", """fn main(){for f in std::fs::read_dir("/proc/self/fd").unwrap(){let f=f.unwrap().path();
if f.file_name().unwrap().to_str().unwrap().parse::<u32>().unwrap()>2{if let Ok(to)=std::fs::read_link(&f){if to.is_file(){let held=std::fs::File::open(&to).unwrap().try_lock().is_err();println!("{} {held}",to.display())}}}}
}""")
    ours.finish(ours.start("run"))
    without = ours.finish(ours.start("run", SCINT_COMMAND_CERTIFICATE="0"))
    for _ in range(4):
        settle()
        given = ours.finish(ours.start("run"))
        if not given[3]:
            break
    case.check(given[3] == [], f"no certificate was used {given[3]}")
    case.check(sorted(given[1].splitlines()) == sorted(without[1].splitlines()),
               f"without a certificate\n{without[1]}with\n{given[1]}")
    case.check("false" not in given[1], given[1])
    print(f"  leases: {len(given[1].splitlines())} lines", flush=True)

ctypes.CDLL(None).prctl(36, 1, 0, 0, 0)  # Orphaned checks become children of this process.

CASES = {f.__name__: f for f in (
    basic, edits, targets_202a, includes_202b, config_202c, outputs_202d, export_202e, wrappers_202f,
    processes_202g, effects_202h, workspace, damage, damage_all, late_check, writers, streams, audit, mutations, rustup,
    background, during_build, during_check, after_restore, leases, check_inputs, guard, no_landlock)}

def execute(name):
    THREAD.base = pathlib.Path(work, name)
    try:
        CASES[name](Case(name))
    except Exception as error:
        if late(f"{name}: {error}"):
            return
        import traceback
        FAILURES.append(f"{name}: {error}")
        traceback.print_exc()
    print(f"done {name}", flush=True)

# rustup searches every directory above a project, so none may change while a case runs.
for name in wanted or CASES:
    for arm in "ab":
        pathlib.Path(work, name, arm, "x/app").mkdir(parents=True)
with concurrent.futures.ThreadPoolExecutor(16) as pool:
    list(pool.map(execute, wanted or CASES))
if LOADED:
    print(f"{len(LATE)} late")
print(f"{len(FAILURES)} failures")
sys.exit(bool(FAILURES))
PYTHON
