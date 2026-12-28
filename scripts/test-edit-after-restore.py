#!/usr/bin/env python3
"""The first edited build must not pay for what an earlier build took from a store.

usage: test-edit-after-restore.py TOOLCHAIN [PROJECT_DIR FILE]     STOCK=1.100.0 ROUNDS=9 ORDERS="..."

ALSO="TOOLCHAIN[,NAME=VALUE...] ..." adds arms that are only shown.

Without a project: a small workspace, and only the state on disk is compared. After a build that
could take everything from the stores, each crate that Cargo compiles incrementally must have the
state that it has with the stores off. With a project: FILE has `fn main`, and the time of the
first edited command is compared with stock and with the stores off."""
import os, pathlib, random, re, shutil, statistics, subprocess, sys, tempfile, time

ours, *project = sys.argv[1:]
stock = os.environ.get("STOCK", "1.100.0")
rounds = int(os.environ.get("ROUNDS", "9"))
OFF = {"SCINT_ACTION_CACHE": "0", "SCINT_SHARED_CACHE": "0"}
ORDERS = {  # steps before the edit, then the timed command
    "check build": (["check", "build"], "build"),
    "build": (["build"], "build"),
    "check": (["check"], "check"),
    "test": (["test --no-run"], "test --no-run"),
    "check test": (["check", "test --no-run"], "test --no-run"),
    "release": (["build --release"], "build --release"),
    "worktree": (["build"], "build"),
    "branch": (["build", "switch", "build", "back", "build"], "build"),
}
wanted = [o.strip() for o in os.environ.get("ORDERS", ",".join(ORDERS)).split(",")]
work = pathlib.Path(tempfile.mkdtemp(prefix="scint-edit.", dir=os.environ.get("TMPDIR")))

def small():
    root = work / "small"
    for name, kind, deps in (("app", "main", "a b outside"), ("a", "lib", "b"), ("b", "lib", ""), ("outside", "lib", "")):
        d = root / ("outside" if name == "outside" else f"crates/{name}")
        (d / "src").mkdir(parents=True)
        lines = "".join(f'{x}={{path="{"../../outside" if x == "outside" else "../" + x}"}}\n' for x in deps.split())
        (d / "Cargo.toml").write_text(f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2021"\n[dependencies]\n{lines}')
        calls = "+".join([f"{x}::value()" for x in deps.split()] or ["1"])
        body = f"fn main() {{\n    println!(\"{{}}\", {calls});\n}}\n" if kind == "main" else f"pub fn value() -> i32 {{ {calls} }}\n#[test] fn t() {{ assert!(value() > 0) }}\n"
        (d / f"src/{kind}.rs").write_text(body)
    (root / "Cargo.toml").write_text('[workspace]\nmembers=["crates/*"]\nexclude=["outside"]\nresolver="2"\n')
    return root, "crates/app/src/main.rs"

source, main = (pathlib.Path(project[0]).resolve(), project[1]) if project else small()

class Arm:
    def __init__(self, name, toolchain, env):
        self.name, self.toolchain = name, toolchain
        base = work / re.sub(r"\W", "-", name)
        self.base = base
        self.copy(base / "first")
        home = base / "home"
        home.mkdir()
        shared = os.environ.get("CARGO_HOME", os.path.expanduser("~/.cargo"))
        for part in ("registry", "git"):
            if os.path.isdir(f"{shared}/{part}"):
                (home / part).symlink_to(f"{shared}/{part}")
        self.env = {**os.environ, "CARGO_HOME": str(home), "XDG_CACHE_HOME": str(base / "xdg"), "CARGO_TERM_COLOR": "never",
                    "CARGO_NET_OFFLINE": "true", **env}
        self.env.pop("CARGO_TARGET_DIR", None)

    def copy(self, to):
        shutil.copytree(source, to, symlinks=True, ignore=shutil.ignore_patterns("target"))
        self.dir = to
        self.text = (to / main).read_text()

    def cargo(self, command):
        begun = time.perf_counter()
        done = subprocess.run(["cargo", f"+{self.toolchain}", *command.split()], cwd=self.dir, env=self.env, capture_output=True, text=True)
        took = (time.perf_counter() - begun) * 1000
        if done.returncode:
            sys.exit(f"{self.name}: cargo {command} exits {done.returncode}\n{done.stderr[-1500:]}")
        return took, done.stderr

    def edit(self, number, path=None):
        changed, count = re.subn(r"(fn main\(\)[^{]*\{)", rf"\1\n    let _scint_edit = std::hint::black_box({number}u64);", self.text, count=1)
        assert count, f"no fn main in {main}"
        (self.dir / main).write_text(changed)

    def state(self):
        """Crates with a finished incremental session."""
        found = {}
        for session in self.dir.glob("target/**/incremental/**/s-*"):
            if session.is_dir() and not session.name.endswith("-working") and any(session.iterdir()):
                name = session.parent.name.rsplit("-", 1)[0]
                found[name] = found.get(name, 0) + 1
        return found

arms = {"stock": (stock, {}), "ours": (ours, {}), "ours, stores off": (ours, OFF)}
for extra in filter(None, os.environ.get("ALSO", "").split()):  # TOOLCHAIN[,NAME=VALUE...]
    toolchain, *settings = extra.split(",")
    arms[extra] = (toolchain, dict(x.split("=", 1) for x in settings))
failures = 0
try:
    arms = [Arm(name, *arm) for name, arm in arms.items()]
    for order in wanted:
        before, timed = ORDERS[order]
        times, states, hits = {a.name: [] for a in arms}, {}, {}
        for number in range(rounds if project else 3):
            for arm in random.sample(arms, len(arms)):  # a heavy build slows down the one after it
                if order == "worktree":
                    if arm.dir.name != "first":
                        shutil.rmtree(arm.dir)
                    arm.copy(arm.base / f"tree{number}") if number else None
                shutil.rmtree(arm.dir / "target", ignore_errors=True)
                (arm.dir / main).write_text(arm.text)
                for step in before:
                    if step == "switch":
                        arm.edit(10**6 + number % 2)
                    elif step == "back":
                        (arm.dir / main).write_text(arm.text)
                    else:
                        arm.env["SCINT_ACTION_TRACE"] = "1"
                        hits[arm.name] = len(re.findall("^action hit", arm.cargo(step)[1], re.M))
                        del arm.env["SCINT_ACTION_TRACE"]
                states[arm.name] = arm.state()
                time.sleep(0.5)
                arm.edit(number * 100 + 7)
                took, _ = arm.cargo(timed)
                if number:
                    times[arm.name].append(took)
        full, mine = states["ours, stores off"], states["ours"]
        lost = {k for k in full if mine.get(k, 0) < full[k]}
        bad = [f"no incremental state of {', '.join(sorted(lost))}"] if lost else []
        if order == "release" and project and not hits["ours"]:
            bad.append("nothing restored")
        middle = {name: statistics.median(t) for name, t in times.items()}
        if project:
            gaps = [a - b for a, b in zip(times["ours"], times["ours, stores off"])]
            gap, worse = statistics.median(gaps), sum(g > 0 for g in gaps)
            if middle["ours"] > middle["stock"]:
                bad.append("slower than stock")
            if gap > max(5, 0.02 * middle["ours, stores off"]) and worse >= 0.8 * len(gaps):
                bad.append("slower than with the stores off")
            notes = f"{gap:+.0f} ms to stores off, slower in {worse} of {len(gaps)} | "
        else:
            notes = ""
        failures += bool(bad)
        shown = " | ".join(f"{name} {middle[name]:.0f} ({min(t):.0f}-{max(t):.0f})" for name, t in times.items()) + " ms" if project else f"{sum(full.values())} sessions"
        print(f"{'FAIL' if bad else 'ok  '} {order:12} {shown} | {notes}{hits['ours']} restored {'; '.join(bad)}", flush=True)
finally:
    shutil.rmtree(work, ignore_errors=True)
sys.exit(bool(failures))
