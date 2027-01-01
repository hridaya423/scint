"""Run the release binaries saved by compare.py, checking both output streams on every launch."""

import argparse
import hashlib
import json
from pathlib import Path
import random
import subprocess
import tempfile
import time


def fixtures(root):
    (root / "sample").write_bytes(("12023 alphabet-soup 11 watermelon abcd αéöß 中\n" * 800_000).encode())
    (root / "justfile").write_text('project := "scint"\n\n' + "".join(
        f'# Target {i} for package {i % 39}\ntask-{i} dest="out":\n    @echo {{{{project}}}} {i} {{{{dest}}}}\n\n'
        for i in range(4_000)
    ))
    (root / "hex").write_bytes(bytes(range(256)) * 1_024)
    for name, pattern in [
        ("literal", "watermelon"), ("alt", "alphabet|watermelon|X12345"),
        ("regex", r"\b[0-9]+[a-z]*\b"), ("unicode", r"\p{Greek}\p{L}+ﻩ?"),
    ]:
        yield "ripgrep", name, ["-c", "-j1", "--color=never", pattern, "sample"]
    yield "just", "list", ["--list"]
    yield "just", "summary", ["--summary"]
    yield "just", "dump", ["--dump"]
    yield "just", "dry-run", ["--dry-run", "task-3014", "hello"]
    yield "hexyl", "hexdump", ["--color=never", "hex"]


def run(samples, output, rounds, root):
    env = dict(LANG="C", LC_ALL="C", TERM="dumb", NO_COLOR="1",
               RAYON_NUM_THREADS="1", PATH="/usr/bin:/bin", HOME=str(root))
    tasks = list(fixtures(root))
    rng = random.Random(5948)
    expected = {}
    tools = ["stock", "scint"]
    for turn in range(-1, rounds):
        if turn >= 0:
            rng.shuffle(tasks)
        for project, task, args in tasks:
            if turn >= 0:
                rng.shuffle(tools)
            for mirror, order in enumerate([tools] if turn < 0 else [tools, tools[::-1]]):
                for pos, tool in enumerate(order):
                    start = time.perf_counter_ns()
                    proc = subprocess.run(
                        [project, *args], executable=samples / tool / project, cwd=root,
                        capture_output=True, env=env, timeout=30, check=True,
                    )
                    elapsed = time.perf_counter_ns() - start
                    digest = [hashlib.sha256(stream).hexdigest() for stream in (proc.stdout, proc.stderr)]
                    if digest != expected.setdefault(task, digest):
                        raise RuntimeError(f"{tool} disagreed with stock on {task}, round {turn}")
                    if turn >= 0:
                        row = dict(round=turn, project=project, task=task, mirror=mirror, position=pos,
                                   tool=tool, ns=elapsed, stdout=digest[0], stderr=digest[1])
                        print(json.dumps(row), file=output, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("samples", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--rounds", type=int, default=12)
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("Choose at least one round")
    with tempfile.TemporaryDirectory() as tmp, args.output.open("x") as out:
        run(args.samples.resolve(), out, args.rounds, Path(tmp))
