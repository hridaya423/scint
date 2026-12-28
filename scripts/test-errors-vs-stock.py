"""errors-vs-stock.py OURS [STOCK] [CARGO_HOME with registry]: the same failing and repaired checks with both toolchains.
Compares exit code, diagnostics and which packages compile; prints how many unit graphs ours prepared.
MODE=json compares JSON messages, BUILT=1 starts from a finished cargo build.
A failed check must not make the next one prepare more unit graphs; after a dependency change without a successful check since, up to 3 are still allowed."""
import glob,json,os,re,shutil,signal,subprocess as sp,sys,time
OURS=sys.argv[1];STOCK=sys.argv[2] if len(sys.argv)>2 else '1.100.0';REG=sys.argv[3] if len(sys.argv)>3 else '/root/cb/home'
JSON=os.environ.get('MODE')=='json';R='/data/x'+str(os.getpid());bad=0
F={'Cargo.toml':'[workspace]\nmembers=["app","lib1","warn","bs"]\nresolver="2"\n',
'app/Cargo.toml':'[package]\nname="app"\nversion="0.1.0"\nedition="2024"\n[dependencies]\nlib1={path="../lib1"}\nwarn={path="../warn"}\nbs={path="../bs"}\n',
'app/src/lib.rs':'pub fn v()->u32{lib1::v()+warn::v()+bs::V.len() as u32}\n',
'lib1/Cargo.toml':'[package]\nname="lib1"\nversion="0.1.0"\nedition="2024"\n[dependencies]\nanyhow="1"\nitoa="1"\n',
'lib1/src/lib.rs':'pub fn v()->u32{itoa::Buffer::new().format(7u32).len() as u32}\npub fn e()->anyhow::Result<()>{Ok(())}\n',
'warn/Cargo.toml':'[package]\nname="warn"\nversion="0.1.0"\nedition="2024"\n','warn/src/lib.rs':'fn unused(){}\npub fn v()->u32{let x=1;3}\n',
'bs/Cargo.toml':'[package]\nname="bs"\nversion="0.1.0"\nedition="2024"\n','bs/input.txt':'one',
'bs/build.rs':'fn main(){println!("cargo::rerun-if-changed=input.txt");println!("cargo::rustc-env=V={}",std::fs::read_to_string("input.txt").unwrap());}\n',
'bs/src/lib.rs':'pub const V:&str=env!("V");\n'}
arms={'st':STOCK,'ou':OURS}
def env(a,count):
    e={k:v for k,v in os.environ.items() if not k.startswith(('SCINT_','CARGO','RUSTUP_TOOLCHAIN'))}
    e.update(RUSTUP_HOME='/opt/rust/rustup',PATH='/opt/rust/cargo/bin:'+e['PATH'],HOME=f'{R}/{a}/h',CARGO_HOME=f'{R}/{a}/c',CARGO_TARGET_DIR=f'{R}/{a}/t',RUSTUP_TOOLCHAIN=arms[a],CARGO_NET_OFFLINE='true',CARGO_TERM_COLOR='never',LC_ALL='C.UTF-8')
    if count:e.update(__CARGO_TEST_CHANNEL_OVERRIDE_DO_NOT_USE_THIS='nightly',CARGO_UNSTABLE_BUILD_ANALYSIS='true',CARGO_BUILD_ANALYSIS_ENABLED='true')
    return e
def write(f,s):
    for a in arms:
        p=f'{R}/{a}/w/{f}';os.makedirs(os.path.dirname(p),exist_ok=True);open(p,'w').write(s)
def norm(s,a):
    s=s.replace(f'{R}/{a}',f'{R}/X').replace('/.scint-workspaces','')
    return re.sub(r'\b[0-9a-f]{16}\b|(?<=-)[0-9a-f]{16}','H',s)
def view(q,a):
    o=norm(q.stdout,a);z=norm(q.stderr,a);did=sorted(re.findall(r'^ *(Compiling|Checking) (\S+)',z,re.M))
    if JSON:
        m=[json.loads(l) for l in o.splitlines() if l.startswith('{')]
        art=sorted((x['target']['name'],x['target']['kind'][0],x['fresh']) for x in m if x['reason']=='compiler-artifact')
        return q.returncode,did,art,sorted(json.dumps(x['message'],sort_keys=True) for x in m if x['reason']=='compiler-message'),sorted(x['reason'] for x in m if x['reason']!='compiler-artifact')
    keep=[l for l in z.splitlines() if not re.match(r' *(Compiling|Checking|Finished|Blocking|Locking|Adding|Updating)\b',l)]
    return q.returncode,did,sorted(keep),o
def graphs():
    L=sorted(glob.glob(f'{R}/ou/c/log/*'),key=os.path.getmtime)
    return sum('"unit-graph-started"' in l for l in open(L[-1])) if L else None
def step(name,args='',cmd='check',most=1):
    global bad
    r={}
    for a in arms:
        q=sp.run(['cargo',cmd,'--workspace']+args.split()+(['--message-format=json'] if JSON else []),cwd=f'{R}/{a}/w',env=env(a,a=='ou' and not JSON),stdin=sp.DEVNULL,capture_output=True,text=True);r[a]=view(q,a)
    same=r['st']==r['ou'];n=graphs();many=n is not None and n>most;bad+=not same or many
    print('same' if same else 'DIFFERENT',name,'exit',r['ou'][0],'compiled',len(r['ou'][1]),'graphs',n,'TOO MANY, at most '+str(most) if many else '',flush=True)
    if not same:
        for x,y in zip(r['st'],r['ou']):
            if x!=y:print('   stock',str(x)[:900],'\n   ours ',str(y)[:900])
for a in arms:
    os.makedirs(f'{R}/{a}/h');os.makedirs(f'{R}/{a}/c');os.symlink(f'{REG}/registry',f'{R}/{a}/c/registry')
for f,s in F.items():write(f,s)
app,lib,warn=F['app/src/lib.rs'],F['lib1/src/lib.rs'],F['warn/src/lib.rs']
err=lambda n:f'fn bad{n}()->u32{{"x{n}"}}\n'
step('first check',most=2)
if os.environ.get('BUILT'):step('build',cmd='build');step('check after build')
for i in range(3):write('app/src/lib.rs',app+err(i));step(f'error {i+1} in app')
step('same error again')
write('app/src/lib.rs',app);step('repaired');step('unchanged')
write('app/src/lib.rs',app+err(5));write('warn/src/lib.rs',warn+err(6));step('errors in two crates','--keep-going');step('the same two again','--keep-going')
write('warn/src/lib.rs',warn);step('one of them repaired')
write('bs/input.txt','two');step('error and build script input changed');step('again')
write('lib1/Cargo.toml',F['lib1/Cargo.toml'].replace('anyhow="1"','anyhow={version="1",default-features=false}'));step('error and registry crate with other features',most=3);step('again',most=3)
for a in arms:
    for f in glob.glob(f'{R}/{a}/t/debug/**/libitoa-*.rmeta',recursive=True,include_hidden=True):os.unlink(f)
write('app/src/lib.rs',app+err(7));step('error and registry metadata deleted',most=3);step('again',most=3)
write('app/src/lib.rs',app);write('lib1/src/lib.rs',lib+err(8));step('error in the library below',most=3);step('again',most=3)
write('lib1/src/lib.rs',lib);step('repaired',most=3);step('unchanged')
write('app/src/lib.rs',app+'const S:u64={let mut i=0u64;while i<400_000_000{i+=1}i};pub static T:u64=S;\n#[allow(long_running_const_eval)]\npub fn w(){}\n')
for a in arms:
    q=sp.Popen(['cargo','check','--workspace'],cwd=f'{R}/{a}/w',env=env(a,False),stdin=sp.DEVNULL,stdout=sp.DEVNULL,stderr=sp.DEVNULL,start_new_session=True);end=time.time()+10
    empty=lambda:[f for f in glob.glob(f'{R}/{a}/t/debug/**/fingerprint/lib-app',recursive=True,include_hidden=True) if os.path.getsize(f)==0]
    while q.poll() is None and not empty() and time.time()<end:time.sleep(.005)
    live=q.poll() is None
    if live:os.killpg(q.pid,signal.SIGKILL)
    q.wait();print('killed' if live else 'NOT KILLED IN TIME',a,'empty markers',len(empty()));bad+=not(live and empty())
write('app/src/lib.rs',app);step('after a killed Cargo');step('unchanged')
print('RESULT','PASS' if not bad else f'{bad} DIFFERENT');shutil.rmtree(R);sys.exit(bool(bad))
