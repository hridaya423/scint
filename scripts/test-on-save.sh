#!/usr/bin/env bash
# Checks that compiling on save changes nothing but the time a command takes: messages, exit
# codes, program output and the target directory are compared with stock Cargo and with the
# feature off, and a trace of started processes proves that saved work was really used.
# Fails on a toolchain without the feature. Linux only; needs strace and python3.
# usage: test-on-save.sh TOOLCHAIN [SCENARIO...]   (JOBS=2: the feature waits on a busy machine)
set -euo pipefail
: "${1:?supply a rustup toolchain name}"
command -v strace >/dev/null || { echo "strace is required" >&2; exit 2; }
root=$(mktemp -d)
trap 'chmod -R u+rwx "$root" 2>/dev/null; rm -rf "$root"' EXIT
export ON_SAVE_TEST_DIR=$root/t
cat >"$root/on_save.py" <<'PY'
import concurrent.futures as F,glob,os,random,re,shutil,signal,subprocess as S,sys,time,traceback
TC=sys.argv[1];STOCK=os.environ.get('STOCK','1.100.0');BASE=os.environ['ON_SAVE_TEST_DIR']
def which(tc):return S.run(['rustup','which','--toolchain',tc,'cargo'],capture_output=True,text=True,check=True).stdout.strip()
CARGO={'stock':which(STOCK),'off':which(TC),'on':which(TC)}
FILES={
'Cargo.toml':'[workspace]\nmembers=["a","b","c","m"]\nresolver="2"\n[profile.dev]\ndebug="line-tables-only"\n',
'a/Cargo.toml':'[package]\nname="a"\nversion="0.1.0"\nedition="2024"\n[features]\ndefault=[]\nextra=[]\n',
'a/src/lib.rs':'mod x;\npub fn value() -> u64 { let unused = 1; x::inner() + 1 }\n#[test]\nfn t() { use std::io::Write; writeln!(std::fs::OpenOptions::new().create(true).append(true).open(concat!(env!("CARGO_MANIFEST_DIR"),"/ran")).unwrap(),"x").unwrap(); assert!(value() > 0) }\n',
'a/src/x.rs':'pub fn inner() -> u64 { 10 }\n',
'b/Cargo.toml':'[package]\nname="b"\nversion="0.1.0"\nedition="2024"\n[dependencies]\na={path="../a"}\n',
'b/build.rs':'fn main(){ let s=std::fs::read_to_string("src/main.rs").unwrap(); let n=std::fs::read_to_string("../script-ran").unwrap_or_default(); std::fs::write("../script-ran",n+"x").unwrap(); if std::path::Path::new("../slow").exists(){std::thread::sleep(std::time::Duration::from_secs(3))} println!("cargo::rustc-env=MARKS={}",s.matches("MARK").count()); println!("cargo::warning=from script"); }\n',
'b/src/main.rs':'fn main(){ println!("b {} {}",a::value(),env!("MARKS")) }\n',
'c/Cargo.toml':'[package]\nname="c"\nversion="0.1.0"\nedition="2024"\n[dependencies]\nm={path="../m"}\na={path="../a"}\n',
'c/src/main.rs':'m::hidden!();\nfn main(){ println!("c {} {:?} {}",HIDDEN,option_env!("TRACKED"),a::value()) }\n',
'm/Cargo.toml':'[package]\nname="m"\nversion="0.1.0"\nedition="2024"\n[lib]\nproc-macro=true\n',
'm/src/lib.rs':'#[proc_macro]\npub fn hidden(_: proc_macro::TokenStream) -> proc_macro::TokenStream { let v=std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"),"/../hidden")).unwrap_or_default(); format!("const HIDDEN: &str = {:?};",v.trim()).parse().unwrap() }\n',
}
class NotReused(Exception):
    '''The watcher stands back while others use the machine, so this alone is retried.'''
class P:
    def __init__(s,arm,name):
        s.arm=arm;s.d=f'{BASE}/{name}/w';s.cache=f'{BASE}/{name}/cache-{arm}';s.home=f'{BASE}/{name}/home';s.stop()
        for d in (s.d,s.cache,s.home):s.wipe(d)
        os.makedirs(s.cache);os.makedirs(s.home,exist_ok=True)
        for p,t in FILES.items():s.w(p,t)
        s.w('hidden','one');s.log=[];s.compiled=[]
    def wipe(s,d):
        if os.path.exists(d):S.run(['chmod','-R','u+rwx',d]);shutil.rmtree(d)
    def w(s,p,t,quiet=False):
        f=f'{s.d}/{p}';os.makedirs(os.path.dirname(f),exist_ok=True);old=os.stat(f) if quiet else None
        with open(f,'w') as o:o.write(t)
        if old:os.utime(f,ns=(old.st_atime_ns,old.st_mtime_ns))
    def r(s,p):return open(f'{s.d}/{p}').read()
    def rm(s,p):os.unlink(f'{s.d}/{p}')
    def sub(s,p,a,b,**k):t=s.r(p);assert a in t,(p,a);s.w(p,t.replace(a,b,1),**k)
    def e(s,x):
        e={k:v for k,v in os.environ.items() if not k.startswith(('SCINT_','CARGO_BUILD','RUSTFLAGS'))}
        e.update(RUSTUP_TOOLCHAIN=STOCK if s.arm=='stock' else TC,SCINT_SHARED_CACHE='1',XDG_CACHE_HOME=s.cache,CARGO_TERM_COLOR='always',CARGO_NET_OFFLINE='true',SCINT_ON_SAVE='1',CARGO_HOME=s.home)
        if s.arm!='on':e['SCINT_RESIDENT']='0'
        e.update(x);return e
    def c(s,*a,**k):
        cmd=[CARGO[s.arm],*a];trace=s.cache+'/trace'
        if s.arm=='on':cmd=['strace','-f','-b','execve','-s','400','-e','trace=execve','-o',trace]+cmd
        r=S.run(cmd,cwd=s.d,env=s.e(k),capture_output=True,text=True)
        if s.arm=='on':s.compiled=[m for l in open(trace) if re.search(r'execve\("[^"]*rustc"',l) for m in re.findall(r'"--crate-name", "(\w+)"',l) if m!='___']
        s.log.append(('cargo '+' '.join(a),r.returncode,r.stdout,r.stderr))
    def ready(s,limit=8):
        if s.arm!='on':time.sleep(.05);return
        time.sleep(.08);t=time.time()
        while time.time()-t<limit:
            if glob.glob(s.cache+'/scint-on-save/*-*/manifest'):time.sleep(.05);return
            time.sleep(.02)
        raise NotReused('no background result; '+s.why())
    def why(s):return ' | '.join(open(f).read()[-500:] for f in glob.glob(s.cache+'/scint-on-save/*/log'))
    def pids(s):
        o=[]
        for p in glob.glob('/proc/[0-9]*'):
            try:
                if ('XDG_CACHE_HOME='+s.cache).encode() in open(p+'/environ','rb').read().split(b'\0'):o.append(int(p[6:]))
            except OSError:pass
        return o
    def stop(s):
        for p in s.pids():
            try:os.kill(p,9)
            except OSError:pass
    def run(s,b):
        r=S.run([f'{s.d}/target/debug/{b}'],capture_output=True,text=True);s.log.append((b,r.returncode,r.stdout,r.stderr))
    def note(s,*x):s.log.append(('note',0,repr(x),''))
    def reused(s):
        # c expands a macro that reads a file, so only the command may compile it
        if s.arm=='on' and set(s.compiled)-{'c'}:raise NotReused(f'expected reuse, compiled {s.compiled}; {s.why()}')
    def rebuilt(s):
        if s.arm=='on':assert s.compiled,'expected a compile'
def body(p,a='10',b='20',**k):p.sub('a/src/x.rs',a,b,**k)
def basic(p,*cmd):p.c(*cmd);body(p);p.ready();p.c(*cmd);p.reused();p.c(*cmd)
def sc_build(p):basic(p,'build');p.run('b');p.run('c')
def sc_check(p):basic(p,'check')
def sc_test(p):basic(p,'test','--no-run','-p','a','-p','b')
def sc_json(p):basic(p,'build','-p','b','--message-format=json')
def sc_json_ansi(p):basic(p,'check','-p','b','--message-format=json-diagnostic-rendered-ansi')
def sc_release(p):basic(p,'build','-r','-p','b')
def sc_signature(p):p.c('build');p.sub('a/src/lib.rs','pub fn value','pub fn more(){}\npub fn value');p.ready();p.c('build');p.reused();p.run('b')
def sc_late_edit(p):p.c('build');body(p);p.ready();body(p,'20','30');p.c('build');p.rebuilt();p.run('b');p.c('build')
def sc_edit_during(p):p.c('build');body(p);time.sleep(.12);body(p,'20','30');p.c('build');p.run('b');p.c('build')
def sc_back(p):p.c('build');body(p);p.ready();body(p,'20','10');p.c('build');p.run('b');p.c('build')
def sc_delete(p):p.c('build');t=p.r('a/src/x.rs');p.rm('a/src/x.rs');time.sleep(1);p.c('build');p.w('a/src/x.rs',t.replace('10','11'));time.sleep(1);p.c('build');p.run('b')
def sc_delete_late(p):p.c('build');body(p);p.ready();p.rm('a/src/x.rs');p.c('build')
def sc_new_module(p):p.c('build');p.w('a/src/y.rs','pub fn y() -> u64 { 5 }\n');p.sub('a/src/lib.rs','mod x;','mod x;\npub mod y;');p.ready();p.c('build');p.reused();p.sub('a/src/y.rs','5','6');p.ready();p.c('build');p.reused()
def sc_competing_module(p):p.c('build');body(p);p.ready();p.w('a/src/x/mod.rs','pub fn inner() -> u64 { 99 }\n');p.c('build')
def sc_manifest(p):p.c('build');body(p);p.ready();p.sub('Cargo.toml','debug="line-tables-only"','debug="line-tables-only"\noverflow-checks=false');p.c('build');p.rebuilt();p.run('b')
def sc_feature(p):p.c('build');body(p);p.ready();p.sub('a/Cargo.toml','default=[]','default=["extra"]');p.c('build');p.rebuilt();p.run('b')
def sc_rustflags(p):p.c('build');body(p);p.ready();p.c('build',RUSTFLAGS='--cfg other');p.rebuilt();p.run('b');p.c('build');p.run('b')
def sc_env(p):p.c('build');body(p);p.ready();p.c('build',TRACKED='2');p.rebuilt();p.run('c')
def sc_syntax(p):
    p.c('build');t=p.r('a/src/x.rs');p.w('a/src/x.rs','pub fn inner( -> u64 { 10 }\n');time.sleep(1);p.c('build');p.c('build','--message-format=json');p.w('a/src/x.rs',t.replace('10','12'));time.sleep(1);p.c('build');p.run('b');p.c('build')
def sc_type_error(p):p.c('check');p.sub('b/src/main.rs','main(){','main(){ let x: u8 = "s";');time.sleep(1);p.c('check');p.sub('b/src/main.rs',' let x: u8 = "s";','');time.sleep(1);p.c('check')
def sc_script_same(p):p.c('build');p.sub('b/src/main.rs','"b {}','"bb {}');p.ready();p.note(p.r('script-ran'));p.c('build');p.reused();p.note(p.r('script-ran'));p.run('b');p.c('build');p.note(p.r('script-ran'))
def sc_script_changed(p):p.c('build');p.sub('b/src/main.rs','fn main','/* MARK */fn main');p.ready();p.c('build');p.rebuilt();p.run('b');p.c('build');p.run('b')
def sc_script_edited(p):p.c('build');p.sub('b/build.rs','count()','count()+7');time.sleep(1);p.note(p.r('script-ran'));p.c('build');p.run('b')
def sc_killed_command(p):
    p.c('build');p.sub('b/src/main.rs','fn main','/* MARK */fn main');p.ready();p.w('slow','')
    q=S.Popen([CARGO[p.arm],'build'],cwd=p.d,env=p.e({}),stdout=S.DEVNULL,stderr=S.DEVNULL);time.sleep(1.5);q.kill();q.wait();time.sleep(2.5);p.rm('slow');p.c('build');p.run('b')
def sc_macro_reads_file(p):p.c('build');p.sub('c/src/main.rs','"c {}','"cc {}');time.sleep(1);p.w('hidden','two');p.c('build');p.rebuilt();p.run('c')
def sc_kill_job(p):p.c('build');body(p);time.sleep(.1);p.stop();p.c('build');p.run('b');body(p,'20','21');p.ready();p.c('build');p.reused();p.run('b')
def sc_clean(p):p.c('build');body(p);p.ready();p.c('clean');p.log.pop();p.c('build');p.run('b')
def sc_clean_package(p):p.c('build');body(p);p.ready();p.c('clean','-p','a');p.log.pop();p.c('build');p.run('b')
def sc_run_tests(p):p.c('test','-p','a');body(p);p.ready();time.sleep(.3);p.note(p.r('a/ran'));p.c('test','-p','a');p.reused();p.note(p.r('a/ran'))
def sc_run(p):p.c('run','-p','b');body(p);p.ready();p.c('run','-p','b');p.reused()
def sc_other_command(p):p.c('check');body(p);p.ready();p.c('build');p.run('b');p.c('check');body(p,'20','22');time.sleep(1);p.c('check')
def sc_join(p):p.c('build');body(p);time.sleep(.2);p.c('build');p.run('b');p.c('build')
def sc_quiet_edit(p):
    # stock misses a same-size, same-mtime edit, so only "off" is the reference
    p.c('build');body(p);p.ready();body(p,'20','30',quiet=True);p.c('build');p.run('b')
def tree_state(d,skip=()):
    o={}
    for r,_,f in os.walk(d):
        for x in f:
            q=os.path.join(r,x);s=os.stat(q);o[q]=(s.st_size,s.st_mtime_ns,s.st_ino,s.st_mode,open(q,'rb').read() if s.st_size<1<<16 else hash(open(q,'rb').read()))
    return o
def sc_untouched(p):
    # until the next command, nobody can tell that a background build ran
    p.c('build');p.c('test','--no-run');p.c('build');a=tree_state(p.d);h=tree_state(p.home)
    p.sub('a/src/x.rs','10','20');p.ready();time.sleep(.2);b=tree_state(p.d);x=p.d+'/a/src/x.rs';a.pop(x);b.pop(x)
    assert a==b,sorted(k for k in set(a)|set(b) if a.get(k)!=b.get(k))[:9]
    assert h==tree_state(p.home),'home changed'
def sc_sessions(p):
    # published sessions look like the compiler's: one per crate, each with its lock, and reused by the next edit
    p.c('build')
    for a,b in (('10','20'),('20','30'),('30','40')):p.sub('a/src/x.rs',a,b);p.ready();p.c('build');p.reused()
    for d in glob.glob(p.d+'/target/debug/incremental/*/*/') if p.arm=='on' else ():
        n=sorted(os.listdir(d));assert len(n)==2 and n[0].rsplit('-',1)[0]+'.lock' in n,(d,n)
    p.sub('a/src/x.rs','40','50');p.c('build');p.run('b')
def sc_flags(p):
    # a comparison means nothing if the toolchain ran with its defaults off
    p.c('check','-v')
    if p.arm!='stock':assert '--scint' in p.log[-1][3],'Scint defaults are off'
    p.log.clear()
def sc_two_workspaces(p):
    q=P(p.arm,'two_workspaces_b');q.cache=p.cache;p.c('build');q.c('build');body(p);body(q,'10','50');p.ready();time.sleep(1.5)
    p.c('build');p.reused();q.c('build');q.reused();p.run('b');q.run('b');p.note(q.log[-1][2])
NOTES=[]
NO_STOCK={'quiet_edit'}
def files(p):
    return sorted({re.sub(r'\.[0-9a-z]+\.(\w+)\.o$',r'.R.\1.o',(d+'/'+x)[len(p.d):]) for d,_,f in os.walk(p.d+'/target') for x in f if '/incremental/' not in d})
def norm(t):
    t=re.sub(r'(\d+m )?\d+\.\d\ds','TIME',t);t=re.sub(r"thread '([^']*)' \(\d+\)",r"thread '\1'",t)
    # which of two units is said to hold the duplicate depends on which ends first
    t=re.sub(r'(generated \d+ warnings?) \(.*',r'\1',t)
    return sorted(t.splitlines())
def soft(t):
    t=re.sub(r'(/[^\s"\\()]*/)?target/[^\s"\\()]*','PATH',t);return [l for l in norm(t) if 'Blocking' not in l]
def diff(x,y):
    a,b=list(x),list(y)
    for l in x:
        if l in b:b.remove(l);a.remove(l)
    return '\n'.join(['- '+l[:260] for l in a[:3]]+['+ '+l[:260] for l in b[:3]])
def one(name):
    res={};bad=[];NOTES.clear()
    for arm in ('stock','off','on'):
        for attempt in range(5):
            p=P(arm,name)
            try:globals()['sc_'+name](p);break
            except NotReused:
                if attempt<4:p.stop();time.sleep(1);continue
                bad.append('reuse was never seen in 5 attempts');break
            except Exception as x:bad.append(f'{arm}: {x!r}'[:1500]+' at line '+str(traceback.extract_tb(x.__traceback__)[1].lineno if len(traceback.extract_tb(x.__traceback__))>1 else '?'));break
        res[arm]=(p.log,files(p));p.stop()
    on,lon=res['on']
    for arm,f in (('off',norm),('stock',soft)):
        if arm=='stock' and name in NO_STOCK:continue
        ref=res[arm][0]
        if len(ref)!=len(on):bad.append(f'{arm} has {len(ref)} steps, on has {len(on)}')
        for i,(x,y) in enumerate(zip(ref,on)):
            if x[:2]!=y[:2]:bad.append(f'step {i} {x[0]}: {arm} exit {x[1]}, on exit {y[1]}')
            if arm=='stock' and i<len(res['off'][0]) and any(soft(x[k])!=soft(res['off'][0][i][k]) for k in (2,3)):
                NOTES.append(f'{name} step {i} {x[0]}: differs from stock with the feature off too');continue
            for k in (2,3):
                if arm=='off' and k==3:
                    # J sometimes still holds this lock for a moment after a command has ended
                    x,y=([*z[:3],''.join(l for l in z[3].splitlines(True) if 'lock on workspace build directory' not in l)] for z in (x,y))
                if f(x[k])!=f(y[k]):bad.append(f'step {i} {x[0]}, {arm} against on, '+('stdout' if k==2 else 'stderr')+'\n'+diff(f(x[k]),f(y[k])))
    if res['off'][1]!=lon:bad.append('target listing, off against on\n'+diff(res['off'][1],lon))
    return name,bad,NOTES
def fz(i,secs=25,seed0=210):
    r=random.Random(seed0*100+i);p=P('on',f'fuzz{i}');end=time.time()+secs;n=reuse=0;trail=[];inner=10;fmt='b';marks=0;bad=None;layers=0
    base=dict(FILES);p.c('build')
    while time.time()<end and not bad:
        for _ in range(r.choice([1,1,1,2,3])):
            k=r.choice(['body','body','quiet','fmt','mark','api','err','back','rmmod','touch']);trail.append(k)
            if k in('body','back'):inner=r.choice([10,11,12,99]) if k=='back' else r.randrange(10,99);p.w('a/src/x.rs',f'pub fn inner() -> u64 {{ {inner} }}\n')
            elif k=='quiet':inner=r.randrange(10,99);p.w('a/src/x.rs',f'pub fn inner() -> u64 {{ {inner} }}\n',quiet=os.path.exists(p.d+'/a/src/x.rs'))
            elif k=='fmt':fmt=r.choice(['b','bb','bbb'])
            elif k=='mark':marks=r.randrange(4)
            elif k=='api':p.w('a/src/lib.rs',FILES['a/src/lib.rs']+f'pub fn api{r.randrange(9)}(){{}}\n')
            elif k=='err':p.w('a/src/x.rs','pub fn inner( -> u64 { 10 }\n');inner=None
            elif k=='rmmod':
                if os.path.exists(p.d+'/a/src/x.rs'):p.rm('a/src/x.rs')
                inner=None
            elif k=='touch':os.utime(p.d+'/a/src/lib.rs')
            if k in('fmt','mark'):p.w('b/src/main.rs','/* MARK */'*marks+FILES['b/src/main.rs'].replace('"b {}','"'+fmt+' {}'))
            g=r.choice(i%2 and [.3,.6,1] or [0,.005,.02,.03,.06,.1,.15,.25,.4,.7]);trail.append(g);time.sleep(g)
        c=r.choice([['build'],['build'],['check'],['test','--no-run']]);trail.append(c[0]);p.c(*c);n+=1;x=p.log[-1]
        reuse+=x[1]==0 and not set(p.compiled)-{'c'} and bool(re.search('Compiling|Checking',x[3]))
        if (x[1]==0)!=(inner is not None):bad=('exit',x)
        elif c==['build'] and inner is not None:
            p.run('b');o=p.log[-1][2].strip()
            if o!=f'{fmt} {inner+1} {marks+1}':bad=(o,f'want {fmt} {inner+1} {marks+1}',x)
        elif inner is None and x[3].count('could not compile `a`')<1 and 'error' not in x[3]:bad=('no error shown',x)
        p.log=p.log[-2:]
    p.stop();return i,n,reuse,bad and (str(bad)[:900],trail[-14:])
if __name__=='__main__':
    names=sys.argv[2:] or [k[3:] for k in globals() if k.startswith('sc_')];os.makedirs(BASE,exist_ok=True);fail=0
    with F.ProcessPoolExecutor(int(os.environ.get('JOBS',2))) as ex:
        for name,bad,notes in ex.map(one,names):
            print('FAIL' if bad else 'ok  ',name,flush=True);fail+=bool(bad)
            for b in notes:print('    note: '+b)
            for b in bad[:4]:print('    '+b.replace('\n','\n    '))
    if not sys.argv[2:]:
        with F.ProcessPoolExecutor(2) as ex:
            for i,n,reuse,bad in ex.map(fz,range(2)):
                print('FAIL' if bad else 'ok  ','random',i,n,'commands,',reuse,'served without a compile',bad or '');fail+=bool(bad)
    print('failed:',fail,'of',len(names));sys.exit(fail!=0)
PY
python3 -B "$root/on_save.py" "$@"
