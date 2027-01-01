"""Time isolated Apple Silicon builds of the pinned WSL and Linux projects."""

import argparse
import hashlib
import json
import os
import platform
from pathlib import Path
import re
import resource
import shutil
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
RUST = "1.100.0"
TASKS = {"dev": ["build"], "check": ["check"], "test": ["test"], "release": ["build", "--release"]}
LIB_TESTS = {
    "ripgrep": ["--workspace", "--exclude", "grep-pcre2", "--bins"],
    "just": [],
    "hexyl": [],
    "bstr": [],
    "pest": [],
}
WSL = ("hexyl", "ripgrep", "just")
BENCH = ROOT / "benchmarks/v0.1.0"
PROJECTS = json.loads((BENCH / "projects.json").read_text())
LIBRARIES = {"bstr": ["bstr"], "pest": ["pest", "pest_meta"]}
BINARIES = {"ripgrep": "rg", "StyLua": "stylua", "mdBook": "mdbook"}
PROJECTS["hexyl"] = {
    "repo": "sharkdp/hexyl",
    "commit": "abc20a380c8c2d9d76c1976222725d3211cef809",
    "lock": "3343803df2472c7602d40214bfc42dff094a28ff0a25a7f02cb72ffffea18b9e",
}


def sha(data):
    return hashlib.sha256(data).hexdigest()


def prepare(project, src, local):
    spec = PROJECTS[project]
    remote = local / project if local else f"https://github.com/{spec['repo']}.git"
    subprocess.run(["git", "init", "-q", src], check=True)
    subprocess.run(["git", "fetch", "-q", "--depth=1", remote, spec["commit"]], cwd=src, check=True)
    subprocess.run(["git", "checkout", "-q", "--detach", spec["commit"]], cwd=src, check=True)
    lock = src / "Cargo.lock"
    if not lock.is_file() and project in LIBRARIES:
        shutil.copyfile(BENCH / "locks" / f"{project}.lock", lock)
    if sha(lock.read_bytes()) != spec["lock"]:
        raise RuntimeError(f"{project} has a different lockfile")
    if project == "hexyl":
        with (src / "Cargo.toml").open("a") as f:
            f.write('\n[profile.dev]\ndebug = "line-tables-only"\n[profile.dev.package."*"]\ndebug = false\n\n[workspace]\n')
    subprocess.run(["cargo", "+" + RUST, "fetch", "--locked", "--target", "aarch64-apple-darwin"]
                   + (["--offline"] if local else []), cwd=src, check=True)


def verify_program(project, exe, env):
    args, data = {
        "ripgrep": (["-n", "--color=never", "rust", "-"], b"cargo\nrust\n"),
        "hexyl": (["--color=never"], bytes(range(256)) * 16),
    }.get(project, (["--help"], b""))
    out = subprocess.check_output([exe, *args], input=data, env=env, timeout=15, cwd=exe.parent)
    if not out or (project == "ripgrep" and out != b"2:rust\n"):
        raise RuntimeError(f"Unexpected output from {exe}")
    return sha(out)


def run_task(src, base, env, args, row):
    project, task, tool = (row[k] for k in ("project", "task", "tool"))
    target = base / "target"
    (base / "registry").symlink_to(Path(os.getenv("CARGO_HOME", Path.home() / ".cargo")).resolve() / "registry")
    env = dict(env, HOME=str(base), CARGO_HOME=str(base), CARGO_TARGET_DIR=str(target),
               CARGO_TERM_COLOR="never", XDG_CACHE_HOME=str(base / "cache"))

    def measure(name, flags, fail=False):
        cmd = ["cargo", "+apple-" + tool, *flags, "--frozen", f"-j{args.jobs}"]
        if project == "pest":
            cmd += ["--features", "grammar-extras"]
        if task == "lib-tests":
            cmd += [*LIB_TESTS[project], "--", "--test-threads=1"]
        first = resource.getrusage(resource.RUSAGE_CHILDREN)
        start = time.perf_counter_ns()
        proc = subprocess.run(cmd, cwd=src, capture_output=True, env=env, timeout=600)
        elapsed = time.perf_counter_ns() - start
        last = resource.getrusage(resource.RUSAGE_CHILDREN)
        if (proc.returncode != (101 if fail else 0)
                or (fail and (b"E0308" not in proc.stderr or b"scint_probe" not in proc.stderr))):
            detail = (proc.stderr[-4000:] + proc.stdout[-4000:]).decode(errors="replace")
            raise RuntimeError(f"{project} {cmd} exited {proc.returncode}\n{detail}")
        row[name] = round(elapsed / 1e6, 3)
        row[name + "_cpu"] = round(1000 * (last.ru_stime + last.ru_utime - first.ru_stime - first.ru_utime), 3)
        row[name + "_units"] = sum(line.lstrip().startswith((b"Compiling ", b"Checking "))
                                  for line in proc.stderr.splitlines())
        if task in ("test", "lib-tests"):
            passed = sum(map(int, re.findall(rb"test result: ok. (\d+) passed", proc.stdout)))
            if not passed or (task == "test" and passed != 50):
                raise RuntimeError(f"Unexpected test count for {project}, got {passed}")
            row[name + "_passed"] = passed
            if task == "lib-tests":
                cases = sorted(re.findall(rb"^test (.+ \.\.\. (?:ok|ignored.*))$", proc.stdout, re.M))
                if sum(case.endswith(b" ... ok") for case in cases) != passed:
                    raise RuntimeError(f"Cannot account for all {passed} tests in {project}")
                row["output"] = sha(b"\n".join(cases))

    if task == "lib-tests":
        measure(task, ["test", "--release", "--lib"])
        return
    measure(task, TASKS[task])
    if task != "release":
        measure("repeat" if task != "test" else "test-repeat", TASKS[task])
    if task == "dev":
        measure("after", TASKS["check"])
    if task in ("dev", "release"):
        out = target / ("release" if task == "release" else "debug")
        if project in LIBRARIES:
            for name in LIBRARIES[project]:
                if not any(out.rglob(f"lib{name}.rlib")) and not any(out.rglob(f"lib{name}-*.rlib")):
                    raise RuntimeError(f"Missing {name} in {out}")
            row["libraries"] = LIBRARIES[project]
            return
        exe = out / BINARIES.get(project, project)
        row["bytes"] = exe.stat().st_size
        row["output"] = verify_program(project, exe, env)
        if task == "release" and row["round"] == 0 and args.samples:
            dest = args.samples / tool / project
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(exe, dest)
    if task == "dev" and project in WSL:
        file = src / ("crates/core/main.rs" if project == "ripgrep" else "src/lib.rs")
        original = file.read_bytes()
        try:
            file.write_bytes(original + b'\nconst _: u8 = "scint_probe";\n')
            measure("broken", TASKS["check"], fail=True)
        finally:
            file.write_bytes(original)
        measure("repair", TASKS["check"])


def benchmark(args, root):
    stock = Path(subprocess.check_output(["rustc", "+" + RUST, "--print", "sysroot"], text=True).strip())
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(("CARGO", "RUST", "SCINT", "FILL", "LLVM", "MIMALLOC"))}
    env["RUSTUP_HOME"] = str(root / "rustup")
    toolchains = root / "rustup/toolchains"
    toolchains.mkdir(parents=True)
    tools = {"stock": stock, "scint": args.toolchain.resolve()}
    for tool, directory in tools.items():
        (toolchains / ("apple-" + tool)).symlink_to(directory)
        for program in ("rustc", "cargo"):
            info = subprocess.check_output([program, "+apple-" + tool, "-vV"], env=env, text=True)
            if "host: aarch64-apple-darwin" not in info or not info.startswith(f"{program} {RUST} "):
                raise RuntimeError(f"Unexpected compiler or host\n{info}")
            print(tool, info.replace("\n", " "), flush=True)
    for project in args.projects:
        prepare(project, root / project, args.fixtures)
    outputs = {}
    with args.output.open("x") as log:
        for turn in range(args.rounds):
            for project in args.projects:
                for task in args.tasks:
                    if task == "test" and project != "hexyl":
                        continue
                    if task == "lib-tests" and project not in LIB_TESTS:
                        continue
                    for pos, tool in enumerate(list(tools)[::(-1) ** turn]):
                        row = dict(round=turn, position=pos, tool=tool, project=project, task=task, j=args.jobs,
                                   machine=platform.machine(), load=os.getloadavg()[0])
                        with tempfile.TemporaryDirectory(dir=root) as d:
                            run_task(root / project, Path(d), env, args, row)
                        if "output" in row and row["output"] != outputs.setdefault((project, task), row["output"]):
                            raise RuntimeError(f"Output mismatch for {project} {task}")
                        print(json.dumps(row), file=log, flush=True)
                        print(turn, project, tool, task, row[task], "ms", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("toolchain", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--fixtures", type=Path, help="local Git clones with dependencies already cached")
    parser.add_argument("--samples", type=Path, help="save release executables here")
    parser.add_argument("-j", "--jobs", type=int, default=8)
    parser.add_argument("--rounds", type=int, default=6)
    parser.add_argument("--tasks", nargs="+", choices=[*TASKS, "lib-tests"], default=list(TASKS))
    parser.add_argument("--projects", nargs="+", choices=PROJECTS, default=WSL,
                        help="Defaults to the WSL projects. The test task runs Hexyl. Edit checks use WSL projects.")
    args = parser.parse_args()
    if args.rounds < 1 or args.jobs < 1 or args.output.exists() or (args.samples and args.samples.exists()):
        parser.error("Choose positive job and round counts and new output paths")
    if set(args.tasks) <= {"test", "lib-tests"} and "hexyl" not in args.projects:
        if "lib-tests" not in args.tasks or not LIB_TESTS.keys() & set(args.projects):
            parser.error("No matching test suite selected")
    if args.fixtures:
        args.fixtures = args.fixtures.resolve()
    with tempfile.TemporaryDirectory(dir=args.output.parent.resolve()) as tmp:
        benchmark(args, Path(tmp))
