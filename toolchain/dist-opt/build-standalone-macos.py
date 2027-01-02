"""Build a relocatable Apple Silicon compiler with Scint as its only backend."""

import argparse
import hashlib
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile

import apple_std
import workloads
from in_tree import generator

HERE = Path(__file__).resolve().parent
PATCHES = HERE.parent / "patches/v1"
HOST = "aarch64-apple-darwin"
VERSION = "1.100.0"
# The bootstrap sysroot uses Scint metadata v12. Stock 1.100 ships v11.
BASE = "1c1b861ee73e729678ecc9099822ef61e84f8e78"
STOCK = "0ef1bc386059596dada8fb65b50425aab2ea637a"


def output(*cmd):
    return subprocess.check_output(cmd, text=True).strip()


def run(*cmd, **kw):
    subprocess.run(cmd, check=True, **kw)


def prepare(root):
    rust = root / "rust"
    cargo = rust / "src/tools/cargo"
    root.mkdir(parents=True, exist_ok=True)
    rust.mkdir()
    run("git", "init", "-q", rust)
    run("git", "init", "-q", cargo)
    run("bash", HERE / "apply-all-scint-patches.sh", env=dict(os.environ, SCINT_RUST_SRC=str(rust)))
    run("git", "-C", rust, "submodule", "update", "--init", "--depth=1", "library/backtrace")
    for patch in (
        "rustc-macos.patch", "native/rustc-apfs.patch", "native/standalone-linux.patch",
        "native/rustc-apple-allocator.patch", "native/rustc-apple-macros.patch",
        "native/rustc-apple-types.patch", "native/rustc-apple-buckets.patch",
        "native/rustc-apple-dylibs.patch",
    ):
        run("git", "-C", rust, "apply", "--index", PATCHES / patch)
    for build in ("compiler/rustc/build.rs", "src/tools/rustdoc/build.rs"):
        path = rust / build
        text = path.read_text()
        if text.count("$ORIGIN/../lib") != 1:
            raise SystemExit(f"Unexpected driver rpath in {path}")
        path.write_text(text.replace("$ORIGIN/../lib", "@executable_path/../lib"))
        run("git", "-C", rust, "add", build)
    return rust


def build(rust, target, jobs, *, profile=None, generate=None, native_std=False, key=None, thin_lto=False, bootstrap=None):
    key = key or generator(rust)
    tree = output("git", "-C", rust, "write-tree")
    identity = hashlib.sha256((tree + key).encode() + Path(__file__).read_bytes())
    if bootstrap:
        identity.update((bootstrap / "lib/rustlib" / HOST / "scint-native").read_bytes())
    if native_std:
        identity.update(Path(apple_std.__file__).read_bytes())
    if thin_lto:
        identity.update(b"thin-lto")
    if profile:
        with profile.open("rb") as f:
            for chunk in iter(lambda: f.read(1024 * 1024), b""):
                identity.update(chunk)
    elif generate:
        identity.update(b"training")
    identity = identity.hexdigest()[:40]
    env = dict(
        os.environ,
        __CARGO_DEFAULT_LIB_METADATA="scint-darwin-" + tree,
        CFG_COMPILER_HOST_TRIPLE=HOST,
        CFG_LIBDIR_RELATIVE="lib",
        CFG_RELEASE=VERSION,
        CFG_RELEASE_CHANNEL="stable",
        CFG_VER_DATE="2026-11-09",
        DOC_RUST_LANG_ORG_CHANNEL=VERSION,
        CFG_VERSION=f"{VERSION} ({(identity if native_std else BASE)[:9]} 2026-11-09)",
        CFG_DEFAULT_CODEGEN_BACKEND="scint",
        CFG_DISABLE_UNSTABLE_FEATURES="1",
        CFG_VER_HASH=identity,
        CFG_VIRTUAL_RUST_SOURCE_BASE_DIR=f"/rustc/{STOCK}",
        RUSTC_INSTALL_BINDIR="bin",
        FILL_HASH=key,
        RUSTC_BOOTSTRAP="1",
        CARGO_INCREMENTAL="0",
        CARGO_PROFILE_RELEASE_DEBUG="0",
        CARGO_TARGET_DIR=str(target),
        RUSTFLAGS="--cap-lints=allow -Zunstable-options -Zbinary-dep-depinfo -Cprefer-dynamic=no",
    )
    if thin_lto:
        env["CARGO_PROFILE_RELEASE_CODEGEN_UNITS"] = "1"
        env["RUSTFLAGS"] += " -Zdylib-lto -Clto=thin -Cembed-bitcode=yes"
    if generate or profile:
        # Apple Clang and Rust can use incompatible profile record sizes. Only
        # instrument Rust code, otherwise the merged Mach-O section is unreadable.
        mode = "generate" if generate else "use"
        for name in ("CFLAGS", "CXXFLAGS"):
            env[name] = f"{env.get(name, '')} -fno-profile-{mode}".strip()
        path = str((generate or profile).resolve())
        if " " in path:
            raise ValueError("The profile path must be a single rustc argument")
        env["RUSTFLAGS"] += f" -Cprofile-{mode}={path} -Cllvm-args=-disable-vp"
    cargo = ["cargo", "+" + VERSION]
    if bootstrap:
        cargo = [bootstrap / "bin/cargo"]
        trace = target.parent / "native-driver.tsv"
        trace.write_text("")
        env.update(RUSTC=str(bootstrap / "bin/rustc"), RUSTDOC=str(bootstrap / "bin/rustdoc"),
                   FILL_LOG=str(trace))
    run(
        *cargo, "build", "--locked", "--release", "-j", str(jobs),
        "-p", "rustc-main", "--features", "rustc-main/max_level_info",
        "-p", "rustdoc-tool", "--features", "rustdoc-tool/max_level_info",
        env=env, cwd=rust,
    )
    if bootstrap:
        rows = trace.read_text().splitlines()
        required = {"rustc_driver", "rustc_main", "rustdoc", "rustdoc_tool_binary", "fill"}
        if not required.issubset(r.partition(".")[0] for r in rows) or any(
            not r.endswith("\tours") for r in rows
        ):
            raise SystemExit(f"Missing native driver evidence in {trace}")
        print(f"Built {len(rows)} native compiler codegen units")
    return target / "release", identity, key


def install(build_dir, base, dest, *, rust=None, stock=None, jobs=1):
    dest.mkdir()
    (dest / "bin").mkdir()
    lib = Path("lib/rustlib") / HOST / "lib"
    (dest / lib).mkdir(parents=True)
    tools = dest / lib.parent / "bin"
    tools.mkdir()
    shutil.copy2(HERE / "strip-apple.sh", tools / "rust-objcopy")
    driver = build_dir / "librustc_driver.dylib"
    name = output("otool", "-D", driver).splitlines()[1]
    if not Path(name).name.startswith("librustc_driver"):
        raise SystemExit(f"Unexpected driver install name {name}")
    library = dest / "lib" / Path(name).name
    relocatable = "@rpath/" + library.name
    shutil.copy2(driver, library)
    if name != relocatable:
        run("install_name_tool", "-id", relocatable, library)
        run("codesign", "--force", "--sign", "-", library)
    for binary, source in (("rustc", "rustc-main"), ("rustdoc", "rustdoc-tool-binary")):
        path = dest / "bin" / binary
        shutil.copy2(build_dir / source, path)
        if name != relocatable:
            run("install_name_tool", "-change", name, relocatable, path)
            run("codesign", "--force", "--sign", "-", path)
        for executable in [path, library]:
            deps = output("otool", "-L", executable)
            print(deps)
            if "libLLVM" in deps or "rustc_codegen_llvm" in deps or str(build_dir) in deps:
                raise SystemExit("Unexpected dependency in native toolchain")
            run("codesign", "--verify", executable)
        run(path, "-vV")
    compiler = dest / "bin/rustc"
    if Path(output(compiler, "--print", "sysroot")).resolve() != dest:
        raise SystemExit("Compiler selected the wrong standard library")
    if base is None:
        apple_std.standard_library(rust, stock, dest, jobs)
    else:
        for file in sorted((base / lib).iterdir()):
            if file.suffix in {".rlib", ".rmeta"} or file.match("libstd-*.dylib"):
                shutil.copy2(file, dest / lib / file.name)
    apple_std.check_install(dest)
    with tempfile.TemporaryDirectory(dir=dest.parent) as probe:
        source = Path(probe) / "probe.rs"
        exe = source.with_suffix("")
        source.write_text('fn main() { println!("{}", (1..=100000u64).sum::<u64>()); }')
        run(compiler, "-O", "-Cstrip=debuginfo", source, "-o", exe)
        run("codesign", "--verify", exe)
        if output(exe) != "5000050000":
            raise SystemExit("Standalone probe failed")


TRAINING = ("fd", "mini-redis", "serde", "heapless")


def training_set(dest, cargo):
    for line in (HERE / "training.txt").read_text().splitlines():
        fields = line.partition("#")[0].split()
        if not fields or fields[0] not in TRAINING:
            continue
        name, repository, revision = fields[:3]
        project = dest / name
        run("git", "init", "-q", project)
        run("git", "fetch", "-q", "--depth=1", f"https://github.com/{repository}.git",
            revision, cwd=project)
        run("git", "checkout", "-q", "--detach", revision, cwd=project)
        manifest = project / "Cargo.toml"
        source = manifest.read_text()
        if "[workspace]" not in source:
            source += "\n[workspace]\n"
        if "[profile.dev]" not in source:
            source += '\n[profile.dev]\ndebug = "line-tables-only"\n[profile.dev.package."*"]\ndebug = false\n'
        manifest.write_text(source)
        lock = HERE / "training-locks" / f"{name}.lock"
        if lock.is_file():
            shutil.copyfile(lock, project / "Cargo.lock")
        run(cargo, "fetch", "--locked", "--target", HOST, cwd=project)


def train(rust, stock, base, jobs):
    profdata = stock / "lib/rustlib" / HOST / "bin/llvm-profdata"
    if not profdata.is_file():
        raise SystemExit(f"Install llvm-tools for Rust {VERSION} before training")
    cargo = stock / "bin/cargo"
    profile = rust.parent / "compiler.profdata"
    with tempfile.TemporaryDirectory(dir=rust.parent) as scratch:
        work = Path(scratch)
        training_set(work, cargo)
        raw = work / "raw"
        raw.mkdir()
        artifacts, _, key = build(rust, work / "instrumented", jobs, generate=raw,
                                  native_std=base is None)
        package = work / "stage"
        previous = os.environ.get("LLVM_PROFILE_FILE")
        try:
            # Keep the bootstrap and relocation probes out of the training set.
            os.environ["LLVM_PROFILE_FILE"] = str(work / "bootstrap-%4m.profraw")
            install(artifacts, base, package, rust=rust, stock=stock, jobs=jobs)
            os.environ["LLVM_PROFILE_FILE"] = str(raw / "%4m.profraw")
            workloads.train(package / "bin/rustc", cargo, work, work, TRAINING, jobs, offline=True)
        finally:
            if previous is not None:
                os.environ["LLVM_PROFILE_FILE"] = previous
            else:
                del os.environ["LLVM_PROFILE_FILE"]
        run(profdata, "merge", "-j", str(min(4, jobs)), "-o", profile, raw)
        run(profdata, "show", profile)
    return profile, key


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="new build directory")
    parser.add_argument("dest", type=Path, help="new toolchain directory")
    parser.add_argument("--thin-lto", action="store_true", help="optimize the driver across crate boundaries")
    parser.add_argument("--base", type=Path, help="use a matching bootstrap sysroot for comparison")
    parser.add_argument("-j", type=int, default=os.cpu_count())
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--self-host", type=Path, metavar="TOOLCHAIN",
                       help="use a complete native Scint toolchain to build the compiler and standard library")
    group.add_argument("--profile", type=Path, help="optimized IR profile from llvm-profdata merge")
    group.add_argument("--generate", type=Path, help="emit training profiles into this directory")
    group.add_argument("--train", action="store_true", help="profile the compiler on four held-out projects")
    args = parser.parse_args()
    if args.j < 1:
        parser.error("Expected a positive job count")
    if (platform.system(), platform.machine()) != ("Darwin", "arm64"):
        parser.error("Requires Apple Silicon")
    bootstrap = args.self_host.resolve() if args.self_host else None
    if bootstrap:
        if args.base or args.thin_lto:
            parser.error("--self-host requires native std and does not support LLVM ThinLTO")
        marker = bootstrap / "lib/rustlib" / HOST / "scint-native"
        if not marker.is_file() or not (bootstrap / "bin/cargo").is_file():
            parser.error("Expected Scint with native std and Cargo")
        std, driver, _ = marker.read_text().split()
        version = output(bootstrap / "bin/rustc", "-vV").splitlines()
        if std != driver or not {f"commit-hash: {driver}", f"host: {HOST}", f"release: {VERSION}"}.issubset(version):
            parser.error(f"Expected a matching native Scint {VERSION} toolchain")
        stock = bootstrap
    else:
        stock = Path(output("rustc", "+" + VERSION, "--print", "sysroot"))
        if f"commit-hash: {STOCK}" not in output(stock / "bin/rustc", "-vV").splitlines():
            parser.error(f"Expected stock Rust {VERSION}")
    base = args.base.resolve() if args.base else None
    if base and f"commit-hash: {BASE}" not in output(base / "bin/rustc", "-vV").splitlines():
        parser.error(f"Expected the Scint bootstrap built at {BASE}")
    root, dest = args.root.resolve(), args.dest.resolve()
    if dest.exists():
        parser.error("Output already exists")
    rust = prepare(root)
    key = None
    if args.train:
        args.profile, key = train(rust, stock, base, args.j)
    if args.generate:
        args.generate.mkdir(parents=True, exist_ok=True)
        os.environ["LLVM_PROFILE_FILE"] = str(args.generate.resolve() / "%4m.profraw")
    artifacts, identity, key = build(
        rust, root / "target", args.j, profile=args.profile, generate=args.generate, native_std=base is None,
        key=key, thin_lto=args.thin_lto, bootstrap=bootstrap,
    )
    with tempfile.TemporaryDirectory(dir=dest.parent) as temp:
        package = Path(temp) / "stage"
        install(artifacts, base, package, rust=rust, stock=stock, jobs=args.j)
        package.rename(dest)
    if Path(output(dest / "bin/rustc", "--print", "sysroot")).resolve() != dest:
        raise SystemExit("Relocated compiler selected the wrong sysroot")
    run(dest / "bin/rustdoc", "-vV")
    std = BASE if base else identity
    (dest / "lib/rustlib" / HOST / "scint-native").write_text(f"{std} {identity} {key}\n")


if __name__ == "__main__":
    main()
