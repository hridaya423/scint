"""Measure complete Cargo commands on the pinned v0.1.0 projects. Requires Linux and rustup."""
import argparse
import hashlib
import itertools
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time

HERE = Path(__file__).resolve().parent
PROJECTS = json.loads((HERE / "projects.json").read_text())
COMMANDS = {
    "release": ["build", "--release"],
    "dev": ["build"],
    "check": ["check"],
    "test-build": ["test", "--no-run"],
    "test": ["test"],
}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def capture(*args):
    return subprocess.check_output(args, text=True).strip()


def inputs(fixtures, project):
    src = fixtures / project
    pin = PROJECTS[project]
    if capture("git", "-C", src, "rev-parse", "HEAD") != pin["commit"]:
        raise ValueError(f"{project} requires {pin['commit']}")
    if capture("git", "-C", src, "status", "--porcelain"):
        raise ValueError(f"{project} is dirty")
    if digest(src / "Cargo.lock") != pin["lock"]:
        raise ValueError(f"{project} Cargo.lock differs")
    return src


def counters():
    ticks = Path("/proc/stat").read_text().splitlines()[0].split()
    swap = sum(int(s.split()[1]) for s in Path("/proc/vmstat").read_text().splitlines()
               if s.startswith(("pswpin ", "pswpout ")))
    return int(ticks[8]), swap


def check_clock():
    # A restored VM can have a stalled clock on only some of its vCPUs.
    original = os.sched_getaffinity(0)
    try:
        for cpu in sorted(original):
            os.sched_setaffinity(0, {cpu})
            start = time.perf_counter_ns()
            time.sleep(0.01)
            if time.perf_counter_ns() - start < 9_000_000:
                raise RuntimeError(f"Clock stalled on CPU {cpu}")
            readings = [time.perf_counter_ns() for _ in range(512)]
            if len(set(readings)) < 32 or readings != sorted(readings):
                raise RuntimeError(f"Clock resolution too low on CPU {cpu}")
    finally:
        os.sched_setaffinity(0, original)


def group_pss(pgid):
    total = 0
    for pid in os.listdir("/proc"):
        if not pid.isdigit():
            continue
        path = Path("/proc") / pid
        try:
            # The process name in stat can contain spaces and closing parentheses.
            if int((path / "stat").read_bytes().rsplit(b")", 1)[1].split()[2]) != pgid:
                continue
            with (path / "smaps_rollup").open("rb") as rollup:
                for line in rollup:
                    if line.startswith(b"Pss:"):
                        total += int(line.split()[1])
                        break
        except (FileNotFoundError, ProcessLookupError):
            continue
    return total


def wait_for_build(pid, sample_memory):
    peak = samples = 0
    while True:
        done, status, usage = os.wait4(pid, os.WNOHANG if sample_memory else 0)
        if done:
            return status, usage, peak, samples
        peak = max(peak, group_pss(pid))
        samples += 1
        time.sleep(0.03)


def probe(project, target, release, *, check_code=False):
    out = target / ("release" if release else "debug")
    if project in ("bstr", "pest"):
        crates = ["bstr"] if project == "bstr" else ["pest", "pest_meta"]
        for crate in crates:
            if not any(out.rglob(f"lib{crate}*.rlib")):
                raise RuntimeError(f"No {crate} library")
        return {"libraries": crates}
    exe = out / {"ripgrep": "rg", "StyLua": "stylua", "mdBook": "mdbook"}.get(project, project)
    if project == "ripgrep":
        stdout = subprocess.check_output([exe, "-n", "--color=never", "rust", "-"], input=b"cargo\nrust\n")
        if stdout != b"2:rust\n":
            raise RuntimeError(f"Wrong search result {stdout!r}")
    else:
        stdout = subprocess.check_output([exe, "--help"], stderr=subprocess.STDOUT)
        if not stdout:
            raise RuntimeError(f"{exe} printed no help")
    result = {"bytes": exe.stat().st_size, "stdout": hashlib.sha256(stdout).hexdigest()}
    if check_code:
        code = subprocess.check_output(["objcopy", "--dump-section", ".text=/dev/stdout", exe, "/dev/null"])
        if not code:
            raise RuntimeError(f"{exe} has no machine code")
        result.update(text_bytes=len(code), text=hashlib.sha256(code).hexdigest())
    return result


def sample(args, rustup, src, task, tool, turn, order, out):
    project = src.name
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        cargo = home / "cargo"
        target = home / "target"
        cargo.mkdir()
        (home / "run").mkdir(mode=0o700)
        for name in ("registry", "git"):
            if (args.cache / name).is_dir():
                (cargo / name).symlink_to(args.cache / name)
        env = dict(HOME=tmp, PATH=os.environ["PATH"], USER=os.getenv("USER", "user"),
                   XDG_CACHE_HOME=str(home / "cache"), XDG_RUNTIME_DIR=str(home / "run"),
                   CARGO_HOME=str(cargo), CARGO_TARGET_DIR=str(target), RUSTUP_HOME=rustup,
                   CARGO_NET_OFFLINE="true", LANG="C.UTF-8", CARGO_TERM_COLOR="never",
                   RUSTUP_AUTO_INSTALL="0", RUSTUP_NO_UPDATE_CHECK="1")

        toolchain = tool
        if args.memory:
            toolchain = "1.100.0" if tool == "stock" else "scint-0.1.0"
            if tool == "no-thp":
                env["MIMALLOC_ALLOW_THP"] = "0"

        def run(label, command):
            argv = ["cargo", "+" + toolchain, *COMMANDS[command], "--frozen", "-j", str(args.jobs)]
            if project == "pest":
                argv.extend(["--features", "grammar-extras"])
            time.sleep(0.12)
            steal, swap = counters()
            with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
                start = time.perf_counter_ns()
                p = subprocess.Popen(argv, cwd=src, env=env, stdout=stdout, stderr=stderr,
                                     start_new_session=bool(args.memory))
                status, usage, peak, samples = wait_for_build(p.pid, args.memory == "sample")
                ns = time.perf_counter_ns() - start
                p.returncode = os.waitstatus_to_exitcode(status)
                end_steal, end_swap = counters()
                stdout.seek(0)
                stderr.seek(0)
                text = stdout.read().decode(errors="replace")
                errors = stderr.read().decode(errors="replace")
            if p.returncode:
                raise RuntimeError(f"{project} {argv} exited {p.returncode}\n{text[-2000:]}\n{errors[-4000:]}")
            if ns <= 0:
                raise RuntimeError(f"Invalid elapsed time for {project} {label}")
            row = dict(project=project, task=label, tool=tool, turn=turn, order=order, ns=ns,
                       cpu=usage.ru_utime + usage.ru_stime, peak_kib=usage.ru_maxrss,
                       steal_ticks=end_steal - steal, swap=end_swap - swap,
                       compiled=len(re.findall(r"^\s+(?:Compiling|Checking) ", errors, re.M)))
            if args.memory == "sample":
                if peak <= 0:
                    raise RuntimeError("No process group memory samples")
                row.update(group_kib=peak, pss_samples=samples)
            if command in ("dev", "release"):
                row["output"] = probe(project, target, command == "release", check_code=bool(args.memory))
            if command == "test":
                results = re.findall(r"test result: ok\. (\d+) passed; 0 failed; (\d+) ignored", text)
                row["passed"] = sum(int(ok) for ok, _ in results)
                row["ignored"] = sum(int(ignored) for _, ignored in results)
                if not row["passed"]:
                    raise RuntimeError("No passing tests found")
            print(json.dumps(row), file=out, flush=True)
            print(project, label, tool, turn, round(ns / 1e9, 5), flush=True)

        if task == "check-after-build":
            run("before-check", "dev")
            run(task, "check")
            return
        run(task, task)
        if task in ("dev", "check", "test"):
            run("repeat-" + task, task)
        if project == "ripgrep" and task in ("dev", "check"):
            file = src / "crates/core/main.rs"
            before = file.read_bytes()
            needle = b"fn main() -> ExitCode {"
            if before.count(needle) != 1:
                raise ValueError("Expected exactly one ripgrep main")
            try:
                file.write_bytes(before.replace(needle, needle + b"\n    std::hint::black_box(283usize);"))
                run("edit-" + task, task)
            finally:
                file.write_bytes(before)
                if file.read_bytes() != before:
                    raise RuntimeError("Failed to restore the scratch source")

def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("output", type=Path)
    ap.add_argument("--fixtures", type=Path, default=Path("fixtures"))
    ap.add_argument("--cache", type=Path, default=Path.home() / ".cargo")
    ap.add_argument("--tools", nargs="+")
    ap.add_argument("--memory", choices=["sample", "time"],
                    help="sample whole release builds or time Scint with and without huge pages")
    ap.add_argument("--projects", nargs="+", choices=PROJECTS, default=["ripgrep"])
    ap.add_argument("--tasks", nargs="+", choices=COMMANDS)
    ap.add_argument("--rounds", type=int, default=6)
    ap.add_argument("--warmup", action="store_true", help="record a warmup round separately as turn -1")
    ap.add_argument("-j", "--jobs", type=int, default=8)
    args = ap.parse_args()
    args.cache = args.cache.resolve()
    if args.memory:
        if args.tools or args.tasks or args.warmup:
            ap.error("--memory uses fixed release commands and tools without warmups")
        args.tasks = ["release"]
        args.tools = ["scint", "no-thp"]
        if args.memory == "sample":
            args.tools.insert(0, "stock")
    args.tools = args.tools or ["1.100.0", "scint-0.1.0"]
    args.tasks = args.tasks or ["release", "dev", "check"]
    if not 1 <= len(set(args.tools)) == len(args.tools) <= 3:
        ap.error("choose up to three distinct toolchains")
    orders = list(itertools.permutations(args.tools))
    if args.memory == "sample":
        # Match the recorded schedule. Rotate stock through all positions and alternate Scint order.
        orders = []
        for i in range(6):
            order = ["scint", "no-thp"] if i % 2 == 0 else ["no-thp", "scint"]
            order.insert(i % 3, "stock")
            orders.append(order)
    if args.rounds < 1 or args.rounds % len(orders):
        ap.error("rounds must cover every tool order equally")
    check_clock()
    rustup = capture("rustup", "show", "home")
    sources = [inputs(args.fixtures.resolve(), project) for project in args.projects]
    with args.output.open("x") as out, tempfile.TemporaryDirectory() as tmp:
        for src in sources:
            shutil.copytree(src, Path(tmp) / src.name, symlinks=True, ignore=shutil.ignore_patterns("target"))
        for turn in range(-1 if args.warmup else 0, args.rounds):
            for i, src in enumerate(sources):
                tasks = list(args.tasks)
                if src.name == "ripgrep" and "dev" in tasks:
                    tasks.append("check-after-build")
                for task in tasks:
                    for order, tool in enumerate(orders[(turn + i) % len(orders)]):
                        sample(args, rustup, Path(tmp) / src.name, task, tool, turn, order, out)
    check_clock()


if __name__ == "__main__":
    main()
