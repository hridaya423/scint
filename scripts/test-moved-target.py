#!/usr/bin/env python3
"""A project moved together with its target folder: same crates compiled as stock, same program output.
usage: test-moved-target.py TOOLCHAIN [PROJECT_DIR...]   STOCK=1.100.0 ROOT=/data/mt OTHER=/dev/shm (another file system) CMDS=build,check"""
import os,re,shutil,subprocess,sys,time
from concurrent.futures import ThreadPoolExecutor
ours=sys.argv[1];stock=os.environ.get('STOCK','1.100.0');ROOT=os.environ.get('ROOT','/data/mt');OTHER=os.environ.get('OTHER','/dev/shm')+'/mt';REG=os.environ['CARGO_HOME']
base={k:v for k,v in os.environ.items() if not re.match('RUST(C|FLAGS|DOC)|CARGO_(BUILD|TARGET|INCR|ENC)|SCINT_',k)}|{'CARGO_TERM_COLOR':'never'}
for d in(ROOT,OTHER):shutil.rmtree(d,ignore_errors=True)
def synthetic(d):
    pk=lambda n,x='':f'[package]\nname="{n}"\nversion="0.1.0"\nedition="2021"\n{x}'
    for p,t in {'Cargo.toml':'[workspace]\nresolver="2"\nmembers=["app","lib","mac"]\n','app/Cargo.toml':pk('app','[dependencies]\nlib={path="../lib"}\nmac={path="../mac"}\nserde={version="1",features=["derive"]}\n'),
     'app/build.rs':'fn main(){println!("cargo::rerun-if-changed=data.txt");std::fs::write(std::env::var("OUT_DIR").unwrap()+"/g",std::fs::read("data.txt").unwrap()).unwrap()}\n','app/data.txt':'data',
     'app/src/main.rs':'#[derive(serde::Serialize)] pub struct S{pub a:u8}\nfn main(){println!("{} {} {}",lib::f(),mac::m!(),include_str!(concat!(env!("OUT_DIR"),"/g")))}\n#[test] fn t(){}\n',
     'lib/Cargo.toml':pk('lib','[dependencies]\nitoa="1"\n'),'lib/c.c':'int seven(void){return 7;}\n','lib/build.rs':'use std::process::Command;\nfn main(){let o=std::env::var("OUT_DIR").unwrap();assert!(Command::new("cc").args(["-c","c.c","-fPIC","-o"]).arg(format!("{o}/c.o")).status().unwrap().success());assert!(Command::new("ar").arg("crs").arg(format!("{o}/libseven.a")).arg(format!("{o}/c.o")).status().unwrap().success());println!("cargo::rerun-if-changed=c.c\\ncargo::rustc-link-search=native={o}\\ncargo::rustc-link-lib=static=seven")}\n','lib/src/lib.rs':'unsafe extern "C"{safe fn seven()->i32;}\npub fn f()->String{itoa::Buffer::new().format(34+seven()).to_owned()}\n','mac/Cargo.toml':pk('mac','[lib]\nproc-macro=true\n'),
     'mac/src/lib.rs':'#[proc_macro] pub fn m(_:proc_macro::TokenStream)->proc_macro::TokenStream{"7".parse().unwrap()}\n'}.items():
        p=f'{d}/{p}';os.makedirs(os.path.dirname(p),exist_ok=True);open(p,'w').write(t)
CMDS=[c.split() for c in os.environ.get('CMDS','build,check,build --release,test --no-run').split(',')]
def run(tc,d,h,c):
    t=time.time();q=subprocess.run(['cargo','+'+tc,*c],cwd=d,env=base|{'CARGO_HOME':h},capture_output=True,text=True);t=time.time()-t
    if q.returncode:raise SystemExit(f'{tc} {d} {c}\n{q.stderr[-1500:]}')
    return sorted(re.findall(r'^ *(?:Compiling|Checking) (\S+)',q.stderr,re.M)),t
MOVES={'renamed':lambda a,b,o:os.rename(a,b),'copied elsewhere':lambda a,b,o:subprocess.run(['cp','-a',a,b],check=True),'other disk':lambda a,b,o:subprocess.run(['mv',a,o],check=True),
 'tarball':lambda a,b,o:(os.makedirs(b),subprocess.run(f'tar cf - -C {a} . | tar xf - -C {b}',shell=True,check=True),shutil.rmtree(a))}
def case(j):
    src,move,tc=j;n=os.path.basename(src) if src else 'path-crates';k=f'{n}-{move}-{tc}'.replace(' ','-');R=f'{ROOT}/{k}';a,b,o=R+'/a/p',R+'/b/deeper/renamed',f'{OTHER}/{k}/p';h=R+'/h'
    for d in(h,R+'/b/deeper',os.path.dirname(o)):os.makedirs(d)
    os.symlink(REG+'/registry',h+'/registry');synthetic(a) if not src else shutil.copytree(src,a,symlinks=True,ignore=shutil.ignore_patterns('target','.git'))
    for c in CMDS:run(tc,a,h,c)
    time.sleep(1.1);MOVES[move](a,b,o);d=o if move=='other disk' else b
    r=[run(tc,d,h,c) for c in CMDS]
    out=subprocess.run([d+'/target/debug/app'],capture_output=True,text=True).stdout if not src else ''
    again=[len(run(tc,d,h,c)[0]) for c in CMDS];shutil.rmtree(R);shutil.rmtree(os.path.dirname(o),ignore_errors=True)
    return [x[0] for x in r],[round(x[1]*1000) for x in r],out,again
jobs=[(s,m,t) for s in[None]+[p.rstrip('/') for p in sys.argv[2:]] for m in MOVES for t in(stock,ours)]
with ThreadPoolExecutor(int(os.environ.get('JOBS','6'))) as pool:res=dict(zip(jobs,pool.map(case,jobs)))
bad=0;print('compiled after the move:',CMDS,'(ms)')
for s,m,t in jobs:
    if t!=ours:continue
    A,B=res[s,m,stock],res[s,m,ours];ok=all(len(y)<=len(x) for x,y in zip(A[0],B[0])) and A[2]==B[2] and not any(B[3]);bad+=not ok
    print(('ok  ' if ok else 'FAIL'),(os.path.basename(s) if s else 'path-crates').ljust(12),m.ljust(17),'stock',[len(x) for x in A[0]],A[1],'ours',[len(x) for x in B[0]],B[1],'' if ok else (B[0],A[2],B[2],B[3]))
print('FAIL' if bad else 'PASS');sys.exit(bool(bad))
