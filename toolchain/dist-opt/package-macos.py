"""Package a tested Scint sysroot without changing its signed Mach-O files."""

import argparse
import gzip
import hashlib
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[2]
HOST = "aarch64-apple-darwin"
NAME = f"scint-0.1.0-{HOST}"


def output(*cmd):
    return subprocess.check_output(cmd, text=True).strip()


def checksum(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def verify(toolchain, revision):
    std, driver, backend = (toolchain / "lib/rustlib" / HOST / "scint-native").read_text().split()
    pins = output("git", "-C", ROOT, "show", f"{revision}:toolchain/patches/v1/TREES")
    if std != driver or f"codegen {backend}" not in pins.splitlines():
        raise SystemExit("The compiler, library and source revision do not match")
    if Path(output(toolchain / "bin/rustc", "--print", "sysroot")).resolve() != toolchain:
        raise SystemExit("Unexpected rustc sysroot")
    versions = []
    for name in ("rustc", "rustdoc", "cargo"):
        path = toolchain / "bin" / name
        info = output(path, "-vV")
        if not {f"host: {HOST}", "release: 1.100.0"}.issubset(info.splitlines()):
            raise SystemExit(f"Unexpected host or version for {name}")
        if name != "cargo" and f"commit-hash: {driver}" not in info.splitlines():
            raise SystemExit(f"Unexpected driver for {name}")
        versions.append(info)
    for path in [*toolchain.glob("bin/*"), *toolchain.rglob("*.dylib")]:
        subprocess.run(["codesign", "--verify", path], check=True)
        for line in output("otool", "-L", path).splitlines()[1:]:
            dep = line.strip().split(" (")[0]
            if dep.startswith(("/usr/lib/", "/System/Library/")):
                continue
            if path.suffix == ".dylib" and dep == f"@rpath/{path.name}":
                continue
            if dep.startswith("@rpath/librustc_driver-") and (toolchain / "lib" / Path(dep).name).is_file():
                continue
            raise SystemExit(f"{path} depends on {dep}")
    return f"Scint source {revision}\nNative backend {backend}\n" + "\n".join(versions) + "\n"


def stage(root, toolchain, rust, revision):
    info = verify(toolchain, revision)
    if any(f.is_symlink() for f in toolchain.rglob("*")):
        raise SystemExit("Expected a self-contained sysroot without links")
    shutil.copytree(toolchain, root / "toolchain")
    (root / "BUILD-INFO").write_text(info)
    for name in ("LICENSE", "NOTICE"):
        shutil.copyfile(ROOT / name, root / name)
    cargo = rust / "src/tools/cargo"
    openssl = Path(output("brew", "--prefix", "openssl"))
    for name, src, files in (
        ("rust", rust, ["COPYRIGHT", "LICENSE-MIT", "LICENSE-APACHE"]),
        ("cargo", cargo, ["LICENSE-MIT", "LICENSE-APACHE", "LICENSE-THIRD-PARTY"]),
        ("mimalloc", rust / "compiler/rustc/mimalloc", ["LICENSE"]),
        ("openssl", openssl, ["LICENSE.txt"]),
    ):
        dest = root / "licenses" / name
        dest.mkdir(parents=True)
        for file in files:
            shutil.copyfile(src / file, dest / file)
    shutil.copytree(rust / "LICENSES", root / "licenses/rust/LICENSES")
    stock = Path(output("rustc", "+1.100.0", "--print", "sysroot")) / "share/doc/rust"
    docs = root / "toolchain/share/doc/rust"
    shutil.copytree(stock / "licenses", docs / "licenses")
    for name in ("COPYRIGHT.html", "COPYRIGHT-library.html"):
        shutil.copyfile(stock / name, docs / name)
    files = sorted(path for path in root.rglob("*") if path.is_file())
    manifest = root / "FILES.sha256"
    manifest.write_text("".join(f"{checksum(p)}  {p.relative_to(root)}\n" for p in files))
    print("Manifest", checksum(manifest))


def normalize(item):
    item.uid = item.gid = item.mtime = 0
    item.uname = item.gname = ""
    item.mode = 0o755 if item.isdir() or item.mode & 0o111 else 0o644
    return item


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("toolchain", type=Path)
    parser.add_argument("rust", type=Path, help="Patched Rust source with src/tools/cargo")
    parser.add_argument("revision", help="Scint commit used for this build")
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    revision = output("git", "-C", ROOT, "rev-parse", "--verify", args.revision + "^{commit}")
    args.out.mkdir(parents=True, exist_ok=True)
    archive = args.out / f"{NAME}.tar.gz"
    sidecar = archive.with_suffix(".gz.sha256")
    if archive.exists() or sidecar.exists():
        parser.error("Choose an empty output directory")
    with tempfile.TemporaryDirectory(dir=args.out) as temp:
        root = Path(temp) / NAME
        root.mkdir()
        stage(root, args.toolchain.resolve(), args.rust, revision)
        dest = Path(temp) / archive.name
        with gzip.GzipFile(dest, "wb", compresslevel=6, mtime=0) as gz:
            with tarfile.open(fileobj=gz, mode="w|") as tar:
                tar.add(root, arcname=NAME, filter=normalize)
        line = f"{checksum(dest)}  {archive.name}\n"
        dest.rename(archive)
        sidecar.write_text(line)
        print(line, end="")


if __name__ == "__main__":
    main()
