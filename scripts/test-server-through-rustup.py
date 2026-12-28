#!/usr/bin/env python3
"""test-server-through-rustup.py LINKED_TOOLCHAIN: Cargo started through rustup with default settings uses the compiler server,
and the server's compilers keep the build's lock files as a compiler started alone does. Linux, needs strace. About 20 seconds."""
import ctypes, fcntl, glob, os, pathlib, re, shutil, signal, subprocess, sys, tempfile, time

if len(sys.argv) != 2:
    sys.exit(__doc__)
TC = sys.argv[1]
ROOT = pathlib.Path(tempfile.mkdtemp(prefix='test-server-'))
assert ctypes.CDLL(None).prctl(36, 1, 0, 0, 0) == 0
failures = []
rustup_home = os.environ.get('RUSTUP_HOME', os.path.expanduser('~/.rustup'))
proxies = os.path.dirname(shutil.which('rustup'))
ENV = dict(HOME=str(ROOT), PATH=f'{proxies}:/usr/bin:/bin', RUSTUP_HOME=rustup_home, CARGO_HOME=str(ROOT / 'home'), CARGO_TERM_COLOR='never', CARGO_NET_OFFLINE='true')


def check(name, passed, detail=''):
    print('PASS' if passed else 'FAIL', name, detail, flush=True)
    if not passed:
        failures.append(name)


def workspace(name, count, blocked=False):
    d = ROOT / name
    for i in range(count):
        c = d / f'c{i}/src'
        c.mkdir(parents=True)
        (c.parent / 'Cargo.toml').write_text(f'[package]\nname="c{i}"\nversion="0.1.0"\nedition="2021"\n' + (f'[dependencies]\nc{i-1}={{path="../c{i-1}"}}\n' if i and not blocked else ''))
        (c / 'lib.rs').write_text(f'pub fn f() -> u32 {{ {i} }}\n')
    if blocked:
        (d / 'c0/src/lib.rs').write_text('pub const TEXT: &str = include_str!("block");\n')
        # Cargo starts no server for one unit alone.
        (d / 'c0/src/main.rs').write_text('fn main() {}\n')
        os.mkfifo(d / 'c0/src/block')
    else:
        (d / f'c{count-1}/src/main.rs').write_text('fn main() {}\n')
    (d / 'Cargo.toml').write_text('[workspace]\nresolver="2"\nmembers=["c*"]\n')
    subprocess.run(['cargo', '+' + TC, 'generate-lockfile', '-q'], cwd=d, env=ENV, check=True)
    return d


def start(d, *args, **more):
    return subprocess.Popen(['cargo', '+' + TC, *args], cwd=d, env={**ENV, **more}, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)


def below():
    parent, args = {}, {}
    for p in glob.glob('/proc/[0-9]*'):
        try:
            fields = open(p + '/stat').read().rsplit(')', 1)[1].split()
            if fields[0] not in 'ZX':
                parent[int(p[6:])], args[int(p[6:])] = int(fields[1]), open(p + '/cmdline', 'rb').read().split(b'\0')
        except OSError:
            pass
    found = {os.getpid()}
    while new := {p for p, q in parent.items() if q in found} - found:
        found |= new
    return {p: args[p] for p in found - {os.getpid()}}


def lock_files(pid):
    found = set()
    for fd in glob.glob(f'/proc/{pid}/fd/*'):
        try:
            to = os.readlink(fd)
        except OSError:
            continue
        # rustc's own lock of an incremental session has a new name each time.
        if 'lock' in os.path.basename(to) and to.startswith(str(ROOT)) and '/incremental/' not in to:
            found.add(to)
    return found


def until(test, seconds=20):
    end = time.monotonic() + seconds
    while not (result := test()):
        if time.monotonic() > end:
            return result
        time.sleep(.01)
    return result


def reading(pid):
    for wchan in glob.glob(f'/proc/{pid}/task/*/wchan'):
        try:
            if open(wchan).read() in ('wait_for_partner', 'fifo_open'):
                return True
        except OSError:
            pass
    return False


def held(d, *args, **more):
    """A build whose compiler waits for the fifo, and that compiler."""
    cargo = start(d, *args, **more)
    pid = until(lambda: next((p for p in below() if reading(p)), None))
    assert pid, cargo.communicate()
    return cargo, pid


def finish(d, *builds):
    """Lets every compiler read the fifo until the builds end; a second build reads it again."""
    def ended():
        try:
            os.close(os.open(d / 'c0/src/block', os.O_WRONLY | os.O_NONBLOCK))
        except OSError:
            pass
        return all(b.poll() is not None for b in builds)
    return until(ended) and all(b.returncode == 0 for b in builds)


def free(files):
    for file in files:
        with open(file) as f:
            try:
                fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except OSError:
                return False
    return True


def cleanup():
    for p in below():
        try:
            os.kill(p, signal.SIGKILL)
        except ProcessLookupError:
            pass
    time.sleep(.05)
    try:
        while os.waitpid(-1, os.WNOHANG)[0]:
            pass
    except ChildProcessError:
        pass


try:
    d = workspace('many', 20)
    for command in ('build', 'check', 'build --release'):
        shutil.rmtree(d / 'target', ignore_errors=True)
        trace = ROOT / 'trace'
        subprocess.run(['strace', '-f', '-qq', '-e', 'trace=execve', '-s', '400', '-o', trace, 'cargo', '+' + TC, *command.split()], cwd=d, env=ENV, check=True, capture_output=True)
        text = [l for l in trace.read_text().splitlines() if 'execve(' in l and '= -1' not in l]
        servers, compilers = sum('"--scint-worker"' in l for l in text), sum(re.search(r'execve\("[^"]*rustc".*"--crate-name", "c\d+"', l) is not None for l in text)
        check(f'20 crates, {command}: one server', (servers, compilers) == (1, 0), f'{servers} servers, {compilers} compilers started alone')

    d = workspace('held', 2, blocked=True)
    alone, pid = held(d, 'build', '-p', 'c0', SCINT_ZYGOTE='0')
    expected = lock_files(pid)
    assert finish(d, alone)
    shutil.rmtree(d / 'target')

    cargo, pid = held(d, 'build', '-p', 'c0')
    server = [p for p, a in below().items() if b'--scint-worker' in a]
    check('the compiler comes from the server', bool(server))
    locks = lock_files(pid)
    check('it holds the same lock files as a compiler started alone', bool(expected) and locks == expected, str(sorted(os.path.relpath(x, d) for x in locks ^ expected) or len(locks)))
    second = start(d, 'build', '-p', 'c0')
    time.sleep(1)
    check('a second Cargo in the same folder waits', second.poll() is None and len([p for p in below() if reading(p)]) == 1)
    third = start(d, 'build', '-p', 'c1', '--target-dir', 'other')
    try:
        code = third.wait(15)
    except subprocess.TimeoutExpired:
        code = 'still waiting'
    check('a build in another target folder does not', code == 0, str(code))
    check('both finish', finish(d, cargo, second))
    check('no lock is left after the build', until(lambda: free(locks), 1) and not below())
    cleanup()

    shutil.rmtree(d / 'target')
    cargo, pid = held(d, 'build', '-p', 'c0')
    locks, stopped = lock_files(pid), [p for p, a in below().items() if p != cargo.pid]
    for p in stopped:
        os.kill(p, signal.SIGSTOP)
    cargo.kill()
    cargo.wait()
    # A stopped compiler can still write once it goes on, so its folder must stay closed.
    alive = [p for p in stopped if os.path.exists(f'/proc/{p}') and lock_files(p)]
    check('Cargo killed with -9: a compiler that is left keeps the folder locked', not alive or not free(locks), f'{len(alive)} left')
    for p in stopped:
        try:
            os.kill(p, signal.SIGCONT)
        except ProcessLookupError:
            pass
    check('then nothing is left and the folder is free', until(lambda: not [p for p in stopped if p in below()] and free(locks), 2))
    after = start(d, 'build', '-p', 'c0')
    check('the next build passes', finish(d, after))
    cleanup()

    d = workspace('linker', 2)
    script = ROOT / 'linker.sh'
    script.write_text('#!/bin/sh\nsetsid sleep 60 >/dev/null 2>&1 </dev/null &\nexec cc "$@"\n')
    script.chmod(0o755)
    build = start(d, 'build', CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=str(script))
    code = build.wait(30)
    left = [p for p, a in below().items() if a[:1] == [b'sleep']]
    check('a program that the linker leaves behind holds no lock', code == 0 and bool(left) and not any(lock_files(p) for p in left), f'{len(left)} left')
finally:
    cleanup()
    shutil.rmtree(ROOT, ignore_errors=True)
print(f'{len(failures)} failed')
sys.exit(bool(failures))
