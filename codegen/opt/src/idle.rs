//! A loop that only counts, and certainly to its end, is not run. Rust promises that `loop {}` goes on for ever, so a loop without a
//! proof that it ends stays. Source: arithmetic. Comparing slices of `()` needs it.
use crate::fold::def;
use crate::tidy::{known, plant};
use form::*;

const NONE: Ref = Ref::NONE;

/// Returns whether anything changed.
pub fn idle(b: &mut Body) -> bool {
    let mut any = false;
    for k in 1..b.blocks.len() {
        if let Some(out) = leaves(b, k) {
            let c = b.add_list(&out);
            let v = b.blocks[k].end as usize - 1;
            b.insts[v] = Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: NONE, b: NONE, c };
            any = true;
        }
    }
    any
}

/// The way out of the loop that is block `k` alone, if nobody can tell whether it ran.
fn leaves(b: &Body, k: usize) -> Option<Vec<u32>> {
    let q = b.blocks[k];
    let i = &b.insts[q.end as usize - 1];
    if i.op != Op::Branch {
        return None;
    }
    let l = b.list(i.c);
    let (yes, no) = l.split_at(2 + l[1] as usize);
    let (again, out, is) = if yes[0] as usize == k { (yes, no, true) } else { (no, yes, false) };
    if again[0] as usize != k || out[0] as usize == k {
        return None;
    }
    let inside = |r: Ref| matches!(r.kind(), Kind::Value(v) if r != NONE && (q.start..q.end).contains(&v));
    let harmless = |i: &Inst| match i.op {
        Op::Param => true,
        Op::Load => i.aux & (Mem::ORDER | Mem::VOLATILE) == 0,
        Op::UDiv | Op::URem | Op::SDiv | Op::SRem | Op::DivRem => false,
        o => !o.acts(),
    };
    if !b.insts[q.start as usize..q.end as usize - 1].iter().all(harmless) || out[2..].iter().any(|&a| inside(Ref(a))) {
        return None;
    }
    // Does it end? The value that is tested goes on by a fixed step.
    let c = def(b, i.a).filter(|c| c.op == Op::Cmp && inside(i.a) && !c.ty.is_float() && c.ty.bytes() <= 8)?;
    let step = |x: Ref| {
        let &d = def(b, x)?;
        let (p, next) = if d.op == Op::Param { (x, None) } else { (d.a, Some(x)) };
        let Kind::Value(v) = p.kind() else { return None };
        if p == NONE || v < q.start || v >= q.start + q.params as u32 {
            return None;
        }
        let new = Ref(again[2 + (v - q.start) as usize]);
        if next.is_some_and(|n| n != new) {
            return None;
        }
        let &d = def(b, new).filter(|d| d.a == p && inside(new))?;
        let n = match d.op {
            Op::Add if d.ty == c.ty => known(b, d.b)?,
            Op::Offset => (known(b, d.b)? << d.aux).wrapping_add(d.c as i32 as i64 as u64),
            _ => return None,
        };
        let s = 64 - 8 * c.ty.bytes();
        Some((n << s) as i64 >> s)
    };
    let mut cond = Cond::ALL[c.aux as usize];
    if !is {
        cond = crate::fold::not(cond);
    }
    let (n, y) = match step(c.a) {
        Some(n) => (n, c.b),
        None => {
            cond = crate::fold::swapped(cond);
            (step(c.b)?, c.a)
        }
    };
    if inside(y) {
        return None;
    }
    let ends = match cond {
        // An odd step comes to every number.
        Cond::Ne => n & 1 == 1 || plant(119),
        Cond::ULt | Cond::SLt => n == 1,
        Cond::UGt | Cond::SGt => n == -1,
        _ => false,
    };
    // Whoever needs a value of the loop later needs the loop.
    let used = |i: &Inst| {
        let [x, y, z] = i.op.operands();
        let mut u = x && inside(i.a) || y && inside(i.b) || z && inside(Ref(i.c));
        if i.op.has_list() {
            let l = b.list(i.c);
            b.list_operands(i, |k| u |= inside(Ref(l[k])));
        }
        u
    };
    let rest = b.insts[..q.start as usize].iter().chain(&b.insts[q.end as usize..]);
    (ends && !rest.into_iter().any(used)).then(|| out.to_vec())
}
