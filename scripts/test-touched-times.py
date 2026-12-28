#!/usr/bin/env python3
"""After an edit, is a crate compiled again that stock Cargo keeps?

usage: test-touched-times.py TOOLCHAIN [EDITS=10] [STOCK=1.100.0]    ROOT=folder for the work

In each of 60 pairs `kept` is skipped because its dependency's interface did not change, and `after`
is compiled right behind it. If `kept` gets a time from another clock than written files do, `after`
looks older than its dependency and the next command compiles it again. The many pairs make a gap of
a few milliseconds certain to show. Exit 0: no crate compiled again. Exit 1: some were, or an edit
did not do what it should."""
import os,re,shutil,subprocess,sys
tool,edits,stock=sys.argv[1],int((sys.argv[2:3] or ['10'])[0]),(sys.argv[3:4] or ['1.100.0'])[0]
root=os.path.join(os.environ.get('ROOT','/tmp'),'touched-times');N=60
env={k:v for k,v in os.environ.items() if not k.startswith('SCINT_')}
def write(path,text):
    os.makedirs(os.path.dirname(path),exist_ok=True)
    with open(path,'w') as f:f.write(text)
def crate(d,name,deps,body):
    write(f'{d}/{name}/Cargo.toml',f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2021"\n[dependencies]\n'+''.join(f'{x}={{path="../{x}"}}\n' for x in deps));write(f'{d}/{name}/src/lib.rs',body)
def body(k):return f'pub fn b() -> u32 {{ let x = {k}; x }}\n'
def face(k):return f'pub struct F{k};\npub fn f() -> [u8; {k}] {{ [0; {k}] }}\n'
def cargo(t,d,mode):
    r=subprocess.run(['cargo','+'+t,*mode,'--offline'],cwd=d,env=env|{'CARGO_TARGET_DIR':d+'/target'},capture_output=True,text=True)
    if r.returncode:sys.exit(f'{t} {mode} failed\n{r.stderr[-3000:]}')
    return sorted(re.findall(r'^ +(?:Compiling|Checking) (\S+)',r.stderr,re.M))
bad=0
for mode in(['check'],['build'],['test','--no-run']):
    again={}
    for t in(tool,stock):
        d=f'{root}/{t}-{mode[0]}';shutil.rmtree(d,ignore_errors=True)
        write(d+'/Cargo.toml','[workspace]\nresolver="2"\nmembers=["*"]\nexclude=["target"]\n')
        crate(d,'body',[],body(1));crate(d,'face',[],face(1))
        for i in range(N):
            crate(d,f'kept{i}',['body'],'pub fn k() -> u32 { body::b() }\n')
            crate(d,f'after{i}',[f'kept{i}','face'],f'pub fn a() -> usize {{ kept{i}::k() as usize + face::f().len() }}\n')
        cargo(t,d,mode);again[t]=0
        for k in range(2,2+edits):
            write(d+'/body/src/lib.rs',body(k));write(d+'/face/src/lib.rs',face(k))
            edited=cargo(t,d,mode)
            if not any(x.startswith('after') for x in edited):bad+=1;print('NOTHING COMPILED after the edit',t,mode)
            again[t]+=len(cargo(t,d,mode))
    wrong=again[tool]>again[stock];bad+=wrong
    print(f"{' '.join(mode):14} {edits} edits, compiled again without an edit: {tool} {again[tool]}, {stock} {again[stock]}",'FAIL' if wrong else 'ok',flush=True)
print('PASS' if not bad else 'FAIL');sys.exit(bool(bad))
