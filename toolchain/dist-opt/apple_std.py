"""Build the Darwin sysroot with the new compiler. Host build scripts use stage zero."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

HOST = "aarch64-apple-darwin"


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def run(*args, **kwargs):
    subprocess.run(args, check=True, **kwargs)


def profiler_runtime(stock, target):
    # Carry over the C profile runtime only. Rust metadata must come from this build.
    [source] = (stock / "lib/rustlib" / HOST / "lib").glob("libprofiler_builtins-*.rlib")
    members = [name for name in output("ar", "t", source).splitlines()
               if name.endswith(".o") and not name.endswith(".rcgu.o")]
    if not any(m.endswith("InstrProfilingRuntime.o") for m in members):
        raise SystemExit(f"Missing profile runtime in {source}")
    archive = target / "libprofile.a"
    with tempfile.TemporaryDirectory(dir=target) as objects:
        run("ar", "x", source, *members, cwd=objects)
        run("ar", "rcs", archive, *members, cwd=objects)
    return archive


def copy_artifacts(messages, target, lib):
    for line in messages.splitlines():
        item = json.loads(line)
        if item.get("reason") != "compiler-artifact":
            continue
        files = [Path(file) for file in item["filenames"]]
        for path in files:
            if not path.is_relative_to(target / HOST):
                continue
            if path.suffix == ".dylib":
                name = Path(output("otool", "-D", path).splitlines()[1]).name
                if not name.startswith("libstd-"):
                    raise SystemExit(f"Unexpected shared library {name}")
                dest = lib / name
                shutil.copy2(path, dest)
                run("install_name_tool", "-id", f"@rpath/{name}", dest)
                run("codesign", "--force", "--sign", "-", dest)
                run("codesign", "--verify", dest)
            elif path.suffix in (".rlib", ".rmeta"):
                # Cargo presents the workspace root's rlib by its unversioned alias.
                if path.name == "libsysroot.rlib":
                    [metadata] = [f for f in files if f.suffix == ".rmeta"]
                    path = metadata.with_suffix(".rlib")
                shutil.copy2(path, lib / path.name)


def standard_library(rust, stock, stage, jobs):
    target = stage.parent / "build-std"
    target.mkdir(parents=True, exist_ok=True)
    lib = stage / "lib/rustlib" / HOST / "lib"
    compiler = stage / "bin/rustc"
    metadata = output(compiler, "-vV").split("commit-hash: ")[1].splitlines()[0]
    wrapper = target / "for-std"
    wrapper.write_text("""#!/bin/bash
set -eu
shift
for arg in "$@"; do
    case "$arg" in
        --target|--target=*) exec "$TARGET_RUSTC" "$@" ;;
    esac
done
exec "$BOOT_RUSTC" "$@"
""")
    wrapper.chmod(0o755)
    log = target / "native.tsv"
    log.write_text("")
    env = dict(
        os.environ,
        __CARGO_DEFAULT_LIB_METADATA=metadata,
        __CARGO_RUSTC_BOOTSTRAP_WS_REMAP=f"/rustc/{metadata}/library",
        LLVM_PROFILER_RT_LIB=str(profiler_runtime(stock, target)),
        RUSTC=str(compiler),
        RUSTC_BOOTSTRAP="1",
        RUSTC_WRAPPER=str(wrapper),
        TARGET_RUSTC=str(compiler),
        BOOT_RUSTC=str(stock / "bin/rustc"),
        CARGO_TARGET_DIR=str(target),
        CARGO_ENCODED_RUSTFLAGS="-Zforce-unstable-if-unmarked",
        CARGO_PROFILE_RELEASE_DEBUG="1",
        CARGO_PROFILE_RELEASE_CODEGEN_UNITS="1",
        FILL_LOG=str(log),
    )
    messages = subprocess.check_output([
        stock / "bin/cargo", "build", "--locked", "--release", "--target", HOST,
        "-Ztrim-paths", "-Zembed-metadata=no", "--config", "profile.release.trim-paths='all'",
        "-p", "sysroot", "--features", "backtrace,panic-unwind,profiler",
        "-j", str(jobs), "--message-format=json-render-diagnostics",
    ], cwd=rust / "library", env=env, text=True)
    rows = log.read_text().splitlines()
    required = {"core", "alloc", "std", "test", "proc_macro", "compiler_builtins"}
    if not required.issubset(row.partition(".")[0] for row in rows) or any(
        not row.endswith("\tours") for row in rows
    ):
        raise SystemExit(f"Missing native code generation evidence in {log}")
    copy_artifacts(messages, target, lib)
    print(f"Built {len(rows)} native standard library codegen units")


def check_install(stage):
    lib = stage / "lib/rustlib" / HOST / "lib"
    for name in ("core", "std", "test", "proc_macro", "panic_abort", "panic_unwind",
                 "compiler_builtins", "profiler_builtins"):
        [archive] = lib.glob(f"lib{name}-*.rlib")
        if not archive.with_suffix(".rmeta").is_file():
            raise SystemExit(f"Missing metadata for {name}")
    if len(list(lib.glob("libstd-*.dylib"))) != 1:
        raise SystemExit("Expected a shared standard library")
    with tempfile.TemporaryDirectory(dir=stage.parent) as d:
        src = Path(d) / "thread.rs"
        exe = src.with_suffix("")
        src.write_text("""#[test]
fn unwind() {
    let child = std::thread::spawn(|| std::panic::catch_unwind(|| panic!("caught")));
    assert!(child.join().unwrap().is_err());
}
""")
        for flags in ([], ["-Cprefer-dynamic"]):
            run(stage / "bin/rustc", "--test", *flags, src, "-o", exe)
            run(exe, env=dict(os.environ, DYLD_LIBRARY_PATH=str(lib)), timeout=30)
