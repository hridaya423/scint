#!/bin/bash
# Check the static `cargo` and `rustc` entry in TOOLCHAIN/shim, its stored answers
# and the libraries that the toolchain's Cargo loads.
# The entry must do what the installed rustup does in every generated case.
# Usage: test-startup.sh TOOLCHAIN [CASES] [SEED]
# Needs Linux x86_64, gcc, strace, python3, stock 1.100.0 and an official rustup.
set -euo pipefail
toolchain=${1:?usage: $0 TOOLCHAIN [CASES] [SEED]}
count=${2:-150} seed=${3:-$((RANDOM + 2))}
root=$(rustup run "$toolchain" rustc --print sysroot)
[[ -e $root/shim ]] || { echo "NOT RUN $toolchain: the command certificate entry is not in this package"; exit 0; }
STOCK_ROOT=$(rustup run "${STOCK:-1.100.0}" rustc --print sysroot)
REAL_RUSTUP=$(realpath "$(command -v rustup)")
version=$("$REAL_RUSTUP" -V 2>/dev/null | cut -d' ' -f2)
WORK=$(mktemp -d "${TMPDIR:-/var/tmp}/scint-startup.XXXXXX")
trap 'chmod -R u+rwX "$WORK"; rm -rf "$WORK"' EXIT
ENTRY=$root/shim/cargo
export STOCK_ROOT REAL_RUSTUP WORK ENTRY
unset "${!RUSTUP_@}" "${!CARGO_@}" "${!SCINT_@}"
failed=0
fail() { echo "FAIL $*"; failed=1; }

real=$root/libexec/cargo
[[ -x $real ]] || real=$root/bin/cargo
libraries=$(readelf -dW "$real" | sed -n 's/.*NEEDED.*\[\(lib\(ssl\|crypto\|z\|curl\|git2\)\.so.*\)\]/\1/p' | tr '\n' ' ')
[[ -z $libraries ]] || fail "Cargo loads $libraries, unlike stock"
[[ -s $root/libexec/answers ]] || fail "no stored answers"
for tool in cargo rustc rustdoc rustup; do
    [[ $root/shim/$tool -ef $ENTRY ]] || fail "shim/$tool is missing or is not the entry"
done
if [[ $failed == 1 ]]; then exit 1; fi

cat >"$WORK/probe.c" <<'C'
#include <stdio.h>
#include <signal.h>
#include <unistd.h>
#include <string.h>
#include <stdlib.h>
#include <fcntl.h>
extern char **environ;
int main(int c,char**v){char b[8192];ssize_t n=readlink("/proc/self/exe",b,sizeof b-1);b[n>0?n:0]=0;printf("exe %s\n",b);
 for(int i=0;i<c;i++)printf("arg %s\n",v[i]);for(char**e=environ;*e;e++)printf("env %s\n",*e);
 printf("cwd %s\n",getcwd(b,sizeof b)?b:"-");struct sigaction s;sigset_t m;sigprocmask(0,0,&m);
 for(int i=1;i<32;i++){if(sigaction(i,0,&s)==0&&s.sa_handler!=SIG_DFL)printf("ignored %d\n",i);if(sigismember(&m,i))printf("blocked %d\n",i);}
 for(int i=0;i<64;i++)if(fcntl(i,F_GETFD)>=0)printf("fd %d %d\n",i,fcntl(i,F_GETFL)&3);
 fprintf(stderr,"child stderr\n");return c>1&&!strcmp(v[c-1],"fail")?7:3;}
C
cat >"$WORK/dup.c" <<'C'
// dup PROGRAM ARG0 VAR ARGS... : run with VAR appended to the environment, even if it is a duplicate
#include <unistd.h>
#include <stdlib.h>
extern char **environ;
int main(int c,char**v){int n=0;while(environ[n])n++;char**e=calloc(n+2,sizeof*e);for(int i=0;i<n;i++)e[i]=environ[i];e[n]=v[3];
 char*prog=v[1];v[3]=v[2];execve(prog,v+3,e);return 99;}
C
for tool in probe dup; do gcc -O1 "$WORK/$tool.c" -o "$WORK/$tool"; done
cat >"$WORK/matrix.py" <<'PYTHON'
"""Compare the entry with real rustup: matrix.py VERSION [COUNT] [SEED]"""
import os, random, shutil, subprocess, sys, json, signal
from concurrent.futures import ThreadPoolExecutor
version, count, seed = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 400, int(sys.argv[3]) if len(sys.argv) > 3 else 1
top, entry = os.environ['WORK'], os.environ['ENTRY']
real = os.environ['REAL_RUSTUP']
work = f'{top}/m/{version}-{seed}-' + os.environ.get('SHARD', '0').split('/')[0]; shutil.rmtree(work, ignore_errors=True); os.makedirs(work)
H = 'x86_64-unknown-linux-gnu'
stock = os.environ['STOCK_ROOT'] + '/lib/rustlib'
names = [f'1.99.0-{H}', f'1.100.0-{H}', f'stable-{H}', f'nightly-2026-01-02-{H}', f'beta-{H}', f'1.98-{H}', 'mine', 'nocargo', 'norustc', 'nobin', 'a.b-c_1', 'scint-v11j', 'stable-mine', '1.100']
pool = work + '/pool'
for n in names:
    t = f'{pool}/{n}'; os.makedirs(t + '/lib/rustlib')
    if n != 'nobin': os.makedirs(t + '/bin')
    for tool in ['cargo', 'rustc']:
        if n != 'nobin' and n != 'no' + tool: shutil.copy2(top + '/probe', f'{t}/bin/{tool}')
    if H in n:
        for f in ['multirust-channel-manifest.toml', 'multirust-config.toml', 'rust-installer-version', 'components']:
            shutil.copy2(f'{stock}/{f}', f'{t}/lib/rustlib/{f}')
        if n.startswith('stable'):
            p = f'{t}/lib/rustlib/multirust-config.toml'
            open(p, 'a').write(''.join(f'\n[[components]]\npkg = "{p_}"\ntarget = "{t_}"\nis_extension = false\n' for p_, t_ in [('clippy-preview', H), ('rustfmt-preview', H), ('rust-std', 'wasm32-unknown-unknown')]))
os.makedirs(work + '/outside/bin'); [shutil.copy2(top + '/probe', f'{work}/outside/bin/{x}') for x in ['cargo', 'rustc']]
shim = work + '/shim'; os.makedirs(shim)
for x in ['cargo', 'rustc']: shutil.copy2(entry, f'{shim}/{x}')

def tc(s): return ('TOML', '[toolchain]\n' + s)
CH = ['stable', '1.100.0', '1.99.0', '1.98', 'mine', 'scint-v11j', 'a.b-c_1', 'nightly-2026-01-02', 'beta']
ODD = ['missing', 'nightly', '1.97.0', 'none', '', '+mine', 'mine/', 'mine//', 'stable/', f'stable-{H}', f'1.100.0-{H}', 'stable-gnu', 'stable-x86_64', 'stable-mine', '1.100', '1.8', '1.0.0', '1.100.0-beta.2', '1.100.0-beta', '1.0100', '1.100.012', '10.1', 'stable-', 'nightly-2026-01-02-', 'nightly-2026-1-02', 'nocargo', 'norustc', 'nobin', 'loop', 'gone', '..', '.', 'sub/mine', 'back\\slash', 'my name', 'mïne', 'Stable', 'STABLE', f'stable-aarch64-unknown-linux-gnu', f'nightly-2026-01-02-{H}']
PATHS = ['@/outside', '@/outside/', '@/pool/mine', '@/pool/nobin', '@/missing', '@//outside', '@/./outside', '@/pool/../outside', '/']
FILES = [None] * 6 + CH + [c + '\n' for c in CH] + ['  mine \n', 'mine\r\n', '\tmine', 'mine\n\n', '\n', '', '\nmine', '# c', 'mïne\n', 'mine # c'] + ODD + PATHS + [
 tc(f'channel = "{c}"\n') for c in CH + ODD] + [tc(f'path = "{p}"\n') for p in PATHS] + [
 tc('channel = "mine"'), tc("channel = 'mine'\n"), tc('channel="mine" # note\n'), tc('channel = "mi\\u006ee"\n'), tc('channel = """mine"""\n'), tc('channel = mine\n'), tc('channel = 5\n'),
 tc('channel = "stable"\ncomponents = ["clippy", "rustfmt"]\n'), tc('channel = "stable"\ncomponents = [\n  "clippy", # x\n  "rustc",\n]\nprofile = "minimal"\n'),
 tc('channel = "1.100.0"\ncomponents = ["clippy"]\n'), tc('channel = "1.100.0"\ncomponents = ["rust-src", "cargo"]\n'), tc('channel = "1.100.0"\ncomponents = ["nonsense"]\n'), tc('channel = "stable"\ncomponents = ["clippy-preview"]\n'),
 tc('channel = "stable"\ntargets = ["wasm32-unknown-unknown"]\n'), tc(f'channel = "1.100.0"\ntargets = ["{H}"]\n'), tc('channel = "1.100.0"\ntargets = ["wasm32-unknown-unknown"]\n'), tc('channel = "mine"\ncomponents = ["clippy"]\ntargets = ["x"]\n'),
 tc('channel = "stable"\ncomponents = []\ntargets = []\n'), tc('components = ["rustc"]\n'), tc('components = ["clippy"]\n'), tc(f'targets = ["{H}"]\n'), tc('profile = "minimal"\n'), tc('channel = "mine"\nprofile = "bogus"\n'), tc('channel = "stable"\nprofile = "bogus"\n'), tc('channel = "stable"\nprofile = "default"\n'),
 tc('channel = "mine"\npath = "@/outside"\n'), tc('path = "@/outside"\nprofile = "minimal"\n'), tc('path = "@/outside"\ncomponents = []\n'), tc('path = "relative"\n'), tc('channel = "mine"\nextra = 1\n'), tc('channel = "mine"\nextra = "x"\n'), tc('channel = "mine"\nchannel = "stable"\n'),
 tc(''), tc('channel = "mine"\n[other]\nx = "y"\n'), tc('channel = "mine"\n[toolchain]\n'), ('TOML', 'channel = "mine"\n[x]\n'), ('TOML', 'toolchain.channel = "mine"\n\n'), ('TOML', 'toolchain = { channel = "mine" }\n\n'), ('TOML', '\n# hello\n[toolchain] # t\n  channel = "mine"\n\n'), ('TOML', '[ toolchain ]\nchannel = "mine"\n'), ('TOML', '["toolchain"]\n"channel" = "mine"\n'), ('TOML', '[[toolchain]]\nchannel = "mine"\n'), ('TOML', '[toolchain]\r\nchannel = "mine"\r\n'), ('TOML', '\ufeff[toolchain]\nchannel = "mine"\n'), ('TOML', '[toolchain]'), ('TOML', '[toolchain]\nchannel = "mine" components = []\n'), ('TOML', '[toolchain]\ncomponents = ["a" "b"]\n'), ('TOML', '[toolchain]\nchannel = "stable"\ncomponents = ["rustc",,]\n'), ('TOML', '[toolchain]\nchannel = "mine"\x01\n'),
 ('BIN', b'mine\xff\n'), ('DIR', None), ('LINK', 'mine'), ('DANGLE', None), ('SECRET', 'mine')]
ENVTC = [None] * 30 + CH + ODD + PATHS
ARGTC = [None] * 30 + CH + ODD + PATHS
SET = lambda d, extra='': f'version = "12"\n' + (f'default_toolchain = "{d}"\n' if d is not None else '') + 'profile = "minimal"\n' + extra + '\n[overrides]\n'
SETTINGS = [SET(f'1.99.0-{H}')] * 12 + [SET(f'stable-{H}')] * 4 + [SET('mine')] * 4 + [SET('stable'), SET('1.100.0'), SET('missing'), SET(None), SET(''), SET('nocargo'), SET('gone'), SET(f'nightly-{H}'), SET('@/outside'),
 SET('mine', 'auto_install = "disable"\n'), SET(f'nightly-{H}', 'auto_install = "disable"\n'), SET('mine', 'auto_install = "bogus"\n'), SET('mine', 'auto_self_update = "disable"\n'), SET('mine', 'auto_self_update = "enable"\n'), SET('mine', 'auto_self_update = "check-only"\n'), SET('mine', 'auto_self_update = "x"\n'),
 SET('mine', f'default_host_triple = "{H}"\n'), SET('stable', f'default_host_tuple = "{H}"\n'), SET('stable', 'default_host_triple = "aarch64-unknown-linux-gnu"\n'), SET('stable', 'default_host_triple = "bogus"\n'), SET('mine', f'default_host_triple = "{H}"\ndefault_host_tuple = "{H}"\n'),
 SET('mine', 'unknown = "x"\n'), SET('mine', 'pgp_keys = "x"\n'), SET('mine').replace('"12"', '"2"'), SET('mine').replace('"12"', '"13"'), SET('mine').replace('version = "12"\n', ''), SET('mine').replace('minimal', 'bogus'), SET('mine').replace('[overrides]', ''), 'garbage', '', None]
OVER = [None] * 12 + [(w, c) for w in ['cwd', 'parent', 'top', 'root', 'other'] for c in ['mine', f'stable-{H}', 'stable', 'missing', '@/outside', 'none', 'nobin', f'1.98-{H}']]
EXTRA = [{}] * 25 + [{'RUST_RECURSION_COUNT': v} for v in ['', '0', '1', '8', '9', '10', '19', '20', '21', '99', '100', '007', '+3', '-1', 'x', ' 1', '4294967295', '4294967296']] + [
 {'RUSTUP_AUTO_INSTALL': v} for v in ['', '0', '1', 'no']] + [{'LD_LIBRARY_PATH': v} for v in ['', '/usr/lib', '@/pool/mine/lib', '/a:@/pool/mine/lib/:/b', '@/pool//mine/./lib', ':', 'x:', '@/case/rustup/toolchains/mine/lib']] + [
 {'RUSTUP_LOG': 'debug'}, {'RUSTUP_LOG': ''}, {'RUSTUP_FORCE_ARG0': 'rustc'}, {'RUSTUP_FORCE_ARG0': ''}, {'RUSTUP_FORCE_ARG0': 'rustup'}, {'RUSTUP_IO_THREADS': '0'}, {'RUSTUP_IO_THREADS': '2'}, {'RUSTUP_TOOLCHAIN_SOURCE': 'cli'}, {'RUSTUP_DIST_ROOT': 'http://127.0.0.1:1/dist'}, {'RUSTUP_TERM_COLOR': 'always'}, {'RUSTUP_OVERRIDE_HOST_TUPLE': 'aarch64-unknown-linux-gnu'}, {'RUSTUP_OVERRIDE_UNIX_FALLBACK_SETTINGS': '@/fallback.toml'}, {'RUSTUP_VERSION': '1'},
 {'RUSTUP_TOOLCHAIN': b'mi\xffne'}, {'OTHER': b'\xff\xfe'}, {'A B': 'c'}, {'Z': '', 'z': 'x=y', 'PATHX': '1', 'PATH_': '2'}, {'RUSTFLAGS': '-g', 'CARGO_TERM_COLOR': 'never'}, {'RUSTC': '/x'}, {'RUST_BACKTRACE': '1'}]
HOMES = ['both'] * 14 + ['home', 'relative', 'slash', 'slashhome', 'nohome', 'emptyhome', 'colon', 'missing', 'init', 'nohashes', 'space', 'rootless']
PATHV = ['usual'] * 12 + ['nobin', 'slash', 'dots', 'after', 'twice', 'emptyparts', 'other', 'wrapper', 'relative']
CWD = ['deep'] * 12 + ['top', 'link', 'removed', 'root']
FDS = ['open'] * 20 + ['stdin', 'stdout', 'stderr', 'pipe', 'mask', 'dup1', 'dup2']
ARGS = [[], ['-V'], ['build', '--release'], ['a', '+mine'], ['', 'b'], [b'\xff\xfe'], ['--print', 'cfg'], ['fail'], ['x' * 5000]]
rng = random.Random(seed)
DIMS = dict(tool=['cargo', 'rustc'], args=ARGS, arg=ARGTC, env=ENVTC, file=FILES, name=['plain', 'toml', 'toml', 'both'], level=[0, 0, 1, 2], settings=SETTINGS, over=OVER, extra=EXTRA, homes=HOMES, path=PATHV, cwd=CWD, fds=FDS)
BASE = dict(tool='cargo', args=['-V'], arg=None, env=None, file=None, name='toml', level=0, settings=SETTINGS[0], over=None, extra={}, homes='both', path='usual', cwd='deep', fds='open')
cases = [BASE]  # finds and records which rustup this is
if seed == 1:
    for k, vs in DIMS.items():
        seen = []
        for v in vs:
            if v in seen: continue
            seen.append(v)
            if k == 'file':
                cases += [dict(BASE, file=v, name=n, level=l) for n, l in [('plain', 0), ('toml', 1)]]
            elif k in ('extra', 'env', 'arg'):
                cases += [dict(BASE, tool='rustc', **{k: v})]
            else: cases += [dict(BASE, **{k: v})]
    for f in [x for x in FILES if isinstance(x, tuple) and x[0] == 'TOML' and ('components' in x[1] or 'targets' in x[1])]:
        cases += [dict(BASE, file=f, extra={'RUSTUP_AUTO_INSTALL': '1'})]
cases += [{k: rng.choice(v) for k, v in DIMS.items()} for _ in range(count)]
# No shell could find rustup through a relative PATH from a deleted directory.
cases = [c for c in cases if (c['path'], c['cwd']) != ('relative', 'removed')]

def case_dir(i, c):
    d = f'{work}/c{i}/case'
    for r, ds, _ in os.walk(f'{work}/c{i}'):
        os.chmod(r, 0o755)
    shutil.rmtree(f'{work}/c{i}', ignore_errors=True)
    home = {'space': d + '/my home', 'colon': d + '/a:b'}.get(c['homes'], d)
    cargo, rustup = home + '/cargo', home + '/rustup'
    if c['homes'] == 'home': cargo, rustup = home + '/.cargo', home + '/.rustup'
    os.makedirs(cargo + '/bin'); os.makedirs(rustup + '/toolchains'); 
    if c['homes'] != 'nohashes': os.makedirs(rustup + '/update-hashes')
    os.makedirs(cargo + '/.scint')
    fill = lambda s: s.replace('@/case', d).replace('@', work) if isinstance(s, str) else s
    for x in ['rustup', 'cargo', 'rustc']: os.symlink(real, f'{cargo}/bin/{x}')
    if c['homes'] == 'init': open(cargo + '/bin/rustup-init', 'w')
    for n in names: os.symlink(f'{pool}/{n}', f'{rustup}/toolchains/{n}')
    os.symlink('loop', rustup + '/toolchains/loop'); os.symlink('/nonexistent', rustup + '/toolchains/gone')
    levels = [d + '/p/q/r', d + '/p/q', d + '/p']; os.makedirs(levels[0]); os.symlink(levels[0], d + '/link')
    at = levels[c['level']]
    f = c['file']
    if f is not None:
        kind, text = f if isinstance(f, tuple) else ('TEXT', f)
        for n in {'plain': ['rust-toolchain'], 'toml': ['rust-toolchain.toml'], 'both': ['rust-toolchain', 'rust-toolchain.toml']}[c['name']]:
            p = f'{at}/{n}'
            if kind == 'DIR': os.mkdir(p)
            elif kind == 'DANGLE': os.symlink('nowhere', p)
            elif kind == 'LINK': open(p + '.real', 'w').write(text); os.symlink(n + '.real', p)
            elif kind == 'BIN': open(p, 'wb').write(text)
            else: open(p, 'w', newline='').write(fill(text))
            if kind == 'SECRET': os.chmod(p, 0)
    s = c['settings']
    if s is not None:
        s = fill(s)
        if c['over']:
            where = {'cwd': levels[0], 'parent': levels[1], 'top': d, 'root': '/', 'other': '/other'}[c['over'][0]]
            s += f'"{where}" = "{fill(c["over"][1])}"\n"/unrelated" = "mine"\n'
        open(rustup + '/settings.toml', 'w').write(s)
    env = {'LANG': 'C.UTF-8', 'TERM': 'xterm', 'RUSTUP_DIST_SERVER': 'http://127.0.0.1:1', 'HOME': home}
    h = c['homes']
    if h != 'home': env.update(CARGO_HOME=cargo, RUSTUP_HOME=rustup)
    if h == 'relative': env.update(RUSTUP_HOME='../../../rustup')
    if h == 'slash': env.update(CARGO_HOME=cargo + '/', RUSTUP_HOME=rustup + '/')
    if h == 'slashhome': os.rename(cargo, home + '/.cargo'); os.rename(rustup, home + '/.rustup'); env.pop('CARGO_HOME'); env.pop('RUSTUP_HOME'); env['HOME'] += '/'; cargo = home + '/.cargo'
    if h == 'nohome': env.pop('HOME')
    if h == 'emptyhome': env['HOME'] = ''
    if h == 'missing': env['RUSTUP_HOME'] = d + '/none'
    if h == 'rootless': env['HOME'] = '/nonexistent'
    cb = cargo + '/bin'
    env['PATH'] = {'usual': f'{shim}:{cb}:/usr/bin:/bin', 'nobin': f'{shim}:{d}/elsewhere:/usr/bin', 'slash': f'{shim}:{cb}/:/usr/bin', 'dots': f'{shim}:{cargo}/./bin//:/usr/bin', 'after': f'/usr/bin:{shim}:/bin:{cb}', 'twice': f'{shim}:{shim}:{cb}:{cb}', 'emptyparts': f'{shim}::{cb}:', 'other': f'{shim}:{work}/outside/bin:{cb}', 'wrapper': f'{shim}:{d}/wrap:{cb}', 'relative': f'{shim}:{os.path.relpath(cb, {"deep": levels[0], "link": levels[0], "root": "/"}.get(c["cwd"], d))}:/usr/bin'}[c['path']]
    if c['path'] == 'nobin': os.symlink(cb, d + '/elsewhere')
    if h == 'colon': env['PATH'] = f'{shim}:{d}/plain:/usr/bin'; os.symlink(cb, d + '/plain')
    if c['path'] == 'wrapper':
        os.mkdir(d + '/wrap')
        for x in ['cargo', 'rustc']:
            open(f'{d}/wrap/{x}', 'w').write(f'#!/bin/sh\necho wrapper "$@"\nexec {cb}/{x} "$@"\n'); os.chmod(f'{d}/wrap/{x}', 0o755)
    if c['env'] is not None: env['RUSTUP_TOOLCHAIN'] = fill(c['env'])
    env.update({k: fill(v) for k, v in c['extra'].items()})
    cwd = {'deep': levels[0], 'top': d, 'link': d + '/link', 'removed': d + '/gone', 'root': '/'}[c['cwd']]
    if c['cwd'] == 'removed': os.mkdir(cwd)
    return d, env, cwd, cargo

def run(i, c, which, trace=False):
    d, env, cwd, cargo = case_dir(i, c)
    if i and os.path.exists(work + '/verified'): shutil.copy(work + '/verified', cargo + '/.scint/rustup')
    tool = c['tool']
    if trace: env['SCINT_ENTRY_TRACE'] = '1'
    exe = f'{shim}/{tool}'
    if which == 'real':
        exe = f'{cargo}/bin/{tool}' if c['homes'] == 'colon' else {'other': f'{work}/outside/bin/{tool}', 'wrapper': f'{d}/wrap/{tool}'}.get(c['path'], f'{cargo}/bin/{tool}')
    args = ([] if c['arg'] is None else ['+' + c['arg'].replace('@', work)]) + c['args']
    argv = [tool] + args
    fds = c['fds']
    if fds.startswith('dup'):
        argv = ['dup', exe, tool, {'dup1': 'PATH=/dup', 'dup2': 'novalue'}[fds]] + args; exe = top + '/dup'
    def before():
        if fds in ('stdin', 'stdout', 'stderr'): os.close(['stdin', 'stdout', 'stderr'].index(fds))
        if fds == 'pipe': signal.signal(signal.SIGPIPE, signal.SIG_IGN); signal.signal(signal.SIGINT, signal.SIG_IGN)
        if fds == 'mask': signal.pthread_sigmask(signal.SIG_BLOCK, [signal.SIGUSR1])
        if c['cwd'] == 'removed': os.rmdir(cwd)
    p = subprocess.Popen(argv, executable=exe, env=env, cwd=cwd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, preexec_fn=before, restore_signals=True)
    out, err = p.communicate(timeout=120)
    tree = []
    for r, ds, fs in os.walk(d):
        for f in sorted(ds + fs):
            q = os.path.join(r, f)
            if '/.scint' in q: continue
            tree.append((q, os.readlink(q) if os.path.islink(q) else open(q, 'rb').read() if os.path.isfile(q) and os.access(q, os.R_OK) else ''))
    if i == 0 and which == 'entry': shutil.copy(cargo + '/.scint/rustup', work + '/verified')
    return p.returncode, out, err, sorted(tree, key=str)

import re
def clean(r):  # process numbers, durations and temporary names differ between any two runs
    return r[0], r[1], re.sub(rb'\(\d+\) panicked', b'panicked', re.sub(rb'[a-z0-9_]{16}_file|\x1b\[2m.*?\x1b\[0m|\d{4}-\d\d-\d\dT[\d:.]+Z|\d+(\.\d+)?(ms|s)\b', b'', r[2])), r[3]
def one(i):
    c = cases[i]
    try:
        t = run(i, c, 'entry', True); b = clean(run(i, c, 'real'))
        a = clean((t[0], t[1].replace(b'env SCINT_ENTRY_TRACE=1\n', b''), t[2].replace(b'selected\n', b''), t[3]))
        shutil.rmtree(f'{work}/c{i}', ignore_errors=True)
        return i, a == b, b'selected\n' in t[2], a, b
    except Exception as e:
        return i, False, False, repr(e), None
shard, shards = map(int, os.environ.get('SHARD', '0/1').split('/'))
one(0)
bad = fast = ran = 0; slow = []
with ThreadPoolExecutor(int(os.environ.get('JOBS', '3'))) as ex:
    for i, ok, sel, a, b in ex.map(one, range(shard, len(cases), shards)):
        fast += sel
        child = b is not None and b[1].startswith(b'exe ')
        ran += child
        if child and not sel: slow.append(i)
        if not ok:
            bad += 1
            if bad <= int(os.environ.get('SHOW', '4')):
                print('DIFF', version, i, cases[i]); 
                if b is None: print(a)
                else:
                    for name, x, y in zip(['code', 'out', 'err', 'tree'], a, b):
                        if x != y:
                            if isinstance(x, bytes): x, y = [set(z.split(b'\n')) for z in (x, y)]
                            elif isinstance(x, list): x, y = set(x), set(y)
                            if isinstance(x, set): print(' ', name, 'entry only', str(x - y)[:600], '| real only', str(y - x)[:600], '' if x != y else 'ORDER')
                            else: print(' ', name, x, y)
print(f'{version} seed {seed}: {len(range(shard, len(cases), shards))} cases, {bad} differ, rustup started a program in {ran}, entry chose it itself in {fast}, left {len(slow)} to rustup')
if os.environ.get('SLOW'):
    for i in slow: print('left', {k: v for k, v in cases[i].items() if v != BASE[k]})
sys.exit(bad > 0)
PYTHON
cat >"$WORK/answers.py" <<'PYTHON'
"""answers-test.py ENTRY RUSTUP TOOLCHAIN STOCK: stored answers against the real programs."""
import os, shutil, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor
entry, rustup, dist, stock = map(os.path.realpath, sys.argv[1:5])
work = os.environ['WORK'] + '/answers'; shutil.rmtree(work, ignore_errors=True); os.makedirs(work)
tc = work + '/real'; subprocess.run(['cp', '-a', '--reflink=auto', dist, tc], check=True)
def place():  # as an installer does, after everything else
    time.sleep(0.02); shutil.copy(dist + '/libexec/answers', tc + '/a.new'); os.rename(tc + '/a.new', tc + '/libexec/answers')
place()
ch, rh, shim = work + '/ch', work + '/rh', work + '/shim'
os.makedirs(ch + '/bin'); os.makedirs(rh + '/toolchains'); os.makedirs(rh + '/update-hashes'); os.makedirs(shim); os.makedirs(work + '/p/q')
for x in ['cargo', 'rustc', 'rustup']: os.symlink(rustup, f'{ch}/bin/{x}')
for x in ['cargo', 'rustc']: shutil.copy2(entry, f'{shim}/{x}')
os.symlink(tc, rh + '/toolchains/scint'); os.symlink(stock, rh + '/toolchains/stock')
open(rh + '/settings.toml', 'w').write('version = "12"\ndefault_toolchain = "scint"\n\n[overrides]\n')
base = {'HOME': work, 'CARGO_HOME': ch, 'RUSTUP_HOME': rh, 'TERM': 'xterm'}
count = [0]
def run(front, argv, env, cwd, out, log):
    e = dict(base, **env); e['PATH'] = f'{shim}:{ch}/bin:/usr/bin:/bin'
    exe = (shim if front else ch + '/bin') + '/' + argv[0]
    trace = ['strace', '-f', '-qq', '-e', 'trace=execve', '-o', log] if log else []
    # env -i keeps strace itself away from LD_ variables.
    cmd = trace + ['env', '-i', *[k + '=' + v for k, v in e.items()], exe, *argv[1:]]
    kw = dict(cwd=cwd, stdin=subprocess.DEVNULL, stderr=subprocess.PIPE)
    if out == 'pipe': p = subprocess.run(cmd, stdout=subprocess.PIPE, **kw); return p.returncode, p.stdout, p.stderr
    if out == 'full':
        with open('/dev/full', 'wb') as f: p = subprocess.run(cmd, stdout=f, **kw); return p.returncode, b'', p.stderr
    r, w = os.pipe(); os.close(r); p = subprocess.run(cmd, stdout=w, **kw); os.close(w); return p.returncode, b'', p.stderr
def case(name, argv, hit, env={}, cwd=work + '/p/q', out='pipe'):
    count[0] += 1; log = f'{work}/log{count[0]}'
    a, b = run(True, argv, env, cwd, out, log), run(False, argv, env, cwd, out, None)
    execs = sum('= 0' in l and 'execve' in l for l in open(log)) - 1
    import re
    strip = lambda r: (r[0], r[1], re.sub(rb"\(\d+\) panicked|(?s:stack backtrace:.*)", b'', r[2]))
    ok = strip(a) == strip(b) and (hit is None or (execs == 1) == hit)
    if not ok: print('FAIL', name, argv, 'programs', execs, a, b)
    return ok
A = [['cargo', '-V'], ['cargo', '--version'], *[['rustc', *a.split()] for a in ['-V', '--version', '-vV', '-Vv', '-v -V', '--version --verbose', '--print sysroot', '--print=sysroot', '--print cfg', '--print=cfg', '--print host-tuple', '--print target-libdir', '--print target-list', '--print cfg --target x86_64-unknown-linux-gnu', '--print=target-libdir --target=x86_64-unknown-linux-gnu']]]
B = [['cargo', '-vV'], ['cargo', '-V', 'x'], ['cargo'], ['cargo', '-Q'], ['rustc', '-V', '-O'], ['rustc', '-V', ''], ['rustc', '--print'], ['rustc', '--print', 'cfg', '-O'], ['rustc', '--print', 'cfg', '-Ctarget-cpu=native'], ['rustc', '--print', 'cfg', '--print', 'sysroot'], ['rustc', '--print', 'bogus'], ['rustc', '--print', 'cfg', '--target', 'bogus'], ['rustc', '-vV', '-vV'], ['rustc', 'x.rs']]
todo = [('plain', a, True) for a in A] + [('plus', [a[0], '+scint', *a[1:]], True) for a in A[:6]] + [('stock', [a[0], '+stock', *a[1:]], False) for a in A[:6]] + [('other', a, False) for a in B]
short = [A[0], A[4], A[8], A[10]]
for v in ['HOME', 'TERM', 'TERM_PROGRAM', 'COLORTERM', 'NO_COLOR', 'CLICOLOR', 'CLICOLOR_FORCE', 'FORCE_HYPERLINK', 'KONSOLE_VERSION', 'VTE_VERSION', 'WT_SESSION', 'DOMTERM', 'RUST_BACKTRACE', 'SCINT_SHARED_CACHE', 'CI', 'RUSTFLAGS', 'CARGO_TERM_COLOR', 'CARGO_BUILD_TARGET', 'OTHER', 'RUSTC_WRAPPER', 'RUSTC', 'CARGO_TERM_VERBOSE', 'CARGO_TERM_QUIET']:
    for x in ['1', 'always', '']: todo += [(f'env {v}={x}', a, True, {v: x}) for a in short]
for v in ['RUSTC_BOOTSTRAP', 'RUSTC_OVERRIDE_VERSION_STRING']:
    todo += [(f'env {v}', a, None, {v: x}) for a in short for x in ['1', '-1', '1.2.3']]
todo += [('both variables', A[4], False, {'RUSTC_BOOTSTRAP': '1', 'RUSTC_OVERRIDE_VERSION_STRING': '1.2.3'})]
for v, x in [('RUSTC_LOG', 'debug'), ('RUSTC_LOG', 'info'), ('RUST_MIN_STACK', 'x'), ('LLVM_OVERRIDE_PRODUCER', 'x')]: todo += [(f'env {v}', a, False, {v: x}) for a in short[1:]]
for v, x in [('CARGO_MAKEFLAGS', '--jobserver-auth=98,99'), ('MAKEFLAGS', '--jobserver-auth=98,99')]: todo += [(f'env {v}', a, a[0] == 'rustc' and '--print' not in a, {v: x}) for a in short]
for v, x in [('CARGO_LOG', 'info'), ('OPENSSL_CONF', '/nonexistent'), ('__CARGO_TEST_CHANNEL_OVERRIDE_DO_NOT_USE_THIS', 'nightly')]: todo += [(f'env {v}', A[0], False, {v: x})]
for x, hit in [('', None), ('/usr/lib', True), (rh + '/toolchains/scint/lib', True), ('/usr/lib:' + rh + '/toolchains/scint/lib', False)]: todo += [('library path', a, hit, {'LD_LIBRARY_PATH': x}) for a in short]
todo += [('preload', a, False, {'LD_PRELOAD': '/usr/lib/x86_64-linux-gnu/libm.so.6'}) for a in short] + [('tunables', a, False, {'GLIBC_TUNABLES': 'glibc.malloc.check=0'}) for a in short] + [('malloc', a, False, {'MALLOC_CONF': 'x:y'}) for a in short]
todo += [(o, a, False, {}, work, o) for a in short for o in ['full', 'broken']]
for name in ['old', 'both', 'new']:
    os.makedirs(f'{work}/{name}/.cargo/'); os.makedirs(f'{work}/{name}/sub/sub')
    for f in {'old': ['config'], 'both': ['config', 'config.toml'], 'new': ['config.toml']}[name]: open(f'{work}/{name}/.cargo/{f}', 'w').write('garbage[' if name == 'new' else '')
    todo += [('config ' + name, a, name == 'new' or a[0] == 'rustc', {}, f'{work}/{name}/sub/sub') for a in short]
with ThreadPoolExecutor(6) as ex: good = list(ex.map(lambda t: case(*t), todo))
def changed(name, change, undo, tools=('cargo', 'rustc')):
    change(); r = [case(name, a, not a[0] in tools) for a in short]; undo(); place(); return r + [case(name + ', repaired', a, True) for a in short]
def patch(path, find, put):  # same size and same modification time
    def go(f, p):
        s = os.stat(path); d = open(path, 'rb').read(); assert f in d and len(f) == len(p), path
        open(path + '.n', 'wb').write(d.replace(f, p)); os.chmod(path + '.n', s.st_mode); os.rename(path + '.n', path) if name_ == 'replaced' else (open(path, 'r+b').write(d.replace(f, p)), os.unlink(path + '.n')); os.utime(path, ns=(s.st_atime_ns, s.st_mtime_ns))
    return (lambda: go(find, put)), (lambda: go(put, find))
import glob
driver, llvm = glob.glob(tc + '/lib/librustc_driver-*')[0], glob.glob(tc + '/lib/libLLVM.so.*')[0]
commit = subprocess.run([tc + '/bin/rustc', '-vV'], stdout=subprocess.PIPE).stdout.split(b'commit-hash: ')[1][:40]
cargo_commit = subprocess.run([tc + '/bin/cargo', '-V'], stdout=subprocess.PIPE).stdout.split(b'(')[1][:9]
for name_ in ['in place', 'replaced']:
    good += changed('driver edited ' + name_, *patch(driver, commit, b'f' * 40), ('rustc',))
    good += changed('cargo edited ' + name_, *patch(tc + '/bin/cargo', cargo_commit, b'f' * 9), ('cargo',))
def away(p): return (lambda: os.rename(p, p + '.x')), (lambda: os.rename(p + '.x', p))
good += changed('driver missing', *away(driver), ('rustc',)); good += changed('LLVM missing', *away(llvm), ('rustc',))
def flip():
    d = bytearray(open(tc + '/libexec/answers', 'rb').read()); d[-5] ^= 1; open(tc + '/libexec/answers', 'wb').write(d)
good += changed('answers damaged', flip, lambda: None); good += changed('answers cut', lambda: os.truncate(tc + '/libexec/answers', 200), lambda: None)
good += changed('answers missing', lambda: os.unlink(tc + '/libexec/answers'), lambda: None)
os.rename(tc, work + '/moved'); os.unlink(rh + '/toolchains/scint'); os.symlink(work + '/moved', rh + '/toolchains/scint')
good += [case('moved toolchain', a, True) for a in A]
print(len(good), 'cases,', good.count(False), 'failed'); shutil.rmtree(work + '/moved'); sys.exit(not all(good))
PYTHON

# A whole project, with one entry in PATH and with two.
project() {
    export RUSTUP_HOME=$WORK/p/rustup CARGO_HOME=$WORK/p/cargo SCINT_SHARED_CACHE=0 CARGO_NET_OFFLINE=true
    mkdir -p "$RUSTUP_HOME/toolchains" "$CARGO_HOME/bin" "$WORK/p/new/src"
    cp "$REAL_RUSTUP" "$CARGO_HOME/bin/rustup"
    for tool in cargo rustc rustdoc rustfmt cargo-fmt cargo-clippy clippy-driver; do ln -s rustup "$CARGO_HOME/bin/$tool"; done
    ln -s "$root" "$RUSTUP_HOME/toolchains/ours"
    ln -s "$STOCK_ROOT" "$RUSTUP_HOME/toolchains/stock"
    mkdir "$WORK/p/second"; cp -r "$root/shim" "$WORK/p/second/shim"
    cd "$WORK/p"
    printf '[workspace]\n[package]\nname = "p"\nversion = "0.1.0"\nedition = "2024"\n' >new/Cargo.toml
    echo 'fn main() { for (k, v) in std::env::vars() { println!("cargo:warning={k}={v}") } }' >new/build.rs
    printf '/// ```\n/// assert!(p::f());\n/// ```\npub fn f() -> bool { true }\n' >new/src/lib.rs
    sleep 2.1
    local plain=$CARGO_HOME/bin:/usr/bin:/bin name front
    for name in stock ours; do
        everything "$plain" $name >"$name.rustup"
        for front in "$root/shim" "$root/shim:$WORK/p/second/shim" "$WORK/p/second/shim:$root/shim:$WORK/p/second/shim"; do
            everything "$front:$plain" $name >"$name.entry"
            diff "$name.rustup" "$name.entry" | cut -c1-300 | sed -n '/^>/p;1,8p' | head -30 || true
            cmp -s "$name.rustup" "$name.entry" || return 1
        done
    done
    local status=0
    PATH=$root/shim:$WORK/p/second/shim /usr/bin/timeout 5 "$root/shim/cargo" build 2>/dev/null || status=$?
    [[ $status == 127 ]]
}
everything() {
    rm -rf app
    cp -r new app
    (
        cd app
        export PATH=$1
        for command in "cargo +$2 build -v" "cargo +$2 build -v" "cargo +$2 doc -v" "cargo +$2 test --doc" \
            "cargo +$2 metadata --format-version 1" "cargo +$2 nonesuch" "rustup which rustc --toolchain $2" \
            "rustup show" "rustdoc +$2 -V" "rustup nonesuch"; do
            echo "# $command"
            /usr/bin/timeout 60 $command 2>&1 || echo "= $?"
        done
        echo 'broken' >>src/lib.rs
        /usr/bin/timeout 60 cargo "+$2" build 2>&1 || echo "= $?"
    ) | sed -E 's/[0-9.]+m?s\b/T/g' | grep -v 'p@0.1.0: \(PATH\|_\)='
}
(project) >"$WORK/project.log" 2>&1 & project=$!
JOBS=4 python3 "$WORK/matrix.py" "$version" "$count" "$seed" >"$WORK/matrix.log" 2>&1 & matrix=$!
python3 "$WORK/answers.py" "$ENTRY" "$REAL_RUSTUP" "$root" "$STOCK_ROOT" >"$WORK/answers.log" 2>&1 & answers=$!
for part in project matrix answers; do
    wait "${!part}" || fail "$part"
    cut -c1-600 "$WORK/$part.log"
done
[[ $failed == 0 ]] && echo "startup: every part passed"
exit $failed
