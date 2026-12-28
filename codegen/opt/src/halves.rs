//! 16 bytes that are read as two numbers only to be put together again are read at once. A `__m128i` behind a pointer is read like that,
//! since the ABI treats it as two numbers on the way. The bytes are read where the second half was, and nothing in between may write.
//! Source: our own, from the search loop of a hash table.
use crate::peek::new;
use crate::pick::{know, put};
use crate::tidy::plant;
use form::*;

const NONE: Ref = Ref::NONE;

/// First load, second load and the join, by the second load.
fn find(b: &Body) -> Vec<[u32; 3]> {
    let (mut found, mut uses) = (vec![], vec![]);
    for q in &b.blocks {
        for v in q.start..q.end {
            let i = &b.insts[v as usize];
            if i.op != Op::Join || i.ty != Ty::V128 {
                continue;
            }
            let load = |r: Ref| match r.kind() {
                Kind::Value(l) if (q.start..q.end).contains(&l) => {
                    let i = &b.insts[l as usize];
                    (i.op == Op::Load && i.ty == Ty::I64 && i.aux & (Mem::ORDER | Mem::VOLATILE) == 0).then_some((l, i))
                }
                _ => None,
            };
            let (Some((x, low)), Some((y, high))) = (load(i.a), load(i.b)) else { continue };
            let next = (low.c as i32).checked_add(if plant(84) { 16 } else { 8 });
            if low.a != high.a || next != Some(high.c as i32) {
                continue;
            }
            let (first, second) = (x.min(y), x.max(y));
            if !plant(83) && b.insts[first as usize + 1..second as usize].iter().any(|i| i.op.acts()) {
                continue;
            }
            if uses.is_empty() {
                b.count_uses(&mut uses);
            }
            if uses[x as usize] == 1 && uses[y as usize] == 1 {
                found.push([second, first, v]);
            }
        }
    }
    found.sort_unstable();
    found
}

/// Returns whether anything changed; if not, `b` is as it was.
pub fn halves(b: &mut Body, out: &mut Body) -> bool {
    if !b.insts.iter().any(|i| i.op == Op::Join && i.ty == Ty::V128 && matches!(i.a.kind(), Kind::Value(v) if b.insts[v as usize].op == Op::Load)) {
        return false;
    }
    let found = find(b);
    if found.is_empty() {
        return false;
    }
    crate::pick::tables(b, out);
    let to: Vec<u32> = (0..b.blocks.len() as u32).collect();
    let mut gone: Vec<u32> = found.iter().flat_map(|w| [w[1], w[2]]).collect();
    gone.sort_unstable();
    let (mut map, mut next, mut gone) = (vec![NONE; b.insts.len()], found.iter().peekable(), gone.into_iter().peekable());
    for q in &b.blocks {
        out.begin(q.cold != 0, q.landing != 0);
        out.blocks.last_mut().unwrap().landing = q.landing;
        for v in q.start..q.end {
            if gone.next_if_eq(&v).is_some() {
                continue;
            }
            let Some(w) = next.next_if(|w| w[0] == v) else {
                let r = put(b, v, &mut map, &to, out);
                know(out, r, b.fact_of.get(v as usize));
                continue;
            };
            let low = b.insts[b.insts[w[2] as usize].a.0 as usize];
            map[w[2] as usize] = out.push(Inst { ty: Ty::V128, a: new(&map, low.a), ..low }, b.place[v as usize]);
        }
        out.end();
    }
    if !out.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
    std::mem::swap(b, out);
    true
}
