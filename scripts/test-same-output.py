#!/usr/bin/env python3
"""One output for every thread count: builds each project again and again in one folder and compares every file.
The crate hash is part of the bytes of each .rlib and .rmeta, so equal bytes mean an equal hash.

test-same-output.py TOOLCHAIN PROJECT_DIR...    environment, with defaults:
  MODES=check,dev,release   also clippy, doc
  COUNTS=1,2,8,16           front-end threads, fixed for the whole build
  REPEATS=1                 builds per count; use 10 before a release
  LOADED=2                  builds with Cargo's own choice of threads, beside busy loops on every core
  JOBS=2,8,8,16,16          one build each with -jN; a count given twice also shows changes from run to run
  CRATES=tokio/full,clap/derive   crates with a feature for one more project, made here; empty for none
  STOCK=1.100.0             control: as many builds with this toolchain; empty for none
  WORK=/tmp/same-output     PARALLEL=2 (project and mode pairs at once)
Stores and incremental state are off, so every build compiles everything. Exit 1 if one of ours differs, 2 if nothing was compared
or a build failed. A file that stock itself does not reproduce is listed but not counted."""
import collections, concurrent.futures as cf, hashlib, os, re, shutil, signal, subprocess as sp, sys
env = os.environ.get
TC, *PROJECTS = sys.argv[1:] or sys.exit(__doc__)
MODES = env('MODES', 'check,dev,release').split(',')
COUNTS = [int(n) for n in env('COUNTS', '1,2,8,16').split(',') if n]
REPEATS, LOADED = int(env('REPEATS', '1')), int(env('LOADED', '2'))
JOBS = [n for n in env('JOBS', '2,8,8,16,16').split(',') if n]
CRATES = [c for c in env('CRATES', 'tokio/full,clap/derive').split(',') if c]
STOCK, WORK = env('STOCK', '1.100.0'), env('WORK', '/tmp/same-output')
COMMAND = {'check': ['check'], 'dev': ['build'], 'release': ['build', '--release'], 'clippy': ['clippy'], 'doc': ['doc']}
KEPT = re.compile(r'\.(rlib|rmeta|so|a|html|js)$')

def files(target):
    found = {}
    for folder, dirs, names in os.walk(target):
        dirs[:] = [d for d in dirs if d not in ('incremental', 'fingerprint', '.fingerprint')]
        for name in names:
            path = os.path.join(folder, name)
            if os.path.islink(path): continue
            if KEPT.search(name) or ('.' not in name and os.access(path, os.X_OK)):
                with open(path, 'rb') as file: found[os.path.relpath(path, target)] = hashlib.sha256(file.read()).hexdigest()
    return found

def builds(ours):
    plan = []
    if ours:
        plan += [(f'{n} threads', {'SCINT_FRONTEND_THREADS': str(n)}, [], False) for _ in range(REPEATS) for n in COUNTS]
        plan += [('own choice, busy machine', {}, [], True)] * LOADED
    plan += [(f'-j{n}', {}, [f'-j{n}'], False) for n in JOBS]
    if not ours: plan += [('default', {}, [], False), ('default, busy machine', {}, [], True)]
    return plan

def compare(toolchain, project, mode):
    name = os.path.basename(os.path.normpath(project))
    folder = f'{WORK}/{toolchain}-{name}-{mode}'
    shutil.rmtree(folder, ignore_errors=True)
    shutil.copytree(project, folder, symlinks=True, ignore=shutil.ignore_patterns('target', '.git'))
    seen = collections.defaultdict(lambda: collections.defaultdict(list))
    plan = builds(toolchain == TC)
    for number, (label, extra, args, busy) in enumerate(plan):
        shutil.rmtree(folder + '/target', ignore_errors=True)
        loops = [sp.Popen([sys.executable, '-c', 'while True: pass']) for _ in range(os.cpu_count() if busy else 0)]
        try:
            ran = sp.run(['cargo', '+' + toolchain, *COMMAND[mode], '--locked', *args], cwd=folder, capture_output=True, text=True,
                         env={**os.environ, 'CARGO_TARGET_DIR': folder + '/target', 'CARGO_INCREMENTAL': '0', 'SCINT_ACTION_CACHE': '0',
                              'SCINT_SHARED_CACHE': '0', 'CARGO_TERM_COLOR': 'never', **extra})
        finally:
            for loop in loops: loop.kill(); loop.wait()
        if ran.returncode: return toolchain, name, mode, None, f'{label}: {ran.stderr[-400:]}'
        now = files(folder + '/target')
        for path in now.keys() | seen.keys():
            if path not in seen and number: seen[path]['missing'] = [plan[i][0] for i in range(number)]
            seen[path][now.get(path, 'missing')].append(label)
    shutil.rmtree(folder, ignore_errors=True)
    return toolchain, name, mode, len(seen), {path: dict(v) for path, v in seen.items() if len(v) > 1}

signal.signal(signal.SIGTERM, lambda *_: os.killpg(0, signal.SIGKILL))
os.setpgid(0, 0)
os.makedirs(WORK, exist_ok=True)
failed = compared = bad = 0
if CRATES:
    folder = f'{WORK}/crates'
    shutil.rmtree(folder, ignore_errors=True)
    os.makedirs(folder + '/src')
    lines = ''.join('%s = { version = "*", features = ["%s"] }\n' % tuple(c.split('/')) for c in CRATES)
    with open(folder + '/Cargo.toml', 'w') as file: file.write(f'[package]\nname = "crates"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\n{lines}')
    with open(folder + '/src/main.rs', 'w') as file: file.write('fn main() {}\n')
    sp.run(['cargo', '+' + (STOCK or TC), 'fetch', '-q'], cwd=folder, check=True)
    PROJECTS.append(folder)
jobs = [(t, p, m) for p in PROJECTS for m in MODES for t in (TC, STOCK) if t]
results = {}
with cf.ThreadPoolExecutor(int(env('PARALLEL', '2'))) as pool:
    for toolchain, name, mode, count, different in pool.map(lambda job: compare(*job), jobs):
        results[toolchain, name, mode] = different
        if count is None: failed += 1; print(f'FAILED {toolchain} {name} {mode}: {different}', flush=True); continue
        print(f'{toolchain:10} {name:16} {mode:8} {count:5} files, {len(different)} not always the same', flush=True)
        if toolchain == TC: compared += count
for (toolchain, name, mode), different in results.items():
    if toolchain != TC or not isinstance(different, dict): continue
    control = results.get((STOCK, name, mode))
    unstable = {re.sub(r'-[0-9a-f]{16}', '', path) for path in control} if isinstance(control, dict) else set()
    for path, variants in sorted(different.items()):
        excused = re.sub(r'-[0-9a-f]{16}', '', path) in unstable
        bad += not excused
        print(f'{"stock too" if excused else "DIFFERENT"} {name} {mode} {path}: ' + ' | '.join(', '.join(f'{l} x{c}' for l, c in collections.Counter(labels).items()) for labels in variants.values()))
print(f'{compared} files of ours compared, {bad} not always the same, {failed} builds failed')
sys.exit(1 if bad else 2 if failed or not compared else 0)
