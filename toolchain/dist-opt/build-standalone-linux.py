"""Build the opt-in x86-64 Scint driver from a clean, prepared Linux source tree."""

import argparse
import hashlib
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tempfile

import workloads

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
PATCH = HERE.parent / "patches/v1/native/standalone-linux.patch"
HOST = "x86_64-unknown-linux-gnu"
VERSION = "1.100.0"
RUST = "fcb495d4281481c2f9fc34d69f61f0107e4df9af"
CARGO = "23ee0622d02f7565bdd2b39f9b0dd47236bb5549"
TRAIN = ("mini-redis", "serde", "heapless")


def output(*cmd):
    return subprocess.check_output(cmd, text=True).strip()


def run(*cmd, **kw):
    subprocess.run(cmd, check=True, **kw)


def check_sources(rust, base):
    if (platform.system(), platform.machine()) != ("Linux", "x86_64"):
        raise SystemExit("Need an x86-64 Linux host")
    backtrace = output("git", "-C", rust, "rev-parse", "HEAD:library/backtrace")
    for path, revision in [
        (rust, RUST),
        (rust / "src/tools/cargo", CARGO),
        (rust / "library/backtrace", backtrace),
    ]:
        if output("git", "-C", path, "rev-parse", "HEAD") != revision or output(
            "git", "-C", path, "status", "--porcelain"
        ):
            raise SystemExit(f"Need a clean checkout at {revision} in {path}")
    if f"commit-hash: {RUST}" not in output(base / "bin/rustc", "-vV").splitlines():
        raise SystemExit(f"Expected a matching Scint {VERSION} package in {base}")
    if "0.11.0" not in output(base / "bin/wild-ld", "--version"):
        raise SystemExit("Expected Wild 0.11.0")
    run("git", "-C", rust, "apply", "--check", PATCH)


def generator(rust):
    source = ROOT / "codegen"
    digest = hashlib.sha256()
    for file in sorted(source.glob("*/src/**/*.rs"), key=Path.as_posix):
        digest.update(file.read_bytes())
    key = digest.hexdigest()[:16]
    pins = dict(line.split() for line in (PATCH.parent.parent / "TREES").read_text().splitlines())
    if key != pins["codegen"]:
        raise SystemExit(f"Generator sources differ from TREES ({key})")
    dest = rust.parent / "in-tree"
    shutil.copytree(source, dest, ignore=shutil.ignore_patterns(".git", "target", "cases"))
    # The driver already depends on the backend. Link the same rlibs into both.
    lib = dest / "fill/src/lib.rs"
    body = lib.read_text().replace("extern crate rustc_driver;\n", "")
    deps = re.findall(r"^extern crate (rustc_\w+);", body, re.M)
    manifest = dest / "fill/Cargo.toml"
    text = manifest.read_text().replace('crate-type = ["dylib"]', 'crate-type = ["rlib"]')
    for name in deps:
        if name != "rustc_codegen_llvm":
            text += f'\n[dependencies.{name}]\npath = "../../rust/compiler/{name}"\n'
    manifest.write_text(text)
    # Scint's file-read classifier lives at the end of asm.rs in this pinned
    # revision. It depends only on the front end and rustc_codegen_ssa.
    asm = (rust / "compiler/rustc_codegen_llvm/src/asm.rs").read_text()
    shared = asm[asm.index("pub(crate) fn relink_inputs(") :]
    lib.with_name("relink.rs").write_text(
        """use rustc_ast::InlineAsmTemplatePiece;
use rustc_codegen_ssa::base::{MonoAsm, has_untracked_relink_inputs};
use rustc_hir::{self as hir, def_id::LOCAL_CRATE};
use rustc_middle::mir::{InlineAsmOperand, RelinkInputs, TerminatorKind};
use rustc_middle::ty::{self, Instance, Ty, TyCtxt};
use rustc_structures::{CrateType, NativeLibKind};
use rustc_target::spec::TargetTuple;
"""
        + shared
    )
    lib.write_text(body + "\nmod relink;\n")
    native = lib.with_name("native.rs")
    hook = "        partition(p);"
    if native.read_text().count(hook) != 1:
        raise SystemExit("Unexpected native provider setup")
    native.write_text(
        native.read_text().replace(
            hook, "        p.queries.ohm_relink_inputs = relink::relink_inputs;\n" + hook
        )
    )
    return key


def compiler(rust, target, key, jobs, profile=""):
    flags = "--cap-lints=allow -Zunstable-options -Zbinary-dep-depinfo -Cforce-frame-pointers=no -Cprefer-dynamic=no"
    identity = hashlib.sha256(RUST.encode() + key.encode() + PATCH.read_bytes() + Path(__file__).read_bytes())
    env = dict(
        os.environ,
        CFG_COMPILER_HOST_TRIPLE=HOST,
        CFG_LIBDIR_RELATIVE="lib",
        RUSTC_INSTALL_BINDIR="bin",
        CFG_RELEASE=VERSION,
        CFG_RELEASE_CHANNEL="stable",
        CFG_VER_DATE="2026-11-09",
        DOC_RUST_LANG_ORG_CHANNEL=VERSION,
        CFG_VERSION=f"{VERSION} ({RUST[:9]} 2026-11-09)",
        CFG_DEFAULT_CODEGEN_BACKEND="scint",
        CFG_DISABLE_UNSTABLE_FEATURES="1",
        CFG_VER_HASH=identity.hexdigest()[:40],
        FILL_HASH=key,
        RUSTC_BOOTSTRAP="1",
        CARGO_INCREMENTAL="0",
        CARGO_PROFILE_RELEASE_DEBUG="0",
        CARGO_PROFILE_RELEASE_CODEGEN_UNITS="12",
        CARGO_TARGET_DIR=str(target),
        RUSTFLAGS=(flags + " " + profile).strip(),
    )
    args = [
        "cargo",
        "+" + VERSION,
        "build",
        "--locked",
        "--release",
        "-j",
        str(jobs),
        "-p",
        "rustc-main",
        "--features",
        "rustc-main/jemalloc,rustc-main/max_level_info",
    ]
    if not profile.startswith("-Cprofile-generate"):
        args.extend(["-p", "rustdoc-tool", "--features", "rustdoc-tool/max_level_info"])
    if profile:
        args.extend(["--target", HOST])
        target /= HOST
    run(*args, cwd=rust, env=env)
    return target / "release"


def install(build, base, dest, docs=True):
    host = Path("lib/rustlib") / HOST
    shutil.copytree(base / host / "lib", dest / host / "lib")
    (dest / "bin").mkdir()
    shutil.copy2(build / "librustc_driver.so", dest / "lib")
    tools = {"rustc": "rustc-main"}
    if docs:
        tools["rustdoc"] = "rustdoc-tool-binary"
    for tool, exe in tools.items():
        path = dest / "bin" / tool
        shutil.copy2(build / exe, path)
        deps = output("ldd", "-r", path)
        if "libLLVM" in deps or "not found" in deps or "undefined symbol" in deps:
            raise SystemExit(deps)
        run(path, "-vV")
    if output(dest / "bin/rustc", "--print", "sysroot") != str(dest):
        raise SystemExit("Driver selected a different sysroot")
    with tempfile.TemporaryDirectory(dir=dest.parent) as probe:
        source = Path(probe) / "probe.rs"
        exe = source.with_suffix("")
        source.write_text('fn main() { println!("{}", (1..=100000u64).sum::<u64>()); }')
        run(dest / "bin/rustc", "-O", source, "-o", exe)
        if output(exe) != "5000050000":
            raise SystemExit("Failed the native compiler probe")


def train(rust, base, key, jobs):
    work = rust.parent
    stock = Path(output("rustc", "+" + VERSION, "--print", "sysroot"))
    cargo = stock / "bin/cargo"
    profdata = stock / "lib/rustlib" / HOST / "bin/llvm-profdata"
    if not profdata.is_file():
        raise SystemExit("Install llvm-tools for " + VERSION)
    for project, _, _ in workloads.projects(work / "training", TRAIN):
        if not (project / ".git").exists():
            raise SystemExit(f"Missing pinned training checkout at {project}")
        run(
            cargo,
            "metadata",
            "--format-version=1",
            "--filter-platform",
            HOST,
            "--frozen",
            cwd=project,
            stdout=subprocess.DEVNULL,
        )
    merged = work / "scint.profdata"
    with tempfile.TemporaryDirectory(dir=work) as scratch:
        tmp = Path(scratch)
        raw = tmp / "raw"
        raw.mkdir()
        # The default counter pool overflowed while recording indirect calls in the driver.
        build = compiler(
            rust, tmp / "build", key, jobs, f"-Cprofile-generate={raw} -Cllvm-args=-vp-counters-per-site=8"
        )
        os.environ["LLVM_PROFILE_FILE"] = str(tmp / "probe-%m.profraw")
        try:
            install(build, base, tmp / "tools", docs=False)
            if not any(p.stat().st_size for p in tmp.glob("probe-*.profraw")) or any(raw.iterdir()):
                raise SystemExit("Invalid instrumented build")
            os.environ["LLVM_PROFILE_FILE"] = str(raw / "%8m.profraw")
            workloads.train(tmp / "tools/bin/rustc", cargo, work / "training", tmp, TRAIN, jobs, offline=True)
        finally:
            os.environ.pop("LLVM_PROFILE_FILE", None)
        if not any(p.stat().st_size for p in raw.glob("*.profraw")):
            raise SystemExit("Training produced no compiler profiles")
        run(profdata, "merge", "-o", merged, raw)
        run(profdata, "show", merged)
    return f"-Cprofile-use={merged}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path, help="Disposable clean workspace from prepare-sources.sh")
    parser.add_argument(
        "base", type=Path, help="Scint Linux distribution with matching standard library and Wild"
    )
    parser.add_argument("--pgo", action="store_true", help="Profile the driver on three pinned projects")
    parser.add_argument("-j", "--jobs", type=int, default=len(os.sched_getaffinity(0)))
    args = parser.parse_args()
    work, base = args.work.resolve(), args.base.resolve()
    rust, dest = work / "rust", work / "standalone"
    if args.jobs < 1 or any((work / d).exists() for d in ("standalone", "in-tree", "scint.profdata")):
        parser.error("Use a fresh prepared workspace and at least one job")
    for name in (
        "RUSTC",
        "RUSTDOC",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "RUSTC_BOOTSTRAP",
        "RUSTFLAGS",
        "CARGO_BUILD_RUSTFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_BUILD_TARGET",
        "CARGO_BUILD_BUILD_DIR",
        "CARGO_TARGET_DIR",
        "SCINT_BUNDLED_RUSTC",
        "SCINT_FRONTEND_THREADS",
        "LLVM_PROFILE_FILE",
    ):
        os.environ.pop(name, None)
    os.environ["RUSTUP_TOOLCHAIN"] = VERSION
    check_sources(rust, base)
    key = generator(rust)
    run("git", "-C", rust, "apply", PATCH)
    profile = train(rust, base, key, args.jobs) if args.pgo else ""
    build = compiler(rust, work / "build-driver", key, args.jobs, profile)
    with tempfile.TemporaryDirectory(dir=work) as probe:
        os.environ["LLVM_PROFILE_FILE"] = str(Path(probe) / "%m.profraw")
        try:
            install(build, base, dest)
        finally:
            del os.environ["LLVM_PROFILE_FILE"]
        if any(Path(probe).iterdir()):
            raise SystemExit("The installed compiler is still instrumented")
    bin_dir = dest / "bin"
    shutil.copy2(base / "bin/wild-ld", bin_dir)
    link = dest / "lib/rustlib" / HOST / "bin/wild-ld"
    link.mkdir(parents=True)
    shutil.copy2(bin_dir / "wild-ld", link / "ld.bfd")
    target = work / "build-cargo"
    env = dict(
        os.environ,
        SCINT_BUNDLED_RUSTC=str(bin_dir / "rustc"),
        CARGO_TARGET_DIR=str(target),
        CARGO_PROFILE_RELEASE_DEBUG="0",
        CARGO_PROFILE_RELEASE_CODEGEN_UNITS="10",
    )
    run(
        "cargo",
        "+" + VERSION,
        "build",
        "--locked",
        "--release",
        "-j",
        str(args.jobs),
        "-p",
        "cargo",
        "--bin",
        "cargo",
        "--features",
        "ohm-defaults",
        cwd=rust / "src/tools/cargo",
        env=env,
    )
    shutil.copy2(target / "release/cargo", bin_dir)
    if (bin_dir / "rustc").read_bytes() not in (bin_dir / "cargo").read_bytes():
        raise SystemExit("Cargo did not embed the installed launcher")
    print(f"Experimental toolchain: {dest}")


if __name__ == "__main__":
    main()
