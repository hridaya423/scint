#!/usr/bin/env python3
"""Cargo must not start rustdoc for a library known to have no doctests, and must never miss one that appears.
usage: test-no-doctests.py TOOLCHAIN [STOCK]   Linux, needs strace. Every step is compared with stock Cargo."""
import concurrent.futures as cf, contextlib, difflib, io, itertools, os, pty, re, shutil, subprocess, sys, tempfile

new, stock = sys.argv[1], (sys.argv[2:] or ["1.100.0"])[0]
root, sides, bad, steps = "", [], [], [0]


if os.environ.get("TMPDIR") and not os.access(os.environ["TMPDIR"], os.W_OK):
    sys.exit(f"TMPDIR {os.environ['TMPDIR']} is not writable: rustdoc would fail in every step")

class Side:
    def __init__(self, toolchain):
        self.tc = toolchain
        self.dir = f"{root}/{'a' if toolchain == stock else 'b'}"
        self.p = f"{self.dir}/p"
        os.makedirs(f"{self.dir}/home")
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(("CARGO_", "SCINT_", "RUSTDOC", "RUSTFLAGS", "TERMINFO"))}
        self.env |= {"CARGO_HOME": f"{self.dir}/home", "RUSTUP_AUTO_INSTALL": "0", "CARGO_NET_OFFLINE": "true", "RUSTUP_TOOLCHAIN": toolchain, "CARGO_TERM_PROGRESS_WHEN": "never"}

    def put(self, name, text):
        path = f"{self.p}/{name}"
        os.makedirs(os.path.dirname(path), exist_ok=True)
        open(path, "w").write(text)

    def clean(self, text):
        text = re.sub(r"(finished |ran |took )(in )?[0-9.]+m?s", "TIME", text.replace(self.dir, "DIR"))
        text = re.sub(r"\(target/[^)]*\)", "(EXE)", text)
        text = re.sub(r"successfully: `[^`]*`", "successfully: COMMAND", text)
        text = re.sub(r"thread 'main' \(\d+\)", "thread 'main'", text)
        text = re.sub(r"DIR/p/target/\S*/out/", "OUT_DIR/", text)
        text = re.sub(r"rustdoctest\w+", "TMP", text)
        text = re.sub(r"target\(s\) in (\d+m )?[0-9.]+s", "target(s) in TIME", text.replace("\r", ""))
        lines = [l for l in text.split("\n") if not re.match(r"(\x1b\[[0-9;]*m)* *(Blocking|Compiling|Locking|Adding) ", l)]
        return "\n".join(self.summaries_in_order(lines))

    @staticmethod
    def summaries_in_order(lines):
        """Stock Cargo has no fixed order here: the library races its test build, and doctests race each other."""
        for racing, group in itertools.groupby(lines, lambda l: bool(re.search(r"warning.*generated \d+ warnings?|^test \S+\.\w+ - ", l))):
            yield from sorted(re.sub(r"(generated \d+ warnings?) \(.*\)", r"\1", l) for l in group) if racing else group

    def run(self, args, env=None, term=None):
        trace = f"{self.dir}/trace"
        command = ["strace", "-f", "--seccomp-bpf", "-qq", "-e", "trace=execve", "-o", trace, "cargo", *args]
        e = self.env | (env or {})
        if term is None:
            r = subprocess.run(command, cwd=self.p, env=e, capture_output=True, text=True)
            out = f"exit {r.returncode}\n{r.stdout}\n--\n{r.stderr}"
        else:
            e["TERM"] = term
            main, child = pty.openpty()
            q = subprocess.Popen(command, cwd=self.p, env=e, stdin=child, stdout=child, stderr=child)
            os.close(child)
            data = b""
            while True:
                try:
                    part = os.read(main, 65536)
                except OSError:
                    break
                if not part:
                    break
                data += part
            os.close(main)
            out = f"exit {q.wait()}\n{data.decode()}"
        starts = len({l.split()[0] for l in open(trace) if re.search(r'execve\("[^"]*/rustdoc".*"--test"', l)})
        return self.clean(out), starts


def step(name, args="test", skip=None, env=None, term=None, runs=None):
    """skip: True if rustdoc must not start, False if it must, None if either is fine; runs: how often exactly."""
    steps[0] += 1
    (a, _), (b, starts) = (s.run(args.split(), env, term) for s in sides)
    problems = ([] if a == b else ["output differs"]) + ([] if skip is None or skip == (starts == 0) else [f"rustdoc started {starts} times"])
    problems += [] if runs in (None, starts) else [f"rustdoc started {starts} times, not {runs}"]
    print("ok  " if not problems else "FAIL", name, *problems, flush=True)
    if problems:
        bad.append(name)
        if a != b:
            print(*difflib.unified_diff(a.split("\n"), b.split("\n"), "stock", "new", lineterm="", n=0), sep="\n")


def put(name, text):
    for s in sides:
        s.put(name, text)


def project(**files):
    for s in sides:
        shutil.rmtree(s.p, ignore_errors=True)
    for name, text in files.items():
        put(name.replace("__", "/").replace("_rs", ".rs").replace("_toml", ".toml").replace("_txt", ".txt"), text)


def manifest(name="z", edition=2024, more=""):
    return f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "{edition}"\n{more}'


TEST = "/// ```\n/// assert_eq!(1 + 1, 2);\n/// ```\npub fn tested() {}\n"
PLAIN = "/// Plain words.\npub fn plain() {}\n"


def editions_and_options():
    for edition in (2018, 2021, 2024):
        project(Cargo_toml=manifest(edition=edition), src__lib_rs=PLAIN)
        step(f"{edition}: first run", skip=False)
        step(f"{edition}: nothing changed", skip=True)
        put("src/lib.rs", PLAIN + TEST)
        step(f"{edition}: a doctest appears", skip=None if edition == 2024 else False)
        step(f"{edition}: a doctest stays")
        put("src/lib.rs", PLAIN + TEST.replace("2)", "3)"))
        step(f"{edition}: it fails")
        put("src/lib.rs", PLAIN + "/// ```ignore\n/// x\n/// ```\npub fn i() {}\n")
        step(f"{edition}: only an ignored one", skip=False)
        step(f"{edition}: only an ignored one, again", skip=False)
        put("src/lib.rs", PLAIN)
        step(f"{edition}: back, first", skip=None)
        step(f"{edition}: back, again", skip=True)
    for args in ("test plain", "test --lib", "test --doc", "test -- a b", "test --all-targets", "test --workspace"):
        step(args)
    step("test --doc, again", "test --doc", skip=None)
    for args in ("test -- --nocapture", "test -- --list", "test -q", "test --doc -- --test-threads=1"):
        step(args, args, skip=False)
    step("after the options", skip=True)
    for term in ("xterm", "xterm-256color", "screen-256color", "tmux-256color", "linux", "dumb", "vt100", "vt220", "rxvt", "no-such-terminal", ""):
        step(f"terminal {term or 'without a name'}", term=term, skip=True if term.startswith(("xterm", "tmux")) else None)
    step("terminal, own terminfo folder", term="xterm", env={"TERMINFO": "/nonexistent"}, skip=False)


def hidden_modules():
    project(Cargo_toml=manifest(), src__lib_rs='#[cfg(doctest)]\nmod hidden;\n#[cfg(doc)]\npub mod shown;\n', src__hidden_rs=PLAIN, src__shown_rs=PLAIN)
    step("cfg(doctest) module: first", skip=False)
    step("cfg(doctest) module: again", skip=False)
    put("src/hidden.rs", PLAIN + TEST)
    step("cfg(doctest) module: doctest appears", skip=False)
    put("src/hidden.rs", PLAIN)
    put("src/shown.rs", TEST)
    step("cfg(doc) module: doctest appears", skip=False)
    put("src/shown.rs", PLAIN)
    step("both back", skip=None)
    step("both back, again", skip=False)
    put("src/hidden/mod.rs", TEST)
    step("a second file for the module", skip=False)


def text_and_variables():
    project(Cargo_toml=manifest(), src__lib_rs='#![doc = include_str!("../extra.txt")]\npub const Z: Option<&str> = option_env!("Z_DOC");\n', extra_txt="words\n")
    step("include_str: first", skip=False)
    step("include_str: again", skip=True)
    step("variable set", env={"Z_DOC": "1"}, skip=False)
    step("variable set, again", env={"Z_DOC": "1"}, skip=True)
    step("variable unset", skip=False)
    put("extra.txt", "```\nassert!(true);\n```\n")
    step("include_str: doctest appears", skip=False)


def macros_of_dependencies():
    lib = 'd::item!();\n'
    macro = "#[macro_export]\nmacro_rules! item { () => { %s } }\n"
    project(Cargo_toml=manifest(more='[dependencies]\nd = { path = "d" }\n[features]\nextra = []\n'), src__lib_rs=lib + '#[cfg(feature = "extra")]\nmod t { ' + "/// ```\n/// assert!(true);\n/// ```\npub fn t() {} }\n", d__Cargo_toml=manifest("d"), d__src__lib_rs=macro % "pub fn a() {}")
    step("macro of a dependency: first", skip=False)
    step("macro of a dependency: again", skip=True)
    put("d/src/lib.rs", macro % ("#[doc = \"```\\nassert!(true);\\n```\"] pub fn a() {}"))
    step("macro of a dependency: doctest appears", skip=False)
    put("d/src/lib.rs", macro % "pub fn a() {}")
    step("macro of a dependency: back")
    step("feature on", "test --features extra", skip=False)
    step("feature off", skip=None)
    step("feature off, again", skip=True)
    step("release", "test --release", skip=False)
    step("release, again", "test --release", skip=True)
    step("rustdoc flags", env={"RUSTDOCFLAGS": "--cfg x"}, skip=False)
    step("rustdoc flags, again", env={"RUSTDOCFLAGS": "--cfg x"}, skip=False)


def generated_files():
    project(Cargo_toml=manifest(more='[build-dependencies]\n'), build_rs='fn main() { println!("cargo::rerun-if-changed=in.txt"); let s = std::fs::read_to_string("in.txt").unwrap(); std::fs::write(std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("g.rs"), s).unwrap(); }\n', in_txt="pub fn g() {}\n", src__lib_rs='#[cfg(doctest)]\nmod g { include!(concat!(env!("OUT_DIR"), "/g.rs")); }\n')
    step("generated file: first", skip=False)
    step("generated file: again", skip=False)
    put("in.txt", TEST)
    step("generated file: doctest appears", skip=False)


def macro_that_reads_a_file():
    project(Cargo_toml=manifest(more='[dependencies]\nm = { path = "m" }\n'), src__lib_rs="m::read!();\n", outside_txt="pub fn a() {}", m__Cargo_toml=manifest("m", more="[lib]\nproc-macro = true\n"), m__src__lib_rs='#[proc_macro]\npub fn read(_: proc_macro::TokenStream) -> proc_macro::TokenStream { std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../outside.txt")).unwrap().parse().unwrap() }\n')
    step("macro that reads a file: first", "test -p z", skip=False)
    step("macro that reads a file: again", "test -p z", skip=False)
    put("outside.txt", "#[doc = \"```\\nassert!(true);\\n```\"] pub fn a() {}")
    step("macro that reads a file: doctest appears", "test -p z --doc", skip=False)


def warnings_and_errors():
    project(Cargo_toml=manifest(), src__lib_rs="/// ```rust,should-panic,text\n/// words\n/// ```\npub fn f() {}\n")
    step("a warning about a block: first", skip=False)
    step("a warning about a block: again", skip=None)
    put("src/lib.rs", "#[cfg(doctest)]\ncompile_error!(\"no\");\n")
    step("an error only doctests see")
    step("an error only doctests see, again", skip=False)


FENCE = "/// ```%s\n/// %s\n/// ```\npub fn f() {}\n"


def kinds_of_blocks():
    for number, (word, code) in enumerate([("ignore", "x"), ("no_run", "loop {}"), ("compile_fail", "x"), ("should_panic", "panic!()"), ("text", "x"), ("unknownword", "x"), ("rust,unknownword", "let a = 1;"), ("toml", "a = 1"), ("console", "$ ls"), ("compile_fail,E0425", "x"), ("edition2021", "let a = 1;"), ("ignore-x86_64", "x"), ("standalone_crate", "let a = 1;")]):
        project(Cargo_toml=manifest(edition=2021 + 3 * (number % 2)), src__lib_rs=PLAIN)
        step(f"block {word}: none yet", skip=False)
        put("src/lib.rs", FENCE % (word, code))
        step(f"block {word}")
        step(f"block {word}, again", skip=True if word in ("text", "unknownword", "toml", "console") else False if "rust," not in word else None)
    for name, text in {"indented": "/// Words\n///\n///     assert!(true);\npub fn f() {}\n", "tildes": "/// ~~~\n/// assert!(true);\n/// ~~~\npub fn f() {}\n", "no end": "/// ```\n/// assert!(true);\npub fn f() {}\n", "empty": "/// ```\n/// ```\npub fn f() {}\n", "block comment": "/** ```\nassert!(true);\n``` */\npub fn f() {}\n", "attribute": "#[doc = \"```\\nassert!(true);\\n```\"]\npub fn f() {}\n"}.items():
        project(Cargo_toml=manifest(), src__lib_rs=PLAIN)
        step(f"{name}: none yet", skip=False)
        put("src/lib.rs", text)
        step(name)
        step(f"{name}, again", skip=None)


def places():
    code = "/// ```\n/// assert!(true);\n/// ```\n"
    for name, files in {
        "private item": {"src__lib_rs": code + "fn p() {}\n"},
        "private module": {"src__lib_rs": "mod m { " + code + " fn p() {} }\n"},
        "re-export": {"src__lib_rs": "mod m { pub fn p() {} }\n" + code + "pub use m::p;\n"},
        "inlined re-export": {"src__lib_rs": "mod m { " + code + " pub fn p() {} }\n#[doc(inline)]\npub use m::p;\n"},
        "field and variant": {"src__lib_rs": "pub struct S {\n" + code + "pub a: u32 }\npub enum E {\n" + code + "A }\n"},
        "impl and method": {"src__lib_rs": "pub struct S;\n" + code + "impl S {\n" + code + "pub fn m(&self) {} }\n"},
        "crate": {"src__lib_rs": "//! ```\n//! assert!(true);\n//! ```\n"},
        "path module": {"src__lib_rs": '#[path = "elsewhere/odd.rs"]\nmod m;\n', "src__elsewhere__odd_rs": code + "fn p() {}\n"},
        "macro definition": {"src__lib_rs": code + "#[macro_export]\nmacro_rules! m { () => {} }\n"},
        "own macro": {"src__lib_rs": 'macro_rules! m { ($d:expr) => { #[doc = $d] pub fn f() {} } }\nm!("```\\nassert!(true);\\n```");\n'},
        "statement": {"src__lib_rs": "pub fn o() {\n" + code + "fn i() {}\ni() }\n"},
        "cfg(test)": {"src__lib_rs": "#[cfg(test)]\n" + code + "fn p() {}\n"},
        "cfg(doc) item": {"src__lib_rs": "#[cfg(doc)]\n" + code + "pub fn p() {}\n"},
        "cfg(doctest) item": {"src__lib_rs": "#[cfg(doctest)]\n" + code + "pub struct P;\n"},
        "cfg_attr(doctest)": {"src__lib_rs": '#![cfg_attr(doctest, doc = include_str!("../README.md"))]\n', "README.md": "```\nassert!(true);\n```\n"},
    }.items():
        quiet = {k: v.replace("```", "words") for k, v in files.items()}
        project(Cargo_toml=manifest(), **quiet)
        step(f"{name}: none yet", skip=False)
        step(f"{name}: none yet, again", skip="cfg" not in name or name == "cfg(test)")
        for file, text in files.items():
            put(file.replace("__", "/").replace("_rs", ".rs"), text)
        step(f"{name}: appears")
        step(f"{name}: stays")
        project(Cargo_toml=manifest(), **files)


def settings():
    files = {"Cargo_toml": manifest(), "src__lib_rs": PLAIN}
    project(**files)
    step("lib: first", skip=False)
    step("lib: again", skip=True)
    put("Cargo.toml", manifest(more="[lib]\ndoctest = false\n"))
    step("doctest = false")
    put("Cargo.toml", manifest())
    step("doctest = true again")
    put("Cargo.toml", manifest(edition=2018))
    step("other edition", skip=False)
    step("other edition, again", skip=True)
    for args in ("test --doc", "test -- --list", "test -- --ignored", "test -- --include-ignored", "test plain", "test --no-fail-fast", "test --doc --no-fail-fast", "test -- --format=terse", "test --doc -- --exact a", "test --target x86_64-unknown-linux-gnu", "test --target x86_64-unknown-linux-gnu --doc"):
        step(args, args, skip=None if "--" not in args.replace("--no-fail-fast", "").replace("--doc", "") else False)
        step(args + ", again", args, skip=None)
    for name, config in {"rustdocflags in config": '[build]\nrustdocflags = ["--cfg", "x"]\n', "rustflags in config": '[build]\nrustflags = ["--cfg", "x"]\n', "runner in config": '[target.x86_64-unknown-linux-gnu]\nrunner = "env"\n'}.items():
        put(".cargo/config.toml", config)
        step(name)
        step(name + ", again", skip=False if "rustdocflags" in name else None)
    put(".cargo/config.toml", "")
    script = "#!/bin/sh\necho wrapped >&2\nexec rustdoc \"$@\"\n"
    for s in sides:
        s.put("wrap.sh", script)
        os.chmod(f"{s.p}/wrap.sh", 0o755)
    step("RUSTDOC wrapper", env={"RUSTDOC": "./wrap.sh"}, skip=False)
    step("RUSTDOC wrapper, again", env={"RUSTDOC": "./wrap.sh"}, skip=False)
    step("persist doctests", env={"RUSTC_BOOTSTRAP": "1", "RUSTDOCFLAGS": "-Zunstable-options --persist-doctests out"}, skip=False)
    step("RUSTC_BOOTSTRAP", env={"RUSTC_BOOTSTRAP": "1"})
    step("RUST_BACKTRACE", env={"RUST_BACKTRACE": "1"})
    step("plain", skip=None)
    step("plain, again", skip=True)


def one_crate_of_many():
    """One crate of many gets a doctest: exactly that one goes to rustdoc, and all counts stay stock's."""
    names = [f"w{i}" for i in range(6)]
    unit = "#[test]\nfn t() {}\n"
    files = {"Cargo_toml": '[workspace]\nresolver = "3"\nmembers = ["w*"]\n'}
    for i, name in enumerate(names):
        files |= {f"{name}__Cargo_toml": manifest(name, more=f'[dependencies]\nw{i - 1} = {{ path = "../w{i - 1}" }}\n' if i else ""), f"{name}__src__lib_rs": PLAIN + unit}
    project(**files)
    step("workspace: first", runs=6)
    step("workspace: again", runs=0)
    for kind, text in {"doctest": TEST, "no_run": TEST.replace("```\n", "```no_run\n", 1), "ignore": TEST.replace("```\n", "```ignore\n", 1), "failing": TEST.replace("2)", "3)"),
                       "cfg(doctest) README": '#[cfg(doctest)]\n#[doc = include_str!("../README.md")]\npub struct Readme;\n'}.items():
        for s in sides:
            s.put("w2/README.md", "words\n```\nassert!(true);\n```\n")
        put("w2/src/lib.rs", PLAIN + text + unit)
        step(f"workspace, {kind}: appears in one crate", "test --no-fail-fast", skip=False)
        step(f"workspace, {kind}: again", "test --no-fail-fast", runs=1)
        put("w2/src/lib.rs", PLAIN + unit)
        step(f"workspace, {kind}: gone")
        step(f"workspace, {kind}: gone, again", runs=0)


def cfg_flag():
    project(Cargo_toml=manifest(more='[lints.rust]\nunexpected_cfgs = "allow"\n'), src__lib_rs="#[cfg(x)]\nmod t {\n" + TEST + "}\n")
    step("cfg off", skip=False)
    step("cfg off, again", skip=True)
    step("cfg on by RUSTDOCFLAGS", env={"RUSTDOCFLAGS": "--cfg x"}, skip=False)
    put(".cargo/config.toml", '[build]\nrustdocflags = ["--cfg", "x"]\n')
    step("cfg on by config", skip=False)
    put(".cargo/config.toml", "")
    step("cfg off, third")
    project(Cargo_toml=manifest(more='[lints.rust]\nunexpected_cfgs = "allow"\n'), build_rs='fn main() { println!("cargo::rerun-if-env-changed=ON"); if std::env::var_os("ON").is_some() { println!("cargo::rustc-cfg=x"); } }\n', src__lib_rs="#[cfg(x)]\nmod t {\n" + TEST + "}\n")
    step("build script cfg off", skip=False)
    step("build script cfg off, again", skip=True)
    step("build script cfg on", env={"ON": "1"}, skip=False)
    step("build script cfg off, third")


def rustdoc_messages():
    for name, text in {
        "broken doc attribute": "#![doc(nonsense)]\n" + PLAIN,
        "broken test attribute": "#![doc(test(nonsense))]\n" + PLAIN,
        "attribute for tests": "#![doc(test(no_crate_inject, attr(deny(warnings))))]\n" + PLAIN,
        "broken link": "/// [`Nothing`]\npub fn f() {}\n",
        "bare link": "/// http://example.com\npub fn f() {}\n",
        "warn(rustdoc::all)": "#![warn(rustdoc::all)]\n" + PLAIN,
        "deny(codeblock)": "#![deny(rustdoc::invalid_codeblock_attributes)]\n/// ```should-panic\n/// x\n/// ```\npub fn f() {}\n",
        "warned block without a test": "/// ```text,should-panic\n/// x\n/// ```\npub fn f() {}\n",
        "warned unknown block": "/// ```compile-fail\n/// x\n/// ```\npub fn f() {}\n",
        "rustdoc::missing_crate_level_docs": "#![warn(rustdoc::missing_crate_level_docs)]\npub fn f() {}\n",
        "unknown rustdoc lint": "#![warn(rustdoc::nothing)]\n" + PLAIN,
        "rust warnings": "fn unused() { let a = 1; }\n",
        "syntax error under cfg(doctest)": "#[cfg(doctest)]\nmod broken;\n",
        "type error under cfg(doc)": "#[cfg(doc)]\npub fn f() -> Missing {}\n",
        "rust 2015 block": "/// ```rust,ignoree\n/// let a = 1;\n/// ```\npub fn f() {}\n",
    }.items():
        project(Cargo_toml=manifest(), src__lib_rs=text, src__broken_rs="fn (\n")
        step(f"{name}: first", skip=None)
        step(f"{name}: again")
        step(f"{name}: once more")
        step(f"{name}: on a terminal", term="xterm")
    project(Cargo_toml=manifest(more='[lints.rustdoc]\ninvalid_codeblock_attributes = "deny"\nbroken_intra_doc_links = "deny"\n'), src__lib_rs="/// ```text,should-panic\n/// x\n/// ```\npub fn f() {}\n")
    step("lints in the manifest: first")
    step("lints in the manifest: again")


def workspace():
    members = {f"m{i}/Cargo.toml": manifest(f"m{i}") for i in range(4)}
    project(Cargo_toml='[workspace]\nmembers = ["m*"]\nresolver = "3"\n', **{k.replace(".toml", "_toml").replace("/", "__"): v for k, v in members.items()}, m0__src__lib_rs=PLAIN, m1__src__lib_rs=TEST, m2__src__lib_rs=PLAIN, m3__src__lib_rs=TEST.replace("2)", "3)"))
    step("workspace: first")
    step("workspace: again")
    step("workspace: on a terminal", term="xterm")
    step("workspace: no fail fast", "test --no-fail-fast")
    step("workspace: no fail fast on a terminal", "test --no-fail-fast", term="xterm")
    put("m3/src/lib.rs", PLAIN)
    put("m0/src/lib.rs", TEST.replace("2)", "3)"))
    step("workspace: the first fails")
    step("workspace: the first fails, again")
    put("m0/src/lib.rs", PLAIN)
    step("workspace: all pass")
    step("workspace: all pass, on a terminal", term="xterm")


def procedural_macros():
    macro = 'use proc_macro::TokenStream;\n#[proc_macro_attribute]\npub fn docs(_: TokenStream, item: TokenStream) -> TokenStream { let mut t: TokenStream = "#[doc = \\"%s\\"]".parse().unwrap(); t.extend(item); t }\n'
    project(Cargo_toml=manifest(more='[dependencies]\nm = { path = "m" }\n'), src__lib_rs="#[m::docs]\npub fn f() {}\n", m__Cargo_toml=manifest("m", more="[lib]\nproc-macro = true\n"), m__src__lib_rs=macro % "words")
    step("macro writes docs: first")
    step("macro writes docs: again")
    put("m/src/lib.rs", macro % "```\\\\nassert!(true);\\\\n```")
    step("macro writes docs: doctest appears", skip=False)
    step("macro writes docs: doctest stays", skip=False)


def other_compiler():
    project(Cargo_toml=manifest(), src__lib_rs=PLAIN)
    step("our record: first", skip=False)
    step("our record: again", skip=True)
    ours = subprocess.run(["rustup", "which", "--toolchain", new, "cargo"], capture_output=True, text=True).stdout.strip()
    bins = os.path.dirname(subprocess.run(["rustup", "which", "--toolchain", stock, "rustc"], capture_output=True, text=True).stdout.strip())
    env = {"RUSTC": f"{bins}/rustc", "RUSTDOC": f"{bins}/rustdoc"}
    step("stock's compiler and rustdoc", env=env, skip=False)
    step("stock's compiler and rustdoc, again", env=env, skip=False)
    step("only stock's rustdoc", env={"RUSTDOC": f"{bins}/rustdoc"}, skip=False) if ours else None
    step("ours again")


CASES = [editions_and_options, hidden_modules, text_and_variables, macros_of_dependencies, generated_files, macro_that_reads_a_file, warnings_and_errors, kinds_of_blocks, places, settings, cfg_flag, rustdoc_messages, workspace, one_crate_of_many, procedural_macros, other_compiler]


def one(index):
    global root, sides
    root = tempfile.mkdtemp(prefix="no-doctests-")
    sides = [Side(stock), Side(new)]
    out = io.StringIO()
    try:
        with contextlib.redirect_stdout(out):
            CASES[index]()
    except Exception as error:
        bad.append(f"{CASES[index].__name__}: {error!r}")
    finally:
        shutil.rmtree(root, ignore_errors=True)
    return out.getvalue(), bad, steps[0]


if __name__ == "__main__":
    failed, total = [], 0
    with cf.ProcessPoolExecutor(os.cpu_count(), max_tasks_per_child=1) as pool:
        for text, names, count in pool.map(one, range(len(CASES))):
            print(text, end="", flush=True)
            failed += names
            total += count
    print(f"{total} steps, {len(failed)} failed" + "".join(f"\n  {name}" for name in failed))
    sys.exit(bool(failed))
