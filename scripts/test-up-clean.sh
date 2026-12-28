#!/usr/bin/env bash
set -euo pipefail
export SCINT_SHARED_CACHE=0 SCINT_TARGET_SEED=0
unset CARGO_TARGET_DIR CARGO_BUILD_BUILD_DIR SCINT_UNSAFE_TARGET_RESTORE
python3 - "${1:-scint}" <<'PY'
import os, subprocess, sys, tempfile
from pathlib import Path

with tempfile.TemporaryDirectory() as tmp:
    os.chdir(tmp)
    home = Path(tmp, 'home')
    home.mkdir(mode=0o700)
    os.environ['CARGO_HOME'] = str(home)
    def cargo(*cmd, ok=True):
        result = subprocess.run(['cargo', '+' + sys.argv[1], *cmd, '--offline',
                                 *([] if cmd[0] == 'generate-lockfile' else ['--locked'])],
                                capture_output=True, text=True)
        if (result.returncode == 0) != ok:
            raise RuntimeError(result.stderr)
        return result.stderr

    Path('src').mkdir()
    Path('Cargo.toml').write_text('[package]\nname="keeper"\nversion="0.1.0"\nedition="2021"\n')
    src = Path('src/main.rs')
    src.write_text('fn main(){println!("one");}')
    cargo('generate-lockfile')
    Path('neighbor/src').mkdir(parents=True)
    Path('neighbor/Cargo.toml').write_text(Path('Cargo.toml').read_text().replace('keeper', 'keeper-extra'))
    Path('neighbor/src/main.rs').write_text('fn main(){println!("neighbor");}')
    neighbor = ('--manifest-path', 'neighbor/Cargo.toml')
    cargo('generate-lockfile', *neighbor)
    for artifact, build in [('out','out'), ('dist','intermediate'), ('nested','nested/obj'),
                             ('outer/bin','outer')]:
        os.environ.update(CARGO_TARGET_DIR=str(Path.cwd()/artifact),
                          CARGO_BUILD_BUILD_DIR=str(Path.cwd()/build))
        target = Path(artifact)
        root = Path(build)
        root.mkdir(parents=True, exist_ok=True)
        target.mkdir(parents=True, exist_ok=True)
        sentinel = Path('unrelated').absolute()
        sentinel.mkdir(exist_ok=True)
        (sentinel/'file').write_text('safe')
        (root/'.ohm-check-graphs').symlink_to(sentinel)
        (target/'.cargo-resolve-cache-v1').write_text('mine')
        (root/'.ohm-built-registry-ready').write_text('mine')
        cargo('check')
        assert 'Fresh keeper' in cargo('check','-v')
        assert list(sentinel.iterdir()) == [sentinel/'file']
        assert (sentinel/'file').read_text() == 'safe'
        cargo('build')
        assert subprocess.check_output([target/'debug/keeper']).strip() == b'one'
        cargo('build', *neighbor)
        cargo('clean','-p','keeper')
        assert subprocess.check_output([target/'debug/keeper-extra']).strip() == b'neighbor'
        assert 'Fresh keeper-extra' in cargo('build', '-v', *neighbor)
        assert not (target/'debug/keeper').exists()
        assert (target/'.cargo-resolve-cache-v1').read_text() == 'mine'
        assert (root/'.ohm-built-registry-ready').read_text() == 'mine'
        assert (root/'.ohm-check-graphs').is_symlink()
        stamp = src.stat().st_mtime_ns
        src.write_text('fn main(){println!("two");}')
        os.utime(src, ns=(stamp, stamp))
        cargo('build')
        assert subprocess.check_output([target/'debug/keeper']).strip() == b'two'
        src.write_text('fn main(){let _:u8="bad";}')
        os.utime(src, ns=(stamp, stamp))
        assert 'E0308' in cargo('check',ok=False)
        src.write_text('fn main(){println!("one");}')
        print('passed', artifact, build)
    plans = home/'.scint-plans-v1'
    assert list(plans.glob('resolve-*'))
    plans.rename(home/'saved')
    plans.symlink_to(sentinel)
    cargo('check')
    assert list(sentinel.iterdir()) == [sentinel/'file']
    print('redirected plan directory untouched')
PY
