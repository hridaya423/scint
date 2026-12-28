//! A branch around one or two cheap instructions becomes a `select`: both ways are computed and the condition picks. Runs after everything
//! else, because a branch is what the other passes learn from. What moves in front of the branch runs more often than before, so it must
//! not be able to fail or be seen, and it loses its facts. Source: our own; the idea is as old as conditional moves.
use crate::fold::{Fold, bit, def, fold};
use crate::tidy::{Out, known, plant};
use form::*;

const NONE: Ref = Ref::NONE;
/// Price of what one way may compute, and how many values may be chosen.
const MOST: u32 = 2;
const VALUES: usize = 2;
/// Instructions of a block that is looked at.
const LONG: u32 = 8;
/// The same for a loop that takes several elements at once, where a branch is what stands in the way.
const LANES: Limits = Limits { most: 16, values: 4, long: 24, lanes: true };
const USUAL: Limits = Limits { most: MOST, values: VALUES, long: LONG, lanes: false };
#[derive(Clone, Copy)]
struct Limits {
    most: u32,
    values: usize,
    long: u32,
    lanes: bool,
}

/// What one instruction costs when it runs for nothing. None: it must stay where it is.
fn price(b: &Body, i: &Inst, lanes: bool) -> Option<u32> {
    let whole = |t: Ty| t.is_int() || t == Ty::Ptr;
    Some(match i.op {
        Op::Add | Op::Sub | Op::And | Op::Or | Op::Xor | Op::Cmp if whole(i.ty) => 1,
        Op::Shl | Op::LShr | Op::AShr if i.ty.is_int() && known(b, i.b).is_some_and(|n| n & 0xff < i.ty.bytes() as u64 * 8) => 1,
        Op::ZExt | Op::SExt | Op::Trunc => 1,
        Op::Bits if whole(i.ty) && whole(i.from()) => 0,
        Op::Offset | Op::SlotAddr => 1,
        Op::Watch => 0,
        Op::Mul | Op::Select | Op::Cmp | Op::FAdd | Op::FSub | Op::FMul | Op::FNeg | Op::FExt | Op::FTrunc | Op::Bits if lanes && i.ty.bytes() <= 8 => 1,
        Op::Load if plant(21) => 1,
        _ => return None,
    })
}

struct Side<'a> {
    /// The block between the branch and the place where both ways meet, if there is one.
    arm: Option<u32>,
    to: u32,
    args: &'a [u32],
}
struct Pick<'a> {
    yes: Side<'a>,
    no: Side<'a>,
}

fn side<'a>(b: &'a Body, ways: &[u32], to: u32, args: &'a [u32], m: Limits) -> Option<Side<'a>> {
    let q = &b.blocks[to as usize];
    let last = &b.insts[q.end as usize - 1];
    if ways[to as usize] == 1 && last.op == Op::Jump && q.params == 0 && q.landing == 0 {
        if q.end - q.start > m.long {
            return None;
        }
        let mut sum = 0;
        for i in &b.insts[q.start as usize..q.end as usize - 1] {
            sum += price(b, i, m.lanes)?;
        }
        let l = b.list(last.c);
        return (sum <= m.most && q.cold == 0).then_some(Side { arm: Some(to), to: l[0], args: &l[2..] });
    }
    Some(Side { arm: None, to, args })
}

fn pick<'a>(b: &'a Body, ways: &[u32], k: u32, all: bool, m: Limits) -> Option<Pick<'a>> {
    let i = &b.insts[b.blocks[k as usize].end as usize - 1];
    if i.op != Op::Branch || known(b, i.a).is_some() {
        return None;
    }
    let l = b.list(i.c);
    let n = 2 + l[1] as usize;
    let yes = side(b, ways, l[0], &l[2..n], m)?;
    let no = side(b, ways, l[n], &l[n + 2..], m)?;
    // The ways must meet, and not in one of the two.
    if yes.to != no.to || yes.arm == Some(yes.to) || no.arm == Some(no.to) || b.blocks[yes.to as usize].landing != 0 {
        return None;
    }
    let q = &b.blocks[yes.to as usize];
    let mut values = 0;
    for (n, (x, y)) in yes.args.iter().zip(no.args).enumerate() {
        if x != y {
            let ty = b.insts[q.start as usize + n].ty;
            if !ty.is_int() && ty != Ty::Ptr && !(m.lanes && ty.bytes() <= 8) {
                return None;
            }
            values += 1;
        }
    }
    let p = Pick { yes, no };
    (values <= m.values && (all || open(b, i.a) || logic(b, i.a, &p) || pair(b, i.a, &p))).then_some(p)
}

/// Nobody can guess which of two values is the smaller one, so the processor cannot either. Whether a value is this or that constant (a
/// variant, an end, an error) is nearly always the same, and then a branch that is guessed right costs less than waiting for the answer.
fn open(b: &Body, c: Ref) -> bool {
    def(b, c).is_some_and(|c| c.op == Op::Cmp && !matches!(Cond::ALL[c.aux as usize], Cond::Eq | Cond::Ne) && known(b, c.a).is_none() && known(b, c.b).is_none())
}
/// The branch and the only thing that a way computes ask for the same two values, and only truth values meet: `a == b || a < b`.
fn pair(b: &Body, c: Ref, p: &Pick) -> bool {
    let q = &b.blocks[p.yes.to as usize];
    let Some(&c) = def(b, c).filter(|c| c.op == Op::Cmp && !c.ty.is_float()) else { return false };
    let same = |a: u32| {
        let a = &b.blocks[a as usize];
        let d = &b.insts[a.start as usize];
        a.end - a.start == 1 || a.end - a.start == 2 && d.op == Op::Cmp && d.ty == c.ty && ((d.a, d.b) == (c.a, c.b) || (d.a, d.b) == (c.b, c.a))
    };
    q.params == 1 && b.insts[q.start as usize].ty == Ty::I8 && p.yes.arm.iter().chain(&p.no.arm).all(|&a| same(a)) && [p.yes.args[0], p.no.args[0]].iter().all(|&x| bit(b, Ref(x)))
}
/// Truth values that meet as `and` or `or`, without anything computed for nothing.
fn logic(b: &Body, c: Ref, p: &Pick) -> bool {
    let q = &b.blocks[p.yes.to as usize];
    p.yes.arm.iter().chain(&p.no.arm).all(|&a| b.blocks[a as usize].end - b.blocks[a as usize].start == 1)
        && bit(b, c)
        && p.yes.args.iter().zip(p.no.args).enumerate().all(|(n, (&x, &y))| {
            let (x, y) = (Ref(x), Ref(y));
            x == y || b.insts[q.start as usize + n].ty == Ty::I8 && (known(b, y) == Some(0) && bit(b, x) || known(b, x) == Some(1) && bit(b, y))
        })
}

/// Returns whether anything changed; if not, `b` is as it was.
pub fn picks(b: &mut Body, out: &mut Body) -> bool {
    picks_by(b, out, false)
}
/// `all`: also where the branch is probably cheaper, which gives the tests more to do.
pub fn picks_by(b: &mut Body, out: &mut Body, all: bool) -> bool {
    let mut again = false;
    if !once(b, out, &mut again, all, None) {
        return false;
    }
    // A way that has lost its own branch may be short enough now.
    for _ in 0..2 {
        if !std::mem::take(&mut again) || !once(b, out, &mut again, all, None) {
            break;
        }
    }
    true
}

/// Every branch in the blocks `within`, for a loop that is worth nothing with one.
pub(crate) fn flat(b: &mut Body, out: &mut Body, mut within: Vec<bool>) -> bool {
    let mut any = false;
    while once(b, out, &mut false, true, Some(&mut within)) || both(b, out, &mut within) {
        any = true;
    }
    any
}

/// Two branches of which the second is only asked after the first, and which share a way out, become one that asks for both.
fn both(b: &mut Body, out: &mut Body, within: &mut Vec<bool>) -> bool {
    let n = b.blocks.len();
    let mut ways = vec![0u32; n];
    for q in &b.blocks {
        b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| ways[to as usize] += 1);
    }
    let split = |k: u32| {
        let i = &b.insts[b.blocks[k as usize].end as usize - 1];
        (i.op == Op::Branch).then(|| {
            let l = b.list(i.c);
            let (yes, no) = l.split_at(2 + l[1] as usize);
            [yes, no]
        })
    };
    // The first block, the second, which way leads there, and which way of the second leads on.
    let plan = |k: u32| -> Option<(u32, usize, usize)> {
        let first = split(k)?;
        (0..2).find_map(|x| {
            let m = first[x][0];
            let q = &b.blocks[m as usize];
            if !within[m as usize] || m <= k || ways[m as usize] != 1 || q.params != 0 || q.landing != 0 || q.cold != 0 || q.end - q.start > LANES.long {
                return None;
            }
            let second = split(m)?;
            let y = (0..2).find(|&y| second[1 - y] == first[1 - x] && second[y][0] != second[1 - y][0])?;
            let sum: u32 = b.insts[q.start as usize..q.end as usize - 1].iter().map(|i| if i.op == Op::Watch { None } else { price(b, i, true) }).sum::<Option<u32>>()?;
            (sum <= LANES.most).then_some((m, x, y))
        })
    };
    let mut plans: Vec<Option<(u32, usize, usize)>> = (0..n as u32).map(|k| within[k as usize].then(|| plan(k)).flatten()).collect();
    let mut gone = vec![false; n];
    for k in 0..n {
        if gone[k] {
            plans[k] = None;
        } else if let Some(p) = plans[k] {
            gone[p.0 as usize] = true;
        }
    }
    if plans.iter().all(|p| p.is_none()) {
        return false;
    }
    let mut left = 0..;
    let to: Vec<u32> = gone.iter().map(|&g| if g { u32::MAX } else { left.next().unwrap() }).collect();
    tables(b, out);
    let mut map = vec![NONE; b.insts.len()];
    for k in (0..n).filter(|&k| !gone[k]) {
        let q = &b.blocks[k];
        out.begin(q.cold != 0, false);
        out.blocks.last_mut().unwrap().landing = q.landing;
        for v in q.start..q.end - plans[k].is_some() as u32 {
            let r = put(b, v, &mut map, &to, out);
            know(out, r, b.fact_of.get(v as usize));
        }
        if let Some((m, x, y)) = plans[k] {
            let r = &b.blocks[m as usize];
            for v in r.start..r.end - 1 {
                put(b, v, &mut map, &to, out);
            }
            let (end, place) = (r.end as usize - 1, b.place[r.end as usize - 1]);
            let mut o = Out { body: out, place };
            // 1 if the condition leads that way.
            let mut asks = |c: Ref, no: usize| {
                let c = crate::peek::new(&map, c);
                if no == 0 && bit(o.body, c) { c } else { o.push(Op::Cmp, Ty::I8, if no == 0 { Cond::Ne } else { Cond::Eq } as u16, c, Ref::int(0).unwrap(), 0) }
            };
            let (p, q) = (asks(b.insts[q.end as usize - 1].a, x), asks(b.insts[end].a, if plant(86) { 0 } else { y }));
            let c = o.push(if plant(87) { Op::Or } else { Op::And }, Ty::I8, 0, p, q, 0);
            let ends = split(m).unwrap();
            let mut l = vec![];
            for w in [ends[y], ends[1 - y]] {
                l.extend([to[w[0] as usize], w[1]]);
                l.extend(w[2..].iter().map(|r| crate::peek::new(&map, Ref(*r)).0));
            }
            let l = out.add_list(&l);
            out.push(Inst { op: Op::Branch, ty: Ty::None, aux: 0, a: c, b: NONE, c: l }, place);
        }
        out.end();
    }
    if !out.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
    *within = (0..n).filter(|&k| !gone[k]).map(|k| within[k]).collect();
    std::mem::swap(b, out);
    true
}

fn once(b: &mut Body, out: &mut Body, again: &mut bool, all: bool, mut within: Option<&mut Vec<bool>>) -> bool {
    let n = b.blocks.len();
    let limits = if within.is_some() { LANES } else { USUAL };
    // Without a short block or a place with parameters behind a branch there is nothing to do; most bodies end here.
    let near = |i: &Inst| {
        let mut any = false;
        b.edges(i, |to, args, _, _| {
            let q = &b.blocks[to as usize];
            any |= !args.is_empty() || q.end - q.start <= LONG && b.insts[q.end as usize - 1].op == Op::Jump;
        });
        any
    };
    if within.is_none() && !b.blocks.iter().any(|q| b.insts[q.end as usize - 1].op == Op::Branch && near(&b.insts[q.end as usize - 1])) {
        return false;
    }
    let mut ways = vec![0u32; n];
    for q in &b.blocks {
        b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| ways[to as usize] += 1);
    }
    let mut plans: Vec<Option<Pick>> = (0..n as u32).map(|k| within.as_ref().is_none_or(|w| w[k as usize]).then(|| pick(b, &ways, k, all, limits)).flatten()).collect();
    if plans.iter().all(|p| p.is_none()) {
        return false;
    }
    // Nobody else comes to where the ways meet, so that block goes on in the first one.
    let joins = |k: usize, p: &Pick| ways[p.yes.to as usize] == 2 && p.yes.to as usize > k;
    let mut to = vec![0u32; n];
    for (k, p) in plans.iter().enumerate() {
        if let Some(p) = p {
            p.yes.arm.iter().chain(&p.no.arm).for_each(|&a| to[a as usize] = u32::MAX);
            if joins(k, p) {
                to[p.yes.to as usize] = u32::MAX;
            }
        }
    }
    let mut count = 0;
    for t in to.iter_mut().filter(|t| **t == 0) {
        *t = count;
        count += 1;
    }
    if let Some(w) = &mut within {
        let mut new = vec![false; count as usize];
        (0..n).filter(|&k| to[k] != u32::MAX).for_each(|k| new[to[k] as usize] = w[k]);
        **w = new;
    }
    tables(b, out);
    // Everything in front of the first change keeps its number.
    let same = plans.iter().position(|p| p.is_some()).unwrap();
    let kept = b.blocks[same].start;
    out.blocks.extend_from_slice(&b.blocks[..same]);
    out.insts.extend_from_slice(&b.insts[..kept as usize]);
    out.place.extend_from_slice(&b.place[..kept as usize]);
    out.fact_of.extend_from_slice(b.fact_of.get(..kept as usize).unwrap_or(&[]));
    let mut map: Vec<Ref> = (0..b.insts.len() as u32).map(Ref::value).collect();
    for q in &b.blocks[..same] {
        for v in q.start..q.end {
            if b.insts[v as usize].op.has_list() {
                out.insts[v as usize].c = list(b, &b.insts[v as usize], &map, &to, out);
            }
        }
    }
    for first in same..n {
        if to[first] == u32::MAX {
            continue;
        }
        let q = &b.blocks[first];
        out.begin(q.cold != 0, false);
        out.blocks.last_mut().unwrap().landing = q.landing;
        let (mut k, mut skip, did) = (first, 0, plans[first].is_some());
        loop {
            let q = &b.blocks[k];
            let end = q.end - plans[k].is_some() as u32;
            for v in q.start + skip..end {
                let r = put(b, v, &mut map, &to, out);
                know(out, r, b.fact_of.get(v as usize));
            }
            let Some(p) = plans[k].take() else { break };
            let mut gone = vec![];
            for a in p.yes.arm.iter().chain(&p.no.arm) {
                let q = &b.blocks[*a as usize];
                for v in q.start..q.end - 1 {
                    if b.insts[v as usize].op == Op::Watch {
                        gone.push(v);
                        continue;
                    }
                    let r = put(b, v, &mut map, &to, out);
                    if plant(22) {
                        know(out, r, b.fact_of.get(v as usize));
                    }
                }
            }
            let place = b.place[q.end as usize - 1];
            let new = |r: Ref| if let Kind::Value(x) = r.kind() { map[x as usize] } else { r };
            let c = new(b.insts[q.end as usize - 1].a);
            let m = &b.blocks[p.yes.to as usize];
            let values: Vec<Ref> = (p.yes.args.iter().zip(p.no.args).enumerate())
                .map(|(n, (&x, &y))| {
                    let (x, y) = (new(Ref(x)), new(Ref(y)));
                    choose(&mut Out { body: out, place }, b.insts[m.start as usize + n].ty, c, x, if plant(23) && n == 1 || plant(64) && limits.lanes { x } else { y })
                })
                .collect();
            // On one way the variable was set and on the other not: nobody can say where it is now.
            for v in gone {
                out.push(Inst { a: NONE, ..b.insts[v as usize] }, b.place[v as usize]);
            }
            if joins(k, &p) {
                for (n, r) in values.into_iter().enumerate() {
                    let v = m.start as usize + n;
                    // An address must be a value or a symbol.
                    map[v] = if b.insts[v].ty == Ty::Ptr { Out { body: out, place }.address(r) } else { r };
                }
                (k, skip) = (p.yes.to as usize, m.params as u32);
            } else {
                let mut l = vec![to[p.yes.to as usize], values.len() as u32];
                l.extend(values.iter().map(|r| r.0));
                let l = out.add_list(&l);
                out.push(Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: NONE, b: NONE, c: l }, place);
                break;
            }
        }
        out.end();
        let q = out.blocks.last().unwrap();
        *again |= did && q.end - q.start <= LONG && q.params == 0 && out.insts[q.end as usize - 1].op == Op::Jump;
    }
    if !out.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
    drop(plans);
    std::mem::swap(b, out);
    true
}

/// Empties `out` and gives it everything of `b` but the code.
pub(crate) fn tables(b: &Body, out: &mut Body) {
    out.clear();
    out.needs = b.needs;
    out.consts.extend_from_slice(&b.consts);
    out.syms.extend_from_slice(&b.syms);
    out.slots.extend_from_slice(&b.slots);
    out.types.extend_from_slice(&b.types);
    out.sigs.extend_from_slice(&b.sigs);
    out.args.extend_from_slice(&b.args);
    out.facts.extend_from_slice(&b.facts);
}

pub(crate) fn know(out: &mut Body, r: Ref, f: Option<&u32>) {
    if let Some(&f) = f.filter(|f| **f != 0) {
        out.fact_of.resize(r.0 as usize, 0);
        out.fact_of.push(f);
    }
}

/// The value of type `ty` that `c` picks.
fn choose(o: &mut Out, ty: Ty, c: Ref, x: Ref, y: Ref) -> Ref {
    if x == y {
        return x;
    }
    let mut i = Inst { op: Op::Select, ty, aux: 0, a: c, b: x, c: y.0 };
    if ty == Ty::I8 && bit(o.body, c) {
        let (p, q) = (known(o.body, x), known(o.body, y));
        if q == Some(0) && bit(o.body, x) {
            if p == Some(1) {
                return c;
            }
            i = Inst { op: Op::And, ty, aux: 0, a: c, b: x, c: 0 };
        } else if p == Some(1) && bit(o.body, y) {
            i = Inst { op: Op::Or, ty, aux: 0, a: c, b: y, c: 0 };
        }
    }
    match fold(o, i) {
        Fold::Same(r) | Fold::Pair(r, _) => r,
        Fold::Keep(i) => o.body.push(i, o.place),
    }
}

pub(crate) fn put(b: &Body, v: u32, map: &mut [Ref], to: &[u32], out: &mut Body) -> Ref {
    let mut i = b.insts[v as usize];
    let new = |r: Ref| if let Kind::Value(x) = r.kind() { map[x as usize] } else { r };
    let [x, y, z] = i.op.operands();
    if x && i.a != NONE {
        i.a = new(i.a);
    }
    if y && i.b != NONE {
        i.b = new(i.b);
    }
    if z && i.c != NONE.0 {
        i.c = new(Ref(i.c)).0;
    }
    if i.op.has_list() {
        i.c = list(b, &i, map, to, out);
    }
    let r = out.push(i, b.place[v as usize]);
    map[v as usize] = r;
    r
}

/// The list of `i` with the new numbers.
fn list(b: &Body, i: &Inst, map: &[Ref], to: &[u32], out: &mut Body) -> u32 {
    let (at, l) = (out.lists.len(), b.list(i.c));
    out.lists.push(l.len() as u32);
    out.lists.extend_from_slice(l);
    b.list_operands(i, |w| {
        if let Kind::Value(x) = Ref(l[w]).kind() {
            out.lists[at + 1 + w] = map[x as usize].0;
        }
    });
    b.list_blocks(i, |w| out.lists[at + 1 + w] = to[l[w] as usize]);
    at as u32
}
