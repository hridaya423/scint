"""Build the host code generator against a matching compiler and rustc-dev in a fresh directory."""

import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess


def version(rustc):
    text = subprocess.check_output([rustc, "-vV"], text=True)
    return dict(line.split(": ", 1) for line in text.splitlines() if ": " in line)


def build(sysroot, cargo, output, release, native_only=False):
    rustc = sysroot / "bin" / ("rustc.exe" if os.name == "nt" else "rustc")
    info = version(rustc)
    host = info["host"]
    if native_only and host not in {"x86_64-unknown-linux-gnu", "aarch64-apple-darwin"}:
        raise ValueError(f"The native-only backend does not support {host}")
    prefix, suffix = {
        "x86_64-unknown-linux-gnu": ("lib", ".so"),
        "aarch64-apple-darwin": ("lib", ".dylib"),
        "x86_64-pc-windows-msvc": ("", ".dll"),
    }[host]
    if info["release"] != "1.100.0":
        raise ValueError("Compiler and generator sources must use Rust 1.100.0")
    repo = Path(__file__).resolve().parents[2]
    pins = dict(line.split() for line in (repo / "toolchain/patches/v1/TREES").read_text().splitlines())
    source = repo / "codegen"
    digest = hashlib.sha256()
    for file in sorted(source.glob("*/src/**/*.rs"), key=Path.as_posix):
        digest.update(file.read_bytes())
    key = digest.hexdigest()[:16]
    if release and key != pins["codegen"]:
        raise ValueError(f"Unexpected generator sources {key}")
    output.mkdir()
    shutil.copytree(source, output / "src", ignore=shutil.ignore_patterns("target", ".git"))
    env = dict(
        os.environ,
        RUSTC=str(rustc),
        RUSTC_BOOTSTRAP="1",
        SCINT_CODEGEN="0",
        FILL_HASH=key,
        CARGO_TARGET_DIR=str(output / "target"),
        RUSTC_WRAPPER="",
        RUSTC_WORKSPACE_WRAPPER="",
    )
    env.pop("CARGO_ENCODED_RUSTFLAGS", None)
    command = [
        cargo,
        "build",
        "--frozen",
        "--features",
        "native-only" if native_only else pins["codegen-features"],
        "--manifest-path",
        "fill/Cargo.toml",
    ]
    if host.endswith("-linux-gnu"):
        env["LIBRARY_PATH"] = os.pathsep.join(filter(None, [str(sysroot / "lib"), env.get("LIBRARY_PATH")]))
    env["RUSTFLAGS"] = ""
    if release:
        command.append("--release")
        env.update(
            CARGO_PROFILE_RELEASE_LTO="fat",
            CARGO_PROFILE_RELEASE_CODEGEN_UNITS="1",
            RUSTFLAGS="-Zdylib-lto",
        )
    subprocess.run(command, cwd=output / "src", env=env, check=True)
    binary = output / "target" / ("release" if release else "debug") / f"{prefix}fill{suffix}"
    stamp = hashlib.sha256(binary.read_bytes()).hexdigest()[:16]
    backend = "scint_native" if native_only else "hostcodegen"
    name = f"{prefix}{backend}-{info['commit-hash'][:12]}-{stamp}{suffix}"
    destination = output / name
    shutil.copyfile(binary, destination)
    print(destination)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sysroot", type=Path)
    parser.add_argument("cargo", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--native-only", action="store_true", help="experimental Linux backend without LLVM fallback")
    args = parser.parse_args()
    build(args.sysroot.resolve(), args.cargo.resolve(), args.output.resolve(), args.release, args.native_only)
