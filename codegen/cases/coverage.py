"""Compare Linux profile counts and source regions with Rust 1.100.0 and llvm-tools."""

import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


def output(*args, **kw):
    return subprocess.check_output(args, **kw)


def report(rustc, build, tools, opt, units, flags, incremental=False):
    build.mkdir(exist_ok=True)
    common = [
        *rustc, "--edition=2024", "-Cinstrument-coverage",
        f"-Copt-level={opt}", f"-Ccodegen-units={units}",
        "--remap-path-prefix", f"{Path.cwd()}=/src",
    ]
    if incremental:
        common.append(f"-Cincremental={build}/incremental")
    if "-Zcoverage-options=branch" in flags:
        common.append("-Zcoverage-options=branch")
    lib = build / "libaux.rlib"
    app = build / "app"
    lto = any(f.startswith("-Clto=") for f in flags)
    output(*common, "--crate-type=rlib", "--crate-name=aux", "lib.rs",
           "-Clinker-plugin-lto" if lto else "-Cembed-bitcode=no", "-o", lib)
    output(*common, *(f for f in flags if not f.startswith("-Z")), "app.rs", "--extern", f"aux={lib}", "-o", app)
    raw = build / "counts.profraw"
    profile = build / "counts.profdata"
    raw.unlink(missing_ok=True)
    result = output(app, env=dict(os.environ, LLVM_PROFILE_FILE=str(raw)))
    output(tools / "llvm-profdata", "merge", "-sparse", raw, "-o", profile)
    data = json.loads(output(tools / "llvm-cov", "export", app, f"-instr-profile={profile}"))
    # The compiler version contributes to each v0 crate disambiguator. Keep
    # every instantiation and verify each fixture crate has just one ID.
    ids = {}

    def crate(match):
        name = match[1]
        assert ids.setdefault(name, match[0]) == match[0]
        return "C" + name

    for obj in data["data"]:
        obj["files"].sort(key=lambda f: f["filename"])
        for f in obj["functions"]:
            f["name"] = re.sub(r"Cs[0-9a-zA-Z]+_(3aux|3app)", crate, f["name"])
        obj["functions"].sort(key=lambda f: f["name"])
    assert set(ids) == {"3app", "3aux"}
    assert any(f["count"] >= 6 for obj in data["data"] for f in obj["functions"])
    return result, data


def compare(candidate):
    stock = ["rustc", "+1.100.0"]
    sysroot = Path(output(*stock, "--print", "sysroot").decode().strip())
    tools = sysroot / "lib/rustlib/x86_64-unknown-linux-gnu/bin"
    Path("lib.rs").write_text("""\
pub mod extra;
pub fn choose(x: i32, yes: bool) -> i32 {
    if x < 0 && yes { -x }
    else if x > 10 || !yes { -1 }
    else { x + extra::square(x) }
}
#[inline(always)]
pub fn dup<T: Copy + PartialEq + std::ops::Add<Output=T>>(x: T, y: T) -> T {
    if x == y { y } else { x + x }
}
""")
    Path("extra.rs").write_text("pub fn square(x: i32) -> i32 { x * x }\n")
    app = """\
#![allow(dead_code)]
fn unused<T>(x: T) -> T { x }
macro_rules! val { ($x:expr) => { if $x > 0 { $x } else { -$x } } }
fn main() {
    let mut sum = 0;
    for x in std::hint::black_box([-3, -1, 0, 1, 6, 20]) {
        sum += aux::choose(x, x != 0) + aux::dup(val!(x), 1);
    }
    println!("{} {}", sum, aux::dup(4_u32, 3));
}
"""
    Path("app.rs").write_text(app)
    for mode, opt, units, flags in [
        ("dev", 0, 16, []),
        ("release", 3, 1, []),
        ("thin", 3, 4, ["-Clto=thin"]),
        ("fat", 3, 1, ["-Clto=fat"]),
        ("branch", 1, 4, ["-Zcoverage-options=branch"]),
        ("incremental", 0, 8, []),
        ("edit", 0, 8, []),
    ]:
        if mode == "edit":
            Path("app.rs").write_text(app.replace("-3, -1", "2, 3"))
        args = tools, opt, units, flags, mode in ("incremental", "edit")
        expected = report(stock, Path("stock"), *args)
        actual = report(candidate, Path("native"), *args)
        assert expected == actual, f"{mode} changed program output or the coverage report"
        print(mode, "matches", actual[0].decode().strip(), flush=True)


if __name__ == "__main__":
    os.environ.update(RUSTC_BOOTSTRAP="1", FILL_LTO="1")
    if len(sys.argv) == 2:
        compiler = [Path(sys.argv[1]).resolve() / "bin/rustc"]
    else:
        compiler = ["rustc", "+1.100.0", f"-Zcodegen-backend={Path(os.environ['SO']).resolve()}"]
    with tempfile.TemporaryDirectory() as tmp:
        os.chdir(tmp)
        compare(compiler)
