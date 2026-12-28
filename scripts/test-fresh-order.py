#!/usr/bin/env python3
"""Units that are already built must be reported in an order that stock Cargo produces too.

usage: test-fresh-order.py TOOLCHAIN PROJECT...    [REPEATS=10 STATES=fresh,touched JOBS=1,0]   0: Cargo's default

Reads `cargo build --message-format=json` of a finished project, or after touching its main file.
Stock hardly ever repeats an order in a large project, not even with -j1. So the test counts pairs
of messages that came in an order which none of 3 * REPEATS stock runs had, for ours and for
REPEATS further stock runs.
Cargo breaks ties between equal units by their heap addresses, so an unchanged heap can repeat one
arbitrary choice every time. Each run, stock or ours, therefore gets a different heap layout.
Pairs with the same number of dependents are ties, which stock breaks by accident; they do not count.
Ours fails if its count is above twice the worst stock run's and above 5, or if any line of ours comes
before that of a unit it depends on, which is printed for stock too.
"""
import json, os, random, shutil, subprocess, sys, tempfile
from pathlib import Path

tool, projects = sys.argv[1], [Path(p).resolve() for p in sys.argv[2:]]
stock, repeats = os.environ.get("STOCK", "1.100.0"), int(os.environ.get("REPEATS", "10"))
bad = 0
for project in projects:
    root = Path(tempfile.mkdtemp(prefix="fresh-order-"))
    shutil.copytree(project, root / "p", symlinks=True, ignore=shutil.ignore_patterns("target", ".git"))
    env = {k: v for k, v in os.environ.items() if k != "RUSTFLAGS"} | {"CARGO_NET_OFFLINE": "true", "RUSTUP_AUTO_INSTALL": "0"}

    def layout():
        padding = {f"FRESH_ORDER_{i}": "x" * random.randrange(4000) for i in range(random.randrange(60))}
        return padding | {"GLIBC_TUNABLES": f"glibc.malloc.tcache_count={random.randrange(100)}"}

    def build(toolchain, *extra):
        out = subprocess.run(["cargo", f"+{toolchain}", "build", "--message-format=json", *extra],
                             cwd=root / "p", env=env | layout() | {"CARGO_TARGET_DIR": str(root / toolchain)}, capture_output=True, text=True)
        if out.returncode:
            raise SystemExit(out.stderr[-2000:])
        lines = [json.loads(l) for l in out.stdout.splitlines() if l.startswith("{")]
        name = lambda m: m["package_id"].split("/")[-1] + " " + (m["target"]["name"] + " " + m["target"]["kind"][0] if "target" in m else m["reason"])
        done = tuple(name(m) for m in lines if m.get("fresh") or m["reason"] == "build-script-executed")
        return done, sum(m["reason"] == "compiler-artifact" and not m["fresh"] for m in lines)

    def dependents():
        out = subprocess.run(["cargo", f"+{stock}", "build", "-Zunstable-options", "--unit-graph"], cwd=root / "p",
                             env=env | {"RUSTC_BOOTSTRAP": "1"}, capture_output=True, text=True, check=True).stdout
        units, found, names = json.loads(out)["units"], {}, []
        above = [set() for _ in units]
        for i, unit in enumerate(units):
            for dep in unit["dependencies"]:
                above[dep["index"]].add(i)
        for i, unit in enumerate(units):
            seen, pending = {i}, [i]
            while pending:
                new = above[pending.pop()] - seen
                seen |= new; pending += new
            package = unit["pkg_id"].split("/")[-1]
            script = unit["mode"] == "run-custom-build"
            name = f"{package} build-script-executed" if script else f"{package} {unit['target']['name']} {unit['target']['kind'][0]}"
            found.setdefault(name, set()).add(len(seen))
            names.append(name)
        for i, unit in enumerate(units):
            seen, pending = set(), [i]
            while pending:
                new = {dep["index"] for dep in units[pending.pop()]["dependencies"]} - seen
                seen |= new; pending += new
            needs.setdefault(names[i], set()).update(names[d] for d in seen)
        return found

    needs = {}
    count = dependents()
    # A name standing for two units (two versions) cannot be judged by name.
    early = lambda pair: pair[1] in needs.get(pair[0], set()) and pair[0] not in needs.get(pair[1], set()) and len(count[pair[1]]) == 1
    tied = lambda pair: bool(count.get(pair[0], set()) & count.get(pair[1], set()))

    main = next(p for p in (root / "p/src/main.rs", root / "p/src/lib.rs") if p.exists())
    for t in (stock, tool):
        build(t)
    for state in os.environ.get("STATES", "fresh,touched").split(","):
        def run(toolchain, *extra):
            if state == "touched":
                main.write_text(main.read_text() + "\n// touched\n")
            return build(toolchain, *extra)[0]

        def pairs(order):
            return {(x, y) for i, x in enumerate(order) for y in order[i + 1:]}

        for jobs in [[f"-j{n}"] if n != "0" else [] for n in os.environ.get("JOBS", "1,0").split(",")]:
            known, control, ours = set(), [], []
            for i in range(repeats):
                for _ in range(3):
                    known |= pairs(run(stock, *jobs))
                control.append(run(stock, *jobs)); ours.append(run(tool, *jobs))
            new = lambda runs: sorted(sum(not tied(pair) for pair in pairs(r) - known) for r in runs)
            c, o = new(control), new(ours)
            broken = [sum(early(pair) for r in runs for pair in pairs(r)) for runs in (control, ours)]
            fault = o[-1] > max(5, 2 * c[-1]) or broken[1] > broken[0]
            bad += fault
            always = {}
            for r in ours:
                for pair in filter(lambda pair: not tied(pair), pairs(r) - known):
                    always[pair] = always.get(pair, 0) + 1
            worst = sorted(always.items(), key=lambda x: -x[1])[:4]
            print(f"{'FAIL' if fault else 'ok  '} {project.name} {state} {' '.join(jobs) or 'parallel'}, {len(ours[0])} lines: new pairs per run, stock {c}, ours {o}; before a dependency: stock {broken[0]}, ours {broken[1]}{f'; most often {worst}' if fault else ''}", flush=True)
    shutil.rmtree(root, ignore_errors=True)
print("FAIL" if bad else "ALL PASS")
raise SystemExit(bool(bad))
