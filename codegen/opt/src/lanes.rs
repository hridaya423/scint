//! Loops that do the same to one element after another do it to 16 bytes at a time, and to the rest one by one as before.
//!
//! Taken are innermost loops without a call whose blocks follow each other. Every way out but the counting ones must depend on
//! nothing that changes, so it is tried once before the loop. A length or pointer that is read again in each round is read once before it. If it would be taken, or memory that is written may overlap memory that
//! is read, the loop runs as it was; so a panic comes at the same element as before. Sums of floats are left alone, since their order counts.
//! The instructions are those of every x86-64 (SSE2).
//!
//! Sources: strip mining as in Allen and Kennedy, "Optimizing Compilers for Modern Architectures" (2001), section 5; the distance
//! test is the definition of an overlap written with one comparison; the instruction choice is from Intel's manual, volume 2.
use crate::hoist::Loops;
use crate::real::INSIDE;
use crate::tidy::{Out, known, low, plant};
use crate::touch::Touch;
use form::touch::Place;
use form::vector::number;
use form::*;

const NO: u32 = u32::MAX;
const NONE: Ref = Ref::NONE;
/// More comparisons of addresses before a loop are not worth it.
const CHECKS: usize = 8;
/// So many vectors at most for one value of a round.
const REGS: u32 = 8;

const fn log(bytes: u32) -> usize {
    bytes.trailing_zeros() as usize
}
pub(crate) const ADD: [u16; 4] = [number("paddb"), number("paddw"), number("paddd"), number("paddq")];
pub(crate) const SUB: [u16; 4] = [number("psubb"), number("psubw"), number("psubd"), number("psubq")];
const LOWS: [u16; 4] = [number("punpcklbw"), number("punpcklwd"), number("punpckldq"), number("punpcklqdq")];
const HIGHS: [u16; 4] = [number("punpckhbw"), number("punpckhwd"), number("punpckhdq"), number("punpckhqdq")];
const LEFT: [u16; 4] = [0, number("psllw"), number("pslld"), number("psllq")];
const RIGHT: [u16; 4] = [0, number("psrlw"), number("psrld"), number("psrlq")];
const RIGHT_SIGNED: [u16; 3] = [0, number("psraw"), number("psrad")];
const LEFT_BY: [u16; 4] = [0, number("psllw_v"), number("pslld_v"), number("psllq_v")];
const RIGHT_BY: [u16; 4] = [0, number("psrlw_v"), number("psrld_v"), number("psrlq_v")];
const RIGHT_SIGNED_BY: [u16; 3] = [0, number("psraw_v"), number("psrad_v")];
const PANDN: u16 = number("pandn");
const PSHUFD: u16 = number("pshufd");
const PMULUDQ: u16 = number("pmuludq");
const PMULLW: u16 = number("pmullw");
const PSADBW: u16 = number("psadbw");
const PACKUSWB: u16 = number("packuswb");
const PACKSSWB: u16 = number("packsswb");
const PACKSSDW: u16 = number("packssdw");
const SHUFPS: u16 = number("shufps");
const PMINUB: u16 = number("pminub");
const PMAXUB: u16 = number("pmaxub");
const PMINSW: u16 = number("pminsw");
const PMAXSW: u16 = number("pmaxsw");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    /// The same in every round; also everything from outside.
    Fixed,
    /// This much more in every round.
    Line(i64),
    /// A value of its own for each round.
    Lane,
    No,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Key {
    Splat(Ty, Ref),
    Bits(u64, u64),
    /// The low lane only: a distance of a shift.
    Low(Ref, Ty),
    /// An address in the first round.
    At(Ref),
}
/// The rounds go on while `x` in the round is related so to `y`.
#[derive(Clone, Copy, Debug)]
struct Count {
    x: Ref,
    by: i64,
    y: Ref,
    ty: Ty,
    cond: Cond,
}
#[derive(Clone, Copy, Debug)]
enum Guard {
    /// The value must be so.
    Is(Ref, bool),
    NotNull(Ref),
}
#[derive(Clone, Debug)]
struct Sum {
    param: u32,
    next: Ref,
    op: Op,
    ty: Ty,
    /// With whether it is subtracted.
    terms: Vec<(Ref, bool)>,
}
#[derive(Clone, Copy, Debug)]
struct Access {
    at: Ref,
    offset: i64,
    size: u32,
    writes: bool,
}
#[derive(Default, Debug)]
struct Plan {
    head: u32,
    path: Vec<u32>,
    params: Vec<Ref>,
    guards: Vec<Guard>,
    counts: Vec<Count>,
    sums: Vec<Sum>,
    /// Pairs that must be found apart at run time.
    apart: Vec<(Access, Access)>,
    /// What is read from one address in every round. Nothing that the loop writes may reach it.
    still: Vec<(Access, u32)>,
    /// Such a read, and an earlier one that gave the same.
    twice: Vec<(u32, u32)>,
    /// Writes that must be found apart from one of those at run time.
    clear: Vec<(Access, Access)>,
    /// Elements in one round of the new loop.
    lanes: u32,
    /// The way out, if the only counting test stands behind all memory: block and arguments. Then one more round is whole, and nothing is left
    /// for the old loop if the number fits.
    leave: Option<(u32, Vec<u32>)>,
    /// The block with that test.
    from: u32,
    /// What is read behind the loop without being an argument. The way out brings it as one, after its own.
    late: Vec<u32>,
}

impl Plan {
    /// The first read of the same.
    fn first(&self, r: Ref) -> Ref {
        self.twice.iter().find(|x| Ref::value(x.0) == r).map_or(r, |x| Ref::value(x.1))
    }
}
#[derive(Default)]
pub struct Lanes {
    loops: Loops,
    touch: Touch,
    step: Vec<Step>,
    need: Vec<bool>,
    uses: Vec<u32>,
    scratch: Body,
}

fn plain(i: &Inst) -> bool {
    i.aux & (Mem::ORDER | Mem::VOLATILE) == 0
}
fn opposite(c: Cond) -> Option<Cond> {
    use Cond::*;
    Some(match c { Eq => Ne, Ne => Eq, ULt => UGe, UGe => ULt, ULe => UGt, UGt => ULe, SLt => SGe, SGe => SLt, SLe => SGt, SGt => SLe, _ => return None })
}
fn mirror(c: Cond) -> Cond {
    use Cond::*;
    match c { ULt => UGt, UGt => ULt, ULe => UGe, UGe => ULe, SLt => SGt, SGt => SLt, SLe => SGe, SGe => SLe, c => c }
}
fn value(r: Ref) -> Option<usize> {
    if r.0 < 1 << 30 { Some(r.0 as usize) } else { None }
}
/// What all bytes of an address but a constant come from, and that constant.
pub(crate) fn split(b: &Body, mut r: Ref, mut c: i64) -> ((Ref, Ref, u16), i64) {
    let mut key = (NONE, 0);
    while let Some(v) = value(r) {
        let i = &b.insts[v];
        if i.op != Op::Offset {
            break;
        }
        match known(b, i.b) {
            Some(k) => c = c.wrapping_add((k << i.aux) as i64),
            None if key.0 == NONE => key = (i.b, i.aux),
            None => break,
        }
        c = c.wrapping_add(i.c as i32 as i64);
        r = i.a;
    }
    ((r, key.0, key.1), c)
}

impl Lanes {
    /// Returns how many loops were changed.
    pub fn run(&mut self, b: &mut Body, out: &mut Body, data: &crate::data::Data) -> usize {
        if !self.loops.read(b) {
            return 0;
        }
        // Checked sums that nobody asks for the answer are plain ones.
        for q in b.blocks.iter().zip(&self.loops.inner).filter(|x| *x.1 != NO).map(|x| x.0) {
            for v in q.start as usize..q.end as usize - 1 {
                let to = match b.insts[v].op { Op::AddO => Op::Add, Op::SubO => Op::Sub, Op::MulO => Op::Mul, _ => continue };
                if b.insts[v + 1].op != Op::Second || plant(88) {
                    (b.insts[v].op, b.insts[v].aux) = (to, 0);
                }
            }
        }
        // Loops with branches or roundings inside: tried on a copy without them. Those that gain nothing keep them. The order of the loops stays.
        let mut wish = self.branchy(b, data);
        for _ in 0..2 {
            if wish.is_empty() {
                break;
            }
            let mut c = b.clone();
            let flat: Vec<bool> = (0..b.blocks.len()).map(|k| wish.iter().any(|&w| self.loops.inner[k] == self.loops.heads[w])).collect();
            let loops = self.loops.heads.len();
            let rounds = |b: &Body| b.syms.iter().any(|&s| data.rounding(s).is_some());
            if rounds(&c) {
                crate::round::expand(&mut c, out, &flat, data);
            }
            crate::pick::flat(&mut c, out, flat);
            let made = self.all(&mut c, out, loops);
            if wish.iter().all(|w| made.contains(w)) {
                *b = c;
                return made.len();
            }
            wish.retain(|w| made.contains(w));
            self.loops.read(b);
        }
        self.all(b, out, self.loops.heads.len()).len()
    }

    /// Innermost loops with ways that part and meet again or with calls that round, and nothing else that would keep them from being taken.
    fn branchy(&self, b: &Body, data: &crate::data::Data) -> Vec<usize> {
        let mut blocks: Vec<Vec<u32>> = vec![vec![]; self.loops.heads.len()];
        for (k, &h) in self.loops.inner.iter().enumerate().filter(|x| *x.1 != NO) {
            blocks[self.loops.heads.partition_point(|&g| g < h)].push(k as u32);
        }
        let fine = |n: &usize| {
            let h = self.loops.heads[*n];
            let l = &blocks[*n];
            if l.len() > 32 || b.blocks[h as usize].cold != 0 || self.loops.heads.iter().any(|&g| self.loops.parent[g as usize] == h) {
                return false;
            }
            let mut memory = false;
            let mut parts = false;
            for &k in l {
                let q = &b.blocks[k as usize];
                for i in &b.insts[q.start as usize + q.params as usize..q.end as usize - 1] {
                    memory |= matches!(i.op, Op::Load | Op::Store);
                    if crate::round::way(b, i, data).is_some() {
                        parts = true;
                    } else if i.op.acts() && !matches!(i.op, Op::Store | Op::Watch) || i.op.typed() {
                        return false;
                    }
                }
                let end = &b.insts[q.end as usize - 1];
                if !matches!(end.op, Op::Jump | Op::Branch) {
                    return false;
                }
                let mut inside = 0;
                b.edges(end, |to, _, _, _| inside += (self.loops.inner[to as usize] == h) as u32);
                parts |= inside == 2;
            }
            memory && parts
        };
        (0..blocks.len()).filter(fine).collect()
    }

    /// The loops that were changed, by their place among all; `loops` is how many there have to be.
    fn all(&mut self, b: &mut Body, out: &mut Body, loops: usize) -> Vec<usize> {
        if !self.loops.read(b) || self.loops.heads.len() != loops {
            return vec![];
        }
        let mut plans: Vec<Plan> = vec![];
        let mut ready = false;
        for k in 0..self.loops.heads.len() {
            let h = self.loops.heads[k];
            if b.blocks[h as usize].cold != 0 || self.loops.heads.iter().any(|&g| self.loops.parent[g as usize] == h) {
                continue;
            }
            let Some(path) = self.path(b, h) else { continue };
            let all = || path.iter().flat_map(|&k| b.blocks[k as usize].start..b.blocks[k as usize].end);
            if !all().any(|v| matches!(b.insts[v as usize].op, Op::Load | Op::Store)) || all().any(|v| b.insts[v as usize].op.acts() && !matches!(b.insts[v as usize].op, Op::Param | Op::Store | Op::Watch | Op::Branch | Op::Jump)) {
                continue;
            }
            if !ready {
                b.count_uses(&mut self.uses);
                self.touch.read(b);
                self.step.clear();
                self.step.resize(b.insts.len(), Step::Fixed);
                self.need.clear();
                self.need.resize(b.insts.len(), false);
                ready = true;
            }
            if let Some(p) = self.plan(b, h, path) {
                plans.push(p);
            }
        }
        if plans.is_empty() {
            return vec![];
        }
        let made = self.write(b, out, &plans);
        if !made.is_empty() {
            std::mem::swap(b, out);
            crate::thread::settle(b, out, true);
        }
        made.into_iter().map(|h| self.loops.heads.iter().position(|&g| g == h).unwrap()).collect()
    }

    /// The blocks of a loop, if they follow each other.
    fn path(&self, b: &Body, h: u32) -> Option<Vec<u32>> {
        if b.blocks[h as usize].landing != 0 {
            return None;
        }
        let mut path = vec![h];
        loop {
            let at = *path.last().unwrap();
            let i = &b.insts[b.blocks[at as usize].end as usize - 1];
            if !matches!(i.op, Op::Jump | Op::Branch) {
                return None;
            }
            let mut inside = vec![];
            b.edges(i, |to, _, _, _| if self.loops.inner[to as usize] == h { inside.push(to) });
            let [to] = inside[..] else { return None };
            if to == h {
                break;
            }
            // Its only way in is this one, or the blocks would not follow each other.
            if to <= at || b.blocks[to as usize].params != 0 || path.len() > 16 {
                return None;
            }
            path.push(to);
        }
        (self.loops.inner.iter().filter(|&&k| k == h).count() == path.len()).then_some(path)
    }

    fn of(&self, r: Ref) -> Step {
        value(r).map_or(Step::Fixed, |v| self.step[v])
    }

    fn plan(&mut self, b: &Body, h: u32, path: Vec<u32>) -> Option<Plan> {
        let mut p = Plan { head: h, path, ..Plan::default() };
        let q = &b.blocks[h as usize];
        let latch = &b.insts[b.blocks[*p.path.last().unwrap() as usize].end as usize - 1];
        b.edges(latch, |to, args, _, _| if to == h { p.params = args.iter().map(|&a| Ref(a)).collect() });
        for k in &p.path {
            let q = &b.blocks[*k as usize];
            self.step[q.start as usize..q.end as usize].fill(Step::No);
        }
        for (k, &next) in p.params.clone().iter().enumerate() {
            let v = q.start + k as u32;
            let ty = b.insts[v as usize].ty;
            self.step[v as usize] = match advance(b, next, v) {
                Some(0) => Step::Fixed,
                Some(s) if ty.bytes() == 8 && ty != Ty::F64 => Step::Line(s),
                _ => {
                    p.sums.push(self.sum(b, v, next)?);
                    Step::No
                }
            };
        }
        let mut found: Vec<Access> = vec![];
        let mut width = 16;
        for n in 0..p.path.len() {
            let q = b.blocks[p.path[n] as usize];
            for v in q.start + q.params as u32..q.end - 1 {
                let i = &b.insts[v as usize];
                if i.op == Op::Watch {
                    continue;
                }
                if matches!(i.op, Op::Load | Op::Store) {
                    let size = i.ty.bytes();
                    // It happens in every round, and in front of the loop just as well: before a way out, and before a store that could
                    // change where it reads.
                    // Later only from where it was read before.
                    let again = |(a, w): &&(Access, u32)| a.size == size && b.insts[*w as usize].ty == i.ty && split(b, p.first(a.at), a.offset) == split(b, p.first(i.a), i.c as i32 as i64);
                    let old = p.still.iter().find(again).map(|x| x.1);
                    if i.op == Op::Load && plain(i) && size <= 8 && self.of(i.a) == Step::Fixed && (old.is_some() || n == 0 && !found.iter().any(|a| a.writes)) {
                        match old {
                            Some(w) => p.twice.push((v, w)),
                            None => p.still.push((Access { at: i.a, offset: i.c as i32 as i64, size, writes: false }, v)),
                        }
                        self.step[v as usize] = Step::Fixed;
                        continue;
                    }
                    if !plain(i) || size > 8 || self.of(i.a) != Step::Line(size as i64) {
                        return None;
                    }
                    let new = Access { at: i.a, offset: i.c as i32 as i64, size, writes: i.op == Op::Store };
                    width = width.min(size);
                    if !plant(90) {
                        p.leave = None;
                    }
                    found.push(new);
                    self.step[v as usize] = Step::Lane;
                    continue;
                }
                self.step[v as usize] = self.after(b, i, n == 0);
            }
            let end = &b.insts[q.end as usize - 1];
            if end.op == Op::Branch {
                let l = b.list(end.c);
                let inner = |to: u32| self.loops.inner[to as usize] == h;
                let stays = inner(l[0]);
                let before = p.counts.len();
                self.test(b, end.a, stays, h, &mut p)?;
                if p.counts.len() > before {
                    p.leave = None;
                    if before == 0 {
                        p.from = p.path[n];
                        b.edges(end, |to, args, _, _| {
                            if !inner(to) {
                                p.leave = Some((to, args.to_vec()));
                            }
                        });
                    }
                }
            }
        }
        if p.counts.is_empty() || found.is_empty() || !found.iter().any(|a| a.writes) && p.sums.is_empty() {
            return None;
        }
        p.lanes = 16 / width;
        self.memory(b, &found, &mut p)?;
        // What stays in the new loop, from the end.
        for &k in p.path.iter().rev() {
            let q = b.blocks[k as usize];
            for s in &p.sums {
                s.terms.iter().for_each(|t| if let Some(v) = value(t.0) { self.need[v] = true });
            }
            for v in (q.start + q.params as u32..q.end - 1).rev() {
                let i = &b.insts[v as usize];
                if i.op != Op::Store && !(self.need[v as usize] && self.step[v as usize] == Step::Lane) {
                    continue;
                }
                let [x, y, z] = i.op.operands();
                for r in [(x && !matches!(i.op, Op::Load | Op::Store), i.a), (y, i.b), (z, Ref(i.c))] {
                    if r.0 && let Some(w) = value(r.1) {
                        self.need[w] = true;
                    }
                }
            }
        }
        if let Some((to, mut args)) = p.leave.take()
            && let Some(late) = self.can_leave(b, &p, to, &args)
        {
            args.extend(&late);
            (p.leave, p.late) = (Some((to, args)), late);
        }
        Some(p)
    }

    /// What is read behind the loop and is no argument of the way out to `to`, if all of it and the arguments can be made.
    fn can_leave(&self, b: &Body, p: &Plan, to: u32, args: &[u32]) -> Option<Vec<u32>> {
        let within = |v: u32| p.path.iter().any(|&k| (b.blocks[k as usize].start..b.blocks[k as usize].end).contains(&v));
        let made = |a: u32| p.sums.iter().any(|s| s.next == Ref(a)) || matches!(self.of(Ref(a)), Step::Fixed | Step::Line(_));
        if !args.iter().all(|&a| made(a)) {
            return None;
        }
        let mut late: Vec<u32> = vec![];
        let mut see = |r: Ref| if let Some(w) = value(r) && within(w as u32) && !late.contains(&r.0) { late.push(r.0) };
        for (_, q) in b.blocks.iter().enumerate().filter(|(k, _)| !p.path.contains(&(*k as u32))) {
            for i in b.insts[q.start as usize..q.end as usize].iter().filter(|i| i.op != Op::Watch) {
                i.op.operands().iter().zip([i.a, i.b, Ref(i.c)]).filter(|x| *x.0).for_each(|x| see(x.1));
                if i.op.has_list() {
                    let l = b.list(i.c);
                    b.list_operands(i, |k| see(Ref(l[k])));
                }
            }
        }
        if late.is_empty() {
            return Some(late);
        }
        // Everything behind the loop comes through that block, and only from the end of the loop.
        let (mut ways, mut outs) = (0, 0);
        for (k, q) in b.blocks.iter().enumerate() {
            let own = p.path.contains(&(k as u32));
            b.edges(&b.insts[q.end as usize - 1], |t, _, _, _| {
                ways += (t == to) as u32;
                outs += (own && !p.path.contains(&t)) as u32;
            });
        }
        (ways == 1 && outs == 1 && b.blocks[to as usize].landing == 0 && late.len() <= 4 && late.iter().all(|&a| made(a))).then_some(late)
    }

    /// `v` in each round is the last one and some terms that nothing else knows of.
    fn sum(&self, b: &Body, v: u32, next: Ref) -> Option<Sum> {
        let ty = b.insts[v as usize].ty;
        if !ty.is_int() || self.uses[v as usize] != 1 {
            return None;
        }
        let q = b.blocks.iter().find(|q| (q.start..q.end).contains(&v))?;
        let kind = |op| if op == Op::Sub { Op::Add } else { op };
        let mut s = Sum { param: v, next, op: kind(b.insts[value(next)?].op), ty, terms: vec![] };
        let mut at = next;
        loop {
            let n = value(at)?;
            if n as u32 == v {
                break;
            }
            let i = &b.insts[n];
            if (n as u32) < q.start || kind(i.op) != s.op || !matches!(s.op, Op::Add | Op::And | Op::Or | Op::Xor) || at != next && self.uses[n] != 1 || i.ty != ty {
                return None;
            }
            // The way back to `v` is the operand that leads there.
            let left = leads(b, i.a, v, s.op, q.start, 32);
            if left == (i.op != Op::Sub && leads(b, i.b, v, s.op, q.start, 32)) {
                return None;
            }
            s.terms.push(if left { (i.b, i.op == Op::Sub) } else { (i.a, false) });
            at = if left { i.a } else { i.b };
        }
        (!s.terms.is_empty()).then_some(s)
    }

    fn after(&self, b: &Body, i: &Inst, sure: bool) -> Step {
        use Step::*;
        if i.op.acts() || i.op.typed() || i.op.has_second() || matches!(i.op, Op::Second | Op::Same) {
            return No;
        }
        let on = i.op.operands();
        let all = [(on[0], i.a), (on[1], i.b), (on[2], Ref(i.c))].map(|(on, r)| if on { self.of(r) } else { Fixed });
        if all.contains(&No) {
            return No;
        }
        let number = |r: Ref| known(b, r).map(|x| x as i64);
        if all == [Fixed; 3] {
            // It moves in front of the loop, where it might not have run.
            let early = match i.op {
                Op::UDiv | Op::SDiv | Op::URem | Op::SRem => false,
                Op::Shl | Op::LShr | Op::AShr => sure || known(b, i.b).is_some_and(|x| x < 8 * i.ty.bytes() as u64),
                Op::Clz | Op::Ctz => sure || i.aux == 0,
                _ => true,
            };
            return if early { Fixed } else { No };
        }
        let line = |s: Step| match s { Fixed => Some(0), Line(s) => Some(s), _ => None };
        if let (Some(x), Some(y), Some(_)) = (line(all[0]), line(all[1]), line(all[2])) {
            let s = match i.op {
                Op::Add if i.ty.bytes() == 8 => x.wrapping_add(y),
                Op::Sub if i.ty.bytes() == 8 => x.wrapping_sub(y),
                Op::Mul if i.ty.bytes() == 8 => match (number(i.a), number(i.b)) {
                    (_, Some(k)) => x.wrapping_mul(k),
                    (Some(k), _) => y.wrapping_mul(k),
                    _ => return No,
                },
                Op::Shl if i.ty.bytes() == 8 => match number(i.b) {
                    Some(k @ 0..64) => x << k,
                    _ => return No,
                },
                Op::Offset => x.wrapping_add(y << i.aux),
                Op::Bits if i.ty.bytes() == 8 && !i.ty.is_float() && !i.from().is_float() => x,
                _ => return No,
            };
            return if s == 0 { No } else { Line(s) };
        }
        if all.iter().any(|s| matches!(s, Line(_))) { No } else { Lane }
    }

    /// A way out of the loop: the condition must stay `stays`.
    fn test(&self, b: &Body, cond: Ref, stays: bool, h: u32, p: &mut Plan) -> Option<()> {
        if self.of(cond) == Step::Fixed {
            p.guards.push(Guard::Is(cond, stays));
            return Some(());
        }
        let i = &b.insts[value(cond)?];
        if i.op != Op::Cmp || i.ty.bytes() != 8 || i.ty.is_float() {
            return None;
        }
        let mut c = Cond::ALL[i.aux as usize];
        if !stays {
            c = opposite(c)?;
        }
        if c == Cond::Ne && known(b, i.b) == Some(0) && let Some(root) = self.inside(b, i.a, h, p) {
            p.guards.push(Guard::NotNull(root));
            return Some(());
        }
        let (mut x, mut y) = (i.a, i.b);
        if self.of(x) == Step::Fixed {
            (x, y, c) = (y, x, mirror(c));
        }
        let (Step::Line(by), Step::Fixed) = (self.of(x), self.of(y)) else { return None };
        let ok = by.unsigned_abs().is_power_of_two()
            && match c {
                Cond::Ne => true,
                Cond::ULt | Cond::ULe | Cond::SLt | Cond::SLe => by > 0,
                Cond::UGt | Cond::UGe | Cond::SGt | Cond::SGe => by < 0,
                _ => false,
            };
        if !ok {
            return None;
        }
        p.counts.push(Count { x, by, y, ty: i.ty, cond: c });
        Some(())
    }

    /// The pointer that does not change in the loop and from which only steps lead to `r` that stay inside its object. If it is not
    /// null, `r` never is.
    fn inside(&self, b: &Body, mut r: Ref, h: u32, p: &Plan) -> Option<Ref> {
        let first = b.blocks[h as usize].start;
        for _ in 0..8 {
            let v = value(r)?;
            let i = &b.insts[v];
            if self.step[v] == Step::Fixed {
                return Some(r);
            }
            if i.op == Op::Param {
                let mut at = *p.params.get((v as u32).checked_sub(first)? as usize)?;
                while at != r {
                    let i = &b.insts[value(at)?];
                    if i.op != Op::Offset || b.fact(at.0).flags & INSIDE == 0 {
                        return None;
                    }
                    at = i.a;
                }
                // The value of the first round stands for it.
                return Some(r);
            }
            if i.op != Op::Offset || b.fact(v as u32).flags & INSIDE == 0 {
                return None;
            }
            r = i.a;
        }
        None
    }

    /// In the new loop an access goes through `lanes` elements before the next access has its turn. That must not matter.
    fn memory(&self, b: &Body, found: &[Access], p: &mut Plan) -> Option<()> {
        for (k, x) in found.iter().enumerate() {
            for y in &found[k + 1..] {
                if !(x.writes || y.writes) {
                    continue;
                }
                let ((kx, cx), (ky, cy)) = (split(b, x.at, x.offset), split(b, y.at, y.offset));
                if kx == ky {
                    // `y` in one round is where `x` is so many bytes later.
                    let d = cy.wrapping_sub(cx);
                    let size = x.size as i64;
                    let far = d.unsigned_abs() >= p.lanes as u64 * x.size as u64;
                    // Reached by `x` later: `x` must still come after `y` there, and it no longer does.
                    let kept = x.size == y.size && d % size == 0 && (d == 0 || (d < 0) || plant(50));
                    if far || kept {
                        continue;
                    }
                    return None;
                }
                let place = |a: &Access| Place { at: a.at, offset: a.offset, size: a.size as u64 };
                let (w, r) = if x.writes { (x, y) } else { (y, x) };
                if !self.touch.may(place(w), place(r)) || plant(51) {
                    continue;
                }
                p.apart.push((*w, *r));
            }
        }
        // Several fields of one element ask the same.
        let mut seen: Vec<_> = vec![];
        let twice = std::mem::take(&mut p.twice);
        let same = |r: Ref| twice.iter().find(|x| Ref::value(x.0) == r).map_or(r, |x| Ref::value(x.1));
        p.apart.retain(|(x, y)| {
            let at = |a: &Access| { let ((r, by, k), c) = split(b, a.at, a.offset); ((same(r), by, k), c) };
            let new = (at(x), at(y), x.size, y.size);
            let fresh = !seen.contains(&new);
            seen.push(new);
            fresh
        });
        p.twice = twice;
        for w in found.iter().filter(|a| a.writes) {
            for (r, _) in &p.still {
                let place = |a: &Access| Place { at: a.at, offset: a.offset, size: a.size as u64 };
                if self.touch.may(place(w), place(r)) && !plant(147) {
                    p.clear.push((*w, *r));
                }
            }
        }
        (p.apart.len() + p.clear.len() <= CHECKS).then_some(())
    }

    fn write(&mut self, b: &Body, out: &mut Body, plans: &[Plan]) -> Vec<u32> {
        crate::pick::tables(b, out);
        let n = b.blocks.len();
        let mut map = vec![NONE; b.insts.len()];
        let (mut place, mut front) = (vec![NO; n], vec![NO; n]);
        // Positions of block numbers in lists that still are the old ones, with whether the edge enters a loop from outside.
        let mut fix: Vec<(usize, bool)> = vec![];
        let mut made = vec![];
        // Values that a way out brings as arguments, under their names in the loop; blocks of the loop may stand behind it.
        let mut inner: Vec<(u32, u32, Ref)> = vec![];
        for (k, q) in b.blocks.iter().enumerate() {
            if let Some(p) = plans.iter().find(|p| p.head == k as u32) {
                let at = (out.insts.len(), out.blocks.len(), fix.len());
                match self.build(b, out, p, &map, &mut fix) {
                    Some(f) => {
                        front[k] = f;
                        made.push(k as u32);
                    }
                    None => {
                        out.insts.truncate(at.0);
                        out.place.truncate(at.0);
                        out.blocks.truncate(at.1);
                        fix.truncate(at.2);
                    }
                }
            }
            place[k] = out.begin(q.cold != 0, false);
            out.blocks.last_mut().unwrap().landing = q.landing;
            let own = plans.iter().find(|p| p.path.contains(&(k as u32))).map(|p| p.head);
            let mut change = |map: &mut Vec<Ref>| inner.iter_mut().filter(|x| Some(x.0) == own && !plant(93)).for_each(|x| std::mem::swap(&mut map[x.1 as usize], &mut x.2));
            change(&mut map);
            let ended = plans.iter().find(|p| !p.late.is_empty() && p.from == k as u32 && front[p.head as usize] != NO);
            let mut late = vec![];
            let behind = plans.iter().find(|p| !p.late.is_empty() && p.leave.as_ref().is_some_and(|l| l.0 == k as u32) && front[p.head as usize] != NO);
            for v in q.start as usize..q.end as usize {
                if let Some(p) = behind && v == q.start as usize + q.params as usize {
                    for (n, &w) in p.late.iter().enumerate() {
                        late.push((p.head, w, map[w as usize]));
                        map[w as usize] = out.push(Inst { op: Op::Param, ty: b.insts[w as usize].ty, aux: 0, a: NONE, b: NONE, c: 0 }, b.place[v]);
                        if plant(89) && n > 0 { map.swap(w as usize, p.late[0] as usize) }
                    }
                }
                let mut i = b.insts[v];
                let get = |r: Ref| value(r).map_or(r, |v| map[v]);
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
                    let mut at = NO as usize;
                    if let Some(p) = ended && v + 1 == q.end as usize {
                        let m = 2 + l[1] as usize;
                        let n = if l[0] == p.leave.as_ref().unwrap().0 { 0 } else { m };
                        at = n + 2 + l[n + 1] as usize;
                        l[n + 1] += p.late.len() as u32;
                        l.splice(at..at, p.late.iter().map(|&w| get(Ref(w)).0));
                    }
                    i.c = out.add_list(&l);
                    let more = ended.map_or(0, |p| p.late.len());
                    b.list_blocks(&b.insts[v], |x| {
                        let x = if x >= at { x + more } else { x };
                        fix.push((i.c as usize + 1 + x, l[x] as usize > k))
                    });
                }
                map[v] = out.push(i, b.place[v]);
                if let Some(&f) = b.fact_of.get(v) && f != 0 {
                    out.fact_of.resize(map[v].0 as usize, 0);
                    out.fact_of.push(f);
                }
            }
            out.end();
            change(&mut map);
            inner.extend(late);
        }
        for (at, enters) in fix {
            let k = out.lists[at] as usize;
            out.lists[at] = if enters && front[k] != NO { front[k] } else { place[k] };
        }
        if !b.fact_of.is_empty() {
            out.fact_of.resize(out.insts.len(), 0);
        }
        made
    }

    /// Writes the new loop with what stands before and after it. The number of its first block.
    fn build(&mut self, b: &Body, out: &mut Body, p: &Plan, map: &[Ref], fix: &mut Vec<(usize, bool)>) -> Option<u32> {
        let head = b.blocks[p.head as usize];
        let place = b.place[head.start as usize];
        // Once for nothing: what it needs before the loop, and what it costs.
        self.scratch.clear();
        crate::pick::tables(b, &mut self.scratch);
        let mut keys = vec![];
        let mut g = Gen { b, step: &self.step, need: &self.need, out: Out { body: &mut self.scratch, place }, lanes: p.lanes, keys: &mut keys, ready: &[], dry: true, vals: vec![], ats: vec![], j: Ref::value(0) };
        let sums = g.round(p, &[])?;
        let cost = g.out.body.insts.len() as u32 + 3;
        let before: u32 = p.path.iter().map(|&k| b.blocks[k as usize]).flat_map(|q| q.start + q.params as u32..q.end).filter(|&v| b.insts[v as usize].op != Op::Watch).count() as u32;
        if cost * 4 > before * p.lanes * 3 {
            return None;
        }

        let first = out.begin(false, false);
        let mut f = Front { b, map, step: &self.step, now: vec![], p, args: vec![], sole: sole(b, p.head) };
        for v in head.start..head.start + head.params as u32 {
            f.args.push(out.push(Inst { op: Op::Param, ty: b.insts[v as usize].ty, aux: 0, a: NONE, b: NONE, c: b.insts[v as usize].c }, place));
        }
        let mut o = Out { body: out, place };
        let lanes = p.lanes as u64;
        let mut ifs: Vec<Ref> = vec![];
        for g in &p.guards {
            let c = match *g {
                Guard::Is(c, true) => f.first(&mut o, c),
                Guard::Is(c, false) => {
                    let c = f.first(&mut o, c);
                    test(&mut o, Cond::Eq, Ty::I8, c, int(0))
                }
                Guard::NotNull(r) => {
                    let r = f.first(&mut o, r);
                    test(&mut o, Cond::Ne, Ty::Ptr, r, int(0))
                }
            };
            if !plant(52) {
                ifs.push(c);
            }
        }
        // How often all tests in a row let the loop go on.
        let mut rounds: Option<Ref> = None;
        for c in &p.counts {
            let (x, y) = (f.first(&mut o, c.x), f.first(&mut o, c.y));
            let (x, y) = (number_of(&mut o, x, c.ty), number_of(&mut o, y, c.ty));
            let k = c.by.unsigned_abs().trailing_zeros();
            let far = if c.by > 0 { num(&mut o, Op::Sub, y, x) } else { num(&mut o, Op::Sub, x, y) };
            let n = match c.cond {
                Cond::Ne => {
                    if k > 0 {
                        let rest = num(&mut o, Op::And, far, int(c.by.unsigned_abs() as i64 - 1));
                        ifs.push(test(&mut o, Cond::Eq, Ty::I64, rest, int(0)));
                    }
                    num(&mut o, Op::LShr, far, int(k as i64))
                }
                cond => {
                    ifs.push(test(&mut o, cond, Ty::I64, x, y));
                    if matches!(cond, Cond::ULe | Cond::UGe | Cond::SLe | Cond::SGe) {
                        let n = num(&mut o, Op::LShr, far, int(k as i64));
                        num(&mut o, Op::Add, n, int(1))
                    } else if k == 0 {
                        far
                    } else {
                        let less = num(&mut o, Op::Sub, far, int(1));
                        let n = num(&mut o, Op::LShr, less, int(k as i64));
                        num(&mut o, Op::Add, n, int(1))
                    }
                }
            };
            rounds = Some(match rounds {
                None => n,
                Some(m) => {
                    let c = test(&mut o, Cond::ULt, Ty::I64, m, n);
                    match known(o.body, c) {
                        Some(1) => m,
                        Some(_) => n,
                        None => o.push(Op::Select, Ty::I64, 0, c, m, n.0),
                    }
                }
            });
        }
        let mut rounds = rounds?;
        if p.leave.is_some() {
            rounds = num(&mut o, Op::Add, rounds, int(1));
        }
        ifs.push(test(&mut o, Cond::UGe, Ty::I64, rounds, int(lanes as i64)));
        for (w, r) in &p.apart {
            let mut at = |a: &Access| {
                let x = f.first(&mut o, a.at);
                let x = number_of(&mut o, x, Ty::Ptr);
                num(&mut o, Op::Add, x, int(a.offset))
            };
            let (x, y) = (at(w), at(r));
            if w.size == r.size {
                let span = lanes as i64 * w.size as i64;
                let d = num(&mut o, Op::Sub, y, x);
                let d = num(&mut o, Op::Add, d, int(span - 1));
                ifs.push(test(&mut o, Cond::UGt, Ty::I64, d, int(if plant(53) { span } else { 2 * span - 2 })));
            } else {
                let mut end = |x, size: u32| {
                    let n = num(&mut o, Op::Shl, rounds, int(log(size) as i64));
                    num(&mut o, Op::Add, x, n)
                };
                let (xe, ye) = (end(x, w.size), end(y, r.size));
                let (c, d) = (test(&mut o, Cond::UGe, Ty::I64, y, xe), test(&mut o, Cond::UGe, Ty::I64, x, ye));
                ifs.push(num_of(&mut o, Op::Or, Ty::I8, c, d));
            }
        }
        for (w, r) in &p.clear {
            let mut at = |a: &Access| {
                let x = f.first(&mut o, a.at);
                let x = number_of(&mut o, x, Ty::Ptr);
                num(&mut o, Op::Add, x, int(a.offset))
            };
            let (x, y) = (at(w), at(r));
            let n = num(&mut o, Op::Shl, rounds, int(log(w.size) as i64));
            let (xe, ye) = (num(&mut o, Op::Add, x, n), num(&mut o, Op::Add, y, int(r.size as i64)));
            let (c, d) = (test(&mut o, Cond::UGe, Ty::I64, y, xe), test(&mut o, Cond::UGe, Ty::I64, x, ye));
            if !plant(146) {
                ifs.push(num_of(&mut o, Op::Or, Ty::I8, c, d));
            }
        }
        let mut all: Option<Ref> = None;
        for c in ifs {
            match known(o.body, c) {
                Some(0) => return None,
                Some(_) => {}
                None => all = Some(all.map_or(c, |a| o.push(Op::And, Ty::I8, 0, a, c, 0))),
            }
        }
        let args: Vec<u32> = f.args.iter().map(|r| r.0).collect();
        // The old loop, for what the new one cannot do.
        let old = |args: &[u32], l: &mut Vec<u32>, holes: &mut Vec<usize>, to: u32| {
            holes.push(l.len());
            l.extend([to, args.len() as u32]);
            l.extend(args);
        };
        if let Some(c) = all {
            let next = o.body.blocks.len() as u32;
            let (mut l, mut holes) = (vec![next, 0], vec![]);
            old(&args, &mut l, &mut holes, p.head);
            let at = o.body.add_list(&l);
            fix.extend(holes.iter().map(|h| (at as usize + 1 + h, false)));
            o.push(Op::Branch, Ty::None, 0, c, NONE, at);
            o.body.end();
            o.body.begin(false, false);
        }
        // What the rounds share.
        let whole = num(&mut o, Op::And, rounds, int(-(lanes as i64)));
        let ready: Vec<Ref> = keys.iter().map(|&k| f.key(&mut o, k)).collect();
        let starts: Vec<Ref> = sums.iter().map(|a| int(if p.sums[a.sum].op == Op::And { -1 } else { 0 })).map(|x| o.push(Op::Join, Ty::V128, 0, x, x, 0)).collect();
        let once = known(o.body, whole) == Some(lanes);
        let (mut j, mut accs) = (int(0), starts.clone());
        let new = o.body.blocks.len() as u32;
        if !once {
            let mut l = vec![new, 1 + starts.len() as u32, int(0).0];
            l.extend(starts.iter().map(|r| r.0));
            let at = o.body.add_list(&l);
            o.push(Op::Jump, Ty::None, 0, NONE, NONE, at);
            o.body.end();
            o.body.begin(false, false);
            j = o.push(Op::Param, Ty::I64, 0, NONE, NONE, 0);
            accs = starts.iter().map(|_| o.push(Op::Param, Ty::V128, 0, NONE, NONE, 0)).collect();
        }
        let mut g = Gen { b, step: &self.step, need: &self.need, out: Out { body: o.body, place }, lanes: p.lanes, keys: &mut keys, ready: &ready, dry: false, vals: vec![], ats: vec![], j };
        let sums = g.round(p, &accs)?;
        let mut o = Out { body: g.out.body, place };
        if !once {
            let more = o.push(Op::Add, Ty::I64, 0, j, int(lanes as i64), 0);
            let c = o.push(Op::Cmp, Ty::I64, Cond::ULt as u16, more, whole, 0);
            let mut l = vec![new, 1 + sums.len() as u32, more.0];
            l.extend(sums.iter().map(|s| s.acc.0));
            l.extend([new + 1, 0]);
            let at = o.body.add_list(&l);
            o.push(Op::Branch, Ty::None, 0, c, NONE, at);
            o.body.end();
            o.body.begin(false, false);
        }
        // The sums as single numbers.
        let mut totals = vec![];
        for (k, s) in p.sums.iter().enumerate() {
            let mut total = f.args[(s.param - head.start) as usize];
            for wide in [false, true] {
                let accs: Vec<Ref> = sums.iter().filter(|a| a.sum == k && a.wide == wide).map(|a| a.acc).collect();
                if !accs.is_empty() {
                    let v = across(&mut o, s.op, if wide { Ty::I64 } else { s.ty }, &accs, s.ty);
                    total = num_of(&mut o, s.op, s.ty, total, v);
                }
            }
            totals.push(total);
        }
        let mut late: Vec<u32> = vec![];
        for (k, &a) in f.args.clone().iter().enumerate() {
            let v = head.start + k as u32;
            late.push(match (self.step[v as usize], p.sums.iter().position(|s| s.param == v)) {
                (_, Some(s)) => totals[s].0,
                (Step::Line(by), _) => later(&mut o, a, b.insts[v as usize].ty, whole, by, 0).0,
                _ => a.0,
            });
        }
        let end = |o: &mut Out| {
            let (to, args) = p.leave.as_ref().unwrap();
            let args: Vec<u32> = args.iter().map(|&a| {
                let a = Ref(a);
                match (self.of(a), p.sums.iter().position(|s| s.next == a)) {
                    (_, Some(s)) => totals[s].0,
                    (Step::Line(by), _) => {
                        let x = f.clone().first(o, a);
                        later(o, x, b.insts[a.0 as usize].ty, whole, by, by.wrapping_neg()).0
                    }
                    _ => f.clone().first(o, a).0,
                }
            }).collect();
            (*to, args)
        };
        let (mut l, mut holes) = (vec![], vec![]);
        let rest = if p.leave.is_some() { test(&mut o, Cond::Eq, Ty::I64, whole, rounds) } else { int(0) };
        let done = known(o.body, rest);
        if done != Some(0) {
            let (to, args) = end(&mut o);
            old(&args, &mut l, &mut holes, to);
        }
        if done.is_none() || done == Some(0) {
            old(&late, &mut l, &mut holes, p.head);
        }
        let at = o.body.add_list(&l);
        fix.extend(holes.iter().map(|h| (at as usize + 1 + h, false)));
        o.push(if done.is_none() { Op::Branch } else { Op::Jump }, Ty::None, 0, if done.is_none() { rest } else { NONE }, NONE, at);
        o.body.end();
        Some(first)
    }
}

/// Whether adding constants leads from `v` to `r`, and how much they are together.
fn advance(b: &Body, r: Ref, v: u32) -> Option<i64> {
    let mut at = r;
    let mut sum = 0i64;
    for _ in 0..16 {
        let n = value(at)?;
        if n as u32 == v {
            return Some(sum);
        }
        let i = &b.insts[n];
        let k = |r| known(b, r).map(|x| x as i64);
        sum = sum.wrapping_add(match i.op {
            Op::Add => k(i.b)?,
            Op::Sub => k(i.b)?.wrapping_neg(),
            Op::Offset => (k(i.b)? << i.aux).wrapping_add(i.c as i32 as i64),
            _ => return None,
        });
        at = i.a;
    }
    None
}
/// Whether `v` is reached from `r` through operands of `op`.
fn leads(b: &Body, r: Ref, v: u32, op: Op, start: u32, depth: u32) -> bool {
    let Some(n) = value(r) else { return false };
    if n as u32 == v {
        return true;
    }
    if (n as u32) < start || depth == 0 {
        return false;
    }
    let i = &b.insts[n];
    match i.op {
        Op::Sub if op == Op::Add => leads(b, i.a, v, op, start, depth - 1),
        o if o == op => leads(b, i.a, v, op, start, depth - 1) || leads(b, i.b, v, op, start, depth - 1),
        _ => false,
    }
}
/// The arguments that the only way into block `h` from outside brings.
fn sole(b: &Body, h: u32) -> Option<Vec<Ref>> {
    let mut found = vec![];
    for q in &b.blocks[..h as usize] {
        b.edges(&b.insts[q.end as usize - 1], |to, args, before, _| if to == h { found.push((before, args.iter().map(|&a| Ref(a)).collect::<Vec<_>>())) });
    }
    match found.pop() {
        Some((0, args)) if found.is_empty() => Some(args),
        _ => None,
    }
}

const fn int(v: i64) -> Ref {
    match Ref::int(v) { Some(r) => r, None => panic!() }
}
/// An integer operation of 64 bits that is done at once if both sides are known.
fn num(o: &mut Out, op: Op, a: Ref, b: Ref) -> Ref {
    num_of(o, op, Ty::I64, a, b)
}
fn num_of(o: &mut Out, op: Op, ty: Ty, a: Ref, b: Ref) -> Ref {
    let (x, y) = (known(o.body, a), known(o.body, b));
    if y == Some(0) && matches!(op, Op::Add | Op::Sub | Op::Shl | Op::LShr | Op::Or | Op::Xor) {
        return a;
    }
    if let (Op::Add, Ty::I64, Some(y), Some(v)) = (op, ty, y, value(a)) {
        let i = o.body.insts[v];
        if let (Op::Add, Some(x)) = (i.op, known(o.body, i.b)) {
            let sum = o.int(x.wrapping_add(y), 8);
            return num(o, op, i.a, sum);
        }
    }
    let m = low(ty.bytes());
    if let (Some(x), Some(y)) = (x, y) {
        let (x, y) = (x & m, y & m);
        let v = match op {
            Op::Add => x.wrapping_add(y),
            Op::Sub => x.wrapping_sub(y),
            Op::Shl => x << y,
            Op::LShr => x >> y,
            Op::And => x & y,
            Op::Or => x | y,
            Op::Xor => x ^ y,
            Op::Mul => x.wrapping_mul(y),
            _ => return o.push(op, ty, 0, a, b, 0),
        };
        return o.int(v, ty.bytes());
    }
    if x.is_some() && matches!(op, Op::Add | Op::And | Op::Or | Op::Xor | Op::Mul) { o.push(op, ty, 0, b, a, 0) } else { o.push(op, ty, 0, a, b, 0) }
}
fn number_of(o: &mut Out, r: Ref, ty: Ty) -> Ref {
    if ty == Ty::Ptr && known(o.body, r).is_none() { o.push(Op::Bits, Ty::I64, 0, r, NONE, Ty::Ptr as u32) } else { r }
}
fn test(o: &mut Out, c: Cond, ty: Ty, a: Ref, b: Ref) -> Ref {
    use Cond::*;
    let m = low(ty.bytes());
    if let (Some(x), Some(y)) = (known(o.body, a), known(o.body, b)) {
        let s = 64 - 8 * ty.bytes();
        let (x, y, p, q) = (x & m, y & m, (x << s) as i64, (y << s) as i64);
        let v = match c { Eq => x == y, Ne => x != y, ULt => x < y, ULe => x <= y, UGt => x > y, UGe => x >= y, SLt => p < q, SLe => p <= q, SGt => p > q, SGe => p >= q, _ => unreachable!() };
        return int(v as i64);
    }
    if known(o.body, a).is_some() { o.push(Op::Cmp, ty, mirror(c) as u16, b, a, 0) } else { o.push(Op::Cmp, ty, c as u16, a, b, 0) }
}
/// `x` after `rounds` rounds of `by` each, and `more`.
fn later(o: &mut Out, x: Ref, ty: Ty, rounds: Ref, by: i64, more: i64) -> Ref {
    let by = o.int(by as u64, 8);
    let n = match known(o.body, by).unwrap() {
        k if k.is_power_of_two() => num(o, Op::Shl, rounds, int(k.trailing_zeros() as i64)),
        _ => num(o, Op::Mul, rounds, by),
    };
    let more = o.int(more as u64, 8);
    let n = num(o, Op::Add, n, more);
    match ty {
        Ty::Ptr => {
            let x = o.address(x);
            o.push(Op::Offset, Ty::Ptr, 0, x, n, 0)
        }
        _ => num(o, Op::Add, x, n),
    }
}
/// All lanes of `ty` in all of `v` as one number of the type `to`.
fn across(o: &mut Out, op: Op, ty: Ty, v: &[Ref], to: Ty) -> Ref {
    let w = log(ty.bytes());
    let two = |o: &mut Out, a: Ref, b: Ref| if op == Op::Add { o.push(Op::Vec, Ty::V128, ADD[w], a, b, 0) } else { o.push(op, Ty::V128, 0, a, b, 0) };
    let mut all = v[0];
    for &x in &v[1..] {
        all = two(o, all, x);
    }
    let mut n = if op == Op::Add && w == 0 {
        // The sum of the bytes in each half.
        let zero = o.push(Op::Join, Ty::V128, 0, int(0), int(0), 0);
        let s = o.push(Op::Vec, Ty::V128, PSADBW, all, zero, 0);
        let (x, y) = (o.push(Op::Half, Ty::I64, 0, s, NONE, 0), o.push(Op::Half, Ty::I64, 1, s, NONE, 0));
        o.push(Op::Add, Ty::I64, 0, x, y, 0)
    } else if op == Op::Add {
        // The upper half of what is left on the lower.
        for (name, by) in [(PSHUFD, 0x4e), (RIGHT[3], 32), (RIGHT[2], 16)].into_iter().take(if w == 3 { 0 } else { 4 - w }) {
            let up = o.push(Op::Vec, Ty::V128, name, all, all, by);
            all = two(o, all, up);
        }
        if w == 3 {
            let (x, y) = (o.push(Op::Half, Ty::I64, 0, all, NONE, 0), o.push(Op::Half, Ty::I64, 1, all, NONE, 0));
            o.push(Op::Add, Ty::I64, 0, x, y, 0)
        } else {
            o.push(Op::Half, Ty::I64, 0, all, NONE, 0)
        }
    } else {
        let (x, y) = (o.push(Op::Half, Ty::I64, 0, all, NONE, 0), o.push(Op::Half, Ty::I64, 1, all, NONE, 0));
        let mut n = o.push(op, Ty::I64, 0, x, y, 0);
        for k in (w..3).rev() {
            let up = o.push(Op::LShr, Ty::I64, 0, n, int(8 << k), 0);
            n = o.push(op, Ty::I64, 0, n, up, 0);
        }
        n
    };
    if to != Ty::I64 {
        n = o.push(Op::Trunc, to, 0, n, NONE, Ty::I64 as u32);
    }
    n
}

/// Values as they are in the first round, made in front of the loop when they are asked for.
#[derive(Clone)]
struct Front<'a> {
    b: &'a Body,
    map: &'a [Ref],
    step: &'a [Step],
    now: Vec<(u32, Ref)>,
    p: &'a Plan,
    args: Vec<Ref>,
    sole: Option<Vec<Ref>>,
}
impl Front<'_> {
    fn first(&mut self, o: &mut Out, r: Ref) -> Ref {
        let r = self.p.first(r);
        let Some(v) = value(r) else { return r };
        let q = self.b.blocks[self.p.head as usize];
        if !self.p.path.iter().any(|&k| (self.b.blocks[k as usize].start..self.b.blocks[k as usize].end).contains(&(v as u32))) {
            return self.map[v];
        }
        if v as u32 - q.start < q.params as u32 {
            let k = v - q.start as usize;
            return match &self.sole {
                Some(a) => value(a[k]).map_or(a[k], |v| self.map[v]),
                None => self.args[k],
            };
        }
        if let Some(x) = self.now.iter().find(|x| x.0 == v as u32) {
            return x.1;
        }
        debug_assert!(matches!(self.step[v], Step::Fixed | Step::Line(_)));
        let mut i = self.b.insts[v];
        let [x, y, z] = i.op.operands();
        if x {
            i.a = self.first(o, i.a);
        }
        if y {
            i.b = self.first(o, i.b);
        }
        if z {
            i.c = self.first(o, Ref(i.c)).0;
        }
        let new = match i.op {
            Op::Add | Op::Sub | Op::Mul if i.ty == Ty::I64 => num(o, i.op, i.a, i.b),
            Op::Offset => {
                i.a = o.address(i.a);
                o.body.push(i, o.place)
            }
            _ => o.body.push(i, o.place),
        };
        self.now.push((v as u32, new));
        new
    }
    fn key(&mut self, o: &mut Out, k: Key) -> Ref {
        match k {
            Key::At(r) => {
                let x = self.first(o, r);
                o.address(x)
            }
            Key::Bits(x, y) => {
                let (x, y) = (o.int(x, 8), o.int(y, 8));
                o.push(Op::Join, Ty::V128, 0, x, y, 0)
            }
            Key::Low(r, ty) => {
                let x = self.first(o, r);
                let x = o.widen(x, ty);
                o.push(Op::Join, Ty::V128, 0, x, int(0), 0)
            }
            Key::Splat(ty, r) => {
                let x = self.first(o, r);
                match ty.bytes() {
                    8 => {
                        let x = o.view(x, ty, Ty::I64);
                        o.push(Op::Join, Ty::V128, 0, x, x, 0)
                    }
                    4 => {
                        let x = o.view(x, ty, Ty::I32);
                        o.push(Op::Splat, Ty::V128, 0, x, NONE, Ty::I32 as u32)
                    }
                    _ => o.push(Op::Splat, Ty::V128, 0, x, NONE, ty as u32),
                }
            }
        }
    }
}
/// A value of `lanes` elements.
#[derive(Clone, Debug)]
enum Val {
    Data(Vec<Ref>),
    /// Each lane of so many bytes is all ones or 0; `true`: turned round.
    Mask(Vec<Ref>, u32, bool),
}
struct Acc {
    sum: usize,
    /// Halves of 8 bytes that take the sums of bytes.
    wide: bool,
    acc: Ref,
}
struct Gen<'a> {
    b: &'a Body,
    step: &'a [Step],
    need: &'a [bool],
    out: Out<'a>,
    lanes: u32,
    keys: &'a mut Vec<Key>,
    /// Their values, made before the loop.
    ready: &'a [Ref],
    /// Nothing is there yet: only collects `keys` and counts.
    dry: bool,
    vals: Vec<(u32, Val)>,
    ats: Vec<(Ref, Ref)>,
    j: Ref,
}

impl Gen<'_> {
    fn key(&mut self, k: Key) -> Option<Ref> {
        let n = match self.keys.iter().position(|x| *x == k) {
            Some(n) => n,
            None if self.dry => {
                self.keys.push(k);
                self.keys.len() - 1
            }
            None => return None,
        };
        if self.dry {
            return Some(Ref::value(0));
        }
        self.ready.get(n).copied()
    }
    fn vec(&mut self, name: u16, a: Ref, b: Ref, c: u32) -> Ref {
        self.out.push(Op::Vec, Ty::V128, name, a, b, c)
    }
    fn op(&mut self, op: Op, a: Ref, b: Ref) -> Ref {
        self.out.push(op, Ty::V128, 0, a, b, 0)
    }
    fn zero(&mut self) -> Option<Ref> {
        self.key(Key::Bits(0, 0))
    }
    /// The same number in every lane.
    fn all(&mut self, v: u64, bytes: u32) -> Option<Ref> {
        let mut v = v & low(bytes);
        for k in log(bytes)..3 {
            v |= v << (8 << k);
        }
        self.key(Key::Bits(v, v))
    }
    fn regs(&self, bytes: u32) -> Option<usize> {
        let n = self.lanes * bytes / 16;
        (1..=REGS).contains(&n).then_some(n as usize)
    }

    /// One round for all lanes; the new accumulators. Without `accs` they are made up.
    fn round(&mut self, p: &Plan, accs: &[Ref]) -> Option<Vec<Acc>> {
        for &k in &p.path {
            let q = self.b.blocks[k as usize];
            for v in q.start + q.params as u32..q.end - 1 {
                let i = self.b.insts[v as usize];
                self.out.place = self.b.place[v as usize];
                match i.op {
                    Op::Store => {
                        let r = self.data(i.b, i.ty)?;
                        for (k, x) in r.into_iter().enumerate() {
                            let at = self.at(&i)?;
                            self.out.push(Op::Store, Ty::V128, i.aux, at, x, i.c.wrapping_add(16 * k as u32));
                        }
                    }
                    _ if !self.need[v as usize] || self.step[v as usize] != Step::Lane => {}
                    Op::Load => {
                        let at = self.at(&i)?;
                        let r = (0..self.regs(i.ty.bytes())?).map(|k| self.out.push(Op::Load, Ty::V128, i.aux, at, NONE, i.c.wrapping_add(16 * k as u32))).collect();
                        self.vals.push((v, Val::Data(r)));
                    }
                    _ => {
                        let r = self.make(&i)?;
                        self.vals.push((v, r));
                    }
                }
            }
        }
        let mut made = vec![];
        for (sum, s) in p.sums.iter().enumerate() {
            let mut terms = s.terms.clone();
            for wide in [true, false] {
                let bytes = |t: Ref| value(t).map(|v| &self.b.insts[v]).filter(|i| i.op == Op::ZExt && i.from() == Ty::I8 && self.step[value(t).unwrap()] == Step::Lane).map(|i| i.a);
                let mine: Vec<(Ref, bool)> = if wide { terms.extract_if(.., |t| s.op == Op::Add && bytes(t.0).is_some()).collect() } else { std::mem::take(&mut terms) };
                if mine.is_empty() {
                    continue;
                }
                let n = if wide { self.regs(1)? } else { self.regs(s.ty.bytes())? };
                let from = made.len();
                for k in 0..n {
                    let acc = if accs.is_empty() { Ref::value(0) } else { *accs.get(from + k)? };
                    made.push(Acc { sum, wide, acc });
                }
                for (t, minus) in mine {
                    let mut r = if wide { let i = self.b.insts[value(t)?]; self.data(i.a, Ty::I8)? } else { self.data(t, s.ty)? };
                    if wide {
                        let zero = self.zero()?;
                        r = r.into_iter().map(|x| self.vec(PSADBW, x, zero, 0)).collect();
                    }
                    let w = if wide { 3 } else { log(s.ty.bytes()) };
                    for (k, x) in r.into_iter().enumerate() {
                        let a = made[from + k].acc;
                        made[from + k].acc = match s.op {
                            Op::Add if minus && !plant(54) => self.vec(SUB[w], a, x, 0),
                            Op::Add => self.vec(ADD[w], a, x, 0),
                            op => self.op(op, a, x),
                        };
                    }
                }
            }
        }
        Some(made)
    }

    fn at(&mut self, i: &Inst) -> Option<Ref> {
        let x = self.key(Key::At(i.a))?;
        if known(self.out.body, self.j) == Some(0) {
            return Some(x);
        }
        if let Some(a) = self.ats.iter().find(|a| a.0 == i.a) {
            return Some(a.1);
        }
        let new = self.out.push(Op::Offset, Ty::Ptr, log(i.ty.bytes()) as u16, x, self.j, 0);
        self.ats.push((i.a, new));
        Some(new)
    }

    fn val(&mut self, r: Ref, ty: Ty) -> Option<Val> {
        if let Some(v) = value(r)
            && self.step[v] != Step::Fixed
        {
            return self.vals.iter().find(|x| x.0 == v as u32).map(|x| x.1.clone());
        }
        let n = self.regs(ty.bytes())?;
        let x = match known(self.b, r) {
            Some(x) => self.all(x, ty.bytes())?,
            None if value(r).is_none() => return None,
            None => self.key(Key::Splat(ty, r))?,
        };
        Some(Val::Data(vec![x; n]))
    }
    /// The lanes as `ty`; a condition as 0 or 1.
    fn data(&mut self, r: Ref, ty: Ty) -> Option<Vec<Ref>> {
        match self.val(r, ty)? {
            Val::Data(r) => Some(r),
            m => {
                let (r, turned) = self.mask(m, ty.bytes())?;
                let one = self.all(1, ty.bytes())?;
                Some(r.into_iter().map(|x| if turned { self.vec(PANDN, x, one, 0) } else { self.op(Op::And, x, one) }).collect())
            }
        }
    }
    /// A condition with lanes of `to` bytes.
    fn mask(&mut self, m: Val, to: u32) -> Option<(Vec<Ref>, bool)> {
        let (mut r, mut w, turned) = match m {
            Val::Mask(r, w, t) => (r, w, t),
            Val::Data(r) => {
                let zero = self.zero()?;
                (r.into_iter().map(|x| self.out.push(Op::LaneCmp, Ty::V128, Cond::Eq as u16, x, zero, Ty::I8 as u32)).collect(), 1, true)
            }
        };
        self.regs(to)?;
        while w < to {
            r = r.into_iter().flat_map(|x| [self.vec(LOWS[log(w)], x, x, 0), self.vec(HIGHS[log(w)], x, x, 0)]).collect();
            w *= 2;
        }
        while w > to {
            let name = match w { 2 => PACKSSWB, 4 => PACKSSDW, _ => SHUFPS };
            r = r.chunks(2).map(|x| self.vec(name, x[0], x[1], if w == 8 { 0x88 } else { 0 })).collect();
            w /= 2;
        }
        Some((r, turned))
    }
    /// Each lane from `m` as twice as many bytes.
    fn widen(&mut self, r: Vec<Ref>, bytes: u32, sign: bool) -> Option<Vec<Ref>> {
        self.regs(2 * bytes)?;
        let (lo, hi) = (LOWS[log(bytes)], HIGHS[log(bytes)]);
        let mut to = vec![];
        for x in r {
            if !sign {
                let zero = self.zero()?;
                to.extend([self.vec(lo, x, zero, 0), self.vec(hi, x, zero, 0)]);
            } else if bytes == 4 {
                let s = self.vec(RIGHT_SIGNED[2], x, x, 31);
                to.extend([self.vec(lo, x, s, 0), self.vec(hi, x, s, 0)]);
            } else {
                for name in [lo, hi] {
                    let y = self.vec(name, x, x, 0);
                    to.push(self.vec(RIGHT_SIGNED[log(2 * bytes)], y, y, 8 * bytes));
                }
            }
        }
        Some(to)
    }
    /// The low half of each lane of `bytes` bytes.
    fn narrow(&mut self, r: Vec<Ref>, bytes: u32) -> Option<Vec<Ref>> {
        if r.len() % 2 != 0 {
            return None;
        }
        let mut to = vec![];
        for x in r.chunks(2) {
            to.push(match bytes {
                8 => self.vec(SHUFPS, x[0], x[1], 0x88),
                4 => {
                    // The packing keeps what fits with its sign.
                    let s = [x[0], x[1]].map(|x| {
                        let y = self.vec(LEFT[2], x, x, 16);
                        self.vec(RIGHT_SIGNED[2], y, y, 16)
                    });
                    self.vec(PACKSSDW, s[0], s[1], 0)
                }
                _ => {
                    let m = self.all(0xff, 2)?;
                    let s = [self.op(Op::And, x[0], m), self.op(Op::And, x[1], m)];
                    self.vec(PACKUSWB, s[0], s[1], 0)
                }
            });
        }
        Some(to)
    }
    fn each(&mut self, a: Vec<Ref>, b: Vec<Ref>, f: impl Fn(&mut Self, Ref, Ref) -> Ref) -> Option<Vec<Ref>> {
        (a.len() == b.len()).then(|| a.into_iter().zip(b).map(|(x, y)| f(self, x, y)).collect())
    }
    /// A product `x * (2^up + 2^down)`, or with minus.
    fn powers(&self, i: &Inst) -> Option<(Ref, u32, u32, bool)> {
        let bits = 8 * i.ty.bytes();
        let (x, k) = known(self.b, i.b).map(|k| (i.a, k)).or_else(|| Some((i.b, known(self.b, i.a)?)))?;
        let k = k & (u64::MAX >> (64 - bits));
        let down = k.checked_ilog2().map(|_| k.trailing_zeros())?;
        let one = 1u64 << down;
        if (k ^ one).is_power_of_two() {
            return Some((x, (k ^ one).trailing_zeros(), down, plant(63)));
        }
        let up = k.wrapping_add(one);
        (up.is_power_of_two() && up.trailing_zeros() < bits).then(|| (x, up.trailing_zeros(), down, true))
    }
    fn choose(&mut self, m: Ref, yes: Ref, no: Ref) -> Ref {
        let (x, y) = (self.op(Op::And, yes, m), self.vec(PANDN, m, no, 0));
        self.op(Op::Or, x, y)
    }

    /// A selection that is the smaller, the larger or the absolute value of integers.
    fn extreme(&mut self, i: &Inst, yes: &[Ref], no: &[Ref]) -> Option<Vec<Ref>> {
        use Cond::*;
        let (ty, size) = (i.ty, i.ty.bytes());
        let c = &self.b.insts[value(i.a)?];
        if c.op != Op::Cmp || !ty.is_int() || c.ty != ty {
            return None;
        }
        let cond = Cond::ALL[c.aux as usize];
        let (x, y, no_ref) = (c.a, c.b, Ref(i.c));
        let (less, signed) = match cond { ULt | ULe => (true, false), UGt | UGe => (false, false), SLt | SLe => (true, true), SGt | SGe => (false, true), _ => return None };
        let minus = |a: Ref, of: Ref| value(a).is_some_and(|v| { let n = &self.b.insts[v]; n.op == Op::Sub && known(self.b, n.a) == Some(0) && n.b == of });
        if signed && known(self.b, y) == Some(0) && (less && no_ref == x && minus(i.b, x) || !less && i.b == x && minus(no_ref, x)) {
            let (n, m) = if less { (yes, no) } else { (no, yes) };
            let zero = if size == 4 { self.zero()? } else { NONE };
            return Some((0..m.len()).map(|k| match size {
                1 => Some(self.vec(if plant(91) { PMAXUB } else { PMINUB }, m[k], n[k], 0)),
                2 => Some(self.vec(PMAXSW, m[k], n[k], 0)),
                4 => {
                    let s = self.out.push(Op::LaneCmp, Ty::V128, SGt as u16, zero, m[k], Ty::I32 as u32);
                    let r = self.op(Op::Xor, m[k], s);
                    Some(self.vec(SUB[2], r, s, 0))
                }
                _ => None,
            }).collect::<Option<Vec<Ref>>>()?);
        }
        let small = match (i.b == x && no_ref == y, i.b == y && no_ref == x) { (true, _) => less, (_, true) => !less, _ => return None };
        let name = match (size, signed, small) { (1, false, true) => PMINUB, (1, false, false) => PMAXUB, (2, true, true) => PMINSW, (2, true, false) => PMAXSW, _ => return None };
        let name = if plant(92) && name == PMAXSW { PMINSW } else { name };
        Some(yes.iter().zip(no).map(|(&a, &b)| self.vec(name, a, b, 0)).collect())
    }

    fn make(&mut self, i: &Inst) -> Option<Val> {
        let ty = i.ty;
        let (size, w) = (ty.bytes(), log(ty.bytes().max(1)));
        Some(Val::Data(match i.op {
            // Conditions that are combined stay conditions.
            Op::And | Op::Or | Op::Xor if ty == Ty::I8 && self.is_mask(i.a) && self.is_mask(i.b) => {
                let (a, b) = (self.val(i.a, ty)?, self.val(i.b, ty)?);
                let (Val::Mask(_, wa, _), Val::Mask(_, wb, _)) = (&a, &b) else { return None };
                let to = (*wa).min(*wb);
                let ((a, ta), (b, tb)) = (self.mask(a, to)?, self.mask(b, to)?);
                let (r, turned) = match (i.op, ta, tb) {
                    (Op::Xor, _, _) => (self.each(a, b, |g, x, y| g.op(Op::Xor, x, y))?, ta != tb),
                    (op, false, false) => (self.each(a, b, |g, x, y| g.op(op, x, y))?, false),
                    // De Morgan.
                    (op, true, true) => (self.each(a, b, |g, x, y| g.op(if op == Op::And { Op::Or } else { Op::And }, x, y))?, true),
                    (op, ta, _) => {
                        let (t, f) = if ta { (a, b) } else { (b, a) };
                        match op {
                            Op::And => (self.each(t, f, |g, t, f| g.vec(PANDN, t, f, 0))?, false),
                            // !t | f = !(t & !f)
                            _ => (self.each(f, t, |g, f, t| g.vec(PANDN, f, t, 0))?, true),
                        }
                    }
                };
                return Some(Val::Mask(r, to, turned));
            }
            Op::And | Op::Or | Op::Xor => {
                let (a, b) = (self.data(i.a, ty)?, self.data(i.b, ty)?);
                self.each(a, b, |g, x, y| g.op(i.op, x, y))?
            }
            Op::Add | Op::Sub => {
                let (a, b) = (self.data(i.a, ty)?, self.data(i.b, ty)?);
                self.each(a, b, |g, x, y| g.vec(if i.op == Op::Add { ADD[w] } else { SUB[w] }, x, y, 0))?
            }
            // By a sum or difference of two powers of two: there is no instruction for 64 bits, and two for 32.
            Op::Mul if w >= 2 && let Some((x, up, down, less)) = self.powers(i) => {
                let x = self.data(x, ty)?;
                x.into_iter()
                    .map(|x| {
                        let [p, q] = [up, down].map(|n| if n == 0 { x } else { self.vec(LEFT[w], x, x, n) });
                        self.vec(if less { SUB[w] } else { ADD[w] }, p, q, 0)
                    })
                    .collect()
            }
            Op::Mul => {
                let (a, b) = (self.data(i.a, ty)?, self.data(i.b, ty)?);
                let even = self.all(0xff, 2)?;
                self.each(a, b, |g, x, y| match w {
                    0 => {
                        let [l, h] = [LOWS[0], HIGHS[0]].map(|n| {
                            let (x, y) = (g.vec(n, x, x, 0), g.vec(n, y, y, 0));
                            let m = g.vec(PMULLW, x, y, 0);
                            g.op(Op::And, m, even)
                        });
                        g.vec(PACKUSWB, l, h, 0)
                    }
                    1 => g.vec(PMULLW, x, y, 0),
                    2 => {
                        let e = g.vec(PMULUDQ, x, y, 0);
                        let (x, y) = (g.vec(RIGHT[3], x, x, 32), g.vec(RIGHT[3], y, y, 32));
                        let o = g.vec(PMULUDQ, x, y, 0);
                        let (e, o) = (g.vec(PSHUFD, e, e, 8), g.vec(PSHUFD, o, o, 8));
                        g.vec(LOWS[2], e, o, 0)
                    }
                    _ => {
                        let l = g.vec(PMULUDQ, x, y, 0);
                        let (hx, hy) = (g.vec(RIGHT[3], x, x, 32), g.vec(RIGHT[3], y, y, 32));
                        let (p, q) = (g.vec(PMULUDQ, hx, y, 0), g.vec(PMULUDQ, x, hy, 0));
                        let s = g.vec(ADD[3], p, q, 0);
                        let s = g.vec(LEFT[3], s, s, 32);
                        g.vec(ADD[3], l, s, 0)
                    }
                })?
            }
            Op::Shl | Op::LShr | Op::AShr | Op::RotL | Op::RotR => self.shift(i)?,
            // Towards zero: what is below it gets the divisor less one first.
            Op::SDiv => {
                let by = known(self.b, i.b)? & low(size);
                let k = by.trailing_zeros();
                if !by.is_power_of_two() || k == 0 || k + 1 >= 8 * size || size == 8 {
                    return None;
                }
                let mut r = self.data(i.a, ty)?;
                for x in &mut r {
                    let sign = self.right_signed(*x, size, 8 * size - 1)?;
                    let more = if plant(148) { sign } else { self.right(sign, size, 8 * size - k)? };
                    let y = self.vec(ADD[w], *x, more, 0);
                    *x = self.right_signed(y, size, k)?;
                }
                r
            }
            Op::FAdd | Op::FSub | Op::FMul | Op::FDiv => {
                let (a, b) = (self.data(i.a, ty)?, self.data(i.b, ty)?);
                let name = FLOATS[(i.op as usize - Op::FAdd as usize) * 2 + (ty == Ty::F64) as usize];
                self.each(a, b, |g, x, y| g.vec(name, x, y, 0))?
            }
            Op::Sqrt => {
                let a = self.data(i.a, ty)?;
                let name = if ty == Ty::F32 { number("sqrtps") } else { number("sqrtpd") };
                a.into_iter().map(|x| self.vec(name, x, x, 0)).collect()
            }
            Op::FNeg => {
                let (a, s) = (self.data(i.a, ty)?, self.all(1 << (8 * size - 1), size)?);
                a.into_iter().map(|x| self.op(Op::Xor, x, s)).collect()
            }
            Op::Cmp => return self.compare(i),
            Op::Select => {
                let (yes, no) = (self.data(i.b, ty)?, self.data(Ref(i.c), ty)?);
                if let Some(r) = self.extreme(i, &yes, &no) {
                    r
                } else if value(i.a).is_some_and(|v| self.step[v] == Step::Fixed) {
                    // One answer for all.
                    let m = self.key(Key::Splat(Ty::I8, i.a))?;
                    let zero = self.zero()?;
                    let m = self.out.push(Op::LaneCmp, Ty::V128, Cond::Eq as u16, m, zero, Ty::I8 as u32);
                    self.each(yes, no, |g, y, n| g.choose(m, n, y))?
                } else {
                    let m = self.val(i.a, Ty::I8)?;
                    let (m, turned) = self.mask(m, size)?;
                    let (yes, no) = if turned && !plant(55) { (no, yes) } else { (yes, no) };
                    let nothing = known(self.b, if turned { i.b } else { Ref(i.c) }) == Some(0);
                    (0..m.len()).map(|k| if nothing { self.op(Op::And, yes[k], m[k]) } else { self.choose(m[k], yes[k], no[k]) }).collect()
                }
            }
            Op::ZExt | Op::SExt => {
                let from = i.from();
                if i.op == Op::ZExt && self.is_mask(i.a) {
                    return Some(Val::Data(self.data(i.a, ty)?));
                }
                let mut r = self.data(i.a, from)?;
                let mut k = from.bytes();
                while k < size {
                    r = self.widen(r, k, i.op == Op::SExt)?;
                    k *= 2;
                }
                r
            }
            Op::Trunc => {
                let mut r = self.data(i.a, i.from())?;
                let mut k = i.from().bytes();
                while k > size {
                    r = self.narrow(r, k)?;
                    k /= 2;
                }
                r
            }
            Op::Bits => self.data(i.a, i.from())?,
            Op::FExt => {
                self.regs(8)?;
                let r = self.data(i.a, Ty::F32)?;
                r.into_iter().flat_map(|x| self.halves(x, number("cvtps2pd"))).collect()
            }
            Op::FTrunc => {
                let r = self.data(i.a, Ty::F64)?;
                self.pairs(r, number("cvtpd2ps"))?
            }
            Op::IToF => {
                let from = i.from();
                if from.bytes() == 8 || from.bytes() == 4 && i.aux == 0 {
                    return None;
                }
                let mut r = self.data(i.a, from)?;
                let mut k = from.bytes();
                while k < 4 {
                    r = self.widen(r, k, i.aux == 1)?;
                    k *= 2;
                }
                if ty == Ty::F32 {
                    r.into_iter().map(|x| self.vec(number("cvtdq2ps"), x, x, 0)).collect()
                } else {
                    self.regs(8)?;
                    r.into_iter().flat_map(|x| self.halves(x, number("cvtdq2pd"))).collect()
                }
            }
            Op::FToI => self.to_int(i)?,
            _ => return None,
        }))
    }
    fn halves(&mut self, x: Ref, name: u16) -> [Ref; 2] {
        let up = self.vec(PSHUFD, x, x, 0xee);
        [self.vec(name, x, x, 0), self.vec(name, up, up, 0)]
    }
    fn pairs(&mut self, r: Vec<Ref>, name: u16) -> Option<Vec<Ref>> {
        (r.len() % 2 == 0).then(|| {
            r.chunks(2)
                .map(|x| {
                    let (l, h) = (self.vec(name, x[0], x[0], 0), self.vec(name, x[1], x[1], 0));
                    self.vec(LOWS[3], l, h, 0)
                })
                .collect()
        })
    }
    fn is_mask(&self, r: Ref) -> bool {
        value(r).is_some_and(|v| self.step[v] != Step::Fixed && self.vals.iter().any(|x| x.0 == v as u32 && matches!(x.1, Val::Mask(..))))
    }

    fn shift(&mut self, i: &Inst) -> Option<Vec<Ref>> {
        let (ty, size) = (i.ty, i.ty.bytes());
        let (w, bits) = (log(size), 8 * size);
        let r = self.data(i.a, ty)?;
        let Some(k) = known(self.b, i.b) else {
            // The same distance for all lanes.
            let v = value(i.b)?;
            if self.step[v] != Step::Fixed || size == 1 {
                return None;
            }
            let from = self.b.insts[v].result();
            let name = match i.op { Op::Shl => LEFT_BY[w], Op::LShr => RIGHT_BY[w], Op::AShr => *RIGHT_SIGNED_BY.get(w)?, _ => return None };
            let by = self.key(Key::Low(i.b, from))?;
            return Some(r.into_iter().map(|x| self.vec(name, x, by, 0)).collect());
        };
        let turn = matches!(i.op, Op::RotL | Op::RotR);
        let k = if turn { k as u32 % bits } else { u32::try_from(k).ok().filter(|k| *k < bits)? };
        if k == 0 {
            return Some(r);
        }
        let mut to = vec![];
        for x in r {
            to.push(match i.op {
                Op::Shl => self.left(x, size, k)?,
                Op::LShr => self.right(x, size, k)?,
                Op::AShr => self.right_signed(x, size, k)?,
                _ => {
                    let l = if i.op == Op::RotL { k } else { bits - k };
                    let (x, y) = (self.left(x, size, l)?, self.right(x, size, bits - l)?);
                    self.op(Op::Or, x, y)
                }
            });
        }
        Some(to)
    }
    fn left(&mut self, x: Ref, size: u32, k: u32) -> Option<Ref> {
        if size > 1 {
            return Some(self.vec(LEFT[log(size)], x, x, k));
        }
        let (y, m) = (self.vec(LEFT[1], x, x, k), self.all(0xff << k, 1)?);
        Some(self.op(Op::And, y, m))
    }
    fn right(&mut self, x: Ref, size: u32, k: u32) -> Option<Ref> {
        if size > 1 {
            return Some(self.vec(RIGHT[log(size)], x, x, k));
        }
        let (y, m) = (self.vec(RIGHT[1], x, x, k), self.all(0xff >> k, 1)?);
        Some(self.op(Op::And, y, m))
    }
    fn right_signed(&mut self, x: Ref, size: u32, k: u32) -> Option<Ref> {
        Some(match size {
            1 if k == 7 => {
                let zero = self.zero()?;
                self.out.push(Op::LaneCmp, Ty::V128, Cond::SGt as u16, zero, x, Ty::I8 as u32)
            }
            1 => {
                // The sign is moved down and spread by taking it off again.
                let (y, s) = (self.right(x, 1, k)?, self.all(0x80 >> k, 1)?);
                let y = self.op(Op::Xor, y, s);
                self.vec(SUB[0], y, s, 0)
            }
            8 => return None,
            _ => self.vec(RIGHT_SIGNED[log(size)], x, x, k),
        })
    }

    fn compare(&mut self, i: &Inst) -> Option<Val> {
        use Cond::*;
        let (ty, size) = (i.ty, i.ty.bytes());
        let c = Cond::ALL[i.aux as usize];
        let (a, b) = (self.data(i.a, ty)?, self.data(i.b, ty)?);
        if ty.is_float() {
            let (n, turn) = match c {
                OEq => (0, false), OLt => (1, false), OLe => (2, false), Uno => (3, false), UNe => (4, false), Ord => (7, false),
                OGt => (1, true), OGe => (2, true),
                // Not the opposite with the sides changed.
                FUGe => (5, false), FUGt => (6, false), FULe => (5, true), FULt => (6, true),
                _ => return None,
            };
            let name = if ty == Ty::F32 { number("cmpps") } else { number("cmppd") };
            let r = self.each(a, b, |g, x, y| if turn { g.vec(name, y, x, n) } else { g.vec(name, x, y, n) })?;
            return Some(Val::Mask(r, size, false));
        }
        let lane = |g: &mut Self, c: Cond, x, y| g.out.push(Op::LaneCmp, Ty::V128, c as u16, x, y, ty as u32);
        if matches!(c, Eq | Ne) {
            let r = self.each(a, b, |g, x, y| {
                if size < 8 {
                    return lane(g, Eq, x, y);
                }
                // Both halves must be equal.
                let e = g.out.push(Op::LaneCmp, Ty::V128, Eq as u16, x, y, Ty::I32 as u32);
                let o = g.vec(PSHUFD, e, e, 0xb1);
                g.op(Op::And, e, o)
            })?;
            return Some(Val::Mask(r, size, c == Ne));
        }
        if size == 8 {
            return None;
        }
        let bias = match c {
            ULt | ULe | UGt | UGe if !plant(56) => Some(self.all(1 << (8 * size - 1), size)?),
            _ => None,
        };
        let (more, turned) = match c {
            UGt | SGt => (true, false),
            ULt | SLt => (false, false),
            ULe | SLe => (true, true),
            _ => (false, true),
        };
        let r = self.each(a, b, |g, x, y| {
            let (x, y) = bias.map_or((x, y), |s| (g.op(Op::Xor, x, s), g.op(Op::Xor, y, s)));
            if more { lane(g, SGt, x, y) } else { lane(g, SGt, y, x) }
        })?;
        Some(Val::Mask(r, size, turned))
    }

    /// As `as` does: what is too large becomes the largest, no number becomes 0.
    fn to_int(&mut self, i: &Inst) -> Option<Vec<Ref>> {
        let (from, to, signed) = (i.from(), i.ty, i.aux == 1);
        if from != Ty::F32 || to.bytes() == 8 || to.bytes() == 4 && !signed {
            return None;
        }
        let r = self.data(i.a, Ty::F32)?;
        let mut whole = vec![];
        if to == Ty::I32 {
            let top = self.all(0x4f00_0000, 4)?;
            for x in r {
                // Out of range gives only the sign bit, which is right below.
                let n = self.vec(number("cvttps2dq"), x, x, 0);
                let above = self.vec(number("cmpps"), top, x, 2);
                let n = self.op(Op::Xor, n, above);
                let real = self.vec(number("cmpps"), x, x, 7);
                whole.push(self.op(Op::And, n, real));
            }
            return Some(whole);
        }
        let bits = 8 * to.bytes();
        let (lo, hi) = if signed { (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1) } else { (0, (1 << bits) - 1) };
        let (lo, hi) = (self.all((lo as f32).to_bits() as u64, 4)?, self.all((hi as f32).to_bits() as u64, 4)?);
        for x in r {
            // `maxps` gives its second operand if the first is no number.
            let y = self.vec(number("maxps"), x, lo, 0);
            let y = self.vec(number("minps"), y, hi, 0);
            let n = self.vec(number("cvttps2dq"), y, y, 0);
            whole.push(if signed {
                let real = self.vec(number("cmpps"), x, x, 7);
                self.op(Op::And, n, real)
            } else {
                n
            });
        }
        let mut k = 4;
        while k > to.bytes() {
            whole = self.narrow(whole, k)?;
            k /= 2;
        }
        Some(whole)
    }
}
pub(crate) const FLOATS: [u16; 8] = [number("addps"), number("addpd"), number("subps"), number("subpd"), number("mulps"), number("mulpd"), number("divps"), number("divpd")];
