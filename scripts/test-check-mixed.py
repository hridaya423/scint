#!/usr/bin/env python3
"""Compare Cargo's check graph before and after a mixed Rust and C library build."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def exercise(root, tc, kind, host, candidate):
    def write(name, text):
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    env = {k: v for k, v in os.environ.items()
           if not k.startswith(("SCINT_", "RUSTC", "RUSTFLAGS", "CARGO_TARGET_", "CARGO_BUILD_"))}
    env.update(CARGO_NET_OFFLINE="true", SCINT_SHARED_CACHE="0", SCINT_TARGET_SEED="0")

    def run(cmd, *args, error=False):
        result = subprocess.run(
            ["cargo", "+" + tc, cmd, "--message-format=json", *args],
            cwd=root, env=env, capture_output=True, text=True,
        )
        assert result.returncode == (101 if error else 0), (tc, cmd, result.stderr, result.stdout[-500:])
        return [json.loads(line) for line in result.stdout.splitlines()]

    def artifacts(events):
        shape = []
        for event in events:
            if event["reason"] == "compiler-artifact":
                paths = list(map(Path, event["filenames"]))
                assert all(p.exists() for p in paths), paths
                target = event["target"]
                shape.append((target["name"], target["kind"], sorted(p.suffix for p in paths)))
        return sorted(shape)

    package = '[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n'
    dep = 'dep={path="dep"}\n'
    write("Cargo.toml", package + '[workspace]\nmembers=["dep"]\n[dependencies]\n' + dep
          + ('[build-dependencies]\n' + dep if host else '')
          + '[profile.dev]\ndebug="line-tables-only"\n[profile.dev.package."*"]\ndebug=false\n')
    write("dep/Cargo.toml", package.replace('"app"', '"dep"') + f'[lib]\ncrate-type={kind}\n'
          + '[dependencies]\nleaf={path="../leaf"}\n')
    write("leaf/Cargo.toml", package.replace('"app"', '"leaf"'))
    write("leaf/src/lib.rs", 'pub const VALUE: u8 = 13;')
    write("dep/src/lib.rs", 'pub fn value() -> u8 { leaf::VALUE }')
    write("src/main.rs", 'fn main(){ assert_eq!(dep::value(),13); }')
    if host:
        write("build.rs", 'fn main(){assert_eq!(dep::value(), 13);}')
    run("build")
    checked = run("check")
    shape = artifacts(checked)
    if candidate and not host:
        assert all(e["fresh"] for e in checked if e["reason"] == "compiler-artifact"), (tc, kind, shape)
    assert artifacts(run("check")) == shape
    if not host:
        write("dep/src/lib.rs", "pub fn value() -> u8 { leaf::VALUE + 1 }")
        run("check")
        if candidate:
            # Looking in a single session avoids counting an abandoned build.
            checkpoints = (root / "target/debug/incremental").glob("**/dep-*/s-*/ohm-check-query-cache.bin")
            assert any(p.with_name("ohm-build-query-cache.bin").exists() for p in checkpoints), (tc, kind)
        write("src/main.rs", "fn main(){ assert_eq!(dep::value(), 14); }")
        run("run")
        write("dep/src/lib.rs", "pub fn value() -> u8 { leaf::VALUE }")
        write("src/main.rs", "fn main(){ assert_eq!(dep::value(), 13); }")
    write("leaf/src/lib.rs", 'pub const VALUE: &str = "broken";')
    failed = run("check", error=True)
    errors = [m["message"]["code"]["code"] for m in failed
              if m["reason"] == "compiler-message" and m["message"].get("code")]
    assert "E0308" in errors, (tc, errors)
    write("leaf/src/lib.rs", "pub const VALUE: u8 = 13;")
    run("check")
    run("build")
    write("dep/src/lib.rs", 'pub fn value() -> u8 { true }')
    run("check", error=True)
    return shape


if __name__ == "__main__":
    for host in (False, True):
        for kind in ('["rlib","cdylib"]', '["cdylib","rlib"]'):
            with tempfile.TemporaryDirectory() as tmp:
                stock = exercise(Path(tmp) / "reference", os.environ.get("STOCK", "1.100.0"), kind, host, False)
                actual = exercise(Path(tmp) / "candidate", sys.argv[1], kind, host, True)
                assert stock == actual, (kind, host, stock, actual)
    print("PASS")
