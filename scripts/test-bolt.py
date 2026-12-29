"""Regression tests for merging instrumented compiler output on Linux."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile

runner = Path(__file__).resolve().parents[1] / "toolchain/dist-opt/merge-bolt.py"
merge = os.environ["MERGE_FDATA"]
record = b"1 first 0 1 second 0 0 1\n"

with tempfile.TemporaryDirectory(dir=Path.cwd(), prefix="bolt profiles ") as directory:
    root = Path(directory)
    profiles = root / "fdata"
    parts = root / "parts"
    profiles.mkdir()
    parts.mkdir()
    command = [sys.executable, runner, root, merge, sys.executable, "-c"]
    for i in range(1057):
        (profiles / f"profile.{9000000 + i}.fdata").write_bytes(record)
    subprocess.run([*command, "pass"], check=True, timeout=30)
    result = root / "merged.fdata"
    assert result.read_bytes().split() == [*record.split()[:-1], b"1057"]
    assert not any(profiles.iterdir()) and not any(parts.iterdir())
    result.unlink()

    for i in range(32):
        (profiles / f"profile.{9000000 + i}.fdata").write_bytes(b"\0" * 4096)
    bad = subprocess.run([*command, "import time; time.sleep(60)"], capture_output=True, timeout=10)
    assert bad.returncode and b"Malformed" in bad.stderr, bad.stderr
    assert len(list(profiles.iterdir())) == 32 and not result.exists()
    assert list(parts.iterdir()) == [parts / "p.0.partial"]
    for file in parts.iterdir():
        file.unlink()
    for file in profiles.iterdir():
        file.unlink()
    empty = subprocess.run([*command, "pass"], capture_output=True, timeout=10)
    assert empty.returncode and b"no profiles" in empty.stderr
    (profiles / "profile.9000000.fdata").write_bytes(record)
    failure = subprocess.run([*command, "raise SystemExit(7)"], capture_output=True, timeout=10)
    assert failure.returncode and not result.exists()
    (profiles / "profile.9000000.fdata").write_bytes(b"\0" * 4096)
    truncated = subprocess.run([*command, "pass"], capture_output=True, timeout=10)
    assert truncated.returncode and b"Malformed" in truncated.stderr
    assert not result.exists() and (root / "merged.fdata.partial").exists()

if "LLVM_BOLT" in os.environ:
    with tempfile.TemporaryDirectory(dir=Path.cwd(), prefix="layout test ") as directory:
        root = Path(directory)
        lib = root / "lib"
        lib.mkdir()
        driver = lib / "librustc_driver-test.so"
        subprocess.run(
            ["cc", "-shared", "-fPIC", "-Wl,--emit-relocs", "-xc", "-", "-o", driver],
            input=b"int f(int n) { return n ? n + 1 : -1; }", check=True,
        )
        original = driver.read_bytes()
        failed = subprocess.run(
            [
                "bash", runner.with_name("layout-driver.sh"), root, root, "objcopy",
                os.environ["LLVM_BOLT"], merge, "libbolt_rt_instr.a",
                sys.executable, "-c", "raise SystemExit('forced training failure')",
            ],
            capture_output=True, timeout=30,
        )
        assert failed.returncode and b"forced training failure" in failed.stderr, failed.stderr
        assert list(lib.iterdir()) == [driver] and driver.read_bytes() == original
print("BOLT profile merge, corruption, empty input and interrupted training passed")
