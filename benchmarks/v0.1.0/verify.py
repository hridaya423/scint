"""Recompute the published comparison from the recorded Linux samples."""
from collections import defaultdict
from csv import DictReader
import itertools
import json
from math import isclose
from pathlib import Path
from statistics import geometric_mean, median

HERE = Path(__file__).resolve().parent
TOOLS = ("stock", "scint")


def load(name):
    return json.loads((HERE / name).read_text())


def rows(name):
    with (HERE / name).open() as f:
        yield from DictReader(f)


def builds():
    result = load("linux.json")
    report = (HERE / "README.md").read_text()
    for key, length in (("compiler", 40), ("archive_sha256", 64)):
        value = result[key]
        assert len(value) == length and len(bytes.fromhex(value)) == length // 2
        assert f"`{value}`" in report, f"Wrong {key} in benchmark report"
    observed = defaultdict(dict)
    resources = defaultdict(list)
    outputs = defaultdict(set)
    totals = defaultdict(int)
    warmups = set()
    for row in rows("commands.csv"):
        project, task, tool = row["project"], row["task"], row["tool"]
        elapsed = int(row["ns"])
        turn = int(row["turn"])
        assert elapsed > 0 and int(row["swap"]) == 0 and tool in TOOLS
        if row["stdout_sha256"]:
            outputs[project].add(row["stdout_sha256"])
        if task in ("test", "repeat-test"):
            assert int(row["passed"]) == {"ripgrep": 504, "hyperfine": 132}[project]
            totals[tool] += int(row["passed"])
        if turn == -1:
            assert task == "release" and (project, tool) not in warmups
            warmups.add((project, tool))
            continue
        if task == "release":
            for metric in ("exe_bytes", "peak_kib"):
                if row[metric]:
                    resources[metric, project, tool].append((turn, int(row[metric])))
        values = observed[task, project, turn]
        assert tool not in values
        values[tool] = (int(row["order"]), elapsed / 1e6)
    projects = set(load("projects.json"))
    assert warmups == set(itertools.product(projects, TOOLS))
    assert totals == dict.fromkeys(TOOLS, 7632)
    assert len(outputs) == 7 and all(len(v) == 1 for v in outputs.values())
    assert result["unit"] == "ms" and result["rounds"] == 6
    for task, samples in result["commands"].items():
        if "test" in task:
            expected = {"hyperfine", "ripgrep"}
        elif task in ("edit-dev", "edit-check", "before-check", "check-after-build"):
            expected = {"ripgrep"}
        else:
            expected = projects
        assert set(samples) == expected, task
        ratios = []
        for project, values in samples.items():
            pairs = [observed.pop((task, project, i)) for i in range(6)]
            assert all(set(p) == set(TOOLS) and p["stock"][0] != p["scint"][0] for p in pairs)
            assert sum(p["stock"][0] < p["scint"][0] for p in pairs) == 3
            assert values == {t: [p[t][1] for p in pairs] for t in TOOLS}, (task, project)
            ratios.append(median(values["stock"]) / median(values["scint"]))
        print(f"{task:20} {len(ratios)} projects  {geometric_mean(ratios):.3f}x")
    assert not observed
    for metric, section in result["resources"].items():
        for project, series in section.items():
            for tool, values in series.items():
                recorded = sorted(resources.pop((metric, project, tool)))
                assert recorded == list(enumerate(values))
    assert not resources


def memory():
    projects = load("projects.json")
    orders = defaultdict(dict)
    samples = defaultdict(list)
    output = defaultdict(set)
    code = defaultdict(set)
    for line in (HERE / "memory.jsonl").read_text().splitlines():
        row = json.loads(line)
        project, tool, turn = row["project"], row["tool"], row["turn"]
        assert project in projects and turn in range(6) and row["task"] == "release"
        assert row["ns"] > 0 and row["swap"] == 0 and row["compiled"] > 0
        sampled = "group_kib" in row
        key = "group_kib" if sampled else "ns"
        if sampled:
            assert row["group_kib"] > 0 and row["pss_samples"] > 0
            assert row["peak_kib"] > 0
        order = orders[key, project, turn]
        assert row["order"] not in order
        order[row["order"]] = tool
        samples[key, project, tool].append(row[key])
        probe = row["output"]
        if project in ("bstr", "pest"):
            assert probe["libraries"] == (["bstr"] if project == "bstr" else ["pest", "pest_meta"])
        else:
            assert len(probe["stdout"]) == len(probe["text"]) == 64
            output[project].add(probe["stdout"])
            if tool != "stock":
                code[project].add((probe["text"], probe["text_bytes"]))
    assert len(output) == len(code) == 7
    assert all(len(hashes) == 1 for hashes in (*output.values(), *code.values()))
    for key, tools in [("group_kib", ("stock", "scint", "no-thp")), ("ns", ("scint", "no-thp"))]:
        for project in projects:
            observed = []
            for turn in range(6):
                order = orders.pop((key, project, turn))
                assert set(order) == set(range(len(tools)))
                observed.append(tuple(order[i] for i in range(len(tools))))
            expected = list(itertools.permutations(tools))
            assert sorted(observed) == sorted(expected * (6 // len(expected)))
        for tool in tools[1:]:
            ratio = geometric_mean(median(samples[key, p, tool]) / median(samples[key, p, tools[0]])
                                   for p in projects)
            print(f"{key:20} {tool} vs {tools[0]}  {ratio - 1:+.2%}")
    assert not orders


def programs():
    result = load("programs.json")
    times = defaultdict(dict)
    for row in rows("programs.csv"):
        key = row["test"], row["arm"]
        slot = int(row["block"]), int(row["copy"]), int(row["mirror"])
        assert slot not in times[key] and int(row["ns"]) > 0
        times[key][slot] = int(row["ns"]) / 1e6
    ratios = []
    for test, summary in result["workloads"].items():
        mean = {}
        for tool in TOOLS:
            samples = times.pop((test, tool))
            assert set(samples) == set(itertools.product(range(18), range(2), range(2)))
            mean[tool] = geometric_mean(samples.values())
            assert isclose(mean[tool], summary["geometricMs"][tool])
        ratio = mean["scint"] / mean["stock"]
        assert isclose((ratio - 1) * 100, summary["vsStock"][0], abs_tol=0.00001)
        ratios.append(ratio)
    assert not times and len(ratios) == 10
    change = (geometric_mean(ratios) - 1) * 100
    assert isclose(change, result["overall"]["vsStock"][0], abs_tol=0.00001)
    print(f"Program runtime change: {change:+.2f}%")


def forge():
    results = load("forge.json")
    tools = ("stock", "forge", "scint")
    assert sorted(map(tuple, results["order"])) == sorted(itertools.permutations(tools))
    for key, count in (("builds", 6), ("runs", 36)):
        for name, values in results[key].items():
            assert all(len(values[t]) == count and min(values[t]) > 0 for t in tools)
            print(name, " ".join(f"{t} {median(values[t]):.2f} ms" for t in tools))


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so the measurement checks stay enabled.")
    builds()
    memory()
    programs()
    forge()
