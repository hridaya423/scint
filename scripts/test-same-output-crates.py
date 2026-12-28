#!/usr/bin/env python3
"""One output for every thread count, on small crates: every construct for which the compiler makes definitions on demand, alone and in pairs.

test-same-output-crates.py TOOLCHAIN [CONSTRUCT...]    environment, with defaults:
  COUNTS=1,2,4,16   REPEATS=3 (per count; the runs with 1 thread are made once)
  EMIT=metadata,link,obj   PARALLEL=8   WORK=/tmp/same-output-crates
Exit 1 if a crate differs, 2 if one does not compile."""
import collections, concurrent.futures as cf, hashlib, os, shutil, subprocess as sp, sys
env = os.environ.get
TC, *ONLY = sys.argv[1:] or sys.exit(__doc__)
COUNTS, REPEATS = [int(n) for n in env('COUNTS', '1,2,4,16').split(',')], int(env('REPEATS', '3'))
EMIT, WORK = env('EMIT', 'metadata,link,obj'), os.path.abspath(env('WORK', '/tmp/same-output-crates'))
RUSTC = sp.run(['rustup', 'which', '--toolchain', TC, 'rustc'], capture_output=True, text=True, check=True).stdout.strip()
HEAD = '#![allow(static_mut_refs)]\n' 'pub async fn call<F: AsyncFnOnce(u32) -> u32>(f: F) -> u32 { f(1).await }\npub async fn callr<F: AsyncFn(u32) -> u32>(f: F) -> u32 { f(1).await }\n'
CONSTRUCTS = {
'body':'pub fn @a() { let v = vec![1u32]; let _c = async move |x: u32| x + v[0]; }',
'ret':'pub fn @b() -> impl AsyncFn(u32) -> u32 { let v = vec![1u32]; async move |x| x + v[0] }',
'asyncfn':'pub async fn @c() -> u32 { let v = vec![1u32]; callr(async |x| x + v[0]).await }',
'two':'pub async fn @d() -> u32 { let v = vec![1u32]; callr(async |x| x + v[0]).await + callr(async |x| x * v[0]).await }',
'nest_body':'pub fn @e() { let v = [1u32; 5]; let _c = async move |x: u32| { let w = async move |y: u32| y + v[0]; w(x).await }; }',
'nest_ret':'pub fn @f() -> impl AsyncFn(u32) -> u32 { let v = [1u32; 5]; async move |x| { let w = async move |y: u32| y + v[0]; w(x).await } }',
'nest_async':'pub async fn @g() -> u32 { let v = [1u32; 5]; callr(async |x| { callr(async |y| y + v[0] + x).await }).await }',
'method':'pub struct @S; impl @S { pub fn m(&self) { let _c = async |x: u32| x; } pub async fn n(&self) -> u32 { callr(async |x: u32| x).await } }',
'generic':'pub fn @h<T: Clone + Send>(t: T) -> impl AsyncFn() -> T { async move || t.clone() }',
'block':'pub fn @i() -> impl Future<Output = u32> { async { let v = vec![2u32]; callr(async |x| x + v[0]).await } }',
'closure':'pub fn @j() { let f = || { let v = vec![2u32]; let _c = async move |x: u32| x + v[0]; }; f() }',
'stat':'pub static @K: fn() = || { let _c = async |x: u32| x + 1; };',
'cfn':'pub const fn @l() -> usize { let _c = async |x: u32| x; 5 }\npub fn @lu() -> [u8; @l()] { [0; @l()] }',
'len':'pub fn @n() -> [u8; { let _c = async |x: u32| x; 2 }] { [0; 2] }',
'st_ptr':'pub struct @Y(pub *const u32); unsafe impl Sync for @Y {} pub static mut @SA: &mut &mut [u8; 3] = &mut &mut [1, 2, 3]; pub static @YS: @Y = @Y(&raw const @YB as *const u32); pub static @YB: u32 = 4;',
'st_mut':'pub static mut @SM: &mut [u32] = &mut [1,2,3]; pub static mut @SN: &mut [&mut u32] = &mut [&mut 1, &mut 2];',
'st_ref':'pub static mut @ST: &&mut u32 = unsafe { &*(&raw const @SR) }; pub static mut @SR: &mut u32 = &mut 4;',
'st_len':'pub static mut @SL: &mut [u32; 2] = &mut [7, 8]; pub const @KL: usize = { let _p = &raw const @SL; 3 }; pub fn @fl() -> [u8; @KL] { [0; @KL] }',
'st_const':'pub static mut @SV: &mut u32 = &mut 5; pub const @KV: *const &mut u32 = &raw const @SV; pub const fn @kf() -> usize { let _ = @KV; 2 } pub fn @kv() -> [u8; @kf()] { [0; @kf()] }',
'coro':'pub async fn @o1(x: &str) -> usize { let y = async { x.len() }; y.await } pub fn @o2() -> impl Future<Output = u32> + Send { async move { let s = String::new(); std::future::ready(()).await; s.len() as u32 } }',
'cblock':'pub fn @cb<T>() -> usize { const { size_of::<T>() + 1 } } pub fn @cc() -> &\'static [u32] { const { &[1, 2, 3] } }',
'promo':'pub fn @pr() -> &\'static [&\'static str; 2] { &["a", "b"] } #[inline] pub fn @ps(x: usize) -> &\'static u32 { [&1, &2, &3][x] }',
'shims':'#[derive(Clone)] pub struct @D(pub String, pub [Vec<u8>; 2]); #[inline] pub fn @dc(d: &@D) -> (@D, (String, u32)) { let c = |s: String| s; (d.clone(), (c(String::new()), 1).clone()) } pub fn @dd(v: Vec<Box<dyn Fn() -> u32>>) { drop(v) }',
'assoc':'pub trait @T { fn it(&self) -> impl Iterator<Item = &u32> + \'_; async fn go(&self) -> u32; } pub struct @X(Vec<u32>); impl @T for @X { fn it(&self) -> impl Iterator<Item = &u32> + \'_ { self.0.iter() } async fn go(&self) -> u32 { 1 } }',
}

def build(folder, threads):
    shutil.rmtree(folder + '/o', ignore_errors=True)
    ran = sp.run([RUSTC, 't.rs', '--edition=2024', '--crate-type=lib', '-O', '--emit=' + EMIT, '--out-dir', 'o', f'-Zthreads={threads}'],
                 cwd=folder, capture_output=True, text=True, env={**os.environ, 'RUSTC_BOOTSTRAP': '1'})
    if ran.returncode: return None, ran.stderr[-600:]
    digest = hashlib.sha256()
    for name in sorted(os.listdir(folder + '/o')):
        with open(f'{folder}/o/{name}', 'rb') as file: digest.update(name.encode() + file.read())
    return digest.hexdigest()[:8], ''

def compare(job):
    name, source = job
    folder = f'{WORK}/{TC}/{name}'
    os.makedirs(folder, exist_ok=True)
    with open(folder + '/t.rs', 'w') as file: file.write(HEAD + source)
    seen = {}
    for threads in COUNTS:
        seen[threads] = collections.Counter()
        for _ in range(1 if threads == 1 else REPEATS):
            digest, error = build(folder, threads)
            if digest is None: return name, None, error
            seen[threads][digest] += 1
    return name, seen, ''

names = ONLY or list(CONSTRUCTS)
jobs = [(n, CONSTRUCTS[n].replace('@', 'P')) for n in names]
jobs += [(f'{a}+{b}', CONSTRUCTS[a].replace('@', 'P') + '\n' + CONSTRUCTS[b].replace('@', 'Q')) for a in names for b in names]
bad = broken = 0
with cf.ThreadPoolExecutor(int(env('PARALLEL', '8'))) as pool:
    for name, seen, error in pool.map(compare, jobs):
        if seen is None: broken += 1; print('DOES NOT COMPILE', name, error); continue
        if len(set().union(*seen.values())) > 1: bad += 1; print('DIFFERENT', name, {n: dict(v) for n, v in seen.items()}, flush=True)
print(f'{len(jobs)} crates, {REPEATS} builds at each of {COUNTS} threads: {bad} differ, {broken} do not compile')
sys.exit(1 if bad else 2 if broken else 0)
