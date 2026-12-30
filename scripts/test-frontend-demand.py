#!/usr/bin/env python3
"""Exercise the Linux frontend scheduler with real rustc workers.

Run with python3 scripts/test-frontend-demand.py TOOLCHAIN [STOCK].
A proc macro sees the arguments rustc received. Cargo -v shows the plan
before the queue has chosen the frontend width.
"""

from collections import Counter
from pathlib import Path
import os
import subprocess
import sys
import tempfile


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def project(root):
    def manifest(name):
        return f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2021"\n'

    write(root / "observer/Cargo.toml", manifest("observer") + "[lib]\nproc-macro=true\n")
    write(
        root / "observer/src/lib.rs",
        r"""
use proc_macro::TokenStream;
#[proc_macro]
pub fn record(input: TokenStream) -> TokenStream {
    let dir = std::path::PathBuf::from(std::env::var_os("PROBE_OUT").unwrap());
    let args: Vec<_> = std::env::args().filter(|arg| {
        arg.starts_with("--scint=threads=") || arg.starts_with("-Zthreads=")
    }).collect();
    std::fs::write(dir.join(input.to_string()), args.join(" ")).unwrap();
    TokenStream::new()
}
""",
    )
    leaves = [f"leaf{i}" for i in range(16)]
    for name in leaves:
        write(
            root / name / "Cargo.toml",
            manifest(name) + '[dependencies]\nobserver={path="../observer"}\n',
        )
        write(
            root / name / "src/lib.rs",
            f"observer::record!({name});\npub fn n() -> i32 {{ 1 }}\n" + "// padding\n" * 1800,
        )
    deps = "".join(f'{name}={{path="{name}"}}\n' for name in ["observer", *leaves])
    write(
        root / "Cargo.toml",
        manifest("driver")
        + """[workspace]
[profile.dev]
debug="line-tables-only"
[profile.dev.package."*"]
debug=false
[dependencies]
"""
        + deps,
    )
    expr = "+".join(name + "::n()" for name in leaves)
    write(
        root / "src/main.rs",
        "observer::record!(driver);\nfn main() { assert_eq!("
        + expr
        + ", 16); }\n"
        + "// padding\n" * 1800,
    )
    return leaves


def probe(toolchain, stock, root):
    leaves = project(root)
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.startswith(("SCINT_", "CARGO_", "RUSTC", "RUSTFLAGS"))
    }
    env.update(
        CARGO_HOME=str(root / "home"),
        XDG_CACHE_HOME=str(root / "cache"),
        SCINT_SHARED_CACHE="0",
        SCINT_ACTION_CACHE="0",
        SCINT_TARGET_SEED="0",
        SCINT_KEPT_SESSIONS="0",
        SCINT_RESIDENT="0",
        CARGO_NET_OFFLINE="true",
    )
    subprocess.run(
        ["cargo", "+" + stock, "generate-lockfile"], env=env, cwd=root, check=True, timeout=60
    )

    def build(label, jobs=8, **options):
        observed = root / label / "args"
        target = root / label / "target"
        observed.mkdir(parents=True)
        command = ["cargo", "+" + toolchain, "build", "-q", "--frozen", "-j", str(jobs)]
        subprocess.run(
            command,
            env=dict(env, PROBE_OUT=str(observed), CARGO_TARGET_DIR=str(target), **options),
            cwd=root,
            check=True,
            timeout=120,
        )
        subprocess.run([target / "debug/driver"], check=True, timeout=10)
        counts = Counter((observed / k).read_text() for k in leaves)
        last = (observed / "driver").read_text()
        print(label, dict(counts), "last", last, flush=True)
        return counts, last

    busy, last = build("wide")
    assert last.startswith("--scint=threads="), "Scint was not activated"
    for name, expected, settings in [
        ("one", "--scint=threads=1", dict(jobs=1)),
        ("requested", "--scint=threads=3", dict(SCINT_FRONTEND_THREADS="3")),
        ("small", "--scint=threads=1", dict(SCINT_SMALL_UNIT_KB="64")),
        ("static", "--scint=threads=4", dict(SCINT_ADAPTIVE_THREADS="0")),
        ("rustflags", "-Zthreads=2", dict(RUSTC_BOOTSTRAP="1", RUSTFLAGS="-Zthreads=2")),
    ]:
        counts, last = build(name, **settings)
        assert counts == {expected: len(leaves)} and last == expected, (name, counts, last)
    assert busy["--scint=threads=1"] >= len(leaves) - 8 + 1, (
        "ready crates competed with frontend workers"
    )


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="scint-demand-") as tmp:
        probe(sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else "1.100.0", Path(tmp))
