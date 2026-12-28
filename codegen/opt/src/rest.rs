//! Quotient and remainder of the same two numbers come from one division. By a number that is known only when the program runs, the
//! processor gives both at once; by a constant, the remainder is what the quotient leaves. Runs late: before, the walk knows more about
//! two plain operations. Source: `div` and `idiv` of Intel's manual, volume 2; the rest is our own.
use crate::peek::new;
use crate::pick::{know, put};
use crate::tidy::{known, plant};
use form::*;

const NONE: Ref = Ref::NONE;
/// So many pairs in different blocks are looked at in one function; each asks which blocks lead where.
const FAR: usize = 64;

/// Whether every way to block `to` goes through `from`.
fn leads(b: &Body, from: u32, to: u32, seen: &mut Vec<bool>, open: &mut Vec<u32>) -> bool {
    if from == to || from == 0 {
        return true;
    }
    seen.clear();
    seen.resize(b.blocks.len(), false);
    seen[0] = true;
    open.clear();
    open.push(0);
    while let Some(k) = open.pop() {
        b.edges(&b.insts[b.blocks[k as usize].end as usize - 1], |next, _, _, _| {
            if next != from && !std::mem::replace(&mut seen[next as usize], true) {
                open.push(next);
            }
        });
    }
    !seen[to as usize]
}

/// The earlier and the later one of each pair.
fn find(b: &Body) -> Vec<[u32; 2]> {
    let mut all: Vec<(bool, Ty, Ref, Ref, u32, u32)> = vec![];
    for (k, q) in b.blocks.iter().enumerate() {
        for v in q.start..q.end {
            let i = &b.insts[v as usize];
            if matches!(i.op, Op::UDiv | Op::URem | Op::SDiv | Op::SRem) {
                all.push((matches!(i.op, Op::SDiv | Op::SRem), i.ty, i.a, i.b, k as u32, v));
            }
        }
    }
    let (mut found, mut seen, mut open, mut far) = (vec![], vec![], vec![], 0);
    let mut taken = vec![false; all.len()];
    for x in 0..all.len() {
        for y in x + 1..all.len() {
            let (p, q) = (&all[x], &all[y]);
            let rest = |v: u32| matches!(b.insts[v as usize].op, Op::URem | Op::SRem);
            if taken[x] || taken[y] || (p.0, p.1, p.2, p.3) != (q.0, q.1, q.2, q.3) && !plant(170) || rest(p.5) == rest(q.5) || p.1 != q.1 {
                continue;
            }
            // Shifts and masks are cheaper than what follows here.
            if known(b, p.3).is_some_and(|c| { let up = 64 - 8 * p.1.bytes(); let c = (c << up) as i64 >> up; c == 0 || c.unsigned_abs().is_power_of_two() }) {
                continue;
            }
            let pair = if p.4 == q.4 {
                [p.5, q.5]
            } else {
                far += 1;
                if far > FAR {
                    return found;
                }
                // A block that leads to another stands before it.
                if !leads(b, p.4, q.4, &mut seen, &mut open) && !plant(171) {
                    continue;
                }
                [p.5, q.5]
            };
            (taken[x], taken[y]) = (true, true);
            found.push(pair);
        }
    }
    found
}

/// Moves the later one of each pair to the earlier one, so that whatever happens to the blocks happens to both. Returns whether anything
/// changed; if not, `b` is as it was.
pub fn meet(b: &mut Body, out: &mut Body) -> bool {
    if !has_both(b) {
        return false;
    }
    let mut found = find(b);
    found.retain(|w| w[0] + 1 != w[1]);
    if found.is_empty() {
        return false;
    }
    crate::pick::tables(b, out);
    let to: Vec<u32> = (0..b.blocks.len() as u32).collect();
    let mut map = vec![NONE; b.insts.len()];
    for q in &b.blocks {
        out.begin(q.cold != 0, q.landing != 0);
        out.blocks.last_mut().unwrap().landing = q.landing;
        for v in q.start..q.end {
            if found.iter().any(|w| w[1] == v) {
                continue;
            }
            for v in std::iter::once(v).chain(found.iter().find(|w| w[0] == v).map(|w| w[1])) {
                let r = put(b, v, &mut map, &to, out);
                know(out, r, b.fact_of.get(v as usize));
            }
        }
        out.end();
    }
    if !out.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
    std::mem::swap(b, out);
    true
}
fn has_both(b: &Body) -> bool {
    let has = |r: bool| b.insts.iter().any(|i| if r { matches!(i.op, Op::URem | Op::SRem) } else { matches!(i.op, Op::UDiv | Op::SDiv) });
    has(true) && has(false)
}

/// Returns whether anything changed; if not, `b` is as it was.
pub fn rests(b: &mut Body, out: &mut Body) -> bool {
    if !has_both(b) {
        return false;
    }
    let found = find(b);
    if found.is_empty() {
        return false;
    }
    crate::pick::tables(b, out);
    let to: Vec<u32> = (0..b.blocks.len() as u32).collect();
    let mut map = vec![NONE; b.insts.len()];
    for q in &b.blocks {
        out.begin(q.cold != 0, q.landing != 0);
        out.blocks.last_mut().unwrap().landing = q.landing;
        for v in q.start..q.end {
            let Some(w) = found.iter().find(|w| w.contains(&v)) else {
                let r = put(b, v, &mut map, &to, out);
                know(out, r, b.fact_of.get(v as usize));
                continue;
            };
            let (i, place) = (b.insts[v as usize], b.place[v as usize]);
            let (x, y) = (new(&map, i.a), new(&map, i.b));
            let is_rest = matches!(i.op, Op::URem | Op::SRem);
            let signed = matches!(i.op, Op::SDiv | Op::SRem);
            let (quotient, rest) = if is_rest == (w[0] == v) { (w[1], w[0]) } else { (w[0], w[1]) };
            let first = w[0] == v;
            if known(b, i.b).is_none() {
                if first {
                    let r = out.push(Inst { op: Op::DivRem, ty: i.ty, aux: (signed != plant(172)) as u16, a: x, b: y, c: 0 }, place);
                    let s = out.push(Inst { op: Op::Second, ty: i.ty, aux: 0, a: r, b: NONE, c: 0 }, place);
                    (map[quotient as usize], map[rest as usize]) = if plant(173) { (s, r) } else { (r, s) };
                }
                continue;
            }
            if first {
                map[quotient as usize] = out.push(Inst { op: if signed { Op::SDiv } else { Op::UDiv }, ty: i.ty, aux: 0, a: x, b: y, c: 0 }, place);
            }
            if is_rest {
                let m = out.push(Inst { op: Op::Mul, ty: i.ty, aux: 0, a: map[quotient as usize], b: y, c: 0 }, place);
                map[v as usize] = out.push(Inst { op: Op::Sub, ty: i.ty, aux: 0, a: if plant(174) { m } else { x }, b: if plant(174) { x } else { m }, c: 0 }, place);
            }
        }
        out.end();
    }
    if !out.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
    std::mem::swap(b, out);
    true
}
