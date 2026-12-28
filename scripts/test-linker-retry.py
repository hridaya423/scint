#!/usr/bin/env python3
"""A link that fails with the bundled Wild must end exactly as with stock's linker: exit code, messages, file.
usage: test-linker-retry.py TOOLCHAIN [STOCK]   Linux x86-64, needs strace and cc; the full disk case needs `unshare -rm`."""
import concurrent.futures as cf, difflib, os, re, shutil, subprocess, sys, tempfile

new, stock = sys.argv[1], (sys.argv[2:] or ["1.100.0"])[0]
HI = 'fn main() { println!("hi"); }\n'
UNDEFINED = 'extern "C" { fn missing_one(); fn missing_two(); }\nfn main() { unsafe { missing_one(); missing_two() } }\n'
TWICE = '#[no_mangle] pub extern "C" fn twice() {}\nfn main() { twice() }\n'
C = "int twice(void) { return 1; }\n"
# name: (source, linker arguments, crate type, files). DIR in an argument is the project.
CASES = {
    "fine": (HI, [], "bin", {}),
    # A version script that links goes to stock's linker at once: Cargo sends Wild plain arguments only.
    "undefined symbols": (UNDEFINED, [], "bin", {}),
    "duplicate symbol": (TWICE, ["DIR/c.o"], "bin", {"c.c": C}),
    "section start": (HI, ["-Wl,--section-start=.other=0x900000"], "bin", {}),
    "defined on the command line": ('extern "C" { static given: u8; }\nfn main() { println!("{}", unsafe { &raw const given } as usize & 0xfff); }\n', ["-Wl,--defsym=given=0x123"], "bin", {}),
    "map file": (HI, ["-Wl,-Map=DIR/map"], "bin", {}),
    "linker script": ('extern "C" { static given: u8; }\nfn main() { println!("{}", unsafe { &raw const given } as usize & 0xfff); }\n', ["DIR/x.ld"], "bin", {"x.ld": "given = 0x123;\n"}),
    "broken linker script": (HI, ["DIR/x.ld"], "bin", {"x.ld": "SECTIONS { nonsense\n"}),
    "broken version script": ('#[no_mangle] pub extern "C" fn seen() {}\n', ["-Wl,--version-script=DIR/v"], "cdylib", {"v": "V1 { global seen\n"}),
    "unknown linker option": (HI, ["-Wl,--no-such-option-here"], "bin", {}),
    "unknown driver option": (HI, ["-fno-such-driver-option"], "bin", {}),
    "missing library": (HI, ["-lnowhere_at_all"], "bin", {}),
    "missing object": (HI, ["DIR/none.o"], "bin", {}),
    "broken object": (HI, ["DIR/bad.o"], "bin", {"bad.o": "not an object"}),
    "output in a missing folder": (HI, ["-o", "DIR/none/x"], "bin", {}),
    "full disk": (HI, [], "bin", {}),
    "static": (HI, ["-static-pie"], "bin", {}),
}


def clean(text, folder):
    text = text.replace(folder, "DIR")
    text = re.sub(r"\brustc[A-Za-z0-9]{6}\b", "rustcTMP", text)
    text = re.sub(r"/rustc/[0-9a-f]{40}/", "/rustc/COMMIT/", text)
    text = re.sub(r"\b[a-z0-9_]+-[0-9a-f]{16}\b", "CRATE-HASH", text)
    text = re.sub(r"\bx\.tmp[0-9a-f]+\b", "x.TMP", text)
    text = re.sub(r"\bx\.tmp[0-9a-f]{5,}\b", "x.TMP", text)
    text = re.sub(r"\bx\.[0-9a-z]{12,}[-.]", "x.HASH-", text)
    text = re.sub(r"/tmp/cc\w{6}", "/tmp/ccTMP", text)
    return re.sub(r"::h[0-9a-f]{16}\b", "", text).split("\n")


def one(name):
    source, args, kind, files = CASES[name]
    folder = tempfile.mkdtemp(prefix="linker-retry-")
    seen, starts, verbose = [], [], []
    try:
        for side, toolchain in enumerate((stock, new)):
            base = f"{folder}/{side}"
            os.makedirs(f"{base}/out")
            for path, text in {"x.rs": source, **files}.items():
                open(f"{base}/{path}", "w").write(text)
            if "c.c" in files:
                subprocess.run(["cc", "-c", "c.c", "-o", "c.o"], cwd=base, check=True)
            env = {k: v for k, v in os.environ.items() if not k.startswith(("CARGO_", "SCINT_", "RUST"))} | {"RUSTUP_HOME": os.environ.get("RUSTUP_HOME", os.path.expanduser("~/.rustup")), "RUSTUP_TOOLCHAIN": toolchain}
            sysroot = subprocess.run(["rustc", "--print", "sysroot"], env=env, capture_output=True, text=True).stdout.strip()
            ours = [] if side == 0 else ["-Clinker-features=-lld", "-Clink-self-contained=-linker", f"-Clink-arg=-B{sysroot}/lib/rustlib/x86_64-unknown-linux-gnu/bin/wild-ld", "-Clink-arg=-fuse-ld=bfd"]
            command = ["strace", "-f", "--seccomp-bpf", "-qq", "-s", "300", "-e", "trace=execve", "-o", f"{base}/trace", "rustc", "x.rs", "--crate-name", "x", "--edition=2024" if "extern" not in source else "--edition=2021", "--crate-type", kind, "--out-dir", f"{base}/out", *ours, *(f"-Clink-arg={a.replace('DIR', base)}" for a in args)]
            if name == "full disk":
                quoted = " ".join(f"'{c}'" for c in command)
                command = ["unshare", "-rm", "sh", "-c", f"mount -t tmpfs -o size=300k none '{base}/out' && {quoted}; e=$?; ls '{base}/out'; exit $e"]
            result = []
            for extra in ([], ["-v"], ["--error-format=json"]):
                full = command[:-1] + [command[-1].replace("rustc' 'x.rs'", "rustc' 'x.rs'" + "".join(f" '{e}'" for e in extra))] if name == "full disk" else command + extra
                r = subprocess.run(full, cwd=base, env=env, capture_output=True, text=True, errors="replace")
                result += [f"## {extra}: exit {r.returncode}", *clean(r.stdout, base), "--", *clean(r.stderr.replace(sysroot, "SYSROOT"), base)]
                linkers = [("wild" if "wild-ld" in m[1] else "lld") for l in open(f"{base}/trace", errors="replace") if (m := re.search(r'execve\("([^"]*/(?:ld\.bfd|ld\.lld|rust-lld))"', l)) and "ENOENT" not in l]
            left = sorted(f for f in os.listdir(f"{base}/out"))
            left = sorted(re.sub(r"^x\.tmp[0-9a-f]+$", "x.TMP", f) for f in left)
            left = sorted(re.sub(r"^x\.(x\.)?[0-9a-z]+(-cgu\.\d+)?\.rcgu", "x.HASH.rcgu", f) for f in left)
            result.append(f"files: {left}")
            program = f"{base}/out/" + ("x" if kind == "bin" else "libx.so")
            if kind == "bin" and os.path.exists(program):
                q = subprocess.run([program], capture_output=True, text=True)
                result.append(f"program: {q.returncode} {q.stdout!r}")
            if kind == "cdylib" and os.path.exists(program):
                result.append(re.sub(r"^\S+", "", "\n".join(l.split(" ", 1)[1] for l in subprocess.run(["nm", "-D", "--defined-only", program], capture_output=True, text=True).stdout.splitlines())))
            seen.append(result)
            starts.append(sorted(set(linkers)))
    finally:
        shutil.rmtree(folder, ignore_errors=True)
    failed = seen[0][0] != "## []: exit 0"
    problems = ([] if seen[0] == seen[1] else ["differs"]) + (["wild was not tried"] if name != "unknown driver option" and "wild" not in starts[1] else []) + (["linked twice"] if name == "fine" and "lld" in starts[1] else [])
    return name, "stock fails" if failed else "stock links", starts[1], problems, list(difflib.unified_diff(*seen, "stock", "new", lineterm="", n=0)) if seen[0] != seen[1] else []


bad = 0
with cf.ThreadPoolExecutor(os.cpu_count()) as pool:
    for name, how, starts, problems, diff in pool.map(one, CASES):
        bad += bool(problems)
        print("FAIL" if problems else "ok  ", name, f"({how}; ours started {', '.join(starts)})", *problems)
        for line in diff:
            print("    " + line[:int(os.environ.get("WIDTH", "400"))])
print(f"{len(CASES)} cases, {bad} failed")
sys.exit(bool(bad))
