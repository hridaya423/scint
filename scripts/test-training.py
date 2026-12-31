"""Exercise the shared workload runner with a real offline Cargo project."""

from pathlib import Path
import os
import shutil
import subprocess
import sys
import tempfile

base = Path(__file__).resolve().parent.parent / "toolchain/dist-opt"
for flags, reason in [
    (["--bolt", "."], "inline jump tables"),
    (["--thin-lto", "--bolt", "."], "inline jump tables"),
    (["--pgo"], "PGO requires a stock bootstrap compiler"),
]:
    unsupported = subprocess.run(
        [sys.executable, base / "build-standalone-linux.py", ".", ".", "--self-host", *flags],
        capture_output=True, text=True,
    )
    if unsupported.returncode != 2 or reason not in unsupported.stderr:
        raise RuntimeError(f"Unexpected response to --self-host {flags}: {unsupported.stderr}")

stock = Path(subprocess.check_output(["rustc", "+1.100.0", "--print", "sysroot"], text=True).strip())
ext = ".exe" if os.name == "nt" else ""
rustc, cargo = (stock / "bin" / (tool + ext) for tool in ("rustc", "cargo"))
with tempfile.TemporaryDirectory(dir=Path.cwd(), prefix="training test ") as directory:
    root = Path(directory)
    project = root / "example"
    (project / "src").mkdir(parents=True)
    (root / "training.txt").write_text("example local local src/main.rs\n")
    (project / "Cargo.toml").write_text("""[workspace]
[package]
name = "example"
version = "0.1.0"
edition = "2024"
[profile.dev]
debug = "line-tables-only"
[profile.dev.package."*"]
debug = false
""")
    source = project / "src/main.rs"
    source.write_text('#[cfg(test)] mod target;\nfn main() { println!("hello"); }\n')
    (source.parent / "target").mkdir()
    (source.parent / "target/mod.rs").write_text("#[test] fn check() {}\n")
    original = source.read_bytes()
    subprocess.run([cargo, "generate-lockfile", "--offline"], cwd=project, check=True)
    runner = root / "workloads.py"
    shutil.copyfile(base / runner.name, runner)
    work = root / "scratch"
    work.mkdir()
    command = [sys.executable, runner, rustc, cargo, root, work, "2"]
    env = dict(os.environ, CARGO_NET_OFFLINE="true", RUSTFLAGS="--invalid-flag", RUSTC_WRAPPER="missing")
    out = subprocess.check_output(command, env=env, text=True)
    if "5/5" not in out or original != source.read_bytes() or any(work.iterdir()):
        raise RuntimeError(out)
    version = subprocess.check_output([rustc, "-vV"], text=True)
    host = next(line.split()[1] for line in version.splitlines() if line.startswith("host: "))
    profiled = subprocess.check_output([*command, "--offline", "--cargo-host", host], env=env, text=True)
    if profiled.count("example check incremental") != 3 or original != source.read_bytes() or any(work.iterdir()):
        raise RuntimeError(profiled)
    if sys.platform == "linux" and (stock / "bin/cargo-clippy").is_file():
        script = """
            set -euo pipefail
            source "$1"
            compiler=$2 work=$3 jobs=2 name=fd edit=src/main.rs extra=''
            more_commands "$4"
        """
        extra = subprocess.run(
            ["bash", "-c", script, "training", base / "training-more.sh", rustc, work, project],
            env=dict(os.environ, CARGO_NET_OFFLINE="true"), capture_output=True, text=True,
        )
        if extra.returncode or "training failed:" in extra.stdout or "E0308" not in (work / "error.log").read_text():
            raise RuntimeError(extra.stdout + extra.stderr)
        (work / "error.log").unlink()
    source.write_text("fn main() { let _: usize = false; }")
    bad = subprocess.run(command, env=env, text=True, capture_output=True)
    if not bad.returncode or "E0308" not in bad.stderr or any(work.iterdir()):
        raise RuntimeError("Training accepted a broken program or leaked artifacts")
    print("PASS", stock, "workloads, incremental edit, cleanup and rejection of invalid sources")
