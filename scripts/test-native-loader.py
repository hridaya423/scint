"""Exercise plugin discovery on a native Rust dynamic library and a damaged copy."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("module", type=Path, help="host_codegen_image.rs")
    args = parser.parse_args()
    rustc = ["rustc", "+1.100.0"]
    version = subprocess.check_output([*rustc, "-vV"], text=True)
    host = next(line[6:] for line in version.splitlines() if line.startswith("host: "))
    with tempfile.TemporaryDirectory(dir=Path.cwd(), prefix="loader probe ") as tmp:
        root = Path(tmp)
        shutil.copyfile(args.module, root / "host_codegen_image.rs")
        (root / "driver.rs").write_text('''mod host_codegen_image;
fn main() {
    let host = std::env::args().nth(1).unwrap();
    let found = host_codegen_image::installed_plugin_for_host(
        &host, std::path::Path::new("."), "0123456789ab");
    if let Some((name, _)) = found {
        println!("{name}");
    }
}''')
        (root / "lib.rs").write_text('#[unsafe(no_mangle)] pub extern "C" fn generated() -> i32 { 42 }')
        exe = root / ("driver.exe" if os.name == "nt" else "driver")
        subprocess.run([*rustc, "--edition=2024", "driver.rs", "-o", exe], cwd=root, check=True)
        prefix = "" if os.name == "nt" else "lib"
        suffix = {"win32": ".dll", "darwin": ".dylib", "linux": ".so"}[sys.platform]
        name = "0123456789ab-0123456789abcdef"
        plugin = root / f"{prefix}hostcodegen-{name}{suffix}"
        subprocess.run([*rustc, "--edition=2024", "--crate-type=cdylib", "lib.rs", "-o", plugin],
                       cwd=root, check=True)

        def verify(expected):
            selected = subprocess.check_output([exe, host], cwd=root, text=True).strip()
            if selected != expected:
                raise RuntimeError(f"Expected {expected!r}, selected {selected!r}")

        verify(name)
        subprocess.run([sys.executable, "-c",
                        "import ctypes,sys; sys.exit(ctypes.CDLL(sys.argv[1]).generated()!=42)",
                        plugin], cwd=root, check=True)
        duplicate = root / f"{prefix}hostcodegen-0123456789ab-1111111111111111{suffix}"
        shutil.copyfile(plugin, duplicate)
        verify("")
        duplicate.unlink()
        with plugin.open("r+b") as f:
            f.truncate(plugin.stat().st_size // 2)
        verify("")
        print(f"{host} passed native load, duplicate and truncation checks")


if __name__ == "__main__":
    main()
