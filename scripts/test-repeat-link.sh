#!/usr/bin/env bash
# Programs with several warnings are compiled twice side by side; the two must not disturb each
# other. Status, messages (in order, per unit) and program output must equal stock's every time.
# Usage: test-repeat-link.sh TOOLCHAIN [SMALL_ROUNDS] [WORKSPACE_ROUNDS] [OTHER_ROUNDS]
set -eu
exec python3 -I - "$1" "${2:-300}" "${3:-50}" "${4:-15}" <<'PY'
import collections, json, os, pathlib, re, shutil, signal, subprocess, sys, tempfile

candidate, small_rounds, ws_rounds, other_rounds = sys.argv[1], *map(int, sys.argv[2:5])
stock = "1.100.0"
env = {k: v for k, v in os.environ.items() if k == "CARGO_HOME" or not (k.startswith(("CARGO_", "RUSTC", "SCINT_")) or k == "RUSTFLAGS")}
env.update(CARGO_NET_OFFLINE="true", SCINT_TARGET_SEED="0", SCINT_SHARED_CACHE="0", SCINT_ACTION_CACHE="0", CARGO_TERM_COLOR="never")
top = pathlib.Path(tempfile.mkdtemp(prefix="scint-link."))
WARN = "fn unused_{n}() {{}}\nfn idle_{n}() {{ let spare = 1; }}\n"

def package(name, extra=""):
    return f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2024"\n{extra}'

def write(root, files):
    for path, text in files.items():
        (root / path).parent.mkdir(parents=True, exist_ok=True)
        (root / path).write_text(text)

def body(n, tail='println!("ok {}", 6 * 7);'):
    return WARN.format(n=n) + f"fn main() {{ let lonely = {len(n)}; {tail} }}\n"

# Enough code generation that the two runs overlap for long enough to collide.
MODULES = 48
def module(i):
    return "".join(f"pub fn f{j}(x: u64) -> String {{ let v: Vec<u64> = (0..x % 7).map(|y| y * {i} + {j}).collect(); format!(\"{{v:?}}-{{x}}\") }}\n" for j in range(12))
SMALL = {"Cargo.toml": package("small"), "src/main.rs": "".join(f"mod m{i};\n" for i in range(MODULES)) +
         body("a", "let mut n = 0; " + "".join(f"n += m{i}::f0({i}).len() + m{i}::f11(3).len(); " for i in range(MODULES)) + 'println!("ok {n}");'),
         **{f"src/m{i}.rs": module(i) for i in range(MODULES)}}
MANY = {
    "Cargo.toml": package("many") + "[workspace]\nmembers = ['dyn', 'mac']\n",
    "src/lib.rs": "pub fn answer() -> u32 { let extra = 1; 42 }\nfn hidden() {}\n#[cfg(test)] mod t { #[test] fn t() { let idle = 1; assert_eq!(super::answer(), 42) } }\n",
    "src/main.rs": body("main", 'println!("{}", many::answer());'),
    "src/bin/one.rs": body("one"),
    "src/bin/two.rs": body("two", 'println!("two {}", many::answer());'),
    "src/bin/three.rs": body("three"),
    "examples/ex.rs": body("ex"),
    "examples/ey.rs": body("ey"),
    "tests/it.rs": WARN.format(n="it") + "#[test] fn it() { let q = 2; assert_eq!(many::answer(), 42) }\n",
    "tests/other.rs": WARN.format(n="other") + "#[test] fn other() {}\n",
    "dyn/Cargo.toml": package("dyn", "[lib]\ncrate-type = ['cdylib', 'rlib']\n"),
    "dyn/src/lib.rs": WARN.format(n="dyn") + "#[unsafe(no_mangle)] pub extern \"C\" fn plus(a: u32) -> u32 { let z = 0; a + 1 }\n",
    "mac/Cargo.toml": package("mac", "[lib]\nproc-macro = true\n"),
    "mac/src/lib.rs": WARN.format(n="mac") + "extern crate proc_macro;\n#[proc_macro] pub fn nothing(_: proc_macro::TokenStream) -> proc_macro::TokenStream { let w = 1; Default::default() }\n",
}
# Errors that only code generation or the linker can report, beside warnings.
POSTMONO_BIN = {"Cargo.toml": package("mono"), "src/main.rs": WARN.format(n="m") +
    "struct No<T>(T); impl<T> No<T> { const NO: () = assert!(size_of::<T>() == 0, \"never\"); }\nfn use_it<T>() { No::<T>::NO }\nfn main() { use_it::<u32>() }\n"}
POSTMONO_LIB = {"Cargo.toml": package("monolib"), "src/lib.rs": WARN.format(n="l") +
    "struct No<T>(T); impl<T> No<T> { const NO: () = assert!(size_of::<T>() == 0, \"never\"); }\nfn use_it<T>() { No::<T>::NO }\npub fn f() { use_it::<u32>() }\n"}
NO_SYMBOL = {"Cargo.toml": package("nosym"), "src/main.rs": WARN.format(n="s") +
    "unsafe extern \"C\" { fn scint_no_such_symbol(); }\nfn main() { unsafe { scint_no_such_symbol() } }\n"}

# A release program behind three registry crates, the last slow to compile: the case that first
# showed the two compiles linking against each other's objects.
def vendored(name, deps, source):
    return {f"v/{name}/Cargo.toml": package(name, f"[dependencies]\n{deps}\n").replace("0.1.0", "1.0.0"),
            f"v/{name}/.cargo-checksum.json": json.dumps({"files": {}, "package": "0" * 64}),
            f"v/{name}/src/lib.rs": source}
FILL = "".join(f"pub fn f{i}(v:&mut Vec<u64>,s:&str)->Option<u64>{{let m:std::collections::HashMap<u64,String>=v.iter().map(|x|(*x+{i},s.to_string())).collect();m.keys().max().copied()}}\n" for i in range(60))
CHAIN = {"Cargo.toml": package("a", '[dependencies]\nd="1"\n'),
         "src/main.rs": 'fn main(){println!("{}",d::d())}\nfn local(){ let unused=1; }\n',
         ".cargo/config.toml": '[source.crates-io]\nreplace-with="v"\n[source.v]\ndirectory="v"\n',
         **vendored("b", "", "pub fn b<T>(_:T)->u32{1}\n" + FILL + "fn unused(){ let q=1; }\n"),
         **vendored("c", 'b="1"', "pub fn c()->u32{b::b(1u8)}\nfn cw(){ let q=1; }\n"),
         **vendored("d", 'c="1"', "pub fn d()->u32{c::c()}\n")}

def messages(out):
    units = collections.defaultdict(list)
    for line in out.splitlines():
        m = json.loads(line)
        if m["reason"] != "compiler-message":
            continue
        d = m["message"]
        key = (m["target"]["name"], tuple(m["target"]["kind"]))
        if d["message"].startswith("linking with"):
            units[key].append((d["level"], d["message"].split("`")[0]))
        else:
            units[key].append((d["level"], d["message"], d["rendered"]))
    return dict(units)

def run(tool, root, args, extra, human):
    shutil.rmtree(root / "target", ignore_errors=True)
    command = ["timeout", "-k", "5", "300", "cargo", "+" + tool, *args]
    if not human:
        command.append("--message-format=json")
    p = subprocess.run(command, cwd=root, env=env | extra | {"XDG_CACHE_HOME": str(root / "cache")},
                       capture_output=True, text=True, errors="replace")
    if human:
        said = [l for l in p.stderr.splitlines() if not l.lstrip().startswith(("Blocking ", "Compiling ", "Finished ", "Locking "))]
    else:
        said = messages(p.stdout)
        # A library and its test build share a target name, so their messages can interleave.
        if "test" in args or "--all-targets" in args:
            said = {key: sorted(value) for key, value in said.items()}
    programs = {}
    if p.returncode == 0 and "test" not in args:
        for path in sorted((root / "target").glob("*/*")) + sorted((root / "target").glob("*/examples/*")):
            if path.is_file() and os.access(path, os.X_OK) and not path.suffix and path.parent.name != "build":
                q = subprocess.run([str(path)], capture_output=True, text=True, timeout=30)
                programs[path.name] = (q.returncode, q.stdout)
    return p.returncode, said, programs

def case(name, files, args, rounds, extra={}, human=False):
    root = top / re.sub(r"\W+", "-", name)
    write(root, files)
    want = run(stock, root, args, extra, human)
    assert want[1], f"{name}: stock reported nothing"
    bad, first = 0, None
    for _ in range(rounds):
        got = run(candidate, root, args, extra, human)
        if got != want:
            bad += 1
            first = first or got
    print(f"{name:34} {bad}/{rounds} differ from stock (exit {want[0]}, {len(want[2])} programs)", flush=True)
    if first:
        for label, a, b in zip(("status", "messages", "programs"), want, first):
            if a != b:
                print(f"    {label}\n      stock {str(a)[:600]}\n      got   {str(b)[:900]}")
    return bad, rounds

busy = [subprocess.Popen(["sh", "-c", "while :; do :; done"], start_new_session=True)
        for _ in range(int(os.environ.get("BUSY", (os.cpu_count() or 2) // 2)))]
try:
    release = ["build", "--release"]
    fat = {"CARGO_PROFILE_RELEASE_LTO": "fat", "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "1"}
    results = [case("small bin", SMALL, ["build"], small_rounds, human=True),
               case("workspace, all targets", MANY, ["build", "--workspace", "--all-targets"], ws_rounds),
               case("workspace, one unit per target", MANY, ["build", "--workspace", "--lib", "--bins", "--examples"], ws_rounds),
               case("small bin release", SMALL, release, other_rounds, human=True),
               case("release behind registry crates", CHAIN, release, small_rounds),
               case("workspace release", MANY, ["build", "--workspace", "--all-targets", "--release"], other_rounds),
               case("fat LTO", MANY, ["build", "--workspace", "--release"], other_rounds, fat),
               case("fat LTO small bin", SMALL, release, other_rounds, fat, human=True)]
    for split in ("off", "packed", "unpacked"):
        results.append(case(f"split-debuginfo {split}", SMALL, ["build"], other_rounds,
                            {"CARGO_PROFILE_DEV_SPLIT_DEBUGINFO": split}, human=True))
    results += [case("save-temps", SMALL, ["build"], other_rounds, {"RUSTFLAGS": "-C save-temps"}, human=True),
                case("extra emit", SMALL, ["build"], other_rounds, {"RUSTFLAGS": "--emit=asm"}, human=True),
                case("linker messages on", SMALL, ["build"], other_rounds, {"RUSTFLAGS": "-W linker-messages -C link-arg=-Wl,--warn-common"}),
                case("test build", MANY, ["test", "--workspace", "--no-run"], other_rounds),
                case("check", MANY, ["check", "--workspace", "--all-targets"], other_rounds),
                case("post-mono error, bin", POSTMONO_BIN, ["build"], other_rounds, human=True),
                case("post-mono error, lib", POSTMONO_LIB, ["build"], other_rounds, human=True),
                case("undefined symbol", NO_SYMBOL, ["build"], other_rounds)]
    # An output named in one word with its flag must not let the second compile write beside it.
    for spelled in (["-oy"], ["-o", "x.rs"], ["-ox.rs"]):
        left = []
        for tool in (stock, candidate):
            root = top / f"named-{tool}-{''.join(spelled).strip('-')}"
            write(root, {"Cargo.toml": package("fx"), "src/main.rs": WARN.format(n="f") + "fn main() {}\n"})
            p = subprocess.run(["cargo", "+" + tool, "rustc", "-q", "--", *spelled], cwd=root, env=env, capture_output=True, text=True)
            left.append((p.returncode, sorted(x.name for x in root.iterdir() if x.name not in ("Cargo.toml", "Cargo.lock", "src", "target"))))
        print(f"{'output as ' + ' '.join(spelled):34} {'same files as stock' if left[0] == left[1] else f'DIFFERS stock {left[0]} got {left[1]}'}")
        results.append((int(left[0] != left[1]), 1))
finally:
    for p in busy:
        os.killpg(p.pid, signal.SIGKILL)
        p.wait()
left = list(top.rglob("scint-repeat*"))
print(f"scratch directories left behind: {len(left)}")
bad, total = map(sum, zip(*results))
print(f"{total} builds, {bad} differ")
shutil.rmtree(top, ignore_errors=True)
sys.exit(1 if bad or left else 0)
PY
