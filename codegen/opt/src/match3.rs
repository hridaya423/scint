//! `match a.cmp(&b)`: a switch on less, equal and greater becomes branches on the comparisons themselves, so -1, 0 and 1 are never made.
//! Where every arm only picks a number, no branch is left. And what is asked of such a number later is asked where it is picked. Source: our own, from looking at sorting and heap code.
use crate::bytes::rewrite;
use crate::fold::{Fold, Pair3, bit, def, fold, one_of, order};
use crate::tidy::{Out, known, plant};
use form::*;

const NONE: Ref = Ref::NONE;
/// In place of a block number: the block that is put behind the block with this number.
const NEW: u32 = 1 << 31;

/// The edge of the switch `i` for this value: where it starts in the list, and its end.
fn edge(b: &Body, i: &Inst, x: u64) -> (usize, usize) {
    let l = b.list(i.c);
    let end = |k: usize| k + 2 + l[k + 1] as usize;
    let mut k = end(0);
    while k < l.len() {
        if known(b, Ref(l[k])).is_some_and(|c| c & 0xff == x) {
            return (k + 1, end(k + 1));
        }
        k = end(k + 1);
    }
    (0, end(0))
}

/// Returns whether anything changed; if not, `b` is as it was.
pub fn matches(b: &mut Body, out: &mut Body) -> bool {
    let mut found: Vec<(u32, Pair3, [(usize, usize); 3])> = vec![];
    for q in &b.blocks {
        let i = &b.insts[q.end as usize - 1];
        if i.op != Op::Switch || i.ty != Ty::I8 {
            continue;
        }
        let mut p = None;
        if let Some(v) = order(b, i.a, &mut p, 5)
            && let Some(p) = p
            && p.signed()
        {
            found.push((q.end - 1, p, v.map(|x| edge(b, i, x))));
        }
    }
    if found.is_empty() {
        return false;
    }
    let mut next = 0;
    let mut split = vec![];
    rewrite(b, out, &mut |v, out, get| {
        let (_, p, e) = found.get(next).filter(|f| f.0 == v)?;
        next += 1;
        let l = b.list(b.insts[v as usize].c);
        let l = |k: usize| &l[e[k].0..e[k].1];
        let mut o = Out { body: out, place: b.place[v as usize] };
        let test = |o: &mut Out, is: [bool; 3]| {
            let i = one_of(p, is).unwrap();
            o.push(i.op, i.ty, i.aux, get(i.a), get(i.b), 0)
        };
        let new = |l: &[u32]| -> Vec<u32> { l.iter().enumerate().map(|(k, &x)| if k < 2 { x } else { get(Ref(x)).0 }).collect() };
        let same = |x: usize, y: usize| l(x) == l(y);
        let end = |o: &mut Out, op, a, l: &[u32]| {
            let l = o.body.add_list(l);
            o.push(op, Ty::None, 0, a, NONE, l);
        };
        let numbers = |j: usize| b.insts[b.blocks[l(0)[0] as usize].start as usize + j - 2].ty.is_int() && (0..3).all(|k| known(b, Ref(l(k)[j])).is_some());
        if l(0)[0] == l(1)[0] && l(1)[0] == l(2)[0] && (2..l(0).len()).all(|j| l(0)[j] == l(1)[j] && l(1)[j] == l(2)[j] || numbers(j)) {
            let mut to = new(l(0));
            let first = b.blocks[to[0] as usize].start;
            for j in 2..to.len() {
                let x = [0, 1, 2].map(|k| l(k)[j]);
                if x[0] == x[1] && x[1] == x[2] {
                    continue;
                }
                let ty = b.insts[first as usize + j - 2].ty;
                let x = x.map(|x| get(Ref(x)));
                let equal = test(&mut o, [false, true, false]);
                let rest = o.push(Op::Select, ty, 0, equal, x[1], x[2].0);
                let less = test(&mut o, [true, false, false]);
                to[j] = o.push(Op::Select, ty, 0, less, x[0], rest.0).0;
            }
            end(&mut o, Op::Jump, NONE, &to);
            return Some(NONE);
        }
        for k in 0..3 {
            // Two outcomes go the same way.
            let (x, y) = ((k + 1) % 3, (k + 2) % 3);
            if same(x, y) {
                let c = test(&mut o, [0, 1, 2].map(|n| (n == k) != plant(108)));
                end(&mut o, Op::Branch, c, &[new(l(k)), new(l(x))].concat());
                return Some(NONE);
            }
        }
        let k = b.blocks.partition_point(|q| q.end <= v) as u32;
        let c = test(&mut o, [true, false, false]);
        end(&mut o, Op::Branch, c, &[new(l(0)), vec![NEW | k, 0]].concat());
        o.body.end();
        o.body.begin(b.blocks[k as usize].cold != 0, false);
        let c = test(&mut o, [false, plant(109), true]);
        end(&mut o, Op::Branch, c, &[new(l(2)), new(l(1))].concat());
        split.push(k);
        Some(NONE)
    });
    if !split.is_empty() {
        let number = |k: u32| if k & NEW != 0 { split.partition_point(|&s| s < k & !NEW) as u32 + (k & !NEW) + 1 } else { split.partition_point(|&s| s < k) as u32 + k };
        for n in 0..out.blocks.len() {
            let i = out.insts[out.blocks[n].end as usize - 1];
            if !matches!(i.op, Op::Invoke | Op::Jump | Op::Branch | Op::Switch) {
                continue;
            }
            let l = &mut out.lists[i.c as usize..];
            let all = l[0] as usize + 1;
            let mut k = if i.op == Op::Invoke { 2 + l[1] as usize } else { 1 };
            while k < all {
                l[k] = number(l[k]);
                // The next edge, behind its number in a switch.
                k += 2 + l[k + 1] as usize + (i.op == Op::Switch) as usize;
            }
        }
    }
    std::mem::swap(b, out);
    true
}

/// Where the edges of the end `i` stand in its list.
fn starts(b: &Body, i: &Inst) -> Vec<usize> {
    let l = if matches!(i.op, Op::Jump | Op::Branch | Op::Switch) { b.list(i.c) } else { &[] };
    let (mut k, mut all) = (0, vec![]);
    while k < l.len() {
        k += (i.op == Op::Switch && !all.is_empty()) as usize;
        all.push(k);
        k += 2 + l[k + 1] as usize;
    }
    all
}
/// A parameter of which only one thing is asked, whether it is this or that beside a constant, while every way in knows or can tell more
/// easily: the ways bring the answer. Returns whether anything changed; if not, `b` is as it was.
pub fn asks(b: &mut Body, out: &mut Body) -> bool {
    let test = |i: &Inst| i.op == Op::Cmp && i.ty.is_int() && known(b, i.b).is_some();
    let param = |r: Ref| def(b, r).is_some_and(|d| d.op == Op::Param);
    if !b.insts.iter().any(|i| test(i) && param(i.a)) {
        return false;
    }
    let mut uses = vec![];
    b.count_uses(&mut uses);
    // What nobody uses asks nothing.
    for (v, i) in b.insts.iter().enumerate().rev().filter(|(_, i)| i.op == Op::Cmp) {
        if uses[v] == 0 && let Kind::Value(x) = i.a.kind() {
            uses[x as usize] -= 1;
        }
    }
    // By block and number of the parameter: the parameter and its test.
    let mut found: Vec<(u32, u32, u32, u32)> = vec![];
    for (v, i) in b.insts.iter().enumerate() {
        if test(i) && param(i.a) && uses[v] > 0 && uses[i.a.0 as usize] == 1 {
            let k = b.blocks.partition_point(|q| q.end <= i.a.0);
            if k > 0 && b.blocks[k].landing == 0 {
                found.push((k as u32, i.a.0 - b.blocks[k].start, i.a.0, v as u32));
            }
        }
    }
    // A parameter that only goes on to another one, and that numbers are brought to: the next round asks there.
    let numbers = |x: Ref| {
        let k = b.blocks.partition_point(|q| q.end <= x.0);
        let j = (x.0 - b.blocks[k].start) as usize;
        let mut all = k > 0 && uses[x.0 as usize] == 1;
        for q in &b.blocks {
            let i = &b.insts[q.end as usize - 1];
            b.edges(i, |to, args, _, _| all &= to as usize != k || i.op != Op::Invoke && known(b, Ref(args[j])).is_some());
        }
        all
    };
    let (mut bad, mut good) = (vec![false; found.len()], vec![false; found.len()]);
    for q in b.blocks.iter().filter(|_| !found.is_empty()) {
        let i = &b.insts[q.end as usize - 1];
        b.edges(i, |to, args, _, _| {
            for (n, f) in found.iter().enumerate().filter(|(_, f)| f.0 == to) {
                if i.op == Op::Invoke {
                    bad[n] = true;
                    continue;
                }
                let x = Ref(args[f.1 as usize]);
                let easy = known(b, x).is_some() || param(x) && numbers(x) || def(b, x).is_some_and(|d| d.op == Op::Select && d.ty == Ty::I8) && order(b, x, &mut None, 4).is_some();
                good[n] |= easy;
                bad[n] |= !easy && !(b.insts[f.2 as usize].ty == Ty::I8 && bit(b, x));
            }
        });
    }
    let mut n = 0;
    found.retain(|_| {
        n += 1;
        good[n - 1] && !bad[n - 1]
    });
    if found.is_empty() {
        return false;
    }
    let ends: Vec<u32> = b.blocks.iter().map(|q| q.end - 1).collect();
    rewrite(b, out, &mut |v, out, get| {
        let place = b.place[v as usize];
        if found.iter().any(|f| f.2 == v) {
            return Some(out.push(Inst { ty: Ty::I8, ..b.insts[v as usize] }, place));
        }
        // The test, and others of the same parameter that nobody uses: its old type is gone.
        if let Some(f) = found.iter().find(|f| f.3 == v || b.insts[v as usize].op == Op::Cmp && b.insts[v as usize].a == Ref::value(f.2)) {
            return Some(get(Ref::value(f.2)));
        }
        ends.binary_search(&v).ok()?;
        let i = b.insts[v as usize];
        let (old, starts) = (b.list(i.c.min(b.lists.len() as u32 - 1)), starts(b, &i));
        if !starts.iter().any(|&s| found.iter().any(|f| f.0 == old[s])) {
            return None;
        }
        let mut l = old.to_vec();
        b.list_operands(&i, |k| l[k] = get(Ref(l[k])).0);
        for s in starts {
            for f in found.iter().filter(|f| f.0 == old[s]) {
                let at = s + 2 + f.1 as usize;
                let t = b.insts[f.3 as usize];
                let c = if plant(111) { Cond::Eq as u16 } else { t.aux };
                let r = match fold(&mut Out { body: out, place }, Inst { a: Ref(l[at]), b: get(t.b), aux: c, ..t }) {
                    Fold::Same(r) | Fold::Pair(r, _) => r,
                    Fold::Keep(i) => out.push(i, place),
                };
                l[at] = r.0;
            }
        }
        let c = out.add_list(&l);
        out.push(Inst { a: get(i.a), c, ..i }, place);
        Some(NONE)
    });
    std::mem::swap(b, out);
    true
}
