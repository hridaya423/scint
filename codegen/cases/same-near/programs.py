# programs.py SEED: a program of random functions, each with an equal twin and with one that differs in a single thing.
# Standard output: what they compute. Standard error: "KIND twin=0/1 near=0/1", whether they have the same address.
import random, sys
r = random.Random(int(sys.argv[1])); out = []; calls = []
KINDS = ["constant", "callee", "slot", "align", "location", "alone", "range", "result", "field", "signed", "volatile"]
def body(k, v):
    """The statements; v is 0 for the function and its twin, 1 for the near one."""
    s = random.Random(k); kind = KINDS[k % len(KINDS)]; n = s.choice([3, 5, 8, 17]); c = s.choice([7, 255, 1 << 31, 1 << 33, 65535]); at = s.randrange(3); L = []
    def special():
        d = c + v * s.choice([1, 256, 1 << 20])
        return {"constant": f"x = x.wrapping_mul({d}) ^ {c};", "callee": f"x = x.wrapping_add(helper{2 if v else 1}(x));",
                "slot": f"{{ let mut t = [0u64; {n + v}]; bb(&mut t); t[(x % {n}) as usize] = x; bb(&mut t); x ^= t.iter().fold(size_of_val(&t) as u64, |a, b| a.wrapping_mul(3) ^ b); }}",
                "align": f"{{ let mut t = {'B' if v else 'A'}([x; 8]); bb(&mut t); x = x.wrapping_add(t.0[3] + (&raw const t as u64 & (ALIGN.load(std::sync::atomic::Ordering::Relaxed).wrapping_sub(1)))); }}",
                "location": "x ^= LIST[(x % 9) as usize];",
                "alone": "*p = x; *q = (*q).wrapping_add(5); x = x.wrapping_add(*p); *q ^= x; x ^= *p;",
                "range": "x = x.wrapping_add(if w as u32 > 200 { 1 } else { 2 }).wrapping_add((w as u32 / 3) as u64);",
                "result": f"x ^= make{2 if v else 1}(x) as u64;",
                "field": f"x = x.wrapping_add(s.{'c' if v else 'b'} as u64);",
                "signed": f"x ^= ((x as {'i32' if v else 'u32'}) / 3) as u64;",
                "volatile": f"x ^= unsafe {{ {'(&raw const s.b).read_volatile()' if v else 's.b'} }} as u64;"}[kind]
    for i in range(4):
        L.append(special() if i == at else s.choice([f"x ^= x >> {s.randrange(1, 60)};", f"for i in 0..bb({s.randrange(1, 6)}u64) {{ x = x.wrapping_mul(i | {s.randrange(1, 99)}); }}", f"if x & {1 << s.randrange(8)} == 0 {{ x = helper1(x); }}", f"x = x.rotate_left({s.randrange(1, 63)}).wrapping_add(s.a as u64);"]))
    return kind, " ".join(L)
print("""#![allow(warnings)]
use std::hint::black_box as bb;
#[repr(align(8))] struct A([u64; 8]); #[repr(align(64))] struct B([u64; 8]);
#[derive(Clone, Copy)] #[repr(C)] struct S { a: u32, b: u32, c: u32 }
static ALIGN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(8);
static LIST: [u64; 5] = [3, 1, 4, 1, 5];
#[inline(never)] fn helper1(x: u64) -> u64 { bb(x) / 3 + 1 }
#[inline(never)] fn helper2(x: u64) -> u64 { bb(x) / 3 + 2 }
#[inline(never)] fn make1(x: u64) -> u8 { bb(x) as u8 }
#[inline(never)] fn make2(x: u64) -> bool { bb(x) & 1 == 1 }""")
seed = int(sys.argv[1]) * 1000
for k in range(seed, seed + 66):
    for name, v in (("base", 0), ("twin", 0), ("near", 1)):
        kind, text = body(k, v)
        head = "x: u64, s: &S"
        if kind == "alone": head += ", p: *mut u64, q: *mut u64" if v == 0 else ", p: &mut u64, q: &mut u64"
        if kind == "range": head += ", w: u8" if v == 0 else ", w: bool"
        if kind == "alone" and v == 0: text = "unsafe { " + text + " }"
        print(f"#[inline(never)] fn {name}{k}({head}) -> u64 {{ let mut x = x; {text} x }}")
print("fn main() { std::panic::set_hook(Box::new(|i| println!(\"{}\", i.location().unwrap()))); let s = bb(S { a: 11, b: 22, c: 33 });")
for k in range(seed, seed + 66):
    kind = KINDS[k % len(KINDS)]
    print(f"for x in [0u64, 1, 77, 1 << 31, u64::MAX, 0x1234_5678_9abc] {{")
    for name in ("base", "twin", "near"):
        if kind == "align": print(f"ALIGN.store({64 if name == 'near' else 8}, std::sync::atomic::Ordering::Relaxed);")
        if kind == "alone":
            # The pointers may be the same for those that take raw ones.
            print(f"{{ let (mut a, mut b) = (bb(1u64), bb(2u64)); let v = {name}{k}(x, &s, {'&mut a, &mut b' if name == 'near' else '&mut a, &mut b'}); println!(\"{k} {name} {{v}} {{a}} {{b}}\"); }}")
            if name != "near": print(f"{{ let mut a = bb(9u64); let p = &raw mut a; let v = {name}{k}(x, &s, bb(p), bb(p)); println!(\"{k} {name} one place {{v}} {{a}}\"); }}")
        elif kind == "range":
            for w in (["bb(false)", "bb(true)"] if name == "near" else ["bb(0u8)", "bb(1u8)", "bb(201u8)", "bb(255u8)"]): print(f"println!(\"{k} {name} {{}}\", {name}{k}(x, &s, {w}));")
        else: print(f"println!(\"{k} {name} {{:?}}\", std::panic::catch_unwind(|| {name}{k}(x, &s)).ok());")
    print("}")
    print(f"eprintln!(\"{kind} twin={{}} near={{}}\", (bb(base{k} as *const ()) == bb(twin{k} as *const ())) as u8, (bb(base{k} as *const ()) == bb(near{k} as *const ())) as u8);")
print("}")
