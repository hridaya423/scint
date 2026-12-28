"""Exercise the shared workload runner with a real offline Cargo project."""

from pathlib import Path
import os
import shutil
import subprocess
import sys
import tempfile

base = Path(__file__).resolve().parent.parent / "toolchain/dist-opt"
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
    source.write_text('fn main() { println!("hello"); }')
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
    source.write_text("fn main() { let _: usize = false; }")
    bad = subprocess.run(command, env=env, text=True, capture_output=True)
    if not bad.returncode or "E0308" not in bad.stderr or any(work.iterdir()):
        raise RuntimeError("Training accepted a broken program or leaked artifacts")
    print("PASS", stock, "workloads, incremental edit, cleanup and rejection of invalid sources")
