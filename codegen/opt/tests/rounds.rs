//! Loops with a known number of rounds over local arrays: written out, with the arrays as values, they must return the same and leave the
//! same memory. `planted` needs `--features plant`.
use form::random::Rng;
use form::run::{Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
/// What the calls were given, in their order.
struct Alone(u64);
impl Around for Alone {
    fn symbol(&mut self, _: u64) -> Result<u64, String> {
        Ok(0xffff_0000)
    }
    fn call(&mut self, _: &mut Memory, _: Callee, x: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        self.0 = self.0.wrapping_mul(31).wrapping_add(x[0]);
        Ok(Ok([x[0].wrapping_mul(7) ^ 5, 0]))
    }
}
fn int(v: i64) -> Ref {
    Ref::int(v).unwrap()
}
const ARRAY: u32 = 32;
struct Maker<'a> {
    b: Body,
    r: &'a mut Rng,
    /// Places in `lists` that name a label, and the block of each label.
    names: Vec<(usize, usize)>,
    block: Vec<u32>,
    /// Pointers with 32 bytes behind them, and 64-bit values, that hold here.
    ptrs: Vec<Ref>,
    vals: Vec<Ref>,
    inner: u32,
    out: usize,
    call: Ref,
}
impl Maker<'_> {
    fn put(&mut self, op: Op, ty: Ty, aux: u16, a: Ref, x: Ref, c: u32) -> Ref {
        self.b.push(Inst { op, ty, aux, a, b: x, c }, 1)
    }
    fn label(&mut self) -> usize {
        self.block.push(0);
        self.block.len() - 1
    }
    fn begin(&mut self, l: usize) {
        self.block[l] = self.b.blocks.len() as u32;
        self.b.begin(false, false);
    }
    fn end(&mut self, op: Op, a: Ref, to: &[(usize, &[Ref])]) {
        let mut l = vec![];
        let mut names = vec![];
        for (label, args) in to {
            names.push((l.len(), *label));
            l.extend([0, args.len() as u32]);
            l.extend(args.iter().map(|r| r.0));
        }
        let c = self.b.add_list(&l);
        self.names.extend(names.iter().map(|&(k, l)| (c as usize + 1 + k, l)));
        self.put(op, Ty::None, 0, a, NONE, c);
        self.b.end();
    }
    fn val(&mut self) -> Ref {
        let k = self.vals.len();
        // Mostly the newest.
        if self.r.next(4) == 0 { int(self.r.next(300) as i64 - 20) } else { self.vals[k - 1 - self.r.next(k.min(5))] }
    }
    /// A value, or a few operations on one.
    fn made(&mut self) -> Ref {
        let mut k = self.val();
        for _ in 0..self.r.next(3) {
            let n = self.r.next(4) as i64;
            k = match self.r.next(6) {
                0 => self.put(Op::Sub, Ty::I64, 0, int(7), k, 0),
                1 => self.put(Op::Shl, Ty::I64, 0, k, int(n), 0),
                2 => self.put(Op::LShr, Ty::I64, 0, k, int(n), 0),
                3 => self.put(Op::Mul, Ty::I64, 0, k, int(n), 0),
                4 => {
                    let t = self.put(Op::Trunc, Ty::I8, 0, k, NONE, Ty::I64 as u32);
                    let kind = [Op::Shl, Op::LShr, Op::Mul][self.r.next(3)];
                    let t = self.put(kind, Ty::I8, 0, t, int(n), 0);
                    let kind = [Op::SExt, Op::ZExt][self.r.next(2)];
                    self.put(kind, Ty::I64, 0, t, NONE, Ty::I8 as u32)
                }
                _ => self.put(Op::Add, Ty::I64, 0, k, int(n), 0),
            };
        }
        k
    }
    /// An address with `size` bytes behind it in one of the arrays.
    fn place(&mut self, size: u32) -> Ref {
        let k = self.made();
        let k = self.put(Op::And, Ty::I64, 0, k, int((ARRAY / size - 1) as i64), 0);
        let p = self.ptrs[self.r.next(self.ptrs.len())];
        let scale = size.trailing_zeros().min(3);
        let k = if size > 8 { self.put(Op::Mul, Ty::I64, 0, k, int(size as i64 / 8), 0) } else { k };
        self.put(Op::Offset, Ty::Ptr, scale as u16, p, k, 0)
    }
    fn step(&mut self) {
        let size = [1u32, 1, 2, 4, 4, 8][self.r.next(6)];
        let ty = match size { 1 => Ty::I8, 2 => Ty::I16, 4 => Ty::I32, _ => Ty::I64 };
        match self.r.next(10) {
            9 => {
                if self.r.next(3) == 0 {
                    let v = self.val();
                    let l = self.b.add_list(&[v.0]);
                    let v = self.put(Op::Call, Ty::I64, 0, Ref::sym(0), self.call, l);
                    self.vals.push(v);
                }
            }
            0..=2 => {
                let p = self.place(size);
                let mut v = self.put(Op::Load, ty, 0, p, NONE, 0);
                if size < 8 {
                    let kind = [Op::ZExt, Op::SExt][self.r.next(2)];
                    v = self.put(kind, Ty::I64, 0, v, NONE, ty as u32);
                }
                self.vals.push(v);
            }
            3 | 4 => {
                let (p, mut v) = (self.place(size), self.val());
                if size < 8 && v.0 < 1 << 30 {
                    v = self.put(Op::Trunc, ty, 0, v, NONE, Ty::I64 as u32);
                } else if size < 8 {
                    v = int(self.r.next(100) as i64);
                }
                self.put(Op::Store, ty, 0, p, v, 0);
            }
            5 => {
                let n = [1u32, 2, 4, 8, 16][self.r.next(5)];
                let (p, q) = (self.place(n), self.place(n));
                self.put(Op::Copy, Ty::None, 0, p, q, int(n as i64).0);
            }
            6 => {
                let n = [1u32, 2, 4, 8, 16, 32][self.r.next(6)];
                let (p, v) = (self.place(n), self.r.next(200) as i64);
                self.put(Op::Set, Ty::None, 0, p, int(v), int(n as i64).0);
            }
            _ => {
                let (x, y) = (self.vals[self.vals.len() - 1], self.val());
                let kind = [Op::Add, Op::Xor, Op::Mul, Op::Sub][self.r.next(4)];
                let v = self.put(kind, Ty::I64, 0, x, y, 0);
                self.vals.push(v);
            }
        }
    }
    fn steps(&mut self, deep: u32) {
        for _ in 0..1 + self.r.next(4) {
            match self.r.next(8) {
                0 if deep < 2 => self.rounds(deep + 1),
                1 => {
                    // Two ways, decided by a counter or by data.
                    let (x, n) = (self.made(), self.r.next(20) as i64);
                    let kind = [Cond::Eq, Cond::ULt][self.r.next(2)];
                    let c = self.put(Op::Cmp, Ty::I64, kind as u16, x, int(n), 0);
                    let (yes, no, on) = (self.label(), self.label(), self.label());
                    self.end(Op::Branch, c, &[(yes, &[]), (no, &[])]);
                    let have = self.vals.len();
                    for l in [yes, no] {
                        self.begin(l);
                        self.step();
                        let v = self.val();
                        self.vals.truncate(have);
                        self.end(Op::Jump, NONE, &[(on, &[v])]);
                    }
                    self.begin(on);
                    let v = self.put(Op::Param, Ty::I64, 0, NONE, NONE, 0);
                    self.vals.push(v);
                }
                2 => {
                    // As a bounds check: leaves the function if it fails.
                    let (x, n) = (self.made(), 4 + self.r.next(40) as i64);
                    let c = self.put(Op::Cmp, Ty::I64, Cond::ULt as u16, x, int(n), 0);
                    let (on, out) = (self.label(), self.out);
                    self.end(Op::Branch, c, &[(on, &[]), (out, &[x])]);
                    self.begin(on);
                }
                _ => self.step(),
            }
        }
    }
    fn rounds(&mut self, deep: u32) {
        let (from, by, times) = (self.r.next(3) as i64, 1 + self.r.next(3) as i64, 1 + self.r.next(10) as i64);
        let to = from + by * times;
        let (head, body, out) = (self.label(), self.label(), self.label());
        let first = self.val();
        self.end(Op::Jump, NONE, &[(head, &[int(from), first])]);
        self.begin(head);
        let i = self.put(Op::Param, Ty::I64, 0, NONE, NONE, 0);
        let x = self.put(Op::Param, Ty::I64, 0, NONE, NONE, 0);
        let (have, ptrs) = (self.vals.len(), self.ptrs.len());
        let top = self.r.next(3) == 0;
        if top {
            let c = self.put(Op::Cmp, Ty::I64, Cond::ULt as u16, i, int(to), 0);
            self.end(Op::Branch, c, &[(body, &[]), (out, &[x])]);
            self.begin(body);
        }
        self.vals.extend([x, i]);
        // An array of this round only.
        let own = self.r.next(3) == 0;
        if own {
            let s = self.b.slots.len() as u32;
            self.b.slots.push(Slot { size: Const::Bits(ARRAY as u64), align: Const::Bits(8) });
            self.put(Op::Live, Ty::None, 0, NONE, NONE, s);
            let p = self.put(Op::SlotAddr, Ty::Ptr, 0, NONE, NONE, s);
            let v = self.r.next(9) as i64;
            self.put(Op::Set, Ty::None, 0, p, int(v), int(ARRAY as i64).0);
            self.ptrs.push(p);
            self.inner = s;
        }
        let s = self.inner;
        self.steps(deep);
        let x = self.vals[self.vals.len() - 1];
        if own {
            self.put(Op::Dead, Ty::None, 0, NONE, NONE, s);
        }
        let i = self.put(Op::Add, Ty::I64, 0, i, int(by), 0);
        if top {
            self.end(Op::Jump, NONE, &[(head, &[i, x])]);
        } else {
            let kind = [Cond::ULt, Cond::Ne][self.r.next(2)];
            let c = self.put(Op::Cmp, Ty::I64, kind as u16, i, int(to), 0);
            self.end(Op::Branch, c, &[(head, &[i, x]), (out, &[x])]);
        }
        self.vals.truncate(have);
        self.ptrs.truncate(ptrs);
        self.begin(out);
        let v = self.put(Op::Param, Ty::I64, 0, NONE, NONE, 0);
        self.vals.push(v);
    }
}
/// `fn(p, q, x) -> i64`; both pointers have 32 bytes behind them.
fn body(r: &mut Rng) -> Body {
    let mut m = Maker { b: Body::default(), r, names: vec![], block: vec![], ptrs: vec![], vals: vec![], inner: 0, out: 0, call: NONE };
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    m.b.add_sig(Conv::Rust, 0, &[Ty::Ptr, Ty::Ptr, Ty::I64].map(arg), &[arg(Ty::I64)]);
    m.b.syms = vec![Sym::Global(0)];
    m.call = m.b.add_sig(Conv::Rust, 0, &[arg(Ty::I64)], &[arg(Ty::I64)]);
    m.out = m.label();
    let first = m.label();
    m.begin(first);
    let ps = [Ty::Ptr, Ty::Ptr, Ty::I64].map(|t| (t, 0)).iter().enumerate().map(|(k, x)| m.put(Op::Param, x.0, 0, NONE, NONE, k as u32)).collect::<Vec<_>>();
    m.vals.push(ps[2]);
    let local = 1 + m.r.next(2);
    for k in 0..local {
        m.b.slots.push(Slot { size: Const::Bits(ARRAY as u64), align: Const::Bits(8) });
        let p = m.put(Op::SlotAddr, Ty::Ptr, 0, NONE, NONE, k as u32);
        m.put(Op::Copy, Ty::None, 0, p, ps[k], int(ARRAY as i64).0);
        m.ptrs.extend([p, p]);
    }
    let slots = m.ptrs.clone();
    if m.r.next(2) == 0 {
        m.ptrs.push(ps[1]);
    }
    for _ in 0..1 + m.r.next(2) {
        m.rounds(0);
    }
    m.put(Op::Copy, Ty::None, 0, ps[0], slots[0], int(ARRAY as i64).0);
    let (v, out) = (m.vals[m.vals.len() - 1], m.out);
    m.end(Op::Jump, NONE, &[(out, &[v])]);
    m.begin(out);
    let v = m.put(Op::Param, Ty::I64, 0, NONE, NONE, 0);
    let l = m.b.add_list(&[v.0]);
    m.put(Op::Return, Ty::None, 0, NONE, NONE, l);
    m.b.end();
    for &(at, l) in &m.names {
        m.b.lists[at] = m.block[l];
    }
    m.b
}
type Seen = (End, Vec<Option<u8>>, u64);
fn observe(b: &Body, x: u64, text: u64) -> Result<Seen, String> {
    let (mut m, mut r) = (Memory::default(), Rng(text));
    let one = m.add((0..2 * ARRAY).map(|_| Some(r.next(256) as u8)).collect());
    let mut around = Alone(0);
    let e = run_in(b, &[one, one + ARRAY as u64, x], &mut m, &mut around, &mut 400_000)?;
    Ok((e, m.piece(one)?.clone(), around.0))
}
fn loops(b: &Body) -> usize {
    let mut n = 0;
    for (k, q) in b.blocks.iter().enumerate() {
        b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| n += (to as usize <= k) as usize);
    }
    n
}
/// Bodies that ran, loops before and after, bodies whose arrays all became values.
fn all(count: u64) -> [usize; 4] {
    let (mut n, mut o) = ([0; 4], opt::Opt::default());
    for s in 0..count {
        let mut r = Rng(s * 0x9e37_79b9 + 5);
        r.next(2);
        r.next(2);
        let old = body(&mut r);
        verify_final(&old).unwrap_or_else(|e| panic!("seed {s}: the test itself: {e}\n{}", write(&old)));
        let (mut b, mut out) = (old.clone(), Body::default());
        o.slots.run(&mut b, &mut out);
        o.walk.run(&mut b, &mut out);
        o.ways(&mut b, &mut out, 2, 3);
        verify_final(&b).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}\n{}", write(&old), write(&b)));
        n[1] += loops(&old);
        n[2] += loops(&b);
        n[3] += b.slots.is_empty() as usize;
        for _ in 0..4 {
            let (x, text) = (r.next(12) as u64, r.next(1 << 30) as u64);
            let Ok(want) = observe(&old, x, text) else { continue };
            n[0] += 1;
            let got = observe(&b, x, text);
            if got.as_ref() != Ok(&want) {
                panic!("seed {s}, {x}, {text}: {got:?} and not {want:?}\n{}\n{}", write(&old), write(&b));
            }
        }
    }
    n
}
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn same() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let n = std::env::var("COUNT").map_or(20_000, |c| c.parse().unwrap());
    let [ran, before, after, values] = all(n);
    println!("{n} bodies, {ran} runs; {before} loops before, {after} after; no array left in {values}");
    assert!(ran as u64 > 2 * n && after * 2 < before && values as u64 > n / 20);
}
#[cfg(feature = "plant")]
#[test]
fn planted() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    std::panic::set_hook(Box::new(|_| {}));
    let mut missed = vec![];
    for k in [137, 138, 139, 153, 154] {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        if std::panic::catch_unwind(|| all(20_000)).is_ok() {
            missed.push(k);
        }
    }
    opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
    drop(std::panic::take_hook());
    assert!(missed.is_empty(), "not found: {missed:?}");
}
