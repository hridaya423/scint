#!/usr/bin/env bash
set -euo pipefail
# Usage: test-up-interruption.sh NEW_DIRECTORY CANDIDATE_TOOLCHAIN
export SCINT_SHARED_CACHE=0 SCINT_TARGET_SEED=0 CARGO_INCREMENTAL=0
mkdir "${1:?new directory}"
cd "$1"
export SCINT_TEST_CANDIDATE=${2:?candidate toolchain}
for tc in 1.100.0 "$SCINT_TEST_CANDIDATE"; do
    compiler=$(rustup which --toolchain "$tc" rustc)
    RUSTUP_TOOLCHAIN=$(basename "${compiler%/bin/rustc}")
    export RUSTUP_TOOLCHAIN
    mkdir "$tc"
    (
        cd "$tc"
        cargo -Vv
        rustc -Vv
        mkdir src tests
        printf '[workspace]\n[package]\nname="foo"\nversion="0.0.1"\nedition="2021"\n' > Cargo.toml
        echo 'pub fn value() -> usize { 1 }' > src/lib.rs
        echo '#[test] fn current() { assert_eq!(foo::value(), 1); }' > tests/t1.rs
        cat > compiler <<'EOF'
#!/bin/bash
set -eu
for arg; do
    [[ $arg != --scint* ]] || exit 90
done
if [[ " $* " == *" --crate-name t1 "* ]]; then
    exec rustc "$@" --cfg alternate -Clink-arg=-Wl,--build-id=sha1
fi
exec rustc "$@"
EOF
        cat > linker <<'EOF'
#!/bin/bash
set -eu
printf '%s\n' "$@" > link.args
grep -Fxq -- '-Wl,--build-id=sha1' link.args
args=("$@")
while [[ $1 != -o ]]; do shift; done
printf '%s\n' "$2" > output
if [[ -e interrupt ]]; then
    test -s "$2" || { echo "missing prior executable $2" >&2; exit 91; }
    rm "$2"
    : > "$2"
    touch ready
    exec sleep 30
fi
exec cc "${args[@]}"
EOF
        chmod +x compiler linker
        cargo generate-lockfile --offline
        python3 -u - <<'PY'
import os, pathlib, signal, subprocess, time
P = pathlib.Path
cmd = ['cargo','test','--test','t1','--locked','--offline','-v']
def run(env=None):
    subprocess.run(cmd, env=env, check=True)
def fp():
    paths = list(P('target').rglob('test-integration-test-t1'))
    assert len(paths)==1, paths
    return paths[0].read_bytes()
run()
original = fp()
P('src/lib.rs').write_text('pub fn value() -> usize { 2 }\n')
P('tests/t1.rs').write_text('#[test] fn current() { assert_eq!(foo::value(), 2); }\n')
env = dict(os.environ, RUSTC=str(P('compiler').resolve()),
           CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=str(P('linker').resolve()))
def interrupt(env, fingerprint):
    P('ready').unlink(missing_ok=True)
    P('interrupt').touch()
    p = subprocess.Popen(cmd, env=env, start_new_session=True)
    try:
        deadline = time.monotonic()+15
        while not P('ready').exists():
            assert p.poll() is None and time.monotonic()<deadline, p.returncode
            time.sleep(.02)
        out = P(P('output').read_text().strip())
        assert out.stat().st_size == 0 and not fingerprint.read_bytes()
        os.killpg(p.pid, signal.SIGINT)
        status = p.wait(timeout=10)
        print('SIGINT', status, out, 'fingerprint', fingerprint.read_bytes())
        assert status != 0 and not fingerprint.read_bytes()
    finally:
        if p.poll() is None:
            os.killpg(p.pid, signal.SIGKILL)
            p.wait()
    P('interrupt').unlink()
    return out
normal_path, = P('target').rglob('test-integration-test-t1')
out = interrupt(env, normal_path)
run()
normal = fp()
assert normal and out.stat().st_size > 0
run(env)
custom = fp()
assert custom and custom != normal
run()
assert fp() == normal
print('recovery and linker switch', original, normal, custom, fp())
other = os.environ['SCINT_TEST_CANDIDATE'] if os.environ['RUSTUP_TOOLCHAIN'].startswith('1.100') else '1.100.0'
compiler = subprocess.check_output(['rustup','which','--toolchain',other,'rustc'],text=True).strip()
run(dict(os.environ,RUSTC=compiler))
versions = {p.read_bytes() for p in P('target').rglob('test-integration-test-t1')}
assert normal in versions and len(versions) == 2, versions
print('alternate compiler', compiler, versions)
alternate_path, = set(P('target').rglob('test-integration-test-t1')) - {normal_path}
other_env = dict(os.environ, RUSTC=compiler)
other_link = dict(other_env, CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=env['CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER'],
                  RUSTFLAGS='-C link-arg=-Wl,--build-id=sha1')
# Keep user flags constant during the linker switch.
run(dict(other_env, RUSTFLAGS=other_link['RUSTFLAGS']))
other_path, = set(P('target').rglob('test-integration-test-t1')) - {normal_path, alternate_path}
other_out = interrupt(other_link, other_path)
assert other_out != out and normal_path.read_bytes() == normal
run(dict(other_env, RUSTFLAGS=other_link['RUSTFLAGS']))
assert other_out.stat().st_size > 0 and other_path.read_bytes()
run()
assert normal in [p.read_bytes() for p in P('target').rglob('test-integration-test-t1')]
flags = dict(os.environ, RUSTFLAGS='-C link-arg=-Wl,--build-id=sha1 --cfg changed')
run(flags)
paths = list(P('target').rglob('test-integration-test-t1'))
assert len(paths) == 4 and len({p.read_bytes() for p in paths}) == 4, paths
run()
print('distinct user flag and compiler fingerprints', paths)
PY
    ) > "$tc.log" 2>&1
done
