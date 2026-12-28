"""Compare complete runs of bench-native-parity.py against an unchanged Linux reference."""

import argparse
import json
import math
from pathlib import Path
from statistics import median

METRICS = ("clean_build", "edited_build", "test", "unchanged_build", "release")
HOSTS = ("x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc", "aarch64-apple-darwin")


def read(path, host):
    report = json.loads(path.read_text())
    if report["jobs"] != 2:
        raise ValueError(f"{path} needs two jobs for comparison")
    for tool in ("cargo", "rustc"):
        versions = [report["tools"][arm][tool] for arm in ("stock", "scint")]
        if versions[0] == versions[1] or any(
            f"host: {host}" not in v.splitlines() or not v.startswith(f"{tool} 1.100.0 ")
            for v in versions
        ):
            raise ValueError(f"{path} has incompatible {tool} versions")
    pairs = {}
    for sample in report["samples"]:
        arm = sample["name"]
        pair = pairs.setdefault(sample["pair"], {})
        if arm in pair or arm not in ("stock", "scint"):
            raise ValueError(f"{path} has conflicting samples")
        if ("public-api-hash" in sample["flags"]) != (arm == "scint"):
            raise ValueError(f"{path} has unexpected compiler flags")
        for key in METRICS:
            t = sample["ms"][key]
            if not math.isfinite(t) or t <= 0:
                raise ValueError(f"{path} has invalid {key} duration")
        pair[arm] = sample["ms"]
    if not pairs or set(pairs) != set(range(len(pairs))) or any(len(p) != 2 for p in pairs.values()):
        raise ValueError(f"{path} has incomplete pairs")
    return list(pairs.values())


def measure(pairs, key):
    stock, scint = (median(p[arm][key] for p in pairs) for arm in ("stock", "scint"))
    wins = sum(p["scint"][key] < p["stock"][key] for p in pairs)
    return dict(stock_ms=stock, scint_ms=scint, ratio=scint / stock, wins=wins, pairs=len(pairs))


def compare(linux, candidate):
    rows = {}
    for key in METRICS:
        target = min(1.0, measure(linux, key)["ratio"])
        row = measure(candidate, key)
        limit = row["stock_ms"] * target
        row.update(
            target_ratio=target,
            target_ms=limit,
            remaining_ms=max(0, row["scint_ms"] - limit),
            met=len(candidate) >= 5 and row["ratio"] <= target and row["wins"] * 2 > len(candidate),
        )
        rows[key] = row
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for system in ("linux", "windows", "mac"):
        parser.add_argument(system, type=Path)
    args = parser.parse_args()
    linux, windows, mac = (read(p, h) for p, h in zip((args.linux, args.windows, args.mac), HOSTS))
    if len(linux) < 5:
        parser.error("Need at least five Linux pairs")
    results = {"windows": compare(linux, windows), "mac": compare(linux, mac)}
    print(json.dumps(results, indent=2))
    if not all(row["met"] for rows in results.values() for row in rows.values()):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
