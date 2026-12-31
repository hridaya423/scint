#!/usr/bin/env python3
"""test-linker-choice.py TOOLCHAIN [STOCK]: an explicit choice of a linker must reach the same linker as with stock Cargo.
Wild may only stand in where stock takes its own LLD without being asked. Native x86-64 Linux, needs gcc and GNU ld."""
import concurrent.futures as C,os,re,shutil,subprocess,sys,tempfile
new,stock=sys.argv[1],(sys.argv+['1.100.0'])[2]; W=tempfile.mkdtemp(prefix='linker-choice-'); T='x86_64-unknown-linux-gnu'; UP='CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_'
def write(p,s,x=False):
    os.makedirs(os.path.dirname(p),exist_ok=True); open(p,'w').write(s)
    if x: os.chmod(p,0o755)
# Linkers that note their name and leave the work to GNU ld; gold and mold need not be installed.
ld=shutil.which('ld.bfd') or shutil.which('ld'); B=W+'/tools'
for n in('gold','mold'): write(f'{B}/path/ld.{n}',f'#!/bin/sh\necho {n} >>"$TRACE"\nexec {ld} "$@"\n',True)
for n in('bfd','lld'): write(f'{B}/own/ld.{n}',f'#!/bin/sh\necho own-{n} >>"$TRACE"\nexec {ld} "$@"\n',True)
write(B+'/mycc','#!/bin/sh\necho mycc >>"$TRACE"\nexec cc "$@"\n',True)
write(B+'/bfdcc','#!/bin/sh\necho bfdcc >>"$TRACE"\nexec cc "$@" -fuse-ld=bfd\n',True)
write(B+'/map.ld','SECTIONS { .extra : { *(.extra) } } INSERT AFTER .data;\n'); write(B+'/tfile',f'-Wl,-T,{B}/map.ld\n'); write(B+'/v.map','V { global: q_f; local: *; };\n'); write(B+'/dyn.map','{ q_f; };\n'); write(B+'/order','main\n')
write(B+'/c.c','int c_f(void){return 5;}\n'); subprocess.run(f'cd {B} && cc -O1 -fPIC -c c.c -o c.o && ar rcs libc_f.a c.o && cc -shared -o libc_s.so c.o',shell=True,check=True)
write(B+'/args','-fuse-ld=bfd\n')
b=lambda *a,k='link-arg': dict(build=[f'cargo:rustc-{k}={x}' for x in a])
CASES={ # name: what the project asks for; wild=True where stock is not asked and Wild may stand in
 'nothing':dict(wild=True), 'nothing, --target':dict(wild=True,args=['--target',T]), 'build script: -Wl,-z,now':dict(wild=True,**b('-Wl,-z,now')),
 'build script: bfd':b('-fuse-ld=bfd'), 'build script: gold':b('-fuse-ld=gold'), 'build script: mold':b('-fuse-ld=mold'), 'build script: lld':b('-fuse-ld=lld'),
 'build script: -B':b(f'-B{B}/own'), 'build script: -B, two arguments':b('-B',B+'/own'), 'build script: -B and bfd':b(f'-B{B}/own','-fuse-ld=bfd'), 'build script: @file':b(f'@{B}/args'),
 'build script: bfd, --target':dict(args=['--target',T],**b('-fuse-ld=bfd')), 'build script: bfd, release':dict(args=['--release'],**b('-fuse-ld=bfd')),
 'build script: bfd added later':dict(later=True,**b('-fuse-ld=bfd')), 'build script: bfd taken away':dict(wild=True,before=['cargo:rustc-link-arg=-fuse-ld=bfd'],build=['cargo:rustc-cfg=x']),
 'build script: bfd for bins':b('-fuse-ld=bfd',k='link-arg-bins'), 'build script: bfd for one bin':b('p=-fuse-ld=bfd',k='link-arg-bin'),
 'failed cdylib with parallel consumers':dict(args=['-j16'],**b('-Wl,--invalid-scint-link-option',k='cdylib-link-arg')),
 'build script: bfd for tests only':b('-fuse-ld=bfd',k='link-arg-tests'), 'build script: bfd for examples only':b('-fuse-ld=bfd',k='link-arg-examples'), 'build script: bfd for cdylib only':b('-fuse-ld=bfd',k='cdylib-link-arg'),
 **{'plain: '+' '.join(x).replace(B,''):dict(wild=True,plain=True,**b(*x)) for x in (['-Wl,-z,relro'],['-Wl,-z,relro,-z,now'],['-Wl,-z,noexecstack'],['-Wl,-z,origin'],['-Wl,-rpath,$ORIGIN/lib'],['-Wl,-rpath=/a:/b'],['-Wl,-soname,libq.so.1'],['-Wl,--as-needed','-lm'],['-Wl,--gc-sections'],['-pthread'],['-L'+B,'-lc_s','-Wl,-rpath,'+B],[B+'/c.o'],[B+'/libc_f.a'],[B+'/libc_s.so','-Wl,-rpath,'+B])},
 **{'to LLD: '+' '.join(x).replace(B,''):b(*x) for x in ([f'-T{B}/map.ld'],['-T',B+'/map.ld'],[f'-Wl,-T,{B}/map.ld'],[f'-Wl,--script={B}/map.ld'],[f'@{B}/tfile'],[B+'/map.ld'],['-Wl,--defsym=zz=0x10'],['-Wl,-z,now,-T,'+B+'/map.ld'],['-Wl,--wrap=getenv'],['-Wl,--section-start=.extra=0x900000'],['-Wl,-Ttext=0x800000'],[f'-Wl,--version-script={B}/v.map'],[f'-Wl,--dynamic-list={B}/dyn.map'],[f'-Wl,--symbol-ordering-file={B}/order'],['-Wl,--icf=all'],['-Wl,--emit-relocs'],['-Wl,-z,lazy'],['-Wl,-z,nodelete'],['-Wl,--no-as-needed','-lm'],['-Wl,--export-dynamic'],['-rdynamic'],['-Wl,-z,execstack'],['-Wl,-z,max-page-size=65536'],['-Wl,-z,separate-code'],['-Wl,-z,muldefs'],['-Wl,--build-id=sha1'],['-Wl,--hash-style=sysv'],['-Wl,-Bsymbolic'],['-Wl,--no-gc-sections'],['-Wl,--strip-debug'],['-s'],['-static-pie'],['-Wl,--print-map'],['-Xlinker','--icf=all'],['-r'])},
 'config rustflags: bfd':dict(config='[build]\nrustflags=["-Clink-arg=-fuse-ld=bfd"]'), 'config target rustflags: bfd':dict(config=f'[target.{T}]\nrustflags=["-C","link-arg=-fuse-ld=bfd"]'),
 'config cfg rustflags: bfd':dict(config="[target.'cfg(unix)']\nrustflags=[\"-Clink-args=-fuse-ld=bfd\"]"), 'config linker':dict(config=f'[target.{T}]\nlinker="{B}/mycc"'), 'config linker, cfg':dict(config=f"[target.'cfg(unix)']\nlinker=\"{B}/bfdcc\""),
 'RUSTFLAGS: bfd':dict(env={'RUSTFLAGS':'-Clink-arg=-fuse-ld=bfd'}), 'RUSTFLAGS: -B':dict(env={'RUSTFLAGS':f'-Clink-arg=-B{B}/own'}), 'RUSTFLAGS: linker':dict(env={'RUSTFLAGS':f'-Clinker={B}/bfdcc'}),
 'RUSTFLAGS: -Clinker-features=-lld':dict(env={'RUSTFLAGS':'-Clinker-features=-lld'}), 'RUSTFLAGS: -Clink-self-contained=-linker':dict(env={'RUSTFLAGS':'-Clink-self-contained=-linker'}),
 'CARGO_ENCODED_RUSTFLAGS: mold':dict(env={'CARGO_ENCODED_RUSTFLAGS':'-C\x1flink-arg=-fuse-ld=mold'}), 'CARGO_TARGET_*_LINKER':dict(env={UP+'LINKER':B+'/mycc'}), 'CARGO_TARGET_*_RUSTFLAGS: gold':dict(env={UP+'RUSTFLAGS':'-Clink-arg=-fuse-ld=gold'}),
 '--config linker':dict(args=['--config',f'target.{T}.linker="{B}/bfdcc"']), 'cargo rustc -- -Clinker':dict(rustc=[f'-Clinker={B}/bfdcc']), 'cargo rustc -- -Clink-arg bfd':dict(rustc=['-Clink-arg=-fuse-ld=bfd']),
 'cargo rustc -- -Clinker-features':dict(rustc=['-Clinker-features=-lld']),
}
def kind(f):
    c=subprocess.run(['readelf','-p','.comment',f],capture_output=True,text=True).stdout
    return 'Wild' if 'Wild' in c else 'LLD' if 'LLD' in c else 'GNU ld'
def facts(f):
    d=subprocess.run(['readelf','-Wd',f],capture_output=True,text=True).stdout; l=subprocess.run(['readelf','-Wl',f],capture_output=True,text=True).stdout; s=subprocess.run(['nm','-D','--defined-only',f],capture_output=True,text=True).stdout
    tags=sorted(re.sub(r'^ 0x\w+ ','',x).strip() for x in d.splitlines() if re.search(r'\((NEEDED|RPATH|RUNPATH|SONAME|FLAGS|FLAGS_1|BIND_NOW|SYMBOLIC|TEXTREL)\)',x)); stack=re.findall(r'GNU_STACK.* (R?W?E?) +0x',l)
    return [re.sub(r'\s+',' ',x) for x in tags]+['stack '+''.join(stack),'relro '+str('GNU_RELRO' in l),'pie '+str('Entry point' in l and ' DYN ' in l)]+sorted(' '.join(x.split()[1:]) for x in s.splitlines())
def one(name,c,tc):
    d=f"{W}/{list(CASES).index(name)}-{re.sub('[^a-z0-9]+','-',name.lower())}-{'stock' if tc==stock else 'new'}"; p=d+'/p'; tr=d+'/trace'
    write(p+'/Cargo.toml','[package]\nname="p"\nversion="0.1.0"\nedition="2021"\n[lib]\nname="q"\ncrate-type=["rlib","cdylib"]\n[workspace]\n')
    write(p+'/src/lib.rs','/// ```\n/// assert_eq!(q::f(), 7);\n/// ```\npub fn f() -> i32 { 7 }\n#[test] fn t() { assert_eq!(f(), 7); }\n#[no_mangle] pub extern "C" fn q_f() -> i32 { 7 }\n'); write(p+'/src/main.rs','fn main() { println!("{}", q::f()); }\n'); write(p+'/examples/e.rs','fn main() { println!("{}", q::f()); }\n'); write(p+'/tests/i.rs','#[test] fn i() { assert_eq!(q::f(), 7); }\n')
    def script(l): write(p+'/build.rs','fn main() {\n'+''.join(f'println!("{x}");\n' for x in l)+'}\n')
    if c.get('build'): script(c.get('before',[]) if c.get('later') or c.get('before') else c['build'])
    if c.get('config'): write(p+'/.cargo/config.toml',c['config']+'\n')
    e={k:v for k,v in os.environ.items() if not re.match('RUSTFLAGS|CARGO_ENCODED|CARGO_TARGET|CARGO_BUILD|RUSTC',k)}; e.update(SCINT_SHARED_CACHE='0',SCINT_TARGET_SEED='0',CARGO_TARGET_DIR=d+'/t',TRACE=tr,PATH=B+'/path:'+e['PATH'],CARGO_TERM_COLOR='never'); e.update(c.get('env',{})); a=c.get('args',[])
    def run(*x): 
        r=subprocess.run(['cargo','+'+tc,*x],cwd=p,env=e,capture_output=True,text=True)
        if r.returncode: out['exit '+x[0]]=r.returncode; sys.stderr.write(r.stderr[-600:] if os.environ.get('SHOW') else '')
        return r
    out={}; prof='release' if '--release' in a else 'debug'; t=d+'/t/'+(T+'/' if '--target' in a else '')+prof
    if 'rustc' in c: run('rustc','--offline','--bin','p',*a,'--',*c['rustc'])
    else:
        if c.get('later') or c.get('before'): run('build','--offline',*a); script(c['build'])
        run('build','--offline','--bins','--lib','--examples',*a)
        r=run('test','--offline',*a); out['tests']=re.findall(r'test result: \w+\. \d+ passed; \d+ failed',r.stdout); exe=re.findall(r'Running tests/i\.rs \((.+?)\)',r.stderr)
    F={'bin':t+'/p','cdylib':t+'/libq.so','example':t+'/examples/e'}
    if 'rustc' not in c: F['test']=os.path.join(p,exe[0]) if exe else ''
    for k,f in F.items():
        out[k]=kind(f) if os.path.exists(f) else 'absent'
        if os.path.exists(f) and (c.get('plain') or name=='nothing'): out['facts '+k]=facts(f)
    if os.path.exists(F['bin']): out['runs']=subprocess.run([F['bin']],capture_output=True,text=True).stdout.strip()
    out['asked']=sorted(set(open(tr).read().split())) if os.path.exists(tr) else []
    if not out.get('exit build'): shutil.rmtree(d,ignore_errors=True)
    return out
bad=0
with C.ThreadPoolExecutor(int(os.environ.get('JOBS','6'))) as X:
    R={(n,t):X.submit(one,n,c,t) for n,c in CASES.items() for t in(stock,new)}
    for n,c in CASES.items():
        s,o=R[n,stock].result(),R[n,new].result(); wild=0
        for k in s.keys()|o.keys():
            x,y=s.get(k),o.get(k)
            if x==y: continue
            if k in('bin','cdylib','example','test') and x=='LLD' and y=='Wild' and (c.get('wild') or ' for ' in n): wild+=1; continue
            bad+=1
            if k[:5]=='facts': x,y=[a for a in x if a not in y][:12],[a for a in y if a not in x][:12]
            print(f'FAIL {n}: {k}: only stock {x}, only ours {y}')
        if c.get('wild') and not wild: bad+=1; print(f'FAIL {n}: Wild was not used, {o}')
        print(f"{n:42} stock {s.get('bin')} {s.get('asked') or ''} | ours {o.get('bin')} {o.get('asked') or ''}",flush=True)
shutil.rmtree(W,ignore_errors=True); print('kinds seen:',sorted({k for r in R.values() for k in r.result()})); print(f'{len(CASES)} ways, {bad} faults'); sys.exit(bad>0)
