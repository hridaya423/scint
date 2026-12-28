#!/usr/bin/env python3
"""test-output-timing.py TOOLCHAIN [STOCK=1.100.0]: a slow library b, then c and d on top of it. Every JSON line has to arrive in
stock's order and at most LIMIT (default 50) ms after its crate wrote its files and the crates below it wrote their metadata."""
import collections,glob,itertools,json,os,shutil,subprocess as sp,sys,tempfile,time
from concurrent.futures import ThreadPoolExecutor
tc=sys.argv[1]; stock=sys.argv[2] if len(sys.argv)>2 else '1.100.0'; limit=float(os.environ.get('LIMIT','50'))/1000; T=tempfile.mkdtemp(prefix='output-timing-')
fill=''.join(f'pub fn f{i}(v:&mut Vec<u64>,s:&str)->Option<u64>{{let m:std::collections::HashMap<u64,String>=v.iter().map(|x|(*x+{i},s.to_string())).collect();m.keys().max().copied()}}\n' for i in range(int(os.environ.get('BODIES','900'))))
B={'ok':'','late':'struct S<T>(T); impl<T> S<T>{const BAD:()=assert!(std::mem::size_of::<T>()==0,"late");fn go(){Self::BAD}}\npub fn z(){S::<u8>::go()}'}
def w(p,s): os.makedirs(os.path.dirname(p),exist_ok=True); open(p,'w').write(s)
def run(t,local,b,opts,on):
    p=tempfile.mkdtemp(dir=T); reg=lambda k:'' if not local else f',path="../{k}"'
    for k,dep,src in (('b','','pub fn b()->u32{1}\n'+fill+B[b]),('c','b','pub fn c()->u32{b::b()}\nfn cw(){let q=1;}'),('d','c','pub fn d()->u32{c::c()}\nfn dw(){let q=1;}')):
        w(f'{p}/v/{k}/Cargo.toml',f'[package]\nname="{k}"\nversion="1.0.0"\nedition="2021"\n[dependencies]\n'+(f'{dep}={{version="1"{reg(dep)}}}\n' if dep else '')); w(f'{p}/v/{k}/src/lib.rs',src); w(f'{p}/v/{k}/.cargo-checksum.json',json.dumps({'files':{},'package':'0'*64}))
    w(p+'/Cargo.toml','[package]\nname="a"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nd={version="1"'+(',path="v/d"' if local else '')+'}\n'); w(p+'/src/main.rs','fn main(){println!("{}",d::d())}')
    if not local: w(p+'/.cargo/config.toml','[source.crates-io]\nreplace-with="v"\n[source.v]\ndirectory="v"\n')
    q=sp.Popen(['cargo','+'+t,*opts,'--message-format=json'],cwd=p,env=dict(os.environ,CARGO_NET_OFFLINE='true',SCINT_SHARED_CACHE='0',SCINT_TARGET_SEED='0',SCINT_RESIDENT='0',SCINT_EARLY_START=on),stdout=sp.PIPE,stderr=sp.DEVNULL,text=True); L=[]
    for l in q.stdout:
        n=time.time(); j=json.loads(l)
        if 'target' in j: L.append((j['reason'][9:],j['target']['name'],n))
    q.wait(); M=collections.defaultdict(float)
    for f in glob.glob(p+'/target/**/lib?-*.r*',recursive=True): k=os.path.basename(f)[3]; e=f.rsplit('.',1)[1]; M[k,e]=max(M[k,e],os.stat(f).st_mtime)
    # Only c and d can be held. A check has to wait for the crate below to end, a build for its metadata.
    late=[]; end=dict((k,n) for r,k,n in L if r=='artifact')
    for r,k,n in L:
        if k not in 'cd': continue
        own=max(M[k,'rlib'],M[k,'rmeta']); below='bcd'[:'bcd'.index(k)]
        late.append((n-max([own]+[end.get(x,0) if opts[0]=='check' else M[x,'rmeta'] for x in below]) if own else 99,r,k))
    shutil.rmtree(p); return [x[:2] for x in L],q.returncode,max(late,default=(0,'no','lines'))
def order(L): # two finished crates may end in either order, with stock as well; everything else is fixed
    seq=[x[:2] for x in L]; at=seq.index(('artifact','b')) if ('artifact','b') in seq else len(seq)
    return [x for x in seq if x[0]=='message'],{k:[r for r,q in seq if q==k] for k in 'abcd'},{x for x in seq[:at]}
bad=0; J=list(itertools.product((0,1),B,(['build'],['build','--release'],['build','-j2'],['check']),'01'))
def case(a): local,b,opts,on=a; return a,run(stock,local,b,opts,'0'),run(tc,local,b,opts,on)
with ThreadPoolExecutor(int(os.environ.get('JOBS','3'))) as ex:
    for (local,b,opts,on),s,o in ex.map(case,J):
        same=s[1]==o[1] and order(s[0])==order(o[0]); ok=same and o[2][0]<=limit; bad+=not ok
        print('ok  ' if ok else 'FAIL','local' if local else 'registry',b,*opts,'early',on,'worst line %.0f ms (%s %s), stock %.0f ms (%s %s)'%(o[2][0]*1e3,*o[2][1:],s[2][0]*1e3,*s[2][1:]),'' if same else f'\n   stock {s[:2]}\n   ours  {o[:2]}',flush=True)
shutil.rmtree(T,ignore_errors=True); print(bad,'failed'); sys.exit(bool(bad))
