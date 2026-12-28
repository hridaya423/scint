//! A block that asks what its way in already knows is walked past: `next()` builds an `Option`, and the loop takes it apart again.
//! Such a way gets its own copy of the block and goes straight on. Values of the block that are used further down go through a slot,
//! which `slots` turns into parameters where they are needed. Source: our own.
use crate::fold::compare;
use crate::pick::{know, put};
use crate::tidy::{Out, known, low, plant};
use form::*;

const NO: u32 = u32::MAX;
const NONE: Ref = Ref::NONE;
/// Instructions of a block that is copied, and blocks on one way.
const SMALL: usize = 12;
const LONG: usize = 6;
const GONE: u32 = 1 << 31;

struct Way {
    from: u32,
    /// Which edge of the block's end.
    edge: usize,
    /// The blocks passed, each with the edge that it leaves by.
    path: Vec<Pass>,
    /// The last one keeps its question: the test of a loop is copied to the way in, so that the loop itself begins behind it.
    asks: bool,
}
/// A block, the edge that it leaves by, and whether its question stays, as the other edge leaves the loop.
type Pass = (u32, usize, bool);

/// A number, or a fixed distance from a value that stands above the way.
type Val = (Ref, u64);

#[derive(Default)]
pub struct Thread {
    ok: Vec<bool>,
    slot: Vec<u32>,
    map: Vec<Ref>,
    copy: Vec<Ref>,
    to: Vec<u32>,
    last: Vec<u32>,
    into: Into,
    /// By block: the loop that it was last seen in.
    inside: Vec<u32>,
    /// By block: the way that last passed it.
    on: Vec<u64>,
    stamp: u64,
    pub ways: u64,
    /// The last run of `loops` wrote out all rounds of a loop.
    pub wrote: bool,
}

/// Target, case (NONE for the default and for all but a switch) and arguments of each edge. Not for `Invoke`.
fn edges_of<'a>(b: &'a Body, i: &Inst) -> impl Iterator<Item = (u32, Ref, &'a [u32])> + use<'a> {
    let l = b.list(i.c);
    let (switch, mut k) = (i.op == Op::Switch, 0);
    std::iter::from_fn(move || {
        let mut case = NONE;
        if switch && k > 0 {
            case = Ref(*l.get(k)?);
            k += 1;
        }
        let to = *l.get(k)?;
        let args = &l[k + 2..][..l[k + 1] as usize];
        k += 2 + args.len();
        Some((to, case, args))
    })
}

/// The ways in of every block, one list behind the other.
#[derive(Default)]
pub struct Into {
    at: Vec<u32>,
    from: Vec<u32>,
}
impl Into {
    pub fn read(&mut self, b: &Body) {
        let n = b.blocks.len();
        self.at.clear();
        self.at.resize(n + 2, 0);
        let each = |f: &mut dyn FnMut(usize, u32)| b.blocks.iter().enumerate().for_each(|(k, q)| b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| f(to as usize, k as u32)));
        each(&mut |to, _| self.at[to + 2] += 1);
        for k in 2..n + 2 {
            self.at[k] += self.at[k - 1];
        }
        self.from.clear();
        self.from.resize(self.at[n + 1] as usize, 0);
        each(&mut |to, k| {
            let at = &mut self.at[to + 1];
            self.from[*at as usize] = k;
            *at += 1;
        });
    }
    pub fn of(&self, k: u32) -> &[u32] {
        &self.from[self.at[k as usize] as usize..self.at[k as usize + 1] as usize]
    }
}

fn number(x: Option<Val>) -> Option<u64> {
    x.filter(|x| x.0 == NONE).map(|x| x.1)
}

/// What `r` is if the parameters on the way have the values in `env`.
fn eval(b: &Body, r: Ref, env: &[(u32, Option<Val>)], above: &dyn Fn(u32) -> bool, deep: u32) -> Option<Val> {
    if let Some(v) = known(b, r) {
        return Some((NONE, v));
    }
    let Kind::Value(v) = r.kind() else { return None };
    if let Some(e) = env.iter().rev().find(|e| e.0 == v) {
        return e.1;
    }
    if above(v) {
        // The end of an array is a step from its start, and that is where a loop over it begins.
        let (mut r, mut far) = (r, 0u64);
        while let Kind::Value(v) = r.kind()
            && let Inst { op: Op::Offset, a, b: by, aux, c, .. } = b.insts[v as usize]
            && matches!(a.kind(), Kind::Value(_))
            && let Some(by) = known(b, by)
        {
            (r, far) = (a, far.wrapping_add(by << aux).wrapping_add(c as i32 as i64 as u64).wrapping_add(8 * plant(169) as u64));
        }
        return Some((r, far));
    }
    if deep == 0 {
        return None;
    }
    let i = &b.insts[v as usize];
    let any = |r: Ref| eval(b, r, env, above, deep - 1);
    let get = |r: Ref| number(any(r));
    let n = i.ty.bytes();
    let x = match i.op {
        Op::Cmp if !i.ty.is_float() && n <= 8 => {
            let c = Cond::ALL[i.aux as usize];
            let (x, y) = (any(i.a)?, any(i.b)?);
            if x.0 != y.0 && !plant(10) || x.0 != NONE && (n != 8 || !matches!(c, Cond::Eq | Cond::Ne)) {
                return None;
            }
            compare(c, x.1, y.1, n) as u64
        }
        Op::Xor => get(i.a)? ^ get(i.b)?,
        Op::And => match (get(i.a), get(i.b)) {
            (Some(x), Some(y)) => x & y,
            (Some(x), None) | (None, Some(x)) if x & low(n) == 0 => 0,
            _ => return None,
        },
        Op::Or => get(i.a)? | get(i.b)?,
        Op::Add if n == 8 => {
            let (x, y) = (any(i.a)?, get(i.b)?);
            return Some((x.0, x.1.wrapping_add(y)));
        }
        Op::Add => get(i.a)?.wrapping_add(get(i.b)?) & low(n),
        Op::Sub if n == 8 => {
            let (x, y) = (any(i.a)?, any(i.b)?);
            return if x.0 == y.0 || plant(9) { Some((NONE, x.1.wrapping_sub(y.1))) } else { (y.0 == NONE).then(|| (x.0, x.1.wrapping_sub(y.1))) };
        }
        Op::Sub => get(i.a)?.wrapping_sub(get(i.b)?) & low(n),
        Op::Offset => {
            let (x, y) = (any(i.a)?, get(i.b)?);
            return Some((x.0, x.1.wrapping_add(y << i.aux).wrapping_add(i.c as i32 as i64 as u64)));
        }
        Op::ZExt | Op::Trunc | Op::Bits if i.from().bytes() <= 8 => get(i.a)? & low(i.from().bytes()) & low(n),
        // A shift by the width or more has no value here.
        Op::Shl if i.ty.is_int() && n <= 8 => get(i.a)? << get(i.b).filter(|&k| k & 0xff < 8 * n as u64)? as u8 & low(n),
        Op::LShr if i.ty.is_int() && n <= 8 => (get(i.a)? & low(n)) >> (get(i.b).filter(|&k| k & 0xff < 8 * n as u64)? as u8 + plant(137) as u8),
        Op::Mul if i.ty.is_int() && n <= 8 => get(i.a)?.wrapping_mul(get(i.b)?.wrapping_add(plant(139) as u64)) & low(n),
        Op::SExt if n <= 8 => {
            let gone = 64 - 8 * i.from().bytes();
            (((get(i.a)? << gone) as i64 >> gone) as u64 | plant(138) as u64) & low(n)
        }
        Op::Select => return if get(i.a)? & 0xff != 0 { any(i.b) } else { any(Ref(i.c)) },
        _ => return None,
    };
    Some((NONE, x))
}

fn copies(i: &Inst) -> bool {
    !matches!(i.op, Op::Call | Op::Rmw | Op::CmpXchg | Op::Fence | Op::Copy | Op::Set | Op::Watch | Op::Pause | Op::Live | Op::Dead) && !i.op.typed()
}

fn whole(bytes: u64) -> Option<Ty> {
    Some(match bytes { 1 => Ty::I8, 2 => Ty::I16, 4 => Ty::I32, 8 => Ty::I64, _ => return None })
}
/// What a way may not repeat but all rounds of a loop may: each copy stands for one that would have run.
fn short(b: &Body, i: &Inst) -> bool {
    const LONGEST: u64 = 64;
    match i.op {
        Op::Copy | Op::Set => i.aux & Mem::VOLATILE == 0 && known(b, Ref(i.c)).is_some_and(|n| n <= LONGEST),
        Op::Live | Op::Dead => true,
        _ => false,
    }
}

fn end_of(b: &Body, k: u32) -> usize {
    b.blocks[k as usize].end as usize - 1
}

/// A parameter that only gets pointers turned into numbers, and is turned back: it carries the pointers. The same the other way round.
/// Rust's enums hold their contents that way. Source: LLVM's documented `foldIntegerTypedPHI`.
fn pointers(b: &mut Body, out: &mut Body) -> bool {
    let turns = |i: &Inst| i.op == Op::Bits && matches!((i.ty, i.from()), (Ty::I64, Ty::Ptr) | (Ty::Ptr, Ty::I64));
    // By parameter: 1 it is turned back, 2 it gets something that was turned, 4 it gets something else.
    let mut how = vec![0u8; b.insts.len()];
    let mut any = false;
    for i in &b.insts {
        if turns(i) && let Kind::Value(v) = i.a.kind() && b.insts[v as usize].op == Op::Param {
            how[v as usize] |= 1;
            any = true;
        }
    }
    if !any {
        return false;
    }
    let source = |b: &Body, a: u32, ty: Ty| match Ref(a).kind() {
        Kind::Value(v) if turns(&b.insts[v as usize]) && b.insts[v as usize].ty == ty => Some(b.insts[v as usize].a.0),
        _ => None,
    };
    for (k, q) in b.blocks.iter().enumerate() {
        if k == 0 || q.landing != 0 {
            how[q.start as usize..q.start as usize + q.params as usize].fill(4);
        }
        b.edges(&b.insts[q.end as usize - 1], |to, args, before, _| {
            let first = b.blocks[to as usize].start;
            how[first as usize..(first + before) as usize].fill(4);
            for (p, &a) in (first + before..).zip(args) {
                how[p as usize] |= match source(b, a, b.insts[p as usize].ty) {
                    Some(_) => 2,
                    // A number is the same in both.
                    None if known(b, Ref(a)) == Some(0) && matches!(Ref(a).kind(), Kind::Int(_)) => 0,
                    None => 4,
                };
            }
        });
    }
    let turned = |v: usize| how[v] == 3 || plant(173) && how[v] == 7;
    if !(0..b.insts.len()).any(turned) {
        return false;
    }
    for k in 0..b.blocks.len() {
        let i = b.insts[end_of(b, k as u32)];
        let mut new: Vec<(usize, u32)> = vec![];
        b.edges(&i, |to, args, before, _| {
            let first = b.blocks[to as usize].start + before;
            for (p, a) in (first..).zip(args) {
                if turned(p as usize) && let Some(x) = source(b, *a, b.insts[p as usize].ty) {
                    new.push(((a as *const u32 as usize - b.lists.as_ptr() as usize) / 4, x));
                }
            }
        });
        new.into_iter().for_each(|(at, x)| b.lists[at] = x);
    }
    crate::pick::tables(b, out);
    let mut map = vec![NONE; b.insts.len()];
    let to: Vec<u32> = (0..b.blocks.len() as u32).collect();
    for q in &b.blocks {
        out.begin(q.cold != 0, false);
        out.blocks.last_mut().unwrap().landing = q.landing;
        let first = (q.start + q.params as u32) as usize;
        for v in q.start as usize..first {
            if turned(v) {
                let ty = if b.insts[v].ty == Ty::Ptr { Ty::I64 } else { Ty::Ptr };
                map[v] = out.push(Inst { ty, ..b.insts[v] }, b.place[v]);
            } else {
                let r = put(b, v as u32, &mut map, &to, out);
                know(out, r, b.fact_of.get(v));
            }
        }
        for v in (q.start as usize..first).filter(|&v| turned(v)) {
            let ty = b.insts[v].ty;
            let from = if ty == Ty::Ptr { Ty::I64 } else { Ty::Ptr };
            map[v] = out.push(Inst { op: Op::Bits, ty, aux: 0, a: map[v], b: NONE, c: from as u32 }, b.place[v]);
        }
        for v in first as u32..q.end {
            let r = put(b, v, &mut map, &to, out);
            know(out, r, b.fact_of.get(v as usize));
        }
        out.end();
    }
    if !out.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
    std::mem::swap(b, out);
    true
}

impl Thread {
    /// Returns whether anything changed; if not, `b` is as it was.
    pub fn run(&mut self, b: &mut Body, out: &mut Body) -> bool {
        let once = self.once(b, out);
        let same = pointers(b, out);
        let asked = self.ask_at_once(b, out);
        self.known_ways(b, out) || once || same || asked
    }

    /// Loops that never come to a second round: if every jump back would be decided against by what the first round began with, there
    /// is no other round that could decide otherwise. `[x].into_iter()` and what zips with it are such loops.
    fn once(&mut self, b: &mut Body, out: &mut Body) -> bool {
        let mut back: Vec<(u32, u32)> = vec![];
        for (k, q) in b.blocks.iter().enumerate() {
            b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| if to as usize <= k { back.push((to, k as u32)) });
        }
        if back.is_empty() || back.iter().any(|e| e.0 == 0) {
            return false;
        }
        back.sort_unstable();
        self.into.read(b);
        self.inside.clear();
        self.inside.resize(b.blocks.len(), NO);
        let end = |k: u32| b.blocks[k as usize].end as usize - 1;
        let mut leaves: Vec<(u32, usize)> = vec![];
        for all in back.chunk_by(|x, y| x.0 == y.0) {
            let h = all[0].0;
            let asks = |k: u32| b.insts[end(k)].op == Op::Branch && edges_of(b, &b.insts[end(k)]).filter(|e| e.0 == h).count() == 1;
            if b.blocks[h as usize].landing != 0 || !all.iter().all(|e| asks(e.1)) || !self.members(h) {
                continue;
            }
            let q = &b.blocks[h as usize];
            let mut env: Vec<(u32, Option<Val>)> = vec![];
            let mut fine = true;
            for &k in self.into.of(h).iter().filter(|&&k| k < h) {
                if !matches!(b.insts[end(k)].op, Op::Jump | Op::Branch | Op::Switch) {
                    fine = false;
                    break;
                }
                for e in edges_of(b, &b.insts[end(k)]).filter(|e| e.0 == h) {
                    let args = e.2.iter().map(|&a| eval(b, Ref(a), &[], &|_| true, 0));
                    if env.is_empty() {
                        env.extend((q.start..).zip(args));
                    } else {
                        env.iter_mut().zip(args).for_each(|(e, a)| if e.1 != a { e.1 = None });
                    }
                }
            }
            let inside = &self.inside;
            let above = |v: u32| inside[b.blocks.partition_point(|q| q.end <= v)] != h;
            let first = leaves.len();
            for &(_, k) in all.iter().filter(|_| fine) {
                let i = &b.insts[end(k)];
                let Some(x) = number(eval(b, i.a, &env, &above, 6)) else { break };
                let take = (x & 0xff == 0) as usize;
                if edges_of(b, i).nth(take).unwrap().0 == h && !plant(172) {
                    break;
                }
                leaves.push((k, take));
            }
            if leaves.len() - first < all.len() {
                leaves.truncate(first);
            }
        }
        for &(k, take) in &leaves {
            let at = end_of(b, k);
            let (to, args) = edges_of(b, &b.insts[at]).nth(take).map(|e| (e.0, e.2.to_vec())).unwrap();
            let l: Vec<u32> = [to, args.len() as u32].into_iter().chain(args).collect();
            let c = b.add_list(&l);
            b.insts[at] = Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: NONE, b: NONE, c };
        }
        if !leaves.is_empty() {
            settle(b, out, true);
        }
        !leaves.is_empty()
    }
    /// Marks the blocks of the loop that begins with `h`: whatever reaches a jump back without passing `h`. `false`: it has a second
    /// way in.
    fn members(&mut self, h: u32) -> bool {
        let (into, inside) = (&self.into, &mut self.inside);
        inside[h as usize] = h;
        let mut stack: Vec<u32> = into.of(h).iter().copied().filter(|&k| k >= h).collect();
        while let Some(k) = stack.pop() {
            if k < h {
                return false;
            }
            if std::mem::replace(&mut inside[k as usize], h) != h {
                stack.extend(into.of(k));
            }
        }
        true
    }

    /// A block that only asks what its way in has just compared: that way asks itself, and no answer has to be made, moved and tested.
    fn ask_at_once(&mut self, b: &mut Body, out: &mut Body) -> bool {
        // By block: the parameter that is asked, and whether zero is the answer to the first edge.
        let mut asks: Vec<Option<(usize, bool)>> = vec![None; b.blocks.len()];
        for (k, q) in b.blocks.iter().enumerate().skip(1) {
            let body = &b.insts[q.start as usize + q.params as usize..q.end as usize];
            let end = body[body.len() - 1];
            if end.op != Op::Branch || body.len() > 2 || q.landing != 0 {
                continue;
            }
            let (asked, turned) = match body[0] {
                i if body.len() == 1 => (i.a, false),
                i if i.op == Op::Cmp && Ref::value(q.end - 2) == end.a && known(b, i.b) == Some(0) && i.aux == Cond::Ne as u16 => (i.a, false),
                i if i.op == Op::Cmp && Ref::value(q.end - 2) == end.a && known(b, i.b) == Some(0) && i.aux == Cond::Eq as u16 => (i.a, true),
                _ => continue,
            };
            if let Kind::Value(v) = asked.kind()
                && (q.start..q.start + q.params as u32).contains(&v)
            {
                asks[k] = Some(((v - q.start) as usize, turned));
            }
        }
        if asks.iter().all(|a| a.is_none()) {
            return false;
        }
        // Not where a loop begins or ends, and not if something further down needs what the block was given.
        let mut home = vec![0u32; b.insts.len()];
        for (k, q) in b.blocks.iter().enumerate() {
            home[q.start as usize..q.end as usize].fill(k as u32);
            b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| if to as usize <= k { (asks[k], asks[to as usize]) = (None, None) });
        }
        for (v, i) in b.insts.iter().enumerate() {
            let mut see = |r: Ref| if let Kind::Value(w) = r.kind() && home[w as usize] != home[v] { asks[home[w as usize] as usize] = None };
            i.op.operands().into_iter().zip([i.a, i.b, Ref(i.c)]).filter(|o| o.0).for_each(|o| see(o.1));
            if i.op.has_list() {
                let l = b.list(i.c);
                b.list_operands(i, |k| see(Ref(l[k])));
            }
        }
        let mut any = false;
        for k in 0..b.blocks.len() {
            let end = b.blocks[k].end as usize - 1;
            if b.insts[end].op != Op::Jump {
                continue;
            }
            let l = b.list(b.insts[end].c);
            let (to, args) = (l[0] as usize, &l[2..]);
            let Some((n, turned)) = asks[to] else { continue };
            let Kind::Value(c) = Ref(args[n]).kind() else { continue };
            if home[c as usize] != k as u32 || b.insts[c as usize].op != Op::Cmp {
                continue;
            }
            let q = &b.blocks[to];
            let mut new: Vec<(u32, Vec<u32>)> = edges_of(b, &b.insts[q.end as usize - 1])
                .map(|(t, _, given)| {
                    let get = |&r: &u32| match Ref(r).kind() {
                        Kind::Value(v) if (q.start..q.start + q.params as u32).contains(&v) => args[(v - q.start) as usize],
                        _ => r,
                    };
                    (t, given.iter().map(get).collect())
                })
                .collect();
            // What the block itself computes stays there.
            if new.iter().any(|e| e.1.iter().any(|&r| matches!(Ref(r).kind(), Kind::Value(v) if home[v as usize] == to as u32))) {
                continue;
            }
            if turned != plant(170) {
                new.swap(0, 1);
            }
            let l: Vec<u32> = new.iter().flat_map(|(t, a)| [*t, a.len() as u32].into_iter().chain(a.iter().copied())).collect();
            let list = b.add_list(&l);
            b.insts[end] = Inst { op: Op::Branch, ty: Ty::None, aux: 0, a: Ref::value(c), b: NONE, c: list };
            any = true;
        }
        if any {
            settle(b, out, true);
        }
        any
    }
    fn known_ways(&mut self, b: &mut Body, out: &mut Body) -> bool {
        // Without a known argument no question has an answer that the walk would not have found. A null pointer is an instruction.
        let null = |r: Ref| matches!(r.kind(), Kind::Value(v) if b.insts[v as usize].op == Op::Bits && known(b, b.insts[v as usize].a).is_some());
        let mut any = false;
        for q in &b.blocks {
            b.edges(&b.insts[q.end as usize - 1], |_, args, _, _| any |= args.iter().any(|&a| known(b, Ref(a)).is_some() || null(Ref(a))));
        }
        if !any {
            return false;
        }
        self.small(b);
        let split = self.apart(b, out);
        if split {
            self.small(b);
        }
        if !self.ok.contains(&true) {
            return split;
        }
        let mut ways: Vec<Way> = vec![];
        for (k, q) in b.blocks.iter().enumerate() {
            let i = &b.insts[q.end as usize - 1];
            if !matches!(i.op, Op::Jump | Op::Branch | Op::Switch) {
                continue;
            }
            let mut n = 0;
            b.edges(i, |to, args, _, _| {
                if self.ok[to as usize]
                    && let Some(path) = self.way(b, to, args, 0)
                {
                    ways.push(Way { from: k as u32, edge: n, path: path.into_iter().map(|p| (p.0, p.1, false)).collect(), asks: false });
                }
                n += 1;
            });
        }
        if ways.is_empty() {
            return split;
        }
        self.ways += ways.len() as u64;
        self.write(b, out, &ways);
        std::mem::swap(b, out);
        settle(b, out, false);
        true
    }

    /// Which blocks may be copied to a way in.
    fn small(&mut self, b: &Body) {
        self.ok.clear();
        self.ok.resize(b.blocks.len(), false);
        for (k, q) in b.blocks.iter().enumerate().skip(1) {
            let body = &b.insts[q.start as usize + q.params as usize..q.end as usize];
            self.ok[k] = body.len() <= SMALL
                && matches!(body[body.len() - 1].op, Op::Branch | Op::Switch | Op::Jump)
                && body[..body.len() - 1].iter().all(|i| copies(i) && !i.op.has_second());
        }
        // Loops keep their entry.
        for (k, q) in b.blocks.iter().enumerate() {
            let ok = &mut self.ok;
            b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| if to as usize <= k { ok[to as usize] = false });
        }
    }

    /// A call that may panic cannot go straight on by itself. If one of its edges brings an answer, that edge gets a block of its own, which
    /// jumps. A landing block that calls no longer reach directly is an ordinary one: all of them get a landing of their own then, those
    /// with equal arguments the same. This costs nothing: what an edge brings has to be moved there in any case.
    fn apart(&self, b: &mut Body, out: &mut Body) -> bool {
        let mut edges: Vec<(u32, bool, Vec<u32>, usize)> = vec![];
        for (k, q) in b.blocks.iter().enumerate() {
            let i = &b.insts[q.end as usize - 1];
            if i.op == Op::Invoke {
                b.edges(i, |to, args, before, unwinds| {
                    if self.ok[to as usize] && args.iter().any(|&a| known(b, Ref(a)).is_some()) && self.way(b, to, args, before).is_some() {
                        edges.push((to, unwinds, vec![], k));
                    }
                });
            }
        }
        if edges.is_empty() {
            return false;
        }
        let mut lands: Vec<u32> = edges.iter().filter(|e| e.1).map(|e| e.0).collect();
        lands.sort_unstable();
        lands.dedup();
        edges.retain(|e| !e.1);
        for (k, q) in b.blocks.iter().enumerate() {
            let i = &b.insts[q.end as usize - 1];
            if i.op == Op::Invoke {
                b.edges(i, |to, args, _, unwinds| {
                    if unwinds && lands.binary_search(&to).is_ok() {
                        edges.push((to, true, args.to_vec(), k));
                    }
                });
            }
        }
        // In front of the block that they lead to; equal landings become one.
        edges.sort();
        let (mut new, mut of): (Vec<usize>, Vec<(usize, bool, usize)>) = (vec![], vec![]);
        for (n, e) in edges.iter().enumerate() {
            if !new.last().is_some_and(|&m| e.1 && (e.0, true) == (edges[m].0, edges[m].1) && (e.2 == edges[m].2 || plant(40))) {
                new.push(n);
            }
            of.push((e.3, e.1, new.len() - 1));
        }
        of.sort_unstable();
        let mut to = vec![0u32; b.blocks.len()];
        let mut at = vec![0u32; new.len()];
        let (mut next, mut m) = (0, 0);
        for (k, t) in to.iter_mut().enumerate() {
            while m < new.len() && edges[new[m]].0 as usize == k {
                at[m] = next;
                (next, m) = (next + 1, m + 1);
            }
            *t = next;
            next += 1;
        }
        crate::pick::tables(b, out);
        let mut map = vec![NONE; b.insts.len()];
        let mut m = 0;
        for (k, q) in b.blocks.iter().enumerate() {
            while m < new.len() && edges[new[m]].0 as usize == k {
                let (_, unwinds, _, from) = edges[new[m]];
                let end = b.blocks[from].end as usize - 1;
                out.begin(q.cold != 0, false);
                if unwinds {
                    out.blocks.last_mut().unwrap().landing = q.landing;
                }
                let place = b.place[end];
                let mut l = vec![to[k], 0];
                b.edges(&b.insts[end], |t, args, before, u| {
                    if t as usize == k && u == unwinds {
                        for w in 0..before {
                            let p = b.insts[(q.start + w) as usize];
                            l.push(out.push(p, b.place[(q.start + w) as usize]).0);
                        }
                        l.extend(args.iter().map(|&a| if let Kind::Value(v) = Ref(a).kind() { map[v as usize].0 } else { a }));
                    }
                });
                l[1] = l.len() as u32 - 2;
                let c = out.add_list(&l);
                out.push(Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: NONE, b: NONE, c }, place);
                out.end();
                m += 1;
            }
            out.begin(q.cold != 0, false);
            if lands.binary_search(&(k as u32)).is_err() {
                out.blocks.last_mut().unwrap().landing = q.landing;
            }
            for v in q.start..q.end {
                let r = put(b, v, &mut map, &to, out);
                know(out, r, b.fact_of.get(v as usize));
            }
            let i = b.insts[q.end as usize - 1];
            if i.op == Op::Invoke {
                let c = out.insts.last().unwrap().c as usize + 1;
                let l = b.list(i.c);
                let normal = 1 + l[0] as usize;
                let unwind = normal + 2 + l[normal + 1] as usize;
                for e in of[of.partition_point(|e| e.0 < k)..].iter().take_while(|e| e.0 == k) {
                    let w = if e.1 { unwind } else { normal };
                    out.lists[c + w] = at[e.2];
                    // The arguments go with the block; an edge without any is shorter, so the list is written again below.
                    out.lists[c + w + 1] |= GONE;
                }
                let l: Vec<u32> = out.lists[c..].to_vec();
                out.lists.truncate(c - 1);
                let mut short = l[..normal].to_vec();
                for w in [normal, unwind] {
                    let n = l[w + 1] & !GONE;
                    if l[w + 1] & GONE != 0 {
                        short.extend([l[w], 0]);
                    } else {
                        short.extend(&l[w..w + 2 + n as usize]);
                    }
                }
                let c = out.add_list(&short);
                out.insts.last_mut().unwrap().c = c;
            }
            out.end();
        }
        if !out.fact_of.is_empty() {
            out.fact_of.resize(out.insts.len(), 0);
        }
        std::mem::swap(b, out);
        true
    }

    fn way(&self, b: &Body, mut to: u32, args: &[u32], before: u32) -> Option<Vec<(u32, usize)>> {
        // Without a known argument the first question has no answer that the walk would not have found.
        if b.insts[b.blocks[to as usize].end as usize - 1].op != Op::Jump && args.iter().all(|&a| known(b, Ref(a)).is_none()) {
            return None;
        }
        let mut env: Vec<(u32, Option<Val>)> = vec![];
        let mut path = vec![];
        let mut best = 0;
        let mut args: Vec<Option<Val>> = (0..before).map(|_| None).chain(args.iter().map(|&a| known(b, Ref(a)).map(|x| (NONE, x)))).collect();
        while path.len() < LONG && self.ok[to as usize] && !path.iter().any(|p: &(u32, usize)| p.0 == to) {
            let q = &b.blocks[to as usize];
            env.extend((q.start..).zip(args.iter().copied()));
            let i = &b.insts[q.end as usize - 1];
            let take = match i.op {
                Op::Jump => 0,
                Op::Branch => match number(self.ask(b, i.a, &env, &path, to)) {
                    Some(x) => (x & 0xff == 0) as usize,
                    None => break,
                },
                _ => match number(self.ask(b, i.a, &env, &path, to)) {
                    Some(x) => {
                        let m = low(i.ty.bytes());
                        edges_of(b, i).position(|e| e.1 != NONE && known(b, e.1).unwrap() & m == x & m).unwrap_or(0)
                    }
                    None => break,
                },
            };
            path.push((to, take));
            if i.op != Op::Jump {
                best = path.len();
            }
            let e = edges_of(b, i).nth(take).unwrap();
            args = e.2.iter().map(|&a| self.ask(b, Ref(a), &env, &path, to)).collect();
            to = e.0;
        }
        path.truncate(best);
        (best > 0).then_some(path)
    }
    /// Only what the way itself computes; anything older is unknown.
    fn ask(&self, b: &Body, r: Ref, env: &[(u32, Option<Val>)], path: &[(u32, usize)], here: u32) -> Option<Val> {
        if let Kind::Value(v) = r.kind() {
            let inside = |k: u32| (b.blocks[k as usize].start..b.blocks[k as usize].end).contains(&v);
            if !inside(here) && !path.iter().any(|p| inside(p.0)) {
                return None;
            }
        }
        eval(b, r, env, &|_| false, 6)
    }

    /// Loops with a small known number of rounds are written out; of others, the test is copied to the way in. The order of the blocks is
    /// restored. Limits: LLVM's documented defaults, 300 cost units of 5 per instruction for the first (times 3 while most of it folds),
    /// 16 instructions for the second.
    pub fn loops(&mut self, b: &mut Body, out: &mut Body) -> bool {
        const TEST: usize = 16;
        let n = b.blocks.len();
        self.wrote = false;
        self.last.clear();
        self.last.resize(n, NO);
        let mut any = false;
        for (k, q) in b.blocks.iter().enumerate() {
            b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| {
                if to as usize <= k {
                    self.last[to as usize] = k as u32;
                    any = true;
                }
            });
        }
        if !any || self.last[0] != NO {
            return false;
        }
        self.into.read(b);
        self.inside.clear();
        self.inside.resize(n, NO);
        let mut ways: Vec<Way> = vec![];
        let mut taken = vec![false; n];
        for h in 1..n {
            if self.last[h] == NO || taken[h] || b.blocks[h].landing != 0 {
                continue;
            }
            let id = h as u32;
            let twice = !self.members(id);
            let into = |k: u32| self.into.of(k);
            let inside = &self.inside;
            let entries: Vec<u32> = into(id).iter().copied().filter(|&k| (k as usize) < h).collect();
            if twice || entries.is_empty() || entries.iter().any(|&k| taken[k as usize] || !matches!(b.insts[b.blocks[k as usize].end as usize - 1].op, Op::Jump | Op::Branch | Op::Switch)) {
                continue;
            }
            let end = |k: u32| &b.insts[b.blocks[k as usize].end as usize - 1];
            let body = |k: usize| &b.insts[b.blocks[k].start as usize + b.blocks[k].params as usize..b.blocks[k].end as usize - 1];
            if entries.len() == 1 {
                let k = entries[0];
                let mut edges = edges_of(b, end(k)).enumerate().filter(|e| e.1.0 == id);
                if let (Some((edge, e)), None) = (edges.next(), edges.next()) {
                    if let Some(path) = self.rounds(b, id, e.2, inside) {
                        path.iter().for_each(|p| taken[p.0 as usize] = true);
                        taken[k as usize] = true;
                        ways.push(Way { from: k, edge, path, asks: false });
                        self.wrote = true;
                        continue;
                    }
                }
            }
            let test = end(h as u32);
            let mut stays = 0;
            b.edges(test, |to, _, _, _| stays += (inside[to as usize] == id) as u32);
            let mut asked = false;
            for &k in into(id).iter().filter(|&&k| k >= id) {
                b.edges(end(k), |to, _, _, _| asked |= inside[to as usize] != id);
            }
            if test.op != Op::Branch || stays != 1 || asked || body(h).len() > TEST || !body(h).iter().all(copies) {
                continue;
            }
            taken[h] = true;
            for &k in &entries {
                for (edge, e) in edges_of(b, end(k)).enumerate() {
                    if e.0 == h as u32 && !ways.iter().any(|w| (w.from, w.edge) == (k, edge)) {
                        ways.push(Way { from: k, edge, path: vec![(h as u32, 0, false)], asks: true });
                    }
                }
                taken[k as usize] = true;
            }
        }
        if ways.is_empty() {
            return false;
        }
        ways.sort_by_key(|w| (w.from, w.edge));
        self.write(b, out, &ways);
        layout(out, b);
        true
    }
    /// All rounds of a loop from its first block until it is left, if every question on the way has a known answer.
    fn rounds(&self, b: &Body, h: u32, args: &[u32], inside: &[u32]) -> Option<Vec<Pass>> {
        const TOTAL: usize = 180;
        const ROUNDS: usize = 32;
        // A few rounds over local arrays may be longer: afterwards every element is a value of its own.
        const ARRAYS: (usize, usize) = (640, 8);
        // Ways out in the middle and calls stay, so only an array that becomes values makes such copies worth it.
        const CALLS: usize = 8;
        let home = |v: u32| b.blocks.partition_point(|q| q.end <= v);
        let above = |v: u32| inside[home(v)] != h;
        let mut env: Vec<(u32, Option<Val>)> = vec![];
        let mut args: Vec<Option<Val>> = args.iter().map(|&a| eval(b, Ref(a), &[], &|_| true, 0)).collect();
        let (mut path, mut total, mut to) = (vec![], 0, h);
        let (mut local, mut other, mut times, mut calls, mut stays) = (0, 0, 0, 0, false);
        while inside[to as usize] == h {
            let q = &b.blocks[to as usize];
            let all = &b.insts[q.start as usize + q.params as usize..q.end as usize];
            let (end, body) = all.split_last().unwrap();
            total += body.len();
            times += (to == h) as usize;
            for i in body.iter().filter(|i| matches!(i.op, Op::Load | Op::Store)) {
                let mut at = i.a;
                while let Kind::Value(v) = at.kind() && b.insts[v as usize].op == Op::Offset {
                    at = b.insts[v as usize].a;
                }
                *(if matches!(at.kind(), Kind::Value(v) if b.insts[v as usize].op == Op::SlotAddr) { &mut local } else { &mut other }) += 1;
            }
            if total > TOTAL && (total > ARRAYS.0 || times > ARRAYS.1 || local <= other) || path.len() > 4 * ROUNDS || !body.iter().all(|i| copies(i) || short(b, i) || i.op == Op::Call) {
                return None;
            }
            calls += body.iter().filter(|i| i.op == Op::Call).count();
            if (calls > 0 || stays) && (total > TOTAL || calls > CALLS || local == 0 && times > 1) {
                return None;
            }
            env.extend((q.start..).zip(args.iter().copied()));
            let mut asks = false;
            let take = match end.op {
                Op::Jump => 0,
                Op::Branch => match number(eval(b, end.a, &env, &above, 6)) {
                    Some(x) => (x & 0xff == 0) as usize,
                    None if plant(8) => 1,
                    None => {
                        asks = !plant(154);
                        let mut on = edges_of(b, end).enumerate().filter(|e| inside[e.1.0 as usize] == h).map(|e| e.0);
                        let (Some(one), None) = (on.next(), on.next()) else { return None };
                        one
                    }
                },
                _ => return None,
            };
            stays |= asks;
            path.push((to, take, asks));
            let e = edges_of(b, end).nth(take).unwrap();
            args = e.2.iter().map(|&a| eval(b, Ref(a), &env, &above, 6)).collect();
            to = e.0;
        }
        (calls == 0 && !stays || local > 0).then_some(path)
    }

    fn write(&mut self, b: &Body, out: &mut Body, ways: &[Way]) {
        crate::pick::tables(b, out);
        let n = b.blocks.len();
        // Values of copied blocks that others use get a slot.
        let mut copied = vec![false; n];
        ways.iter().flat_map(|w| &w.path).for_each(|p| copied[p.0 as usize] = true);
        self.slot.clear();
        self.slot.resize(b.insts.len(), NO);
        let mut home = vec![NO; b.insts.len()];
        for (k, q) in b.blocks.iter().enumerate().filter(|x| copied[x.0]) {
            home[q.start as usize..q.end as usize].fill(k as u32);
        }
        for (k, q) in b.blocks.iter().enumerate() {
            for i in &b.insts[q.start as usize..q.end as usize] {
                let mut see = |r: Ref| {
                    if r.0 < 1 << 30 && home[r.0 as usize] != NO && home[r.0 as usize] != k as u32 && self.slot[r.0 as usize] == NO {
                        let size = b.insts[r.0 as usize].result().bytes() as u64;
                        self.slot[r.0 as usize] = out.slots.len() as u32;
                        out.slots.push(Slot { size: Const::Bits(size), align: Const::Bits(size) });
                    }
                };
                let [x, y, z] = i.op.operands();
                if x {
                    see(i.a);
                }
                if y {
                    see(i.b);
                }
                if z {
                    see(Ref(i.c));
                }
                if i.op.has_list() {
                    let l = b.list(i.c);
                    b.list_operands(i, |k| see(Ref(l[k])));
                }
            }
        }
        self.map.clear();
        self.map.resize(b.insts.len(), NONE);
        self.to.clear();
        self.to.resize(n, NO);
        let mut fix: Vec<usize> = vec![];
        let mut next = ways.iter().peekable();
        let mut redo = vec![];
        for (k, q) in b.blocks.iter().enumerate() {
            redo.clear();
            let mut look = next.clone();
            let mut first = 1;
            while let Some(w) = look.next_if(|w| w.from == k as u32) {
                redo.push((w.edge, first));
                first += 1 + w.path.iter().filter(|p| p.2).count() as u32;
            }
            self.to[k] = out.begin(q.cold != 0, false);
            out.blocks.last_mut().unwrap().landing = q.landing;
            for v in q.start..q.end {
                let i = b.insts[v as usize];
                let last = v + 1 == q.end;
                let c = self.inst_on(b, &i, b.place[v as usize], &home, &|x| x == k as u32, &self.map, out);
                if last && i.op.has_list() {
                    let at = c.c as usize + 1;
                    if redo.is_empty() {
                        b.list_blocks(&i, |x| fix.push(at + x));
                    } else {
                        // The redirected edges lead to the copies, which follow directly and take no arguments.
                        out.lists.truncate(at - 1);
                        out.lists.push(0);
                        for (n, (to, case, args)) in edges_of(b, &i).enumerate() {
                            if case != NONE {
                                out.lists.push(case.0);
                            }
                            if let Some(e) = redo.iter().find(|e| e.0 == n) {
                                out.lists.extend([self.to[k] + e.1, 0]);
                                continue;
                            }
                            fix.push(out.lists.len());
                            out.lists.extend([to, args.len() as u32]);
                            for a in args {
                                let a = self.get(b, Ref(*a), b.place[v as usize], k as u32, &home, out);
                                out.lists.push(a.0);
                            }
                        }
                        out.lists[at - 1] = (out.lists.len() - at) as u32;
                    }
                }
                let new = out.push(c, b.place[v as usize]);
                self.map[v as usize] = new;
                if let Some(&f) = b.fact_of.get(v as usize) && f != 0 {
                    out.fact_of.resize(new.0 as usize, 0);
                    out.fact_of.push(f);
                }
                // Parameters stand together, so their stores come behind the last one.
                if v + 1 == q.start + q.params as u32 {
                    for p in q.start..q.start + q.params as u32 {
                        self.store(b, p, self.map[p as usize], out);
                    }
                } else if v >= q.start + q.params as u32 && !last && !i.op.has_second() {
                    if i.op == Op::Second {
                        self.store(b, v - 1, self.map[v as usize - 1], out);
                    }
                    self.store(b, v, new, out);
                } else if i.op.has_second() && !last && b.insts[v as usize + 1].op != Op::Second {
                    self.store(b, v, new, out);
                }
            }
            out.end();
            // The copies for the ways that start here.
            while let Some(w) = next.next_if(|w| w.from == k as u32) {
                let end = &b.insts[q.end as usize - 1];
                out.begin(q.cold != 0, false);
                self.stamp += 1;
                let stamp = self.stamp;
                let args = edges_of(b, end).nth(w.edge).unwrap().2;
                // Read only for values of blocks that this way has passed, which have been written by then.
                if self.copy.len() < b.insts.len() {
                    self.copy.resize(b.insts.len(), NONE);
                }
                let mut args: Vec<Ref> = args.iter().map(|&a| self.get(b, Ref(a), b.place[q.end as usize - 1], k as u32, &home, out)).collect();
                for (nth, &(p, take, asks)) in w.path.iter().enumerate() {
                    let r = &b.blocks[p as usize];
                    let mut copy = std::mem::take(&mut self.copy);
                    for (v, a) in (r.start..).zip(&args) {
                        let mut a = *a;
                        if b.insts[v as usize].ty == Ty::Ptr {
                            a = Out { body: out, place: b.place[v as usize] }.address(a);
                        }
                        copy[v as usize] = a;
                        if !plant(12) {
                            self.store(b, v, a, out);
                        }
                    }
                    self.on.resize(n, 0);
                    self.on[p as usize] = stamp;
                    let on = |x: u32| x != NO && self.on[x as usize] == stamp;
                    for v in r.start + r.params as u32..r.end - 1 {
                        let i = b.insts[v as usize];
                        let mut c = self.inst_on(b, &i, b.place[v as usize], &home, &on, &copy, out);
                        if let Some(ty) = (c.op == Op::Copy).then(|| known(out, Ref(c.c))).flatten().and_then(whole) {
                            // Later passes follow values and not copies.
                            let from = c.aux >> Mem::ALIGN_FROM & 0xf;
                            let x = out.push(Inst { op: Op::Load, ty, aux: from << Mem::ALIGN, a: c.b, b: NONE, c: 0 }, b.place[v as usize]);
                            c = Inst { op: Op::Store, ty, aux: c.aux & 0xf << Mem::ALIGN, a: c.a, b: x, c: 0 };
                        }
                        let new = out.push(c, b.place[v as usize]);
                        copy[v as usize] = new;
                        if i.op == Op::Second && !plant(11) {
                            self.store(b, v - 1, copy[v as usize - 1], out);
                        }
                        if !i.op.has_second() || b.insts[v as usize + 1].op != Op::Second {
                            self.store(b, v, new, out);
                        }
                    }
                    let end = &b.insts[r.end as usize - 1];
                    let place = b.place[r.end as usize - 1];
                    if w.asks {
                        let c = self.inst_on(b, end, place, &home, &on, &copy, out);
                        self.copy = copy;
                        b.list_blocks(end, |x| fix.push(c.c as usize + 1 + x));
                        out.push(c, place);
                        break;
                    }
                    if asks {
                        let a = self.get_on(b, end.a, place, &home, &on, &copy, out);
                        let ways: Vec<(u32, Vec<Ref>)> = edges_of(b, end).enumerate().map(|(n, e)| (e.0, if n == take { vec![] } else { e.2.iter().map(|&a| self.get_on(b, Ref(a), place, &home, &on, &copy, out)).collect() })).collect();
                        let at = out.lists.len();
                        out.lists.push(0);
                        for (n, (to, args)) in ways.iter().enumerate() {
                            if (n == take) != plant(153) {
                                out.lists.extend([out.blocks.len() as u32, 0]);
                                continue;
                            }
                            fix.push(out.lists.len());
                            out.lists.extend([*to, args.len() as u32]);
                            out.lists.extend(args.iter().map(|a| a.0));
                        }
                        out.lists[at] = (out.lists.len() - at - 1) as u32;
                        out.push(Inst { op: Op::Branch, ty: Ty::None, aux: end.aux, a, b: NONE, c: at as u32 }, place);
                        out.end();
                        out.begin(q.cold != 0, false);
                    }
                    let e = edges_of(b, end).nth(take).unwrap();
                    args = e.2.iter().map(|&a| self.get_on(b, Ref(a), place, &home, &on, &copy, out)).collect();
                    self.copy = copy;
                    if nth + 1 == w.path.len() {
                        let at = out.lists.len();
                        out.lists.extend([2 + args.len() as u32, e.0, args.len() as u32]);
                        out.lists.extend(args.iter().map(|a| a.0));
                        fix.push(at + 1);
                        out.push(Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: NONE, b: NONE, c: at as u32 }, place);
                    }
                }
                out.end();
            }
        }
        for f in fix {
            out.lists[f] = self.to[out.lists[f] as usize];
        }
        if !b.fact_of.is_empty() {
            out.fact_of.resize(out.insts.len(), 0);
        }
    }
    fn address(&self, v: u32, place: u32, out: &mut Body) -> Ref {
        out.push(Inst { op: Op::SlotAddr, ty: Ty::Ptr, aux: 0, a: NONE, b: NONE, c: self.slot[v as usize] }, place)
    }
    fn store(&self, b: &Body, v: u32, x: Ref, out: &mut Body) {
        if self.slot[v as usize] != NO {
            let place = b.place[v as usize];
            let a = self.address(v, place, out);
            out.push(Inst { op: Op::Store, ty: b.insts[v as usize].result(), aux: 0, a, b: x, c: 0 }, place);
        }
    }
    /// An operand used in block `k` of the old body.
    fn get(&self, b: &Body, r: Ref, place: u32, k: u32, home: &[u32], out: &mut Body) -> Ref {
        self.get_on(b, r, place, home, &|x| x == k, &self.map, out)
    }
    /// `map` holds the values of the blocks that are `here`.
    fn get_on(&self, b: &Body, r: Ref, place: u32, home: &[u32], here: &dyn Fn(u32) -> bool, map: &[Ref], out: &mut Body) -> Ref {
        if r.0 >= 1 << 30 {
            return r;
        }
        let v = r.0 as usize;
        if here(home[v]) {
            return map[v];
        }
        if self.slot[v] == NO {
            return self.map[v];
        }
        let a = self.address(v as u32, place, out);
        let l = out.push(Inst { op: Op::Load, ty: b.insts[v].result(), aux: 0, a, b: NONE, c: 0 }, place);
        if let Some(&f) = b.fact_of.get(v) && f != 0 && b.facts[f as usize].flags & (ALONE | FRESH) == 0 {
            out.fact_of.resize(l.0 as usize, 0);
            out.fact_of.push(f);
        }
        l
    }
    fn inst_on(&self, b: &Body, i: &Inst, place: u32, home: &[u32], here: &dyn Fn(u32) -> bool, map: &[Ref], out: &mut Body) -> Inst {
        let mut c = *i;
        let [x, y, z] = i.op.operands();
        if x {
            c.a = self.get_on(b, i.a, place, home, here, map, out);
        }
        if y {
            // One value stays one name.
            c.b = if x && i.a == i.b { c.a } else { self.get_on(b, i.b, place, home, here, map, out) };
        }
        if z {
            c.c = self.get_on(b, Ref(i.c), place, home, here, map, out).0;
        }
        if i.op.has_list() {
            let mut l = b.list(i.c).to_vec();
            b.list_operands(i, |k| l[k] = self.get_on(b, Ref(l[k]), place, home, here, map, out).0);
            c.c = out.add_list(&l);
        }
        c
    }
}

/// Every block but the first must have a way in from an earlier one. If a loop with two ways in has lost the earlier way, the order is
/// made again.
/// `all`: also if something is never reached.
pub fn settle(b: &mut Body, out: &mut Body, all: bool) {
    let n = b.blocks.len();
    let mut seen = vec![false; n];
    let mut late = false;
    seen[0] = true;
    for (k, q) in b.blocks.iter().enumerate() {
        if seen[k] {
            b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| {
                late |= to as usize <= k && !seen[to as usize];
                seen[to as usize] = true;
            });
        } else {
            late |= all;
        }
    }
    if late {
        layout(b, out);
        std::mem::swap(b, out);
    }
}

/// Copies `b` with its blocks in reverse postorder again; what nothing reaches is gone.
pub fn layout(b: &Body, out: &mut Body) {
    // The nearest is visited last, so it follows directly.
    layout_by(b, out, &mut |to| to.sort_unstable());
}
/// `sort` puts the blocks that follow another one in the order in which they shall stand, the nearest first.
pub fn layout_by(b: &Body, out: &mut Body, sort: &mut dyn FnMut(&mut Vec<u32>)) {
    let n = b.blocks.len();
    let mut next = |k: u32| {
        let mut to = vec![];
        b.edges(&b.insts[b.blocks[k as usize].end as usize - 1], |t, _, _, _| to.push(t));
        sort(&mut to);
        to
    };
    let (mut order, mut seen, mut stack) = (vec![], vec![false; n], vec![(0u32, next(0))]);
    seen[0] = true;
    while let Some((k, to)) = stack.last_mut() {
        if let Some(t) = to.pop() {
            if !std::mem::replace(&mut seen[t as usize], true) {
                stack.push((t, next(t)));
            }
        } else {
            order.push(*k);
            stack.pop();
        }
    }
    order.reverse();
    crate::pick::tables(b, out);
    let mut number = vec![NO; n];
    order.iter().enumerate().for_each(|(k, &o)| number[o as usize] = k as u32);
    let mut map = vec![NONE; b.insts.len()];
    for &k in &order {
        let q = &b.blocks[k as usize];
        out.begin(q.cold != 0, false);
        out.blocks.last_mut().unwrap().landing = q.landing;
        for v in q.start as usize..q.end as usize {
            let mut i = b.insts[v];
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
                b.list_blocks(&i, |k| l[k] = number[l[k] as usize]);
                i.c = out.add_list(&l);
            }
            map[v] = out.push(i, b.place[v]);
            if let Some(&f) = b.fact_of.get(v) && f != 0 {
                out.fact_of.resize(map[v].0 as usize, 0);
                out.fact_of.push(f);
            }
        }
        out.end();
    }
    if !b.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
}
