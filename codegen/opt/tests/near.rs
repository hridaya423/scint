//! Comparisons that move to where they are asked for, against the interpreter.
use form::random::Rng;
use form::run::{Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;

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
    /// What the current block may use: numbers, truth values, addresses into the 64 bytes at the first one.
    n: Vec<Ref>,
    t: Vec<Ref>,
    p: Vec<Ref>,
    /// The test says whether the second address may be read.
    good: Ref,
    maybe: Ref,
    /// Bodies without anything that keeps a way where it is.
    pure: bool,
}
impl Make<'_> {
    fn put(&mut self, op: Op, ty: Ty, aux: u16, a: Ref, b: Ref, c: u32) -> Ref {
        self.b.push(Inst { op, ty, aux, a, b, c }, 1)
    }
    fn num(&mut self) -> Ref {
        if self.r.next(4) == 0 { int(self.r.next(20) as i64 - 4) } else { self.n[self.r.next(self.n.len())] }
    }
    fn truth(&mut self) -> Ref {
        if self.r.next(4) == 0 { int(self.r.next(2) as i64) } else { self.t[self.r.next(self.t.len())] }
    }
    fn step(&mut self) {
        match self.r.next(if self.pure { 8 } else { 10 }) {
            0..=2 => {
                let (x, y) = (self.num(), self.num());
                let op = [Op::Add, Op::Sub, Op::And, Op::Xor, Op::Or][self.r.next(5)];
                let v = self.put(op, Ty::I64, 0, x, y, 0);
                self.n.push(v);
            }
            3 => {
                let (x, y) = (self.num(), int(self.r.next(64) as i64));
                let op = [Op::Shl, Op::LShr, Op::AShr][self.r.next(3)];
                let v = self.put(op, Ty::I64, 0, x, y, 0);
                self.n.push(v);
            }
            4 | 5 => {
                let (x, y) = (self.num(), self.num());
                let c = [Cond::Eq, Cond::Ne, Cond::ULt, Cond::SLe][self.r.next(4)] as u16;
                let v = self.put(Op::Cmp, Ty::I64, c, x, y, 0);
                self.t.push(v);
            }
            6 => {
                // Steps that may leave the memory: only the distance is of interest.
                let p = self.p[self.r.next(self.p.len())];
                let far = self.r.next(60) as i32 - 30;
                let v = self.put(Op::Offset, Ty::Ptr, 0, p, int(0), far as u32);
                self.p.push(v);
            }
            7 => {
                let [x, y] = [0, 1].map(|_| self.p[self.r.next(self.p.len())]);
                if self.r.next(2) == 0 {
                    let c = [Cond::Eq, Cond::Ne][self.r.next(2)] as u16;
                    let v = self.put(Op::Cmp, Ty::Ptr, c, x, y, 0);
                    self.t.push(v);
                } else {
                    let [x, y] = [x, y].map(|p| self.put(Op::Bits, Ty::I64, 0, p, NONE, Ty::Ptr as u32));
                    let x = if self.r.next(3) == 0 { self.put(Op::Add, Ty::I64, 0, x, int(24), 0) } else { x };
                    let v = self.put(Op::Sub, Ty::I64, 0, x, y, 0);
                    self.n.push(v);
                }
            }
            _ => {
                let x = self.num();
                let v = self.put(Op::Mul, Ty::I64, 0, x, int(7), 0);
                self.n.push(v);
            }
        }
    }
    fn jump(&mut self, to: u32, args: &[Ref]) {
        let mut l = vec![to, args.len() as u32];
        l.extend(args.iter().map(|a| a.0));
        let l = self.b.add_list(&l);
        self.put(Op::Jump, Ty::None, 0, NONE, NONE, l);
        self.b.end();
    }
    /// A branch and its two ways; the last block stays open.
    fn split(&mut self, deep: u32) {
        let types = [Ty::I64, [Ty::I64, Ty::I8, Ty::Ptr][self.r.next(3)]];
        let (n, t, p) = (self.n.len(), self.t.len(), self.p.len());
        let danger = !self.pure && self.r.next(3) == 0;
        let c = if danger { self.good } else { self.t[self.r.next(self.t.len())] };
        // Each way: straight to the end, a block, or a block with another branch in it.
        let kinds = [if danger { 1 } else { self.r.next(4) }, self.r.next(4)];
        let at = self.b.insts.len();
        let l = self.b.add_list(&[0; 8]);
        let here = self.b.blocks.len() - 1;
        self.put(Op::Branch, Ty::None, 0, c, NONE, l);
        let direct: Vec<Vec<Ref>> = kinds.iter().map(|&k| if k == 0 { self.values(&types) } else { vec![] }).collect();
        self.b.end();
        let mut jumps = vec![];
        let mut starts = [0; 2];
        for w in 0..2 {
            if kinds[w] == 0 {
                continue;
            }
            starts[w] = self.b.begin(false, false);
            if w == 0 && danger {
                let v = self.put(Op::Load, Ty::I64, 0, self.maybe, NONE, 0);
                self.n.push(v);
            }
            for _ in 0..self.r.next(3) {
                self.step();
            }
            if kinds[w] == 3 && deep > 0 {
                self.split(deep - 1);
            }
            let v = self.values(&types);
            jumps.push(self.b.insts.len());
            self.jump(0, &v);
            self.n.truncate(n);
            self.t.truncate(t);
            self.p.truncate(p);
        }
        let end = self.b.begin(false, false);
        for v in jumps {
            let l = self.b.insts[v].c as usize;
            self.b.lists[l + 1] = end;
        }
        let mut l = vec![];
        for w in 0..2 {
            l.extend([if kinds[w] == 0 { end } else { starts[w] }, direct[w].len() as u32]);
            l.extend(direct[w].iter().map(|r| r.0));
        }
        let l = self.b.add_list(&l);
        assert_eq!(self.b.blocks[here].end as usize, at + 1);
        self.b.insts[at].c = l;
        let params = [0, 1].map(|k| self.put(Op::Param, types[k], 0, NONE, NONE, k as u32));
        for (v, ty) in params.into_iter().zip(types) {
            match ty {
                Ty::I64 => self.n.push(v),
                Ty::I8 => {
                    let v = self.put(Op::And, Ty::I8, 0, v, int(1), 0);
                    self.t.push(v);
                }
                _ => self.p.push(v),
            }
        }
    }
    fn values(&mut self, types: &[Ty; 2]) -> Vec<Ref> {
        types.iter().map(|ty| match ty {
            Ty::I64 => self.num(),
            Ty::I8 => self.truth(),
            _ => self.p[self.r.next(self.p.len())],
        }).collect()
    }
}
/// `fn(x, y, good, p, q)`: `q` can be read only if `good` is 1.
fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    let types = [Ty::I64, Ty::I64, Ty::I64, Ty::Ptr, Ty::Ptr];
    b.add_sig(Conv::Rust, 0, &types.map(arg), &[arg(Ty::I64)]);
    b.begin(false, false);
    let a: Vec<Ref> = types.iter().enumerate().map(|(k, &ty)| b.push(Inst { op: Op::Param, ty, aux: 0, a: NONE, b: NONE, c: k as u32 }, 0)).collect();
    let pure = r.next(2) == 0;
    let mut m = Make { b, r, n: vec![a[0], a[1]], t: vec![], p: vec![a[3]], good: NONE, maybe: a[4], pure };
    m.good = m.put(Op::Cmp, Ty::I64, Cond::Eq as u16, a[2], int(1), 0);
    m.t.push(m.good);
    // Behind this test the number is small, and only there.
    let small = m.put(Op::Cmp, Ty::I64, Cond::ULt as u16, a[0], int(8), 0);
    m.t.push(small);
    let (n, k) = (1 + m.r.next(3), m.r.next(2));
    if k == 0 {
        let l = m.b.add_list(&[1, 0, 2, 1, int(3).0]);
        m.put(Op::Branch, Ty::None, 0, small, NONE, l);
        m.b.end();
        m.b.begin(false, false);
        let x = m.put(Op::Xor, Ty::I64, 0, a[0], int(1), 0);
        m.b.know(x.0, Fact { lo: 0, hi: 7, flags: RANGE });
        m.jump(2, &[x]);
        m.b.begin(false, false);
        let p = m.put(Op::Param, Ty::I64, 0, NONE, NONE, 0);
        m.n.push(p);
    }
    for _ in 0..n {
        for _ in 0..m.r.next(3) {
            m.step();
        }
        m.split(2);
    }
    let mut sum = int(1);
    let all: Vec<Ref> = m.n.clone();
    for v in all {
        let x = m.put(Op::Mul, Ty::I64, 0, sum, int(31), 0);
        sum = m.put(Op::Add, Ty::I64, 0, x, v, 0);
    }
    for v in m.t.clone() {
        let v = m.put(Op::ZExt, Ty::I64, 0, v, NONE, Ty::I8 as u32);
        let x = m.put(Op::Mul, Ty::I64, 0, sum, int(3), 0);
        sum = m.put(Op::Add, Ty::I64, 0, x, v, 0);
    }
    for v in m.p.clone() {
        let v = m.put(Op::Bits, Ty::I64, 0, v, NONE, Ty::Ptr as u32);
        sum = m.put(Op::Add, Ty::I64, 0, sum, v, 0);
    }
    let l = m.b.add_list(&[sum.0]);
    m.put(Op::Return, Ty::None, 0, NONE, NONE, l);
    m.b.end();
    if !m.b.fact_of.is_empty() {
        m.b.fact_of.resize(m.b.insts.len(), 0);
    }
    m.b
}
/// Behind every instruction with a fact stands a division that fails if it does not hold.
fn checked(b: &Body) -> Body {
    let mut out = Body { consts: b.consts.clone(), syms: b.syms.clone(), slots: b.slots.clone(), sigs: b.sigs.clone(), args: b.args.clone(), needs: b.needs, ..Body::default() };
    let mut map = vec![NONE; b.insts.len()];
    for q in &b.blocks {
        out.begin(false, false);
        let mut wait = vec![];
        for v in q.start..q.end {
            let mut i = b.insts[v as usize];
            let get = |r: Ref| if let Kind::Value(v) = r.kind() && r != NONE { map[v as usize] } else { r };
            let [x, y, z] = i.op.operands();
            (i.a, i.b) = (if x { get(i.a) } else { i.a }, if y { get(i.b) } else { i.b });
            if z {
                i.c = get(Ref(i.c)).0;
            }
            if i.op.has_list() {
                let mut l = b.list(i.c).to_vec();
                b.list_operands(&i, |k| l[k] = get(Ref(l[k])).0);
                i.c = out.add_list(&l);
            }
            let r = out.push(i, 0);
            map[v as usize] = r;
            let f = b.fact(v);
            if f.flags & RANGE != 0 {
                wait.push((r, i.result(), f.hi));
            }
            if v + 1 < q.start + q.params as u32 {
                continue;
            }
            for (r, ty, hi) in wait.drain(..) {
                let c = out.push(Inst { op: Op::Cmp, ty, aux: Cond::ULe as u16, a: r, b: int(hi as i64), c: 0 }, 0);
                out.push(Inst { op: Op::UDiv, ty: Ty::I8, aux: 0, a: int(1), b: c, c: 0 }, 0);
            }
        }
        out.end();
    }
    out
}
fn observe(b: &Body, args: [u64; 3]) -> Result<End, String> {
    let mut m = Memory::default();
    let p = m.add((0..64).map(|k| Some(k as u8 * 3)).collect());
    let q = if args[2] == 1 { p + 8 } else { 0 };
    run_in(&checked(b), &[args[0], args[1], args[2], p, q], &mut m, &mut Nobody, &mut 100_000)
}
/// The same body where many conditions are asked again, in this block and in later ones, and shown to a debugger.
fn asked(b: &Body, r: &mut Rng) -> Body {
    let mut out = Body { consts: b.consts.clone(), syms: b.syms.clone(), slots: b.slots.clone(), sigs: b.sigs.clone(), args: b.args.clone(), facts: b.facts.clone(), ..Body::default() };
    let mut map = vec![NONE; b.insts.len()];
    let mut first: Vec<Ref> = vec![];
    for (k, q) in b.blocks.iter().enumerate() {
        out.begin(false, false);
        for v in q.start..q.end {
            let mut i = b.insts[v as usize];
            let get = |r: Ref| if let Kind::Value(v) = r.kind() && r != NONE { map[v as usize] } else { r };
            let [x, y, z] = i.op.operands();
            (i.a, i.b) = (if x { get(i.a) } else { i.a }, if y { get(i.b) } else { i.b });
            if z {
                i.c = get(Ref(i.c)).0;
            }
            if i.op.has_list() {
                let mut l = b.list(i.c).to_vec();
                b.list_operands(&i, |k| l[k] = get(Ref(l[k])).0);
                i.c = out.add_list(&l);
            }
            if i.op == Op::ZExt && matches!(i.a.kind(), Kind::Value(v) if out.insts[v as usize].op == Op::Cmp) && r.next(12) != 0 {
                i = Inst { op: Op::Select, ty: Ty::I64, aux: 0, a: i.a, b: int(1), c: int(0).0 };
            }
            // A sum also takes one of two numbers by a condition of the first block.
            if i.op == Op::Add && i.ty == Ty::I64 && !first.is_empty() && r.next(3) == 0 {
                let c = first[r.next(first.len())];
                i.b = out.push(Inst { op: Op::Select, ty: Ty::I64, aux: 0, a: c, b: i.b, c: int(3).0 }, 1);
            }
            if i.op == Op::Branch && !first.is_empty() && r.next(3) == 0 {
                out.push(Inst { op: Op::Watch, ty: Ty::None, aux: 0, a: first[r.next(first.len())], b: NONE, c: 0 }, 1);
            }
            let new = out.push(i, 1);
            map[v as usize] = new;
            if b.fact(v) != Fact::default() {
                out.know(new.0, b.fact(v));
            }
            if k == 0 && i.op == Op::Cmp {
                first.push(new);
            }
        }
        out.end();
    }
    if !out.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
    out
}
fn all() -> (u32, usize, usize) {
    let (mut changed, mut before, mut after) = (0, 0, 0);
    let away = |b: &Body| b.insts.iter().enumerate().filter(|(w, i)| matches!(i.op, Op::Branch | Op::Select) && matches!(i.a.kind(), Kind::Value(v) if v as usize + 1 != *w && b.insts[v as usize].op == Op::Cmp)).count();
    let watched = |b: &Body| b.insts.iter().filter(|i| i.op == Op::Watch && i.a != NONE).count();
    for s in 0..30_000u64 {
        let mut r = Rng(s * 0x9e37_79b9 + 13);
        let b = body(&mut r);
        let b = asked(&b, &mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let (mut c, mut out) = (b.clone(), Body::default());
        changed += opt::near::nears(&mut c, &mut out) as u32;
        verify_final(&c).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
        assert_eq!(watched(&b), watched(&c), "seed {s}: a variable is lost\n{}\n=====\n{}", write(&b), write(&c));
        (before, after) = (before + away(&b), after + away(&c));
        for a in [[0, 0, 0], [3, 9, 1], [8, 7, 0], [u64::MAX, 1, 1], [r.next(1 << 20) as u64, r.next(40) as u64, 0], [7, u64::MAX, 1]] {
            let want = observe(&b, a).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
            let have = observe(&c, a).unwrap_or_else(|e| panic!("seed {s}, {a:?}: {e}\n{}\n=====\n{}", write(&b), write(&c)));
            assert_eq!(have, want, "seed {s}, {a:?}\n{}\n=====\n{}", write(&b), write(&c));
        }
    }
    println!("{changed} of 30000 bodies changed, comparisons away from their use {before} -> {after}");
    (changed, before, after)
}

static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn moved_comparisons_say_the_same() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (changed, before, after) = all();
    assert!(changed > 10_000 && after + 50_000 < before);
}
#[cfg(feature = "plant")]
#[test]
fn planted_mistakes_are_found() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let set = |k| opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
    for k in 28..=29 {
        set(k);
        let found = std::panic::catch_unwind(all).is_err();
        set(0);
        assert!(found, "missed {k}");
    }
}
