#!/usr/bin/env python3
"""test-source-paths.py TOOLCHAIN [STOCK]

Every text that can name a source file must equal stock's: panics, backtraces, file!(),
Location::caller, build script and macro paths, warnings and errors (human, short, JSON), .d
files, debug info, coverage, tests, doctests and rustdoc. For the project, a workspace member,
a path dependency outside the workspace and a registry crate, in several profiles, also after
an edit, after cargo clean and in a second folder. Both toolchains work at the same paths, one
after the other. Needs git and readelf. ROOT names the work directory.
"""
import hashlib, io, json, os, re, shutil, subprocess, sys, tarfile

TC, STOCK = sys.argv[1], (sys.argv[2:] or ['1.100.0'])[0]
ROOT = os.path.realpath(os.environ.get('ROOT', '/tmp')) + '/source-paths'
HOME, SRC, WORK = ROOT + '/home', ROOT + '/src', ROOT + '/work'
LIB = '''#[track_caller] pub fn caller() -> &'static std::panic::Location<'static> { std::panic::Location::caller() }
pub fn here() -> &'static str { file!() }
pub fn show() { let l = caller(); println!("NAME {} {} {}", here(), l, module_path!()); }
#[inline(never)] pub fn boom(n: usize) -> usize { let v = [1usize, 2, 3]; if n > 90 { panic!("NAME boom") } v[std::hint::black_box(n)] }
#[inline] pub fn generic<T: std::fmt::Debug>(t: Option<T>) -> T { t.expect("NAME generic") }
#[macro_export] macro_rules! NAME_where { () => { (file!(), line!()) } }
pub mod inner;
'''
INNER = '''#[inline(never)] pub fn deep(n: usize) -> usize { if n > 0 { None::<usize>.expect("NAME deep") } else { 1 } }
'''
DOC = '''/// ```
/// assert_eq!(file!(), "nothing", "{:?}", member::caller());
/// ```
pub fn documented() {}
'''
MAIN = '''mod part;
include!("extra.rs");
fn main() {
    let a: Vec<String> = std::env::args().collect();
    println!("app {} {} {:?} {}", file!(), part::here(), extra_file(), std::panic::Location::caller());
    member::show(); outside::show(); regdep::show();
    println!("{:?} {:?} {:?} {}", member::member_where!(), outside::outside_where!(), regdep::regdep_where!(), env!("SCRIPT_FILE"));
    let k = |f: &str| a.get(1).map(|x| x == f).unwrap_or(false);
    if k("own") { part::fail(5) }
    if k("member") { member::boom(7); }
    if k("member-panic") { member::boom(99); }
    if k("member-deep") { member::inner::deep(1); }
    if k("outside") { outside::boom(7); }
    if k("outside-generic") { outside::generic(None::<u8>); }
    if k("outside-deep") { outside::inner::deep(1); }
    if k("regdep") { regdep::boom(7); }
    if k("regdep-generic") { regdep::generic(None::<u8>); }
    if k("regdep-deep") { regdep::inner::deep(1); }
}
#[test] fn own_test() { assert_eq!(file!(), "x") }
#[test] fn member_test() { member::boom(8); }
'''
PART = '''pub fn here() -> &'static str { file!() }
#[inline(never)] pub fn fail(n: u32) { if n > 0 { Err::<(), _>(n).unwrap() } }
'''
ARGS = ['', 'own', 'member', 'member-panic', 'member-deep', 'outside', 'outside-generic', 'outside-deep', 'regdep',
        'regdep-generic', 'regdep-deep']
PROFILES = ['dev', 'release', 'lines', 'tables', 'full', 'fat', 'packed', 'thinabort']
MANIFEST = '''[package]
name = "app"
version = "0.1.0"
edition = "2021"
[dependencies]
member = { path = "crates/member" }
outside = { path = "../outside" }
regdep = "1"
[workspace]
members = ["crates/member"]
[profile.lines]
inherits = "release"
debug = 1
[profile.tables]
inherits = "dev"
debug = "line-tables-only"
[profile.full]
inherits = "release"
debug = 2
[profile.fat]
inherits = "release"
lto = "fat"
debug = 1
[profile.packed]
inherits = "release"
debug = 1
split-debuginfo = "packed"
[profile.thinabort]
inherits = "release"
lto = "thin"
panic = "abort"
'''


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, 'w') as f:
        f.write(text)


def package(d, name, version='0.1.0', extra=''):
    write(d + '/Cargo.toml', f'[package]\nname = "{name}"\nversion = "{version}"\nedition = "2021"\n')
    write(d + '/src/lib.rs', (LIB + extra).replace('NAME', name))
    write(d + '/src/inner.rs', INNER.replace('NAME', name))


def prepare():
    shutil.rmtree(ROOT, ignore_errors=True)
    app = SRC + '/app'
    write(app + '/Cargo.toml', MANIFEST)
    write(app + '/src/main.rs', MAIN)
    write(app + '/src/part.rs', PART)
    write(app + '/src/extra.rs', 'fn extra_file() -> (&\'static str, u32) { (file!(), line!()) }\n')
    write(app + '/build.rs', 'fn main() { println!("cargo::rustc-env=SCRIPT_FILE={}", file!()); println!("cargo::rerun-if-changed=build.rs"); }\n')
    package(app + '/crates/member', 'member', extra=DOC)
    package(SRC + '/outside', 'outside')
    package(ROOT + '/reg/regdep-1.0.0', 'regdep', '1.0.0')
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode='w:gz') as t:
        t.add(ROOT + '/reg/regdep-1.0.0', 'regdep-1.0.0')
    write(ROOT + '/reg/index/config.json', json.dumps({'dl': f'file://{ROOT}/reg/dl/{{crate}}-{{version}}.crate'}))
    write(ROOT + '/reg/index/re/gd/regdep', json.dumps({'name': 'regdep', 'vers': '1.0.0', 'deps': [], 'features': {},
          'cksum': hashlib.sha256(data.getvalue()).hexdigest(), 'yanked': False}) + '\n')
    os.makedirs(ROOT + '/reg/dl')
    with open(ROOT + '/reg/dl/regdep-1.0.0.crate', 'wb') as f:
        f.write(data.getvalue())
    git = ['git', '-c', 'user.name=t', '-c', 'user.email=t@localhost', '-C', ROOT + '/reg/index']
    for a in (['init', '-q'], ['add', '-A'], ['commit', '-qm', 'x']):
        subprocess.run(git + a, check=True)
    config = f'[source.crates-io]\nreplace-with = "local"\n[source.local]\nregistry = "file://{ROOT}/reg/index"\n'
    write(ROOT + '/config.toml', config)


CLEAN = [(re.compile(p), r) for p, r in [
    (r'/rustc/[0-9a-f]{40}\b', '/rustc/HASH'), (r'\(\w+\) \(offset: \w+\): ', ''), (r"thread '([^']*)' \(\d+\)", r"thread '\1' (N)"),
    (r'0x[0-9a-f]+', '0xN'), (r'in \d+\.\d+s', 'in Ts'), (r'\d+\.\d+s', 'Ts'), (r'\b[0-9a-f]{16}\b', 'H16'),
    (r'\[[0-9a-f]{12,16}\]', '[H16]'), (r'rustdoctest[A-Za-z0-9]+', 'rustdoctestX')]]


SYSROOTS = []


def tidy(text):
    for path in SYSROOTS:
        text = text.replace(path, '/SYSROOT')
    for pattern, new in CLEAN:
        text = pattern.sub(new, text)
    return text


def environment(tc, **extra):
    env = {k: v for k, v in os.environ.items() if not k.startswith(('SCINT_', 'CARGO_', 'RUST'))}
    if 'RUSTUP_HOME' in os.environ:
        env['RUSTUP_HOME'] = os.environ['RUSTUP_HOME']
    return env | {'CARGO_HOME': HOME, 'RUSTUP_TOOLCHAIN': tc, 'RUST_BACKTRACE': '0', 'CARGO_TERM_COLOR': 'never'} | extra


def debug_paths(program):
    out = subprocess.run(['readelf', '--debug-dump=info', '--debug-dump=no-follow-links', '--wide', program], capture_output=True, text=True, errors='replace').stdout
    found = set()
    for kind, value in re.findall(r'DW_AT_(name|comp_dir)\s*:\s*(?:\((?:indirect|alt indirect|indexed)[^)]*\):\s*)?(.*)', out):
        value = value.strip()
        if '/' in value and '<' not in value and '{' not in value:
            found.add(kind + ' ' + re.sub(r'@/.*', '@', re.sub(r'\.[0-9a-z]+-cgu\.\d+', '.cgu', tidy(value))))
    lines = subprocess.run(['readelf', '--debug-dump=rawline', '--debug-dump=no-follow-links', '--wide', program], capture_output=True, text=True, errors='replace').stdout
    for value in re.findall(r'(/\S+|\bsrc/\S+|\bcrates/\S+)', lines):
        if ROOT in value or '/ohm-' in value or not value.startswith('/'):
            found.add('line ' + tidy(value))
    return '\n'.join(sorted(found))


def leaks(target):
    bad = []
    for d, _, names in os.walk(target):
        for n in names:
            p = os.path.join(d, n)
            if os.path.isfile(p) and not os.path.islink(p):
                with open(p, 'rb') as f:
                    if b'/ohm-workspace' in f.read():
                        bad.append(os.path.relpath(p, target))
    return bad


def messages(out):
    rows = []
    for line in out.splitlines():
        try:
            m = json.loads(line)
        except ValueError:
            continue
        if m.get('reason') == 'compiler-message':
            rows.append(json.dumps(m['message'], sort_keys=True) + m['target']['src_path'])
    return '\n'.join(sorted(rows))


def run_all(tc, result):
    env = environment(tc)

    def cargo(where, *args, **extra):
        r = subprocess.run(['cargo', *args], cwd=where, env=env | extra, capture_output=True, text=True, errors='replace')
        return r

    def programs(key, where, profile):
        folder = 'debug' if profile == 'dev' else profile
        program = f'{where}/target/{folder}/app'
        for arg in ARGS:
            for depth in ('0', '1', 'full'):
                # From another directory too: std shortens paths below the current one.
                for cwd in ((where, ROOT) if depth == '1' else (where,)):
                    r = subprocess.run([program] + ([arg] if arg else []), cwd=cwd, env=env | {'RUST_BACKTRACE': depth},
                                       capture_output=True, text=True, errors='replace')
                    text = r.stdout + r.stderr
                    # Frames inside std and core are not ours and their number depends on inlining.
                    keep = [l for l in tidy(text).splitlines() if '/rustc/HASH/' not in l and not re.match(r'\s+\d+: +(0xN - )?(core|std|<?alloc|__|_|main$|\[)', l)]
                    keep = [re.sub(r'^\s+\d+: +(0xN - )?', '  frame ', l) for l in keep]
                    result[f'{key} | {profile} | run {arg or "plain"} bt={depth}{" elsewhere" if cwd == ROOT else ""}'] = '\n'.join(keep)
        result[f'{key} | {profile} | debug info'] = debug_paths(program)
        dep = f'{where}/target/{folder}/app.d'
        result[f'{key} | {profile} | .d'] = open(dep).read()

    shutil.rmtree(WORK, ignore_errors=True)
    shutil.rmtree(HOME, ignore_errors=True)
    os.makedirs(HOME)
    shutil.copy(ROOT + '/config.toml', HOME + '/config.toml')
    shutil.copytree(SRC, WORK + '/one')
    shutil.copytree(SRC, WORK + '/two')
    one, two = WORK + '/one/app', WORK + '/two/app'
    found = {}

    def build(key, where, profile):
        r = cargo(where, 'build', '--profile', profile)
        if r.returncode:
            sys.exit(f'{tc} {key} {profile}: build failed\n{r.stderr}')
        programs(key, where, profile)

    for profile in PROFILES:
        build('first', one, profile)
        if leak := leaks(one + '/target'):
            found[profile] = leak
        build('second folder', two, profile)
    for profile in ('release', 'lines', 'dev'):
        for f, old, new in ((one + '/src/part.rs', '(n)', '(n + 1)'), (one + '/crates/member/src/lib.rs', '[1usize, 2, 3]', '[1usize, 2]')):
            text = open(f).read()
            write(f, '\n' + (text.replace(old, new) if old in text else text))
        build('after an edit', one, profile)
    cargo(one, 'clean')
    for profile in ('release', 'lines'):
        build('after clean', one, profile)

    for f, line in ((one + '/src/part.rs', 'fn unused_own() { let mut x = 1; }\n'),
                    (one + '/crates/member/src/inner.rs', 'fn unused_member() { let y = 1; }\n'),
                    (WORK + '/one/outside/src/inner.rs', 'fn unused_outside() { let z = 1; }\n')):
        with open(f, 'a') as h:
            h.write(line)
    for what in (['check'], ['build'], ['build', '--release'], ['build', '--profile', 'lines'], ['doc', '--no-deps']):
        name = ' '.join(what)
        for time in ('fresh', 'repeated'):
            r = cargo(one, *what, '--workspace', '--message-format=json')
            result[f'warnings | {name} | JSON {time}'] = tidy(messages(r.stdout))
        for form in ('human', 'short'):
            r = cargo(one, *what, '--workspace', f'--message-format={form}')
            result[f'warnings | {name} | {form}'] = '\n'.join(sorted(l for l in tidy(r.stderr).splitlines() if '-->' in l or re.search(r'\.rs:\d', l)))
    for what in (['test'], ['test', '--release']):
        r = cargo(one, *what, '--workspace', '--no-fail-fast')
        text = tidy(r.stdout + r.stderr)
        result[f'tests | {" ".join(what)}'] = '\n'.join(sorted(l for l in text.splitlines() if '.rs' in l and 'Running' not in l))
    if leak := leaks(one + '/target'):
        found['checks, tests and docs'] = leak
    with open(one + '/crates/member/src/lib.rs', 'a') as h:
        h.write('fn broken() -> u8 { "x" }\n')
    for what in (['check'], ['build', '--release']):
        r = cargo(one, *what, '--workspace', '--message-format=json')
        result[f'error | {" ".join(what)} | JSON'] = tidy(messages(r.stdout))
        r = cargo(one, *what, '--workspace')
        result[f'error | {" ".join(what)} | human'] = '\n'.join(sorted(l for l in tidy(r.stderr).splitlines() if '-->' in l))

    cov = WORK + '/two/app'
    for profile in ('dev', 'release'):
        r = cargo(cov, 'build', '--profile', profile, '--target-dir', WORK + '/cov', RUSTFLAGS='-Cinstrument-coverage')
        if r.returncode:
            sys.exit(f'{tc} coverage: build failed\n{r.stderr}')
        folder = 'debug' if profile == 'dev' else profile
        r = subprocess.run([f'{WORK}/cov/{folder}/app'], cwd=cov, env=env | {'LLVM_PROFILE_FILE': WORK + '/cov/x.profraw'}, capture_output=True, text=True)
        result[f'coverage | {profile} | run'] = r.stdout
    if leak := leaks(WORK + '/cov'):
        found['coverage'] = leak
    return found


def main():
    for tc in (STOCK, TC):
        path = subprocess.run(['rustc', '--print', 'sysroot'], env=environment(tc), capture_output=True, text=True, check=True).stdout.strip()
        SYSROOTS.extend(sorted({path, os.path.realpath(path)}, key=len, reverse=True))
    prepare()
    want, got = {}, {}
    run_all(STOCK, want)
    leaked = run_all(TC, got)
    wrong = [k for k in want if want[k] != got.get(k)]
    empty = [k for k in want if not want[k].strip()]
    groups = {}
    for k in wrong:
        groups.setdefault(k.rsplit(' | ', 1)[0], []).append(k.rsplit(' | ', 1)[1])
    for g, names in groups.items():
        print(f'DIFFERENT {g}: {len(names)}: {", ".join(names[:4])}')
        a, b = want[f'{g} | {names[0]}'].splitlines(), got[f'{g} | {names[0]}'].splitlines()
        for x in [x for x in a if x not in b][:3]:
            print('    stock', x[:300])
        for x in [x for x in b if x not in a][:3]:
            print('    ours ', x[:300])
    for where, files in leaked.items():
        print(f'LEAK /ohm-workspace in {len(files)} files, {where}: {files[:3]}')
    print(f'{len(want)} texts compared, {len(wrong)} different, {len(empty)} empty in stock {empty[:6]}, leaks in {len(leaked)} places')
    print('FAIL' if wrong or leaked else 'PASS')
    if not os.environ.get('KEEP'):
        shutil.rmtree(ROOT, ignore_errors=True)
    sys.exit(bool(wrong or leaked))


main()
