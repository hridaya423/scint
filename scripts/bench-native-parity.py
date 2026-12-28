"""Compare two complete native sysroots with no rustup dispatch or registry traffic."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import statistics
import subprocess
import tempfile
import time

EXE = ".exe" if os.name == "nt" else ""


def run(args, cwd, env, expected=0):
    start = time.perf_counter_ns()
    p = subprocess.run(
        args, cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=180
    )
    elapsed = (time.perf_counter_ns() - start) / 1e6
    text = p.stdout.decode(errors="replace")
    if p.returncode != expected:
        raise RuntimeError(f"{args} returned {p.returncode}\n{text[-4000:]}")
    return elapsed, text


def tools(root, scratch):
    bin_dir = root.resolve() / "bin"
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.startswith(("CARGO_", "RUSTC", "RUSTDOC", "SCINT_", "RUSTFLAGS"))
    }
    env.update(
        PATH=str(bin_dir) + os.pathsep + env["PATH"],
        CARGO_HOME=str(scratch / "home"),
        CARGO_TERM_COLOR="never",
    )
    versions = {}
    for name in ("cargo", "rustc"):
        path = bin_dir / (name + EXE)
        _, version = run([path, "-vV"], scratch, env)
        if not version.startswith(name + " 1.100.0 "):
            raise RuntimeError(version)
        versions[name] = version
    return bin_dir / ("cargo" + EXE), env, versions


def trial(directory, cargo, env, candidate, jobs):
    for path in ("src/bin", "dep/src"):
        (directory / path).mkdir(parents=True)
    (directory / "Cargo.toml").write_text("""[workspace]
members = ["dep"]
[package]
name = "app"
version = "0.1.0"
edition = "2024"
[dependencies]
dep = { path = "dep" }
[profile.dev]
debug = "line-tables-only"
[profile.dev.package."*"]
debug = false
""")
    (directory / "dep/Cargo.toml").write_text('[package]\nname="dep"\nversion="0.1.0"\nedition="2024"\n')
    (directory / "build.rs").write_text("""fn main() {
    println!("cargo:rerun-if-changed=input");
    println!("cargo:rustc-env=VALUE={}", std::fs::read_to_string("input").unwrap());
}""")
    for name in ("one", "two"):
        (directory / f"src/bin/{name}.rs").write_text("""fn main() {
    println!("{} {}", dep::answer(), env!("VALUE"));
}
#[test]
fn current() { assert_eq!(dep::answer(), 42); }""")
    dep = directory / "dep/src/lib.rs"
    data = directory / "input"
    data.write_text("first")
    dep.write_text("pub fn answer() -> usize { 11 }")
    run([cargo, "generate-lockfile", "--offline"], directory, env)
    times = {}

    def step(name, *command, expect=0):
        ms, log = run([cargo, *command, "--frozen", "-j", str(jobs)], directory, env, expect)
        if "stripping debug info" in log or "Library not loaded:" in log:
            raise RuntimeError(log[-2400:])
        times[name] = round(ms, 3)
        return log

    def verify(expected, profile="debug"):
        for name in ("one", "two"):
            path = directory / "target" / profile / (name + EXE)
            _, output = run([path], directory, env)
            if output.strip() != expected:
                raise RuntimeError(f"{name} expected {expected}, got {output}")

    step("clean_build", "build")
    verify("11 first")
    if "Compiling " in step("unchanged_build", "build"):
        raise RuntimeError("Unchanged build recompiled")
    dep.write_text("pub fn answer() -> usize { 42 }")
    step("edited_build", "build")
    verify("42 first")
    data.write_text("second")
    step("build_script_edit", "build")
    verify("42 second")
    step("test", "test")
    step("release", "build", "--release")
    verify("42 second", "release")
    dep.write_text("pub fn answer() -> usize { false }")
    error = step("type_error", "check", "--message-format=json", expect=101)
    if '"code":"E0308"' not in error:
        raise RuntimeError(error[-1800:])
    dep.write_text("pub fn answer() -> usize { 53 }")
    step("recovery", "check")
    trace = step("trace_build", "build", "-vv")
    verify("53 second")
    flags = sorted(set(re.findall(r"--scint=([a-z0-9-]+)", trace)))
    if candidate != ("public-api-hash" in flags):
        raise RuntimeError("Compiler selection mismatch\n" + trace[-2200:])
    return {"ms": times, "flags": flags, "relinks": trace.count("--scint=link-only")}


def shared_target(root, arms):
    (root / "src").mkdir(parents=True)
    (root / "Cargo.toml").write_text("""[workspace]
[package]
name = "shared"
version = "0.1.0"
edition = "2024"
[profile.dev]
debug = "line-tables-only"
[profile.dev.package."*"]
debug = false
""")
    (root / "build.rs").write_text("""fn main() {
    println!("cargo::rerun-if-changed=input");
    println!("cargo::rustc-env=PROBE={}", std::fs::read_to_string("input").unwrap());
}""")
    (root / "wrapper.rs").write_text("""fn main() {
    let mut args = std::env::args_os().skip(1);
    let mut command = std::process::Command::new(args.next().unwrap());
    for arg in args {
        assert!(!arg.to_string_lossy().starts_with("--scint"));
        if arg == "shared" {
            std::fs::write(std::env::var_os("MARKER").unwrap(), "ran").unwrap();
        }
        command.arg(arg);
    }
    std::process::exit(command.status().unwrap().code().unwrap_or(1));
}""")
    wrapper = root / ("compiler wrapper" + EXE)
    stock, env, _ = arms["stock"]
    run([stock.with_name("rustc" + EXE), "wrapper.rs", "-o", wrapper], root, env)
    (root / "src/main.rs").touch()
    run([stock, "generate-lockfile", "--offline"], root, env)
    for n, name in enumerate(["stock", "scint", "stock", "scint"]):
        cargo, env, _ = arms[name]
        env = env.copy()
        env.pop("SDKROOT", None)
        marker = root / f"marker-{n}"
        if n >= 2:
            env = dict(env, RUSTC_WRAPPER=str(wrapper), MARKER=str(marker))
        (root / "input").write_text(str(n))
        (root / "src/main.rs").write_text(
            f'fn main() {{ println!("{n} {{}} {{:?}}", env!("PROBE"), option_env!("SDKROOT")); }}'
        )
        with ThreadPoolExecutor(2) as pool:
            builds = [pool.submit(run, [cargo, "build", "--frozen", "-j1"], root, env) for _ in range(2)]
            for build in builds:
                build.result()
        _, result = run([root / "target/debug" / ("shared" + EXE)], root, env)
        if result.strip() != f"{n} {n} None" or (n >= 2 and not marker.exists()):
            raise RuntimeError(f"Shared target or wrapper failure for {name} in round {n}: {result}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stock", type=Path)
    parser.add_argument("scint", type=Path)
    parser.add_argument("--pairs", default=5, type=int)
    parser.add_argument("--jobs", default=2, type=int)
    args = parser.parse_args()
    if min(args.jobs, args.pairs) < 1:
        parser.error("jobs and pairs must be positive")
    with tempfile.TemporaryDirectory(dir=Path.cwd(), prefix="native probe ") as tmp:
        base = Path(tmp)
        arms = {name: tools(getattr(args, name), base) for name in ("stock", "scint")}

        def host(name):
            return re.search(r"^host: (.+)$", arms[name][2]["rustc"], re.M)[1]

        if host("stock") != host("scint") or arms["stock"][2]["rustc"] == arms["scint"][2]["rustc"]:
            raise RuntimeError("Need different compilers for the same host")
        rows = []
        for pair in range(args.pairs):
            for name in list(arms)[:: 1 if pair % 2 == 0 else -1]:
                cargo, env, _ = arms[name]
                with tempfile.TemporaryDirectory(dir=base) as directory:
                    row = trial(Path(directory), cargo, env, name == "scint", args.jobs)
                    rows.append(dict(row, name=name, pair=pair))
        # Remove the workspace before CARGO_HOME. Linux keeps incremental sessions asynchronously.
        with tempfile.TemporaryDirectory(dir=base, prefix="shared ü") as directory:
            shared_target(Path(directory), arms)
        summary = {
            name: {
                key: statistics.median(r["ms"][key] for r in rows if r["name"] == name)
                for key in rows[0]["ms"]
            }
            for name in arms
        }
        print(
            json.dumps(
                dict(
                    tools={k: v[2] for k, v in arms.items()},
                    jobs=args.jobs,
                    samples=rows,
                    median_ms=summary,
                ),
                indent=2,
            )
        )


if __name__ == "__main__":
    main()
