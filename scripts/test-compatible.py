#!/usr/bin/env python3
"""Compares everything a user sees of Cargo on one project: stock, stock again, and another toolchain.

test-compatible.py PROJECT_DIR STOCK OURS [--save DIR] [--steps A,B] [--extra FILE]
test-compatible.py --case NAME|all STOCK OURS [--save DIR]        small built-in projects, one per known kind of fault
test-compatible.py --compare DIR        reads a saved folder again, builds nothing

The arms run side by side. Each has its own copy of the project, CARGO_HOME, HOME, target and
network (only a loopback device, so tests with a fixed port do not meet), and sees the folders at
the same paths through a mount namespace, so it needs root or user namespaces. The
downloaded crates are fetched into your CARGO_HOME once and shared through an overlay.
Only what stock repeats itself counts: `stock2` is a second stock run, and an aspect of a step is
compared in the strictest form in which the two stock runs agree.
A crate that stock builds and ours takes from a stored result is counted as spared, not as a
difference, if ours also does not claim to build it. The other way round is a difference.
The program of a build script that ours takes from a stored result is spared too, though the text
announces its crate: the script itself runs again.
Which of two independent crates ends first is a race that two stock runs can win alike by chance.
So in a real project a changed order of whole messages counts only for crates that were not built,
and the messages of one crate always count in their order. --case compares every order.
Where a crate is announced (Compiling, Running) between the warnings of others depends on which
job is faster, so announcements are compared as a set, apart from the other text.
--extra: JSON list of {"name", "before": shell command in the project, "args": Cargo arguments, "env": {}}

DIR/<arm>/NN-<step>.{json,out,err}, DIR/<arm>/dep-info/NN-<step>/, DIR/<arm>/toolchain.json,
DIR/report.json, DIR/report.txt. Exit status 1: a difference.
"""
import argparse, collections, difflib, hashlib, json, os, pathlib, re, shutil, subprocess, sys, tempfile, time

ARMS = ("stock", "stock2", "scint")
SHARED = ("registry", "git")
LIMIT = int(os.environ.get("LIMIT", 1800))

# What must differ between two builds of the compiler, or between two runs. Applied to every arm.
EXPLAINED = [
    (r"/[^\s\"'`]*/scint-compatible\.\w+/view/", "/", "the folder of this test"),
    (r"/cargo/scint-shared-cache/(debug|release)/build/(?:[^\s\"'`:,)\]]*/)?([^\s\"'`:,)/\]]+)", r"/project/target/\1/<inside>/\2",
     "crates from a registry that ours keeps in CARGO_HOME/scint-shared-cache instead of target"),
    (r"^( +Running `)(?:.* )?\S*/(rustc|rustdoc) (?=.*?--crate-name (\S+))(?:.*?( --cap-lints \w+))?.*`", r"\1\2 \3\4`",
     "the compiler commands that -v prints name the toolchain and carry flags of ours; the crate and --cap-lints are compared"),
    (r"^( +Dirty \S+ v[^:]*): .*", r"\1: <reason>", "-v: ours compares contents and stock times, so the same rebuild gets another reason"),
    (r"cargo-timing-\d{8}T\d+Z", "cargo-timing-<time>", "the time in the name of a timing report"),
    (r"\b\d+(\.\d+)?(ns|µs|ms|s)\b|\b\d+m \d+s\b", "<time>", "durations"),
    (r"^( +Removed) \d+ files?, [\d.]+\w+ total", r"\1 <count>",
     "cargo clean counts what it deletes: ours keeps some files of its own in target, and registry crates outside it"),
    (r"/rustc/[0-9a-f]{40}", "/rustc/<commit>", "the compiler's own commit in paths of the standard library"),
    (r"(?<=thread ')([^']*)' \(\d+\)", r"\1' (<id>)", "thread ids in panic messages"),
    (r"(?<=[ (])(target/(?:[\w-]+/)?(?:debug|release))/(?:deps|build)/(?:[^\s\"'`:,)\]]*/)?([^\s\"'`:,)/\]]+)", r"\1/<inside>/\2",
     "Cargo's intermediate directories, which are not an interface"),
    (r"^ +(?:Checking|Compiling) (?=\S+ v\d)", "    Building ",
     "a crate that a build script needs too is announced as Checking or Compiling, whichever starts first; stock changes with -j"),
    (r"(/target/(?:[\w-]+/)?(?:debug|release))/(?:deps|build)/(?:[^\s\"'`:,)\]]*/)?([^\s\"'`:,)/\]]+)", r"\1/<inside>/\2",
     "Cargo's intermediate directories, which are not an interface"),
    (r"([-/])[0-9a-f]{16}\b", r"\1<hash>", "file name hashes contain the compiler's version"),
]
# Ours also names a library that `#[link]` gives by its path. It is an input of the program.
LIBRARY = re.compile(r" \S+\.(a|so|o|lib|rlib)(?=\s|$)")
EXPLAINED = [(re.compile(pattern, re.M), new, why) for pattern, new, why in EXPLAINED]

class Arm:
    def __init__(self, name, toolchain, other, view, save, wanted, extra):
        self.name, self.toolchain, self.other, self.save = name, toolchain, other, save
        self.project, self.target = view / "project", view / "project/target"
        self.wanted, self.extra, self.count = wanted, extra, 0
        self.env = {k: v for k, v in os.environ.items()
                    if not k.startswith(("CARGO", "RUSTC", "RUSTDOC", "SCINT_", "MAKE")) and k not in ("RUSTFLAGS", "RUSTUP_TOOLCHAIN", "LD_LIBRARY_PATH")}
        rustup = os.environ.get("RUSTUP_HOME") or os.path.expanduser("~/.rustup")
        self.env |= {"HOME": str(view / "home"), "CARGO_HOME": str(view / "cargo"), "RUSTUP_HOME": rustup, "RUSTUP_AUTO_INSTALL": "0"}

    def cargo(self, step, *args, env={}, toolchain=None, always=False, limit=LIMIT, attempts=1):
        if not always and self.wanted and step not in self.wanted and not any(step.startswith(w + "-") for w in self.wanted):
            return
        self.count += 1
        env = {key: value.replace("{project}", str(self.project)) for key, value in env.items()}
        base = self.save / f"{self.count:02}-{step}"
        argv = ["cargo", "+" + (toolchain or self.toolchain), *args]
        for attempt in range(1, attempts + 1):
            start = time.monotonic()
            with open(f"{base}.out", "wb") as out, open(f"{base}.err", "wb") as err:
                try:
                    code = subprocess.run(argv, cwd=self.project, env=self.env | env, stdin=subprocess.DEVNULL, stdout=out, stderr=err, timeout=limit).returncode
                except subprocess.TimeoutExpired:
                    code = "timeout"
            if code == 0:
                break
        record = {"step": step, "args": list(args), "argv": argv, "env": env, "exit": code, "attempt": attempt,
                  "seconds": round(time.monotonic() - start, 3), "files": self.files(base)}
        pathlib.Path(f"{base}.json").write_text(json.dumps(record, indent=1))
        print(f"[{self.name}] {step}: exit {code}, {record['seconds']} s", flush=True)
        # Results are stored after the command, and a file must be newer than the build before it.
        time.sleep(1.1)

    def files(self, base):
        """The files that Cargo leaves for the user, not its intermediate ones."""
        found = []
        for folder in ("debug", "release", "debug/examples", "release/examples", "doc", "package"):
            root = self.target / folder
            paths = sorted(root.rglob("*") if folder == "doc" else root.glob("*")) if root.is_dir() else []
            for path in paths:
                if path.name.startswith(".") or not path.is_file():
                    continue
                stat, name = path.stat(), str(path.relative_to(self.target))
                found.append([name, oct(stat.st_mode & 0o7777), stat.st_size])
                if path.suffix == ".d":
                    copy = self.save / "dep-info" / base.name / name
                    copy.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(path, copy)
        return found

    def record(self):
        (self.save / "toolchain.json").write_text(json.dumps(identity(self.toolchain), indent=1))
        meta = json.loads(subprocess.run(["cargo", "+" + self.toolchain, "metadata", "--format-version=1", "--no-deps", "--offline"], cwd=self.project,
                                         env=self.env, stdout=subprocess.PIPE, check=True).stdout)
        members = meta.get("workspace_default_members") or meta["workspace_members"]
        packages = [p for p in meta["packages"] if p["id"] in members]
        targets = [t for p in packages for t in p["targets"]]
        has = lambda *kinds: any(set(kinds) & set(t["kind"]) for t in targets)
        libs = {"lib", "rlib", "dylib", "cdylib", "staticlib", "proc-macro"}
        main = next((pathlib.Path(t["src_path"]) for kind in ("bin", *sorted(libs)) for t in targets if kind in t["kind"]), None)
        manifest = pathlib.Path(packages[0]["manifest_path"]) if packages else None
        cargo, js = self.cargo, "--message-format=json"

        cargo("list", "--list")
        cargo("metadata", "metadata", "--format-version=1")
        cargo("check-first", "check")
        cargo("check-repeat", "check")
        cargo("check-json", "check", js)
        cargo("build-first", "build", js)
        cargo("build-repeat", "build")
        if has("bin"):
            cargo("run", "run", "--", "--help")
        cargo("test-build", "test", "--no-run")
        # A test that fails by chance must not decide. One that always fails does so three times.
        cargo("test", "test", "--no-fail-fast", attempts=3)
        cargo("test-json", "test", "--no-run", js)
        if has(*libs):
            cargo("test-doc", "test", "--doc")
        cargo("clippy", "clippy")
        cargo("clippy-json", "clippy", js)
        cargo("doc", "doc", "--no-deps")
        cargo("release", "build", "--release")
        cargo("release-json", "build", "--release", js)
        if has("bin"):
            cargo("run-release", "run", "--release", "--", "--help")
        cargo("features-none", "check", "--no-default-features", js)
        cargo("features-all", "check", "--all-features", js)
        if len(meta["workspace_members"]) > 1:
            cargo("workspace", "check", "--workspace", js)
        if packages:
            cargo("package", "build", "-p", packages[0]["id"], js)
        cargo("locked", "build", "--locked", "--offline", js)
        cargo("jobs", "build", "-j", "3", js)
        cargo("path", "build", js, env={"PATH": f"{self.project.parent}/none:{self.env['PATH']}"})
        cargo("library-path", "build", js, env={"LD_LIBRARY_PATH": f"{self.project.parent}/none"})
        cargo("bad-argument", "build", "--no-such-option")
        cargo("bad-package", "build", "-p", "no-such-package-here")

        if main:
            original = main.read_text()
            for name, line in (("edit", "let _scint_edit = std::process::id();"), ("warning", "let scint_unused = 1;"),
                               ("error", 'let _scint_edit: u32 = "text";'), ("syntax", "let = ;")):
                main.write_text(edited(original, line))
                cargo(f"{name}-check", "check")
                cargo(f"{name}-build", "build", js)
                if name == "edit":
                    if has("bin"):
                        cargo("edit-run", "run", "--", "--help")
                    cargo("edit-test", "test", "--no-run", js)
                    cargo("edit-release", "build", "--release", js)
            main.write_text(original)
            cargo("repair-check", "check")
            cargo("repair-build", "build", js)

            for module in re.findall(r"^(?:pub(?:\([^)]*\))? )?mod (\w+);", original, re.M):
                old = main.parent / f"{module}.rs"
                if old.is_file() and not (main.parent / module).exists():
                    new = main.parent / module / "mod.rs"
                    new.parent.mkdir()
                    old.rename(new)
                    cargo("rename-check", "check")
                    cargo("rename-build", "build", js)
                    new.rename(old)
                    new.parent.rmdir()
                    cargo("rename-back", "build", js)
                    break

        if manifest:
            lock = self.project / "Cargo.lock"
            texts = {path: path.read_text() for path in (manifest, lock) if path.is_file()}
            changed, hits = re.subn(r'^(version\s*=\s*")[^"]+"', r'\g<1>90.1.2"', texts[manifest], count=1, flags=re.M)
            if hits:
                manifest.write_text(changed)
                cargo("manifest-locked", "check", "--locked", "--offline")
                cargo("manifest-check", "check", "--offline")
                cargo("manifest-build", "build", "--offline", js)
                for path, text in texts.items():
                    path.write_text(text)
                cargo("manifest-back", "build", "--offline", js)
            manifest.write_text(texts[manifest] + '\n[package]\nname = 3\n')
            cargo("manifest-broken", "check")
            manifest.write_text(texts[manifest])

        if self.selected("deleted"):
            shutil.rmtree(self.target, ignore_errors=True)
        cargo("deleted-check", "check")
        if self.selected("deleted"):
            shutil.rmtree(self.target, ignore_errors=True)
        cargo("deleted-build", "build", js)
        if has("bin"):
            cargo("deleted-run", "run", "--", "--help")

        for step in self.extra:
            if step.get("before"):
                subprocess.run(step["before"], shell=True, cwd=self.project, env=self.env, check=True)
            cargo(step["name"], *step["args"], env=step.get("env", {}), always=True, limit=step.get("limit", LIMIT))

        # Last, because the other toolchain leaves its files in every arm.
        cargo("other-toolchain", "build", js, toolchain=self.other)
        cargo("other-toolchain-back", "build", js)
        cargo("other-toolchain-check", "check")
        cargo("clean", "clean")

    def selected(self, step):
        return not self.wanted or any(w.startswith(step) for w in self.wanted)


# Prints the files that a process got from its parent. Its own directory handle is gone when it looks.
OPEN = """fn open() -> String {
    let mut found: Vec<_> = std::fs::read_dir("/proc/self/fd").unwrap().map(|e| e.unwrap().path()).collect::<Vec<_>>().iter()
        .filter_map(|p| std::fs::read_link(p).ok()).map(|p| p.display().to_string())
        .filter(|p| p.starts_with('/') && !p.starts_with("/dev/") && !p.starts_with("/proc/") && !p.ends_with(".out") && !p.ends_with(".err")).collect();
    found.sort();
    format!("open: {found:?}")
}
"""
PACKAGE = '[package]\nname = "app"\nversion = "0.1.0"\nedition = "2021"\n'
LOG_OPEN = '#!/bin/sh\nls -l /proc/$$/fd | grep -oE "[-]> /.*" | grep -vE "/dev/|/proc/|[.](out|err)$" | sort -u | sed "s,^,%s ," >> "$(dirname "$0")/open.log"\n'
CASES = {
    "descriptors": ({
        "Cargo.toml": PACKAGE, "build.rs": OPEN + 'fn main() {\n    println!("cargo:rerun-if-changed=build.rs");\n    println!("cargo:warning=build script, {}", open());\n}\n',
        "src/main.rs": OPEN + 'fn main() {\n    println!("program, {}", open());\n    println!("{}", std::fs::read_to_string("open.log").unwrap_or_default());\n}\n#[test]\nfn t() {\n    println!("test, {}", open());\n}\n',
        "linker.sh": LOG_OPEN % "linker" + 'exec cc "$@"\n', "wrapper.sh": LOG_OPEN % "wrapper" + 'exec "$@"\n'},
        [{"name": "plain", "args": ["run"]}, {"name": "test", "args": ["test", "--", "--nocapture"]},
         {"name": "linker", "before": "chmod +x *.sh; rm -f open.log; touch src/main.rs", "args": ["run"],
          "env": {"CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER": "{project}/linker.sh"}},
         {"name": "wrapper", "before": "rm -f open.log; touch src/main.rs", "args": ["run"], "env": {"RUSTC_WRAPPER": "{project}/wrapper.sh"}}]),
    # A server started by a build script, a wrapper or a program lives on. Later commands must not wait for it.
    "daemon": ({
        "Cargo.toml": PACKAGE, "build.rs": 'fn main() {\n    println!("cargo:rerun-if-changed=build.rs");\n    serve();\n}\nfn serve() {\n    use std::{os::unix::process::CommandExt, process::*};\n'
        '    Command::new("sleep").arg("45").process_group(0).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();\n}\n',
        "src/main.rs": "fn main() {}\n", "wrapper.sh": '#!/bin/sh\nsetsid sleep 45 </dev/null >/dev/null 2>&1 &\nexec "$@"\n'},
        [{"name": "start", "args": ["build"]}, {"name": "check", "args": ["check"], "limit": 15}, {"name": "edit", "before": "echo >> src/main.rs", "args": ["build"], "limit": 15},
         {"name": "script-again", "before": "echo >> build.rs", "args": ["build"], "limit": 15}, {"name": "clean", "args": ["clean"], "limit": 15},
         {"name": "wrapped", "before": "chmod +x wrapper.sh", "args": ["build"], "env": {"RUSTC_WRAPPER": "{project}/wrapper.sh"}},
         {"name": "wrapped-edit", "before": "echo >> src/main.rs", "args": ["build"], "limit": 15}, {"name": "wrapped-clean", "args": ["clean"], "limit": 15}]),
    "body-edit": ({
        "Cargo.toml": PACKAGE, "src/lib.rs": "pub fn value() -> u32 {\n    1\n}\n", "src/main.rs": 'fn main() {\n    println!("{}", app::value());\n}\n'},
        [{"name": f"{name}-{number}", "before": f"sed -i 's/^    [0-9]*$/    {turn}/' src/lib.rs", "args": [command, *rest, "--message-format=json"]}
         for name, command, *rest in (["check", "check"], ["build", "build"], ["release", "build", "--release"], ["test", "test", "--no-run"])
         for number, turn in enumerate((1, 2, 2, 3))]
        + [{"name": "run", "args": ["run"]}]),
    "failing-crate": ({
        "Cargo.toml": '[workspace]\nmembers = ["a", "b", "c", "slow", "bad"]\nresolver = "2"\n',
        **{f"{n}/Cargo.toml": PACKAGE.replace("app", n) for n in ("a", "b", "c", "slow", "bad")}, **{f"{n}/src/lib.rs": "pub fn f() {}\n" for n in ("a", "b", "c")},
        "slow/src/lib.rs": "".join(f"pub fn f{i}(x: u64) -> Vec<u64> {{ (0..x).map(|y| y * {i}).collect() }}\n" for i in range(4000)),
        "bad/src/lib.rs": 'pub fn f() -> u32 {\n    "text"\n}\n'},
        [{"name": f"{command}-{turn}", "args": [command, "--keep-going", "--message-format=json"]} for command in ("check", "build") for turn in (1, 2)]),
    "help": ({"Cargo.toml": PACKAGE, "src/lib.rs": ""},
             [{"name": "help" + "".join(args), "args": [*args, "--help"]} for args in
              ([], ["build"], ["check"], ["run"], ["test"], ["clean"], ["doc"], ["fix"], ["install"], ["metadata"], ["package"], ["tree"])]
             + [{"name": "options", "args": ["-Zhelp"]}, {"name": "unknown", "args": ["biuld"]}, {"name": "similar", "args": ["gcc"]}]),
    # Another number of jobs or search path is no reason to build again.
    "environment": ({
        "Cargo.toml": PACKAGE, "build.rs": 'fn main() {\n    println!("cargo:rerun-if-changed=build.rs");\n}\n', "src/lib.rs": "pub fn f() {}\n",
        "src/main.rs": 'fn main() {\n    app::f();\n    println!("ran");\n}\n'},
        [{"name": f"{name}-{profile}", "args": [*command, *more], "env": env} for profile, command in (("dev", ["run"]), ("release", ["run", "--release"]))
         for name, more, env in (("first", [], {}), ("again", [], {}), ("jobs", ["-j", "3"], {}), ("path", [], {"PATH": "{project}/none:" + os.environ["PATH"]}),
                                 ("library-path", [], {"LD_LIBRARY_PATH": "{project}/none"}))]),
    # What only changes the output is no reason to build again. The vendored crate has warnings, which only -vv shows.
    "output": ({
        ".cargo/config.toml": '[source.crates-io]\nreplace-with = "vendored"\n[source.vendored]\ndirectory = "vendor"\n',
        "vendor/noisy/Cargo.toml": PACKAGE.replace("app", "noisy"), "vendor/noisy/src/lib.rs": "pub fn f() {\n    let unused = 1;\n}\n",
        "vendor/noisy/.cargo-checksum.json": '{"files":{},"package":"' + "0" * 64 + '"}',
        "Cargo.toml": PACKAGE + '[dependencies]\nnoisy = "0.1"\n', "src/lib.rs": "pub fn f() {\n    let unused = 1;\n    noisy::f();\n}\n",
        "src/main.rs": "fn main() {\n    app::f();\n}\n#[test]\nfn t() {}\n"},
        [step for command in (["build"], ["check"], ["test", "--no-run"], ["build", "--release"]) for name in ["".join(command)] for step in
         [{"name": f"{name}-first", "args": command}]
         + [{"name": f"{name}-{'-'.join([*more, *env, *env.values()])}", "args": [*command, *more], "env": env} for more, env in
            [([o], {}) for o in ("-v", "-vv", "-q", "--color=always", "--message-format=short", "--message-format=json", "--message-format=json-diagnostic-rendered-ansi",
                                 "--timings", "--keep-going", "-j1", "--future-incompat-report")]
            + [([], {k: v}) for k, v in (("CARGO_TERM_COLOR", "always"), ("CARGO_TERM_QUIET", "true"), ("CARGO_TERM_VERBOSE", "true"), ("CARGO_TERM_HYPERLINKS", "true"),
                                         ("CARGO_TERM_UNICODE", "false"), ("NO_COLOR", "1"), ("TERM", "dumb"), ("COLUMNS", "40"))]
            + [([], {"CARGO_TERM_PROGRESS_WHEN": "always", "CARGO_TERM_PROGRESS_WIDTH": "60"})] if not (more == ["--keep-going"] and command[0] == "test")]
         + [{"name": f"{name}-edit-vv", "before": "echo >> src/main.rs", "args": [*command, "-vv"]}, {"name": f"{name}-edit-back", "before": "echo >> src/main.rs", "args": command},
            {"name": f"{name}-deleted-vv", "before": "rm -rf target", "args": [*command, "-vv"]}, {"name": f"{name}-after-vv", "args": command}]]),
    # A library that only an attribute names, written by a macro.
    "path-library": ({
        "Cargo.toml": PACKAGE, "build.rs": 'fn main() {\n    println!("cargo:rerun-if-changed=build.rs");\n    println!("cargo:rustc-link-search=native={}", std::env::var("CARGO_MANIFEST_DIR").unwrap());\n}\n',
        "src/main.rs": 'macro_rules! library {\n    () => {\n        #[link(name = "sub/libvalue.a", kind = "static", modifiers = "+verbatim")]\n        extern "C" {\n            fn value() -> i32;\n        }\n    };\n}\nlibrary!();\n'
        'fn main() {\n    println!("{}", unsafe { value() });\n}\n'},
        [{"name": f"{name}-{profile}", "before": f"sleep 1; mkdir -p sub; echo 'int value(void){{return {value};}}' > sub/v.c; cc -c sub/v.c -o sub/v.o; rm -rf sub/libvalue.a target; ar crs sub/libvalue.a sub/v.o",
          "args": command} for profile, command in (("dev", ["run"]), ("release", ["run", "--release"])) for name, value in (("first", 1), ("changed", 2))]),
    "assembler-file": ({
        "Cargo.toml": PACKAGE, "blob": "1", "src/main.rs": 'core::arch::global_asm!(".pushsection .rodata", ".globl BLOB", "BLOB:", ".incbin \\"blob\\"", ".popsection");\n'
        'extern "C" {\n    static BLOB: u8;\n}\nfn main() {\n    println!("{}", unsafe { *core::ptr::addr_of!(BLOB) } as char);\n}\n'},
        [{"name": "first", "args": ["run"]}, {"name": "changed", "before": "sleep 1; printf 2 > blob; rm -rf target", "args": ["run"]}]),
}


def edited(text, line):
    """The line becomes the first one of main(), or of a new function at the end."""
    new, hits = re.subn(r"^((?:pub )?(?:async )?fn main\(\)[^{]*\{)", lambda m: f"{m[1]}\n    {line}", text, count=1, flags=re.M)
    return new if hits else f"{text}\npub fn scint_edit() {{\n    {line}\n}}\n"


def identity(toolchain):
    def said(*argv):
        return subprocess.run(argv, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True).stdout.strip()
    root = pathlib.Path(said("rustc", f"+{toolchain}", "--print", "sysroot")).resolve()
    files = [root / "bin/cargo", root / "bin/rustc", *sorted((root / "lib").glob("librustc_driver-*"))]
    return {"name": toolchain, "root": str(root), "rustc": said("rustc", f"+{toolchain}", "-vV"), "cargo": said("cargo", f"+{toolchain}", "-V"),
            "sha256": {f.name: hashlib.sha256(f.read_bytes()).hexdigest() for f in files if f.is_file()}}


def record(options):
    save = pathlib.Path(options.save).resolve()
    work = pathlib.Path(tempfile.mkdtemp(prefix="scint-compatible.", dir=os.environ.get("TMPDIR")))
    try:
        project, view = pathlib.Path(options.project).resolve(), work / "view"
        view.mkdir()
        seed = work / "seed"
        shutil.copytree(project, seed / "project", symlinks=True, ignore=lambda folder, names: ["target"] if pathlib.Path(folder) == project else [])
        (seed / "home").mkdir()
        cargo_home = pathlib.Path(os.environ.get("CARGO_HOME") or os.path.expanduser("~/.cargo")).resolve()
        subprocess.run(["cargo", f"+{options.stock}", "fetch"], cwd=seed / "project", stderr=subprocess.DEVNULL, check=True)
        for name in SHARED:
            (cargo_home / name).mkdir(exist_ok=True)
            for folder in ("cargo", "upper", "working"):
                (seed / folder / name).mkdir(parents=True)
        space = ["unshare", "-mn"] if os.geteuid() == 0 else ["unshare", "-rmn"]
        running = []
        for arm in ARMS:
            subprocess.run(["cp", "-a", "--reflink=auto", seed, work / arm], check=True)
            (save / arm).mkdir(parents=True)
            ours = arm == "scint"
            inside = [str(work / arm), str(view), str(save / arm), str(cargo_home), arm, options.ours if ours else options.stock, options.stock if ours else options.ours,
                      options.steps or "", options.extra and str(pathlib.Path(options.extra).resolve()) or ""]
            running.append(subprocess.Popen([*space, sys.executable, "-I", os.path.realpath(__file__), "--inside", *inside]))
        if any([p.wait() for p in running]):
            sys.exit("an arm could not be recorded")
    finally:
        shutil.rmtree(work, ignore_errors=True)


def inside(root, view, save, cargo_home, arm, toolchain, other, steps, extra):
    subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
    subprocess.run(["mount", "--make-rprivate", "/"], check=True)
    subprocess.run(["mount", "--bind", root, view], check=True)
    for name in SHARED:
        layers = f"lowerdir={cargo_home}/{name},upperdir={view}/upper/{name},workdir={view}/working/{name}"
        subprocess.run(["mount", "-t", "overlay", "overlay", "-o", layers, f"{view}/cargo/{name}"], check=True)
    os.chdir(view)
    Arm(arm, toolchain, other, pathlib.Path(view), pathlib.Path(save), [s for s in steps.split(",") if s],
        json.loads(pathlib.Path(extra).read_text()) if extra else []).record()


def explain(text, used):
    for pattern, new, why in EXPLAINED:
        text, hits = pattern.subn(new, text)
        if hits:
            used[why] += hits
    return text


def stable(first, second, ours):
    """Lines that both stock runs have must be there. A new line needs an unsteady one to stand for."""
    a, b, c = map(collections.Counter, (first, second, ours))
    always, ever = a & b, a | b
    missing, new = always - c, c - ever
    unsteady = sum((ever - always).values())
    return [f"- {x}" for x in missing.elements()] + ([f"+ {x}" for x in new.elements()] if sum(new.values()) > unsteady else [])


BUILDING = "    Building "
ANNOUNCED = re.compile(r" +(Building|Running `rust(c|doc) )")


def package(line):
    """The crate and version that a `Building` line or an artifact message is about."""
    if line.startswith(BUILDING):
        name, version = line[len(BUILDING):].split(" ")[:2]
        return name, version.removeprefix("v")
    path, _, version = json.loads(line)["package_id"].rpartition("#")
    return tuple(version.split("@", 1)) if "@" in version else (path.rstrip("/").rsplit("/", 1)[-1], version)


def without_spared(first, second, ours):
    """Accepts stored results: removes them from stock's text and marks them as built in ours."""
    first, second, ours = dict(first), dict(second), dict(ours)
    says = collections.Counter(line for line in ours.get("text", []) if line.startswith(BUILDING))
    claimed, count = {package(line) for line in says}, 0
    for view in (first, second):
        kept, left = [], says.copy()
        for line in view.get("text", []):
            if line.startswith(BUILDING):
                left[line] -= 1
                if left[line] < 0:
                    count += view is first
                    continue
            kept.append(line)
        view["text"] = kept
    if "built units" in first and "built units" in ours:
        both, units = set(first["built units"]) & set(second.get("built units", [])), []
        for line in ours["built units"]:
            built = line.replace('"fresh": true', '"fresh": false')
            stored = line != built and built in both and line not in both
            units.append(built if stored and (package(line) not in claimed or '"custom-build"' in line) else line)
        ours["built units"] = sorted(units)
    return first, second, ours, count


SUMMARY = re.compile(r"(warning|error): .* generated \d+|    (Finished|Blocking)|error: could not compile")


def blocks(text):
    """The messages of a text, each with its own lines in their order."""
    found = [[]]
    for line in text:
        if SUMMARY.match(line) or found[-1] and SUMMARY.match(found[-1][-1]):
            found.append([])
        found[-1].append(line)
        if not line.strip():
            found.append([])
    return sorted(found)


def lines(first, second, ours, race=False):
    """Returns the form that was compared and the differences in it."""
    if race and first == second and first != ours and blocks(first) == blocks(ours):
        return "same messages in another order", []
    if first == second:
        return "same lines in the same order", [x for x in difflib.unified_diff(first, ours, "stock", "ours", n=1, lineterm="")]
    if sorted(first) == sorted(second):
        return "same lines, stock changes their order", stable(first, second, ours) or stable(ours, ours, first)
    return "lines that stock repeats", stable(first, second, ours)


class Saved:
    def __init__(self, folder, used):
        self.steps, self.used = {}, used
        roots = [json.loads((folder.parent / arm / "toolchain.json").read_text())["root"] for arm in ("stock", "scint")]

        def explained(text):
            for root in roots:
                text = text.replace(root + "/", "<toolchain>/")
            return explain(text, used)
        for path in sorted(folder.glob("[0-9]*.json")):
            data = json.loads(path.read_text())
            base = str(path)[:-5]
            read = lambda end: explained(pathlib.Path(base + end).read_bytes().decode(errors="replace"))
            self.steps[data["step"]] = view = {"exit": [str(data["exit"])]}
            if data["args"][0] == "metadata" and "--help" not in data["args"] and data["exit"] == 0:
                view["metadata"] = json.dumps(json.loads(read(".out")), indent=1).splitlines()
            elif "--message-format=json" in data["args"]:
                view |= self.messages(read(".out"))
            else:
                view["output"] = read(".out").splitlines()
            view["text"] = read(".err").splitlines()
            view["files"] = sorted({explain(f"{name} {mode}", used) for name, mode, _ in data["files"] if not name.startswith("doc/")})
            view["documentation"] = sorted(explain(name, used) for name, _, _ in data["files"] if name.startswith("doc/"))
            info = folder / "dep-info" / path.stem
            view["dep-info"] = [LIBRARY.sub("", explain(f"{d.relative_to(info)}: {line}", used)) for d in sorted(info.rglob("*.d")) for line in sorted(d.read_text().splitlines())]

    def messages(self, text):
        """One aspect for what was built, one for the messages of each unit in their order."""
        units, artifacts, other, order = collections.defaultdict(list), [], [], []
        for line in text.splitlines():
            try:
                data = json.loads(line)
            except ValueError:
                other.append(line)
                continue
            order.append(f"{'fresh ' if data.get('fresh') else ''}{data['reason']} {data.get('package_id')} {data.get('target', {}).get('kind')}")
            if data["reason"] == "compiler-message":
                units[data["package_id"] + " " + json.dumps(data["target"], sort_keys=True)].append(json.dumps(data["message"], sort_keys=True))
            elif data["reason"] in ("compiler-artifact", "build-script-executed"):
                artifacts.append(json.dumps(data, sort_keys=True))
            else:
                other.append(json.dumps(data, sort_keys=True))
        # Units finish in any order, the messages of one unit do not. The order of all lines counts
        # where both stock runs agree on it.
        return {"message order": order, "built units": sorted(artifacts), "other messages": other,
                "diagnostics": [f"{unit}: {m}" for unit in sorted(units) for m in units[unit]]}


def compare(folder):
    used = collections.Counter()
    arms = {arm: Saved(folder / arm, used).steps for arm in ARMS}
    found, forms, compared, spared = [], collections.Counter(), 0, 0
    for step, first in arms["stock"].items():
        second, ours = arms["stock2"].get(step), arms["scint"].get(step)
        if second is None or ours is None:
            found.append({"step": step, "aspect": "step", "form": "", "differences": ["the step did not run in every arm"]})
            continue
        first, second, ours, count = without_spared(first, second, ours)
        spared += count
        for view in (first, second, ours):
            text = view.get("text", [])
            view["announced"] = sorted(line for line in text if ANNOUNCED.match(line))
            view["text"] = [line for line in text if not ANNOUNCED.match(line)]
        project = folder.name not in CASES
        if project and "message order" in first and "message order" in ours:
            for view in (first, second, ours):
                fresh = [set(line.partition(" ")[2] for line in v["message order"] if line.startswith("fresh ")) for v in (first, second, ours)]
                view["fresh order"] = [line for line in view["message order"] if line.startswith("fresh ") and all(line.partition(" ")[2] in f for f in fresh)]
            for view in (first, second, ours):
                view["message order"] = sorted(line.replace("fresh ", "", 1) for line in view["message order"])
        elif "message order" in first and "message order" in ours:
            for view in (first, second, ours):
                view["message order"] = [line.replace("fresh ", "", 1) for line in view["message order"]]
        for aspect in first.keys() | ours.keys():
            form, differences = lines(first.get(aspect, []), second.get(aspect, []), ours.get(aspect, []), project and aspect == "text")
            compared += 1
            forms[form] += 1
            if differences:
                found.append({"step": step, "aspect": aspect, "form": form, "differences": differences})
    for step in arms["scint"].keys() - arms["stock"].keys():
        found.append({"step": step, "aspect": "step", "form": "", "differences": ["stock did not run this step"]})
    toolchains = {arm: json.loads((folder / arm / "toolchain.json").read_text()) for arm in ARMS}
    report = {"steps": len(arms["stock"]), "compared": compared, "forms": forms, "spared": spared, "explained": used, "toolchains": toolchains, "differences": found}
    (folder / "report.json").write_text(json.dumps(report, indent=1))
    text = []
    for arm in ("stock", "scint"):
        t = toolchains[arm]
        text.append(f"{arm}: {t['name']}, {t['cargo']}, " + ", ".join(f"{name} {digest[:16]}" for name, digest in t["sha256"].items()))
    for item in found:
        text.append(f"FAIL {item['step']}, {item['aspect']} ({item['form']}): {len(item['differences'])} lines")
        text += [f"    {line[:400]}" for line in item["differences"][:12]]
    text.append(f"{len(arms['stock'])} steps, {compared} comparisons, {len(found)} different, {spared} crates spared")
    (folder / "report.txt").write_text("\n".join(text) + "\n")
    print("\n".join(text))
    return bool(found) or not compared


def cases(wanted, stock, ours, save):
    failed = []
    with tempfile.TemporaryDirectory(prefix="scint-compatible-case.") as folder:
        folder, running = pathlib.Path(folder), {}
        for name in CASES if wanted == "all" else [wanted]:
            files, steps = CASES[name]
            for path, text in files.items():
                path = folder / name / path
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(text)
                path.chmod(0o755 if path.suffix == ".sh" else 0o644)
            (folder / f"{name}.json").write_text(json.dumps(steps))
            out = pathlib.Path(save) if save else folder / "saved"
            log = open(folder / f"{name}.log", "w+")
            running[name] = log, subprocess.Popen([sys.executable, "-I", os.path.realpath(__file__), folder / name, stock, ours, "--steps", "list,metadata",
                                                   "--extra", folder / f"{name}.json", "--save", out / name], stdout=log, stderr=log)
        for name, (log, process) in running.items():
            if process.wait():
                failed.append(name)
            log.seek(0)
            print(f"== {name}", *(line for line in log.read().splitlines() if not line.startswith("[")), sep="\n")
    print(f"{len(running)} cases, different: {', '.join(failed) or 'none'}")
    return bool(failed)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--inside"]:
        inside(*sys.argv[2:])
        sys.exit()
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("project", nargs="?")
    parser.add_argument("stock", nargs="?")
    parser.add_argument("ours", nargs="?")
    parser.add_argument("--save")
    parser.add_argument("--steps", help="only these steps, or their first word: check,edit")
    parser.add_argument("--extra")
    parser.add_argument("--compare", metavar="DIR")
    parser.add_argument("--case", choices=[*CASES, "all"])
    options = parser.parse_args()
    if options.compare:
        sys.exit(compare(pathlib.Path(options.compare)))
    if options.case:
        sys.exit(cases(options.case, options.project, options.stock, options.save))
    if not options.ours:
        parser.error("PROJECT_DIR STOCK OURS, or --compare DIR")
    temporary = None if options.save else tempfile.mkdtemp(prefix="scint-compatible-save.")
    options.save = options.save or temporary
    record(options)
    result = compare(pathlib.Path(options.save))
    if temporary and not result:
        shutil.rmtree(temporary)
    elif temporary:
        print(f"saved in {temporary}")
    sys.exit(result)
