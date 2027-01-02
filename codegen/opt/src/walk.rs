//! The one walk: a copy in order that folds, reuses what a dominating block has already computed or loaded, learns from branches, drops
//! what nobody needs and joins blocks. Sources: hash-based value numbering over the dominator tree (Briggs, Cooper, Simpson 1997);
//! dominators in one pass over a reducible graph (Cooper, Harvey, Kennedy 2001); the rest is our own (../DESIGN.md section 3).
use crate::fold::{Fold, def, fold, not, one_of, order, swapped};
use crate::real::{AHEAD, INSIDE, Real};
use crate::span::Spans;
use crate::tidy::{Out, known, low, plant};
use crate::touch::Touch;
use form::touch::{Place, places};
use form::*;

const NO: u32 = u32::MAX;
const NONE: Ref = Ref::NONE;
const MANY: u32 = u32::MAX - 1;
/// Known contents of memory that are carried along.
const MEMORY: usize = 24;

#[derive(Clone, Copy)]
struct Content {
    /// Address in the old body, for the alias query, and in the new one.
    old: Place,
    at: Ref,
    offset: i64,
    ty: Ty,
    value: Ref,
    constant: bool,
}
/// Contents of a place that a `Set` or `Copy` wrote and nobody has changed since, nor the place that they came from.
#[derive(Clone, Copy)]
struct Wide {
    old: Place,
    at: Ref,
    offset: i64,
    /// The byte, or NONE and the place that was copied.
    byte: Ref,
    old_from: Place,
    from: Ref,
    from_offset: i64,
    /// The logarithm of the alignment of `from`.
    align: u16,
}
impl Wide {
    fn holds(&self, at: Ref, offset: i64, n: u64) -> bool {
        self.at == at && self.offset <= offset && offset + n as i64 <= self.offset + self.old.size as i64
    }
}
#[derive(Clone, Copy)]
struct Edge {
    to: u32,
    /// What a switch compares with; NONE for its default and for all others.
    case: Ref,
    from: u32,
    args: (u32, u32),
    before: u32,
    /// The next edge into the same block.
    next: u32,
}
struct End {
    inst: u32,
    /// The arguments of a call.
    args: (u32, u32),
    edges: (u32, u32),
}

#[derive(Default)]
pub struct Walk {
    real: Real,
    touch: Touch,
    ways: Vec<u32>,
    header: Vec<bool>,
    /// False if the last body had no loop, and so has none now.
    pub loops: bool,
    /// By first block of a loop: behind it stands no block of the loop.
    last: Vec<u32>,
    /// By first block of a loop: the block that jumps back, or MANY.
    latch: Vec<u32>,
    /// Comparisons that hold in and below a block without an instruction that asks.
    told: Vec<(Inst, u32)>,
    odd: bool,
    idom: Vec<u32>,
    depth: Vec<u32>,
    size: Vec<u32>,
    number: Vec<u32>,
    stack: Vec<u32>,
    needed: Vec<bool>,
    /// By old parameter in a body with loops: the only other value that arrives, or itself.
    only: Vec<Ref>,
    guess: Vec<Ref>,
    slot_value: Vec<u32>,
    map: Vec<Ref>,
    done: Vec<bool>,
    to: Vec<u32>,
    dropped: Vec<bool>,
    /// Pointers of loops that go along with a counter.
    twins: Vec<Twin>,
    /// Edges into loops: the block, whether it is the way back, and where its parameters stand in the lists.
    rounds: Vec<(u32, bool, u32)>,
    into: Vec<u32>,
    edges: Vec<Edge>,
    pool: Vec<Ref>,
    ends: Vec<End>,
    table: Vec<(u32, u32)>,
    /// By new value: the constant that it is in and below a block.
    is: Vec<(u32, u64)>,
    /// By new pointer: in and below this block it is not null.
    some: Vec<u32>,
    spans: Spans,
    block_of: Vec<u32>,
    memory: Vec<Content>,
    saved: Vec<Content>,
    saved_at: Vec<(u32, u32)>,
    wide: Vec<Wide>,
    saved_wide: Vec<Wide>,
    wide_at: Vec<(u32, u32)>,
    /// By value: the slot that it leads into.
    leads: Vec<u32>,
    read: Vec<bool>,
    /// A copy reads from somewhere else now, so a slot may have become useless.
    again: bool,
    seen: [Vec<u32>; 4],
    second: Option<Ref>,
    /// The new instruction that the last old one with two results became, also if its first result is known.
    maker: Option<u32>,
    pub data: std::sync::Arc<crate::data::Data>,
    /// Calls of `memcmp` with a small constant size whose result is only compared with 0.
    tests: Vec<(u32, bool)>,
    /// By slot: the constant data, symbol and distance, that is all anybody ever writes into it.
    copied: Vec<Copied>,
    /// Slot, first byte and end of what is written, once somebody has asked.
    wrote: Vec<(u32, i64, i64)>,
    wrote_read: bool,
    steps: Vec<i64>,
}
#[derive(Clone, Copy, PartialEq)]
enum Copied {
    Nothing,
    From(u32, i64),
    Other,
}
/// Bytes that `memcmp` compares without a call: 4 loads from each side.
const COMPARED: u64 = 32;

/// Parameter `p` is always `base + (i << scale) + c`, with `i` another parameter of the same block.
#[derive(Clone, Copy)]
struct Twin {
    p: u32,
    i: u32,
    base: Ref,
    scale: u16,
    c: u32,
    inside: bool,
}
/// `ways`: for every edge into the block, whether it comes from inside the loop, and what it brings.
fn twin(b: &Body, ways: &[(bool, &[u32])], first: u32, p: u32, i: u32) -> Option<Twin> {
    let of = |r: &[u32], v: u32| Ref(r[(v - first) as usize]);
    let begin = ways.iter().find(|w| !w.0)?.1;
    let (base, start) = (of(begin, p), known(b, of(begin, i))?);
    if ways.iter().any(|w| !w.0 && (of(w.1, p), of(w.1, i)) != (base, of(begin, i))) {
        return None;
    }
    let (mut scale, mut inside) = (None, true);
    for (_, l) in ways.iter().filter(|w| w.0) {
        let x = of(l, i);
        let mut d = match def(b, x) {
            _ if x == Ref::value(i) => 0,
            Some(d) if d.op == Op::Add && d.a == Ref::value(i) => known(b, d.b)?,
            _ => return None,
        };
        let (mut r, mut k) = (of(l, p), 0u64);
        let mut s = None;
        while r != Ref::value(p) {
            let &o = def(b, r).filter(|o| o.op == Op::Offset)?;
            inside &= b.fact(r.0).flags & INSIDE != 0;
            k = k.wrapping_add(o.c as i32 as i64 as u64);
            match known(b, o.b) {
                Some(n) => k = k.wrapping_add(n << o.aux),
                None if o.a == base && o.b == Ref::value(i) => {
                    // Counted from where the loop begins.
                    d = d.wrapping_sub(if plant(121) { 0 } else { start });
                    s = Some(o.aux);
                    break;
                }
                None => return None,
            }
            r = o.a;
        }
        let s = match s.or(scale) {
            Some(s) => s,
            None if (d, k) == (0, 0) => continue,
            None => (0..4).find(|s| d << s == k)?,
        };
        if *scale.get_or_insert(s) != s || d << s != k && !plant(120) {
            return None;
        }
    }
    let scale = scale?;
    let c = 0u64.wrapping_sub(start << scale) as i64;
    Some(Twin { p, i, base, scale, c: i32::try_from(c).ok()? as u32, inside })
}

/// Does some loop step a pointer and a counter side by side? The walk makes one of them, but only if it sees the loop in this shape.
pub fn paired(b: &Body) -> bool {
    let steps = |p: u32, r: Ref, op: Op| def(b, r).is_some_and(|d| d.op == op && d.a == Ref::value(p) && known(b, d.b).is_some());
    let mut found = false;
    for (k, q) in b.blocks.iter().enumerate() {
        b.edges(&b.insts[q.end as usize - 1], |to, args, before, _| {
            if to as usize <= k && before == 0 {
                let of = |op| (b.blocks[to as usize].start..).zip(args).any(|(p, &a)| steps(p, Ref(a), op));
                found |= of(Op::Offset) && of(Op::Add);
            }
        });
    }
    found
}

/// Ways to a block that only jumps on lead to where it jumps.
fn forward(b: &mut Body) -> bool {
    let n = b.blocks.len();
    // By block: the last of the blocks that only jump, from here on.
    let mut via: Vec<u32> = vec![];
    for k in (1..n).rev() {
        let q = b.blocks[k];
        let i = b.insts[q.start as usize];
        if q.landing != 0 || q.params != 0 || i.op != Op::Jump {
            continue;
        }
        let to = b.list(i.c)[0] as usize;
        // Loops keep their only jump back.
        if to > k {
            if via.is_empty() {
                via.resize(n, NO);
            }
            via[k] = if via[to] == NO { k as u32 } else { via[to] };
        }
    }
    if via.is_empty() {
        return false;
    }
    let mut new = vec![];
    for k in 0..n {
        let v = b.blocks[k].end as usize - 1;
        let i = b.insts[v];
        let mut any = false;
        if !i.op.has_list() || via[k] != NO && i.op == Op::Jump {
            continue;
        }
        b.edges(&i, |to, _, _, _| any |= via[to as usize] != NO);
        if !any {
            continue;
        }
        new.clear();
        let l = b.list(i.c);
        let mut at = 0;
        if i.op == Op::Invoke {
            at = 1 + l[0] as usize;
            new.extend_from_slice(&l[..at]);
        }
        let first = new.len();
        while at < l.len() {
            if i.op == Op::Switch && new.len() > first {
                new.push(l[at]);
                at += 1;
            }
            let edge = &l[at..at + 2 + l[at + 1] as usize];
            at += edge.len();
            match via[edge[0] as usize] {
                NO => new.extend_from_slice(edge),
                e => new.extend_from_slice(b.list(b.insts[b.blocks[e as usize].start as usize].c)),
            }
        }
        if i.op == Op::Branch && new.len() == 2 * (2 + new[1] as usize) && new[..new.len() / 2] == new[new.len() / 2..] {
            new.truncate(new.len() / 2);
            b.insts[v] = Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: NONE, b: NONE, c: 0 };
        }
        b.insts[v].c = b.add_list(&new);
    }
    true
}

/// Blocks that only jump are left out, and the others stand in order again.
pub fn close(b: &mut Body, out: &mut Body) {
    if forward(b) {
        crate::thread::settle(b, out, true);
    }
}

/// Values of `ty` for which a comparison with `y` is `is`: the first one and how many more follow. The numbers form a circle.
fn arc(c: Cond, y: u64, ty: Ty, is: bool) -> Option<(u64, u64)> {
    let all = low(ty.bytes());
    let top = all / 2 + 1;
    let y = y & all;
    let not = |(from, more): (u64, u64)| (more != all).then(|| (from.wrapping_add(more).wrapping_add(1) & all, all - 1 - more));
    let below = |from: u64, count: u64| (count != 0).then(|| (from, count - 1));
    let yes = match c {
        Cond::Eq | Cond::Ne => (y, 0),
        Cond::ULt | Cond::UGe => below(0, y)?,
        Cond::ULe | Cond::UGt => (0, y),
        Cond::SLt | Cond::SGe => below(top, y.wrapping_sub(top) & all)?,
        Cond::SLe | Cond::SGt => (top, y.wrapping_sub(top) & all),
        _ => return None,
    };
    if is == matches!(c, Cond::Eq | Cond::ULt | Cond::ULe | Cond::SLt | Cond::SLe) { Some(yes) } else { not(yes) }
}
/// Two tests of one value with constants, one behind the other and with a common way out, are one test for a range.
fn ranges(b: &mut Body) {
    // Ways into every block and uses of every value, counted when the first pair is found.
    let mut count: Option<(Vec<u32>, Vec<u32>)> = None;
    let see = |uses: &mut Vec<u32>, r: Ref| {
        if r != NONE && let Kind::Value(v) = r.kind() {
            uses[v as usize] += 1;
        }
    };
    for k in 0..b.blocks.len() {
        let end = b.blocks[k].end as usize - 1;
        let test = |b: &Body, end: usize, start: usize| {
            let i = b.insts[end];
            if i.op != Op::Branch || end == start || i.a.0 != end as u32 - 1 {
                return None;
            }
            let c = b.insts[end - 1];
            (c.op == Op::Cmp && !c.ty.is_float() && c.ty.bytes() <= 8).then_some((c, known(b, c.b).filter(|_| c.ty != Ty::Ptr)))
        };
        if let Some((c, y)) = test(b, end, (b.blocks[k].start + b.blocks[k].params as u32) as usize) {
            let l = b.list(b.insts[end].c);
            let half = 2 + l[1] as usize;
            let (yes, no) = l.split_at(half);
            let mut found = None;
            let mut pair = None;
            for (n, (to, other)) in [(yes, no), (no, yes)].into_iter().enumerate() {
                let q = b.blocks[to[0] as usize];
                if to[1] != 0 || q.landing != 0 || q.end - q.start != 2 || to[0] == other[0] || to[0] as usize == k {
                    continue;
                }
                let e = q.end as usize - 1;
                let Some((d, z)) = test(b, e, q.start as usize) else { continue };
                if d.ty != c.ty || (d.a, d.b) != (c.b, c.a) && (d.a != c.a || y.is_none() && d.b != c.b) {
                    continue;
                }
                let m = b.list(b.insts[e].c);
                let (yes, no) = m.split_at(2 + m[1] as usize);
                // The way out is the same, so the other one is taken if neither test takes it.
                let (far, is) = if yes == other { (no, false) } else if no == other { (yes, true) } else { continue };
                if far == other {
                    continue;
                }
                let (Some(y), Some(z)) = (y, z) else {
                    // Two values that nobody knows: one comparison may say what both together do.
                    let mut p = None;
                    let (Some(first), Some(second)) = (order(b, Ref::value(end as u32 - 1), &mut p, 1), order(b, Ref::value(e as u32 - 1), &mut p, 1)) else { continue };
                    let both = [0, 1, 2].map(|k| (first[k] == 1) == (n == 0) && ((second[k] == 1) == is || plant(110)));
                    let Some(i) = p.and_then(|p| one_of(&p, both)) else { continue };
                    pair = Some((i, e, [far, other].concat()));
                    break;
                };
                let (Some((a, more)), Some((from, then))) = (arc(Cond::ALL[c.aux as usize], y, c.ty, n == 0), arc(Cond::ALL[d.aux as usize], z, c.ty, is)) else { continue };
                let all = low(c.ty.bytes());
                // Both pieces as seen from the start of the first. What they share must be one piece.
                let from = from.wrapping_sub(a) & all;
                let last = from.wrapping_add(then) & all;
                let around = last < from;
                let (first, last) = match from <= more {
                    true if !around => (from, last.min(more)),
                    false if around => (0, last.min(more)),
                    _ => continue,
                };
                found = Some((to[0], e, first.wrapping_add(a) & all, last - first, far.to_vec(), other.to_vec()));
                break;
            }
            if found.is_none() && pair.is_none() {
                continue;
            }
            let (ways, uses) = count.get_or_insert_with(|| {
                let (mut ways, mut uses) = (vec![0; b.blocks.len()], vec![0; b.insts.len()]);
                for q in &b.blocks {
                    b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| ways[to as usize] += 1);
                }
                for i in &b.insts {
                    let [x, y, z] = i.op.operands();
                    if x {
                        see(&mut uses, i.a);
                    }
                    if y {
                        see(&mut uses, i.b);
                    }
                    if z {
                        see(&mut uses, Ref(i.c));
                    }
                    if i.op.has_list() {
                        let l = b.list(i.c);
                        b.list_operands(i, |k| see(&mut uses, Ref(l[k])));
                    }
                }
                (ways, uses)
            });
            if let Some((i, e, l)) = pair {
                // Nor may anything else need the second one: the way there may pass it by now.
                if uses[end - 1] == 1 && (uses[e - 1] == 1 || crate::tidy::plant(185)) {
                    // Its edge is there twice from here on.
                    if !crate::tidy::plant(186) {
                        ways[l[0] as usize] += 1;
                        l[2..][..l[1] as usize].iter().for_each(|&a| see(uses, Ref(a)));
                    }
                    b.insts[end - 1] = i;
                    b.insts[end].c = b.add_list(&l);
                }
                continue;
            }
            let Some((to, e, from, more, far, other)) = found else { continue };
            if ways[to as usize] != 1 || uses[end - 1] != 1 || uses[e - 1] != 1 {
                continue;
            }
            // The four instructions there are become: subtract, jump, compare, branch.
            let (minus, more) = {
                let mut o = Out { place: 0, body: b };
                (o.int(from.wrapping_neg(), c.ty.bytes()), o.int(if crate::tidy::plant(37) { more + 1 } else { more }, c.ty.bytes()))
            };
            let l = b.add_list(&[to, 0]);
            b.insts[end - 1] = Inst { op: Op::Add, ty: c.ty, aux: 0, a: c.a, b: minus, c: 0 };
            b.insts[end] = Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: NONE, b: NONE, c: l };
            b.insts[e - 1] = Inst { op: Op::Cmp, ty: c.ty, aux: Cond::ULe as u16, a: Ref::value(end as u32 - 1), b: more, c: 0 };
            let l = b.add_list(&[far, other].concat());
            b.insts[e].c = l;
            for v in [end - 1, e - 1] {
                if let Some(f) = b.fact_of.get_mut(v) {
                    *f = 0;
                }
            }
        }
    }
}

/// Whether nothing can come along this edge: the block is marked so, or reads or writes at null before it does anything else.
/// `unwrap_unchecked` of an iterator's `Option<&T>` looks like that.
fn ends_there(b: &Body, edge: &[u32]) -> bool {
    const LOOK: usize = 16;
    let q = &b.blocks[edge[0] as usize];
    let args = &edge[2..][..edge[1] as usize];
    let null = |r: Ref| {
        let mut r = r;
        if let Kind::Value(v) = r.kind() {
            if v >= q.start && v < q.start + args.len() as u32 {
                r = Ref(args[(v - q.start) as usize]);
            }
            if let Some(d) = def(b, r).filter(|d| d.op == Op::Bits) {
                r = d.a;
            }
        }
        known(b, r) == Some(0)
    };
    for i in b.insts[q.start as usize + q.params as usize..q.end as usize].iter().take(LOOK) {
        if i.op == Op::Never || matches!(i.op, Op::Load | Op::Store) && i.aux & Mem::VOLATILE == 0 && (i.c as i32 as u32) < 4096 && null(i.a) {
            return true;
        }
        if i.op.acts() && i.op != Op::Store {
            return false;
        }
    }
    false
}

/// Whether every step on the way from `r` back to `to` stays inside its object.
fn inside(b: &Body, mut r: Ref, to: Ref) -> bool {
    while r != to {
        let Kind::Value(v) = r.kind() else { return false };
        let i = &b.insts[v as usize];
        if i.op != Op::Offset || b.fact(v).flags & INSIDE == 0 {
            return false;
        }
        r = i.a;
    }
    true
}

/// A branch or switch on a constant becomes a jump.
pub fn straight(b: &mut Body, v: usize) {
    let i = b.insts[v];
    if !matches!(i.op, Op::Branch | Op::Switch) {
        return;
    }
    let Some(x) = known(b, i.a) else { return };
    let l = b.list(i.c);
    let edge = |k: usize| k..k + 2 + l[k + 1] as usize;
    let mut take = edge(0);
    if i.op == Op::Branch {
        // The first edge is for true.
        if x & 0xff == 0 {
            take = edge(take.end);
        }
    } else {
        let mask = low(i.ty.bytes());
        let mut k = take.end;
        while k < l.len() {
            let e = edge(k + 1);
            if known(b, Ref(l[k])).unwrap() & mask == x & mask {
                take = e;
                break;
            }
            k = e.end;
        }
    }
    let l: Vec<u32> = l[take].to_vec();
    let c = b.add_list(&l);
    b.insts[v] = Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: NONE, b: NONE, c };
}

fn reset<T: Clone>(v: &mut Vec<T>, n: usize, x: T) {
    v.clear();
    v.resize(n, x);
}
fn plain(i: &Inst) -> bool {
    i.aux & (Mem::ORDER | Mem::VOLATILE) == 0
}

/// Facts carried through both paths keep their order. Independent writes can establish them in any order.
fn intersect<T, K: PartialEq>(here: &mut Vec<T>, other: &[T], key: impl Fn(&T) -> K) {
    if other.is_empty() {
        here.clear();
        return;
    }
    let mut next = 0;
    here.retain(|m| {
        let want = key(m);
        let same = |o: &T| key(o) == want;
        let (before, rest) = other.split_at(next);
        if let Some(n) = rest.iter().position(same) {
            next += n + 1;
            true
        } else {
            before.iter().any(same)
        }
    });
}

impl Walk {
    pub fn run(&mut self, b: &mut Body, out: &mut Body) {
        self.once(b, out);
        for _ in 0..3 {
            if !self.again {
                break;
            }
            crate::check_late("walk", b);
            self.once(b, out);
        }
    }
    fn once(&mut self, b: &mut Body, out: &mut Body) {
        self.again = false;
        forward(b);
        ranges(b);
        self.real.run(b);
        for q in 0..b.blocks.len() {
            straight(b, b.blocks[q].end as usize - 1);
        }
        crate::thread::settle(b, out, false);
        self.scan(b);
        self.touch.read(b);
        self.wrote_read = false;
        self.copy(b, out);
        self.finish(b, out);
        std::mem::swap(b, out);
        if self.odd {
            // Branches that were decided on the way are still there.
            for q in 0..b.blocks.len() {
                straight(b, b.blocks[q].end as usize - 1);
            }
            crate::thread::settle(b, out, true);
        }
    }

    /// Ways in, dominators, what is needed.
    fn scan(&mut self, b: &Body) {
        let n = b.blocks.len();
        reset(&mut self.ways, n, 0);
        reset(&mut self.header, n, false);
        self.loops = false;
        reset(&mut self.last, n, 0);
        reset(&mut self.latch, n, NO);
        reset(&mut self.idom, n, NO);
        reset(&mut self.depth, n, 0);
        reset(&mut self.size, n, 1);
        reset(&mut self.number, n, 0);
        reset(&mut self.only, b.insts.len(), NONE);
        self.idom[0] = 0;
        let mut odd = false;
        for k in 0..n as u32 {
            if self.idom[k as usize] == NO {
                continue;
            }
            if k > 0 {
                self.depth[k as usize] = self.depth[self.idom[k as usize] as usize] + 1;
            }
            let i = &b.insts[b.blocks[k as usize].end as usize - 1];
            b.edges(i, |to, _, _, _| {
                self.ways[to as usize] += 1;
                if to <= k {
                    self.loops = true;
                    self.header[to as usize] = true;
                    self.last[to as usize] = k;
                    self.latch[to as usize] = if self.latch[to as usize] == NO { k } else { MANY };
                    let mut d = k;
                    while d > to {
                        d = self.idom[d as usize];
                    }
                    odd |= d != to;
                    return;
                }
                let have = self.idom[to as usize];
                self.idom[to as usize] = if have == NO {
                    k
                } else {
                    let (mut x, mut y) = (have, k);
                    while x != y {
                        if x > y {
                            x = self.idom[x as usize];
                        } else {
                            y = self.idom[y as usize];
                        }
                    }
                    x
                };
            });
        }
        self.odd = odd;
        // The body of an inner loop may stand behind the last jump back of the outer one.
        for h in (0..n).rev().filter(|&h| self.header[h]) {
            let mut k = h;
            while k <= self.last[h] as usize && !plant(1) {
                self.last[h] = self.last[h].max(self.last[k]);
                k += 1;
            }
        }
        if odd {
            // Two ways into one loop: nothing is known across blocks.
            self.header.fill(true);
        }
        for k in (1..n).rev() {
            if self.idom[k] != NO {
                self.size[self.idom[k] as usize] += self.size[k];
            }
        }
        // Numbers so that everything below a block follows it directly.
        self.stack.clear();
        self.stack.resize(n, 1);
        for k in 1..n {
            if self.idom[k] != NO {
                let up = self.idom[k] as usize;
                self.number[k] = self.number[up] + self.stack[up];
                self.stack[up] += self.size[k];
            }
        }
        if odd {
            // Every block stands alone.
            self.size.fill(1);
        }
        if self.loops && !odd {
            self.find_only(b);
        }
        self.find_twins(b);
        self.find_read(b);
        for (read, c) in self.read.iter_mut().zip(&self.copied) {
            // Its loads read the constant data, so the slot goes.
            *read &= !matches!(c, Copied::From(..));
        }
        self.find_tests(b);
        reset(&mut self.needed, b.insts.len(), false);
        reset(&mut self.slot_value, b.slots.len(), NO);
        for v in (0..b.insts.len()).rev() {
            let i = &b.insts[v];
            if !self.needed[v] {
                if !(i.op.acts() || i.op == Op::Load && !plain(i)) || self.is_lost(i) {
                    continue;
                }
                self.needed[v] = true;
            }
            if i.op == Op::SlotAddr {
                self.slot_value[i.c as usize] = v as u32;
            }
            let [x, y, z] = i.op.operands();
            let mut mark = |r: Ref| {
                if r.0 < 1 << 30 {
                    self.needed[r.0 as usize] = true;
                }
            };
            if x && i.op != Op::Watch {
                mark(i.a);
            }
            if y {
                mark(i.b);
            }
            if z {
                mark(Ref(i.c));
            }
            if i.op.has_list() {
                let l = b.list(i.c);
                b.list_operands(i, |k| mark(Ref(l[k])));
            }
        }
    }
    /// Slots that somebody may read; writes to the others do nothing.
    fn find_read(&mut self, b: &Body) {
        reset(&mut self.leads, b.insts.len(), NO);
        reset(&mut self.read, b.slots.len(), false);
        reset(&mut self.copied, b.slots.len(), Copied::Nothing);
        reset(&mut self.steps, b.insts.len(), 0);
        if b.slots.is_empty() {
            return;
        }
        for (v, i) in b.insts.iter().enumerate() {
            let slot = |r: Ref| if r.0 < 1 << 30 { self.leads[r.0 as usize] } else { NO };
            let [x, y, z] = i.op.operands();
            let mut see = |s: u32| {
                if s != NO {
                    self.read[s as usize] = true;
                    if !(matches!(i.op, Op::Load | Op::Copy) && plain(i)) {
                        self.copied[s as usize] = Copied::Other;
                    }
                }
            };
            let only_writes = match i.op {
                Op::Offset | Op::Watch => true,
                Op::Store | Op::Set | Op::Copy => plain(i),
                _ => false,
            };
            if x && !only_writes {
                see(slot(i.a));
            }
            if y {
                see(slot(i.b));
            }
            if z {
                see(slot(Ref(i.c)));
            }
            if i.op.has_list() {
                let l = b.list(i.c);
                b.list_operands(i, |k| see(slot(Ref(l[k]))));
            }
            let to = slot(i.a);
            if x && to != NO && !matches!(i.op, Op::Offset | Op::Load) {
                let new = match i.op {
                    Op::Copy if plain(i) => self.source(b, i),
                    _ => Copied::Other,
                };
                let c = &mut self.copied[to as usize];
                *c = if *c == Copied::Nothing || *c == new || crate::tidy::plant(17) { new } else { Copied::Other };
            }
            if i.op == Op::Offset && known(b, i.b).is_none() {
                // Nobody may copy to such an address.
                self.steps[v] = i64::MIN;
            } else if i.op == Op::Offset && i.a.0 < 1 << 30 && self.steps[i.a.0 as usize] != i64::MIN {
                self.steps[v] = self.steps[i.a.0 as usize].wrapping_add((known(b, i.b).unwrap() << i.aux) as i64).wrapping_add(i.c as i32 as i64);
            } else if i.op == Op::Offset {
                self.steps[v] = i64::MIN;
            }
            self.leads[v] = match i.op {
                Op::SlotAddr => i.c,
                Op::Offset => slot(i.a),
                _ => NO,
            };
        }
    }
    /// What a copy into a slot brings, if it is constant.
    fn source(&self, b: &Body, i: &Inst) -> Copied {
        let (mut r, mut at) = (i.b, self.steps[i.a.0 as usize]);
        if at == i64::MIN {
            return Copied::Other;
        }
        at = -at;
        loop {
            match r.kind() {
                Kind::Sym(s) => {
                    let Some(((size, align), slot)) = self.data.size(b.syms[s as usize]).zip(b.slots.get(self.leads[i.a.0 as usize] as usize)) else { return Copied::Other };
                    let fits = matches!(slot.align, Const::Bits(a) if a <= align && at.rem_euclid(a as i64) == 0);
                    return if fits && at.unsigned_abs() < size && i32::try_from(at).is_ok() { Copied::From(s, at) } else { Copied::Other };
                }
                Kind::Value(v) if b.insts[v as usize].op == Op::Offset && known(b, b.insts[v as usize].b) == Some(0) => {
                    at += b.insts[v as usize].c as i32 as i64;
                    r = b.insts[v as usize].a;
                }
                _ => return Copied::Other,
            }
        }
    }
    fn find_tests(&mut self, b: &Body) {
        self.tests.clear();
        if !b.syms.iter().any(|&s| self.data.is_compare(s)) {
            return;
        }
        for (v, i) in b.insts.iter().enumerate().filter(|x| x.1.op == Op::Call) {
            if let Kind::Sym(s) = i.a.kind()
                && i.a != NONE
                && self.data.is_compare(b.syms[s as usize])
                && known(b, Ref(b.list(i.c)[2])).is_some_and(|n| n <= COMPARED)
            {
                self.tests.push((v as u32, true));
            }
        }
        if self.tests.is_empty() {
            return;
        }
        let tests = &mut self.tests;
        let mut used = |r: Ref| {
            if let Ok(k) = tests.binary_search_by_key(&r.0, |t| t.0) {
                tests[k].1 = false;
            }
        };
        for i in &b.insts {
            let [x, y, z] = i.op.operands();
            let zero = i.op == Op::Cmp && matches!(Cond::ALL[i.aux as usize], Cond::Eq | Cond::Ne) && known(b, i.b) == Some(0);
            if x && !zero {
                used(i.a);
            }
            if y {
                used(i.b);
            }
            if z {
                used(Ref(i.c));
            }
            if i.op.has_list() {
                let l = b.list(i.c);
                b.list_operands(i, |k| used(Ref(l[k])));
            }
        }
    }
    fn is_lost(&self, i: &Inst) -> bool {
        let s = match i.op {
            Op::Store | Op::Set | Op::Copy if i.a.0 < 1 << 30 => self.leads[i.a.0 as usize],
            Op::Live | Op::Dead => i.c,
            _ => NO,
        };
        s != NO && !self.read[s as usize]
    }
    /// Does block `a` stand on every way to block `k`?
    fn over(&self, a: u32, k: u32) -> bool {
        let x = self.number[k as usize].wrapping_sub(self.number[a as usize]);
        a == k || x < self.size[a as usize]
    }

    fn copy(&mut self, b: &Body, out: &mut Body) {
        let n = b.blocks.len();
        out.clear();
        out.needs = b.needs;
        out.types.extend_from_slice(&b.types);
        out.facts.extend_from_slice(&b.facts);
        for (s, n) in self.seen.iter_mut().zip([b.consts.len(), b.syms.len(), b.slots.len(), b.sigs.len()]) {
            reset(s, n, NO);
        }
        self.sig(b, out, 0);
        reset(&mut self.map, b.insts.len(), NONE);
        reset(&mut self.done, n, false);
        reset(&mut self.to, n, NO);
        reset(&mut self.dropped, b.insts.len(), false);
        reset(&mut self.into, n, NO);
        self.saved_at.resize(n, (0, 0));
        self.edges.clear();
        self.pool.clear();
        self.ends.clear();
        self.is.clear();
        self.some.clear();
        self.told.clear();
        self.spans.clear();
        self.block_of.clear();
        self.saved.clear();
        self.saved_wide.clear();
        self.wide_at.resize(n, (0, 0));
        let size = (b.insts.len() * 2).next_power_of_two();
        reset(&mut self.table, size, (0, NO));
        for k in 0..n {
            if self.done[k] {
                continue;
            }
            if k > 0 && self.into[k] == NO {
                self.forget(b, k);
                continue;
            }
            self.block(b, k, out);
        }
    }
    /// Nothing goes to block `k` any more, so nothing comes from it.
    fn forget(&mut self, b: &Body, k: usize) {
        if self.idom[k] == NO {
            return;
        }
        let ways = &mut self.ways;
        b.edges(&b.insts[b.blocks[k].end as usize - 1], |to, _, _, _| ways[to as usize] -= 1);
    }

    fn block(&mut self, b: &Body, k: usize, out: &mut Body) {
        let q = b.blocks[k];
        self.to[k] = out.begin(q.cold != 0, false);
        out.blocks.last_mut().unwrap().landing = q.landing;
        let first = q.start as usize;
        let params = q.params as usize;
        let mut one = None;
        if k == 0 || self.header[k] {
            for p in first..first + params {
                let only = self.only[p];
                if k > 0 && only != NONE && only != Ref::value(p as u32) || self.twins.iter().any(|t| t.p == p as u32) {
                    self.dropped[p] = true;
                }
            }
        } else {
            let e = self.edges[self.into[k] as usize];
            if e.next == NO && self.ways[k] == 1 || plant(3) {
                one = Some(self.into[k] as usize);
            }
            // What all ways in agree on.
            for j in e.before as usize..params {
                let x = self.pool[e.args.0 as usize + j - e.before as usize];
                let mut at = e.next;
                let mut same = x != NONE;
                while at != NO && same {
                    let f = &self.edges[at as usize];
                    same = j >= f.before as usize && self.pool[f.args.0 as usize + j - f.before as usize] == x;
                    at = f.next;
                }
                if same {
                    self.dropped[first + j] = true;
                    self.map[first + j] = x;
                }
            }
        }
        if k == 0 || self.odd {
            self.memory.clear();
            self.wide.clear();
        } else {
            let e = self.edges[self.into[k] as usize];
            // Edges are prepended. If the last block copied leads here, its facts are still live.
            if self.to[e.from as usize] + 1 != self.to[k] {
                let (from, to) = self.saved_at[e.from as usize];
                self.memory.clear();
                self.memory.extend_from_slice(&self.saved[from as usize..to as usize]);
                let (from, to) = self.wide_at[e.from as usize];
                self.wide.clear();
                self.wide.extend_from_slice(&self.saved_wide[from as usize..to as usize]);
            }
            let mut prev = e.from;
            let mut at = e.next;
            while at != NO && (!self.memory.is_empty() || !self.wide.is_empty()) {
                let f = &self.edges[at as usize];
                at = f.next;
                if f.from == prev {
                    continue;
                }
                prev = f.from;
                let (from, to) = self.saved_at[f.from as usize];
                let other = &self.saved[from as usize..to as usize];
                intersect(&mut self.memory, other, |m| (m.at, m.offset, m.ty, m.value));
                let (from, to) = self.wide_at[f.from as usize];
                let other = &self.saved_wide[from as usize..to as usize];
                intersect(&mut self.wide, other, |w| (w.at, w.offset, w.old.size, w.byte, w.from, w.from_offset));
            }
            if self.header[k] {
                // What no round changes. All blocks of the loop stand between the first and `last`.
                for q in &b.blocks[k..=self.last[k] as usize] {
                    if self.memory.is_empty() && self.wide.is_empty() || plant(2) {
                        break;
                    }
                    (q.start + q.params as u32..q.end).filter(|&v| matches!(&b.insts[v as usize], i if i.op.acts() || i.op == Op::Load && !plain(i))).for_each(|v| self.disturb(&b.insts[v as usize], v));
                }
            }
        }
        for v in first..first + params {
            if !self.dropped[v] {
                let new = self.push(b, v, b.insts[v], out, k as u32);
                self.map[v] = new;
                if k > 0 && !self.header[k] && b.insts[v].ty.is_int() {
                    self.bound(new, v - first, b.insts[v].ty, out, k);
                }
                if k > 0 && !self.header[k] && b.insts[v].ty == Ty::Ptr && self.all_some(v - first, out, k) {
                    self.some[new.0 as usize] = k as u32;
                }
            }
        }
        // Constants among them become values after the parameters that stay.
        for v in first..first + params {
            if self.dropped[v] {
                let t = self.twins.iter().find(|t| t.p == v as u32).copied();
                if let Some(t) = t.filter(|_| self.header[k]) {
                    let base = self.take(b, t.base, out, k as u32);
                    let a = Out { body: out, place: b.place[v] }.address(base);
                    let r = out.push(Inst { op: Op::Offset, ty: Ty::Ptr, aux: t.scale, a, b: self.map[t.i as usize], c: t.c }, b.place[v]);
                    if t.inside {
                        out.know(r.0, Fact { flags: INSIDE, ..Fact::default() });
                    }
                    self.grow(out, k as u32);
                    self.map[v] = r;
                    self.again = true;
                    continue;
                }
                let mut x = if self.header[k] { self.take(b, self.only[v], out, k as u32) } else { self.map[v] };
                if b.insts[v].ty == Ty::Ptr {
                    x = Out { body: out, place: b.place[v] }.address(x);
                    self.grow(out, k as u32);
                }
                self.map[v] = x;
            }
        }
        if let Some(e) = one {
            self.learn(e, out, k as u32);
        }
        if self.header[k] && k > 0 && !self.odd && self.latch[k] < MANY {
            self.every_round(b, k, out);
        }
        let mut at = k;
        loop {
            let q = b.blocks[at];
            self.done[at] = true;
            let end = q.end as usize - 1;
            for v in q.start as usize + q.params as usize..end {
                self.step(b, v, out, k as u32);
            }
            match self.end(b, end, out, k as u32) {
                Some(t) => at = t,
                None => break,
            }
        }
        out.end();
    }

    /// Parameters that only ever get one value besides themselves, also if it goes round through other parameters. Those of loops start
    /// with what comes in at the top, and the answer holds once a round over the body leaves them as they were. Source: optimistic value
    /// numbering (Alpern, Wegman, Zadeck 1988), here for parameters alone.
    fn find_only(&mut self, b: &Body) {
        const ROUNDS: u32 = 6;
        let is_param = |v: u32| b.insts[v as usize].op == Op::Param;
        reset(&mut self.guess, b.insts.len(), NONE);
        for round in 0..=ROUNDS {
            if round == ROUNDS {
                // Without an end in sight nothing is taken for granted.
                self.guess.iter_mut().enumerate().for_each(|(v, g)| *g = Ref::value(v as u32));
            }
            reset(&mut self.only, b.insts.len(), NONE);
            for k in (0..b.blocks.len()).filter(|&k| self.idom[k] != NO) {
                let q = b.blocks[k];
                if k == 0 {
                    (q.start..q.start + q.params as u32).for_each(|p| self.only[p as usize] = Ref::value(p));
                }
                if self.header[k] {
                    for p in q.start as usize..q.start as usize + q.params as usize {
                        // What came in at the top stays known until the block has been read, for the first round.
                        if self.guess[p] == NONE {
                            self.guess[p] = self.only[p];
                        }
                    }
                }
                let (only, guess) = (&mut self.only, &self.guess);
                b.edges(&b.insts[q.end as usize - 1], |to, args, before, _| {
                    let first = b.blocks[to as usize].start + before;
                    for (p, &a) in (first..).zip(args) {
                        let mut a = Ref(a);
                        if let Kind::Value(v) = a.kind()
                            && a != NONE
                            && is_param(v)
                        {
                            a = if guess[v as usize] != NONE { guess[v as usize] } else { only[v as usize] };
                        }
                        let have = &mut only[p as usize];
                        if a != Ref::value(p) && *have != a {
                            *have = if *have == NONE { a } else { Ref::value(p) };
                        }
                    }
                    for p in b.blocks[to as usize].start..first {
                        only[p as usize] = Ref::value(p);
                    }
                });
            }
            let mut same = true;
            for k in (0..b.blocks.len()).filter(|&k| self.header[k] && self.idom[k] != NO) {
                let q = b.blocks[k];
                for p in q.start as usize..q.start as usize + q.params as usize {
                    same &= self.guess[p] == self.only[p];
                    self.guess[p] = self.only[p];
                }
            }
            if same || round == ROUNDS {
                break;
            }
        }
    }

    fn find_twins(&mut self, b: &Body) {
        self.twins.clear();
        self.rounds.clear();
        if self.odd || !self.loops {
            return;
        }
        let kinds = |k: usize| {
            let q = b.blocks[k];
            let of = |ty| b.insts[q.start as usize..][..q.params as usize].iter().any(|i| i.ty == ty);
            of(Ty::Ptr) && of(Ty::I64)
        };
        for k in (0..b.blocks.len()).filter(|&k| self.idom[k] != NO) {
            let i = &b.insts[b.blocks[k].end as usize - 1];
            b.edges(i, |to, args, before, _| {
                if self.header[to as usize] && before == 0 && kinds(to as usize) {
                    let at = args.as_ptr() as usize - b.lists.as_ptr() as usize;
                    self.rounds.push((to, to as usize <= k, (at / 4) as u32));
                }
            });
        }
        self.rounds.sort_unstable();
        let mut ways = vec![];
        for r in self.rounds.chunk_by(|x, y| x.0 == y.0) {
            let q = b.blocks[r[0].0 as usize];
            if r[0].0 == 0 || r.len() != self.ways[r[0].0 as usize] as usize {
                continue;
            }
            ways.clear();
            ways.extend(r.iter().map(|r| (r.1, &b.lists[r.2 as usize..][..q.params as usize])));
            let all = q.start..q.start + q.params as u32;
            for p in all.clone().filter(|&p| b.insts[p as usize].ty == Ty::Ptr && self.only[p as usize] == Ref::value(p)) {
                let mut counters = all.clone().filter(|&i| b.insts[i as usize].ty == Ty::I64 && self.only[i as usize] == Ref::value(i));
                if let Some(t) = counters.find_map(|i| twin(b, &ways, q.start, p, i)) {
                    self.twins.push(t);
                }
            }
        }
    }

    /// The new parameter is one of the values that its ways bring, so it is no greater than the greatest of them.
    fn bound(&mut self, new: Ref, j: usize, ty: Ty, out: &Body, k: usize) {
        let mut u = (u64::MAX, 0);
        let mut at = self.into[k];
        while at != NO && u.1 < low(ty.bytes()) {
            let e = &self.edges[at as usize];
            if j < e.before as usize {
                return;
            }
            let x = self.pool[e.args.0 as usize + j - e.before as usize];
            let least = known(out, x).map_or(0, |v| v & low(ty.bytes()));
            u = (u.0.min(least), if plant(115) && u.1 > 0 { u.1 } else { u.1.max(crate::fold::most(out, x, ty, 4)) });
            at = e.next;
        }
        if at == NO && (u.0 > 0 || u.1 < low(ty.bytes())) {
            self.spans.set(new, crate::span::Span { u, ..crate::span::Span::all(ty) }, ty, k as u32);
        }
    }

    /// What must hold for another round, and holds at the start as well, holds in all of the loop: `i < n` behind `while i < n`, also if
    /// the test stands at the end. Source: our own, by induction over the rounds.
    fn every_round(&mut self, b: &Body, k: usize, out: &mut Body) {
        let latch = self.latch[k] as usize;
        let q = b.blocks[k];
        let end = &b.insts[b.blocks[latch].end as usize - 1];
        let (mut brings, mut n) = ((0, 0), 0);
        b.edges(end, |to, args, before, _| {
            if to as usize == k && before == 0 {
                n += 1;
                let at = (args.as_ptr() as usize - b.lists.as_ptr() as usize) / 4;
                brings = (at, at + args.len());
            }
        });
        if n != 1 || brings.1 - brings.0 != q.params as usize {
            return;
        }
        // Branches that every round has passed when it jumps back.
        let (mut below, mut to) = (latch, k);
        for _ in 0..8 {
            let i = &b.insts[b.blocks[below].end as usize - 1];
            if i.op == Op::Branch {
                let (mut nth, mut side, mut hits) = (0, 0, 0);
                b.edges(i, |t, _, _, _| {
                    if t as usize == to {
                        (side, hits) = (nth, hits + 1);
                    }
                    nth += 1;
                });
                if hits == 1 && let Some(d) = def(b, i.a).filter(|d| d.op == Op::Cmp && d.ty.is_int() && d.ty.bytes() <= 8) {
                    let c = Cond::ALL[d.aux as usize];
                    self.round(b, k, brings, if side == 0 { c } else { not(c) }, *d, out);
                }
            }
            if below == k || self.ways[below] != 1 {
                break;
            }
            to = below;
            below = self.idom[below] as usize;
        }
    }
    fn round(&mut self, b: &Body, k: usize, brings: (usize, usize), c: Cond, d: Inst, out: &mut Body) {
        let first = b.blocks[k].start as usize;
        // For a side of the comparison: the parameters that get it, or itself if it comes from above the loop.
        let sides = |r: Ref| {
            let over = !matches!(r.kind(), Kind::Value(v) if v as usize >= first);
            let get = (0..brings.1 - brings.0).filter(move |&j| Ref(b.lists[brings.0 + j]) == r).map(Some);
            get.chain(over.then_some(None))
        };
        for x in sides(d.a) {
            for y in sides(d.b) {
                if x.is_none() && y.is_none() || self.told.len() >= 64 || [x, y].iter().any(|s| s.is_some_and(|j| self.dropped[first + j])) {
                    continue;
                }
                let [p, q] = [(x, d.a), (y, d.b)].map(|(s, r)| if let Some(j) = s { self.map[first + j] } else { self.take(b, r, out, k as u32) });
                let mut at = self.into[k];
                let mut fine = at != NO;
                while at != NO && fine {
                    let e = self.edges[at as usize];
                    let [p, q] = [(x, p), (y, q)].map(|(s, r)| s.map_or(r, |j| self.pool[e.args.0 as usize + j]));
                    fine = plant(160) || self.comes(e, at, Inst { op: Op::Cmp, ty: d.ty, aux: c as u16, a: p, b: q, c: 0 }, out);
                    at = e.next;
                }
                if fine {
                    let i = Inst { op: Op::Cmp, ty: d.ty, aux: c as u16, a: p, b: q, c: 0 };
                    self.told.push((i, k as u32));
                    let mut spans = std::mem::take(&mut self.spans);
                    spans.learn(out, &i, c, k as u32, &|a| self.over(a, k as u32));
                    self.spans = spans;
                }
            }
        }
    }
    /// Whether comparison `i` holds on this edge.
    fn comes(&mut self, e: Edge, at: u32, i: Inst, out: &mut Body) -> bool {
        let n = out.insts.len();
        let r = fold(&mut Out { body: out, place: 0 }, i);
        let made = out.insts.len() > n;
        // This is another block, so whatever that made cannot stand here.
        out.insts.truncate(n);
        out.place.truncate(n);
        out.fact_of.truncate(n);
        let i = match r {
            Fold::Same(r) => return known(out, r) == Some(1),
            Fold::Keep(i) if !made && i.op == Op::Cmp => i,
            _ => return false,
        };
        let end = &self.ends[self.to[e.from as usize] as usize];
        let last = out.insts[end.inst as usize];
        if last.op == Op::Branch && let Some(d) = def(out, last.a).filter(|d| d.op == Op::Cmp && (d.ty, d.a, d.b) == (i.ty, i.a, i.b)) {
            let (have, want) = (Cond::ALL[d.aux as usize], Cond::ALL[i.aux as usize]);
            if (if at == end.edges.0 { have } else { not(have) }) == want {
                return true;
            }
        }
        self.compared(&i, out, e.from) == Some(true) || self.spans.decide(out, &i, &|a| self.over(a, e.from)) == Some(true)
    }

    /// No way into block `k` brings null for parameter `j`.
    fn all_some(&self, j: usize, out: &Body, k: usize) -> bool {
        let mut at = self.into[k];
        while at != NO {
            let e = &self.edges[at as usize];
            if j < e.before as usize {
                return false;
            }
            let x = self.pool[e.args.0 as usize + j - e.before as usize];
            let Kind::Value(v) = x.kind() else { return false };
            let some = self.some[v as usize];
            if !(some != NO && self.over(some, e.from) || plant(129) || crate::fold::there(out, x)) {
                return false;
            }
            at = e.next;
        }
        true
    }

    /// The branch that is the only way into block `k` has told something.
    fn learn(&mut self, e: usize, out: &Body, k: u32) {
        let edge = self.edges[e];
        let end = &self.ends[self.to[edge.from as usize] as usize];
        debug_assert!(end.edges.0 <= e as u32 && (e as u32) < end.edges.1);
        let i = out.insts[end.inst as usize];
        match i.op {
            Op::Branch => self.truth(out, i.a, e as u32 == end.edges.0, k, 4),
            Op::Switch if edge.case != NONE => {
                if let (Kind::Value(v), Some(x)) = (i.a.kind(), known(out, edge.case)) {
                    self.is[v as usize] = (k, x);
                }
            }
            _ => {}
        }
    }
    fn truth(&mut self, out: &Body, r: Ref, is: bool, k: u32, deep: u32) {
        let Kind::Value(v) = r.kind() else { return };
        // A truth value is an I8.
        if out.insts[v as usize].result() != Ty::I8 {
            return;
        }
        if !is || crate::fold::bit(out, r) {
            self.is[v as usize] = (k, is as u64);
        }
        if deep == 0 {
            return;
        }
        let i = out.insts[v as usize];
        if i.op == Op::Cmp && !i.ty.is_float() {
            let c = Cond::ALL[i.aux as usize];
            let mut spans = std::mem::take(&mut self.spans);
            spans.learn(out, &i, if is { c } else { not(c) }, k, &|a| self.over(a, k));
            self.spans = spans;
        }
        match i.op {
            Op::Cmp if !i.ty.is_float() && (i.aux == Cond::Eq as u16) == is && matches!(Cond::ALL[i.aux as usize], Cond::Eq | Cond::Ne) => {
                if let (Kind::Value(x), Some(c)) = (i.a.kind(), known(out, i.b)) {
                    self.is[x as usize] = (k, c);
                }
            }
            Op::Cmp if i.ty == Ty::Ptr && (i.aux == Cond::Ne as u16) == is && matches!(Cond::ALL[i.aux as usize], Cond::Eq | Cond::Ne) => {
                if let (Kind::Value(x), Some(0)) = (i.a.kind(), known(out, i.b)) {
                    self.some[x as usize] = k;
                }
            }
            Op::Xor if known(out, i.b) == Some(1) => self.truth(out, i.a, !is, k, deep - 1),
            Op::And if is => {
                if known(out, i.b).is_none() && crate::fold::bit(out, i.a) && crate::fold::bit(out, i.b) {
                    self.truth(out, i.a, true, k, deep - 1);
                    self.truth(out, i.b, true, k, deep - 1);
                }
            }
            Op::Or if !is => {
                if known(out, i.b).is_none() {
                    self.truth(out, i.a, false, k, deep - 1);
                    self.truth(out, i.b, false, k, deep - 1);
                }
            }
            _ => {}
        }
    }

    /// Tables beside the new instructions are as long as these.
    fn grow(&mut self, out: &Body, k: u32) {
        self.is.resize(out.insts.len(), (NO, 0));
        self.some.resize(out.insts.len(), NO);
        self.block_of.resize(out.insts.len(), k);
    }
    fn push(&mut self, b: &Body, v: usize, i: Inst, out: &mut Body, k: u32) -> Ref {
        let new = out.push(i, b.place[v]);
        if let Some(&f) = b.fact_of.get(v)
            && f != 0
        {
            out.fact_of.resize(new.0 as usize, 0);
            out.fact_of.push(f);
        }
        self.grow(out, k);
        new
    }

    /// An operand of the old body in the new one.
    fn take(&mut self, b: &Body, r: Ref, out: &mut Body, k: u32) -> Ref {
        if r == NONE {
            crate::LOST.set(true);
            return r;
        }
        match r.kind() {
            Kind::Value(v) => {
                let new = self.map[v as usize];
                if new == NONE {
                    crate::LOST.set(true);
                }
                self.now(new, out, k)
            }
            Kind::Const(c) => {
                let to = &mut self.seen[0][c as usize];
                if *to == NO {
                    *to = out.constant(b.consts[c as usize]).0;
                }
                Ref(*to)
            }
            Kind::Sym(s) => {
                let to = &mut self.seen[1][s as usize];
                if *to == NO {
                    *to = out.sym(b.syms[s as usize]).0;
                }
                Ref(*to)
            }
            Kind::Int(_) => r,
        }
    }
    /// A new value, or the constant that it is here.
    fn now(&self, r: Ref, out: &mut Body, k: u32) -> Ref {
        if let Kind::Value(v) = r.kind()
            && r != NONE
            && let Some(&(at, x)) = self.is.get(v as usize)
            && at != NO
            && self.over(at, k)
        {
            let n = out.insts[v as usize].result().bytes();
            return Out { body: out, place: 0 }.int(x, n);
        }
        r
    }
    fn sig(&mut self, b: &Body, out: &mut Body, s: u32) -> Ref {
        let to = &mut self.seen[3][s as usize];
        if *to == NO {
            let g = &b.sigs[s as usize];
            *to = out.add_sig(g.conv, g.flags, b.sig_args(g), b.sig_results(g)).0;
        }
        Ref(*to)
    }

    /// Finds an equal instruction that stands above, or puts `i` into the table under the number it will get.
    fn find(&mut self, i: &Inst, out: &Body, k: u32, add: bool) -> Option<u32> {
        let mut h = (i.op as u64) << 56 ^ (i.ty as u64) << 48 ^ (i.aux as u64) << 32 ^ i.a.0 as u64;
        h = h.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ ((i.b.0 as u64) << 32 | i.c as u64);
        h = h.wrapping_mul(0xd6e8_feb8_6659_fd93);
        h ^= h >> 32;
        let mask = self.table.len() - 1;
        let (tag, mut at) = (h as u32 | 1, (h >> 7) as usize & mask);
        loop {
            let (t, v) = self.table[at];
            if v == NO {
                if add {
                    self.table[at] = (tag, out.insts.len() as u32);
                }
                return None;
            }
            if t == tag && out.insts[v as usize] == *i {
                if self.over(self.block_of[v as usize], k) {
                    return Some(v);
                }
                if add {
                    self.table[at].1 = out.insts.len() as u32;
                }
                return None;
            }
            at = (at + 1) & mask;
        }
    }

    fn address(&mut self, i: &mut Inst, place: u32, out: &mut Body, k: u32) {
        i.a = Out { body: out, place }.address(i.a);
        self.grow(out, k);
    }

    fn step(&mut self, b: &Body, v: usize, out: &mut Body, k: u32) {
        let mut i = b.insts[v];
        let place = b.place[v];
        let is_second = i.op == Op::Second;
        let second = self.second.take();
        if !self.needed[v] {
            return;
        }
        if i.op == Op::Same {
            self.map[v] = self.take(b, i.a, out, k);
            return;
        }
        if is_second && let Some(r) = second {
            self.map[v] = r;
            return;
        }
        if i.op == Op::SlotAddr && let Copied::From(s, at) = self.copied[i.c as usize] {
            let mut r = self.take(b, Ref::sym(s), out, k);
            if at != 0 {
                r = Out { body: out, place }.push(Op::Offset, Ty::Ptr, 0, r, Ref::int(0).unwrap(), at as i32 as u32);
                self.grow(out, k);
            }
            self.map[v] = r;
            self.again = true;
            return;
        }
        let mut old = i;
        let [x, y, z] = i.op.operands();
        if x {
            let lost = crate::LOST.get();
            i.a = if is_second { Ref::value(self.maker.unwrap()) } else { self.take(b, i.a, out, k) };
            // Only a debugger's variable may lose its value.
            if i.op == Op::Watch {
                crate::LOST.set(lost);
            }
        }
        if y {
            i.b = self.take(b, i.b, out, k);
        }
        if z {
            i.c = self.take(b, Ref(i.c), out, k).0;
        }
        match i.op {
            Op::SlotAddr | Op::Live | Op::Dead => {
                let to = &mut self.seen[2][i.c as usize];
                if *to == NO {
                    *to = out.slots.len() as u32;
                    out.slots.push(b.slots[i.c as usize]);
                }
                i.c = *to;
            }
            Op::Call if self.tests.binary_search(&(v as u32, true)).is_ok() => {
                self.map[v] = self.differs(b, &old, place, out, k);
                return;
            }
            Op::Call => {
                i.b = self.sig(b, out, i.b.0 & 0x3fff_ffff);
                let l = b.list(old.c);
                let args: Vec<u32> = l.iter().map(|&a| self.take(b, Ref(a), out, k).0).collect();
                i.c = out.add_list(&args);
            }
            _ => {}
        }
        if matches!(i.op, Op::Load | Op::Store | Op::Copy | Op::Set | Op::Rmw | Op::CmpXchg | Op::Offset) {
            self.address(&mut i, place, out, k);
            if i.op == Op::Copy {
                i.b = Out { body: out, place }.address(i.b);
                self.grow(out, k);
            }
        }
        if matches!(i.op, Op::Load | Op::Store) {
            // Constant steps on the way to the address belong into the access.
            while let Some(d) = def(out, i.a)
                && d.op == Op::Offset
                && known(out, d.b) == Some(0)
                && let Some(c) = (d.c as i32).checked_add(i.c as i32)
            {
                (i.a, i.c) = (d.a, c as u32);
            }
        }
        if matches!(i.op, Op::Load | Op::Store | Op::Copy | Op::Set) && plain(&i) {
            self.touched(&i, out, k);
        }
        if i.op == Op::Load && plain(&i) {
            // From a copy: read where it came from.
            let (at, n) = (i.c as i32 as i64, i.ty.bytes() as u64);
            if let Some(w) = self.wide.iter().rev().find(|w| w.holds(i.a, at, n)).copied() {
                let by = at - w.offset;
                if w.byte != NONE {
                    if let Some(x) = known(out, w.byte) && i.ty.bytes() <= 8 {
                        let r = Out { body: out, place }.int((x & 0xff).wrapping_mul(0x0101_0101_0101_0101), i.ty.bytes());
                        self.map[v] = r;
                        return;
                    }
                } else if let (Ok(c), Ok(d)) = (i32::try_from(w.from_offset + by), i32::try_from(w.old_from.offset + by)) {
                    (i.a, i.c, i.aux) = (w.from, c as u32, i.aux & 0xff);
                    (old.a, old.c) = (w.old_from.at, d as u32);
                    self.again = true;
                }
            }
            if let Some(r) = self.constant(&i, place, out, k).or_else(|| self.load(&old, &i, place, out, k)) {
                self.map[v] = r;
                return;
            }
            if i.aux & Mem::CONSTANT != 0
                && let Some(w) = self.find(&i, out, k, true)
            {
                self.map[v] = self.now(Ref::value(w), out, k);
                return;
            }
            let new = self.push(b, v, i, out, k);
            self.map[v] = new;
            self.remember(&old, &i, new, i.aux & Mem::CONSTANT != 0);
            return;
        }
        if i.op.acts() || i.op == Op::Load {
            if i.op == Op::Store && plain(&i) {
                if i.ty.bytes() <= 8 && let Some(x) = known(out, i.b) {
                    i.b = Out { body: out, place }.int(x, i.ty.bytes());
                }
                let same = |m: &Content| (m.at, m.offset, m.ty, m.value) == (i.a, i.c as i32 as i64, i.ty, i.b);
                if self.memory.iter().any(same) {
                    return;
                }
            }
            if matches!(i.op, Op::Copy | Op::Set) && plain(&i) {
                self.wide_write(b, v, i, old, out, k);
                return;
            }
            self.disturb(&old, v as u32);
            let new = self.push(b, v, i, out, k);
            self.maker = Some(new.0);
            self.map[v] = new;
            if i.op == Op::Store && plain(&i) {
                self.remember(&old, &i, i.b, false);
            }
            return;
        }
        // Everything else only computes.
        if is_second {
            // Its maker may be an older one.
            let Kind::Value(m) = i.a.kind() else { unreachable!() };
            if out.insts.get(m as usize + 1).is_some_and(|s| s.op == Op::Second) {
                self.map[v] = self.now(Ref::value(m + 1), out, k);
                return;
            }
            let new = self.push(b, v, i, out, k);
            self.map[v] = new;
            return;
        }
        let base = i.a;
        let two = i.op.has_second() && self.needed.get(v + 1) == Some(&true) && b.insts[v + 1].op == Op::Second;
        // Nobody asks whether it overflowed, as with the step of `enumerate`.
        if !two && let Some(op) = match i.op { Op::AddO => Some(Op::Add), Op::SubO => Some(Op::Sub), Op::MulO => Some(Op::Mul), _ => None } {
            (i.op, i.aux) = (op, 0);
        }
        let was = i;
        let r = match fold(&mut Out { body: out, place }, i) {
            Fold::Same(r) => {
                if let Kind::Value(m) = r.kind() {
                    self.maker = Some(m);
                }
                self.grow(out, k);
                self.map[v] = self.now(r, out, k);
                return;
            }
            Fold::Pair(r, s) => {
                self.map[v] = self.now(r, out, k);
                self.second = Some(s);
                return;
            }
            Fold::Keep(i) => i,
        };
        i = r;
        self.grow(out, k);
        if i.op == Op::Offset {
            // Folding may have led to a constant or to another address.
            self.address(&mut i, place, out, k);
        }
        if i.op == Op::Cmp && !i.ty.is_float() && let Some(x) = self.compared(&i, out, k) {
            self.map[v] = Ref::int(x as i64).unwrap();
            return;
        }
        let over = |a: u32| self.over(a, k);
        if i.op == Op::Cmp && !i.ty.is_float() && let Some(x) = self.spans.decide(out, &i, &over) {
            self.map[v] = Ref::int(x as i64).unwrap();
            return;
        }
        if matches!(i.op, Op::Ctz | Op::Clz) && i.aux == 0 && self.spans.not_zero(out, i.a, i.ty, &over) {
            i.aux = 1;
        }
        if matches!(i.op, Op::AddO | Op::SubO | Op::MulO) && i.ty.is_int() && self.spans.fits(out, &i, &over) {
            let op = match i.op { Op::AddO => Op::Add, Op::SubO => Op::Sub, _ => Op::Mul };
            let r = self.make(Inst { op, aux: 0, ..i }, place, out, k);
            self.map[v] = self.now(r, out, k);
            self.second = Some(Ref::int(0).unwrap());
            return;
        }
        if let Some(w) = self.find(&i, out, k, true) {
            if !two || out.insts.get(w as usize + 1).is_some_and(|s| s.op == Op::Second) {
                self.map[v] = self.now(Ref::value(w), out, k);
                self.maker = Some(w);
                return;
            }
        }
        let new = self.push(b, v, i, out, k);
        let f = out.fact(new.0);
        if f.flags & AHEAD != 0 && (i.a != was.a || i.op == Op::Offset && (i.b, i.aux, i.c) != (was.b, was.aux, was.c)) && !plant(122) {
            // It was said of the operands that stood here.
            out.know(new.0, Fact { flags: f.flags & !AHEAD, ..f });
        }
        if i.op == Op::Offset && i.a != base && !plant(42) {
            // Two steps became one, which promises only what both did.
            let f = out.fact(new.0);
            if f.flags & INSIDE != 0 && !inside(out, base, i.a) {
                out.know(new.0, Fact { flags: f.flags & !INSIDE, ..f });
            }
        }
        self.maker = Some(new.0);
        self.map[v] = new;
    }

    /// Reading or writing at null, or a few bytes behind it, has no meaning in Rust, so the pointer is none from here on.
    fn touched(&mut self, i: &Inst, out: &Body, k: u32) {
        let some = !matches!(i.op, Op::Copy | Op::Set) || known(out, Ref(i.c)).is_some_and(|n| n > 0);
        let near = matches!(i.op, Op::Copy | Op::Set) || i.c < 4096;
        for r in [i.a, if i.op == Op::Copy { i.b } else { NONE }] {
            if let Kind::Value(v) = r.kind()
                && r != NONE
                && some
                && near
            {
                let at = self.some[v as usize];
                if at == NO || !self.over(at, k) {
                    self.some[v as usize] = k;
                }
            }
        }
    }

    /// What earlier branches say about a comparison.
    fn compared(&mut self, i: &Inst, out: &Body, k: u32) -> Option<bool> {
        let c = Cond::ALL[i.aux as usize];
        if i.ty == Ty::Ptr && matches!(c, Cond::Eq | Cond::Ne) && known(out, i.b) == Some(0) && let Kind::Value(v) = i.a.kind() {
            let at = self.some[v as usize];
            if at != NO && (self.over(at, k) || plant(128)) {
                return Some(c == Cond::Ne);
            }
        }
        let mut ask = |c: Cond, a: Ref, b: Ref, swap: bool| -> Option<bool> {
            let (c, a, b) = if swap { (swapped(c), b, a) } else { (c, a, b) };
            let i = Inst { aux: c as u16, a, b, ..*i };
            if self.told.iter().any(|t| t.0 == i && self.over(t.1, k)) {
                return Some(true);
            }
            let v = self.find(&i, out, k, false)?;
            let (at, x) = self.is[v as usize];
            (at != NO && self.over(at, k)).then_some(x != 0)
        };
        let both = known(out, i.b).is_none();
        for swap in [false, true] {
            if swap && !both {
                break;
            }
            if swap && let Some(x) = ask(c, i.a, i.b, true) {
                return Some(x);
            }
            if let Some(x) = ask(not(c), i.a, i.b, swap) {
                return Some(!x);
            }
            // Less leaves out equal and more.
            let (strict, holds) = match c {
                Cond::ULe | Cond::ULt | Cond::UGe | Cond::UGt | Cond::SLe | Cond::SLt | Cond::SGe | Cond::SGt => {
                    let less = match c {
                        Cond::ULe | Cond::ULt => Cond::ULt,
                        Cond::UGe | Cond::UGt => Cond::UGt,
                        Cond::SLe | Cond::SLt => Cond::SLt,
                        _ => Cond::SGt,
                    };
                    if c == less {
                        // More is known, so less does not hold.
                        (swapped(less), false)
                    } else {
                        (less, true)
                    }
                }
                Cond::Eq | Cond::Ne => {
                    if ask(Cond::ULt, i.a, i.b, swap) == Some(true) || ask(Cond::UGt, i.a, i.b, swap) == Some(true) {
                        return Some(c == Cond::Ne);
                    }
                    continue;
                }
                _ => continue,
            };
            if ask(strict, i.a, i.b, swap) == Some(true) {
                return Some(holds);
            }
        }
        None
    }

    /// Constant steps from another address.
    fn start(&self, out: &Body, mut r: Ref) -> (Ref, i64) {
        let mut at = 0i64;
        while let Some(d) = def(out, r)
            && d.op == Op::Offset
            && known(out, d.b) == Some(0)
        {
            at += d.c as i32 as i64;
            r = d.a;
        }
        (r, at)
    }
    fn wide_write(&mut self, b: &Body, v: usize, mut i: Inst, old: Inst, out: &mut Body, k: u32) {
        let place = b.place[v];
        let n = known(out, Ref(i.c)).filter(|&n| n > 0 && n < 1 << 40);
        let (to, to_at) = self.start(out, i.a);
        let there = Place { at: old.a, offset: 0, size: n.unwrap_or(0) };
        if i.op == Op::Copy && let Some(n @ (1 | 2 | 4 | 8)) = n && let Ok(c) = i32::try_from(to_at) {
            // Somebody has just loaded or stored what is copied: that value is written, and nothing is read again.
            let (from, at) = self.start(out, i.b);
            let at = if plant(30) { at + 1 } else { at };
            let there = self.memory.iter().rev().find(|m| (m.at, m.offset, m.ty.bytes() as u64) == (from, at, n)).map(|m| (m.value, m.ty));
            let there = there.or_else(|| {
                [Ty::I8, Ty::I16, Ty::I32, Ty::I64, Ty::Ptr].into_iter().filter(|t| t.bytes() as u64 == n).find_map(|ty| {
                    let load = Inst { op: Op::Load, ty, aux: 0, a: from, b: NONE, c: i32::try_from(at).ok()? as u32 };
                    Some((self.constant(&load, place, out, k)?, ty))
                })
            });
            let there = there.or_else(|| {
                [Ty::I8, Ty::I16, Ty::I32, Ty::I64, Ty::Ptr].into_iter().filter(|t| t.bytes() as u64 == n).find_map(|t| Some((self.either(from, at, t, place, out, k)?, t)))
            });
            if let Some((value, ty)) = there {
                let value = self.now(value, out, k);
                let new = Inst { op: Op::Store, ty, aux: i.aux & 0xf << Mem::ALIGN, a: to, b: value, c: c as u32 };
                if self.memory.iter().any(|m| (m.at, m.offset, m.ty, m.value) == (to, to_at, new.ty, value)) {
                    return;
                }
                self.disturb(&old, v as u32);
                self.push(b, v, new, out, k);
                self.remember(&Inst { a: old.a, c: 0, ..new }, &new, value, false);
                return;
            }
        }
        if i.op == Op::Copy && let Some(n @ 1..=64) = n && self.pieces(b, v, &i, &old, n as i64, out, k) {
            return;
        }
        let mut entry = None;
        if let Some(n) = n {
            let mut w = Wide { old: there, at: to, offset: to_at, byte: NONE, old_from: Place { at: old.b, offset: 0, size: n }, from: NONE, from_offset: 0, align: i.aux >> Mem::ALIGN_FROM };
            if i.op == Op::Copy {
                (w.from, w.from_offset) = self.start(out, i.b);
                let fits = |f: &Wide| f.holds(w.from, w.from_offset, n) && i32::try_from(f.from_offset + w.from_offset - f.offset).is_ok();
                if let Some(f) = self.wide.iter().rev().find(|f| fits(f)).copied() {
                    let by = w.from_offset - f.offset;
                    self.again = true;
                    if f.byte != NONE {
                        (i.op, i.b, i.aux) = (Op::Set, f.byte, i.aux & 0xf << Mem::ALIGN);
                    } else {
                        w.from = f.from;
                        w.from_offset = f.from_offset + by;
                        w.old_from = Place { at: f.old_from.at, offset: f.old_from.offset + by, size: n };
                        w.align = if by == 0 { f.align } else { 0 };
                        if (w.from, w.from_offset) == (to, to_at) {
                            // Back to where it came from.
                            return;
                        }
                        i.b = w.from;
                        if w.from_offset != 0 {
                            i.b = Out { body: out, place }.push(Op::Offset, Ty::Ptr, 0, w.from, Ref::int(0).unwrap(), w.from_offset as i32 as u32);
                            self.grow(out, k);
                        }
                        i.aux = i.aux & 0xfff | w.align << Mem::ALIGN_FROM;
                        if self.touch.may(there, w.old_from) {
                            i.aux |= Mem::OVERLAP;
                        }
                    }
                }
            }
            if i.op == Op::Set {
                (w.byte, w.from, w.from_offset) = (i.b, NONE, 0);
            }
            if i.op == Op::Set || !self.touch.may(there, w.old_from) {
                entry = Some(w);
            }
        }
        self.disturb(&old, v as u32);
        self.map[v] = self.push(b, v, i, out, k);
        if let Some(w) = entry {
            if self.wide.len() == MEMORY {
                self.wide.remove(0);
            }
            self.wide.push(w);
        }
    }

    /// A copy out of a slot whose bytes are all known, or were never written: each value goes where it is wanted. Reading back what was
    /// just written in other pieces makes the processor wait.
    fn pieces(&mut self, b: &Body, v: usize, i: &Inst, old: &Inst, n: i64, out: &mut Body, k: u32) -> bool {
        let Some(slot) = self.touch.slot(old.b).filter(|&s| self.touch.slot(old.a) != Some(s)) else { return false };
        let (from, at) = self.start(out, i.b);
        let (to, to_at) = self.start(out, i.a);
        // Something else may be known to hold the same by now; what is asked below is asked of the slot.
        if !plant(171) && !def(out, from).is_some_and(|d| d.op == Op::SlotAddr && d.c == slot) {
            return false;
        }
        let mut have: Vec<(i64, Ty, Ref)> = vec![];
        for m in self.memory.iter().rev().filter(|m| m.at == from) {
            let (x, y) = (m.offset - at, m.offset - at + m.ty.bytes() as i64);
            if x >= 0 && y <= n && have.iter().all(|h| y <= h.0 || h.0 + h.1.bytes() as i64 <= x) {
                have.push((x, m.ty, m.value));
            }
        }
        if have.is_empty() || have.len() > 8 || i32::try_from(to_at + n).is_err() || i32::try_from(to_at).is_err() {
            return false;
        }
        have.sort_unstable_by_key(|h| h.0);
        if have.iter().map(|h| h.1.bytes() as i64).sum::<i64>() < n && !plant(163) {
            if !self.wrote_read {
                self.find_wrote(b);
            }
            let mut end = 0;
            for (x, y) in have.iter().map(|h| (h.0, h.0 + h.1.bytes() as i64)).chain([(n, n)]) {
                let first = self.wrote.partition_point(|w| w.0 < slot);
                if end < x && self.wrote[first..].iter().take_while(|w| w.0 == slot).any(|w| w.1 < at + x && at + end < w.2) {
                    return false;
                }
                end = y;
            }
        }
        self.disturb(old, v as u32);
        let align = i.aux >> Mem::ALIGN & 0xf;
        for (x, ty, value) in have {
            let value = self.now(value, out, k);
            let align = align.min((to_at + x).trailing_zeros().min(15) as u16);
            let new = Inst { op: Op::Store, ty, aux: align << Mem::ALIGN, a: to, b: value, c: (to_at + x) as i32 as u32 };
            self.push(b, v, new, out, k);
            self.remember(&Inst { a: old.a, c: x as u32, ..new }, &new, value, false);
        }
        self.again = true;
        true
    }
    /// Where something writes into slots. One that somebody else may write is written everywhere.
    fn find_wrote(&mut self, b: &Body) {
        self.wrote_read = true;
        self.wrote.clear();
        for s in (0..b.slots.len() as u32).filter(|&s| self.touch.out(s) & 2 != 0) {
            self.wrote.push((s, i64::MIN, i64::MAX));
        }
        for (v, i) in b.insts.iter().enumerate() {
            let (touch, wrote) = (&self.touch, &mut self.wrote);
            places(i, |p, writes| {
                if writes && let Some(s) = touch.slot(p.at) {
                    let at = touch.steps(p.at).filter(|_| p.size > 0);
                    wrote.push(at.map_or((s, i64::MIN, i64::MAX), |at| (s, at + p.offset, at + p.offset + p.size as i64)));
                }
            });
            if matches!(i.op, Op::Call | Op::Invoke) {
                wrote.extend(touch.given(v as u32).filter(|g| g.1 & 2 != 0).map(|g| (g.0, i64::MIN, i64::MAX)));
            }
        }
        self.wrote.sort_unstable();
    }

    /// An instruction that only computes, simplified.
    fn make(&mut self, i: Inst, place: u32, out: &mut Body, k: u32) -> Ref {
        let r = match fold(&mut Out { body: out, place }, i) {
            Fold::Same(r) => r,
            Fold::Keep(i) => out.push(i, place),
            Fold::Pair(..) => unreachable!(),
        };
        self.grow(out, k);
        r
    }
    /// Not 0 if the two pieces of memory of a `memcmp` differ.
    fn differs(&mut self, b: &Body, old: &Inst, place: u32, out: &mut Body, k: u32) -> Ref {
        let l = [0, 1, 2].map(|n| Ref(b.list(old.c)[n]));
        let n = known(b, l[2]).unwrap() as u32;
        if n == 0 {
            return Ref::int(0).unwrap();
        }
        let ty = [Ty::I8, Ty::I16, Ty::I32, Ty::I64][n.ilog2().min(3) as usize];
        let size = ty.bytes();
        let inst = |op, ty, aux, a, b, c| Inst { op, ty, aux, a, b, c };
        let sides = [0, 1].map(|s| {
            let a = self.take(b, l[s], out, k);
            let a = Out { body: out, place }.address(a);
            self.grow(out, k);
            self.start(out, a)
        });
        let mut all = NONE;
        let mut at = 0;
        while at < n && !(crate::tidy::plant(15) && at > 0 && at + size > n) {
            // The last piece may cover bytes of the one before.
            let from = at.min(n - size);
            let [x, y] = [0, 1].map(|s| {
                let (a, more) = sides[s];
                let old = inst(Op::Load, ty, 0, l[s], NONE, from);
                let (a, c) = match i32::try_from(more + from as i64) {
                    Ok(c) => (a, c as u32),
                    Err(_) => (self.take(b, l[s], out, k), from),
                };
                self.fetch(&old, inst(Op::Load, ty, 0, a, NONE, c), place, out, k)
            });
            if n == size {
                all = self.make(inst(Op::Cmp, ty, Cond::Ne as u16, x, y, 0), place, out, k);
                return self.make(inst(Op::ZExt, Ty::I32, 0, all, NONE, Ty::I8 as u32), place, out, k);
            }
            let d = self.make(inst(Op::Xor, ty, 0, x, y, 0), place, out, k);
            all = if all == NONE { d } else { self.make(inst(Op::Or, ty, 0, all, d, 0), place, out, k) };
            at += size;
        }
        let all = self.make(inst(Op::Cmp, ty, Cond::Ne as u16, all, Ref::int(0).unwrap(), 0), place, out, k);
        self.make(inst(Op::ZExt, Ty::I32, 0, all, NONE, Ty::I8 as u32), place, out, k)
    }
    /// What a load finds, or the load.
    fn fetch(&mut self, old: &Inst, i: Inst, place: u32, out: &mut Body, k: u32) -> Ref {
        if let Some(r) = self.constant(&i, place, out, k).or_else(|| self.load(old, &i, place, out, k)) {
            return r;
        }
        let new = out.push(i, place);
        self.grow(out, k);
        self.remember(old, &i, new, false);
        new
    }
    /// A load from data that never changes.
    fn constant(&mut self, i: &Inst, place: u32, out: &mut Body, k: u32) -> Option<Ref> {
        let Kind::Sym(s) = i.a.kind() else { return None };
        let r = match self.data.read(out.syms[s as usize], i.c as i32 as i64, i.ty)? {
            crate::data::Found::Number(x) => Out { body: out, place }.int(x, i.ty.bytes()),
            crate::data::Found::Address(g, add) => {
                let r = out.sym(Sym::Global(g as u64));
                if add == 0 { r } else { out.push(Inst { op: Op::Offset, ty: Ty::Ptr, aux: 0, a: r, b: Ref::int(0).unwrap(), c: add as u32 }, place) }
            }
        };
        self.grow(out, k);
        Some(r)
    }

    /// The value that a load would find.
    fn load(&mut self, old: &Inst, i: &Inst, place: u32, out: &mut Body, k: u32) -> Option<Ref> {
        let _ = old;
        let at = i.c as i32 as i64;
        let n = i.ty.bytes();
        let Some(&m) = self.memory.iter().rev().find(|m| m.at == i.a && m.offset <= at && at + n as i64 <= m.offset + m.ty.bytes() as i64) else {
            return self.either(i.a, at, i.ty, place, out, k);
        };
        let r = if m.ty == i.ty {
            m.value
        } else if m.ty.bytes() > 8 || i.ty.bytes() > 8 {
            return None;
        } else if m.ty.bytes() == n {
            Out { body: out, place }.view(m.value, m.ty, i.ty)
        } else {
            let mut o = Out { body: out, place };
            let w = o.widen(m.value, m.ty);
            let w = o.shr(w, 8 * (at - m.offset) as u32);
            o.narrow(w, i.ty)
        };
        self.grow(out, k);
        let r = match known(out, r) {
            Some(x) => Out { body: out, place }.int(x, n),
            None => r,
        };
        Some(self.now(r, out, k))
    }
    /// What stands at one of two places, if both are known: the one of the two values. A merge compares two elements and then takes the
    /// address of one of them.
    fn either(&mut self, at: Ref, offset: i64, ty: Ty, place: u32, out: &mut Body, k: u32) -> Option<Ref> {
        let &d = def(out, at).filter(|d| d.op == Op::Select)?;
        let find = |r: Ref| {
            let (s, by) = self.start(out, r);
            self.memory.iter().rev().find(|m| (m.at, m.offset, m.ty) == (s, by + offset, ty)).map(|m| m.value)
        };
        if !ty.is_int() && ty != Ty::Ptr {
            return None;
        }
        let (mut x, mut y) = (find(d.b)?, find(Ref(d.c))?);
        if plant(117) {
            std::mem::swap(&mut x, &mut y);
        }
        let r = self.make(Inst { op: Op::Select, ty, aux: 0, a: d.a, b: x, c: y.0 }, place, out, k);
        Some(self.now(r, out, k))
    }
    fn remember(&mut self, old: &Inst, i: &Inst, value: Ref, constant: bool) {
        if self.memory.len() == MEMORY {
            self.memory.remove(0);
        }
        let place = Place { at: old.a, offset: old.c as i32 as i64, size: old.ty.bytes() as u64 };
        self.memory.push(Content { old: place, at: i.a, offset: i.c as i32 as i64, ty: i.ty, value, constant });
    }
    /// Forgets what the old instruction `v` may have changed.
    fn disturb(&mut self, i: &Inst, v: u32) {
        self.touch.now = v;
        let touch = &self.touch;
        let ordered = matches!(i.op, Op::Load | Op::Store) && i.aux & Mem::ORDER > order::RELAXED;
        let call = matches!(i.op, Op::Call | Op::Invoke);
        if call || ordered || matches!(i.op, Op::Fence | Op::Rmw | Op::CmpXchg) {
            let changed = |r: Ref| if call { touch.changes(v, r) } else { touch.exposed(r) };
            self.memory.retain(|m| m.constant || !changed(m.old.at));
            self.wide.retain(|w| !changed(w.old.at) && (w.byte != NONE || !changed(w.old_from.at)));
        }
        places(i, |p, writes| {
            if writes {
                self.memory.retain(|m| m.constant || !touch.may(p, m.old));
                self.wide.retain(|w| !touch.may(p, w.old) && (w.byte != NONE || !touch.may(p, w.old_from)));
            }
        });
        if matches!(i.op, Op::Live | Op::Dead) {
            let v = self.slot_value[i.c as usize];
            if v != NO {
                let p = Place { at: Ref::value(v), offset: 0, size: 0 };
                self.memory.retain(|m| m.constant || !touch.may(p, m.old));
                self.wide.retain(|w| !touch.may(p, w.old) && (w.byte != NONE || !touch.may(p, w.old_from)));
            }
        }
        self.touch.now = 0;
    }

    /// The end of a block. Returns the block that follows directly, if this is the only way to it.
    fn end(&mut self, b: &Body, v: usize, out: &mut Body, k: u32) -> Option<usize> {
        let old = b.insts[v];
        let mut i = old;
        self.second = None;
        let [x, y, _] = i.op.operands();
        if x {
            i.a = self.take(b, i.a, out, k);
        }
        if y {
            i.b = self.take(b, i.b, out, k);
        }
        let mut flip = false;
        if i.op == Op::Branch {
            // Truth values that are only turned or widened.
            while let Some(d) = def(out, i.a) {
                if d.op == Op::Xor && known(out, d.b) == Some(1) && crate::fold::bit(out, d.a) {
                    i.a = d.a;
                    flip = !flip;
                } else {
                    break;
                }
            }
            i.a = self.now(i.a, out, k);
        }
        let l = b.list_or_empty(&i);
        // A constant decides now.
        let mut decided = if matches!(i.op, Op::Branch | Op::Switch) && !self.odd { known(out, i.a) } else { None };
        let first = self.edges.len() as u32;
        let mut args = (self.pool.len() as u32, self.pool.len() as u32);
        let mut at = 0;
        if matches!(i.op, Op::Return | Op::Invoke) {
            let n = if i.op == Op::Invoke { (1, l[0] as usize) } else { (0, l.len()) };
            for &a in &l[n.0..n.0 + n.1] {
                let a = self.take(b, Ref(a), out, k);
                self.pool.push(a);
            }
            args.1 = self.pool.len() as u32;
            at = n.0 + n.1;
        }
        if i.op == Op::Invoke {
            i.b = self.sig(b, out, i.b.0 & 0x3fff_ffff);
            self.disturb(&old, v as u32);
        }
        let mut raw: Vec<(Ref, usize)> = vec![];
        if i.op != Op::Return {
            while at < l.len() {
                let mut case = NONE;
                if i.op == Op::Switch && !raw.is_empty() {
                    case = Ref(l[at]);
                    at += 1;
                }
                raw.push((case, at));
                at += 2 + l[at + 1] as usize;
            }
        }
        if flip {
            raw.swap(0, 1);
        }
        if i.op == Op::Branch && decided.is_none() && !self.odd {
            // A side that is never reached says what the condition is.
            let never = |n: usize| ends_there(b, &l[raw[n].1..]);
            let x = match (never(0), never(1)) {
                (true, _) => Some(false),
                (_, true) => Some(true),
                _ => None,
            };
            if let Some(x) = x {
                self.truth(out, i.a, x, k, 4);
                decided = Some(x as u64);
            }
        }
        if let Some(x) = decided {
            let keep = if i.op == Op::Branch {
                (x & 0xff == 0) as usize
            } else {
                let m = low(i.ty.bytes());
                raw.iter().position(|r| r.0 != NONE && known(b, r.0).unwrap() & m == x & m).unwrap_or(0)
            };
            for (n, r) in raw.iter().enumerate() {
                if n != keep {
                    self.ways[l[r.1] as usize] -= 1;
                }
            }
            raw = vec![(NONE, raw[keep].1)];
            i = Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: NONE, b: NONE, c: 0 };
        }
        if i.op == Op::Jump {
            let e = raw[0].1;
            let t = l[e] as usize;
            if self.ways[t] == 1 && !self.header[t] && t != k as usize {
                // The block goes on here.
                for j in 0..l[e + 1] as usize {
                    let p = b.blocks[t].start as usize + j;
                    let mut a = self.take(b, Ref(l[e + 2 + j]), out, k);
                    if b.insts[p].ty == Ty::Ptr {
                        a = Out { body: out, place: b.place[p] }.address(a);
                        self.grow(out, k);
                    }
                    self.map[p] = a;
                }
                return Some(t);
            }
        }
        let mut save = false;
        for (n, &(case, e)) in raw.iter().enumerate() {
            let t = l[e];
            save |= t > k + 1;
            let from = self.pool.len() as u32;
            for &a in &l[e + 2..][..l[e + 1] as usize] {
                let a = self.take(b, Ref(a), out, k);
                self.pool.push(a);
            }
            let before = if i.op != Op::Invoke { 0 } else if n == 0 { i.aux as u32 } else { 1 };
            let case = if case == NONE { NONE } else { self.take(b, case, out, k) };
            self.edges.push(Edge { to: t, case, from: k, args: (from, self.pool.len() as u32), before, next: self.into[t as usize] });
            self.into[t as usize] = self.edges.len() as u32 - 1;
        }
        // Earlier blocks are done and the next can use the live vectors directly.
        if save && !self.odd {
            let start = self.saved.len() as u32;
            self.saved.extend_from_slice(&self.memory);
            self.saved_at[k as usize] = (start, self.saved.len() as u32);
            let start = self.saved_wide.len() as u32;
            self.saved_wide.extend_from_slice(&self.wide);
            self.wide_at[k as usize] = (start, self.saved_wide.len() as u32);
        }
        let new = self.push(b, v, i, out, k);
        self.ends.push(End { inst: new.0, args, edges: (first, self.edges.len() as u32) });
        None
    }

    /// Writes the lists of all ends, now that every block has its number and it is known which parameters are gone.
    fn finish(&mut self, b: &Body, out: &mut Body) {
        for e in &self.ends {
            let op = out.insts[e.inst as usize].op;
            if !op.has_list() {
                continue;
            }
            let at = out.lists.len();
            out.lists.push(0);
            let args = &self.pool[e.args.0 as usize..e.args.1 as usize];
            if op == Op::Invoke {
                out.lists.push(args.len() as u32);
            }
            out.lists.extend(args.iter().map(|r| r.0));
            for f in &self.edges[e.edges.0 as usize..e.edges.1 as usize] {
                if f.case != NONE {
                    out.lists.push(f.case.0);
                }
                out.lists.push(self.to[f.to as usize]);
                let count = out.lists.len();
                out.lists.push(0);
                let p = (b.blocks[f.to as usize].start + f.before) as usize;
                for (j, a) in self.pool[f.args.0 as usize..f.args.1 as usize].iter().enumerate() {
                    if !self.dropped[p + j] {
                        out.lists.push(a.0);
                    }
                }
                out.lists[count] = (out.lists.len() - count - 1) as u32;
            }
            out.lists[at] = (out.lists.len() - at - 1) as u32;
            out.insts[e.inst as usize].c = at as u32;
        }
        if out.fact_of.is_empty() {
            out.facts.clear();
        } else {
            out.fact_of.resize(out.insts.len(), 0);
        }
    }
}

trait ListOr {
    fn list_or_empty(&self, i: &Inst) -> &[u32];
}
impl ListOr for Body {
    fn list_or_empty(&self, i: &Inst) -> &[u32] {
        if i.op.has_list() { self.list(i.c) } else { &[] }
    }
}

#[test]
fn repeated_edges_share_the_last_blocks_memory() {
    let mut b = form::text::read("sig rust 0 i64.plain.0.0 ptr.plain.0.0 -> i64.plain.0.0
block 0
  v0 = param.i64 0 _ _ 0 @0
  v1 = param.ptr 0 _ _ 1 @0
  v2 = set.none 0 v1 0 8 @0
  v3 = store.i64 0 v1 37 8 @0
  v4 = switch.i64 0 v0 _ [#1,#0,1,#1,#0,2,#1,#0] @0
block 1
  v5 = load.i64 0 v1 _ 0 @0
  v6 = load.i64 0 v1 _ 8 @0
  v7 = add.i64 0 v5 v6 0 @0
  v8 = ret.none 0 _ _ [v7] @0").unwrap();
    crate::verify(&b).unwrap();
    let mut walk = Walk::default();
    walk.run(&mut b, &mut Body::default());
    crate::verify(&b).unwrap();
    assert_eq!(b.list(b.insts.last().unwrap().c), &[Ref::int(37).unwrap().0]);
    assert!(walk.saved.is_empty() && walk.saved_wide.is_empty());
}

#[test]
fn intersection_keeps_the_first_paths_order_and_metadata() {
    let mut here = vec![(1, 0), (2, 1), (3, 2), (2, 3)];
    intersect(&mut here, &[(2, 4), (1, 5)], |m| m.0);
    assert_eq!(here, [(1, 0), (2, 1), (2, 3)]);
}
