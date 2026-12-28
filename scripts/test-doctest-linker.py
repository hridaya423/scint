#!/usr/bin/env python3
"""Doctests linked with the bundled linker must report exactly what stock Cargo reports, and use the same linker as rustc's own links.
usage: test-doctest-linker.py TOOLCHAIN [STOCK]   Linux x86-64, needs strace and cc."""
import concurrent.futures as cf, difflib, os, re, shutil, subprocess, sys, tempfile

new, stock = sys.argv[1], (sys.argv[2:] or ["1.100.0"])[0]
MAN = '[package]\nname = "z"\nversion = "0.1.0"\nedition = "%s"\n'
DOC = "/// ```\n%s/// ```\npub fn f%d() {}\n"


def doc(*bodies):
    return "".join(DOC % ("".join(f"/// {line}\n" for line in body.split("\n")), i) for i, body in enumerate(bodies))


def script(*lines):
    return "fn main() {\n" + "".join(f'    println!("cargo::{line}");\n' for line in lines) + "}\n"


BUILD_C = '''use std::process::Command;
fn main() {
    let o = std::env::var("OUT_DIR").unwrap();
    std::fs::write(format!("{o}/v.c"), "int value(void) { return 7; }").unwrap();
    assert!(Command::new("cc").args(["-c", "-fPIC", &format!("{o}/v.c"), "-o", &format!("{o}/v.o")]).status().unwrap().success());
    assert!(Command::new("ar").args(["crs", &format!("{o}/libvalue.a"), &format!("{o}/v.o")]).status().unwrap().success());
    assert!(Command::new("cc").args(["-shared", &format!("{o}/v.o"), "-o", &format!("{o}/libvalueso.so")]).status().unwrap().success());
    println!("cargo::rustc-link-search=native={o}");
    println!("cargo::rustc-link-lib=KIND");
}
'''
VALUE = 'unsafe extern "C" { fn value() -> i32; }\npub fn v() -> i32 { unsafe { value() } }\n'
PLAIN = doc("assert_eq!(1 + 1, 2);", 'println!("{:?}", std::thread::spawn(|| 5).join());')
FAILS = doc("assert_eq!(1, 2);", "let x: u8 = 300u8 as String;", 'unsafe extern "C" { fn missing_symbol(); }\nunsafe { missing_symbol() }', "std::process::exit(3);", "std::process::abort();")
MARKS = '/// ```compile_fail\n/// let x: u8 = "";\n/// ```\n/// ```should_panic\n/// panic!("p");\n/// ```\n/// ```should_panic\n/// ```\n/// ```no_run\n/// loop {}\n/// ```\n/// ```ignore\n/// x\n/// ```\n/// ```compile_fail\n/// let a = 1;\n/// ```\npub fn m() {}\n'
STATICS = doc("std::thread_local!(static A: u8 = 3);\nassert_eq!(A.with(|a| *a), 3);", "assert!(std::backtrace::Backtrace::force_capture().to_string().contains(\"main\"));", "#[unsafe(no_mangle)] pub extern \"C\" fn exported() {}", "assert_eq!(std::env::args().count(), 1);")
# name: (files, extra environment, whether the bundled linker is expected; "both": it fails, None: no matter)
CASES = {
    "plain": ({"src/lib.rs": PLAIN}, {}, True),
    "failing": ({"src/lib.rs": FAILS}, {}, "both"),
    "failing with a backtrace": ({"src/lib.rs": doc("fn deep() { panic!(\"deep\") }\ndeep();")}, {"RUST_BACKTRACE": "1"}, True),
    "marks": ({"src/lib.rs": MARKS}, {}, True),
    "statics": ({"src/lib.rs": STATICS}, {}, True),
    "static C library": ({"build.rs": BUILD_C.replace("KIND", "static=value"), "src/lib.rs": VALUE + doc("assert_eq!(z::v(), 7);")}, {}, True),
    "shared C library": ({"build.rs": BUILD_C.replace("KIND", "dylib=valueso"), "src/lib.rs": VALUE + doc("assert_eq!(z::v(), 7);")}, {}, True),
    "missing C library": ({"build.rs": script("rustc-link-lib=nowhere_at_all"), "src/lib.rs": VALUE + doc("assert_eq!(z::v(), 7);")}, {}, None),
    "plain link argument": ({"build.rs": script("rustc-link-arg=-Wl,-z,now"), "src/lib.rs": PLAIN}, {}, True),
    "version script": ({"build.rs": 'fn main() {\n    let o = std::env::var("OUT_DIR").unwrap();\n    std::fs::write(format!("{o}/v"), "V1 { local: hidden_*; };").unwrap();\n    println!("cargo::rustc-link-arg=-Wl,--version-script={o}/v");\n}\n', "src/lib.rs": PLAIN}, {}, False),
    "other link argument": ({"build.rs": script("rustc-link-arg=-Wl,--defsym=other_name=0"), "src/lib.rs": PLAIN}, {}, False),
    "linker script": ({"build.rs": 'fn main() {\n    let o = std::env::var("OUT_DIR").unwrap();\n    std::fs::write(format!("{o}/x.ld"), "given = 0x10;").unwrap();\n    println!("cargo::rustc-link-arg={o}/x.ld");\n}\n', "src/lib.rs": PLAIN}, {}, False),
    "argument for binaries only": ({"build.rs": script("rustc-link-arg-bins=-Wl,--defsym=other_name=0"), "src/main.rs": "fn main() {}\n", "src/lib.rs": PLAIN}, {}, True),
    "RUSTDOCFLAGS choose lld": ({"src/lib.rs": PLAIN}, {"RUSTDOCFLAGS": "-Clink-arg=-fuse-ld=lld"}, False),
    "RUSTDOCFLAGS without a linker": ({"src/lib.rs": PLAIN}, {"RUSTDOCFLAGS": "--cfg some"}, True),
    "RUSTFLAGS choose a linker": ({"src/lib.rs": PLAIN}, {"RUSTFLAGS": "-Clink-arg=-Wl,-z,now"}, False),
    "linker in the config": ({".cargo/config.toml": '[target.x86_64-unknown-linux-gnu]\nlinker = "cc"\n', "src/lib.rs": PLAIN}, {}, False),
    "runner in the config": ({".cargo/config.toml": '[target.x86_64-unknown-linux-gnu]\nrunner = "env"\n', "src/lib.rs": PLAIN}, {}, True),
    "persisted": ({"src/lib.rs": PLAIN}, {"RUSTC_BOOTSTRAP": "1", "RUSTDOCFLAGS": "-Zunstable-options --persist-doctests kept"}, None),
    "panic = abort": ({"Cargo.toml+": '[profile.test]\npanic = "abort"\n[profile.dev]\npanic = "abort"\n', "src/lib.rs": FAILS}, {}, "both"),
    "release": ({"src/lib.rs": PLAIN + MARKS}, {"ARGS": "--release"}, True),
    "lto": ({"Cargo.toml+": '[profile.release]\nlto = true\n', "src/lib.rs": PLAIN}, {"ARGS": "--release"}, None),
    "static programs": ({"src/lib.rs": PLAIN}, {"RUSTFLAGS": "-Ctarget-feature=+crt-static", "RUSTDOCFLAGS": "-Ctarget-feature=+crt-static"}, "both"),
    "macro crate": ({"Cargo.toml+": "[lib]\nproc-macro = true\n", "src/lib.rs": "use proc_macro::TokenStream;\n/// ```\n/// assert_eq!(z::one!(), 1);\n/// ```\n#[proc_macro]\npub fn one(_: TokenStream) -> TokenStream { \"1\".parse().unwrap() }\n"}, {}, True),
    "target given": ({"src/lib.rs": PLAIN}, {"ARGS": "--target x86_64-unknown-linux-gnu"}, True),
    "allocator": ({"src/lib.rs": doc("#[global_allocator]\nstatic A: std::alloc::System = std::alloc::System;\nfn main() { assert_eq!(vec![1; 9].len(), 9) }")}, {}, True),
    "no_std library": ({"src/lib.rs": "#![no_std]\n" + doc("assert_eq!(1, 1);")}, {}, True),
}


def clean(text, folder):
    text = text.replace(folder, "DIR")
    text = re.sub(r"(finished |ran |took )(in )?[0-9.]+m?s", "TIME", text)
    text = re.sub(r"target\(s\) in [0-9.]+s", "target(s) in TIME", text)
    text = re.sub(r"\(target/[^)]*\)", "(EXE)", text)
    text = re.sub(r"rustdoctest\w+", "TMP", text)
    text = re.sub(r"thread '([^']*)' \(\d+\)", r"thread '\1'", text)
    text = re.sub(r"DIR/p/target/\S*/(out|scint-repeat\w{6})/", "OUT_DIR/", text)
    text = re.sub(r"\b(\w+)-[0-9a-f]{16}\b", r"\1-HASH", text)
    text = re.sub(r"::h[0-9a-f]{16}\b", "", text)
    text = re.sub(r"\brustc[A-Za-z0-9]{6}/", "rustcTMP/", text)
    text = re.sub(r"rust_out\.[0-9a-f]{16}-", "rust_out.HASH-", text)
    text = re.sub(r"/rustc/[0-9a-f]{40}/", "/rustc/COMMIT/", text)
    lines = [l for l in text.split("\n") if not l.strip().startswith("at /rustc/COMMIT/")]
    results = sorted(l for l in lines if re.match(r"test \S+\.rs - ", l))
    return [l for l in lines if not re.match(r"test \S+\.rs - | *(Compiling|Blocking|Locking|Adding) ", l)] + results


def one(case):
    name, edition = case
    files, env, bundled = CASES[name]
    folder = tempfile.mkdtemp(prefix="linker-of-tests-")
    seen = []
    try:
        for side, toolchain in enumerate((stock, new)):
            base = f"{folder}/{side}"
            env_ = {k: v for k, v in os.environ.items() if not k.startswith(("CARGO_", "SCINT_", "RUSTDOC", "RUSTFLAGS"))}
            env_ |= {"RUSTUP_TOOLCHAIN": toolchain, "CARGO_HOME": f"{base}/home", "CARGO_NET_OFFLINE": "true", "RUST_TEST_THREADS": "1"} | {k: v for k, v in env.items() if k != "ARGS"}
            for path, text in ({"Cargo.toml": MAN % edition + files.get("Cargo.toml+", "")} | {k: v for k, v in files.items() if k != "Cargo.toml+"}).items():
                os.makedirs(os.path.dirname(f"{base}/p/{path}"), exist_ok=True)
                open(f"{base}/p/{path}", "w").write(text)
            runs, linkers = [], set()
            for command in ("test", "test", "test --doc", "test --doc"):
                r = subprocess.run(["strace", "-f", "--seccomp-bpf", "-qq", "-s", "9999", "-e", "trace=execve", "-o", f"{base}/trace", "cargo", *command.split(), *env.get("ARGS", "").split()], cwd=f"{base}/p", env=env_, capture_output=True, text=True, errors="replace")
                runs += [f"## {command}: exit {r.returncode}", *clean(r.stdout, base), "--", *clean(r.stderr, base)]
                for line in open(f"{base}/trace", errors="replace"):
                    if (m := re.search(r'execve\("([^"]*/(ld\.bfd|ld\.lld|rust-lld|ld))", \[(.*)', line)) and "ENOENT" not in line and "/rustdoctest" in m[3]:
                        linkers.add("bundled" if "wild-ld" in m[1] else "other")
            seen.append((runs, linkers))
    finally:
        shutil.rmtree(folder, ignore_errors=True)
    (a, _), (b, linkers) = seen
    problems = [] if a == b else ["output differs"]
    if bundled is not None and linkers != ({"bundled", "other"} if bundled == "both" else {"bundled" if bundled else "other"}):
        problems.append(f"linked with {sorted(linkers) or 'nothing'}")
    return f"{name} ({edition})", problems, list(difflib.unified_diff(a, b, "stock", "new", lineterm="", n=0)) if a != b else []


cases = [(name, edition) for name in CASES for edition in ("2021", "2024") if len(sys.argv) < 4 or sys.argv[3] in name]
bad = 0
with cf.ThreadPoolExecutor(os.cpu_count()) as pool:
    for name, problems, diff in pool.map(one, cases):
        bad += bool(problems)
        print("FAIL" if problems else "ok  ", name, *problems)
        for line in diff:
            print("    " + line[:int(os.environ.get("WIDTH", "400"))])
print(f"{len(cases)} cases, {bad} failed")
sys.exit(bool(bad))
