//! The carry of an addition, asked for as "is the sum less than what was added", goes straight into the next addition; the same for the
//! borrow of a subtraction. Arithmetic on numbers of many words is written like that. Runs late, since the walk knows more about `add` and `cmp`.
//! Source: Warren, "Hacker's Delight", section 2-16 (multibyte add and subtract); the instructions are adc and sbb of Intel's manual, volume 2.
use crate::peek::new;
use crate::pick::{know, put};
use crate::tidy::plant;
use form::*;

const NONE: Ref = Ref::NONE;

/// `sum` becomes an addition with carry, directly followed by `then`, which adds the carry to `rest`; `gone` are the two in between.
struct Way {
    sum: u32,
    then: u32,
    rest: Ref,
    gone: [u32; 2],
}

fn find(b: &Body) -> Vec<Way> {
    let (mut found, mut uses) = (vec![], vec![]);
    for q in b.blocks.iter() {
        let own = |r: Ref| matches!(r.kind(), Kind::Value(v) if (q.start..q.end).contains(&v)).then(|| (r.0, &b.insts[r.0 as usize]));
        for t in q.start..q.end {
            let i = &b.insts[t as usize];
            if !matches!(i.op, Op::Add | Op::Sub) || !matches!(i.ty, Ty::I32 | Ty::I64) {
                continue;
            }
            for (z, rest) in [(i.b, i.a), (i.a, i.b)] {
                let Some((zv, z)) = own(z).filter(|z| z.1.op == Op::ZExt) else { continue };
                let Some((cv, c)) = own(z.a).filter(|c| c.1.op == Op::Cmp && c.1.ty == i.ty) else { continue };
                let (small, big) = match Cond::ALL[c.aux as usize] {
                    Cond::ULt => (c.a, c.b),
                    Cond::UGt => (c.b, c.a),
                    _ => continue,
                };
                let sum = if i.op == Op::Add {
                    own(small).filter(|s| s.1.op == Op::Add && s.1.ty == i.ty && (s.1.a == big || s.1.b == big || plant(80))).map(|s| s.0)
                } else if rest == i.a {
                    // The comparison may stand on either side of the subtraction.
                    (q.start..t).rev().take(16).find(|&s| {
                        let d = &b.insts[s as usize];
                        d.op == Op::Sub && d.ty == i.ty && d.a == small && d.b == big
                    })
                } else {
                    None
                };
                let Some(sum) = sum else { continue };
                // The rest has to be there already.
                if matches!(rest.kind(), Kind::Value(v) if v >= sum) && !(plant(81) && rest.0 != sum && rest.0 < cv) {
                    continue;
                }
                if uses.is_empty() {
                    b.count_uses(&mut uses);
                }
                if uses[zv as usize] != 1 || uses[cv as usize] != 1 || found.last().is_some_and(|w: &Way| w.sum >= sum) || found.iter().rev().take(16).any(|w| w.then == sum) {
                    continue;
                }
                found.push(Way { sum, then: t, rest, gone: [cv, zv] });
                break;
            }
        }
    }
    found
}

/// Returns whether anything changed; if not, `b` is as it was.
pub fn carries(b: &mut Body, out: &mut Body) -> bool {
    if !b.insts.iter().any(|i| i.op == Op::ZExt && matches!(i.a.kind(), Kind::Value(v) if b.insts[v as usize].op == Op::Cmp && matches!(Cond::ALL[b.insts[v as usize].aux as usize], Cond::ULt | Cond::UGt))) {
        return false;
    }
    let found = find(b);
    if found.is_empty() {
        return false;
    }
    crate::pick::tables(b, out);
    let to: Vec<u32> = (0..b.blocks.len() as u32).collect();
    let mut gone: Vec<u32> = found.iter().flat_map(|w| [w.gone[0], w.gone[1], w.then]).collect();
    gone.sort_unstable();
    let (mut map, mut next, mut gone) = (vec![NONE; b.insts.len()], found.iter().peekable(), gone.into_iter().peekable());
    for q in &b.blocks {
        out.begin(q.cold != 0, q.landing != 0);
        out.blocks.last_mut().unwrap().landing = q.landing;
        for v in q.start..q.end {
            if gone.next_if_eq(&v).is_some() {
                continue;
            }
            let Some(w) = next.next_if(|w| w.sum == v) else {
                let r = put(b, v, &mut map, &to, out);
                know(out, r, b.fact_of.get(v as usize));
                continue;
            };
            let (i, place) = (b.insts[v as usize], b.place[v as usize]);
            let (first, then) = if i.op == Op::Add { (Op::AddO, Op::AddC) } else { (Op::SubO, Op::SubB) };
            let r = out.push(Inst { op: first, ty: i.ty, aux: 0, a: new(&map, i.a), b: new(&map, i.b), c: 0 }, place);
            know(out, r, b.fact_of.get(v as usize));
            map[v as usize] = r;
            let c = out.push(Inst { op: Op::Second, ty: Ty::I8, aux: 0, a: r, b: NONE, c: 0 }, place);
            let rest = new(&map, w.rest);
            let zero = Ref::int(plant(82) as i64).unwrap();
            map[w.then as usize] = out.push(Inst { op: then, ty: i.ty, aux: 0, a: rest, b: zero, c: c.0 }, b.place[w.then as usize]);
        }
        out.end();
    }
    if !out.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
    std::mem::swap(b, out);
    true
}
