"""Exercise C and Rust ABI boundaries against one complete native toolchain."""

import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
WIN = os.name == "nt"


def compile_c(root):
    if not WIN:
        subprocess.run(["cc", "-O2", "-c", HERE / "calls.c", "-o", "calls.o"], cwd=root, check=True)
        return "calls.o"
    command = ["cl", "/nologo", "/O2", "/MD", "/c", f"/Fo{root / 'calls.obj'}", HERE / "calls.c"]
    if not shutil.which("cl"):
        vswhere = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio/Installer/vswhere.exe"
        vs = subprocess.check_output(
            [
                vswhere,
                "-latest",
                "-products",
                "*",
                "-requires",
                "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                "-property",
                "installationPath",
            ],
            text=True,
        ).strip()
        vcvars = Path(vs) / "VC/Auxiliary/Build/vcvars64.bat"
        (root / "build.cmd").write_text(
            f'@call "{vcvars}" >nul || exit /b 1\n{subprocess.list2cmdline(command)}\n'
        )
        command = ["cmd.exe", "/d", "/c", root / "build.cmd"]
    # MSVC's vctip can keep its working directory open after cl exits.
    subprocess.run(command, cwd=HERE, check=True)
    return "calls.obj"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sysroot", type=Path)
    parser.add_argument("--backend", type=Path, help="Load an experimental dev backend from this file")
    parser.add_argument("--require-backend", action="store_true")
    parser.add_argument("--native-only", action="store_true", help="Require native output in both profiles and reject fallback")
    parser.add_argument("--no-debug-info", action="store_true", help="Probe dependency builds without debug information")
    parser.add_argument("--embedded-debug", action="store_true", help="Keep debug information in the binary")
    args = parser.parse_args()
    if args.native_only and not args.backend:
        parser.error("--native-only needs --backend")
    bindir = args.sysroot.resolve() / "bin"
    cargo = bindir / ("cargo.exe" if WIN else "cargo")
    with tempfile.TemporaryDirectory(dir=Path.cwd(), prefix="abi probe ") as work:
        root = Path(work)
        obj = compile_c(root)
        (root / "src").mkdir()
        shutil.copyfile(HERE / "main.rs", root / "src/main.rs")
        (root / "Cargo.toml").write_text("""[workspace]
[package]
name = "probe"
version = "0.1.0"
edition = "2024"
[profile.dev]
debug = "line-tables-only"
[profile.dev.package."*"]
debug = false
""")
        env = {
            k: v
            for k, v in os.environ.items()
            if not k.startswith(("CARGO_", "SCINT_", "RUSTC", "RUSTFLAGS", "RUSTDOC", "FILL_"))
        }
        env.update(
            PATH=str(bindir) + os.pathsep + env["PATH"],
            CARGO_HOME=str(root / "home"),
        )
        # A single codegen unit sends the entire Apple ABI probe to LLVM when
        # one C aggregate needs fallback. Exercise cross-backend calls explicitly.
        if args.backend and args.require_backend and sys.platform == "darwin":
            env["CARGO_PROFILE_DEV_CODEGEN_UNITS"] = "256"
        for profile, flags in [("debug", []), ("release", ["--release"])]:
            settings = [f"-Clink-arg={root / obj}"]
            if profile == "debug" and args.no_debug_info:
                settings.append("-Cdebuginfo=0")
            if profile == "debug" and args.embedded_debug:
                settings.append("-Csplit-debuginfo=off")
            if (profile == "debug" or args.native_only) and args.backend:
                settings.append(f"-Zcodegen-backend={args.backend.resolve(strict=True)}")
                env["RUSTC_BOOTSTRAP"] = "1"
            else:
                env.pop("RUSTC_BOOTSTRAP", None)
            env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(settings)
            trace = root / (profile + ".log")
            env["FILL_LOG"] = str(trace)
            subprocess.run([cargo, "build", "--offline", *flags], cwd=root, env=env, check=True)
            exe = root / "target" / profile / ("probe.exe" if WIN else "probe")
            subprocess.run([exe], cwd=root, env=env, check=True, timeout=30)
            lines = trace.read_text().splitlines() if trace.exists() else []
            emitted = sum(
                int(count)
                for name, count, why in (line.split("\t", 2) for line in lines)
                if why == "ours"
            )
            print(f"{profile} Scint functions emitted {emitted}")
            if args.native_only and (not emitted or any(line.split("\t", 2)[2] != "ours" for line in lines)):
                raise RuntimeError(f"Expected only native output for {profile}. Log sample {lines[:5]}")
            if WIN and emitted and profile == "debug" and not args.no_debug_info:
                checksum = hashlib.sha256((root / "src/main.rs").read_bytes()).digest()
                if checksum not in exe.with_suffix(".pdb").read_bytes():
                    raise RuntimeError("Missing source checksum in the linked PDB")
            if profile == "debug" and args.backend and not lines:
                raise RuntimeError("Requested backend did not record a code generation decision")
            if profile == "debug" and args.require_backend and not emitted:
                raise RuntimeError(f"Missing fast backend coverage. Log sample {lines[:5]}")


if __name__ == "__main__":
    main()
