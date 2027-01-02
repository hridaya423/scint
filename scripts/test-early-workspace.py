#!/usr/bin/env python3
"""Run with python3 scripts/test-early-workspace.py TOOLCHAIN on Linux or Apple Silicon."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile


def exercise(tc, root, *, jobs=8, selected=True, **settings):
    (root / "Cargo.toml").write_text(
        '[workspace]\nmembers = ["leaf", "app"]\nresolver = "3"\n'
        '[profile.dev]\ndebug = "line-tables-only"\n[profile.dev.package."*"]\ndebug = false\n'
    )
    for crate, extra in [("leaf", ""), ("app", '[dependencies]\nleaf = {path="../leaf"}\n')]:
        (root / crate / "src").mkdir(parents=True)
        (root / crate / "Cargo.toml").write_text(
            f'[package]\nname = "{crate}"\nversion = "1.0.0"\nedition = "2024"\n{extra}'
        )
    (root / "app/src/main.rs").write_text('fn main() { println!("{:?}", leaf::row()); }')
    source = root / "leaf/src/lib.rs"
    env = {k: v for k, v in os.environ.items() if not k.startswith(("CARGO_", "RUSTC", "SCINT_", "RUSTFLAGS"))}
    # Cargo turns incremental compilation off when either CI marker is present.
    # Test the local default and each CI default on every host.
    env.pop("CI", None)
    env.pop("TF_BUILD", None)
    env.update(
        CARGO_HOME=str(root / "cargo"), XDG_CACHE_HOME=str(root / "cache"),
        SCINT_KEPT_SESSIONS="0", SCINT_RESIDENT="0", **settings,
    )

    def build(threads, *, early=False, fail=False):
        cmd = ["cargo", "+" + tc, "build", "--offline", "-vv", "-j", str(threads)]
        cmd.extend(["-p", "app"] if selected else ["--workspace"])
        p = subprocess.run(cmd, env=env, cwd=root, text=True, capture_output=True, timeout=60)
        assert p.returncode == (101 if fail else 0), p.stderr
        assert p.stderr.split().count("--scint=early-start") == (2 if early else 0), p.stderr
        if fail:
            assert "E0308" in p.stderr, p.stderr
        return p.stderr

    source.write_text("pub fn row() -> [u32; 1] { [7] }")
    build(jobs, early=selected and jobs == 8 and not settings)
    if settings or not selected or jobs != 8:
        return
    exe = root / "target/debug/app"
    assert subprocess.check_output([exe]) == b"[7]\n"
    assert build(1).count("Fresh ") == 2
    source.write_text("pub fn row() -> [u32; 2] { [false, true] }")
    build(8, fail=True)
    source.write_text("pub fn row() -> [u32; 2] { [12, 13] }")
    build(8)
    assert subprocess.check_output([exe]) == b"[12, 13]\n"


if __name__ == "__main__":
    for opts in [
        {},
        dict(jobs=7),
        dict(selected=False),
        dict(SCINT_EARLY_START="0"),
        dict(SCINT_EARLY_OWN="0"),
        dict(RUSTFLAGS="-Cdebuginfo=1"),
        dict(CARGO_ENCODED_RUSTFLAGS="-Cdebug-assertions=yes"),
        dict(CI="true"),
        dict(TF_BUILD="true"),
        dict(CARGO_INCREMENTAL="0"),
        dict(CARGO_PROFILE_DEV_OPT_LEVEL="1"),
    ]:
        with tempfile.TemporaryDirectory(prefix="scint-early-") as tmp:
            exercise(sys.argv[1], Path(tmp), **opts)
        print("ok", opts or "cold build, fresh repeat, invalid edit and repair")
