#!/usr/bin/env python3
"""test-worker.py TOOLCHAIN [STOCK_TOOLCHAIN]: the compiler server behaves as a stock compiler does.

Ctrl-Z, fg, interrupts, kills, a closed terminal, `timeout`, one compiler killed, niceness and
limits, CPU seconds as the caller sees them, and nothing left behind. Stock runs the same steps.
Both run through rustup, whose Cargo gives compilers the build's lock files, with default settings.
DIRECT=1 starts toolchain/bin/cargo with the stores off instead. ONLY=text runs the steps with that text in their name.
Linux only, on an otherwise idle machine (the CPU check reads /proc/stat)."""
import ctypes, fcntl, glob, os, pathlib, pty, resource, shutil, signal, subprocess, sys, tempfile, time

if len(sys.argv) < 2:
    sys.exit(__doc__)
OURS = str(pathlib.Path(sys.argv[1]).resolve())
STOCK = str(pathlib.Path(sys.argv[2]).resolve()) if len(sys.argv) > 2 else subprocess.check_output(
    ['rustc', '+1.100.0', '--print', 'sysroot'], text=True).strip()
ROOT = pathlib.Path(tempfile.mkdtemp(prefix='test-worker-'))
TMP = ROOT / 'tmp'
TMP.mkdir()
assert ctypes.CDLL(None).prctl(36, 1, 0, 0, 0) == 0
# A runner under nohup would hand its ignored hangup on to the closed terminal step.
signal.signal(signal.SIGHUP, signal.SIG_DFL)
DIRECT = os.environ.get('DIRECT') == '1'
PROXIES = pathlib.Path(shutil.which('rustup') or sys.exit('needs rustup')).parent
(ROOT / 'rustup/toolchains').mkdir(parents=True)
(ROOT / 'rustup/toolchains/ours').symlink_to(OURS)
(ROOT / 'rustup/toolchains/stock').symlink_to(STOCK)
TICK = os.sysconf('SC_CLK_TCK')
failures = []

def check(name, passed, detail=''):
    print('PASS' if passed else 'FAIL', name, detail, flush=True)
    if not passed:
        failures.append(name)


def env(tc):
    side = 'ours' if tc == OURS else 'stock'
    base = dict(HOME=str(ROOT / f'user-{side}'), TMPDIR=str(TMP), CARGO_HOME=str(ROOT / f'home-{side}'), CARGO_TERM_COLOR='never')
    if DIRECT:
        return dict(base, PATH=f'{tc}/bin:/usr/bin:/bin', SCINT_SHARED_CACHE='0', SCINT_TARGET_SEED='0', SCINT_ACTION_CACHE='0')
    return dict(base, PATH=f'{PROXIES}:/usr/bin:/bin', RUSTUP_HOME=str(ROOT / 'rustup'), RUSTUP_TOOLCHAIN=side)


def project(tc, name, lib, main='fn main() {}'):
    """Two units without a procedural macro, so that the server compiles them."""
    d = ROOT / ('ours' if tc == OURS else 'stock') / name
    (d / 'src').mkdir(parents=True)
    (d / 'Cargo.toml').write_text('[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n')
    (d / 'src/lib.rs').write_text(lib)
    (d / 'src/main.rs').write_text(main)
    subprocess.run(['cargo', 'generate-lockfile', '-q', '--offline'], cwd=d, env=env(tc), check=True)
    return d


def descendants():
    """Every live process below this one: pid -> (state, CPU ticks, command line)."""
    stats = {}
    for p in glob.glob('/proc/[0-9]*'):
        try:
            fields = open(p + '/stat').read().rsplit(')', 1)[1].split()
            argv = open(p + '/cmdline', 'rb').read().replace(b'\0', b' ').decode(errors='replace')
        except OSError:
            continue
        stats[int(p[6:])] = (fields[0], int(fields[1]), int(fields[11]) + int(fields[12]), argv)
    below, more = {os.getpid()}, True
    while more:
        new = {p for p, s in stats.items() if s[1] in below} - below
        more = bool(new)
        below |= new
    return {p: (s[0], s[2], s[3]) for p, s in stats.items() if p in below - {os.getpid()} and s[0] not in 'ZX'}


def reap():
    for p in descendants():
        try:
            os.kill(p, signal.SIGKILL)
        except ProcessLookupError:
            pass
    time.sleep(.1)
    try:
        while os.waitpid(-1, os.WNOHANG)[0]:
            pass
    except ChildProcessError:
        pass


def until(test, seconds=60):
    end = time.monotonic() + seconds
    while not test():
        if time.monotonic() > end:
            return False
        time.sleep(.01)
    return True


def left(seconds=3):
    """Command lines still alive after the given time, the test's own zombies collected."""
    def none():
        return not descendants()
    until(none, seconds)
    return [s[2][:100] for s in descendants().values()]


BLOCKED = 'pub const TEXT: &str = include_str!("block");\n'


def blocked_project(tc, name):
    d = project(tc, name, BLOCKED)
    os.mkfifo(d / 'src/block')
    return d


def compilers():
    """The processes compiling the crate: the ones below Cargo that started nothing."""
    found = descendants()
    parents = set()
    for p in found:
        try:
            parents.add(int(open(f'/proc/{p}/stat').read().rsplit(')', 1)[1].split()[1]))
        except OSError:
            pass
    return [p for p, s in found.items() if p not in parents and ('--crate-name' in s[2] or '--scint-worker' in s[2])]


def reading(d):
    """Whether a compiler has the fifo open."""
    try:
        os.close(os.open(d / 'src/block', os.O_WRONLY | os.O_NONBLOCK))
    except OSError:
        return False
    return True


def waiting_in_open(pid):
    for wchan in glob.glob(f'/proc/{pid}/task/*/wchan'):
        try:
            if open(wchan).read() in ('wait_for_partner', 'fifo_open'):
                return True
        except OSError:
            pass
    return False


def held(tc, name, prefix=()):
    """A build whose compiler for the library waits for the fifo."""
    d = blocked_project(tc, name)
    c = subprocess.Popen([*prefix, 'cargo', 'build'], cwd=d, env=env(tc), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, process_group=0)
    assert until(lambda: c.poll() is not None or any(map(waiting_in_open, descendants()))) and c.poll() is None, c.communicate()
    return d, c


def stop_and_continue(tc):
    d, c = held(tc, 'stop')
    server = any('--scint-worker' in s[2] for s in descendants().values())
    os.killpg(c.pid, signal.SIGTSTP)
    time.sleep(.5)
    states = sorted({s[0] for s in descendants().values()})
    os.killpg(c.pid, signal.SIGCONT)
    assert until(lambda: reading(d))
    code = c.wait(timeout=60)
    result = dict(server=server, states=states, exit=code, left=len(left()))
    reap()
    return result


def locks_free(d):
    for path in d.glob('target/**/.cargo*lock'):
        with open(path) as f:
            try:
                fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                return False
    return True


def signalled(tc, name, number, group):
    d, c = held(tc, name)
    (os.killpg if group else os.kill)(c.pid, number)
    code = c.wait(timeout=20)
    result = dict(exit=code, free=until(lambda: locks_free(d), 1), left=len(left()))
    reap()
    return result


def timed_out(tc):
    d, c = held(tc, 'timeout', prefix=('timeout', '8'))
    code = c.wait(timeout=30)
    result = dict(exit=code, left=len(left()))
    reap()
    return result


def closed_terminal(tc):
    d = blocked_project(tc, 'terminal')
    pid, master = pty.fork()
    if pid == 0:
        os.chdir(d)
        os.execvpe('cargo', ['cargo', 'build'], env(tc))
    def compiling():
        try:
            os.set_blocking(master, False)
            os.read(master, 65536)
        except OSError:
            pass
        return any(map(waiting_in_open, descendants()))
    assert until(compiling)
    os.close(master)
    _, status = os.waitpid(pid, 0)
    result = dict(signal=os.WTERMSIG(status) if os.WIFSIGNALED(status) else None, left=len(left()))
    reap()
    return result


def killed_compiler(tc):
    d, c = held(tc, 'killed')
    for p in compilers():
        os.kill(p, signal.SIGKILL)
    _, err = c.communicate(timeout=30)
    lines = [l.strip() for l in err.splitlines() if l.startswith('error')]
    result = dict(exit=c.returncode, error=lines[0] if lines else '', signal='SIGKILL' in err, left=len(left()))
    reap()
    return result


def inherited(tc):
    d = blocked_project(tc, 'limits')
    c = subprocess.Popen(['bash', '-c', 'ulimit -v 40000000; ulimit -n 777; ulimit -t 900; umask 027; exec nice -n 7 cargo build -q'],
                         cwd=d, env=env(tc), process_group=0)
    assert until(lambda: any(map(waiting_in_open, descendants())))
    pid = next(p for p in descendants() if waiting_in_open(p))
    read = lambda name: open(f'/proc/{pid}/{name}').read()
    seen = [read('stat').rsplit(')', 1)[1].split()[16]]
    seen += [l for l in read('status').splitlines() if l.startswith('Umask')]
    seen += [' '.join(l.split()) for l in read('limits').splitlines() if l.startswith(('Max address space', 'Max open files', 'Max cpu time'))]
    assert until(lambda: reading(d))
    result = dict(seen=seen, exit=c.wait(timeout=60), left=len(left()))
    reap()
    return result


def machine_busy():
    fields = open('/proc/stat').readline().split()[1:]
    return sum(int(fields[i]) for i in (0, 1, 2, 5, 6, 7)) / TICK


def cpu(tc, fail):
    body = ''.join(f'pub fn f{i}(v: &[u64]) -> u64 {{ v.iter().map(|x| x.wrapping_mul({i})).filter(|x| x % 3 == 0).sum() }}\n' for i in range(12000))
    d = project(tc, f'cpu{fail}', body, 'fn main() { let _: u8 = app::f1(&[]); }' if fail else 'fn main() {}')
    time.sleep(1)
    used, start = resource.getrusage(resource.RUSAGE_CHILDREN), machine_busy()
    code = subprocess.run(['cargo', 'build', '-q', '--release'], cwd=d, env=env(tc), capture_output=True).returncode
    machine = machine_busy() - start
    now = resource.getrusage(resource.RUSAGE_CHILDREN)
    seen = now.ru_utime + now.ru_stime - used.ru_utime - used.ru_stime
    result = dict(exit=code, seen=round(seen, 2), machine=round(machine, 2), left=len(left()))
    reap()
    return result


steps = [('Ctrl-Z, then fg', stop_and_continue),
         ('Ctrl-C', lambda tc: signalled(tc, 'int', signal.SIGINT, True)),
         ('SIGTERM to Cargo alone', lambda tc: signalled(tc, 'term', signal.SIGTERM, False)),
         ('SIGKILL to Cargo alone', lambda tc: signalled(tc, 'kill', signal.SIGKILL, False)),
         ('kill -- -pgid', lambda tc: signalled(tc, 'group', signal.SIGTERM, True)),
         ('timeout', timed_out),
         ('closed terminal', closed_terminal),
         ('one compiler killed', killed_compiler),
         ('niceness and limits', inherited),
         ('CPU seconds, build passes', lambda tc: cpu(tc, False)),
         ('CPU seconds, build fails', lambda tc: cpu(tc, True))]
try:
    for name, step in steps:
        if os.environ.get('ONLY', '') not in name:
            continue
        stock, ours = step(STOCK), step(OURS)
        detail = f'\n     stock {stock}\n     ours  {ours}'
        if name == 'Ctrl-Z, then fg':
            passed = ours['server'] and ours['states'] == stock['states'] == ['T'] and ours['exit'] == stock['exit'] == 0 and not ours['left']
        elif name.startswith('CPU'):
            passed = ours['exit'] == stock['exit'] and abs(ours['seen'] - ours['machine']) <= .03 * ours['machine'] and not ours['left']
        elif name == 'niceness and limits':
            passed = ours == stock
        else:
            passed = all(ours[k] == stock[k] for k in ours if k not in ('left', 'error')) and ours['left'] <= stock['left'] and not ours['left']
        check(name, passed, detail)
    litter = [p.name for p in TMP.iterdir()] + glob.glob('/tmp/.tmp*/sock')
    check('nothing left in the temporary folder', not litter, str(litter[:5]))
finally:
    reap()
    shutil.rmtree(ROOT, ignore_errors=True)
print(f'{len(failures)} failed')
sys.exit(bool(failures))
