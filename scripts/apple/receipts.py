"""Build and check a proc macro on Apple Silicon, including untracked inputs."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def test(toolchain, root, *, verbose=False, explicit=False):
    home = root / "rustup"
    registry = home / "toolchains"
    registry.mkdir(parents=True)
    (registry / "apple-test").symlink_to(toolchain)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("RUST", "CARGO", "SCINT"))}
    env.update(RUSTUP_HOME=str(home), CARGO_HOME=str(root / ".cargo"), HOME=str(root),
               CARGO_TERM_COLOR="never", CARGO_TARGET_DIR=str(root / "target"))
    if explicit:
        env["RUSTC"] = str(toolchain / "bin/rustc")
    for src in ("src", "pm/src"):
        (root / src).mkdir(parents=True)
    (root / "Cargo.toml").write_text("""[package]
name = "caller"
version = "0.0.0"
edition = "2021"
[workspace]
members = ["pm"]
[dependencies]
pm = { path = "pm" }
[profile.dev]
debug = "line-tables-only"
[profile.dev.package."*"]
debug = false
""")
    (root / "pm/Cargo.toml").write_text("""[package]
name = "pm"
version = "0.0.0"
edition = "2021"
[lib]
proc-macro = true
""")
    (root / "src/main.rs").write_text('#[pm::keep]\nfn main() { println!("works"); }\n')
    macro = root / "pm/src/lib.rs"
    identity = """use proc_macro::TokenStream;
#[proc_macro_attribute]
pub fn keep(_: TokenStream, item: TokenStream) -> TokenStream { item }
"""

    def run(command, fail=None, **extra):
        proc = subprocess.run(["cargo", "+apple-test", command, "--offline", "-j2"] + (["-v"] if verbose else []), cwd=root,
                              env=dict(env, **extra), capture_output=True, text=True)
        if (proc.returncode != (101 if fail else 0)
                or (fail and fail not in proc.stderr)):
            raise RuntimeError(proc.stderr)
        if verbose and command == "build":
            print(proc.stderr)
            print([p.name for p in (root / "target").rglob("*") if "scint" in p.name])
        return proc.stderr

    macro.write_text(identity)
    run("build")
    first = run("check")
    if "Checking caller " in first:
        raise RuntimeError(f"Compiler-certified identity was rechecked\n{first}")
    macro.write_text(identity.replace("{ item }", '''{
    if std::env::var_os("READ_AT_EXPANSION").is_some() {
        return "compile_error!(\\"observed change\\");".parse().unwrap();
    }
    item
}'''))
    run("build")
    run("check", "observed change", READ_AT_EXPANSION="1")
    run("check")
    run("build")
    macro.write_text(identity.replace("{ item }", '''{
    "compile_error!(\\"macro changed\\");".parse().unwrap()
}'''))
    run("check", "macro changed")
    print("Identity reuse, dynamic environment and source invalidation passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        test(Path(sys.argv[1]).resolve(), Path(work))
