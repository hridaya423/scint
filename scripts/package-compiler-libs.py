"""Collect the exact libraries bootstrap used for stage 2, excluding obsolete PGO artifacts."""
import argparse
from pathlib import Path
import tarfile


def package(build, output):
    host = build.name
    stamp = build / "stage2-rustc" / host / "release/.librustc-stamp"
    # Matches bootstrap's read_stamp_file and dist::copy_target_libs for a native build.
    files = {}
    for entry in stamp.read_bytes().split(b"\0"):
        if not entry:
            continue
        kind, path = entry[:1], Path(entry[1:].decode())
        if kind not in (b"h", b"t", b"s") or not path.is_file():
            raise ValueError(f"Invalid compiler artifact {entry!r}")
        dest = ("self-contained/" if kind == b"s" else "") + path.name
        if dest in files and not path.samefile(files[dest]):
            raise ValueError(f"Conflicting compiler artifacts for {dest}")
        files[dest] = path
    if not any("rustc_middle-" in name for name in files):
        raise ValueError(f"No compiler metadata in {stamp}")
    with tarfile.open(output, "x:gz", compresslevel=1, dereference=True) as archive:
        for name, path in sorted(files.items()):
            archive.add(path, arcname=f"lib/rustlib/{host}/lib/{name}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("build", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    package(args.build, args.output)
