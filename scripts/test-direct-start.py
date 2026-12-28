#!/usr/bin/env python3
"""test-direct-start.py TOOLCHAIN [STOCK=1.100.0]: Cargo starts compilers and build scripts without forking itself.

Both are rustup names. What a build script and a wrapper see, exit codes, errors and Ctrl-C must be stock's,
and strace must not see Cargo fork. Linux with glibc 2.29 or later, needs strace."""
import os, pathlib, re, shutil, signal, subprocess as S, sys, tempfile, time
if len(sys.argv) < 2:
    sys.exit(__doc__)
ours, stock = (sys.argv[1:] + ['1.100.0'])[:2]
root = pathlib.Path(tempfile.mkdtemp(prefix='direct-start-'))
failed = 0
# A background job starts with these ignored, and children would inherit that.
signal.signal(signal.SIGINT, signal.default_int_handler)
for number in (signal.SIGQUIT, signal.SIGHUP):
    signal.signal(number, signal.SIG_DFL)
SEE = r'''use std::{fs, io::Read};
fn main() {
    let mode = std::env::var("MODE").unwrap_or_default();
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    let mut files: Vec<_> = fs::read_dir("/proc/self/fd").unwrap()
        .filter_map(|f| { let f = f.ok()?; Some((f.file_name().into_string().ok()?.parse::<u32>().ok()?, fs::read_link(f.path()).ok()?)) })
        .filter(|(n, _)| *n > 2).map(|(_, f)| f.display().to_string().split(':').next().unwrap().to_owned()).filter(|f| !f.contains("/fd")).collect();
    files.sort();
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let signals: Vec<_> = status.lines().filter(|l| ["SigBlk", "SigIgn", "Umask"].iter().any(|k| l.starts_with(k))).collect();
    let make = std::env::var("CARGO_MAKEFLAGS").unwrap();
    let auth = make.rsplit("--jobserver-auth=").next().unwrap();
    let open = auth.split(',').all(|n| fs::metadata(format!("/proc/self/fd/{n}")).is_ok());
    println!("cargo::warning=input {input:?} files {files:?} signals {signals:?} jobserver open {open} folder {:?}", std::env::current_dir().unwrap().file_name());
    match mode.as_str() {
        "fail" => { eprintln!("wrong"); std::process::exit(3) }
        "kill" => std::process::abort(),
        "wait" => { fs::write(std::env::var("READY").unwrap(), std::process::id().to_string()).unwrap(); std::thread::sleep(std::time::Duration::from_secs(30)) }
        _ => {}
    }
}
'''
p = root / 'p'
(p / 'src').mkdir(parents=True)
(p / 'Cargo.toml').write_text('[package]\nname = "p"\nversion = "0.1.0"\nedition = "2024"\n')
(p / 'src/lib.rs').write_text('pub fn f() {}\n')
(p / 'src/main.rs').write_text('fn main() {}\n')
(p / 'build.rs').write_text(SEE)

def start(toolchain, extra, prefix=(), **more):
    shutil.rmtree(p / 'target', ignore_errors=True)
    environment = dict(os.environ, CARGO_TERM_COLOR='never', XDG_CACHE_HOME=str(root / ('cache-' + toolchain)),
                       CARGO_HOME=str(root / 'home'), SCINT_ZYGOTE='0', **extra)
    return S.Popen([*prefix, 'cargo', '+' + toolchain, 'build', '-j1'], cwd=p, env=environment, stdin=S.DEVNULL, stdout=S.PIPE, stderr=S.PIPE, text=True, **more)

def tidy(text, toolchain):
    text = re.sub(r'[-/][0-9a-f]{16}\b', '', text.replace('toolchains/' + toolchain, 'toolchains/T'))
    text = re.sub(r'in [\d.]+m?s', 'in T', re.sub(r'process didn.t exit successfully: `[^`]*rustc [^`]*`', 'process failed: rustc', text))
    text = re.sub(r'could not execute process `[^`]*`', lambda m: ' '.join(m[0].split()[:5]), text)
    return [x for x in text.splitlines() if x.strip()]

def report(name, want, got, note=''):
    global failed
    failed += want != got
    print('PASS' if want == got else 'FAIL', name, note)
    if want != got:
        print('  stock', want, '\n  ours ', got)

def case(name, extra):
    seen = []
    for toolchain in (stock, ours):
        r = start(toolchain, extra)
        out, err = r.communicate()
        seen.append((r.returncode, tidy(out, toolchain), tidy(err, toolchain)))
    report(name, *seen, f'exit {seen[0][0]}')

def wrapper(name, text, mode=0o755):
    f = root / name
    f.write_text(text)
    f.chmod(mode)
    return {'RUSTC_WRAPPER': str(f)}

def interrupt(toolchain):
    ready = root / 'ready'
    ready.unlink(missing_ok=True)
    r = start(toolchain, {'MODE': 'wait', 'READY': str(ready)}, start_new_session=True)
    end = time.time() + 60
    while not (ready.exists() and ready.read_text()) and time.time() < end:
        time.sleep(.02)
    script = int(ready.read_text())
    os.killpg(r.pid, signal.SIGINT)
    r.communicate(timeout=20)
    time.sleep(.2)
    return r.returncode, os.path.exists(f'/proc/{script}')

try:
    case('what a build script sees', {})
    case('build script fails', {'MODE': 'fail'})
    case('build script is killed', {'MODE': 'kill'})
    case('wrapper', wrapper('plain', '#!/bin/sh\nexec "$@"\n'))
    case('wrapper without a first line', wrapper('bare', 'exec "$@"\n'))
    case('wrapper is missing', {'RUSTC_WRAPPER': str(root / 'missing')})
    case('wrapper may not run', wrapper('locked', '#!/bin/sh\nexec "$@"\n', 0o644))
    case('interpreter is missing', wrapper('lost', '#!/no/such/shell\n'))
    report('Ctrl-C', interrupt(stock), interrupt(ours))
    forks = []
    for toolchain in (stock, ours):
        trace = root / 'trace'
        start(toolchain, {}, ('strace', '-f', '-qq', '-e', 'trace=clone,clone3,fork,vfork,execve', '-o', str(trace))).communicate()
        lines = trace.read_text().splitlines()
        cargo = next(x.split()[0] for x in lines if 'execve(' in x and '/bin/cargo"' in x and '= 0' in x and '.cargo/bin/' not in x)
        family = {cargo}
        count, begun = 0, {}
        for x in lines:
            thread = x.split()[0]
            if thread not in family or not re.search(r'\b(clone3?|v?fork)\b', x):
                continue
            # strace splits a call that another process interrupts into two lines.
            if 'resumed' in x:
                x = begun.pop(thread) + x
            elif 'unfinished' in x:
                begun[thread] = x
                continue
            if 'CLONE_THREAD' in x:
                family.add(re.search(r'= (\d+)$', x)[1])
            elif 'CLONE_VM' not in x:
                count += 1
        forks.append(count)
    failed += not (forks[0] > 0 == forks[1])
    print('PASS' if forks[0] > 0 == forks[1] else 'FAIL', 'forks of Cargo, stock and ours', forks)
finally:
    shutil.rmtree(root, ignore_errors=True)
print(failed, 'failed')
sys.exit(bool(failed))
