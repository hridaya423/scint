"""Build and check a proc macro on Apple Silicon, including untracked inputs."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def test(toolchain, root, launcher=None, *, custom=False, ci=False):
    home = root / "rustup"
    registry = home / "toolchains"
    registry.mkdir(parents=True)
    (registry / "apple-test").symlink_to(toolchain)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("RUST", "CARGO", "SCINT"))}
    env.update(RUSTUP_HOME=str(home), CARGO_HOME=str(root / ".cargo"), HOME=str(root),
               CARGO_TERM_COLOR="never", CARGO_TARGET_DIR=str(root / "target"))
    if ci:
        env["CI"] = "true"
    else:
        env["CARGO_INCREMENTAL"] = "1"
    if launcher is not None:
        env["PATH"] = f"{launcher}{os.pathsep}{env['PATH']}"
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
        proc = subprocess.run(["cargo", "+apple-test", command, "--offline", "-j2"], cwd=root,
                              env=dict(env, **extra), capture_output=True, text=True)
        if (proc.returncode != (101 if fail else 0)
                or (fail and fail not in proc.stderr)):
            raise RuntimeError(proc.stderr)
        return proc.stderr

    macro.write_text(identity)
    run("build")
    first = run("check")
    if custom:
        if not (root / "observed").is_file():
            raise RuntimeError("Scint bypassed the custom rustc launcher")
    elif "Checking caller " in first:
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
    if launcher is not None:
        return
    (root / "src/main.rs").write_text("pub use pm::keep;\nfn main() {}\n")
    run("build")
    passive = run("check")
    if ci:
        compiler = toolchain / "bin/rustc"
        build_macro = [compiler, "--edition=2021", "--crate-type=proc-macro", "--crate-name=pm",
                       "--extern", "proc_macro", macro, "-o", "libpm.dylib"]
        reexport = [compiler, "--edition=2021", "--crate-type=lib", "--emit=metadata",
                    "src/main.rs", "--extern", "pm=libpm.dylib"]
        subprocess.run(build_macro, cwd=root, env=env, check=True)
        subprocess.run(reexport, cwd=root, env=env, check=True)
        subprocess.run(["/usr/bin/codesign", "--remove-signature", "libpm.dylib"],
                       cwd=root, env=env, check=True)
        refused = subprocess.run(reexport, cwd=root, env=env, capture_output=True, text=True)
        # A rejected dylib is reported as a missing crate when the loader probes its metadata.
        missing = "error[E0463]" in refused.stderr and "`pm`" in refused.stderr
        if refused.returncode != 1 or not (missing or "libpm.dylib" in refused.stderr):
            raise RuntimeError(f"Expected a load error for the unsigned re-export\n{refused.stderr}")
        subprocess.run(["/usr/bin/codesign", "--sign", "-", "libpm.dylib"], cwd=root, env=env, check=True)
        subprocess.run(reexport, cwd=root, env=env, check=True)
    macro.write_text(macro.read_text() + """
#[used]
#[link_section = "__DATA,__mod_init_func"]
static INIT: extern "C" fn() = observe;
extern "C" fn observe() {
    if let Some(p) = std::env::var_os("PM_MARKER") {
        std::fs::write(p, "loaded").unwrap();
    }
}
""")
    if ci:
        marker = root / "producer"
        subprocess.run(build_macro, cwd=root, env=dict(env, PM_MARKER=str(marker)), check=True)
        if marker.exists():
            raise RuntimeError("Building the proc macro ran its initializer")
    run("build")
    witness = root / "witness"
    active = run("check", PM_MARKER=str(witness))
    if not witness.exists() or "Checking caller " not in active:
        raise RuntimeError(f"Did not observe the macro's initializer\n{active}")
    if "Checking caller " in passive:
        raise RuntimeError(f"Passive re-export was rechecked\n{passive}")
    print("Reused passive re-export and reran a library initializer")


def wrapped(toolchain, root):
    rustup = Path(shutil.which("rustup")).resolve()
    real = rustup.parent.parent / "libexec/bin/rustup"
    if real.is_file():
        rustup = real
    bin_dir = root / "bin"
    actual = root / "libexec/bin"
    bin_dir.mkdir()
    actual.mkdir(parents=True)
    shutil.copy2(rustup, actual / "rustup")
    for name in ("rustup", "rustc", "rustdoc", "cargo"):
        if name != "rustup":
            (actual / name).symlink_to("rustup")
        script = bin_dir / name
        script.write_text(
            "#!/bin/bash\n"
            f'RUSTUP_OVERRIDE_UNIX_FALLBACK_SETTINGS="{root}/settings.toml" exec "{actual}/{name}"  "$@"\n'
        )
        script.chmod(0o755)
    # A case-insensitive volume can expose the same Homebrew scripts through a
    # differently spelled PATH. The embedded libexec path stays canonical.
    alias = root / "BIN"
    test(toolchain, root / "brew", alias if alias.is_dir() else bin_dir)
    compiler = bin_dir / "rustc"
    compiler.write_text(compiler.read_text().replace(
        "#!/bin/bash\n",
        '#!/bin/bash\nif [[ " $* " == *" --crate-name caller "* ]]; then touch "$HOME/observed"; fi\n',
    ))
    test(toolchain, root / "custom", bin_dir, custom=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        target = Path(sys.argv[1]).resolve()
        # resolve() follows symlinks but preserves an alias's casing on APFS.
        root = Path(subprocess.check_output(["/bin/pwd", "-P"], cwd=work, text=True).rstrip("\n"))
        test(target, root / "ci", ci=True)
        test(target, root / "system")
        wrapped(target, root)
