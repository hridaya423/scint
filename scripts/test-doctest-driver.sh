#!/usr/bin/env bash
# Compiled doctests are kept between `cargo test` runs, and every result matches stock.
# usage: test-doctest-driver.sh TOOLCHAIN [STOCK]
set -euo pipefail
export CARGO_NET_OFFLINE=true RUSTUP_AUTO_INSTALL=0 CARGO_TERM_COLOR=never
new=$1 stock=${2:-1.100.0}
root=$(mktemp -d); trap 'rm -rf "$root"' EXIT
python3 -B - "$new" "$stock" "$root" <<'PY'
import concurrent.futures as cf, os, re, shutil, subprocess, sys
new, stock, root = sys.argv[1:]

LIB = '''//! Crate docs.
//!
//! ```
//! assert_eq!(fix::answer(), 42);
//! ```
#[doc = include_str!("../extra.md")]
pub mod extra {}
/// ```
/// assert_eq!(fix::answer(), 42);
/// println!("shown only with nocapture");
/// ```
///
/// ```should_panic
/// assert_eq!(fix::answer(), 41, "wanted");
/// ```
///
/// ```compile_fail
/// let x: u8 = fix::answer();
/// ```
///
/// ```compile_fail,E0425
/// missing();
/// ```
///
/// ```no_run
/// loop { fix::answer(); }
/// ```
///
/// ```ignore
/// not rust at all
/// ```
///
/// ```edition2018
/// let async_ = 1; let dyn_: Box<dyn Fn() -> u32> = Box::new(fix::answer); dyn_();
/// ```
///
/// ```edition2015
/// let async = 1; assert_eq!(async, 1);
/// ```
///
/// ```
/// use std::io::Write;
/// let mut f = std::fs::OpenOptions::new().create(true).append(true).open("ran.log").unwrap();
/// writeln!(f, "{} {}", file!(), std::env::args().count()).unwrap();
/// ```
///
/// ```
/// const DATA: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/data.txt"));
/// let want = std::fs::read_to_string("data.txt").unwrap();
/// assert_eq!(DATA, want);
/// ```
///
/// ```
/// assert_eq!(option_env!("FIX_VALUE").map(str::to_owned), std::env::var("FIX_VALUE").ok());
/// ```
///
/// ```
/// #[no_mangle]
/// pub extern "C" fn exported_twice() -> u32 { 1 }
/// assert_eq!(exported_twice(), 1);
/// ```
///
/// ```
/// #[no_mangle]
/// pub extern "C" fn exported_twice() -> u32 { 2 }
/// assert_eq!(exported_twice(), 2);
/// ```
///
/// ```
/// use std::alloc::{GlobalAlloc, Layout, System};
/// use std::sync::atomic::{AtomicUsize, Ordering};
/// struct A; static N: AtomicUsize = AtomicUsize::new(0);
/// unsafe impl GlobalAlloc for A {
///     unsafe fn alloc(&self, l: Layout) -> *mut u8 { N.fetch_add(1, Ordering::SeqCst); System.alloc(l) }
///     unsafe fn dealloc(&self, p: *mut u8, l: Layout) { System.dealloc(p, l) }
/// }
/// #[global_allocator] static G: A = A;
/// let _b = Box::new(1); assert!(N.load(Ordering::SeqCst) > 0);
/// ```
///
/// ```
/// struct Same(u32); impl Drop for Same { fn drop(&mut self) { assert_eq!(self.0, 1) } }
/// fn helper() -> Same { Same(1) } helper();
/// ```
///
/// ```
/// struct Same(u32); impl Drop for Same { fn drop(&mut self) { assert_eq!(self.0, 2) } }
/// fn helper() -> Same { Same(2) } helper();
/// ```
///
/// ```
/// assert_eq!(fix::generic(3u8), fix::GENERIC + 3);
/// # Ok::<(), std::fmt::Error>(())
/// ```
///
/// ```
/// let me = std::env::current_exe().unwrap();
/// assert_eq!(me.file_name().unwrap(), "rust_out");
/// assert_eq!(std::fs::read_dir(me.parent().unwrap()).unwrap().count(), 1);
/// ```
pub fn answer() -> u32 { value() }
pub const GENERIC: u32 = 7;
#[inline(never)]
pub fn generic<T: Into<u32>>(t: T) -> u32 { GENERIC + t.into() }
#[inline(never)]
fn value() -> u32 { 42 }
'''

def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    open(path, 'w').write(text)

def project(path, edition):
    write(f'{path}/Cargo.toml', f'[package]\nname="fix"\nversion="0.1.0"\nedition="{edition}"\n[workspace]\n[profile.dev]\ndebug="line-tables-only"\n')
    lib = LIB.replace('#[no_mangle]', '#[unsafe(no_mangle)]') if edition == '2024' else LIB
    if edition == '2024':
        lib = lib.replace('System.alloc(l) }', 'unsafe { System.alloc(l) } }').replace('System.dealloc(p, l) }', 'unsafe { System.dealloc(p, l) } }')
    write(f'{path}/src/lib.rs', lib)
    write(f'{path}/extra.md', '```\nassert!(true);\n```\n')
    write(f'{path}/data.txt', 'one')

def clean(text):
    # A failure quotes the command line of rustdoc.
    text = re.sub(r" (--scint-doctest-cache \S+|--extern \w+=\S+\.rmeta|-Clinker-features=-lld|-Clink-self-contained=-linker|-Clink-arg=-B\S+/wild-ld|-Clink-arg=-fuse-ld=bfd)(?=[ `])", '', text)
    text = re.sub(r'`\S+/bin/rustdoc ', '`rustdoc ', text)
    text = re.sub(r'/rustc/[0-9a-f]{40}/', '/rustc/', text)
    text = re.sub(r'0x[0-9a-f]+', '0x', text)
    text = re.sub(r'\[[0-9a-f]{12,16}\]', '', text)
    # The order of auto traits follows the hashes of the toolchain's own crates.
    text = re.sub(r'(?: \+ core::(?:marker::Sync|panic::unwind_safe::RefUnwindSafe)){2}', ' + AUTO', text)
    # Tests finish in any order, and -q prints one character for each.
    text = re.sub(r'^[.iF]{2,}$', lambda m: ''.join(sorted(m[0])), text, flags=re.M)
    text = re.sub(r'/debug/build/\S*/out/', '/debug/build/', text)
    text = re.sub(r'libfix-[0-9a-f]{16}', 'libfix', text)
    text = re.sub(r'rust_out\.\S*\.rcgu\.o|rustc\w{6}|\w+-cgu', 'O', text)
    text = re.sub(r'rustdoctest\w{6}', 'rustdoctest', text)
    text = re.sub(r'finished in [\d.]+s|ran in [\d.]+s|compilation took [\d.]+s', 'T', text)
    text = re.sub(r"thread '(.*?)' \(\d+\)", r"thread '\1'", text)
    text = re.sub(r'(Running|Compiling|Finished|Executable|Blocking|Locking).*', '', text)
    return sorted(line for line in text.splitlines() if line.strip())

class Side:
    def __init__(self, base, tool, edition):
        self.tool, self.dir = tool, f'{base}/{"new" if tool == new else "old"}/fix'
        project(self.dir, edition)
    def edit(self, name, old, text):
        path = f'{self.dir}/{name}'; body = open(path).read()
        assert old in body, old
        open(path, 'w').write(body.replace(old, text))
    def run(self, *args, env=None, trace=False):
        log = f'{self.dir}/ran.log'
        if os.path.exists(log): os.remove(log)
        command = ['cargo', '+' + self.tool, 'test', *args]
        result = subprocess.run(command, cwd=self.dir, capture_output=True, text=True, env={**os.environ, **(env or {})})
        both = (result.stdout + result.stderr).replace(self.dir, 'DIR')
        ran = open(log).read() if os.path.exists(log) else ''
        return result.returncode, clean(both), ran

def check(name, edition, tests):
    base = f'{root}/{name}'
    sides = [Side(base, new, edition), Side(base, stock, edition)]
    ours = sides[0]
    def objects():
        found = {}
        for at, _, files in os.walk(f'{ours.dir}/target'):
            for f in files:
                if os.path.basename(at) in 'ox' and f'doctests{os.sep}' in at + os.sep:
                    path = f'{at}/{f}'; found[os.path.basename(at) + f] = os.stat(path).st_ino
        return found
    def both(label, *args, change=None, env=None, code=None, repeat=True):
        if change:
            for side in sides: change(side)
        wanted = sides[1].run(*args, env=env)
        for attempt in (['first', 'second', 'third'] if repeat else ['first']):
            before = objects()
            got = ours.run(*args, env=env)
            if got != wanted:
                for i, part in enumerate(['status', 'output', 'effects']):
                    if got[i] != wanted[i]:
                        a, b = got[i], wanted[i]
                        if i == 1: a, b = [l for l in a if l not in b], [l for l in b if l not in a]
                        sys.exit(f'{name} / {label} / {attempt}: {part} differs\nnew  {a}\nstock {b}')
            # The second run may link one program for all doctests of the first.
            kinds = {'second': 'o', 'third': 'ox'}.get(attempt, '')
            kept = lambda all: {n: i for n, i in all.items() if n[0] in kinds}
            if kept(objects()) != kept(before):
                sys.exit(f'{name} / {label}: the {attempt} run compiled or linked again')
        assert code is None or wanted[0] == code, (label, wanted)
        print(f'ok {name}: {label}', flush=True)
        return wanted
    tests(both, sides, objects)

def main_cases(both, sides, objects):
    both('first run', code=0)
    if not any(name.startswith('x') for name in objects()):
        sys.exit('no compiled doctests were kept')
    before = {n: i for n, i in objects().items() if n.startswith('o')}
    programs = {n for n in objects() if n.startswith('x')}
    both('private body', change=lambda s: s.edit('src/lib.rs', '{ 42 }', '{ 40 + 2 }'), code=0)
    if {n: i for n, i in objects().items() if n.startswith('o')} != before:
        sys.exit('a private body made doctests compile again')
    if not {n for n in objects() if n.startswith('x')} - programs:
        sys.exit('no program was linked against the new library')
    both('body that breaks tests', change=lambda s: s.edit('src/lib.rs', '{ 40 + 2 }', '{ 41 }'), code=101)
    both('repaired', change=lambda s: s.edit('src/lib.rs', '{ 41 }', '{ 42 }'), code=0)
    both('generic body', change=lambda s: s.edit('src/lib.rs', 'GENERIC + t.into()', 't.into() + GENERIC + 1'), code=101)
    both('repaired again', change=lambda s: s.edit('src/lib.rs', 't.into() + GENERIC + 1', 'GENERIC + t.into()'), code=0)

def input_cases(both, sides, objects):
    both('first run', '--doc', code=0)
    both('variable set', '--doc', env={'FIX_VALUE': 'a'}, code=0)
    both('variable changed', '--doc', env={'FIX_VALUE': 'b'}, code=0)
    both('variable gone', '--doc', code=0)
    def same_size(side):
        path = f'{side.dir}/data.txt'; stat = os.stat(path)
        open(path, 'w').write('two'); os.utime(path, ns=(stat.st_atime_ns, stat.st_mtime_ns))
    both('data, same size and time', '--doc', change=same_size, code=0)
    both('data deleted', '--doc', change=lambda s: os.remove(f'{s.dir}/data.txt'), code=101)
    both('data back', '--doc', change=lambda s: write(f'{s.dir}/data.txt', 'three'), code=0)
    both('included tests', '--doc', change=lambda s: write(f'{s.dir}/extra.md', '```\nassert!(false, "from extra");\n```\n'), code=101)

def session_cases(both, sides, objects):
    both('first run', '--doc', env={'SHLVL': '3'}, code=0)
    before = objects()
    both('another shell', '--doc', env={'SHLVL': '4', 'SSH_CLIENT': 'x', 'RUST_LOG': 'info', 'RUST_BACKTRACE': '1', 'TOKEN': 'x'}, code=0)
    if objects() != before:
        sys.exit('another shell session made doctests compile again')
    both('test that reads the session', '--doc', env={'SHLVL': '4'}, repeat=False, code=0, change=lambda s:
         s.edit('src/lib.rs', '/// assert_eq!(fix::generic(', '/// assert_eq!(option_env!("SHLVL").map(str::to_owned), std::env::var("SHLVL").ok());\n/// assert_eq!(fix::generic('))
    both('session changed', '--doc', env={'SHLVL': '5'}, repeat=False, code=0)

def signature_cases(both, sides, objects):
    both('first run', '--doc', code=0)
    both('signature', '--doc', change=lambda s: s.edit('src/lib.rs', 'pub fn answer() -> u32 { value() }', 'pub fn answer() -> u8 { value() as u8 }'), code=101)
    both('signature back', '--doc', change=lambda s: s.edit('src/lib.rs', 'pub fn answer() -> u8 { value() as u8 }', 'pub fn answer() -> u32 { value() }'), code=0)
    both('new item makes compile_fail pass', '--doc', change=lambda s: s.edit('src/lib.rs', '/// missing();', '/// use fix::missing; missing();'), repeat=False)
    both('with the item', '--doc', change=lambda s: s.edit('src/lib.rs', '#[inline(never)]\nfn value', 'pub fn missing() {}\n#[inline(never)]\nfn value'), code=101)
    both('malformed library', '--doc', change=lambda s: s.edit('src/lib.rs', 'pub fn missing() {}', 'pub fn missing( {}'), code=101)

def edit_cases(both, sides, objects):
    both('first run', '--doc', code=0)
    both('edited test', '--doc', change=lambda s: s.edit('src/lib.rs', '"wanted"', '"wanted more"'), code=0)
    both('panicking test', '--doc', change=lambda s: s.edit('src/lib.rs', '/// println!("shown', '/// panic!("on purpose"); println!("shown'), code=101)
    both('backtrace', '--doc', env={'RUST_BACKTRACE': '1'}, code=101)
    both('test that does not compile', '--doc', change=lambda s: s.edit('src/lib.rs', '/// panic!("on purpose");', '/// let _: u8 = "";'), code=101)
    both('repaired', '--doc', change=lambda s: s.edit('src/lib.rs', '/// let _: u8 = "";', '/// '), code=0)
    both('shifted lines', '--doc', change=lambda s: s.edit('src/lib.rs', '//! Crate docs.', '//! Crate docs.\n//! More.'), code=0)

def location_cases(both, sides, objects):
    both('first run', '--doc', code=0)
    both('panic in a generic function', '--doc', change=lambda s: s.edit('src/lib.rs', '{ GENERIC + t.into() }', '{ let n = t.into(); assert!(n > 9, "small"); GENERIC + n }'), code=101)
    both('lines above it', '--doc', change=lambda s: s.edit('src/lib.rs', 'pub const GENERIC', '\n\npub const GENERIC'), code=101)
    both('backtrace', '--doc', env={'RUST_BACKTRACE': 'full'}, code=101)

def readonly_cases(both, sides, objects):
    # Anything written to the package root would fail here. The projects build elsewhere.
    def lock(side):
        run = subprocess.run(['cargo', '+' + side.tool, 'generate-lockfile'], cwd=side.dir, capture_output=True); assert run.returncode == 0
        os.makedirs(f'{side.dir}/target'); side.edit('src/lib.rs', '.open("ran.log")', '.open("target/ran.log")')
        os.chmod(side.dir, 0o555)
    try: both('read-only package', '--doc', change=lock, code=0)
    finally:
        for side in sides: os.chmod(side.dir, 0o755)
    if not any(name.startswith('x') for name in objects()):
        sys.exit('nothing was kept for a read-only package')

def few_cases(both, sides, objects):
    def shrink(count):
        tests = ''.join(f'/// ```\n/// assert_eq!(fix::answer(), 42 + {n} - {n});\n/// ```\n///\n' for n in range(count))
        return lambda side: write(f'{side.dir}/src/lib.rs', tests + 'pub fn answer() -> u32 { value() }\n#[inline(never)]\nfn value() -> u32 { 42 }\n')
    both('one test', '--doc', change=shrink(1), code=0)
    both('one test, broken library', '--doc', change=lambda s: s.edit('src/lib.rs', '{ 42 }', '{ 43 }'), code=101)
    both('three tests', '--doc', change=shrink(3), repeat=False, code=0)
    both('three tests, linked together', '--doc', code=0)
    before = objects()
    both('three tests, private body', '--doc', change=lambda s: s.edit('src/lib.rs', '{ 42 }', '{ 40 + 2 }'), code=0)
    if not {n for n in objects() if n[0] == 'x'} - set(before) or any(objects().get(n) != i for n, i in before.items() if n[0] == 'o'):
        sys.exit('a private body did more or less than link again')
    both('one test changed', '--doc', change=lambda s: s.edit('src/lib.rs', '42 + 1 - 1', '42 + 1 - 2'), repeat=False, code=101)
    both('one test changed, again', '--doc', code=101)
    both('link fails', '--doc', change=lambda s: s.edit('src/lib.rs', '/// assert_eq!(fix::answer(), 42 + 2', '/// unsafe extern "C" { fn nowhere_to_be_found(); }\n/// unsafe { nowhere_to_be_found() }\n/// assert_eq!(fix::answer(), 42 + 2'), repeat=False, code=101)

def variable_cases(both, sides, objects):
    both('test that names a variable', '--doc', env={'TOKEN': 'a'}, code=0, change=lambda s:
         s.edit('src/lib.rs', '/// assert_eq!(fix::generic(', '/// assert_eq!(env!("TOKEN"), std::env::var("TOKEN").unwrap());\n/// assert_eq!(fix::generic('))
    both('variable changed', '--doc', env={'TOKEN': 'b'}, code=0)
    both('variable gone', '--doc', code=101)
    both('variable in the documentation', '--doc', env={'TOKEN': 'c', 'TEXT': '```\nassert!(true);\n```'}, code=0, change=lambda s:
         s.edit('src/lib.rs', 'pub mod extra {}', 'pub mod extra {}\n#[doc = env!("TEXT")]\npub mod named {}'))
    both('documentation changed', '--doc', env={'TOKEN': 'c', 'TEXT': '```\nassert!(false);\n```'}, code=101)

def macro_cases(both, sides, objects):
    def add(side):
        write(f'{side.dir}/pm/Cargo.toml', '[package]\nname="pm"\nversion="0.1.0"\nedition="2021"\n[lib]\nproc-macro=true\n')
        write(f'{side.dir}/pm/src/lib.rs', """#[proc_macro]
pub fn read(_: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let text = std::fs::read_to_string("hidden.txt").unwrap_or_default();
    format!("({text:?}, {:?})", std::env::var("SHLVL").unwrap_or_default()).parse().unwrap()
}""")
        write(f'{side.dir}/hidden.txt', 'a')
        side.edit('Cargo.toml', '[workspace]', '[workspace]\n[dependencies]\npm={path="pm"}')
        side.edit('src/lib.rs', 'pub const GENERIC', '/// ```\n/// assert_eq!(fix::read!(), ("a", "3"));\n/// ```\npub use pm::read;\npub const GENERIC')
    both('first run', '--doc', change=add, env={'SHLVL': '3'}, repeat=False, code=0)
    both('hidden file', '--doc', change=lambda s: write(f'{s.dir}/hidden.txt', 'b'), env={'SHLVL': '3'}, repeat=False, code=101)
    both('hidden file back', '--doc', change=lambda s: write(f'{s.dir}/hidden.txt', 'a'), env={'SHLVL': '3'}, repeat=False, code=0)
    both('hidden variable', '--doc', env={'SHLVL': '4'}, repeat=False, code=101)
    both('any other variable', '--doc', env={'SHLVL': '3', 'TOKEN': 'y'}, repeat=False, code=0)

def watched_cases(both, sides, objects):
    MACROS = """use proc_macro::TokenStream;
use std::sync::atomic::{AtomicUsize, Ordering};
static CALLS: AtomicUsize = AtomicUsize::new(0);
fn text(value: impl std::fmt::Debug) -> TokenStream { format!("{value:?}").parse().unwrap() }
fn hidden(name: &str) -> String { std::fs::read_to_string(name).unwrap_or("none".into()).trim().to_owned() }
#[proc_macro] pub fn pure(input: TokenStream) -> TokenStream { text(input.to_string()) }
#[proc_macro] pub fn variable(_: TokenStream) -> TokenStream { text(std::env::var("SHLVL").unwrap_or_default()) }
#[proc_macro] pub fn variables(_: TokenStream) -> TokenStream { text(std::env::vars().filter(|(n, _)| n == "TOKEN").count()) }
#[proc_macro] pub fn file(_: TokenStream) -> TokenStream { text(hidden("hidden.txt")) }
#[proc_macro] pub fn folder(_: TokenStream) -> TokenStream { text(std::fs::read_dir("hidden").map_or(0, |d| d.count())) }
#[proc_macro] pub fn exists(_: TokenStream) -> TokenStream { text(std::path::Path::new("later.txt").exists()) }
#[proc_macro] pub fn time(_: TokenStream) -> TokenStream { text(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64) }
#[proc_macro] pub fn instant(_: TokenStream) -> TokenStream { let now = std::time::Instant::now(); text(format!("{now:?}")) }
#[proc_macro] pub fn child(_: TokenStream) -> TokenStream { text(String::from_utf8(std::process::Command::new("cat").arg("hidden.txt").output().unwrap().stdout).unwrap().trim()) }
#[proc_macro] pub fn thread(_: TokenStream) -> TokenStream { text(std::thread::spawn(|| hidden("hidden.txt")).join().unwrap()) }
#[proc_macro] pub fn network(_: TokenStream) -> TokenStream {
    use std::io::Read;
    let port = hidden("port.txt"); let mut text_ = String::new();
    if let Ok(mut s) = std::net::TcpStream::connect(format!("127.0.0.1:{port}")) { let _ = s.read_to_string(&mut text_); }
    text(text_)
}
#[proc_macro] pub fn count(_: TokenStream) -> TokenStream { text(CALLS.fetch_add(1, Ordering::SeqCst)) }
#[proc_macro] pub fn include(_: TokenStream) -> TokenStream { "include_str!(concat!(env!(\\"CARGO_MANIFEST_DIR\\"), \\"/hidden.txt\\"))".parse().unwrap() }
#[proc_macro] pub fn tracked(_: TokenStream) -> TokenStream { "option_env!(\\"SHLVL\\").unwrap_or(\\"\\")".parse().unwrap() }
#[proc_macro_derive(Hidden)] pub fn derive(_: TokenStream) -> TokenStream { format!("impl Item {{ pub fn hidden() -> &'static str {{ {:?} }} }}", hidden("hidden.txt")).parse().unwrap() }
#[proc_macro_attribute] pub fn documented(_: TokenStream, item: TokenStream) -> TokenStream {
    let mut all: TokenStream = format!("#[doc = {:?}]", format!("```\\nassert_eq!({:?}, \\"a\\");\\n```", hidden("hidden.txt"))).parse().unwrap(); all.extend(item); all
}
"""
    names = {'pure': '"x"', 'variable': '"3"', 'variables': '0', 'file': '"a"', 'folder': '1', 'exists': 'false', 'child': '"a"',
             'thread': '"a"', 'network': '"a"', 'count': '0', 'include': '"a"', 'tracked': '"3"'}
    import socket, threading
    server = socket.create_server(('127.0.0.1', 0)); answer = ['a']
    def serve():
        while True:
            try: peer, _ = server.accept()
            except OSError: return
            peer.sendall(answer[0].encode()); peer.close()
    threading.Thread(target=serve, daemon=True).start()
    port = server.getsockname()[1]
    def add(side):
        write(f'{side.dir}/pm/Cargo.toml', '[package]\nname="pm"\nversion="0.1.0"\nedition="2021"\n[lib]\nproc-macro=true\n')
        write(f'{side.dir}/pm/src/lib.rs', MACROS)
        write(f'{side.dir}/hidden.txt', 'a'); write(f'{side.dir}/hidden/one', ''); write(f'{side.dir}/port.txt', str(port))
        side.edit('Cargo.toml', '[workspace]', '[workspace]\n[dependencies]\npm={path="pm"}')
        tests = ''.join(f'/// ```\n/// assert_eq!(fix::pm::{n}!({"x" if n == "pure" else ""}), {want}, "{n}");\n/// ```\n///\n' for n, want in names.items())
        tests += '/// ```\n/// #[derive(fix::pm::Hidden)] struct Item;\n/// assert_eq!(Item::hidden(), "a", "derive");\n/// ```\n///\n'
        tests += '/// ```\n/// let last = std::fs::read_to_string("times.log").unwrap_or_default();\n/// let now = format!("{} {}", fix::pm::time!(), fix::pm::instant!());\n/// assert_ne!(last, now, "time"); std::fs::write("times.log", now).unwrap();\n/// ```\n'
        side.edit('src/lib.rs', 'pub const GENERIC', f'{tests}pub use pm;\n#[pm::documented]\npub mod shown {{}}\npub const GENERIC')
    one = {'SHLVL': '3'}
    both('all macros', '--doc', change=add, env=one, repeat=False, code=0)
    before = objects()
    both('all macros again', '--doc', env=one, repeat=False, code=0)
    both('one thread', '--doc', '--', '--test-threads=1', env=one, repeat=False, code=0)
    both('one thread again', '--doc', '--', '--test-threads=1', env=one, repeat=False, code=0)
    def same_size(side):
        path = f'{side.dir}/hidden.txt'; stat = os.stat(path)
        open(path, 'w').write('b'); os.utime(path, ns=(stat.st_atime_ns, stat.st_mtime_ns))
    both('hidden file, same size and time', '--doc', change=same_size, env=one, repeat=False, code=101)
    both('hidden file back', '--doc', change=lambda s: write(f'{s.dir}/hidden.txt', 'a'), env=one, repeat=False, code=0)
    both('hidden file gone', '--doc', change=lambda s: os.remove(f'{s.dir}/hidden.txt'), env=one, repeat=False, code=101)
    both('hidden file new', '--doc', change=lambda s: write(f'{s.dir}/hidden.txt', 'a'), env=one, repeat=False, code=0)
    both('new file in a folder', '--doc', change=lambda s: write(f'{s.dir}/hidden/two', ''), env=one, repeat=False, code=101)
    both('file gone from a folder', '--doc', change=lambda s: os.remove(f'{s.dir}/hidden/two'), env=one, repeat=False, code=0)
    both('file that did not exist', '--doc', change=lambda s: write(f'{s.dir}/later.txt', ''), env=one, repeat=False, code=101)
    both('gone again', '--doc', change=lambda s: os.remove(f'{s.dir}/later.txt'), env=one, repeat=False, code=0)
    both('variable', '--doc', env={'SHLVL': '4'}, repeat=False, code=101)
    both('all variables', '--doc', env={'SHLVL': '3', 'TOKEN': 'x'}, repeat=False, code=101)
    answer[0] = 'b'
    both('network', '--doc', env=one, repeat=False, code=101)
    answer[0] = 'a'
    both('network back', '--doc', env=one, repeat=False, code=0)
    both('macro changed', '--doc', change=lambda s: s.edit('pm/src/lib.rs', 'text(input.to_string())', 'text(input.to_string() + "y")'), env=one, repeat=False, code=101)
    server.close()

def reused_macro_cases(both, sides, objects):
    def add(side):
        write(f'{side.dir}/pm/Cargo.toml', '[package]\nname="pm"\nversion="0.1.0"\nedition="2021"\n[lib]\nproc-macro=true\n')
        write(f'{side.dir}/pm/src/lib.rs', """use proc_macro::TokenStream;
#[proc_macro] pub fn pure(input: TokenStream) -> TokenStream { format!("{:?}", input.to_string()).parse().unwrap() }
#[proc_macro] pub fn variable(_: TokenStream) -> TokenStream { format!("{:?}", std::env::var("SHLVL").unwrap_or_default()).parse().unwrap() }
""")
        side.edit('Cargo.toml', '[workspace]', '[workspace]\n[dependencies]\npm={path="pm"}')
        side.edit('src/lib.rs', 'pub const GENERIC', '/// ```\n/// assert_eq!(fix::pm::pure!(x), "x");\n/// ```\n///\n/// ```\n/// assert_eq!(fix::pm::variable!(), "3");\n/// ```\npub use pm;\npub const GENERIC')
    both('macros that read nothing hidden', '--doc', change=add, env={'SHLVL': '3'}, code=0)
    before = objects()
    both('unrelated variable', '--doc', env={'SHLVL': '3', 'TOKEN': 'x'}, code=0)
    if objects() != before: sys.exit('an unrelated variable made doctests compile again')
    both('its variable', '--doc', env={'SHLVL': '4'}, code=101)

def option_cases(both, sides, objects):
    both('list first', '--', '--list', code=0)
    both('filtered', '--doc', '--', 'line 9', code=0)
    both('first run', '--doc', code=0)
    both('exact filter', '--doc', 'crate', code=0)
    both('ignored', '--doc', '--', '--ignored', code=101)
    both('skip', '--doc', '--', '--skip', 'answer', code=0)
    both('one thread', '--doc', '--', '--test-threads=1', code=0)
    both('nocapture', '--doc', '--', '--nocapture', '--test-threads=1', code=0)
    both('show output', '--doc', '--', '--show-output', code=0)
    both('quiet', '--doc', '-q', code=0)
    both('no fail fast', '--no-fail-fast', code=0)

def feature_cases(both, sides, objects):
    def add(side):
        side.edit('Cargo.toml', '[workspace]', '[features]\nbig = []\nmore = []\n[workspace]')
        side.edit('src/lib.rs', 'pub const GENERIC', """/// ```
/// assert_eq!(fix::size(), if cfg!(feature = "big") { 2 } else { 1 });
/// ```
pub fn size() -> u8 { if cfg!(feature = "big") { 2 } else { 1 } }
/// ```
/// assert_eq!(fix::only_big(), 3);
/// ```
#[cfg(feature = "big")]
pub fn only_big() -> u8 { 3 }
#[cfg_attr(feature = "more", doc = "```\\nassert!(false, \\"only with more\\");\\n```")]
pub fn more() {}
pub const GENERIC""")
    both('without', '--doc', change=add, code=0)
    both('with', '--doc', '--features', 'big', code=0)
    both('without again', '--doc', code=0)
    both('failing feature', '--doc', '--features', 'more', code=101)
    both('all', '--doc', '--all-features', code=101)
    both('body, with', '--doc', '--features', 'big', change=lambda s: s.edit('src/lib.rs', '{ 3 }', '{ 4 }'), code=101)
    both('body, without', '--doc', code=0)
    both('release', '--doc', '--release', code=0)

def changing_cases(both, sides, objects):
    """Doctests that change what they, other doctests or the library were compiled from."""
    def count(side):
        write(f'{side.dir}/count.txt', '0')
        side.edit('src/lib.rs', 'pub const GENERIC', """/// ```
/// const SEEN: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/count.txt"));
/// let now = std::fs::read_to_string("count.txt").unwrap();
/// assert_eq!(SEEN, now);
/// std::fs::write("count.txt", (now.parse::<u32>().unwrap() + 1).to_string()).unwrap();
/// println!("compiled with {SEEN}");
/// ```
pub const GENERIC""")
    for step in range(3):
        both(f'own input, {step}', '--doc', '--', '--nocapture', '--test-threads=1', change=count if step == 0 else None, repeat=False, code=0)
    def library(side):
        write(f'{side.dir}/src/number.txt', '7')
        side.edit('src/lib.rs', 'pub const GENERIC', """/// ```
/// let next = fix::number() + 1;
/// std::fs::write("src/number.txt", next.to_string()).unwrap();
/// assert!(next < 10, "reached {next}");
/// ```
pub fn number() -> u32 { include_str!("number.txt").parse().unwrap() }
pub const GENERIC""")
    for step, code in enumerate([0, 0, 101]):
        both(f'input of the library, {step}', '--doc', change=library if step == 0 else None, repeat=False, code=code)
    def itself(side):
        write(f'{side.dir}/src/number.txt', '0')
        write(f'{side.dir}/extra.md', """```
let text = std::fs::read_to_string("extra.md").unwrap();
let runs = text.matches("again").count();
std::fs::write("extra.md", format!("{text}\\n```\\nassert!(true, \\"aga{}\\");\\n```\\n", "in")).unwrap();
assert!(runs < 4, "{runs} runs");
```
""")
    for step in range(4):
        both(f'documentation, {step}', '--doc', change=itself if step == 0 else None, repeat=False)

def later_cases(both, sides, objects):
    """Stock compiles a doctest when its turn comes, after the ones before it have run."""
    def later(side):
        write(f'{side.dir}/count.txt', '0'); write(f'{side.dir}/new.txt', 'x'); os.remove(f'{side.dir}/new.txt')
        side.edit('src/lib.rs', 'pub const GENERIC', """/// ```standalone_crate
/// std::fs::write("count.txt", "from a_first").unwrap();
/// let _ = std::fs::remove_file("new.txt");
/// ```
pub fn a_first() {}
/// ```standalone_crate
/// assert_eq!(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/count.txt")), "from a_first");
/// std::fs::write("new.txt", "created").unwrap();
/// ```
pub fn b_second() {}
/// ```standalone_crate
/// assert_eq!(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/new.txt")), "created");
/// ```
///
/// ```standalone_crate,edition2018
/// std::fs::write("count.txt", "0").unwrap();
/// ```
pub fn c_third() {}
pub const GENERIC""")
    for step in range(3):
        both(f'input of a later doctest, {step}', '--doc', '--', '--test-threads=1', change=later if step == 0 else None, repeat=False)
    def merged(side):
        write(f'{side.dir}/group.txt', '0')
        side.edit('src/lib.rs', 'pub const GENERIC', """/// ```
/// std::fs::write("group.txt", "merged").unwrap();
/// ```
/// ```edition2021
/// assert_eq!(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/group.txt")), "merged");
/// ```
/// ```standalone_crate
/// assert_eq!(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/group.txt")), "merged");
/// ```
pub fn grouped() {}
pub const GENERIC""")
    for step in range(3):
        both(f'input of a later group, {step}', '--doc', '--', '--test-threads=1', repeat=False,
             change=merged if step == 0 else lambda s: write(f'{s.dir}/group.txt', '0'))

def restored_cases(both, sides, objects):
    """What is stored for a doctest compiled after a file changed must name the content it saw."""
    def tests(write_it, more=''):
        see = '/// ```standalone_crate\n/// let now = std::fs::read_to_string("seen.txt").unwrap();\n/// assert_eq!(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/seen.txt")), now{});\n/// ```\npub fn {}() {{}}\n'
        first = f'/// ```standalone_crate\n/// if {write_it} {{ std::fs::write("seen.txt", "after").unwrap(); }}\n/// ```\npub fn a_first() {{}}\n'
        return lambda side: (write(f'{side.dir}/seen.txt', 'before'), write(f'{side.dir}/src/lib.rs', first + see.format(more, 'b_second') + see.format('', 'c_third')))
    one = ('--doc', '--', '--test-threads=1')
    both('nothing changes', *one, change=tests('false'), repeat=False, code=0)
    both('the first changes a file, the second is new', *one, change=tests('true', ', "new"'), repeat=False, code=0)
    both('nothing changes, the second is known', *one, change=tests('false', ', "new"'), repeat=False, code=0)
    both('again', *one, code=0)
    both('all at once', '--doc', '--', '--test-threads=8', change=tests('false', ', "newer"'), code=0)

def module_cases(both, sides, objects):
    TEST = '//! ```\n//! assert!(true);\n//! ```\n'
    def add(side):
        side.edit('src/lib.rs', 'pub const GENERIC', '#[cfg(doctest)] mod more;\npub const GENERIC')
        write(f'{side.dir}/src/more.rs', TEST)
    both('module file', '--doc', change=add, code=0)
    both('second module file', '--doc', change=lambda s: write(f'{s.dir}/src/more/mod.rs', ''), code=1)
    both('second one gone', '--doc', change=lambda s: shutil.rmtree(f'{s.dir}/src/more'), code=0)
    def nested(side):
        os.remove(f'{side.dir}/src/more.rs'); write(f'{side.dir}/src/more/mod.rs', TEST.replace('true', '1 == 1'))
    both('other place', '--doc', change=nested, code=0)
    both('flat file again', '--doc', change=lambda s: os.mkdir(f'{s.dir}/src/more.rs'), code=1)

def moved_cases(both, sides, objects):
    def add(side):
        side.edit('src/lib.rs', 'pub const GENERIC', """/// ```
/// assert_eq!(env!("CARGO_MANIFEST_DIR"), std::env::var("CARGO_MANIFEST_DIR").unwrap());
/// ```
#[doc = concat!("```\\nassert!(std::path::Path::new(r#\\"", env!("CARGO_MANIFEST_PATH"), "\\"#).is_file());\\n```")]
pub const GENERIC""")
    both('first place', '--doc', change=add, code=0)
    def move(side):
        os.rename(side.dir, side.dir + '-moved'); side.dir += '-moved'
    both('moved', '--doc', change=move, code=0)

def script_cases(both, sides, objects):
    def native(side, answer):
        write(f'{side.dir}/native/a.c', f'int native_answer(void) {{ return {answer}; }}')
        for command in ('cc -c native/a.c -o native/a.o', 'ar rcs native/libnative_answer.a native/a.o'):
            subprocess.run(command.split(), cwd=side.dir, check=True)
    def add(side):
        native(side, 1)
        write(f'{side.dir}/build.rs', """fn main() {
    println!("cargo::rustc-env=FROM_SCRIPT={}", std::fs::read_to_string("script.txt").unwrap());
    println!("cargo::rustc-link-search=native={}/native", std::env::var("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo::rerun-if-changed=script.txt");
}""")
        write(f'{side.dir}/script.txt', 'one')
        side.edit('src/lib.rs', 'pub const GENERIC', """/// ```
/// assert_eq!(env!("FROM_SCRIPT"), "one");
/// ```
/// ```
/// assert_eq!(fix::native(), 1);
/// ```
/// ```
/// #[link(name = "native_answer", kind = "static")]
/// unsafe extern "C" { fn native_answer() -> i32; }
/// assert_eq!(unsafe { native_answer() }, 1);
/// ```
pub fn native() -> i32 { unsafe { native_answer() } }
#[link(name = "native_answer", kind = "static", modifiers = "-bundle")]
unsafe extern "C" { fn native_answer() -> i32; }
pub const GENERIC""")
    both('build script', '--doc', change=add, code=0)
    both('archive changed', '--doc', change=lambda s: native(s, 2), code=101)
    both('archive back', '--doc', change=lambda s: native(s, 1), code=0)
    both('variable of the script', '--doc', change=lambda s: write(f'{s.dir}/script.txt', 'two'), code=101)

def runner_cases(both, sides, objects):
    both('before', '--doc', code=0)
    def runner(side):
        write(f'{side.dir}/run.sh', '#!/bin/sh\necho "$#" >>runner.log\nexec "$@"\n'); os.chmod(f'{side.dir}/run.sh', 0o755)
        write(f'{side.dir}/.cargo/config.toml', '[target.x86_64-unknown-linux-gnu]\nrunner = "./run.sh"\n')
    both('runner', '--doc', change=runner, code=0)
    counts = [len(open(f'{side.dir}/runner.log').readlines()) for side in sides]
    if counts[0] != 3 * counts[1]: sys.exit(f'the runner started {counts} times')
    both('without', '--doc', change=lambda s: os.remove(f'{s.dir}/.cargo/config.toml'), code=0)

def clean_cases(both, sides, objects):
    def add(side):
        side.edit('src/lib.rs', 'pub const GENERIC', """/// ```
/// let run = std::process::Command::new(std::env::var_os("CARGO").unwrap_or("cargo".into())).args(["clean", "-q"]).status().unwrap();
/// assert!(run.success());
/// ```
pub const GENERIC""")
    both('clean from a doctest', '--doc', '--', '--test-threads=1', change=add, repeat=False, code=101)
    both('once more', '--doc', '--', '--test-threads=1', repeat=False, code=101)

groups = os.environ.get('GROUPS_ONLY', '').split()
cases = [(f'{group.__name__}-{edition}', edition, group)
         for edition in os.environ.get('EDITIONS', '2021 2024').split()
         for group in (main_cases, session_cases, location_cases, macro_cases, watched_cases, reused_macro_cases, variable_cases, readonly_cases, few_cases, input_cases, signature_cases, edit_cases, option_cases, feature_cases, changing_cases, later_cases, restored_cases,
                       module_cases, moved_cases, script_cases, runner_cases, clean_cases)
         if not groups or group.__name__ in groups]
failed = 0
with cf.ThreadPoolExecutor(5) as pool:
    for job in [pool.submit(check, *case) for case in cases]:
        try: job.result()
        except (SystemExit, AssertionError) as error: failed = 1; print(f'FAIL {error}', flush=True)
if failed: sys.exit(1)
print('PASS')
PY
