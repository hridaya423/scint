"""The portable portion of compiler training, shared by every native build."""

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def projects(training, names):
    remaining = set(names)
    for line in Path(__file__).with_name("training.txt").read_text().splitlines():
        fields = line.partition("#")[0].split()
        if not fields:
            continue
        name, _, commit, edit, *extra = fields
        if names and name not in remaining:
            continue
        remaining.discard(name)
        project = training / name
        for file in ("Cargo.toml", "Cargo.lock", edit):
            if not (project / file).is_file():
                raise FileNotFoundError(project / file)
        if (project / ".git").exists():
            head = subprocess.check_output(["git", "-C", project, "rev-parse", "HEAD"], text=True)
            if head.strip() != commit:
                raise ValueError(f"Expected {name} revision {commit}, found {head.strip()}")
        yield project, edit, extra
    if remaining:
        raise ValueError(f"Unknown training projects {sorted(remaining)}")


def train(compiler, cargo, training, work, names, jobs, *, offline, cargo_host=None):
    env = {
        k: v
        for k, v in os.environ.items()
        if k
        not in {
            "RUSTFLAGS",
            "CARGO_ENCODED_RUSTFLAGS",
            "CARGO_BUILD_RUSTFLAGS",
            "CARGO_BUILD_TARGET",
            "CARGO_BUILD_BUILD_DIR",
            "RUSTDOC",
            "SCINT_BUNDLED_RUSTC",
            "SCINT_FRONTEND_THREADS",
        }
    }
    env.update(
        RUSTC=str(compiler),
        RUSTC_WRAPPER="",
        RUSTC_WORKSPACE_WRAPPER="",
        SCINT_TARGET_SEED="0",
        SCINT_SHARED_CACHE="0",
    )
    workloads = list(projects(training, names))
    if not workloads:
        raise ValueError("No training projects")
    failed = []
    for project, edit, extra in workloads:
        with tempfile.TemporaryDirectory(dir=work) as scratch:
            root = Path(scratch)
            src = root / project.name
            # Cargo's tests include Rust modules named target. Only skip the root build directory.
            shutil.copytree(project, src, ignore=lambda path, _: {".git", "target"} if Path(path) == project else {".git"})

            def build(*command, incremental=False):
                args = [
                    cargo,
                    *command,
                    *extra,
                    "--frozen" if offline else "--locked",
                    "--target-dir",
                    root / "target",
                    "-j",
                    str(jobs),
                ]
                print(project.name, *command, "incremental" if incremental else "clean", flush=True)
                return subprocess.run(
                    args, cwd=src, env=dict(env, CARGO_INCREMENTAL=str(int(incremental)))
                ).returncode

            for command in [("check",), ("build",), ("test", "--no-run"), ("build", "--release")]:
                if build(*command):
                    failed.append((project.name, *command))
                if (root / "target").exists():
                    shutil.rmtree(root / "target")
            if cargo_host:
                subprocess.run(
                    [cargo, "metadata", "--format-version=1", "--filter-platform", cargo_host,
                     "--frozen" if offline else "--locked"],
                    check=True, cwd=src, env=dict(env, CARGO_TARGET_DIR=str(root / "target")),
                    stdout=subprocess.DEVNULL,
                )
                for command in ("check", "check", "build", "build", "check"):
                    if build(command, incremental=True):
                        raise RuntimeError(f"Cargo training failed for {project.name} {command}")
                shutil.rmtree(root / "target")
            if build("build", incremental=True):
                failed.append((project.name, "incremental build"))
                continue
            with (src / edit).open("ab") as f:
                f.write(b"\n#[allow(dead_code)]\nfn scint_training_edit() {}\n")
            if build("build", incremental=True):
                failed.append((project.name, "incremental edit"))
    total = 5 * len(workloads)
    print(f"Training passed {total - len(failed)}/{total} workloads, failures {failed}", flush=True)
    if failed and (offline or total <= 5 * len(failed)):
        raise RuntimeError("Insufficient training coverage")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("cargo", type=Path)
    parser.add_argument("training", type=Path)
    parser.add_argument("work", type=Path)
    parser.add_argument("jobs", type=int)
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--cargo-host", help="Also train Cargo metadata and repeated builds for this host")
    parser.add_argument("--projects", nargs="+", default=[])
    args = parser.parse_args()
    train(
        args.compiler.resolve(),
        args.cargo.resolve(),
        args.training.resolve(),
        args.work.resolve(),
        args.projects,
        args.jobs,
        offline=args.offline,
        cargo_host=args.cargo_host,
    )
