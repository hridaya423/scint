#!/usr/bin/env python3
"""test-clippy-server.py TOOLCHAIN [STOCK=1.100.0]: Cargo forks Clippy from a server when a workspace has many members.

Both are rustup names. Exit code, messages and tracked files must be stock's, with the server and without it,
and strace must see the server exactly where it is expected. Linux, needs strace."""
import collections, json, os, pathlib, re, shutil, subprocess as S, sys, tempfile
if len(sys.argv) < 2:
    sys.exit(__doc__)
ours, stock = (sys.argv[1:] + ['1.100.0'])[:2]
root = pathlib.Path(tempfile.mkdtemp(prefix='clippy-server-'))
failed = 0
sysroot = S.check_output(['rustc', '+' + ours, '--print', 'sysroot'], text=True).strip()
assert os.path.exists(sysroot + '/bin/rustdoc'), 'Cargo starts a server only in a complete toolchain: rustdoc is missing'

def workspace(name, members):
    p = root / name
    for i in range(members):
        c = p / f'c{i}'
        (c / 'src').mkdir(parents=True)
        dependencies = f'c{i // 2} = {{ path = "../c{i // 2}" }}\n' if i and i // 2 != 5 else ''
        macro = '[lib]\nproc-macro = true\n' if i == 5 else ''
        (c / 'Cargo.toml').write_text(f'[package]\nname = "c{i}"\nversion = "0.1.0"\nedition = "2024"\n{macro}[dependencies]\n{dependencies}[features]\nbad = []\n')
        body = f'pub fn f{i}(v: &Vec<u32>) -> bool {{ let x = v.len() == 0; return x; }}\n'
        if i == 5:
            body = 'use proc_macro::TokenStream;\n#[proc_macro]\npub fn m(t: TokenStream) -> TokenStream { return t; }\n'
        if i == 6:
            body += 'pub fn many(a: u8, b: u8, c: u8) -> u8 { a ^ b ^ c }\n'
            (c / 'clippy.toml').write_text('too-many-arguments-threshold = 2\n')
        if i == 7:
            (c / 'build.rs').write_text('fn main() { println!("cargo::rustc-env=BUILT=yes"); }\n')
            body += 'pub const BUILT: &str = env!("BUILT");\n'
        if i == members - 1:
            body += '#[cfg(feature = "bad")]\npub fn wrong() -> u32 { "text" }\n'
        (c / 'src/lib.rs').write_text(body)
    (p / 'Cargo.toml').write_text('[workspace]\nresolver = "3"\nmembers = ["c*"]\n')
    return p

def run(project, toolchain, arguments, extra):
    target = project / 'target'
    shutil.rmtree(target, ignore_errors=True)
    environment = dict(os.environ, CARGO_TERM_COLOR='never', XDG_CACHE_HOME=str(root / ('cache-' + toolchain)), **extra)
    trace = root / 'trace'
    r = S.run(['strace', '-f', '-qq', '-e', 'trace=execve', '-s', '300', '-o', trace, 'cargo', '+' + toolchain, 'clippy', *arguments],
              cwd=project, env=environment, capture_output=True, text=True)
    # A start that another process interrupts is split into two lines, only the first names the program.
    servers = sum('clippy-driver' in x and '--scint-worker' in x for x in trace.read_text().splitlines())
    messages, lines = [], []
    for line in r.stdout.splitlines():
        m = json.loads(line) if line.startswith('{') else {'text': line}
        if m.get('reason') == 'compiler-message':
            messages.append(json.dumps(m, sort_keys=True))
    for line in r.stderr.splitlines():
        if not re.match(r'\s+(Finished|Checking|Compiling|Blocking)|warning: build failed', line):
            lines.append(re.sub(r'\(exit status: \d+\)', '', line.replace(environment.get('RUSTUP_HOME', '~'), '~').replace('toolchains/' + toolchain, 'toolchains/TOOLCHAIN')))
    tracked = {}
    for f in (target / 'debug/deps').glob('c*.d'):
        name = re.sub('-[0-9a-f]{16}', '', f.name)
        tracked[name] = sorted(re.sub('-[0-9a-f]{16}', '', x) for x in f.read_text().splitlines() if x)
    return {'exit': r.returncode, 'json': collections.Counter(messages), 'text': collections.Counter(lines), 'tracked': tracked}, servers

def case(name, project, arguments, servers, extra={}, only=('exit', 'json', 'text', 'tracked')):
    global failed
    want, _ = run(project, stock, arguments, extra)
    for label, more in (('server', {}), ('alone', {'SCINT_ZYGOTE': '0'})):
        got, seen = run(project, ours, arguments, {**extra, **more})
        bad = [k for k in only if want[k] != got[k]]
        if (seen > 0) != (servers and not more):
            bad.append(f'servers {seen}')
        failed += bool(bad)
        print('FAIL' if bad else 'PASS', name, label, f'exit {want["exit"]}/{got["exit"]}, {sum(want["json"].values())} messages, {len(want["text"])} lines, servers {seen}', bad or '')
        for k in bad:
            if k in ('json', 'text'):
                print('  only stock', list((want[k] - got[k]).items())[:3], '\n  only ours', list((got[k] - want[k]).items())[:3])
            elif k == 'tracked':
                print('  ', [(x, want[k].get(x), got[k].get(x)) for x in {*want[k], *got[k]} if want[k].get(x) != got[k].get(x)][:2])

try:
    many, few = workspace('many', 24), workspace('few', 2)
    case('two members', few, [], False)
    case('warnings', many, [], True)
    case('json', many, ['--message-format=json'], True)
    case('one job', many, ['-j1'], True)
    case('all targets', many, ['--all-targets', '--message-format=json'], True)
    case('no dependencies', many, ['--no-deps', '-p', 'c23', '--message-format=json'], False)
    case('lint flags', many, ['--message-format=json', '--', '-W', 'clippy::pedantic', '-A', 'clippy::ptr_arg'], True)
    case('denied', many, ['--keep-going', '--', '-D', 'warnings'], True, only=('exit',))
    case('type error', many, ['--features', 'c23/bad', '--keep-going', '--message-format=json'], True)
    case('own configuration folder', many, ['--message-format=json'], True, {'CLIPPY_CONF_DIR': str(many / 'c6')})
    case('unknown lint option', many, ['--keep-going', '--message-format=json', '--', '--no-such-option'], True, only=('exit',))
finally:
    shutil.rmtree(root, ignore_errors=True)
print(failed, 'failed')
sys.exit(bool(failed))
