//! Random control flow: jumps from anywhere to anywhere, so loops nest, share blocks, have several jumps back, exits from the middle and
//! more than one way in. Variables are slots; the slots pass makes them values that live across the jumps.
//! `planted_mistakes_are_found` needs `--features plant`.
use form::random::Rng;
use form::run::{ARGUMENT, Around, Callee, End, Memory, run_in};
use form::text::write;
use form::verify::verify_final;
use form::*;

type Seen = (End, Vec<u8>, Vec<(u64, u64)>);
/// Functions 0 and 1 write into the caller's memory and wherever function 4 has been given an address; 3 may throw.
#[derive(Default)]
struct Others {
    calls: Vec<(u64, u64)>,
    given: Vec<u64>,
}
/// Behind every definition with a fact stands a division that fails if it does not hold.
fn checked(b: &Body) -> Body {
    if b.fact_of.is_empty() {
        return b.clone();
    }
    let mut out = Body { consts: b.consts.clone(), syms: b.syms.clone(), slots: b.slots.clone(), sigs: b.sigs.clone(), args: b.args.clone(), needs: b.needs, ..Body::default() };
    let mut map = vec![NONE; b.insts.len()];
    for q in &b.blocks {
        out.begin(q.cold != 0, false);
        out.blocks.last_mut().unwrap().landing = q.landing;
        let mut wait = vec![];
        for v in q.start..q.end {
            let mut i = b.insts[v as usize];
            let get = |r: Ref| if r.0 < 1 << 30 { map[r.0 as usize] } else { r };
            let [x, y, z] = i.op.operands();
            if x {
                i.a = get(i.a);
            }
            if y {
                i.b = get(i.b);
            }
            if z {
                i.c = get(Ref(i.c)).0;
            }
            if i.op.has_list() {
                let mut l = b.list(i.c).to_vec();
                b.list_operands(&i, |k| l[k] = get(Ref(l[k])).0);
                i.c = out.add_list(&l);
            }
            map[v as usize] = out.push(i, 0);
            if b.fact(v).flags & (RANGE | NOT_NULL) != 0 {
                wait.push(v);
            }
            if v + 1 < q.start + q.params as u32 || i.op.has_second() {
                continue;
            }
            for v in wait.drain(..) {
                let (f, ty, x) = (b.fact(v), b.insts[v as usize].result(), map[v as usize]);
                let mut put = |op, ty, aux, a, b| out.push(Inst { op, ty, aux, a, b, c: 0 }, 0);
                let mut ok = vec![];
                if f.flags & RANGE != 0 {
                    assert!(f.lo == 0 && f.hi < 1 << 29);
                    ok.push(put(Op::Cmp, ty, Cond::ULe as u16, x, int(f.hi as i64)));
                }
                if f.flags & NOT_NULL != 0 {
                    ok.push(put(Op::Cmp, ty, Cond::Ne as u16, x, int(0)));
                }
                for c in ok {
                    put(Op::UDiv, Ty::I8, 0, int(1), c);
                }
            }
        }
        out.end();
    }
    out
}
impl Around for Others {
    fn symbol(&mut self, _: u64) -> Result<u64, String> {
        Err("no address of a symbol is taken here".into())
    }
    fn call(&mut self, m: &mut Memory, to: Callee, a: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        let Callee::Symbol(f) = to else { return Err("an unknown callee".into()) };
        if f == 4 {
            self.given.push(a[0]);
            self.calls.push((4, 0));
            return Ok(Ok([1, 0]));
        }
        self.calls.push((f, a[0]));
        let h = (f + self.calls.len() as u64 ^ a[0]).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(23);
        if f < 2 {
            for at in self.given.iter().copied().chain([ARGUMENT]) {
                m.write(at + 8 * (h >> 3 & 3), 8, h & 0xff)?;
            }
        }
        Ok(if f == 3 && h % 5 == 0 { Err(h | 1) } else { Ok([h, 0]) })
    }
}
fn observe(b: &Body, seed: u64, mut steps: u64) -> Result<Seen, String> {
    let mut r = Rng(seed * 77 + 5);
    let mut m = Memory::default();
    let at = m.add((0..256).map(|_| Some(r.next(256) as u8)).collect());
    assert_eq!(at, ARGUMENT);
    let mut others = Others::default();
    let b = &checked(b);
    let end = run_in(b, &[seed % 7, at], &mut m, &mut others, &mut steps)?;
    let memory = m.at(at, 256)?.iter().map(|x| x.unwrap_or(0)).collect();
    Ok((end, memory, others.calls))
}

const VARS: usize = 5;
const NONE: Ref = Ref::NONE;
fn int(v: i64) -> Ref {
    Ref::int(v).unwrap()
}

struct Flow<'a> {
    b: Body,
    r: &'a mut Rng,
    var: Vec<Ref>,
    ptr: Vec<Ref>,
    array: Ref,
    /// A flag and a number: while the flag is set, the number is at most 63.
    pair: Ref,
    /// The number is garbage until the flag is set, as in an `Option`.
    raw: bool,
    p: Ref,
    call: Ref,
    give: Ref,
    /// How many different places the memory accesses of this function use: few let them meet more often.
    places: usize,
    /// Mostly loads and stores of the caller's first words.
    memory: bool,
    deep: bool,
    /// Some blocks end with a call that may throw; two landings share them all.
    throws: bool,
}
impl Flow<'_> {
    fn put(&mut self, op: Op, ty: Ty, aux: u16, a: Ref, b: Ref, c: u32) -> Ref {
        self.b.push(Inst { op, ty, aux, a, b, c }, 1)
    }
    fn get(&mut self) -> Ref {
        if self.r.next(5) == 0 {
            return int(self.r.next(9) as i64);
        }
        let k = self.r.next(VARS);
        let a = self.var[k];
        self.put(Op::Load, Ty::I64, 0, a, NONE, 0)
    }
    fn set(&mut self, x: Ref) {
        let k = self.r.next(VARS);
        let a = self.var[k];
        self.put(Op::Store, Ty::I64, 0, a, x, 0);
    }
    /// Somewhere in the memory of the caller or in the array.
    fn address(&mut self) -> Ref {
        let from = if self.r.next(2) == 0 { self.p } else { self.array };
        match self.r.next(4) {
            0 | 3 => from,
            1 => {
                let at = int(8 * self.r.next(self.places) as i64);
                self.put(Op::Offset, Ty::Ptr, 0, from, at, 0)
            }
            _ => {
                let i = self.get();
                let i = self.put(Op::And, Ty::I64, 0, i, int(3), 0);
                self.put(Op::Offset, Ty::Ptr, 3, from, i, 0)
            }
        }
    }
    fn step(&mut self) {
        if self.memory && self.r.next(4) > 0 {
            let (a, at) = (self.p, 8 * self.r.next(self.places) as u32);
            if self.r.next(2) == 0 {
                let v = self.put(Op::Load, Ty::I64, 0, a, NONE, at);
                self.set(v);
            } else {
                let x = self.get();
                self.put(Op::Store, Ty::I64, 0, a, x, at);
            }
            return;
        }
        if self.r.next(6) == 0 {
            // A buffer of a call that was inlined: garbage, written, read, garbage. Now and then nobody says when it ends.
            let s = (VARS + 4 + self.r.next(3)) as u32;
            self.put(Op::Live, Ty::None, 0, NONE, NONE, s);
            let (a, x) = (self.put(Op::SlotAddr, Ty::Ptr, 0, NONE, NONE, s), self.get());
            self.put(Op::Store, Ty::I64, 0, a, x, 0);
            let y = self.get();
            self.put(Op::Store, Ty::I64, 0, a, y, 8);
            let deep = std::mem::replace(&mut self.deep, true);
            if !deep && self.r.next(2) == 0 {
                self.step();
            }
            let i = self.get();
            let i = self.put(Op::And, Ty::I64, 0, i, int(1), 0);
            let at = self.put(Op::Offset, Ty::Ptr, 3, a, i, 0);
            let v = self.put(Op::Load, Ty::I64, 0, at, NONE, 0);
            self.deep = deep;
            self.set(v);
            if self.r.next(4) > 0 {
                self.put(Op::Dead, Ty::None, 0, NONE, NONE, s);
            }
            return;
        }
        if self.r.next(8) == 0 {
            let (pair, x, small) = (self.pair, self.get(), self.r.next(2) == 0);
            match self.r.next(3) {
                0 if !self.raw => {
                    let v = self.put(Op::Load, Ty::I64, 0, pair, NONE, 8);
                    let v = self.put(Op::And, Ty::I64, 0, v, int(127), 0);
                    self.set(v);
                }
                _ => {
                    self.put(Op::Store, Ty::I64, 0, pair, int(0), 0);
                    let x = if small { self.put(Op::And, Ty::I64, 0, x, int(63), 0) } else { x };
                    self.put(Op::Store, Ty::I64, 0, pair, x, 8);
                    self.put(Op::Store, Ty::I64, 0, pair, int(small as i64), 0);
                }
            }
            return;
        }
        match self.r.next(14) {
            0..=2 => {
                let (x, y) = (self.get(), self.get());
                let op = [Op::Add, Op::Sub, Op::Mul, Op::Xor, Op::And, Op::Or][self.r.next(6)];
                let v = self.put(op, Ty::I64, 0, x, y, 0);
                self.set(v);
            }
            3 => {
                let (x, y) = (self.get(), self.get());
                let v = self.put(Op::AddO, Ty::I64, 0, x, y, 0);
                let s = self.put(Op::Second, Ty::I8, 0, v, NONE, 0);
                self.set(v);
                let s = self.put(Op::ZExt, Ty::I64, 0, s, NONE, Ty::I8 as u32);
                self.set(s);
            }
            4..=6 => {
                let a = self.address();
                let v = self.put(Op::Load, Ty::I64, 0, a, NONE, 0);
                self.set(v);
            }
            7..=8 => {
                let (a, x) = (self.address(), self.get());
                self.put(Op::Store, Ty::I64, 0, a, x, 0);
            }
            9 => {
                let (to, from) = (self.address(), self.address());
                self.put(Op::Copy, Ty::None, Mem::OVERLAP, to, from, int(8).0);
            }
            10 => {
                // A pointer that may be null.
                let k = self.r.next(2);
                let (a, x) = (self.ptr[k], if self.r.next(2) == 0 { int(0) } else { self.address() });
                self.put(Op::Store, Ty::Ptr, 0, a, x, 0);
            }
            11 => {
                if self.r.next(6) == 0 {
                    let (s, l) = (self.b.sym(Sym::Global(4)), self.b.add_list(&[self.array.0]));
                    self.put(Op::Call, Ty::I64, 0, s, self.give, l);
                    return;
                }
                let x = self.get();
                let f = [0, 1, 1, 3][self.r.next(4)];
                let s = self.b.sym(Sym::Global(f));
                let l = self.b.add_list(&[x.0, int(7).0]);
                let v = self.put(Op::Call, Ty::I64, 0, s, self.call, l);
                self.set(v);
            }
            _ => {
                let v = self.get();
                self.set(v);
            }
        }
    }
    fn cond(&mut self) -> Ref {
        let (k, y) = (self.r.next(VARS), self.get());
        let a = self.var[k];
        let x = self.put(Op::Load, Ty::I64, 0, a, NONE, 0);
        let c = [Cond::Eq, Cond::Ne, Cond::ULt, Cond::ULe, Cond::SLt, Cond::UGt][self.r.next(6)] as u16;
        self.put(Op::Cmp, Ty::I64, c, x, y, 0)
    }
}

/// Jumps go to blocks by number; `Body` has the blocks in the order they were made, which `layout_by` repairs.
fn flow(r: &mut Rng) -> Body {
    let n = 3 + r.next(11) as u32;
    let mut f = Flow { b: Body::default(), r, var: vec![], ptr: vec![], array: NONE, pair: NONE, raw: false, p: NONE, call: NONE, give: NONE, places: 0, memory: false, deep: false, throws: false };
    f.memory = f.r.next(4) == 0;
    f.raw = f.r.next(2) == 0;
    f.throws = f.r.next(3) == 0;
    let mut calls = vec![];
    f.places = 1 + f.r.next(if f.memory { 2 } else { 4 });
    let arg = |ty: Ty| Arg { ty, how: How::Plain, align: 0, size: 0, flags: 0 };
    f.b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::Ptr)], &[arg(Ty::I64)]);
    f.call = f.b.add_sig(Conv::Rust, 0, &[arg(Ty::I64), arg(Ty::I32)], &[arg(Ty::I64)]);
    f.give = f.b.add_sig(Conv::Rust, 0, &[arg(Ty::Ptr)], &[arg(Ty::I64)]);
    f.b.begin(false, false);
    let x = f.put(Op::Param, Ty::I64, 0, NONE, NONE, 0);
    f.p = f.put(Op::Param, Ty::Ptr, 0, NONE, NONE, 1);
    for k in 0..VARS + 4 {
        let size = [8, 64, 16][(k >= VARS + 2) as usize + (k == VARS + 3) as usize];
        f.b.slots.push(Slot { size: Const::Bits(size), align: Const::Bits(8) });
        let a = f.put(Op::SlotAddr, Ty::Ptr, 0, NONE, NONE, k as u32);
        let set = if k == VARS + 3 && f.raw { 8 } else { size };
        f.put(Op::Set, Ty::None, 0, a, int(0), int(set as i64).0);
        match k {
            k if k < VARS => f.var.push(a),
            k if k < VARS + 2 => f.ptr.push(a),
            k if k == VARS + 2 => f.array = a,
            _ => f.pair = a,
        }
    }
    // A place that depends on the input keeps this slot in memory.
    let a = f.pair;
    if !f.raw {
        f.put(Op::Store, Ty::I64, 0, a, int(500), 8);
    }
    let i = f.put(Op::And, Ty::I64, 0, x, int(1), 0);
    let a = f.put(Op::Offset, Ty::Ptr, 3, f.pair, i, 0);
    f.put(Op::Store, Ty::I64, 0, a, int(0), 0);
    f.b.slots.extend([Slot { size: Const::Bits(16), align: Const::Bits(8) }; 3]);
    let a = f.var[0];
    f.put(Op::Store, Ty::I64, 0, a, x, 0);
    let l = f.b.add_list(&[1, 0]);
    f.put(Op::Jump, Ty::None, 0, NONE, NONE, l);
    f.b.end();
    for k in 1..=n {
        f.b.begin(false, false);
        if k == n {
            let mut sum = int(1);
            for v in 0..VARS {
                let a = f.var[v];
                let x = f.put(Op::Load, Ty::I64, 0, a, NONE, 0);
                let m = f.put(Op::Mul, Ty::I64, 0, sum, int(31), 0);
                sum = f.put(Op::Add, Ty::I64, 0, m, x, 0);
            }
            let l = f.b.add_list(&[sum.0]);
            f.put(Op::Return, Ty::None, 0, NONE, NONE, l);
            f.b.end();
            break;
        }
        for _ in 0..f.r.next(4) {
            f.step();
        }
        // Mostly on, a quarter back.
        let to = |f: &mut Flow| match f.r.next(8) {
            0 | 1 => 1 + f.r.next(k as usize) as u32,
            2 | 3 => k + 1 + f.r.next((n - k) as usize) as u32,
            _ => k + 1,
        };
        if f.throws && f.r.next(3) == 0 {
            // What has to be dropped, as rustc writes it down.
            for _ in 0..1 + f.r.next(2) {
                let x = int(f.r.next(3) as i64);
                f.set(x);
            }
            let (x, normal, land) = (f.get(), to(&mut f), f.r.next(2) as u32);
            let l = f.b.add_list(&[2, x.0, int(7).0, 0, 0, 0, 0]);
            let s = f.b.sym(Sym::Global(3));
            let v = f.put(Op::Invoke, Ty::None, 1, s, f.call, l);
            calls.push((v, normal, land));
            f.b.end();
            continue;
        }
        match f.r.next(9) {
            0 | 1 => {
                let l = [to(&mut f), 0];
                let l = f.b.add_list(&l);
                f.put(Op::Jump, Ty::None, 0, NONE, NONE, l);
            }
            2 | 3 => {
                // A counter of its own: up to a small number, then on.
                let v = f.r.next(VARS);
                let (a, by, end) = (f.var[v], 1 + f.r.next(2) as i64, 2 + f.r.next(6) as i64);
                let x = f.put(Op::Load, Ty::I64, 0, a, NONE, 0);
                let x = f.put(Op::Add, Ty::I64, 0, x, int(by), 0);
                f.put(Op::Store, Ty::I64, 0, a, x, 0);
                let c = f.put(Op::Cmp, Ty::I64, Cond::ULt as u16, x, int(end), 0);
                let l = [1 + f.r.next(k as usize) as u32, 0, k + 1, 0];
                let l = f.b.add_list(&l);
                f.put(Op::Branch, Ty::None, 0, c, NONE, l);
            }
            4 => {
                let x = f.get();
                let l = [to(&mut f), 0, int(1).0, to(&mut f), 0, int(2).0, to(&mut f), 0];
                let l = f.b.add_list(&l);
                f.put(Op::Switch, Ty::I64, 0, x, NONE, l);
            }
            5 | 6 => {
                // Something that may only be done behind its test: read through a pointer, or divide. Its own block does it.
                let other = to(&mut f);
                let l = f.b.add_list(&[1000 + k, 0, other, 0]);
                let kind = f.r.next(4);
                let c = if kind == 3 {
                    let a = f.pair;
                    let x = f.put(Op::Load, Ty::I64, 0, a, NONE, 0);
                    f.put(Op::Cmp, Ty::I64, Cond::UGt as u16, x, int(0), 0)
                } else if kind == 2 {
                    // A small number behind its test: from there on its range is a fact.
                    let v = f.r.next(VARS);
                    let from = [f.var[v], f.p, f.array][f.r.next(3)];
                    let (a, at) = (from, if from == f.var[v] { 0 } else { 8 * f.r.next(f.places) as u32 });
                    let x = f.put(Op::Load, Ty::I64, 0, a, NONE, at);
                    f.put(Op::Cmp, Ty::I64, Cond::ULe as u16, x, int(63), 0)
                } else if kind == 0 {
                    let a = f.ptr[f.r.next(2)];
                    let p = f.put(Op::Load, Ty::Ptr, 0, a, NONE, 0);
                    f.put(Op::Cmp, Ty::Ptr, Cond::Ne as u16, p, int(0), 0)
                } else {
                    let v = f.r.next(VARS);
                    let a = f.var[v];
                    let x = f.put(Op::Load, Ty::I64, 0, a, NONE, 0);
                    f.put(Op::Cmp, Ty::I64, Cond::Ne as u16, x, int(0), 0)
                };
                f.put(Op::Branch, Ty::None, 0, c, NONE, l);
            }
            _ => {
                let c = f.cond();
                let l = [to(&mut f), 0, to(&mut f), 0];
                let l = f.b.add_list(&l);
                f.put(Op::Branch, Ty::None, 0, c, NONE, l);
            }
        }
        f.b.end();
    }
    // The guarded blocks stand at the end.
    for k in 1..n {
        let q = f.b.blocks[k as usize];
        let end = f.b.insts[q.end as usize - 1];
        if end.op != Op::Branch || f.b.list(end.c)[0] != 1000 + k {
            continue;
        }
        let test = f.b.insts[end.a.0 as usize];
        let x = f.b.insts[test.a.0 as usize];
        let new = f.b.begin(false, false);
        let flag = test.aux == Cond::UGt as u16;
        let v = f.put(Op::Load, x.ty, 0, x.a, NONE, if flag { 8 } else { x.c });
        let small = flag || test.aux == Cond::ULe as u16;
        if f.r.next(3) > 0 {
            f.b.know(v.0, Fact { lo: 0, hi: if small { 63 } else { 0 }, flags: if small { RANGE } else { NOT_NULL } });
        }
        let v = if small {
            // Whoever believes the fact leaves this out.
            match f.r.next(3) {
                0 => f.put(Op::And, Ty::I64, 0, v, int(127), 0),
                1 => f.put(Op::LShr, Ty::I64, 0, v, int(6), 0),
                _ => f.put(Op::URem, Ty::I64, 0, v, int(64), 0),
            }
        } else if x.ty == Ty::Ptr {
            f.put(Op::Load, Ty::I64, 0, v, NONE, 0)
        } else {
            let y = f.get();
            f.put(Op::UDiv, Ty::I64, 0, y, v, 0)
        };
        f.set(v);
        let l = f.b.add_list(&[k + 1, 0]);
        f.put(Op::Jump, Ty::None, 0, NONE, NONE, l);
        f.b.end();
        f.b.lists[end.c as usize + 1] = new;
    }
    let mut lands = [0; 2];
    for land in 0..2 {
        if !calls.iter().any(|c| c.2 == land as u32) {
            continue;
        }
        lands[land] = f.b.begin(f.r.next(2) == 0, true);
        let e = f.put(Op::Param, Ty::Ptr, 0, NONE, NONE, 0);
        if f.r.next(2) == 0 {
            f.step();
        }
        let v = f.r.next(VARS);
        let a = f.var[v];
        let x = f.put(Op::Load, Ty::I64, 0, a, NONE, 0);
        let y = int(f.r.next(2) as i64);
        let c = f.put(Op::Cmp, Ty::I64, Cond::Ne as u16, x, y, 0);
        let more = f.b.blocks.len() as u32 + 1;
        let l = f.b.add_list(&[more, 0, 1 + f.r.next(n as usize) as u32, 0]);
        f.put(Op::Branch, Ty::None, 0, c, NONE, l);
        f.b.end();
        f.b.begin(false, false);
        let c = f.cond();
        let l = f.b.add_list(&[more + 1, 0, 1 + f.r.next(n as usize) as u32, 0]);
        f.put(Op::Branch, Ty::None, 0, c, NONE, l);
        f.b.end();
        f.b.begin(false, false);
        f.put(Op::Resume, Ty::None, 0, e, NONE, 0);
        f.b.end();
    }
    for (v, normal, land) in calls {
        let new = f.b.begin(false, false);
        let x = f.put(Op::Param, Ty::I64, 0, NONE, NONE, 0);
        f.set(x);
        let l = f.b.add_list(&[normal, 0]);
        f.put(Op::Jump, Ty::None, 0, NONE, NONE, l);
        f.b.end();
        let at = f.b.insts[v.0 as usize].c as usize + 1;
        f.b.lists[at + 3] = new;
        f.b.lists[at + 5] = lands[land as usize];
    }
    f.b
}

fn shuffled(b: &Body, r: &mut Rng) -> Body {
    let mut out = Body::default();
    opt::thread::layout_by(b, &mut out, &mut |to| (1..to.len()).rev().for_each(|k| to.swap(k, r.next(k + 1) as usize)));
    out
}

/// Runs seeds until one differs. Returns how many ran, and what was wrong.
fn compare(from: u64, count: u64) -> (u64, [u64; 3], Option<String>) {
    let mut o = opt::Opt::default();
    let (mut ran, mut kinds) = (0, [0u64; 3]);

    for s in from..from + count {
        let mut r = Rng(s * 0x9e37_79b9 + 3);
        let mut b = shuffled(&flow(&mut r), &mut r);
        verify_final(&b).unwrap_or_else(|e| panic!("the test's own seed {s}: {e}\n{}", write(&b)));
        let want: Vec<_> = (0..3).filter_map(|i| Some((i, observe(&b, s * 3 + i, 4000).ok()?))).collect();
        if want.is_empty() {
            continue;
        }
        if s % 2 == 0 {
            // Values already, in an order that no pass of ours would choose.
            o.slots.run(&mut b, &mut Body::default());
            b = shuffled(&b, &mut r);
        }
        let mut loops = opt::hoist::Loops::default();
        let back = (0..b.blocks.len()).any(|k| {
            let mut x = false;
            b.edges(&b.insts[b.blocks[k].end as usize - 1], |to, _, _, _| x |= to as usize <= k);
            x
        });
        kinds[if !back { 0 } else if loops.read(&b) { 1 } else { 2 }] += 1;
        let mut c = b.clone();
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            o.run(&mut c);
            opt::share::share(&mut c);
        }));
        if done.is_err() {
            return (ran, kinds, Some(format!("seed {s}: a panic\n{}", write(&b))));
        }
        if let Err(e) = verify_final(&c) {
            return (ran, kinds, Some(format!("seed {s}: {e}\n{}\n=====\n{}", write(&b), write(&c))));
        }
        for (i, want) in want {
            ran += 1;
            let have = observe(&c, s * 3 + i, 40_000);
            if have.as_ref() != Ok(&want) {
                return (ran, kinds, Some(format!("seed {s} input {i}: {want:?}\nnow {have:?}\n{}\n=====\n{}", write(&b), write(&c))));
            }
        }
    }
    (ran, kinds, None)
}

/// The planted mistakes are switched on for the whole process.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn random_flow_does_the_same() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let from = std::env::var("FROM").map_or(1, |v| v.parse().unwrap());
    let count = std::env::var("COUNT").map_or(60_000, |v| v.parse().unwrap());
    let all: Vec<_> = std::thread::scope(|t| (0..8).map(|k| t.spawn(move || compare(from + k * count, count))).collect::<Vec<_>>().into_iter().map(|h| h.join().unwrap()).collect());
    let (mut ran, mut kinds) = (0, [0; 3]);
    for (n, k, wrong) in all {
        if let Some(w) = wrong {
            panic!("{w}");
        }
        ran += n;
        (0..3).for_each(|x| kinds[x] += k[x]);
    }
    println!("{ran} runs; bodies without loops {}, with {}, with a loop that has two ways in {}", kinds[0], kinds[1], kinds[2]);
    assert!(kinds[1] > count && kinds[2] > count / 4);
}

#[cfg(feature = "plant")]
#[test]
fn planted_mistakes_are_found() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    std::panic::set_hook(Box::new(|_| {}));
    let mut missed = vec![];
    let only = std::env::var("PLANTED").ok().and_then(|v| v.parse().ok());
    for k in (1..=opt::tidy::PLANTS).chain([40]).filter(|&k| only.is_none_or(|o: u32| o == k)) {
        opt::tidy::PLANT.store(k, std::sync::atomic::Ordering::Relaxed);
        // Eight threads; the one that finds it first is not known, so the count is that of its own thread.
        let all: Vec<_> = std::thread::scope(|t| (0..8).map(|x| t.spawn(move || compare(1 + x * 100_000, 100_000))).collect::<Vec<_>>().into_iter().map(|h| h.join().unwrap()).collect());
        let hits = all.iter().filter(|x| x.2.is_some()).count();
        let (ran, _, wrong) = all.into_iter().filter(|x| x.2.is_some()).min_by_key(|x| x.0).unwrap_or_default();
        println!("mistake {k}: {}", wrong.as_ref().map_or("MISSED".into(), |w| format!("found by {hits} of 8, first after {ran} runs, {}", w.lines().next().unwrap().chars().take(60).collect::<String>())));
        if wrong.is_none() {
            missed.push(k);
        }
    }
    opt::tidy::PLANT.store(0, std::sync::atomic::Ordering::Relaxed);
    let _ = std::panic::take_hook();
    assert!(missed.is_empty(), "missed {missed:?}");
}
