"""Run Linux BOLT training and merge finished processes' profiles in bounded batches."""

import os
from pathlib import Path
import signal
import subprocess
import sys


def train(work, merge, command):
    # A single cargo build can produce hundreds of GB of profiles. Keep a bounded
    # number of partial sums at each level instead of one per batch until the end.
    batch = 16
    parts = work / "parts"
    levels = [[]]

    def combine(inputs, dest):
        partial = dest.with_suffix(dest.suffix + ".partial")
        with partial.open("xb") as output:
            subprocess.run([merge, *inputs], stdout=output, check=True)
            os.fsync(output.fileno())
            if not output.tell():
                raise ValueError(f"Empty BOLT profile {dest}")
        partial.rename(dest)
        for file in inputs:
            file.unlink()

    def ready(file):
        # BOLT's -instrumentation-file-append-pid emits profile.<pid>.fdata.
        # A slow writer can pause for longer than an mtime grace period.
        pid = file.stem.removeprefix("profile.")
        return pid.isdecimal() and not Path("/proc", pid).exists()

    process = subprocess.Popen(command, start_new_session=True)
    try:
        index = 0
        while True:
            done = process.poll() is not None
            if done and process.returncode:
                raise subprocess.CalledProcessError(process.returncode, command)
            files = [p for p in (work / "fdata").glob("profile*") if done or ready(p)]
            if len(files) < batch:
                if done:
                    break
                try:
                    process.wait(timeout=1)
                except subprocess.TimeoutExpired:
                    pass
                continue
            levels[0] = files[:batch]
            level = 0
            # Partial sums are much larger than individual profiles.
            while len(levels[level]) == (batch if level == 0 else 5):
                dest = parts / f"p.{index}"
                index += 1
                combine(levels[level], dest)
                levels[level] = []
                level += 1
                if len(levels) == level:
                    levels.append([])
                levels[level].append(dest)
        files.extend(part for level in levels for part in level)
        if not files:
            raise ValueError("BOLT training produced no profiles")
        combine(files, work / "merged.fdata")
    finally:
        if process.poll() is None:
            os.killpg(process.pid, signal.SIGTERM)
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait()


if __name__ == "__main__":
    train(Path(sys.argv[1]), sys.argv[2], sys.argv[3:])
