#!/usr/bin/env bash
set -euo pipefail
tc=${1:?pass a linked Linux toolchain}
cargo_source=${2:?pass the source folder of the Cargo in that toolchain}
PROTOCOL=$(sed -n 's/.*!= b"\(SCZ[0-9]*\)".*/\1/p' "$cargo_source/crates/cargo-util/src/process_builder/zygote.rs")
[[ $PROTOCOL == SCZ? ]] || { echo "no protocol name in $cargo_source"; exit 2; }
export PROTOCOL
export SCINT_TARGET_SEED=0 SCINT_SHARED_CACHE=0
unset RUSTC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER SCINT_ZYGOTE CARGO_TARGET_DIR
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
mkdir src
cat >Cargo.toml <<'EOF'
[package]
name="orphan"
version="0.1.0"
edition="2021"
[profile.dev]
debug="line-tables-only"
[profile.dev.package."*"]
debug=false
EOF
echo 'pub fn ok() {}' >src/lib.rs
cargo +"$tc" generate-lockfile --offline
python3 - "$tc" <<'PY'
import ctypes, os, select, signal, socket, subprocess, sys, threading, time
from pathlib import Path

# Adopt just this test's descendants so even a failing baseline can be reaped.
assert ctypes.CDLL(None).prctl(36, 1, 0, 0, 0) == 0

# Read from each process's parent id: kernels without CONFIG_PROC_CHILDREN have no children file.
def children(pid):
    for path in Path('/proc').glob('[0-9]*/stat'):
        try:
            parent = int(path.read_text().rsplit(')', 1)[1].split()[1])
        except (FileNotFoundError, ProcessLookupError):
            continue
        if parent == pid:
            yield int(path.parent.name)

def worker(pid):
    for child in children(pid):
        try:
            if b'--scint-worker' in Path(f'/proc/{child}/cmdline').read_bytes().split(b'\0'):
                return child
        except FileNotFoundError:
            pass

def cleanup():
    for _ in range(100):
        for pid in children(os.getpid()):
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        try:
            while os.waitpid(-1, os.WNOHANG)[0]:
                pass
        except ChildProcessError:
            return
        time.sleep(.01)
    raise RuntimeError('failed to reap test descendants')

for mode in ('idle', 'active'):
    if mode == 'idle':
        Path('build.rs').write_text('''fn main() {
            std::fs::write("ready", "").unwrap();
            std::thread::sleep(std::time::Duration::from_secs(30));
        }''')
    else:
        # Cargo compiles a single unit without a server, and may start the first unit without it.
        Path('build.rs').write_text('''fn main() {
            std::thread::sleep(std::time::Duration::from_secs(1));
            std::fs::write("ran", "").unwrap();
        }''')
        os.mkfifo('src/block')
        Path('src/lib.rs').write_text('pub const TEXT: &str = include_str!("block");')
    cargo = subprocess.Popen(['cargo', '+' + sys.argv[1], 'check', '--locked', '--offline',
                              '-j2', '--target-dir', mode])
    try:
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            assert cargo.poll() is None, 'Cargo exited before worker was exercised'
            pid = worker(cargo.pid)
            if pid and (Path('ready').exists() if mode == 'idle' else
                        Path('ran').exists() and list(children(pid))):
                break
            time.sleep(.005)
        else:
            raise RuntimeError(f'no {mode} worker')
        watched = [pid, *children(pid)]
        watched += [c for p in watched[1:] for c in children(p)]
        fds = [os.pidfd_open(p) for p in watched]
        start = time.monotonic()
        cargo.kill()
        assert cargo.wait(timeout=2) == -signal.SIGKILL
        for p, fd in zip(watched, fds):
            assert select.select([fd], [], [], max(0, start + 2 - time.monotonic()))[0], (
                f'{mode} descendant {p} survived Cargo')
            os.close(fd)
        print(mode, watched, 'exited in', round((time.monotonic()-start)*1000, 2), 'ms')
    finally:
        cleanup()

# The thread that starts the server can finish before its first request arrives.
rustc = subprocess.check_output(['rustup', 'which', '--toolchain', sys.argv[1], 'rustc'],
                                text=True).strip()
requests, theirs = socket.socketpair()
requests.settimeout(5)
def start():
    global server
    server = subprocess.Popen([rustc, '--scint-worker', str(os.getpid())], stdin=theirs)

thread = threading.Thread(target=start)
thread.start()
thread.join()
theirs.close()
try:
    assert requests.recv(4, socket.MSG_WAITALL) == os.environ['PROTOCOL'].encode()
    print('greeting after creator thread exit passed')

    def submit(name):
        pairs = [socket.socketpair() for _ in range(3)]
        socket.send_fds(requests, [b'x'], [theirs.fileno() for _, theirs in pairs])
        for _, theirs in pairs:
            theirs.close()
        control = pairs[0][0]
        fields = [os.getcwd(), '4', rustc, '--crate-name', 'blocked', name]
        payload = chr(0).join(fields).encode()
        control.sendall(len(payload).to_bytes(4, 'big') + payload)
        return pairs

    def compilers():
        return list(children(server.pid))

    deadline = time.monotonic() + 5
    open_requests = []
    for name in ('one.rs', 'two.rs'):
        os.mkfifo(name)
        open_requests.append(submit(name))
    while len(compilers()) < 2:
        assert server.poll() is None and time.monotonic() < deadline
        time.sleep(.005)
    print('a second request was taken during an active job')
    fds = [os.pidfd_open(p) for p in compilers()]
    server.kill()
    server.wait(timeout=2)
    for fd in fds:
        assert select.select([fd], [], [], 2)[0], 'a fork survived its server'
    print('forks exited with their server')
finally:
    cleanup()
PY
