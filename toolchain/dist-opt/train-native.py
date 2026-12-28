#!/usr/bin/env python3
"""Build a profile-guided native compiler from a prepared Rust source tree."""

import hashlib
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import workloads

EXE = ".exe" if os.name == "nt" else ""
TOOLCHAIN = "1.100.0"
PROJECTS = ("fd", "mini-redis")
CLEAR = (
    "RUSTC RUSTDOC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER RUSTFLAGS CARGO_ENCODED_RUSTFLAGS "
    "CARGO_BUILD_RUSTFLAGS CARGO_TARGET_DIR CARGO_BUILD_TARGET CARGO_BUILD_BUILD_DIR "
    "SCINT_BUNDLED_RUSTC SCINT_TARGET_SEED SCINT_SHARED_CACHE SCINT_FRONTEND_THREADS "
    "RUSTUP_TOOLCHAIN RUSTUP_AUTO_INSTALL LLVM_PROFILE_FILE"
).split()


def die(message):
    sys.exit(f"train-native: {message}")


def output(args):
    return subprocess.check_output([str(a) for a in args], text=True).strip()


def run(args, **kw):
    print("+", " ".join(map(str, args)), flush=True)
    return subprocess.run([str(a) for a in args], check=True, **kw)


def clean_env(**values):
    env = os.environ.copy()
    for key in CLEAR:
        env.pop(key, None)
    env.update({k: str(v) for k, v in values.items()})
    return env


def stock_tools():
    rustc = Path(output(["rustup", "which", "--toolchain", TOOLCHAIN, "rustc"]))
    cargo = Path(output(["rustup", "which", "--toolchain", TOOLCHAIN, "cargo"]))
    info = dict(line.split(": ", 1) for line in output([rustc, "-vV"]).splitlines() if ": " in line)
    llvm = info.get("LLVM version", "")
    host = info["host"]
    if info.get("release") != TOOLCHAIN or not llvm:
        die(f"unexpected compiler {info}")
    profdata = (
        Path(output([rustc, "--print", "sysroot"])) / "lib/rustlib" / host / ("bin/llvm-profdata" + EXE)
    )
    if not profdata.is_file():
        die(f"missing {profdata}; rustup component add llvm-tools --toolchain {TOOLCHAIN}")
    pver = output([profdata, "--version"])
    pm = re.search(r"LLVM version (\S+)", pver)
    if not pm or not (pm.group(1) == llvm or pm.group(1).startswith(llvm + "-")):
        die(f"llvm-profdata mismatch: {pver}")
    print(f"rustc {TOOLCHAIN} LLVM {llvm}; llvm-profdata {pm.group(1)}")
    return host, cargo, profdata


def verify_compiler(compiler, tmp, instrumented):
    work = tmp / ("probe-gen" if instrumented else "probe-use")
    work.mkdir()
    src, exe = work / "probe.rs", work / ("probe" + EXE)
    src.write_text('fn main() { println!("{}", (1..=100000u64).sum::<u64>()); }\n')
    run(
        [compiler, "-O", src, "-o", exe],
        env=clean_env(LLVM_PROFILE_FILE=work / "%8m.profraw", TMP=tmp, TEMP=tmp),
    )
    found = [p for p in work.glob("*.profraw") if p.stat().st_size > 0]
    if instrumented != bool(found):
        die(f"{compiler}: {'no .profraw' if instrumented else 'still instrumented'}")
    if output([exe]) != "5000050000":
        die("stage 2 compiler made a broken probe binary")
    print(f"verified {'instrumented' if instrumented else 'profile-use'} stage 2 compiler")


def preflight(training, cargo):
    for name in PROJECTS:
        if not (training / name / ".git").exists():
            die(f"Expected a pinned checkout at {training / name}")
    for project, _, _ in workloads.projects(training, PROJECTS):
        run(
            [cargo, "metadata", "--format-version=1", "--frozen"],
            cwd=project,
            env=clean_env(RUSTUP_TOOLCHAIN=TOOLCHAIN, RUSTUP_AUTO_INSTALL="0"),
            stdout=subprocess.DEVNULL,
        )


def main():
    if len(sys.argv) != 2:
        die("usage: python train-native.py TRAINING_DIR")
    cwd, training = Path.cwd(), Path(sys.argv[1]).resolve()
    if not (cwd / "x.py").is_file():
        die(f"run from a rustc checkout containing x.py: {cwd}")
    host, cargo, profdata = stock_tools()
    preflight(training, cargo)
    pgo = cwd.parent / "pgo"
    raw = pgo / "raw"
    if os.name == "nt" and shutil.disk_usage(cwd).free < 15 << 30:
        die(f"Insufficient space for stage 2 on {cwd.anchor}")
    if raw.exists() and any(raw.iterdir()):
        die(f"profile directory is not empty: {raw}")
    raw.mkdir(parents=True, exist_ok=True)
    stage2 = cwd / "build" / host / "stage2/bin" / ("rustc" + EXE)
    with tempfile.TemporaryDirectory(prefix="train-native-", dir=pgo) as tmp_name:
        tmp = Path(tmp_name)
        build_env = clean_env(
            TMP=tmp, TEMP=tmp, RUSTUP_TOOLCHAIN=TOOLCHAIN, RUSTUP_AUTO_INSTALL="0", CARGO_INCREMENTAL="0"
        )

        def xbuild(mode, path, *targets):
            run(
                [
                    sys.executable,
                    "x.py",
                    "build",
                    "--stage",
                    "2",
                    "--set",
                    "build.profiler=true",
                    "--set",
                    f"pgo.rustc.{mode}={path.as_posix()}",
                    *targets,
                ],
                cwd=cwd,
                env=build_env,
            )
            if not stage2.is_file():
                die(f"stage 2 rustc not found: {stage2}")

        xbuild("generate", raw, "compiler/rustc", "library")
        verify_compiler(stage2, tmp, True)
        jobs = int(os.environ.get("JOBS", os.cpu_count() or 1))
        os.environ["LLVM_PROFILE_FILE"] = str(raw / "%8m.profraw")
        try:
            workloads.train(stage2, cargo, training, tmp, PROJECTS, jobs, offline=True)
        finally:
            del os.environ["LLVM_PROFILE_FILE"]
        profiles = [p for p in raw.glob("*.profraw") if p.stat().st_size > 0]
        if not profiles:
            die(f"training wrote no .profraw files in {raw}")
        print(
            f"training wrote {len(profiles)} .profraw files, {sum(p.stat().st_size for p in profiles)} bytes"
        )
        merged = pgo / "rustc.profdata"
        run([profdata, "merge", "-o", merged, raw])
        if not merged.is_file() or merged.stat().st_size == 0:
            die(f"merge produced no profile data: {merged}")
        print(run([profdata, "show", merged], capture_output=True, text=True).stdout.strip())
        print("sha256", hashlib.sha256(merged.read_bytes()).hexdigest())
        for info in (cwd / "build" / host).glob("stage*/.rustc_info.json"):
            info.unlink()
        xbuild(
            "use",
            merged,
            "compiler/rustc",
            "library",
            "src/tools/rustdoc",
            "src/tools/clippy",
            "src/tools/rustfmt",
            "rust-analyzer-proc-macro-srv",
        )
        verify_compiler(stage2, tmp, False)
    print(f"PGO training complete: {merged}")


if __name__ == "__main__":
    main()
