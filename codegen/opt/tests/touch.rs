//! Random units that pass pointers around: read, written, kept for later, joined, compared. What calls promise about memory may not
//! change what the program does.
use form::random::Rng;
use form::run::{Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;
use opt::inline::Wish;
use opt::unit::{Func, Limits};

const NONE: Ref = Ref::NONE;
/// The global piece: a pointer that anybody uses, one that is only read through, then 64 bytes of data.
const WORLD: u64 = 100;
const BOTH: i64 = 0;
const READ: i64 = 8;
const FUNCS: usize = 6;

struct Unit<'a>(&'a [Body], u64);
impl Around for Unit<'_> {
    fn symbol(&mut self, s: u64) -> Result<u64, String> {
        Ok(if s == WORLD { self.1 } else { 0x7000_0000 + s * 16 })
    }
    fn call(&mut self, m: &mut Memory, to: Callee, args: &[u64], steps: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        let Callee::Symbol(f) = to else { return Err("no function".into()) };
        match run_in(&self.0[f as usize], args, m, self, steps)? {
            End::Returns(r) => Ok(Ok([r[0], 0])),
            e => Err(format!("{e:?}")),
        }
    }
}

struct Make<'a> {
    b: Body,
    r: &'a mut Rng,
    ints: Vec<Ref>,
    /// Starts of 64 bytes, with whether they may be written through.
    ptrs: Vec<(Ref, bool)>,
    /// Whether they may be given away: rustc has not promised otherwise.
    free: bool,
    callees: Vec<(u64, Ref)>,
}
impl Make<'_> {
    fn push(&mut self, op: Op, ty: Ty, aux: u16, a: Ref, b: Ref, c: u32) -> Ref {
        self.b.push(Inst { op, ty, aux, a, b, c }, 0)
    }
    fn end(&mut self, op: Op, a: Ref, l: &[u32]) {
        let l = self.b.add_list(l);
        self.push(op, Ty::None, 0, a, NONE, l);
        self.b.end();
    }
    fn int(&mut self) -> Ref {
        if self.r.next(4) == 0 { Ref::int(self.r.next(1000) as i64).unwrap() } else { self.ints[self.r.next(self.ints.len())] }
    }
    fn ptr(&mut self, write: bool) -> (Ref, bool) {
        if write && !self.ptrs.iter().any(|p| p.1) {
            let g = self.world();
            return (self.push(Op::Offset, Ty::Ptr, 0, g, Ref::int(0).unwrap(), 64), true);
        }
        loop {
            // The latest are the most interesting.
            let n = self.ptrs.len();
            let p = self.ptrs[if self.r.next(2) == 0 { n - 1 - self.r.next(n.min(3)) } else { self.r.next(n) }];
            if p.1 || !write {
                return p;
            }
        }
    }
    fn world(&mut self) -> Ref {
        self.b.sym(Sym::Global(WORLD))
    }
    fn mix(&mut self, x: Ref) {
        let y = self.int();
        let x = self.push(Op::Mul, Ty::I64, 0, x, Ref::int(31).unwrap(), 0);
        let x = self.push(Op::Add, Ty::I64, 0, x, y, 0);
        self.ints.push(x);
    }
    fn access(&mut self, p: Ref, write: bool) {
        let mut c = 8 * self.r.next(8) as i32;
        let mut p = p;
        if self.r.next(4) == 0 {
            let o = 8 * self.r.next(8) as i32;
            p = self.push(Op::Offset, Ty::Ptr, 0, p, Ref::int(0).unwrap(), o as u32);
            c -= o;
        }
        if write {
            let x = self.int();
            self.push(Op::Store, Ty::I64, 3 << Mem::ALIGN, p, x, c as u32);
        } else {
            let x = self.push(Op::Load, Ty::I64, 3 << Mem::ALIGN, p, NONE, c as u32);
            self.mix(x);
        }
    }
    fn step(&mut self) {
        match self.r.next(16) {
            0..=2 => {
                let p = self.ptr(true).0;
                self.access(p, true);
            }
            3..=5 => {
                let p = self.ptr(false).0;
                self.access(p, false);
            }
            6 if self.free => {
                let (p, w) = self.ptr(false);
                let g = self.world();
                let cell = if w && self.r.next(2) == 0 { BOTH } else { READ };
                self.push(Op::Store, Ty::Ptr, 3 << Mem::ALIGN, g, p, cell as u32);
            }
            7 => {
                let g = self.world();
                let w = self.r.next(2) == 0;
                let p = self.push(Op::Load, Ty::Ptr, 3 << Mem::ALIGN, g, NONE, if w { BOTH } else { READ } as u32);
                self.access(p, w);
            }
            8 => {
                let (p, q) = (self.ptr(false).0, self.ptr(false).0);
                let x = if self.r.next(2) == 0 {
                    let (x, y) = (self.push(Op::Bits, Ty::I64, 0, p, NONE, Ty::Ptr as u32), self.push(Op::Offset, Ty::Ptr, 0, p, Ref::int(0).unwrap(), 24));
                    let y = self.push(Op::Bits, Ty::I64, 0, y, NONE, Ty::Ptr as u32);
                    self.push(Op::Sub, Ty::I64, 0, y, x, 0)
                } else {
                    let x = self.push(Op::Cmp, Ty::Ptr, Cond::Eq as u16, p, q, 0);
                    self.push(Op::ZExt, Ty::I64, 0, x, NONE, Ty::I8 as u32)
                };
                self.mix(x);
            }
            9 => {
                let ((p, w), (q, v)) = (self.ptr(false), self.ptr(false));
                let c = self.question();
                let p = self.push(Op::Select, Ty::Ptr, 0, c, p, q.0);
                self.ptrs.push((p, w && v));
            }
            10 | 11 => self.meet(),
            12 => self.round(),
            _ if !self.callees.is_empty() => {
                let (f, sig) = self.callees[self.r.next(self.callees.len())];
                let args = self.b.sig_args(&self.b.sigs[(sig.0 & 0xffff) as usize]).to_vec();
                let pick = |m: &mut Self, a: &Arg| {
                    let p = m.ptr(a.flags & READ_ONLY == 0).0;
                    // A promise about what is kept later holds only if we made none ourselves.
                    p.0
                };
                let l = [pick(self, &args[0]), pick(self, &args[1]), self.int().0];
                let (f, l) = (self.b.sym(Sym::Global(f)), self.b.add_list(&l));
                let x = self.push(Op::Call, Ty::I64, 0, f, sig, l);
                self.mix(x);
            }
            _ => {}
        }
    }
    fn question(&mut self) -> Ref {
        let x = self.int();
        let x = self.push(Op::And, Ty::I64, 0, x, Ref::int(1).unwrap(), 0);
        self.push(Op::Cmp, Ty::I64, Cond::Eq as u16, x, Ref::int(0).unwrap(), 0)
    }
    /// Two ways that bring different pointers, or one that brings null.
    fn meet(&mut self) {
        let k = self.b.blocks.len() as u32 - 1;
        let c = self.question();
        let ((p, w), (q, v)) = (self.ptr(false), self.ptr(false));
        let null = self.r.next(2) == 0;
        self.end(Op::Branch, c, &[k + 1, 0, k + 2, 0]);
        let save = (self.ints.len(), self.ptrs.len());
        for (n, p) in [p, q].into_iter().enumerate() {
            self.b.begin(false, false);
            let mut p = p;
            if self.r.next(2) == 0 {
                let p = self.ptr(true).0;
                self.access(p, true);
            }
            if null && n == 1 {
                p = self.push(Op::Bits, Ty::Ptr, 0, Ref::int(0).unwrap(), NONE, Ty::I64 as u32);
            }
            self.end(Op::Jump, NONE, &[k + 3, 1, p.0]);
            self.ints.truncate(save.0);
            self.ptrs.truncate(save.1);
        }
        self.b.begin(false, false);
        let p = self.push(Op::Param, Ty::Ptr, 0, NONE, NONE, 0);
        if null {
            let c = self.push(Op::Cmp, Ty::Ptr, Cond::Eq as u16, p, Ref::int(0).unwrap(), 0);
            self.end(Op::Branch, c, &[k + 5, 0, k + 4, 0]);
            self.b.begin(false, false);
            for _ in 0..2 {
                let write = w && self.r.next(2) == 0;
                self.access(p, write);
            }
            self.end(Op::Jump, NONE, &[k + 5, 0]);
            self.ints.truncate(save.0);
            self.b.begin(false, false);
        } else {
            self.ptrs.push((p, w && v));
        }
    }
    /// Three rounds; the pointer stays, or becomes another one behind the first.
    fn round(&mut self) {
        let k = self.b.blocks.len() as u32 - 1;
        let ((p, w), (q, v)) = (self.ptr(false), self.ptr(false));
        let stays = self.r.next(2) == 0;
        self.end(Op::Jump, NONE, &[k + 1, 3, Ref::int(0).unwrap().0, p.0, Ref::int(7).unwrap().0]);
        self.b.begin(false, false);
        let n = self.push(Op::Param, Ty::I64, 0, NONE, NONE, 0);
        let p = self.push(Op::Param, Ty::Ptr, 0, NONE, NONE, 1);
        let s = self.push(Op::Param, Ty::I64, 0, NONE, NONE, 2);
        let save = (self.ints.len(), self.ptrs.len());
        self.ints.push(s);
        self.ptrs.push((p, w && (stays || v)));
        for _ in 0..1 + self.r.next(4) {
            let write = self.r.next(2) == 0;
            let q = self.ptr(write).0;
            self.access(q, write);
        }
        let s = *self.ints.last().unwrap();
        let n = self.push(Op::Add, Ty::I64, 0, n, Ref::int(1).unwrap(), 0);
        let c = self.push(Op::Cmp, Ty::I64, Cond::ULt as u16, n, Ref::int(3).unwrap(), 0);
        self.end(Op::Branch, c, &[k + 1, 3, n.0, if stays { p } else { q }.0, s.0, k + 2, 0]);
        self.b.begin(false, false);
        self.ints.truncate(save.0);
        self.ptrs.truncate(save.1);
        self.ints.push(s);
    }
}

/// `fn(ptr, ptr, i64) -> i64`. `flags` is what its callers are told; the body keeps to it.
fn body(r: &mut Rng, flags: [u8; 2], callees: &[(u64, [u8; 2])], main: bool) -> Body {
    let arg = |ty, flags| Arg { ty, how: How::Plain, align: 0, size: 0, flags };
    let sig = |b: &mut Body, f: [u8; 2]| b.add_sig(Conv::Rust, NO_UNWIND, &[arg(Ty::Ptr, f[0]), arg(Ty::Ptr, f[1]), arg(Ty::I64, 0)], &[arg(Ty::I64, 0)]);
    let mut b = Body::default();
    sig(&mut b, flags);
    // Without a promise it may do anything; with one it calls nobody, since that would have to be promised too.
    let free = flags == [0, 0];
    let callees = callees.iter().filter(|_| free).map(|&(f, s)| (f, sig(&mut b, s))).collect();
    b.begin(false, false);
    let mut m = Make { b, r, ints: vec![], ptrs: vec![], free, callees };
    for k in 0..2 {
        let p = m.push(Op::Param, Ty::Ptr, 0, NONE, NONE, k as u32);
        m.ptrs.push((p, flags[k] & READ_ONLY == 0));
    }
    let x = m.push(Op::Param, Ty::I64, 0, NONE, NONE, 2);
    m.ints.push(x);
    for k in 0..2 {
        if flags[k] & (READ_ONLY | NOT_KEPT) == READ_ONLY && m.r.next(2) == 0 {
            let g = m.world();
            let p = m.ptrs[k].0;
            m.push(Op::Store, Ty::Ptr, 3 << Mem::ALIGN, g, p, READ as u32);
        }
    }
    let slots = if main { 3 } else { m.r.next(2) as u32 };
    for s in 0..slots {
        m.b.slots.push(Slot { size: Const::Bits(64), align: Const::Bits(16) });
        let p = m.push(Op::SlotAddr, Ty::Ptr, 0, NONE, NONE, s);
        m.push(Op::Set, Ty::None, 4 << Mem::ALIGN, p, Ref::int(17 + s as i64).unwrap(), Ref::int(64).unwrap().0);
        m.ptrs.push((p, true));
    }
    let own: Vec<Ref> = m.ptrs[2..].iter().map(|p| p.0).collect();
    for _ in 0..if main { 14 } else { 1 + m.r.next(6) } {
        m.step();
    }
    let mut x = *m.ints.last().unwrap();
    for p in own {
        for c in 0..8 {
            let y = m.push(Op::Load, Ty::I64, 3 << Mem::ALIGN, p, NONE, 8 * c);
            let z = m.push(Op::Mul, Ty::I64, 0, x, Ref::int(33).unwrap(), 0);
            x = m.push(Op::Xor, Ty::I64, 0, z, y, 0);
        }
    }
    m.end(Op::Return, NONE, &[x.0]);
    m.b
}
type Result2 = Result<(End, Vec<Option<u8>>), String>;
fn observe(unit: &[Body], x: u64) -> Result2 {
    let mut m = Memory::default();
    let g = m.add((0..128).map(|k| Some(k as u8)).collect());
    m.write(g, 8, g + 64)?;
    m.write(g + 8, 8, g + 64)?;
    let args = [g + 64, m.add((0..64).map(|k| Some(200 - k)).collect()), x];
    let end = run_in(&unit[FUNCS - 1], &args, &mut m, &mut Unit(unit, g), &mut 100_000)?;
    let mut data = m.at(g + 64, 64)?.to_vec();
    data.extend_from_slice(m.at(args[1], 64)?);
    Ok((end, data))
}

/// Runs seeds; the first that went wrong, how many ran, and how many arguments got a promise.
fn seeds(n: u64) -> (Option<String>, u32, u32) {
    let (mut ran, mut promised) = (0, 0);
    let mut o = opt::Opt::default();
    for s in 1..=n {
        let mut r = Rng(s * 0x9e37_79b9 + 5);
        let mut told = vec![];
        let mut unit = vec![];
        for k in 0..FUNCS {
            let main = k == FUNCS - 1;
            // Some callees are known by rustc's promises alone.
            let flags = if main || k % 2 == 0 { [0; 2] } else { [0, 1].map(|_| [READ_ONLY | NOT_KEPT | KEPT_TO_READ, NOT_KEPT | KEPT_TO_READ, READ_ONLY | KEPT_TO_READ][r.next(3)]) };
            unit.push(body(&mut r, flags, &told, main));
            told.push((k as u64, flags));
        }
        for b in &unit {
            verify_final(b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(b)));
        }
        let mut funcs: Vec<Func> = (unit.iter().enumerate())
            .map(|(k, b)| Func { sym: k as u32, body: b.clone(), wish: if r.next(4) == 0 { Wish::None } else { Wish::Never }, exact: k % 2 == 0, hidden: false, own: Default::default() })
            .collect();
        // The numbers of symbols are those of functions here.
        opt::unit::run(&mut o, &mut funcs, WORLD as usize + 1, &[], &Limits::default(), &mut opt::team::Fixed::new(0), Default::default());
        let now: Vec<Body> = funcs.into_iter().map(|f| f.body).collect();
        for b in &now {
            verify_final(b).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}", write(b)));
            promised += b.insts.iter().filter(|i| i.op == Op::Call).map(|i| b.sig_args(b.sig(i)).iter().filter(|a| a.flags != 0).count() as u32).sum::<u32>();
        }
        for x in 0..4 {
            // Now and then a pointer into a function that has ended was kept; such a program is no test.
            let Ok(before) = observe(&unit, x) else { continue };
            ran += 1;
            let after = observe(&now, x);
            if after.as_ref() != Ok(&before) {
                let text = |u: &[Body]| u.iter().map(write).collect::<Vec<_>>().join("\n--\n");
                return (Some(format!("seed {s}, {x}: {before:?}\nnow {after:?}\n{}\n=====\n{}", text(&unit), text(&now))), ran, promised);
            }
        }
    }
    (None, ran, promised)
}

#[test]
fn promises_hold() {
    let (wrong, ran, promised) = seeds(20_000);
    println!("{ran} runs, {promised} arguments with a promise");
    assert!(wrong.is_none(), "{}", wrong.unwrap());
    assert!(ran > 60_000 && promised > 100_000, "{ran} {promised}");
    #[cfg(feature = "plant")]
    for k in 31..=36 {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        let (wrong, ran, _) = seeds(20_000);
        println!("planted mistake {k}: {}", if wrong.is_some() { format!("found after {ran} runs") } else { "SURVIVES".into() });
        assert!(wrong.is_some(), "planted mistake {k} survives");
    }
}
