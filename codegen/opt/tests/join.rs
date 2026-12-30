//! Random functions that move values between their slots, the place of the result and an argument passed by address, with callees that
//! fill, read, keep and throw. Joining slots may not change what comes out.
use form::random::Rng;
use form::run::{Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
const SLOTS: usize = 5;
const SUM: u64 = 0;
const FILL: u64 = 1;
const KEEP: u64 = 2;
const KEEP_TO_READ: u64 = 3;
const POKE: u64 = 4;
const FORGET: u64 = 5;
const MAKE: u64 = 6;
const NEW: u64 = 7;

/// The callees. What a program did that is undefined comes back as an error, and then it is no test.
#[derive(Default)]
struct World {
    kept: Option<(u64, bool)>,
}
impl Around for World {
    fn symbol(&mut self, _: u64) -> Result<u64, String> {
        Err("no".into())
    }
    fn call(&mut self, m: &mut Memory, to: Callee, a: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        let Callee::Symbol(f) = to else { return Err("no function".into()) };
        let mut sum = 5u64;
        let fill = |m: &mut Memory, p: u64, n: u64, x: u64| (0..n / 8).try_for_each(|k| m.write(p + 8 * k, 8, x.wrapping_mul(k + 3)));
        match f {
            SUM => {
                for k in 0..a[1] / 8 {
                    sum = sum.wrapping_mul(31).wrapping_add(m.read(a[0] + 8 * k, 8)?);
                }
            }
            MAKE => fill(m, a[0], a[1], a[2])?,
            FILL => {
                sum = m.read(a[0], 8)?;
                fill(m, a[0], a[1], a[2])?;
            }
            KEEP | KEEP_TO_READ => {
                sum = m.read(a[0], 8)?;
                self.kept = Some((a[0], f == KEEP));
            }
            POKE => {
                let (p, writes) = self.kept.ok_or("nothing kept")?;
                sum = m.read(p, 8)?;
                if writes {
                    m.write(p, 8, sum ^ a[2])?;
                }
            }
            _ => {
                if let Some((p, _)) = self.kept
                    && m.at(p, 8).map_or(true, |p| p.iter().all(|x| x.is_none()))
                {
                    self.kept = None;
                }
                return Ok(Ok([0; 2]));
            }
        }
        // Some calls throw, before or after they did something.
        Ok(if a[2] % 5 == 3 { Err(sum | 1) } else { Ok([sum, 0]) })
    }
}

struct Make<'a> {
    b: Body,
    r: &'a mut Rng,
    /// Address and size: the slots, then the result, then the argument.
    places: Vec<(Ref, i64)>,
    ints: Vec<Ref>,
    sigs: Vec<Ref>,
}
fn int(v: i64) -> Ref {
    Ref::int(v).unwrap()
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
        if self.r.next(3) == 0 { int(self.r.next(1000) as i64) } else { self.ints[self.r.next(self.ints.len())] }
    }
    fn mix(&mut self, x: Ref) {
        let y = self.int();
        let x = self.push(Op::Mul, Ty::I64, 0, x, int(31), 0);
        let x = self.push(Op::Add, Ty::I64, 0, x, y, 0);
        self.ints.push(x);
    }
    fn at(&mut self, p: Ref, at: i64) -> (Ref, u32) {
        if self.r.next(3) == 0 { (self.push(Op::Offset, Ty::Ptr, 0, p, int(0), at as u32), 0) } else { (p, at as u32) }
    }
    fn place(&mut self) -> (Ref, i64) {
        self.places[self.r.next(self.places.len())]
    }
    /// An address that leads to one of two places. It can be older than the marks of both.
    fn either(&mut self) {
        let ((p, x), (q, y)) = (self.place(), self.place());
        let c = self.int();
        let c = self.push(Op::And, Ty::I64, 0, c, int(1), 0);
        let c = self.push(Op::Cmp, Ty::I64, Cond::Eq as u16, c, int(0), 0);
        let p = self.push(Op::Select, Ty::Ptr, 0, c, p, q.0);
        self.places.push((p, x.min(y)));
    }
    fn access(&mut self, write: bool) {
        let (p, n) = self.place();
        let at = 8 * self.r.next(n as usize / 8) as i64;
        let ty = if self.r.next(6) == 0 { Ty::I32 } else { Ty::I64 };
        let (p, c) = self.at(p, at);
        if write && self.r.next(8) == 0 {
            let q = self.push(Op::Offset, Ty::Ptr, 0, p, int(0), c);
            let x = self.int();
            let x = self.push(Op::Rmw, Ty::I64, 5 | (Change::Add as u16) << Atomic::CHANGE, q, x, 0);
            self.mix(x);
        } else if write {
            let x = self.int();
            let x = if ty == Ty::I32 { self.push(Op::Trunc, ty, 0, x, NONE, Ty::I64 as u32) } else { x };
            self.push(Op::Store, ty, 3 << Mem::ALIGN, p, x, c);
        } else {
            let x = self.push(Op::Load, ty, 3 << Mem::ALIGN, p, NONE, c);
            let x = if ty == Ty::I32 { self.push(Op::ZExt, Ty::I64, 0, x, NONE, Ty::I32 as u32) } else { x };
            self.mix(x);
        }
    }
    /// A value goes from one place to another, as one copy or by words.
    fn moves(&mut self) {
        let [(p, x), (q, y)] = [0; 2].map(|_| self.places[self.r.next(SLOTS + 2)]);
        if p == q {
            return;
        }
        let n = if self.r.next(4) == 0 { 8 * (1 + self.r.next(x.min(y) as usize / 8) as i64) } else { x.min(y) };
        // Mostly at the distance that two places have again and again.
        let (mut from, mut to) = (0, 0);
        if self.r.next(3) == 0 {
            (from, to) = (8 * self.r.next(1 + (x - n) as usize / 8) as i64, 8 * self.r.next(1 + (y - n) as usize / 8) as i64);
        }
        if self.r.next(2) == 0 {
            let ((p, a), (q, b)) = (self.at(p, from), self.at(q, to));
            let (p, q) = (self.push(Op::Offset, Ty::Ptr, 0, p, int(0), a), self.push(Op::Offset, Ty::Ptr, 0, q, int(0), b));
            self.push(Op::Copy, Ty::None, 3 << Mem::ALIGN, q, p, int(n).0);
            return;
        }
        let words: Vec<Ref> = (0..n / 8).map(|k| self.push(Op::Load, Ty::I64, 3 << Mem::ALIGN, p, NONE, (from + 8 * k) as u32)).collect();
        if self.r.next(3) == 0 {
            self.simple();
        }
        for (k, w) in words.into_iter().enumerate() {
            self.push(Op::Store, Ty::I64, 3 << Mem::ALIGN, q, w, (to + 8 * k as i64) as u32);
        }
    }
    fn mark(&mut self) {
        let s = self.r.next(SLOTS) as u32;
        let op = if self.r.next(3) == 0 { Op::Dead } else { Op::Live };
        self.push(op, Ty::None, 0, NONE, NONE, s);
        let (f, sig) = (self.b.sym(Sym::Global(FORGET)), self.sigs[FORGET as usize]);
        let l = self.b.add_list(&[]);
        self.push(Op::Call, Ty::None, 0, f, sig, l);
        if op == Op::Live && self.r.next(3) > 0 {
            let (p, n) = self.places[s as usize];
            let x = self.r.next(200) as i64;
            self.push(Op::Set, Ty::None, 3 << Mem::ALIGN, p, int(x), int(n).0);
        }
    }
    fn simple(&mut self) {
        match self.r.next(5) {
            0 | 1 => self.access(true),
            2 => self.access(false),
            _ => self.mark(),
        }
    }
    fn call(&mut self) {
        let f = [SUM, SUM, FILL, FILL, KEEP, KEEP_TO_READ, POKE, MAKE, MAKE][self.r.next(9)];
        let (p, n) = self.place();
        let x = self.int();
        let args = if f == POKE { vec![int(0).0, int(0).0, x.0] } else { vec![p.0, int(n).0, x.0] };
        let (f, sig) = (self.b.sym(Sym::Global(f)), self.sigs[f as usize]);
        if self.r.next(3) == 0 {
            let k = self.b.blocks.len() as u32 - 1;
            let mut l = vec![3];
            l.extend(args);
            l.extend([k + 1, 0, k + 2, 0]);
            let l = self.b.add_list(&l);
            self.push(Op::Invoke, Ty::None, 1, f, sig, l);
            self.b.end();
            self.b.begin(false, false);
            let v = self.push(Op::Param, Ty::I64, 0, NONE, NONE, 0);
            let more = self.ints.len();
            self.mix(v);
            self.end(Op::Jump, NONE, &[k + 3, 0]);
            self.ints.truncate(more);
            self.b.begin(true, true);
            let e = self.push(Op::Param, Ty::Ptr, 0, NONE, NONE, 0);
            for _ in 0..self.r.next(3) {
                self.simple();
            }
            self.ints.truncate(more);
            if self.r.next(2) == 0 {
                self.end(Op::Jump, NONE, &[k + 3, 0]);
            } else {
                // What the function still reads on its way out must be right as well.
                let x = self.int();
                let (f, sig) = (self.b.sym(Sym::Global(SUM)), self.sigs[SUM as usize]);
                let (p, n) = self.place();
                let l = self.b.add_list(&[p.0, int(n).0, x.0]);
                self.push(Op::Call, Ty::I64, 0, f, sig, l);
                self.push(Op::Resume, Ty::None, 0, e, NONE, 0);
                self.b.end();
            }
            self.b.begin(false, false);
            return;
        }
        let l = self.b.add_list(&args);
        let v = self.push(Op::Call, Ty::I64, 0, f, sig, l);
        self.mix(v);
    }
    fn some(&mut self, deep: u32) {
        for _ in 0..1 + self.r.next(6) {
            if self.r.next(12) == 0 {
                self.either();
            }
            if self.r.next(40) == 0 {
                // Two places are never the same.
                let (p, q) = (self.place().0, self.place().0);
                let x = self.push(Op::Cmp, Ty::Ptr, Cond::Eq as u16, p, q, 0);
                let x = self.push(Op::ZExt, Ty::I64, 0, x, NONE, Ty::I8 as u32);
                self.mix(x);
            }
            match self.r.next(if deep > 0 { 17 } else { 14 }) {
                0..=2 => self.access(true),
                3 | 4 => self.access(false),
                5..=8 => self.moves(),
                9 | 10 => self.mark(),
                11..=13 => self.call(),
                14 | 15 => {
                    let c = self.int();
                    let c = self.push(Op::And, Ty::I64, 0, c, int(1), 0);
                    let c = self.push(Op::Cmp, Ty::I64, Cond::Eq as u16, c, int(0), 0);
                    let end = self.b.insts.len();
                    self.end(Op::Branch, c, &[0, 0, 0, 0]);
                    let (more, places) = (self.ints.len(), self.places.len());
                    let mut ends = vec![];
                    for k in 0..2 {
                        let new = self.b.begin(false, false);
                        let l = self.b.insts[end].c as usize + 1;
                        self.b.lists[l + 2 * k] = new;
                        self.some(deep - 1);
                        self.ints.truncate(more);
                        self.places.truncate(places);
                        if k == 0 && self.r.next(6) == 0 {
                            let x = self.int();
                            self.end(Op::Return, NONE, &[x.0]);
                        } else {
                            ends.push(self.b.insts.len());
                            self.end(Op::Jump, NONE, &[0, 0]);
                        }
                    }
                    let new = self.b.begin(false, false);
                    for e in ends {
                        let l = self.b.insts[e].c as usize + 1;
                        self.b.lists[l] = new;
                    }
                }
                _ => {
                    let head = self.b.blocks.len() as u32;
                    let ((p, x), (q, y)) = (self.place(), self.place());
                    self.end(Op::Jump, NONE, &[head, 3, int(0).0, int(9).0, p.0]);
                    self.b.begin(false, false);
                    let n = self.push(Op::Param, Ty::I64, 0, NONE, NONE, 0);
                    let s = self.push(Op::Param, Ty::I64, 0, NONE, NONE, 1);
                    let p = self.push(Op::Param, Ty::Ptr, 0, NONE, NONE, 2);
                    let (more, places) = (self.ints.len(), self.places.len());
                    self.ints.push(s);
                    self.places.push((p, x.min(y)));
                    self.some(deep - 1);
                    self.places.truncate(places);
                    let s = *self.ints.last().unwrap();
                    let n = self.push(Op::Add, Ty::I64, 0, n, int(1), 0);
                    let c = self.push(Op::Cmp, Ty::I64, Cond::ULt as u16, n, int(3), 0);
                    let next = self.b.blocks.len() as u32;
                    self.end(Op::Branch, c, &[head, 3, n.0, s.0, q.0, next, 0]);
                    self.b.begin(false, false);
                    self.ints.truncate(more);
                    self.ints.push(n);
                }
            }
        }
    }
}

/// `fn(out: result, a: by address, x: i64) -> i64`; the two places have 64 bytes, or unusual ones.
fn body(r: &mut Rng) -> Body {
    let arg = |ty, how, flags, size| Arg { ty, how, align: 3, size, flags };
    let mut b = Body::default();
    let sizes = [0, 1].map(|_| [8, 24, 40, 64, 64, 200][r.next(6)] as u32);
    let int64 = arg(Ty::I64, How::Plain, 0, 0);
    b.add_sig(Conv::Rust, 0, &[arg(Ty::Ptr, How::Result, 0, sizes[0]), arg(Ty::Ptr, How::Address, 0, sizes[1]), int64], &[int64]);
    let sigs = (SUM..NEW)
        .map(|f| {
            if f == FORGET {
                return b.add_sig(Conv::Rust, NO_UNWIND, &[], &[]);
            }
            let (how, flags) = match f {
                SUM => (How::Plain, READ_ONLY | NOT_KEPT | KEPT_TO_READ),
                FILL => (How::Plain, NOT_KEPT | KEPT_TO_READ),
                KEEP_TO_READ => (How::Plain, KEPT_TO_READ | if r.next(2) == 0 { READ_ONLY } else { 0 }),
                MAKE => (How::Result, NOT_KEPT | KEPT_TO_READ),
                _ => (How::Plain, 0),
            };
            b.add_sig(Conv::Rust, 0, &[arg(Ty::Ptr, how, flags, 0), int64, int64], &[int64])
        })
        .collect();
    b.begin(false, false);
    let mut m = Make { b, r, places: vec![], ints: vec![], sigs };
    let given = [0, 1].map(|k| m.push(Op::Param, Ty::Ptr, 0, NONE, NONE, k));
    let x = m.push(Op::Param, Ty::I64, 0, NONE, NONE, 2);
    m.ints.push(x);
    for s in 0..SLOTS {
        // More than 128 bytes share the bits of the analysis.
        let n = [8, 16, 24, 40, 64, 64, 200][m.r.next(7)];
        m.b.slots.push(Slot { size: Const::Bits(n), align: Const::Bits(8) });
        let p = m.push(Op::SlotAddr, Ty::Ptr, 0, NONE, NONE, s as u32);
        m.places.push((p, n as i64));
        if m.r.next(2) == 0 {
            m.push(Op::Live, Ty::None, 0, NONE, NONE, s as u32);
        }
        if m.r.next(3) > 0 {
            m.push(Op::Set, Ty::None, 3 << Mem::ALIGN, p, int(s as i64 + 1), int(n as i64).0);
        }
    }
    for k in 0..2 {
        m.places.push((given[k], sizes[k] as i64));
    }
    for _ in 0..1 + m.r.next(3) {
        m.some(2);
    }
    let x = *m.ints.last().unwrap();
    m.end(Op::Return, NONE, &[x.0]);
    for v in given {
        m.b.know(v.0, Fact { lo: 0, hi: 0, flags: ALONE | NOT_NULL });
    }
    m.b
}

type Seen = (End, Vec<Option<u8>>);
/// The other passes may copy bytes by words that were never written.
fn observe(b: &Body, x: u64, garbage: bool, strict: bool) -> Result<Seen, String> {
    let mut m = if garbage { Memory::with_garbage(0xa5) } else { Memory::default() };
    m.strict = strict;
    let size = |k: usize| b.sig_args(&b.sigs[0])[k].size as usize;
    let out = m.add(vec![None; size(0)]);
    let given = m.add((0..size(1)).map(|k| Some(200 - k as u8)).collect());
    let end = run_in(b, &[out, given, x], &mut m, &mut World::default(), &mut 100_000)?;
    let left = if matches!(end, End::Returns(_)) { m.piece(out)?.clone() } else { vec![] };
    Ok((end, left))
}
/// What was never written may be anything.
fn same(before: &Seen, after: &Result<Seen, String>) -> bool {
    after.as_ref().is_ok_and(|a| before.0 == a.0 && before.1.iter().zip(&a.1).all(|(x, y)| x.is_none() || x == y))
}

fn seeds(from: u64, n: u64, whole: bool) -> (Option<String>, u64, u64) {
    let (mut ran, mut joined) = (0, 0);
    let (mut o, mut spare) = (opt::Opt::default(), Body::default());
    for s in from..from + n {
        let mut r = Rng(s * 0x9e37_79b9 + 77);
        let b = body(&mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let mut now = b.clone();
        let mut j = opt::join::Join::default();
        if whole {
            o.run(&mut now);
        }
        j.run(&mut now, &mut spare, s % 2 == 0);
        joined += j.joined;
        if whole {
            o.run(&mut now);
        }
        verify_final(&now).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}", write(&now)));
        if j.joined == 0 {
            continue;
        }
        let mut told = [vec![], vec![]];
        for (b, told) in [&b, &now].into_iter().zip(&mut told) {
            let mut t = opt::touch::Touch::default();
            t.read(b);
            t.promises(b, told);
        }
        if s % 2 == 0 && told[0].get(1).is_some_and(|f| f & READ_ONLY != 0) && told[1][1] & READ_ONLY == 0 {
            return (Some(format!("seed {s}: writes to an argument that was only read")), ran, joined);
        }
        for x in 0..6 {
            let Ok(before) = observe(&b, x, false, true) else { continue };
            ran += 1;
            let after = observe(&now, x, whole, false);
            if !same(&before, &after) {
                return (Some(format!("seed {s}, {x}: {before:?}\nnow {after:?}\n{}\n=====\n{}", write(&b), write(&now))), ran, joined);
            }
        }
    }
    (None, ran, joined)
}

#[test]
fn joined_slots_do_the_same() {
    let count: u64 = std::env::var("SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(400_000);
    let all: Vec<_> = std::thread::scope(|s| {
        let t: Vec<_> = (0..8).map(|k| s.spawn(move || seeds(1 + k * count / 8, count / 8, k % 4 == 3))).collect();
        t.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let (ran, joined) = all.iter().fold((0, 0), |n, a| (n.0 + a.1, n.1 + a.2));
    println!("{ran} runs, {joined} pairs joined");
    if let Some(w) = all.iter().find_map(|a| a.0.as_ref()) {
        panic!("{w}");
    }
    assert!(ran > count / 10 && joined > count / 10, "{ran} {joined}");
    #[cfg(feature = "plant")]
    for k in [45, 46, 47, 48, 49, 65, 200] {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        let (wrong, ran, _) = seeds(1, 100_000, false);
        println!("planted mistake {k}: {}", if wrong.is_some() { format!("found after {ran} runs") } else { "SURVIVES".into() });
        assert!(wrong.is_some(), "planted mistake {k} survives");
    }
}
