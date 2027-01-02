#!/usr/bin/env python3
"""test-early-start-errors.py TOOLCHAIN [STOCK=1.100.0]: b <- c <- d <- a, b is slow and fails in one phase, c and d may be
wrong as well. With early start on, Cargo must print and return exactly what stock does, also for messages as JSON."""
import itertools,json,os,re,shutil,subprocess as sp,sys,tempfile
from concurrent.futures import ThreadPoolExecutor
tc=sys.argv[1]; stock=sys.argv[2] if len(sys.argv)>2 else '1.100.0'; T=tempfile.mkdtemp(prefix='early-errors-'); N=int(os.environ.get('BODIES','900'))
if sys.platform == "darwin":
    # Cargo reports the physical APFS spelling of its cwd, even for a mixed-case TMPDIR.
    T = sp.check_output(["/bin/pwd", "-P"], cwd=T, text=True).rstrip("\n")
SYS={t:sp.check_output(['rustc','+'+t,'--print','sysroot'],text=True).strip() for t in(tc,stock)}
fill=''.join(f'pub fn f{i}(v:&mut Vec<u64>,s:&str)->Option<u64>{{let m:std::collections::HashMap<u64,String>=v.iter().map(|x|(*x+{i},s.to_string())).collect();m.keys().max().copied()}}\n' for i in range(N))
B={'clean':'','type':'fn z()->u32{"no"}','two':'fn y()->u32{"no"}\nfn z()->u32{1u8}','borrow':'fn z(){let mut v=vec![1];let r=&v[0];v.push(2);println!("{r}")}','late':'struct S<T>(T); impl<T> S<T>{const BAD:()=assert!(std::mem::size_of::<T>()==0,"late");fn go(){Self::BAD}}\npub fn z(){S::<u8>::go()}',
 'coherence':'pub trait Q{} impl Q for u8{} impl Q for u8{}','wf':'pub struct W<T>(T); pub fn w(_:W<str>){}','const':'pub const K:u8=[1u8][3];','parse':'fn (','import':'use nothing::here;','overflow':'pub fn z()->u8{ 255u8+1 }','static':'pub static P:&u8=&[1u8][2];','warn':'fn unused(){ let q=1; }','link':'extern "C"{ fn not_there_at_all(); } pub fn n(){ unsafe{not_there_at_all()} }'}
C={'ok':'','type':'fn cz()->u32{"dependent"}','name':'pub fn cn(){ b::missing() }','late':'pub fn cl(){ const{assert!(b::b::<u8>(1)==0 || true)} }','warn':'fn cw(){ let q=1; }'}
def w(p,s): os.makedirs(os.path.dirname(p),exist_ok=True); open(p,'w').write(s)
def in_any_order(text):
    """Stock finishes c and d in either order (3 of 60 builds), so neighbouring library artifacts are sorted. Nothing moves past another line."""
    lib=lambda l: l.startswith('{"reason":"compiler-artifact"') and '"kind":["lib"]' in l
    return '\n'.join(l for k,g in itertools.groupby(text.split('\n'),lib) for l in (sorted(g) if k else g))
def run(name,bk,ck,opts,t,on):
    p=f'{T}/{name}-{t}-{on}'
    def crate(k,dep,src): w(f'{p}/v/{k}/Cargo.toml',f'[package]\nname="{k}"\nversion="1.0.0"\nedition="2021"\n[dependencies]\n{dep}\n'); w(f'{p}/v/{k}/.cargo-checksum.json',json.dumps({'files':{},'package':'0'*64})); w(f'{p}/v/{k}/src/lib.rs',src)
    crate('b','','pub fn b<T>(_:T)->u32{1}\n'+fill+B[bk]); crate('c','b="1"','pub fn c()->u32{b::b(1u8)}\n'+C[ck]); crate('d','c="1"','pub fn d()->u32{c::c()}')
    w(p+'/Cargo.toml','[package]\nname="a"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nd="1"\n[workspace]\n'); w(p+'/src/main.rs','fn main(){println!("{}",d::d())}'+('\nfn local(){ let unused=1; }' if ck=='warn' else ''))
    w(p+'/.cargo/config.toml','[source.crates-io]\nreplace-with="v"\n[source.v]\ndirectory="v"\n')
    out=[]
    for i in range(2): # the second run shows whether a failure left something behind
        r=sp.run(['cargo','+'+t,*opts],cwd=p,env=dict(os.environ,CARGO_NET_OFFLINE='true',SCINT_SHARED_CACHE='0',SCINT_TARGET_SEED='0',SCINT_RESIDENT='0',SCINT_EARLY_START=on),capture_output=True,text=True,timeout=300)
        x=(r.stderr+'\n--\n'+r.stdout).replace(p,'ROOT').replace(SYS[t],'SYSROOT')
        # A rebuilt sysroot has its own source revision. Keep the full path in the comparison.
        x=re.sub(r'("file_name":"/rustc/)[a-f0-9]{40}(/library/)',r'\1HASH\2',x)
        x=re.sub(r'in \d+\.\d+s|in \d+m \d+s','in T',x); x=re.sub(r'-[0-9a-f]{16}|/[0-9a-f]{16}/','-H',x); x=re.sub(r'(?m)^ +Compiling .*\n|^ +Checking .*\n|^warning: build failed, waiting.*\n|^ +Blocking waiting for file lock.*\n|^ +Locking .*\n','',x)
        out.append((r.returncode,in_any_order(x)))
    shutil.rmtree(p,ignore_errors=True); return out
def case(a):
    bk,ck,opts=a; name=f'{bk}-{ck}-{"_".join(o.strip("-") for o in opts)}'
    s=run(name,bk,ck,opts,stock,'0'); m=run(name,bk,ck,opts,tc,'1')
    return name,s==m,s,m,(run(name,bk,ck,opts,tc,'0')==s if s!=m else True)
O=[['build'],['build','--release'],['build','--keep-going'],['build','--message-format=json'],['check'],['test','--no-run'],['build','-j2']]
J=[(b,c,O[(i+j)%len(O)]) for i,b in enumerate(B) for j,c in enumerate(C)]+[(b,'type',o) for b in('type','borrow','late') for o in O]
if 'ONLY' in os.environ: J=[j for j in J if re.search(os.environ['ONLY'],'-'.join(j[:2])+' '+' '.join(j[2]))]
bad=0
with ThreadPoolExecutor(int(os.environ.get('JOBS','5'))) as ex:
    for name,ok,s,m,off in ex.map(case,J):
        if ok: print('ok  ',name,'exit',s[0][0]); continue
        bad+=1; print('FAIL',name,'exit',[x[0] for x in s],[x[0] for x in m],'early start off','matches stock' if off else 'differs too')
        for x,y in zip(s,m):
            if x!=y:
                l=[z for z in itertools.zip_longest(x[1].splitlines(),y[1].splitlines()) if z[0]!=z[1]][:3]
                for p,q in l:
                    p,q=str(p),str(q); k=next((k for k,(e,f) in enumerate(zip(p,q)) if e!=f),0); k=max(0,k-70); print('    stock:',p[k:k+240],'\n    ours: ',q[k:k+240])
                break
print(len(J),'cases,',bad,'differ'); shutil.rmtree(T,ignore_errors=True); sys.exit(bool(bad))
