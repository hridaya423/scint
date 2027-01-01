"""Build a relocatable Apple Silicon compiler with Scint as its only backend."""

import argparse
import hashlib
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile

from in_tree import generator

HERE = Path(__file__).resolve().parent
PATCHES = HERE.parent / "patches/v1"
HOST = "aarch64-apple-darwin"
VERSION = "1.100.0"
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
    for patch in ("rustc-macos.patch", "native/rustc-apfs.patch", "native/standalone-linux.patch"):
        run("git", "-C", rust, "apply", "--index", PATCHES / patch)
    for build in ("compiler/rustc/build.rs", "src/tools/rustdoc/build.rs"):
        path = rust / build
        text = path.read_text()
        if text.count("$ORIGIN/../lib") != 1:
            raise SystemExit(f"Unexpected driver rpath in {path}")
        path.write_text(text.replace("$ORIGIN/../lib", "@executable_path/../lib"))
        run("git", "-C", rust, "add", build)
    return rust


def build(rust, target, jobs):
    key = generator(rust)
    tree = output("git", "-C", rust, "write-tree")
    identity = hashlib.sha256((tree + key).encode() + Path(__file__).read_bytes()).hexdigest()[:40]
    env = dict(
        os.environ,
        __CARGO_DEFAULT_LIB_METADATA="scint-darwin-" + tree,
        CFG_COMPILER_HOST_TRIPLE=HOST,
        CFG_LIBDIR_RELATIVE="lib",
        CFG_RELEASE=VERSION,
        CFG_RELEASE_CHANNEL="stable",
        CFG_VER_DATE="2026-11-09",
        DOC_RUST_LANG_ORG_CHANNEL=VERSION,
        CFG_VERSION=f"{VERSION} ({STOCK[:9]} 2026-11-09)",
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
    run(
        "cargo", "+" + VERSION, "build", "--locked", "--release", "-j", str(jobs),
        "-p", "rustc-main", "--features", "rustc-main/max_level_info",
        "-p", "rustdoc-tool", "--features", "rustdoc-tool/max_level_info",
        env=env, cwd=rust,
    )
    return target / "release", identity, key


def install(build_dir, stock, dest):
    dest.mkdir()
    (dest / "bin").mkdir()
    manifest = stock / "lib/rustlib" / f"manifest-rust-std-{HOST}"
    for entry in manifest.read_text().splitlines():
        kind, _, path = entry.partition(":")
        if kind == "file" and path.startswith(f"lib/rustlib/{HOST}/lib/"):
            (dest / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(stock / path, dest / path)
    driver = build_dir / "librustc_driver.dylib"
    name = output("otool", "-D", driver).splitlines()[1]
    if not name.startswith("@rpath/"):
        raise SystemExit(f"Unexpected driver install name {name}")
    library = dest / "lib" / Path(name).name
    shutil.copy2(driver, library)
    for binary, source in (("rustc", "rustc-main"), ("rustdoc", "rustdoc-tool-binary")):
        path = dest / "bin" / binary
        shutil.copy2(build_dir / source, path)
        for executable in [path, library]:
            deps = output("otool", "-L", executable)
            print(deps)
            if "libLLVM" in deps or "rustc_codegen_llvm" in deps:
                raise SystemExit("LLVM dependency in native toolchain")
        run(path, "-vV")
    compiler = dest / "bin/rustc"
    if Path(output(compiler, "--print", "sysroot")).resolve() != dest:
        raise SystemExit("Compiler selected the wrong standard library")
    with tempfile.TemporaryDirectory(dir=dest.parent) as probe:
        source = Path(probe) / "probe.rs"
        exe = source.with_suffix("")
        source.write_text('fn main() { println!("{}", (1..=100000u64).sum::<u64>()); }')
        run(compiler, "-O", source, "-o", exe)
        if output(exe) != "5000050000":
            raise SystemExit("Standalone probe failed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="new build directory")
    parser.add_argument("dest", type=Path, help="new toolchain directory")
    parser.add_argument("-j", type=int, default=os.cpu_count())
    args = parser.parse_args()
    if (platform.system(), platform.machine()) != ("Darwin", "arm64"):
        parser.error("Requires Apple Silicon")
    stock = Path(output("rustc", "+" + VERSION, "--print", "sysroot"))
    if f"commit-hash: {STOCK}" not in output(stock / "bin/rustc", "-vV").splitlines():
        parser.error(f"Expected stock Rust {VERSION}")
    root, dest = args.root.resolve(), args.dest.resolve()
    if dest.exists():
        parser.error("Output already exists")
    rust = prepare(root)
    artifacts, identity, key = build(rust, root / "target", args.j)
    install(artifacts, stock, dest)
    (dest / "lib/rustlib" / HOST / "scint-native").write_text(f"{STOCK} {identity} {key}\n")


if __name__ == "__main__":
    main()
