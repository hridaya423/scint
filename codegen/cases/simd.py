# simd.py: a program that puts every vector intrinsic of vectors.rs to use, 60 functions of each group, results printed.
import random
random.seed(7); r=random
print('''#![feature(core_intrinsics, repr_simd, portable_simd)]
#![allow(internal_features, non_camel_case_types, unused)]
use std::intrinsics::simd::*; use std::simd::Simd; use std::hint::black_box as bb;
#[repr(simd)] struct Shuffle<const N: usize>([u32; N]);
struct R(u64); impl R { fn b(&mut self) -> u8 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; let k = (self.0 >> 9) as u8; match k & 7 { 0 => 0, 1 => 255, 2 => 128, 3 => 127, _ => (self.0 >> 32) as u8 } } }
trait A: Sized { fn new(r: &mut R) -> Self; fn show(self) -> String; }
macro_rules! a { ($($t:ty, $n:literal, $f:expr);*) => { $(impl A for Simd<$t, $n> { fn new(r: &mut R) -> Self { Simd::from_array(std::array::from_fn(|_| <$t>::from_ne_bytes(std::array::from_fn(|_| r.b())))) } fn show(self) -> String { self.to_array().iter().map(|x| $f(*x)).collect::<Vec<_>>().join(" ") } })* } }''')
ints=[(s,w) for s in 'iu' for w in (8,16,32,64)]
imp=[]
for s,w in ints:
    for tot in (64,128,256,512):
        if tot//w>=2: imp.append(f'{s}{w},{tot//w},|x:{s}{w}| format!("{{x:x}}")')
for w in (32,64):
    for tot in (64,128,256):
        if tot//w>=2: imp.append(f'f{w},{tot//w},|x:f{w}| if x.is_nan() {{ "nan".to_string() }} else {{ format!("{{:x}}", x.to_bits()) }}')
print('a!{'+';'.join(imp)+'}')
fns=[]
def V(t,n): return f'Simd<{t},{n}>'
def fn(args,ret,body,feat=None,scalar=None):
    k=len(fns); at=f'#[target_feature(enable="{feat}")] ' if feat else ''
    print(f'{at}#[inline(never)] fn f{k}({", ".join(f"a{i}: {t}" for i,t in enumerate(args))}) -> {ret} {{ unsafe {{ {body} }} }}')
    fns.append((args,scalar))
F=[None,None,'ssse3','sse4.1']
for tot in (128,256):
    for s,w in ints+[('f',32),('f',64)]:
        t=f'{s}{w}'; n=tot//w; v=V(t,n); m=V(f'i{w}',n)
        for f in F[1:]+(['avx2'] if tot==256 else []):
            for op in ['add','sub','mul']+(['div'] if s=='f' else ['and','or','xor','saturating_add','saturating_sub']):
                fn([v,v],v,f'simd_{op}(a0,a1)',f)
            for op in ['eq','ne','lt','le','gt','ge']: fn([v,v],m,f'simd_{op}(a0,a1)',f)
        for f in (None,'avx2') if tot==256 else (None,): fn([v,v,v],v,'simd_select(simd_lt::<_,%s>(a0,a1),a1,a2)'%m,f)
        for k in range(min(n,8)):
            k=r.randrange(n); fn([v],t,f'simd_extract(a0,{k})',None,1); fn([v,v],v,f'simd_insert(a0,{k},simd_extract::<_,{t}>(a1,{r.randrange(n)}))')
        if s!='f':
            for k in {0,1,w//2,w-1,r.randrange(w)}:
                for op in ('shl','shr'): fn([v],v,f'simd_{op}(a0,Simd::<{t},{n}>::splat({k} as {t}))')
            for op in ('shl','shr'):
                for by in (f'simd_and(a1,Simd::<{t},{n}>::splat({w-1} as {t}))',f'Simd::<{t},{n}>::splat(simd_extract::<_,{t}>(a1,1) & ({w-1} as {t}))',f'Simd::<{t},{n}>::from_array([{",".join(str(r.randrange(w)) for _ in range(n))}])'):
                    for f in (None,'avx2'): fn([v,v],v,f'simd_{op}(a0,{by})',f)
            for w2 in (8,16,32,64):
                if 64<=n*w2<=512:
                    for f in (None,'avx2'): fn([v],V(f'{s}{w2}',n),'simd_cast(a0)',f)
            fn([m],f'i{w}','simd_reduce_or(a0)',None,1); fn([m],f'i{w}','simd_reduce_and(a0)',None,1)
            if n in (8,16,32):
                for f in (None,'avx2'): fn([v,v],f'u{n}',f'simd_bitmask(simd_eq::<_,{m}>(a0,a1))',f,1)
            if n==4 or n==2: fn([v,v],'u8',f'simd_bitmask(simd_eq::<_,{m}>(a0,a1))',None,1)
            if w==32 : fn([V('i32',n)],V('f32',n),'simd_cast(a0)')
        else:
            for op in ['fsqrt','fabs','floor','ceil','trunc','round','round_ties_even']:
                for f in [None,'sse4.1']: fn([v],v,f'simd_{op}(a0)',f)
            fn([v,v,v],v,'simd_fma(a0,a1,a2)')
        pats=[]
        for q in range(120):
            kind=r.randrange(12); N=2*n; L=128//w
            if kind==0: p=[r.randrange(N) for _ in range(n)]
            elif kind==1: p=[r.randrange(n) for _ in range(n)]
            elif kind==2: c=r.randrange(N); p=[(c+i)%N for i in range(n)]
            elif kind==3: h=r.randrange(2)*(L//2); p=[(i//L)*L+h+(i%L)//2+(i%2)*n for i in range(n)]
            elif kind==4: h=r.randrange(2)*(L//2); p=[(i//L)*L+h+(i%L)//2+(1-i%2)*n for i in range(n)]
            elif kind==5: p=[i+n*r.randrange(2) for i in range(n)]
            elif kind==6: p=list(range(n))[::-1]
            elif kind==7: g=r.choice([g for g in (1,2,4,8) if g*w<=64]); p=[(i//g*g)+g-1-i%g for i in range(n)]
            elif kind==8: h=r.randrange(2)*(L//2); p=[(i//L)*L+h+(i%L)//2 for i in range(n)]
            elif kind==9: q4=[r.randrange(L//2) for _ in range(L//2)]+[L//2+r.randrange(L//2) for _ in range(L//2)]; p=[(i//L)*L+q4[i%L] for i in range(n)]
            elif kind==10: a=r.randrange(2); p=[(i//L)*L+r.randrange(L)+n*(a^(i%L>=L//2)) for i in range(n)]
            else: c=r.randrange(L); p=[(i//L)*L+(i%L+c)%L+(n if i%L+c>=L else 0) for i in range(n)]
            pats.append(p)
        for p in pats:
            for f in ((None,'ssse3') if tot==128 else ('ssse3','avx2')):
                z=r.random()
                a,b=('a0','a1') if z<.7 else (('a0',f'std::mem::zeroed::<{v}>()') if z<.85 else (f'std::mem::zeroed::<{v}>()','a1'))
                fn([v,v],v,f'simd_shuffle::<_,_,{v}>({a},{b},const {{ Shuffle([{",".join(map(str,p))}]) }})',f)
for k,(args,sc) in enumerate(fns):
    c=', '.join('bb(A::new(r))' for _ in args)
    print(f'fn m{k}(r: &mut R) {{ for _ in 0..6 {{ let v = unsafe {{ f{k}({c}) }}; println!("{k} {{}}", '+('format!("{v:?}")' if sc else 'v.show()')+'); } }')
print('fn main() { let mut r = R(88172645463325252); '+' '.join(f'm{k}(&mut r);' for k in range(len(fns)))+' }')
