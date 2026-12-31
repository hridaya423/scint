"""Build the opt-in x86-64 Scint driver from a clean, prepared Linux source tree."""

import argparse
import hashlib
import json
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
# The bootstrap standard library still requires the earlier Scint compiler above.
RUST_CHECKOUT = "98fbc0e671da31ca88f820f2a3d7116a561efd1b"
CARGO = "d703c373f7d6f1f088593454d28ccb11fb12708d"
TRAIN = ("mini-redis", "serde", "heapless")


def output(*cmd):
    return subprocess.check_output(cmd, text=True).strip()


def run(*cmd, **kw):
    subprocess.run(cmd, check=True, **kw)


def check_linkage(path):
    deps = output("ldd", "-r", path)
    if "libLLVM" in deps or "not found" in deps or "undefined symbol" in deps:
        raise SystemExit(deps)


def check_sources(rust, base, self_host):
    if (platform.system(), platform.machine()) != ("Linux", "x86_64"):
        raise SystemExit("Need an x86-64 Linux host")
    backtrace = output("git", "-C", rust, "rev-parse", "HEAD:library/backtrace")
    for path, revision in [
        (rust, RUST_CHECKOUT),
        (rust / "src/tools/cargo", CARGO),
        (rust / "library/backtrace", backtrace),
    ]:
        if output("git", "-C", path, "rev-parse", "HEAD") != revision or output(
            "git", "-C", path, "status", "--porcelain"
        ):
            raise SystemExit(f"Need a clean checkout at {revision} in {path}")
    version = output(base / "bin/rustc", "-vV").splitlines()
    if self_host:
        for tool in ("rustc", "rustdoc", "cargo"):
            check_linkage(base / "bin" / tool)
        if (
            version[0] != f"rustc {VERSION} ({RUST[:9]} 2026-11-09)"
            or f"host: {HOST}" not in version
            or f"commit-hash: {CARGO}" not in output(base / "bin/cargo", "-vV").splitlines()
        ):
            raise SystemExit(f"Expected a standalone Scint {VERSION} package in {base}")
    elif f"commit-hash: {RUST}" not in version:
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


def cargo_cmd(bootstrap):
    return [bootstrap / "bin/cargo"] if bootstrap else ["cargo", "+" + VERSION]


def compiler(rust, target, key, jobs, profile="", *, native_std=False, thin_lto=False, bootstrap=None, bolt=None, mimalloc=False, tool_lib=None, lld=None):
    flags = "--cap-lints=allow -Zunstable-options -Zbinary-dep-depinfo -Cforce-frame-pointers=no -Cprefer-dynamic=no"
    identity = hashlib.sha256(RUST.encode() + key.encode() + PATCH.read_bytes() + Path(__file__).read_bytes())
    if native_std:
        identity.update(b"native-std")
    allocator = "mimalloc" if mimalloc else "jemalloc"
    identity.update(allocator.encode())
    if lld:
        identity.update(hashlib.sha256((lld / "rust-lld").read_bytes()).digest())
    if bootstrap:
        identity.update(output(bootstrap / "bin/rustc", "-vV").encode())
    if thin_lto:
        flags += " -Zdylib-lto -Clto=thin -Cembed-bitcode=yes -Zdefault-visibility=protected"
    if bolt and not profile.startswith("-Cprofile-generate"):
        flags += " -Clink-arg=-Wl,--emit-relocs"
    env = dict(
        os.environ,
        __CARGO_DEFAULT_LIB_METADATA="scint-driver-" + identity.hexdigest(),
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
        CFG_VIRTUAL_RUST_SOURCE_BASE_DIR=f"/rustc/{identity.hexdigest()[:40] if native_std else RUST}",
        FILL_HASH=key,
        RUSTC_BOOTSTRAP="1",
        CARGO_INCREMENTAL="0",
        CARGO_PROFILE_RELEASE_DEBUG="0",
        CARGO_PROFILE_RELEASE_CODEGEN_UNITS="1" if thin_lto else "12",
        CARGO_TARGET_DIR=str(target),
        RUSTFLAGS=(flags + " " + profile).strip(),
    )
    env.pop("CFG_DEFAULT_LINKER_SELF_CONTAINED_LLD_CC", None)
    if lld:
        env["CFG_DEFAULT_LINKER_SELF_CONTAINED_LLD_CC"] = "1"
    if bootstrap:
        env.update(RUSTC=str(bootstrap / "bin/rustc"), RUSTDOC=str(bootstrap / "bin/rustdoc"))
    args = [
        *cargo_cmd(bootstrap),
        "build",
        "--locked",
        "--release",
        "-j",
        str(jobs),
        "-p",
        "rustc-main",
        "--features",
        f"rustc-main/{allocator},rustc-main/max_level_info",
    ]
    if not profile.startswith("-Cprofile-generate"):
        args.extend(["-p", "rustdoc-tool", "--features", "rustdoc-tool/max_level_info"])
    if profile or thin_lto:
        args.extend(["--target", HOST])
        target /= HOST
    if tool_lib is None:
        run(*args, cwd=rust, env=env)
    else:
        # Cargo can place dependencies outside release/deps. Only expose this build's crates.
        result = subprocess.run(
            [*args, "--message-format=json-render-diagnostics"], cwd=rust, env=env,
            check=True, stdout=subprocess.PIPE,
        )
        root = target.resolve()
        for line in result.stdout.splitlines():
            msg = json.loads(line)
            if msg["reason"] != "compiler-artifact":
                continue
            for file in map(Path, msg["filenames"]):
                if (file.suffix == ".rlib" and file.resolve().is_relative_to(root)) or (
                    file.suffix == ".so" and "proc-macro" in msg["target"]["kind"]
                ):
                    (tool_lib / file.name).symlink_to(file)
    return target / "release"


def copy_library(file, dest):
    # Cargo lists the unversioned export path for a dylib, even with versioned internal names.
    name = file.name
    if file.suffix == ".so":
        tag = re.search(r"\(SONAME\).*\[(lib[\w-]+-[a-f0-9]+\.so)\]", output("readelf", "-d", file))
        if not tag:
            raise SystemExit(f"Expected a versioned SONAME for {file}")
        name = tag[1]
    shutil.copy2(file, dest / name)


def install(build, base, dest, docs=True, lld=None):
    host = Path("lib/rustlib") / HOST
    shutil.copytree(base / host / "lib", dest / host / "lib")
    if lld:
        # Wild handles ordinary Cargo links. Keep rustc's own LLD for explicit
        # requests, linker scripts, and retries of unsupported Wild options.
        tools = dest / host / "bin"
        (tools / "gcc-ld").mkdir(parents=True)
        shutil.copy2(lld / "rust-lld", tools)
        stock = Path(output("rustc", "+" + VERSION, "--print", "sysroot"))
        shutil.copy2(stock / host / "bin/gcc-ld/ld.lld", tools / "gcc-ld")
        shutil.copytree(lld / "licenses", dest / "share/doc/lld")
        if "LLD 23.1.5 " not in output(tools / "gcc-ld/ld.lld", "--version"):
            raise SystemExit("Expected Rust 1.100.0's LLD 23.1.5")
    (dest / "bin").mkdir()
    copy_library(build / "librustc_driver.so", dest / "lib")
    tools = {"rustc": "rustc-main"}
    if docs:
        tools["rustdoc"] = "rustdoc-tool-binary"
    for tool, exe in tools.items():
        path = dest / "bin" / tool
        shutil.copy2(build / exe, path)
        check_linkage(path)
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


def companion_tools(rust, dest, sysroot, bootstrap, jobs):
    # rustc_private must see the bootstrap std and the new driver, even with rustc-dev installed.
    lib = Path("lib/rustlib") / HOST / "lib"
    if bootstrap:
        files = (bootstrap / lib).iterdir()
    else:
        stock = Path(output("rustc", "+" + VERSION, "--print", "sysroot"))
        manifest = stock / "lib/rustlib" / f"manifest-rust-std-{HOST}"
        files = (stock / line.removeprefix("file:") for line in manifest.read_text().splitlines())
    for file in files:
        if file.suffix in {".rlib", ".rmeta", ".so"}:
            (sysroot / lib / file.name).symlink_to(file)
    driver, = (dest / "lib").glob("librustc_driver-*.so")
    (sysroot / lib / driver.name).symlink_to(driver)
    target = rust.parent / "build-tools"
    flags = [f"--sysroot={sysroot}", "--cap-lints=allow", "-Cprefer-dynamic=no", "-Clink-arg=-Wl,-rpath,$ORIGIN/../lib"]
    env = dict(
        os.environ,
        RUSTC_BOOTSTRAP="1",
        CARGO_TARGET_DIR=str(target),
        CARGO_PROFILE_RELEASE_DEBUG="0",
        CARGO_PROFILE_RELEASE_CODEGEN_UNITS="8",
        CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags),
        CFG_RELEASE=VERSION,
        CFG_RELEASE_CHANNEL="stable",
        CFG_COMPILER_HOST_TRIPLE=HOST,
    )
    if bootstrap:
        env.update(RUSTC=str(bootstrap / "bin/rustc"), RUSTDOC=str(bootstrap / "bin/rustdoc"))
    for tool, package, binary in [("clippy", "clippy", "clippy-driver"), ("fmt", "rustfmt-nightly", "rustfmt")]:
        subcommand = "cargo-" + tool
        run(
            *cargo_cmd(bootstrap), "build", "--locked", "--release", "--target", HOST, "-j", str(jobs),
            "-p", package, "--bin", binary, "--bin", subcommand,
            cwd=rust / "src/tools" / ("rustfmt" if tool == "fmt" else tool), env=env,
        )
        for name in (binary, subcommand):
            exe = dest / "bin" / name
            shutil.copy2(target / HOST / "release" / name, exe)
            check_linkage(exe)
            run(exe, "--version")
        if driver.name not in output("readelf", "-d", dest / "bin" / binary):
            raise SystemExit(f"{binary} did not link the installed driver")


def profile_runtime(compiler, target):
    # Rebuild Rust's profiler_builtins for this sysroot. Its C runtime is the
    # one from the pinned bootstrap, independent of the codegen backend.
    lib = Path(output(compiler, "--print", "sysroot")) / "lib/rustlib" / HOST / "lib"
    [source] = lib.glob("libprofiler_builtins-*.rlib")
    members = output("ar", "t", source).splitlines()
    if not any(name.endswith("InstrProfilingRuntime.o") for name in members):
        raise SystemExit(f"Missing profile runtime in {source}")
    target.mkdir(parents=True, exist_ok=True)
    archive = target / "libprofile.a"
    shutil.copyfile(source, archive)
    run("ar", "ds", archive, *(name for name in members if not name.endswith(".o") or name.endswith(".rcgu.o")))
    return archive


def standard_library(rust, compiler, jobs, stage, bootstrap=None):
    target = rust.parent / "build-std"
    lib = stage / "lib/rustlib" / HOST / "lib"
    lib.mkdir(parents=True)
    flags = ["-Zforce-unstable-if-unmarked", "-Cforce-frame-pointers=no"]
    # Bootstrap sets this so two otherwise compatible libstd builds cannot load each other's dylib.
    metadata = output(compiler, "-vV").split("commit-hash: ")[1].splitlines()[0]
    env = dict(
        os.environ,
        __CARGO_DEFAULT_LIB_METADATA=metadata,
        __CARGO_RUSTC_BOOTSTRAP_WS_REMAP=f"/rustc/{metadata}/library",
        LLVM_PROFILER_RT_LIB=str(profile_runtime(compiler, target)),
        RUSTC=str(compiler),
        RUSTC_BOOTSTRAP="1",
        CARGO_TARGET_DIR=str(target),
        CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags),
        CARGO_PROFILE_RELEASE_DEBUG="1",
        CARGO_PROFILE_RELEASE_CODEGEN_UNITS="1",
    )
    result = subprocess.run(
        [
            *cargo_cmd(bootstrap), "build", "--locked", "--release", "--target", HOST,
            # Cargo must pass both files to consumers when the rlib holds a metadata stub.
            "-Ztrim-paths", "-Zembed-metadata=no", "--config", "profile.release.trim-paths='all'",
            "-p", "sysroot", "--features", "backtrace,panic-unwind,profiler", "-j", str(jobs),
            "--message-format=json-render-diagnostics",
        ],
        cwd=rust / "library",
        env=env,
        stdout=subprocess.PIPE,
        check=True,
    )
    for line in result.stdout.splitlines():
        msg = json.loads(line)
        if msg["reason"] != "compiler-artifact":
            continue
        for file in map(Path, msg["filenames"]):
            if file.is_relative_to(target / HOST) and file.suffix in {".rlib", ".rmeta", ".so"}:
                if file.suffix == ".rlib" and os.fsencode(Path(msg["manifest_path"]).parent) + b"/" in file.read_bytes():
                    raise SystemExit(f"Local source path in {file.name}")
                copy_library(file, lib)
    for name in ("core", "std", "test", "proc_macro", "panic_abort", "panic_unwind", "compiler_builtins", "profiler_builtins"):
        archives = list(lib.glob(f"lib{name}-*.rlib"))
        if len(archives) != 1 or not archives[0].with_suffix(".rmeta").is_file():
            raise SystemExit(f"Expected one native lib{name} and its .rmeta in {lib}")
    if len(list(lib.glob("libstd-*.so"))) != 1:
        raise SystemExit("Expected a versioned shared standard library")
    probe = stage / "check.rs"
    probe.write_text('#[test] fn thread() { assert_eq!(std::thread::spawn(|| 17).join().unwrap(), 17); }')
    for flags in ([], ["-Cprefer-dynamic"]):
        run(compiler, "--sysroot", stage, "--test", *flags, probe, "-o", stage / "check")
        run(stage / "check", env=dict(os.environ, LD_LIBRARY_PATH=str(lib)))
    run(compiler, "--sysroot", stage, "--test", "-Cinstrument-coverage", probe, "-o", stage / "check")
    profile = stage / "check.profraw"
    run(stage / "check", env=dict(os.environ, LLVM_PROFILE_FILE=str(profile)))
    if not profile.stat().st_size:
        raise SystemExit("Empty coverage profile")
    probe.write_text("fn main() { [0][std::hint::black_box(1)]; }")
    run(compiler, "--sysroot", stage, "-g", probe, "-o", stage / "check")
    panic = subprocess.run(
        [stage / "check"], env=dict(os.environ, RUST_BACKTRACE="1"), stderr=subprocess.PIPE
    )
    if panic.returncode != 101 or b"core::panicking::panic_fmt" not in panic.stderr:
        raise SystemExit("Missing standard library frames in panic backtrace")


def profile_tools():
    stock = Path(output("rustc", "+" + VERSION, "--print", "sysroot"))
    profdata = stock / "lib/rustlib" / HOST / "bin/llvm-profdata"
    if not profdata.is_file():
        raise SystemExit("Install llvm-tools for " + VERSION)
    return stock / "bin/cargo", profdata


def train(rust, base, key, jobs, **options):
    work = rust.parent
    cargo, profdata = profile_tools()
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
            rust, tmp / "build", key, jobs, f"-Cprofile-generate={raw} -Cllvm-args=-vp-counters-per-site=8",
            **options,
        )
        os.environ["LLVM_PROFILE_FILE"] = str(tmp / "probe-%m.profraw")
        try:
            install(build, base, tmp / "tools", docs=False, lld=options["lld"])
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


def layout(work, dest, bolt, jobs):
    stock = Path(output("rustc", "+" + VERSION, "--print", "sysroot"))
    objcopy = stock / "lib/rustlib" / HOST / "bin/llvm-objcopy"
    # Profiles and Cargo targets can each fill a small build volume. TMPDIR selects the profile volume.
    with tempfile.TemporaryDirectory(prefix="scint-bolt-") as scratch:
        run(
            "bash", HERE / "layout-driver.sh", dest, scratch, objcopy,
            bolt / "bin/llvm-bolt", bolt / "bin/merge-fdata", "libbolt_rt_instr.a",
            "python3", HERE / "workloads.py", dest / "bin/rustc", stock / "bin/cargo",
            work / "training", work, str(jobs), "--offline", "--projects", *TRAIN,
        )
    for name in ("rustc", "rustdoc"):
        check_linkage(dest / "bin" / name)


def install_cargo(rust, bin_dir, jobs, bootstrap, pgo):
    work = rust.parent
    target = work / "build-cargo"
    cargo = bin_dir / "cargo"
    compiler = bin_dir / "rustc"
    env = dict(
        os.environ,
        SCINT_BUNDLED_RUSTC=str(compiler),
        CARGO_TARGET_DIR=str(target),
        CARGO_PROFILE_RELEASE_DEBUG="0",
        CARGO_PROFILE_RELEASE_CODEGEN_UNITS="10",
    )
    if bootstrap:
        env.update(RUSTC=str(compiler), RUSTDOC=str(bin_dir / "rustdoc"))

    def build(*flags):
        # An explicit target keeps profile instrumentation out of host build scripts and macros.
        run(
            *cargo_cmd(bootstrap), "build", "--locked", "--release", "-j", str(jobs),
            *(["--target", HOST] if flags else []),
            "-p", "cargo", "--bin", "cargo", "--features", "ohm-defaults",
            cwd=rust / "src/tools/cargo",
            env=dict(env, CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags)) if flags else env,
        )
        shutil.copy2(target / (HOST if flags else "") / "release/cargo", cargo)

    if pgo:
        _, profdata = profile_tools()
        with tempfile.TemporaryDirectory(dir=work) as scratch:
            tmp = Path(scratch)
            raw = tmp / "raw"
            raw.mkdir()
            build(f"-Cprofile-generate={raw}", "-Cllvm-args=-vp-counters-per-site=8")
            if any(raw.iterdir()):
                raise SystemExit("Cargo instrumentation ran before training")
            os.environ["LLVM_PROFILE_FILE"] = str(raw / "%4m.profraw")
            try:
                workloads.train(compiler, cargo, work / "training", tmp, TRAIN, min(8, jobs),
                                offline=True, cargo_host=HOST)
            finally:
                del os.environ["LLVM_PROFILE_FILE"]
            if not any(p.stat().st_size for p in raw.glob("*.profraw")):
                raise SystemExit("Training produced no Cargo profiles")
            profile = work / "cargo.profdata"
            run(profdata, "merge", "-o", profile, raw)
            run(profdata, "show", profile)
            build(f"-Cprofile-use={profile}")
    else:
        build()
    check_linkage(cargo)
    with tempfile.TemporaryDirectory(dir=work) as probe:
        run(cargo, "-vV", env=dict(os.environ, LLVM_PROFILE_FILE=str(Path(probe) / "%m.profraw")))
        if any(Path(probe).glob("*.profraw")):
            raise SystemExit("The installed Cargo is still instrumented")
    if compiler.read_bytes() not in cargo.read_bytes():
        raise SystemExit("Cargo did not embed the installed launcher")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path, help="Disposable clean workspace from prepare-sources.sh")
    parser.add_argument(
        "base", type=Path, help="Scint Linux distribution with matching standard library and Wild"
    )
    parser.add_argument("--pgo", action="store_true", help="Profile the driver and Cargo on three pinned projects")
    parser.add_argument("--native-std", action="store_true", help="Build the standard library with Scint")
    parser.add_argument("--tools", action="store_true", help="Build Clippy and rustfmt against this compiler")
    parser.add_argument("--build-wild", action="store_true", help="Rebuild Wild with the new Cargo and compiler")
    parser.add_argument("--self-host", action="store_true", help="Use a standalone Scint package to rebuild all Rust tools and std")
    parser.add_argument("--thin-lto", action="store_true", help="Optimize across compiler crates at link time")
    parser.add_argument("--lld", type=Path, metavar="DIR", help="Include the fallback linker from build-lld.sh")
    parser.add_argument("--mimalloc", action="store_true", help="Build rustc with the bundled mimalloc allocator (requires CMake)")
    parser.add_argument("--bolt", type=Path, metavar="DIR", help="Profile and reorder the driver with a BOLT installation")
    cpus = len(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else os.cpu_count() or 1
    parser.add_argument("-j", "--jobs", type=int, default=cpus)
    args = parser.parse_args()
    if args.mimalloc and not shutil.which("cmake"):
        parser.error("--mimalloc requires CMake on PATH")
    if args.self_host and args.pgo:
        parser.error("PGO requires a stock bootstrap compiler")
    if args.self_host and args.bolt:
        parser.error("BOLT cannot safely rewrite Scint's inline jump tables. Use --bolt only for stock bootstrap.")
    if args.bolt:
        args.bolt = args.bolt.resolve()
        for file in ("bin/llvm-bolt", "bin/merge-fdata", "lib/libbolt_rt_instr.a"):
            if not (args.bolt / file).is_file():
                parser.error(f"Missing BOLT component {args.bolt / file}")
    if args.lld:
        args.lld = args.lld.resolve()
        linker = args.lld / "rust-lld"
        if not (linker.is_file() and (args.lld / "licenses").is_dir()):
            parser.error("Use the output directory of build-lld.sh for --lld")
        if "libLLVM" in output("readelf", "-d", linker):
            parser.error("The standalone linker must run without libLLVM")
    work, base = args.work.resolve(), args.base.resolve()
    bootstrap = base if args.self_host else None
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
    check_sources(rust, base, args.self_host)
    if args.build_wild:
        run("bash", HERE / "check-shipped-sources.sh", "-", work / "wild")
    key = generator(rust)
    run("git", "-C", rust, "apply", PATCH)
    native_std = args.native_std or args.self_host
    options = dict(native_std=native_std, thin_lto=args.thin_lto, bootstrap=bootstrap, bolt=args.bolt, mimalloc=args.mimalloc, lld=args.lld)
    profile = train(rust, base, key, args.jobs, **options) if args.pgo else ""
    with tempfile.TemporaryDirectory(dir=work) as probe:
        sysroot = Path(probe) / "private"
        tool_lib = None
        if args.tools:
            tool_lib = sysroot / "lib/rustlib" / HOST / "lib"
            tool_lib.mkdir(parents=True)
        build = compiler(rust, work / "build-driver", key, args.jobs, profile, tool_lib=tool_lib, **options)
        os.environ["LLVM_PROFILE_FILE"] = str(Path(probe) / "%m.profraw")
        try:
            if native_std:
                stage = Path(probe) / "stage"
                install(build, base, stage, docs=False, lld=args.lld)
                base_std = Path(probe) / "sysroot"
                standard_library(rust, stage / "bin/rustc", args.jobs, base_std, bootstrap)
            else:
                base_std = base
            install(build, base_std, dest, lld=args.lld)
        finally:
            del os.environ["LLVM_PROFILE_FILE"]
        if any(Path(probe).glob("*.profraw")):
            raise SystemExit("The installed compiler is still instrumented")
        if args.tools:
            companion_tools(rust, dest, sysroot, bootstrap, args.jobs)
    bin_dir = dest / "bin"
    shutil.copy2(base / "bin/wild-ld", bin_dir)
    link = dest / "lib/rustlib" / HOST / "bin/wild-ld"
    link.mkdir(parents=True)
    shutil.copy2(bin_dir / "wild-ld", link / "ld.bfd")
    helpers = link.with_name("collect-tools")
    helpers.mkdir()
    for name in ("gnm", "gstrip"):
        shutil.copy2(HERE / "collect-tool.sh", helpers / name)
    if args.bolt:
        layout(work, dest, args.bolt, args.jobs)
    install_cargo(rust, bin_dir, args.jobs, bootstrap, args.pgo)
    if args.build_wild:
        target = work / "build-wild"
        run(
            bin_dir / "cargo", "build", "--locked", "--release", "-j", str(args.jobs),
            "-p", "wild-linker", "--bin", "wild",
            cwd=work / "wild",
            env=dict(
                os.environ, CARGO_TARGET_DIR=str(target),
                RUSTC=str(bin_dir / "rustc"), RUSTDOC=str(bin_dir / "rustdoc"),
            ),
        )
        wild = target / "release/wild"
        check_linkage(wild)
        if "0.11.0" not in output(wild, "--version"):
            raise SystemExit("Unexpected version of the rebuilt linker")
        for file in (bin_dir / "wild-ld", link / "ld.bfd"):
            shutil.copy2(wild, file)
    if native_std:
        driver = output(bin_dir / "rustc", "-vV").split("commit-hash: ")[1].splitlines()[0]
        (dest / "lib/rustlib" / HOST / "scint-native").write_text(f"{RUST_CHECKOUT} {driver} {key}\n")
    print(f"Experimental toolchain: {dest}")


if __name__ == "__main__":
    main()
