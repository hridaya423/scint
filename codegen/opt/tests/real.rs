//! Pointers that are never null, against the interpreter.
use form::random::Rng;
use form::run::{Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;
use opt::real::INSIDE;

const NONE: Ref = Ref::NONE;
struct Nobody;
impl Around for Nobody {
    fn symbol(&mut self, _: u64) -> Result<u64, String> {
        Err("no symbols here".into())
    }
    fn call(&mut self, _: &mut Memory, _: Callee, _: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        Err("nobody is called".into())
    }
}
fn int(v: i64) -> Ref {
    Ref::int(v).unwrap()
}
struct Make<'a> {
    b: Body,
    r: &'a mut Rng,
    /// Small numbers, many of them 0.
    n: Vec<Ref>,
    p: Vec<Ref>,
    sum: Ref,
}
impl Make<'_> {
    fn put(&mut self, op: Op, ty: Ty, aux: u16, a: Ref, b: Ref, c: u32) -> Ref {
        self.b.push(Inst { op, ty, aux, a, b, c }, 1)
    }
    fn pointer(&mut self) -> Ref {
        let n = self.p.len();
        if self.r.next(2) == 0 { self.p[n - 1] } else { self.p[self.r.next(n)] }
    }
    fn step(&mut self) {
        let p = self.pointer();
        let n = self.n[self.r.next(self.n.len())];
        let v = match self.r.next(8) {
            // Out of the object, and to null from the address that the first argument often is.
            0 => self.put(Op::Offset, Ty::Ptr, 0, p, int(0), -4096i32 as u32),
            1 => {
                let c = 8 * self.r.next(3) as u32;
                let v = self.put(Op::Offset, Ty::Ptr, 0, p, int(0), c);
                self.b.know(v.0, Fact { flags: INSIDE, ..Fact::default() });
                v
            }
            2 => {
                let q = self.pointer();
                let c = self.put(Op::Cmp, Ty::I64, Cond::Eq as u16, n, int(1), 0);
                self.put(Op::Select, Ty::Ptr, 0, c, p, q.0)
            }
            3 => self.put(Op::Offset, Ty::Ptr, 3, p, n, 0),
            _ => {
                let (log, c) = (self.r.next(4) as u16, if self.r.next(3) == 0 { 16 } else { 0 });
                let v = self.put(Op::Offset, Ty::Ptr, log, p, n, c);
                self.b.know(v.0, Fact { flags: INSIDE, ..Fact::default() });
                v
            }
        };
        self.p.push(v);
    }
    fn ask(&mut self) {
        let p = self.pointer();
        let c = [Cond::Eq, Cond::Ne][self.r.next(2)] as u16;
        let v = if self.r.next(2) == 0 {
            let null = self.put(Op::Bits, Ty::Ptr, 0, int(0), NONE, Ty::I64 as u32);
            self.put(Op::Cmp, Ty::Ptr, c, p, null, 0)
        } else {
            let v = self.put(Op::Bits, Ty::I64, 0, p, NONE, Ty::Ptr as u32);
            self.put(Op::Cmp, Ty::I64, c, v, int(0), 0)
        };
        let v = self.put(Op::ZExt, Ty::I64, 0, v, NONE, Ty::I8 as u32);
        let x = self.put(Op::Mul, Ty::I64, 0, self.sum, int(3), 0);
        self.sum = self.put(Op::Add, Ty::I64, 0, x, v, 0);
    }
    fn some(&mut self) {
        for _ in 0..1 + self.r.next(4) {
            self.step();
        }
        for _ in 0..1 + self.r.next(2) {
            self.ask();
        }
    }
}
/// `fn(p, q, n, m)`: `p` is never null; three rounds of a loop that carries two pointers and the sum of the answers.
fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    let types = [Ty::Ptr, Ty::Ptr, Ty::I64, Ty::I64];
    b.add_sig(Conv::Rust, 0, &types.map(arg), &[arg(Ty::I64)]);
    b.begin(false, false);
    let a: Vec<Ref> = types.iter().enumerate().map(|(k, &ty)| b.push(Inst { op: Op::Param, ty, aux: 0, a: NONE, b: NONE, c: k as u32 }, 0)).collect();
    b.know(a[0].0, Fact { flags: NOT_NULL, ..Fact::default() });
    let mut m = Make { b, r, n: vec![a[2], a[3]], p: vec![a[0]], sum: int(1) };
    if m.r.next(2) == 0 {
        m.p.insert(0, a[1]);
    }
    m.some();
    let (p, q) = (m.pointer(), m.pointer());
    let l = m.b.add_list(&[1, 4, p.0, q.0, int(0).0, m.sum.0]);
    m.put(Op::Jump, Ty::None, 0, NONE, NONE, l);
    m.b.end();
    m.b.begin(false, false);
    let v = [Ty::Ptr, Ty::Ptr, Ty::I64, Ty::I64].iter().enumerate().map(|(k, &ty)| m.put(Op::Param, ty, 0, NONE, NONE, k as u32)).collect::<Vec<_>>();
    m.p.extend([v[0], v[1]]);
    m.sum = v[3];
    m.some();
    let (p, q) = (m.pointer(), m.pointer());
    let i = m.put(Op::Add, Ty::I64, 0, v[2], int(1), 0);
    let c = m.put(Op::Cmp, Ty::I64, Cond::ULt as u16, i, int(3), 0);
    let l = m.b.add_list(&[1, 4, p.0, q.0, i.0, m.sum.0, 2, 0]);
    m.put(Op::Branch, Ty::None, 0, c, NONE, l);
    m.b.end();
    m.b.begin(false, false);
    m.some();
    let l = m.b.add_list(&[m.sum.0]);
    m.put(Op::Return, Ty::None, 0, NONE, NONE, l);
    m.b.end();
    m.b.fact_of.resize(m.b.insts.len(), 0);
    m.b
}
fn observe(b: &Body, args: [u64; 4]) -> Result<End, String> {
    run_in(b, &args, &mut Memory::default(), &mut Nobody, &mut 100_000)
}
fn all() -> (usize, usize) {
    let tests = |b: &Body| b.insts.iter().filter(|i| i.op == Op::Cmp && i.aux != Cond::ULt as u16 && !(i.ty == Ty::I64 && i.b == int(1))).count();
    let (mut before, mut after) = (0, 0);
    let mut o = opt::Opt::default();
    for s in 0..30_000u64 {
        let mut r = Rng(s * 0x9e37_79b9 + 13);
        let b = body(&mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let mut c = b.clone();
        o.run(&mut c);
        verify_final(&c).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
        (before, after) = (before + tests(&b), after + tests(&c));
        for a in [[4096, 0, 0, 0], [4096, 4096, 0, 1], [8192, 0, 1, 0], [8, 4096, 2, 512]] {
            let want = observe(&b, a).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
            let have = observe(&c, a).unwrap_or_else(|e| panic!("seed {s}, {a:?}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
            assert_eq!(have, want, "seed {s}, {a:?}\n{}\n=====\n{}", write(&b), write(&c));
        }
    }
    println!("tests for null in 30000 bodies {before} -> {after}");
    (before, after)
}

static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn answers_are_right() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (before, after) = all();
    assert!(after * 10 < before * 7);
}
#[cfg(feature = "plant")]
#[test]
fn planted_mistakes_are_found() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let set = |k| opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
    for k in 41..=42 {
        set(k);
        let found = std::panic::catch_unwind(all).is_err();
        set(0);
        assert!(found, "missed {k}");
    }
}
