//! Random functions that write, fill, copy and read ranges of slots: long ranges that are only copied, fields that overlap or have odd
//! sizes, copies that cut across both. Turning slots into values may not change what comes out.
use form::random::Rng;
use form::run::{Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;

const NONE: Ref = Ref::NONE;
const TYPES: [Ty; 7] = [Ty::I8, Ty::I16, Ty::I32, Ty::I64, Ty::I64, Ty::F64, Ty::V128];

struct World;
impl Around for World {
    fn symbol(&mut self, _: u64) -> Result<u64, String> {
        Err("no".into())
    }
    fn call(&mut self, _: &mut Memory, _: Callee, _: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        Err("no".into())
    }
}
fn int(v: i64) -> Ref {
    Ref::int(v).unwrap()
}

struct Make<'a> {
    b: Body,
    r: &'a mut Rng,
    /// Address, size, alignment and where the fields are: the slots, then memory of the caller.
    places: Vec<(Ref, u32, u32, Vec<(u32, Ty)>)>,
    sum: Ref,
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
    fn align(&self, k: usize, at: u32) -> u16 {
        self.places[k].2.min(if at == 0 { 15 } else { at.trailing_zeros() }) as u16
    }
    fn at(&mut self, k: usize, at: u32) -> Ref {
        let p = self.places[k].0;
        if at == 0 { p } else { self.push(Op::Offset, Ty::Ptr, 0, p, int(0), at) }
    }
    fn mix(&mut self, x: Ref) {
        let y = self.push(Op::Mul, Ty::I64, 0, self.sum, int(31), 0);
        self.sum = self.push(Op::Add, Ty::I64, 0, y, x, 0);
    }
    fn value(&mut self, ty: Ty) -> Ref {
        let more = int(0x123_4567 + self.r.next(1000) as i64);
        let x = self.push(Op::Add, Ty::I64, 0, self.sum, more, 0);
        match ty {
            Ty::I64 => x,
            Ty::F64 => self.push(Op::Bits, ty, 0, x, NONE, Ty::I64 as u32),
            Ty::V128 => {
                let y = self.push(Op::Mul, Ty::I64, 0, x, int(77), 0);
                self.push(Op::Join, ty, 0, x, y, 0)
            }
            _ => self.push(Op::Trunc, ty, 0, x, NONE, Ty::I64 as u32),
        }
    }
    fn access(&mut self, write: bool) {
        let k = self.r.next(self.places.len());
        if self.places[k].3.is_empty() {
            return;
        }
        let f = self.r.next(self.places[k].3.len());
        let (at, ty) = self.places[k].3[f];
        let (p, c) = if self.r.next(3) == 0 { (self.at(k, at), 0) } else { (self.places[k].0, at) };
        let aux = self.align(k, at) << Mem::ALIGN;
        if write {
            let x = self.value(ty);
            self.push(Op::Store, ty, aux, p, x, c);
            return;
        }
        let x = self.push(Op::Load, ty, aux, p, NONE, c);
        match ty {
            Ty::I64 => self.mix(x),
            Ty::F64 => {
                let x = self.push(Op::Bits, Ty::I64, 0, x, NONE, ty as u32);
                self.mix(x);
            }
            Ty::V128 => {
                for h in 0..2 {
                    let y = self.push(Op::Half, Ty::I64, h, x, NONE, 0);
                    self.mix(y);
                }
            }
            _ => {
                let x = self.push(Op::ZExt, Ty::I64, 0, x, NONE, ty as u32);
                self.mix(x);
            }
        }
    }
    fn copy(&mut self) {
        let (t, f) = (self.r.next(self.places.len()), self.r.next(self.places.len()));
        let most = self.places[t].1.min(self.places[f].1) as usize;
        // Mostly whole, or a range at the same distance; sometimes from anywhere to anywhere.
        let n = if self.r.next(3) > 0 { most } else { 1 + self.r.next(most) } as u32;
        let (mut x, mut y) = (0, 0);
        match self.r.next(4) {
            0 => (x, y) = (self.r.next((self.places[t].1 - n) as usize + 1) as u32, self.r.next((self.places[f].1 - n) as usize + 1) as u32),
            1 => {
                x = self.r.next(most - n as usize + 1) as u32;
                y = x;
            }
            _ => {}
        }
        let mut over = 0;
        if t == f {
            if self.r.next(4) == 0 {
                (x, y) = (self.r.next(most - n as usize + 1) as u32, self.r.next(most - n as usize + 1) as u32);
                over = Mem::OVERLAP;
            } else if x.abs_diff(y) < n {
                return;
            }
        }
        let aux = over | self.align(t, x) << Mem::ALIGN | self.align(f, y) << Mem::ALIGN_FROM;
        let (p, q) = (self.at(t, x), self.at(f, y));
        self.push(Op::Copy, Ty::None, aux, p, q, int(n as i64).0);
    }
    fn fill(&mut self) {
        let k = self.r.next(self.places.len());
        let size = self.places[k].1 as usize;
        let n = if self.r.next(2) == 0 { size } else { 1 + self.r.next(size) };
        let at = self.r.next(size - n + 1) as u32;
        let p = self.at(k, at);
        let x = if self.r.next(2) == 0 { int(self.r.next(100) as i64) } else { self.value(Ty::I8) };
        self.push(Op::Set, Ty::None, self.align(k, at) << Mem::ALIGN, p, x, int(n as i64).0);
    }
    fn some(&mut self, deep: u32) {
        for _ in 0..1 + self.r.next(6) {
            match self.r.next(if deep > 0 { 15 } else { 13 }) {
                0..=2 => self.access(true),
                3..=5 => self.access(false),
                6..=9 => self.copy(),
                10 | 11 => self.fill(),
                12 => {
                    let s = self.r.next(self.places.len() - 1);
                    let op = if self.r.next(2) == 0 { Op::Dead } else { Op::Live };
                    self.push(op, Ty::None, 0, NONE, NONE, s as u32);
                    if self.r.next(4) > 0 {
                        self.push(Op::Live, Ty::None, 0, NONE, NONE, s as u32);
                        let (p, n) = (self.places[s].0, self.places[s].1);
                        self.push(Op::Set, Ty::None, 0, p, int(7), int(n as i64).0);
                    }
                }
                13 => {
                    let c = self.push(Op::And, Ty::I64, 0, self.sum, int(1), 0);
                    let c = self.push(Op::Cmp, Ty::I64, Cond::Eq as u16, c, int(0), 0);
                    let end = self.b.insts.len();
                    self.end(Op::Branch, c, &[0, 0, 0, 0]);
                    let before = self.sum;
                    let mut ends = vec![];
                    for k in 0..2 {
                        let new = self.b.begin(false, false);
                        let l = self.b.insts[end].c as usize + 1;
                        self.b.lists[l + 2 * k] = new;
                        self.sum = before;
                        self.some(deep - 1);
                        ends.push(self.b.insts.len());
                        let sum = self.sum.0;
                        self.end(Op::Jump, NONE, &[0, 1, sum]);
                    }
                    let new = self.b.begin(false, false);
                    for e in ends {
                        let l = self.b.insts[e].c as usize + 1;
                        self.b.lists[l] = new;
                    }
                    self.sum = self.push(Op::Param, Ty::I64, 0, NONE, NONE, 0);
                }
                _ => {
                    let head = self.b.blocks.len() as u32;
                    let sum = self.sum.0;
                    self.end(Op::Jump, NONE, &[head, 2, int(0).0, sum]);
                    self.b.begin(false, false);
                    let n = self.push(Op::Param, Ty::I64, 0, NONE, NONE, 0);
                    self.sum = self.push(Op::Param, Ty::I64, 0, NONE, NONE, 1);
                    self.some(deep - 1);
                    let n = self.push(Op::Add, Ty::I64, 0, n, int(1), 0);
                    let c = self.push(Op::Cmp, Ty::I64, Cond::ULt as u16, n, int(3), 0);
                    let next = self.b.blocks.len() as u32;
                    let sum = self.sum.0;
                    self.end(Op::Branch, c, &[head, 2, n.0, sum, next, 0]);
                    self.b.begin(false, false);
                }
            }
        }
    }
}

const OUTSIDE: u32 = 300;
/// `fn(outside: 300 bytes, x: i64) -> i64`
fn body(r: &mut Rng) -> Body {
    let mut b = Body::default();
    let arg = |ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    b.add_sig(Conv::Rust, 0, &[arg(Ty::Ptr), arg(Ty::I64)], &[arg(Ty::I64)]);
    b.begin(false, false);
    let mut m = Make { b, r, places: vec![], sum: NONE };
    let out = m.push(Op::Param, Ty::Ptr, 0, NONE, NONE, 0);
    m.sum = m.push(Op::Param, Ty::I64, 0, NONE, NONE, 1);
    // The fields stand at the same places in most slots, as in a struct that goes from hand to hand.
    let dense = m.r.next(4) == 0;
    let fields = |r: &mut Rng, n: u32| -> Vec<(u32, Ty)> {
        (0..r.next(5))
            .filter_map(|_| {
                let ty = TYPES[r.next(TYPES.len())];
                let at = r.next(if dense { n as usize } else { 40.min(n as usize) }) as u32;
                let at = if r.next(3) == 0 { at } else { at & !(ty.bytes() - 1) };
                (at + ty.bytes() <= n).then_some((at, ty))
            })
            .collect()
    };
    let common = fields(m.r, 300);
    for s in 0..2 + m.r.next(4) {
        let n = [5, 24, 64, 65, 72, 100, 136, 264, 300][m.r.next(9)] as u32;
        let align = m.r.next(5) as u32;
        let mut f: Vec<_> = common.iter().copied().filter(|&(at, ty)| at + ty.bytes() <= n && m.r.next(3) > 0).collect();
        if m.r.next(3) == 0 {
            f.extend(fields(m.r, n));
        }
        m.b.slots.push(Slot { size: Const::Bits(n as u64), align: Const::Bits(1 << align) });
        let p = m.push(Op::SlotAddr, Ty::Ptr, 0, NONE, NONE, s as u32);
        m.places.push((p, n, align, f));
        if m.r.next(4) > 0 {
            m.push(Op::Set, Ty::None, 0, p, int(s as i64 + 1), int(n as i64).0);
        }
    }
    let f = fields(m.r, OUTSIDE);
    m.places.push((out, OUTSIDE, 0, f));
    for _ in 0..1 + m.r.next(3) {
        m.some(2);
    }
    let x = m.sum;
    m.end(Op::Return, NONE, &[x.0]);
    m.b
}

type Seen = (End, Vec<Option<u8>>);
fn observe(b: &Body, x: u64, garbage: bool) -> Result<Seen, String> {
    let mut m = if garbage { Memory::with_garbage(0xa5) } else { Memory::default() };
    let out = m.add((0..OUTSIDE).map(|k| Some(k as u8 ^ 0x5a)).collect());
    let end = run_in(b, &[out, x], &mut m, &mut World, &mut 100_000)?;
    Ok((end, m.piece(out)?.clone()))
}
fn same(before: &Seen, after: &Result<Seen, String>) -> bool {
    after.as_ref().is_ok_and(|a| before.0 == a.0 && before.1.iter().zip(&a.1).all(|(x, y)| x.is_none() || x == y))
}

/// What went wrong, how many runs, how many slots left and how many were cut.
fn seeds(from: u64, n: u64) -> (Option<String>, [u64; 3]) {
    let mut c = [0; 3];
    let (mut slots, mut spare) = (opt::slots::Slots::default(), Body::default());
    for s in from..from + n {
        let b = body(&mut Rng(s * 0x9e37_79b9 + 79));
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let mut now = b.clone();
        slots.run(&mut now, &mut spare);
        if let Err(e) = verify_final(&now) {
            return (Some(format!("seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&now))), c);
        }
        for x in 0..4 {
            let Ok(before) = observe(&b, x, false) else { continue };
            c[0] += 1;
            let after = observe(&now, x, true);
            if !same(&before, &after) {
                return (Some(format!("seed {s}, {x}: {before:?}\nnow {after:?}\n{}\n=====\n{}", write(&b), write(&now))), c);
            }
        }
    }
    (c[1], c[2]) = (slots.promoted, slots.cut);
    (None, c)
}

#[test]
fn slots_as_values_do_the_same() {
    let count: u64 = std::env::var("SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(400_000);
    let all: Vec<_> = std::thread::scope(|s| {
        let t: Vec<_> = (0..8).map(|k| s.spawn(move || seeds(1 + k * count / 8, count / 8))).collect();
        t.into_iter().map(|t| t.join().unwrap()).collect()
    });
    if let Some(w) = all.iter().find_map(|a| a.0.as_ref()) {
        panic!("{w}");
    }
    let c = [0, 1, 2].map(|k| all.iter().map(|a| a.1[k]).sum::<u64>());
    println!("{} runs, {} slots became values, {} of them only in part", c[0], c[1], c[2]);
    assert!(c[0] > count / 2 && c[2] > count / 20, "{c:?}");
    #[cfg(feature = "plant")]
    for k in 66..=72 {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        let found = std::panic::catch_unwind(|| seeds(1, 100_000)).map_or(Some(0), |(wrong, c)| wrong.map(|_| c[0]));
        println!("planted mistake {k}: {}", found.map_or("SURVIVES".into(), |n| if n == 0 { "stops the pass".into() } else { format!("found after {n} runs") }));
        assert!(found.is_some(), "planted mistake {k} survives");
    }
}
