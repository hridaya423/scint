//! A comparison stands directly in front of the branch or select that asks for it, because only then can the processor's flags carry the
//! answer; everywhere else it becomes a byte that is tested again. One that is asked several times is made as often: a second comparison
//! costs no more than the test of the byte. Runs last, since every pass before it wants to see that both ask the same.
//! Source: our own; the idea is that of making cheap values again instead of keeping them (Briggs, Cooper, Torczon 1992).
use crate::pick::{know, put};
use crate::tidy::{known, plant};
use form::*;

const NONE: Ref = Ref::NONE;

/// The comparison that a branch or select asks for, if it can stand anywhere.
fn asked(b: &Body, i: &Inst) -> Option<u32> {
    if !matches!(i.op, Op::Branch | Op::Select) || i.op == Op::Select && (i.ty.is_float() || i.ty.bytes() > 8) {
        return None;
    }
    let Kind::Value(v) = i.a.kind() else { return None };
    let c = &b.insts[v as usize];
    (c.op == Op::Cmp && !c.ty.is_float() && c.ty.bytes() <= 8).then_some(v)
}

/// Returns whether anything changed; if not, `b` is as it was.
pub fn nears(b: &mut Body, out: &mut Body) -> bool {
    let away = |w: usize, i: &Inst| asked(b, i).is_some_and(|v| v as usize + 1 != w);
    if !b.insts.iter().enumerate().any(|(w, i)| away(w, i)) {
        return false;
    }
    let mut block = vec![0u32; b.insts.len()];
    for (k, q) in b.blocks.iter().enumerate() {
        block[q.start as usize..q.end as usize].fill(k as u32);
    }
    // By value: how many read it, without those who want a comparison's flags. What nobody needs reads nothing.
    let (mut needed, mut left) = (vec![false; b.insts.len()], vec![0u32; b.insts.len()]);
    // Two values that would have to live into other blocks are too many.
    let mut far = vec![false; b.insts.len()];
    for (w, i) in b.insts.iter().enumerate().rev() {
        if !needed[w] && !i.op.acts() && !(i.op == Op::Load && i.aux & (Mem::ORDER | Mem::VOLATILE) != 0) {
            continue;
        }
        needed[w] = true;
        let mut read = |r: Ref| {
            if r != NONE && let Kind::Value(v) = r.kind() {
                needed[v as usize] = true;
                left[v as usize] += 1;
            }
        };
        let [x, y, z] = i.op.operands();
        // A debugger wants to see the truth value itself.
        if x && !(i.op == Op::Watch && plant(29)) {
            read(i.a);
        }
        if y {
            read(i.b);
        }
        if z {
            read(Ref(i.c));
        }
        if i.op.has_list() {
            let l = b.list(i.c);
            b.list_operands(i, |k| read(Ref(l[k])));
        }
        if let Some(v) = asked(b, i) {
            left[v as usize] -= 1;
            far[v as usize] |= block[v as usize] != block[w] && known(b, b.insts[v as usize].b).is_none();
        }
    }
    let goes = |v: u32| (left[v as usize] == 0 || plant(28)) && !far[v as usize];
    let mut any = false;
    for (w, i) in b.insts.iter().enumerate() {
        any |= needed[w] && away(w, i) && goes(i.a.0);
    }
    if !any {
        return false;
    }
    crate::pick::tables(b, out);
    let to: Vec<u32> = (0..b.blocks.len() as u32).collect();
    let mut map = vec![NONE; b.insts.len()];
    for q in &b.blocks {
        out.begin(q.cold != 0, false);
        out.blocks.last_mut().unwrap().landing = q.landing;
        for w in q.start..q.end {
            let i = &b.insts[w as usize];
            if !needed[w as usize] || i.op == Op::Cmp && !i.ty.is_float() && i.ty.bytes() <= 8 && goes(w) {
                continue;
            }
            if let Some(v) = asked(b, i).filter(|&v| goes(v)) {
                put(b, v, &mut map, &to, out);
            }
            let r = put(b, w, &mut map, &to, out);
            know(out, r, b.fact_of.get(w as usize));
        }
        out.end();
    }
    if !out.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
    std::mem::swap(b, out);
    true
}
