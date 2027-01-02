"""Check the Apple Silicon measurements and recalculate the published ratios."""
import json
import math
import re
from itertools import product
from pathlib import Path
from statistics import geometric_mean, median

ROOT = Path(__file__).resolve().parent
TOOLS = ("stock", "scint")
MAIN = ("hexyl", "ripgrep", "just")
EXTRA = ("bstr", "pest", "hyperfine", "StyLua", "tokei", "mdBook", "dufs")
PROGRAMS = {"ripgrep": ("literal", "alt", "regex", "unicode"),
            "just": ("list", "summary", "dump", "dry-run"), "hexyl": ("hexdump",)}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def rows(file):
    return [json.loads(s) for s in (ROOT / file).read_text().splitlines()]


def paired(file, projects, rounds, tests=False, *, jobs=8):
    tasks = ["lib-tests"] if tests else ["dev", "check", "release"]
    pairs = list(product(projects, tasks))
    if file == "mac.jsonl":
        pairs.append(("hexyl", "test"))
    expected = set(product(pairs, range(rounds), TOOLS))
    fingerprints = {}
    data = rows(file)
    for row in data:
        project, task, r, tool = (row[k] for k in ("project", "task", "round", "tool"))
        key = ((project, task), r, tool)
        require(key in expected, f"{file}: duplicate or unexpected {key}")
        expected.remove(key)
        require(row["machine"] == "arm64" and row["j"] == jobs, f"{key}: host or jobs")
        require(row["position"] == TOOLS.index(tool) ^ (r % 2), f"{key}: order")
        fields = [task]
        if task in ("check", "dev"):
            fields.append("repeat")
        if task == "dev":
            fields.append("after")
            if project in MAIN:
                fields += ["broken", "repair"]
        if task == "test":
            fields.append("test-repeat")
            require(row["test_passed"] == row["test-repeat_passed"] == 50, f"{key}: test count")
        if task in ("dev", "release", "lib-tests"):
            if task != "lib-tests" and project in ("bstr", "pest"):
                libs = ["bstr"] if project == "bstr" else ["pest", "pest_meta"]
                require(row["libraries"] == libs, f"{key}: missing libraries")
            else:
                if task == "lib-tests":
                    require(row["lib-tests_passed"] > 0, f"{key}: empty test suite")
                else:
                    fields.append("bytes")
                digest = row["output"]
                require(re.fullmatch("[0-9a-f]{64}", digest), f"{key}: output hash")
                observed = (digest, row.get("lib-tests_passed"))
                require(fingerprints.setdefault((project, task), observed) == observed, f"{key}: output mismatch")
        for field in fields:
            require(math.isfinite(row[field]) and row[field] > 0, f"{key}: invalid {field}")
    require(not expected, f"{file}: missing {sorted(expected)[:4]}")
    return data


def programs():
    projects = {task: p for p, tasks in PROGRAMS.items() for task in tasks}
    expected = set(product(projects, range(12), (0, 1), TOOLS))
    positions, outputs = {}, {}
    data = rows("programs.jsonl")
    for row in data:
        task, r, mirror, tool = (row[k] for k in ("task", "round", "mirror", "tool"))
        key = task, r, mirror, tool
        require(key in expected, f"duplicate or unexpected program sample {key}")
        expected.remove(key)
        require(row["project"] == projects[task] and row["ns"] > 0, f"{key}: program or time")
        first = row["position"] ^ mirror ^ TOOLS.index(tool)
        require(first in (0, 1) and positions.setdefault((task, r), first) == first, f"{key}: launch order")
        hashes = row["stdout"], row["stderr"]
        require(all(re.fullmatch("[0-9a-f]{64}", h) for h in hashes), f"{key}: missing hashes")
        require(outputs.setdefault(task, hashes) == hashes, f"{key}: changed output")
    require(not expected, f"missing program samples {sorted(expected)[:4]}")
    return data


def report(data, task, field):
    groups = {}
    for row in data:
        if task and row["task"] != task:
            continue
        group = row["project"] if task else row["task"]
        groups.setdefault(group, {"stock": [], "scint": []})[row["tool"]].append(row[field])
    ratios = []
    for group, values in groups.items():
        stock, scint = (median(values[t]) for t in TOOLS)
        ratios.append(scint / stock)
        print(f"  {group:10s} {stock:12.3f} {scint:12.3f} {stock/scint:5.2f}x {scint/stock-1:+6.1%}")
    ratio = geometric_mean(ratios)
    print(f"{task or 'programs'} / {field}: {1/ratio:.2f}x, {ratio-1:+.1%}")


if __name__ == "__main__":
    main = paired("mac.jsonl", MAIN, 6)
    launches = programs()
    suites = paired("release-tests.jsonl", (*MAIN, "bstr", "pest"), 1, tests=True)
    extra = paired("ecosystem.jsonl", EXTRA, 2)
    print(sum(r["lib-tests_passed"] for r in suites if r["tool"] == "scint"), "release tests per compiler")
    print("Medians in ms, bytes or ns. Columns show stock, Scint, speed ratio and relative change.")
    for task, fields in {"release": ["release", "bytes"], "dev": ["dev", "after", "repeat", "broken", "repair"],
                         "check": ["check", "repeat"], "test": ["test", "test-repeat"]}.items():
        for field in fields:
            report(main, task, field)
    report(launches, None, "ns")
    print("Separate two-round compatibility run")
    for task in ("release", "dev", "check"):
        report(extra, task, task)
    print("Separate two-round check on an M4 Pro")
    local = paired("m4.jsonl", MAIN, 2, jobs=2)
    for task in ("release", "dev", "check"):
        report(local, task, task)
