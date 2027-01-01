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
        "native/rustc-apple-allocator.patch",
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


def build(rust, target, jobs, *, profile=None, generate=None, native_std=False):
    key = generator(rust)
    tree = output("git", "-C", rust, "write-tree")
    identity = hashlib.sha256((tree + key).encode() + Path(__file__).read_bytes())
    if native_std:
        identity.update(Path(apple_std.__file__).read_bytes())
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
    run(
        "cargo", "+" + VERSION, "build", "--locked", "--release", "-j", str(jobs),
        "-p", "rustc-main", "--features", "rustc-main/max_level_info",
        "-p", "rustdoc-tool", "--features", "rustdoc-tool/max_level_info",
        env=env, cwd=rust,
    )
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="new build directory")
    parser.add_argument("dest", type=Path, help="new toolchain directory")
    parser.add_argument("--base", type=Path, help="use a matching bootstrap sysroot for comparison")
    parser.add_argument("-j", type=int, default=os.cpu_count())
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--profile", type=Path, help="optimized IR profile from llvm-profdata merge")
    group.add_argument("--generate", type=Path, help="emit training profiles into this directory")
    args = parser.parse_args()
    if (platform.system(), platform.machine()) != ("Darwin", "arm64"):
        parser.error("Requires Apple Silicon")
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
    if args.generate:
        args.generate.mkdir(parents=True, exist_ok=True)
        os.environ["LLVM_PROFILE_FILE"] = str(args.generate.resolve() / "%4m.profraw")
    artifacts, identity, key = build(
        rust, root / "target", args.j, profile=args.profile, generate=args.generate, native_std=base is None,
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
