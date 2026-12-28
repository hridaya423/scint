#!/usr/bin/env bash
set -euo pipefail
# Usage: test-output-slots.sh NEW_DIRECTORY TOOLCHAIN
export SCINT_SHARED_CACHE=0 SCINT_TARGET_SEED=0
unset RUSTC RUSTFLAGS CARGO_ENCODED_RUSTFLAGS RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_TARGET_DIR
mkdir "${1:?new directory}"
cd "$1"
export RUSTUP_TOOLCHAIN="${2:?toolchain}"
mkdir src
printf '[package]\nname="slots"\nversion="0.1.0"\nedition="2021"\n' > Cargo.toml
cat > src/lib.rs <<'RS'
#![allow(unexpected_cfgs)]
#[cfg(broken)]
compile_error!("wrapper selected broken configuration");
pub fn value() -> bool { cfg!(second) }
#[test]
fn selected() { assert_eq!(value().to_string(), std::env::var("EXPECTED").unwrap()); }
RS
echo 'fn main() { println!("{}", slots::value()); }' > src/main.rs
cargo -Vv
rustc -Vv
cargo generate-lockfile --offline
python3 -u - <<'PY'
import hashlib, os, subprocess, time
from pathlib import Path

failures = []
def cargo(*args, **env):
    return subprocess.Popen(['cargo', *args, '--locked', '--offline', '-v'],
                            env=dict(os.environ, **env), stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, text=True)
def finish(p, broken=False):
    log, _ = p.communicate(timeout=45)
    print(log)
    if broken:
        if not (p.returncode and 'error: wrapper selected broken configuration' in log):
            failures.append('missed compile_error')
    else:
        assert p.returncode == 0
def verify(value, profile='debug'):
    exe = Path('target', profile, 'slots')
    actual = subprocess.check_output([exe], text=True).strip()
    digest = hashlib.sha256(exe.read_bytes()).hexdigest()
    print(profile, value, actual, digest)
    if actual != value:
        failures.append((profile, value, actual))
    return digest
flags = '--cfg second'
finish(cargo('check'))
finish(cargo('build'))
first = verify('false')
finish(cargo('check', RUSTFLAGS=flags))
assert verify('false') == first
finish(cargo('build', RUSTFLAGS=flags))
second = verify('true')
assert second != first
finish(cargo('test', '--lib', EXPECTED='true', RUSTFLAGS=flags))
finish(cargo('test', '--lib', EXPECTED='false'))
finish(cargo('build', '--release'))
verify('false', 'release')
assert verify('true') == second
finish(cargo('build'))
assert verify('false') == first

gate = Path('gate').resolve()
gate.write_text("""#!/bin/bash
if [[ " $* " == *" --crate-name slots "* && ! -e entered ]]; then
    touch entered
    for i in {1..500}; do [[ -e release ]] && break; sleep .02; done
    test -e release || exit 97
fi
exec "$@"
""")
gate.chmod(0o755)
# Cargo omits remapped flags from filename hashes. Both writers use the same slot.
remap = f'--remap-path-prefix={Path.cwd()}=/src '
a = cargo('build', RUSTC_WRAPPER=str(gate), RUSTFLAGS=remap+'--cfg locked_first')
deadline = time.monotonic()+30
while not Path('entered').exists():
    assert a.poll() is None and time.monotonic() < deadline
    time.sleep(.01)
b = cargo('build', RUSTC_WRAPPER=str(gate), RUSTFLAGS=remap+flags+' --cfg locked_last')
time.sleep(.15)
assert b.poll() is None
Path('release').touch()
finish(a)
finish(b)
last = verify('true')
finish(cargo('build', RUSTC_WRAPPER=str(gate), RUSTFLAGS=remap+'--cfg locked_first'))
assert verify('false') != last
finish(cargo('build', RUSTC_WRAPPER=str(gate), RUSTFLAGS=remap+flags+' --cfg locked_last'))
assert verify('true') == last

for key in ('RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER', 'RUSTC'):
    print('testing', key)
    tool = Path(key).resolve()
    cmd = 'rustc ' if key == 'RUSTC' else ''
    def write(cfg):
        tool.write_text('#!/bin/bash\nexec '+cmd+'"$@" --cfg '+cfg+'\n')
        tool.chmod(0o755)
    write('normal')
    opts = {key: str(tool), 'RUSTFLAGS': '--cfg '+key.lower()}
    finish(cargo('build', **opts))
    old = verify('false')
    finish(cargo('check', **opts))
    before = tool.stat()
    def replace(cfg):
        write(cfg)
        os.utime(tool, ns=(before.st_atime_ns, before.st_mtime_ns))
        assert tool.stat().st_size == before.st_size
    replace('broken')
    finish(cargo('check', **opts), broken=True)
    finish(cargo('build', **opts), broken=True)
    replace('second')
    finish(cargo('build', **opts))
    if verify('true') == old:
        failures.append(key+' stale executable')
    replace('normal')
    finish(cargo('build', **opts))
    verify('false')
assert not failures, failures
print('PASS')
PY
