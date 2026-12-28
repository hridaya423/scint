//! Structs built in a slot and copied out, with the slot's address given away on some of the ways.
use form::random::Rng;
use form::run::{Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
const KEEP: u64 = 1;
const POKE: u64 = 2;
const SEE: u64 = 3;

/// Keeps every address that it gets; later calls read and write there.
struct Outside {
    kept: Vec<u64>,
    seen: Vec<Vec<Option<u8>>>,
}
impl Around for Outside {
    fn symbol(&mut self, _: u64) -> Result<u64, String> {
        Err("no symbols here".into())
    }
    fn call(&mut self, m: &mut Memory, to: Callee, args: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        match to {
            Callee::Symbol(KEEP) => self.kept.push(args[0]),
            Callee::Symbol(POKE) => {}
            Callee::Symbol(SEE) => {
                self.seen.push(args[0].to_le_bytes().map(Some).to_vec());
                return Ok(Ok([0, 0]));
            }
            _ => return Err("no function".into()),
        }
        for &p in &self.kept {
            self.seen.push(m.at(p, 32)?.to_vec());
            let n = self.seen.len() as u64;
            m.write(p + n * 5 % 32, 1, 200 + n)?;
        }
        Ok(Ok([0, 0]))
    }
}
struct Make<'a> {
    b: Body,
    r: &'a mut Rng,
    slots: Vec<Ref>,
    /// Once per run, written by nobody but this function.
    to: Ref,
    way: Ref,
    x: Ref,
    sigs: [Ref; 2],
    asked: u32,
}
impl Make<'_> {
    fn push(&mut self, op: Op, ty: Ty, aux: u16, a: Ref, b: Ref, c: u32) -> Ref {
        self.b.push(Inst { op, ty, aux, a, b, c }, 0)
    }
    fn end(&mut self, op: Op, a: Ref, l: &[u32]) {
        let l = self.b.add_list(l);
        self.push(op, Ty::None, 0, a, NONE, l);
        self.b.end();
        self.b.begin(false, false);
    }
    fn call(&mut self, f: u64, sig: usize, args: &[Ref]) {
        let l = self.b.add_list(&args.iter().map(|a| a.0).collect::<Vec<_>>());
        let f = self.b.sym(Sym::Global(f));
        self.push(Op::Call, Ty::None, 0, f, self.sigs[sig], l);
    }
    fn place(&mut self, p: Ref, at: usize) -> Ref {
        if at == 0 { p } else { self.push(Op::Offset, Ty::Ptr, 0, p, Ref::int(0).unwrap(), at as u32) }
    }
    fn step(&mut self) {
        let s = self.slots[(self.r.next(4) == 0) as usize];
        match self.r.next(16) {
            0..7 => {
                let n = [1, 2, 4, 8, 8][self.r.next(5)];
                let ty = [Ty::I8, Ty::I16, Ty::I32, Ty::I64][(n as u32).trailing_zeros() as usize];
                let at = self.r.next(32 / n) * n;
                let v = if self.r.next(2) == 0 { Ref::int(self.r.next(100) as i64).unwrap() } else if ty == Ty::I64 { self.x } else { self.push(Op::Trunc, ty, 0, self.x, NONE, Ty::I64 as u32) };
                self.push(Op::Store, ty, 0, s, v, at as u32);
            }
            7..11 => {
                let n = [8, 16, 24, 32, 12][self.r.next(5)];
                let from = self.r.next((32 - n) / 4 + 1) * 4;
                let from = self.place(s, from);
                let to = if self.r.next(4) == 0 && s == self.slots[0] { self.slots[1] } else { let at = self.r.next(5) * 8; self.place(self.to, at) };
                self.push(Op::Copy, Ty::None, 0, to, from, Ref::int(n as i64).unwrap().0);
            }
            11 => {
                let (at, n) = (self.r.next(3) * 8, 1 + self.r.next(16));
                let p = self.place(s, at);
                self.push(Op::Set, Ty::None, 0, p, Ref::int(7).unwrap(), Ref::int(n as i64).unwrap().0);
            }
            12 => {
                let at = self.r.next(4) * 8;
                let from = if self.r.next(2) == 0 { s } else { self.to };
                let v = self.push(Op::Load, Ty::I64, 0, from, NONE, at as u32);
                self.call(SEE, 1, &[v]);
            }
            13 => self.call(KEEP, 0, &[s]),
            _ => self.call(POKE, 1, &[self.x]),
        }
    }
    /// Steps that only some runs come to.
    fn maybe(&mut self) {
        let k = self.b.blocks.len() as u32 - 1;
        let bit = self.push(Op::And, Ty::I64, 0, self.way, Ref::int(1 << (self.asked % 3)).unwrap(), 0);
        let c = self.push(Op::Cmp, Ty::I64, Cond::Ne as u16, bit, Ref::int(0).unwrap(), 0);
        self.asked += 1;
        self.end(Op::Branch, c, &[k + 1, 0, k + 2, 0]);
        for _ in 0..1 + self.r.next(3) {
            self.step();
        }
        self.end(Op::Jump, NONE, &[k + 2, 0]);
    }
    fn some(&mut self, n: usize) {
        for _ in 0..n {
            if self.r.next(6) == 0 { self.maybe() } else { self.step() }
        }
    }
    fn round(&mut self) {
        let k = self.b.blocks.len() as u32;
        self.end(Op::Jump, NONE, &[k, 1, Ref::int(0).unwrap().0]);
        let n = self.push(Op::Param, Ty::I64, 0, NONE, NONE, 0);
        let steps = 2 + self.r.next(6);
        self.some(steps);
        if self.r.next(3) == 0 {
            self.call(KEEP, 0, &[self.slots[0]]);
        }
        let n = self.push(Op::Add, Ty::I64, 0, n, Ref::int(1).unwrap(), 0);
        let c = self.push(Op::Cmp, Ty::I64, Cond::ULt as u16, n, Ref::int(2).unwrap(), 0);
        let next = self.b.blocks.len() as u32;
        self.end(Op::Branch, c, &[k, 1, n.0, next, 0]);
    }
}
fn body(r: &mut Rng) -> Body {
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    let mut b = Body::default();
    b.add_sig(Conv::Rust, 0, &[arg(Ty::Ptr), arg(Ty::I64), arg(Ty::I64)], &[]);
    let sigs = [Ty::Ptr, Ty::I64].map(|t| b.add_sig(Conv::Rust, NO_UNWIND, &[arg(t)], &[]));
    b.begin(false, false);
    let mut m = Make { b, r, slots: vec![], to: NONE, way: NONE, x: NONE, sigs, asked: 0 };
    m.to = m.push(Op::Param, Ty::Ptr, 0, NONE, NONE, 0);
    m.way = m.push(Op::Param, Ty::I64, 0, NONE, NONE, 1);
    m.x = m.push(Op::Param, Ty::I64, 0, NONE, NONE, 2);
    for s in 0..2 {
        m.b.slots.push(Slot { size: Const::Bits(32), align: Const::Bits(16) });
        let p = m.push(Op::SlotAddr, Ty::Ptr, 0, NONE, NONE, s);
        m.slots.push(p);
    }
    let n = m.r.next(8);
    m.some(n);
    if m.r.next(2) == 0 {
        m.round();
    }
    let n = 1 + m.r.next(8);
    m.some(n);
    let l = m.b.add_list(&[]);
    m.push(Op::Return, Ty::None, 0, NONE, NONE, l);
    m.b.end();
    m.b
}
fn observe(b: &Body, way: u64, mut m: Memory) -> Result<Vec<Vec<Option<u8>>>, String> {
    let to = m.add((0..64).map(|k| Some(100 + k)).collect());
    let mut o = Outside { kept: vec![], seen: vec![] };
    match run_in(b, &[to, way, 0x8877_6655_4433_2211], &mut m, &mut o, &mut 10_000)? {
        End::Returns(_) => {}
        e => return Err(format!("{e:?}")),
    }
    o.seen.push(m.at(to, 64)?.to_vec());
    Ok(o.seen)
}
/// Bytes that were never written may have become anything.
fn same(was: &[Vec<Option<u8>>], now: &[Vec<Option<u8>>]) -> bool {
    was.len() == now.len() && was.iter().zip(now).all(|(a, b)| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.is_none() || x == y))
}
fn all() {
    let from = std::env::var("FROM").map_or(1, |v| v.parse().unwrap());
    let (mut ran, mut gone, mut o) = (0, 0, opt::Opt::default());
    for s in from..from + 60_000u64 {
        let b = body(&mut Rng(s * 0x9e37_79b9 + 11));
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let mut now = b.clone();
        o.run(&mut now);
        verify_final(&now).unwrap_or_else(|e| panic!("seed {s}: {e}\n{}", write(&now)));
        let copies = |b: &Body| b.insts.iter().filter(|i| i.op == Op::Copy).count();
        gone += copies(&b) - copies(&now).min(copies(&b));
        for way in 0..8 {
            let Ok(was) = observe(&b, way, Memory::default()) else { continue };
            ran += 1;
            // It may carry along what was never written.
            let is = observe(&now, way, Memory::with_garbage(0xe7));
            assert!(is.as_ref().is_ok_and(|n| same(&was, n)), "seed {s}, {way}: {was:?}\nnow {is:?}\n{}\n=====\n{}", write(&b), write(&now));
        }
    }
    println!("{ran} runs, {gone} copies gone");
    assert!(ran > 100_000 && gone > 10_000, "{ran} {gone}");
}
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[test]
fn copies_carry_what_was_written() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    all();
}
#[cfg(feature = "plant")]
#[test]
fn planted_mistakes_are_found() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    all();
    for p in [162, 163] {
        opt::tidy::PLANT.store(p, std::sync::atomic::Ordering::Relaxed);
        let found = std::panic::catch_unwind(all).is_err();
        opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(found, "plant {p}");
    }
}
