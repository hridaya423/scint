#!/usr/bin/env python3
"""No rustc flag for a crate beyond stock's, except the ones listed here with their reason.

usage: test-added-flags.py TOOLCHAIN [STOCK]

Builds one small project (registry crates with and without a build script, a macro, a git
crate, a path crate) with both toolchains in every profile and compares the rustc command
lines crate by crate. Fails on any added flag not listed for that kind of crate, so that a
change of layout or policy cannot switch one on unseen. Needs serde, serde_derive and
memchr in the Cargo home. ROOT sets the work folder.
"""
import collections, os, re, shlex, shutil, subprocess, sys, tempfile

ours = sys.argv[1]
stock = sys.argv[2] if len(sys.argv) > 2 else "1.100.0"
root = os.environ.get("ROOT") or tempfile.mkdtemp(prefix="added-flags-")
MODES = (["build"], ["build", "--release"], ["check"], ["test", "--no-run"])

LINKER = {"-Clinker-features=-lld", "-Clink-self-contained=-linker", "-Clink-arg=-B<dir>", "-Clink-arg=-fuse-ld=bfd"}
COMMON = LINKER | {
    "--scint=ohm-shared-stages",        # a build reads what a check left, debug profiles only
    "--scint=ohm-early-metadata",
    "--scint=ohm-check-relink-inputs",
    "--scint=threads=<n>",
    "--scint=thinlto-cache=<dir>",
    # Costs nothing measurable: 0.0 of 169 G instructions in the libraries of ripgrep, 27 December 2026.
    "--scint=checksum-hash-algorithm=blake3",
    "--scint=macro-receipt",            # libraries that pass a macro on
}
ALLOWED = {
    "registry": COMMON,
    "git": COMMON,
    "path": COMMON | {
        "--scint=public-api-hash",      # skips dependents after an edit
        "--scint=ohm-terminal-check-hash", "--scint=ohm-transitive-check-hash",
        "--scint=emit-rlink", "--scint=temps-dir=<dir>",
        "--scint=ohm-caller-local-cgus", "--scint=ohm-stable-cgu-merging", "--scint=ohm-incremental-mono-partitions",
    },
}


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(text)


def run(*cmd, cwd, env=None):
    done = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True)
    if done.returncode:
        sys.exit(f"{' '.join(cmd)}\n{done.stderr[-3000:]}")
    return done.stderr


def project(base):
    git, app = base + "/git", base + "/app"
    write(git + "/Cargo.toml", '[package]\nname="gitdep"\nversion="0.1.0"\nedition="2021"\n')
    write(git + "/src/lib.rs", "pub fn g() -> u32 { 3 }\n")
    who = ["-c", "user.name=t", "-c", "user.email=t@localhost"]
    run("git", "init", "-q", cwd=git)
    run("git", "add", ".", cwd=git)
    run("git", *who, "commit", "-qm", "x", cwd=git)
    write(app + "/Cargo.toml", '[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n[dependencies]\n'
          'serde={version="1",features=["derive"]}\nmemchr="2"\npathdep={path="pathdep"}\n'
          f'gitdep={{git="file://{git}"}}\n[workspace]\n')
    write(app + "/pathdep/Cargo.toml", '[package]\nname="pathdep"\nversion="0.1.0"\nedition="2021"\n')
    write(app + "/pathdep/src/lib.rs", "pub fn p() -> u32 { 4 }\n")
    write(app + "/src/lib.rs", "#[derive(serde::Serialize)] pub struct S(pub u32);\npub fn a() -> u32 { gitdep::g() + pathdep::p() }\n")
    write(app + "/src/main.rs", 'fn main() { println!("{} {:?}", app::a(), memchr::memchr(b\'a\', b"ba")); }\n')
    return app


def flags(command):
    words, out = shlex.split(command), []
    start = next(i for i, w in enumerate(words) if w == "--crate-name")
    words = words[start:]
    i = 0
    while i < len(words):
        w = words[i]
        if w in ("-C", "-Z", "--scint", "-L", "--cfg", "--check-cfg", "--extern", "--out-dir", "--crate-type", "--crate-name", "--cap-lints", "--target"):
            i += 1
            w = f"{w}{'=' if w.startswith('--') else ''}{words[i]}"
        out.append(w)
        i += 1
    kept = []
    for w in out:
        if re.match(r"-Cmetadata=|-Cextra-filename=|-L|--extern|--out-dir|-Cincremental=|/|src/|pathdep/", w):
            continue
        w = re.sub(r"(threads=)\d+", r"\1<n>", w)
        w = re.sub(r"(thinlto-cache=|temps-dir=|-Clink-arg=-B)\S+", r"\1<dir>", w)
        w = re.sub(r"-Clinker=\S+/ohm-declared-cc$", "-Clinker=ohm-declared-cc", w)
        kept.append(w)
    # rustc takes the last value.
    if "--scint=public-api-hash=no" in kept:
        kept = [w for w in kept if not w.startswith("--scint=public-api-hash")]
    return collections.Counter(kept)


def commands(toolchain, app, mode, target):
    env = {k: v for k, v in os.environ.items() if not k.startswith("SCINT_")}
    env["CARGO_TARGET_DIR"] = target
    text = run("cargo", "+" + toolchain, *mode, "-v", cwd=app, env=env)
    found = collections.defaultdict(list)
    for line in re.findall(r"^\s+Running `(.*--crate-name.*)`$", text, re.M):
        words = shlex.split(line)
        name = words[words.index("--crate-name") + 1]
        source = next(w for w in words if w.endswith(".rs"))
        kind = "registry" if "/registry/src/" in source else "git" if "/git/checkouts/" in source else "path"
        what = "test" if "--test" in words else words[words.index("--crate-type") + 1] if "--crate-type" in words else "bin"
        have = flags(line)
        features = " ".join(sorted(f[14:-1] for f in have if f.startswith("--cfg=feature=")))
        name = source.split("/registry/src/")[1].split("/")[1] + ":" + name if kind == "registry" else name
        found[kind, name, what, features].append(have)
    return found


# A home of its own: an answer from the shared store would show no command line.
real = os.environ.get("CARGO_HOME") or os.path.expanduser("~/.cargo")
home = root + "/home"
shutil.rmtree(home, ignore_errors=True)
os.makedirs(home)
os.symlink(real + "/registry", home + "/registry")
os.environ["CARGO_HOME"] = home
os.environ["CARGO_NET_OFFLINE"] = "false"
shutil.rmtree(root + "/p", ignore_errors=True)
app = project(root + "/p")
bad = seen = 0
for mode in MODES:
    both = []
    for t in (stock, ours):
        shutil.rmtree(home + "/scint-shared-cache", ignore_errors=True)
        target = f"{root}/target-{t.replace('/', '_')}"
        shutil.rmtree(target, ignore_errors=True)
        both.append(commands(t, app, mode, target))
    s, o = both
    if {k: len(v) for k, v in s.items()} != {k: len(v) for k, v in o.items()}:
        print("DIFFERENT set of crates", mode, sorted(set(s) ^ set(o)))
        bad += 1
    added = collections.defaultdict(set)
    for key in o:
        for mine, theirs in zip(o[key], s.get(key, [])):
            seen += 1
            for flag in mine - theirs:
                added[key[0]].add(flag)
                # A program or a macro has no library interface, so rustc computes nothing for it.
                # A program that uses its own package's library is linked through Cargo's driver (binary_dependency).
                if flag not in ALLOWED[key[0]] and (flag, key[2]) not in {
                    ("--scint=public-api-hash", "bin"), ("--scint=public-api-hash", "proc-macro"), ("-Clinker=ohm-declared-cc", "bin"),
                }:
                    print("NOT LISTED", " ".join(mode), *key, flag)
                    bad += 1
            for flag in theirs - mine:
                print("MISSING", " ".join(mode), *key, flag)
                bad += 1
    for kind in ("registry", "git", "path"):
        print(f"{' '.join(mode):16} {kind:8} adds: {' '.join(sorted(added[kind])) or 'nothing'}")
if not seen:
    sys.exit("no command line seen, nothing was tested")
print(f"{seen} commands compared")
print("PASS" if not bad else f"FAIL {bad}")
sys.exit(bool(bad))
