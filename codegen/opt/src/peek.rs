//! A comparison of two pieces of memory of a length that nobody knows, of which only "equal or not" is asked, looks at the first byte of
//! each before it calls `memcmp`. Most such pairs differ there (a word against a list of words, a key against its neighbours), and then the
//! call was for nothing. Runs last of all, so that a length that turns out to be known is still treated as such by the walk.
//! Source: our own, from counting the calls in five programs.
use crate::data::Data;
use crate::pick::{know, put};
use crate::tidy::{known, plant};
use form::*;

const NONE: Ref = Ref::NONE;

/// The calls that get a look, in order. Everybody who uses the result compares it with 0.
fn find(b: &Body, data: &Data) -> Vec<u32> {
    let mut found = vec![];
    if !b.syms.iter().any(|&s| data.is_compare(s)) {
        return found;
    }
    for q in b.blocks.iter().filter(|q| q.cold == 0) {
        for v in q.start..q.end {
            let i = &b.insts[v as usize];
            if i.op == Op::Call
                && i.a != NONE
                && let Kind::Sym(s) = i.a.kind()
                && data.is_compare(b.syms[s as usize])
                && known(b, Ref(b.list(i.c)[2])).is_none()
                // An empty slice can have a number as its address.
                && b.list(i.c)[..2].iter().all(|&p| known(b, Ref(p)).is_none())
            {
                found.push(v);
            }
        }
    }
    if found.is_empty() {
        return found;
    }
    let mut bad = vec![false; found.len()];
    let mut used = |r: Ref| {
        if let Ok(k) = found.binary_search(&r.0) {
            bad[k] = true;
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
    let mut bad = bad.into_iter();
    found.retain(|_| !bad.next().unwrap());
    found
}

/// Where the block ends with a branch on the result and nothing else, the branch's two ways: equal and different.
fn ends<'a>(b: &'a Body, uses: &[u32], v: u32, end: u32) -> Option<[&'a [u32]; 2]> {
    let (c, j) = (&b.insts[v as usize + 1], &b.insts[end as usize - 1]);
    if v + 3 != end || c.op != Op::Cmp || c.a != Ref::value(v) || uses[v as usize] != 1 || uses[v as usize + 1] != 1 || j.op != Op::Branch || j.a != Ref::value(v + 1) {
        return None;
    }
    let l = b.list(j.c);
    let (yes, no) = l.split_at(2 + l[1] as usize);
    Some(if Cond::ALL[c.aux as usize] == Cond::Eq { [yes, no] } else { [no, yes] })
}

/// Returns whether anything changed; if not, `b` is as it was.
pub fn peeks(b: &mut Body, out: &mut Body, data: &Data) -> bool {
    let found = find(b, data);
    if found.is_empty() {
        return false;
    }
    let mut uses = vec![];
    b.count_uses(&mut uses);
    let mut to = Vec::with_capacity(b.blocks.len());
    let (mut n, mut f) = (0, found.iter().peekable());
    for q in &b.blocks {
        to.push(n);
        n += 1;
        while let Some(&v) = f.next_if(|v| **v < q.end) {
            n += if ends(b, &uses, v, q.end).is_some() { 2 } else { 3 };
        }
    }
    crate::pick::tables(b, out);
    let mut map = vec![NONE; b.insts.len()];
    let mut f = found.iter().peekable();
    for q in &b.blocks {
        out.begin(q.cold != 0, q.landing != 0);
        out.blocks.last_mut().unwrap().landing = q.landing;
        for v in q.start..q.end {
            if f.next_if_eq(&&v).is_none() {
                let r = put(b, v, &mut map, &to, out);
                know(out, r, b.fact_of.get(v as usize));
                continue;
            }
            let place = b.place[v as usize];
            let l = b.list(b.insts[v as usize].c);
            let [x, y, n] = [0, 1, 2].map(|k| new(&map, Ref(l[k])));
            let here = out.blocks.len() as u32 - 1;
            // Without a branch at the end there is a block behind the call that takes the answer.
            let ways = ends(b, &uses, v, q.end);
            let [same, other] = match ways {
                Some(ways) => ways.map(|w| {
                    let mut w = w.to_vec();
                    w[0] = to[w[0] as usize];
                    w[2..].iter_mut().for_each(|r| *r = new(&map, Ref(*r)).0);
                    w
                }),
                None => [0, 1].map(|k| vec![here + 3, 1, Ref::int(k).unwrap().0]),
            };
            let zero = Ref::int(0).unwrap();
            let c = out.push(Inst { op: Op::Cmp, ty: Ty::I64, aux: Cond::Ne as u16, a: n, b: zero, c: 0 }, place);
            branch(out, c, here + 1, if plant(26) { &other } else { &same }, place);
            out.begin(false, false);
            let [x, y] = [x, y].map(|p| out.push(Inst { op: Op::Load, ty: Ty::I8, aux: 0, a: p, b: NONE, c: plant(27) as u32 }, place));
            let c = out.push(Inst { op: Op::Cmp, ty: Ty::I8, aux: Cond::Eq as u16, a: x, b: y, c: 0 }, place);
            branch(out, c, here + 2, &other, place);
            out.begin(false, false);
            let r = put(b, v, &mut map, &to, out);
            know(out, r, b.fact_of.get(v as usize));
            if ways.is_none() {
                let l = out.add_list(&[here + 3, 1, r.0]);
                out.push(Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: NONE, b: NONE, c: l }, place);
                out.end();
                out.begin(false, false);
                map[v as usize] = out.push(Inst { op: Op::Param, ty: b.insts[v as usize].ty, aux: 0, a: NONE, b: NONE, c: 0 }, place);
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

pub(crate) fn new(map: &[Ref], r: Ref) -> Ref {
    if let Kind::Value(x) = r.kind() { map[x as usize] } else { r }
}
/// Ends the block: on if `c` holds, else the way `no`.
fn branch(out: &mut Body, c: Ref, on: u32, no: &[u32], place: u32) {
    let mut l = vec![on, 0];
    l.extend_from_slice(no);
    let l = out.add_list(&l);
    out.push(Inst { op: Op::Branch, ty: Ty::None, aux: 0, a: c, b: NONE, c: l }, place);
    out.end();
}
