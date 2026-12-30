//! A switch whose ways only choose between constants becomes a load from a table. Runs after everything else, so that a known
//! value still picks its way at compile time. Source: our own; the idea is as old as compilers.
use crate::tidy::{Out, known, low, plant};
use form::*;

/// Constant data that belongs to one function.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Table {
    pub bytes: Vec<u8>,
    /// Offset of 8 bytes that hold the address of a symbol, a `Sym::Global`.
    pub places: Vec<(u32, u64)>,
}

/// So many ways at least; fewer are cheaper as comparisons.
const LEAST: usize = 4;
const MOST: u64 = 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Goal {
    To(u32),
    Return,
}
enum Column {
    /// The same on every way.
    Same(Ref),
    /// The index plus a number.
    Line(u64),
    /// A bit for each index.
    Bits(u64),
    /// At an offset of the table, so many bytes each.
    Load(u32, u32),
}
struct Plan {
    goal: Goal,
    first: u64,
    count: u64,
    /// The way for all other values; none if there are no others.
    other: Option<(u32, Vec<u32>)>,
    columns: Vec<(Ty, Column)>,
    /// The number of its symbol.
    table: Option<u64>,
}

/// Numbers its tables from `next` on.
pub fn tables(b: &mut Body, out: &mut Body, next: u64, made: &mut Vec<Table>) -> bool {
    if b.sigs.first().is_some_and(|s| s.flags & NO_JUMP_TABLES != 0) || !b.blocks.iter().any(|q| b.insts[q.end as usize - 1].op == Op::Switch) {
        return false;
    }
    let mut plans: Vec<Option<Plan>> = vec![];
    for k in 0..b.blocks.len() {
        let p = plan(b, k, next, made);
        plans.push(p);
    }
    if plans.iter().all(|p| p.is_none()) {
        return false;
    }
    // Blocks that somebody still reaches, and their new numbers.
    let mut to = vec![u32::MAX; b.blocks.len()];
    let mut work = vec![0u32];
    while let Some(k) = work.pop() {
        if std::mem::replace(&mut to[k as usize], 0) == 0 {
            continue;
        }
        match &plans[k as usize] {
            Some(p) => {
                work.extend(p.other.iter().map(|o| o.0));
                if let Goal::To(t) = p.goal {
                    work.push(t);
                }
            }
            None => b.edges(&b.insts[b.blocks[k as usize].end as usize - 1], |t, _, _, _| work.push(t)),
        }
    }
    let mut n = 0;
    for (t, p) in to.iter_mut().zip(&plans) {
        if *t == 0 {
            *t = n;
            n += 1 + p.as_ref().is_some_and(|p| p.other.is_some()) as u32;
        }
    }
    crate::pick::tables(b, out);
    let mut map = vec![Ref::NONE; b.insts.len()];
    for (k, q) in b.blocks.iter().enumerate().filter(|x| to[x.0] != u32::MAX) {
        out.begin(q.cold != 0, false);
        out.blocks.last_mut().unwrap().landing = q.landing;
        for v in q.start..q.end {
            let (i, place) = (b.insts[v as usize], b.place[v as usize]);
            let new = |r: Ref| if let Kind::Value(x) = r.kind() { map[x as usize] } else { r };
            if v + 1 == q.end
                && let Some(p) = &plans[k]
            {
                emit(p, &i, place, new(i.a), &new, &to, out);
                break;
            }
            let mut j = i;
            let [x, y, z] = i.op.operands();
            if x && i.a != Ref::NONE {
                j.a = new(i.a);
            }
            if y && i.b != Ref::NONE {
                j.b = new(i.b);
            }
            if z && i.c != Ref::NONE.0 {
                j.c = new(Ref(i.c)).0;
            }
            if i.op.has_list() {
                let at = out.lists.len();
                let l = b.list(i.c);
                out.lists.push(l.len() as u32);
                out.lists.extend_from_slice(l);
                b.list_operands(&i, |w| out.lists[at + 1 + w] = new(Ref(l[w])).0);
                b.list_blocks(&i, |w| out.lists[at + 1 + w] = to[l[w] as usize]);
                j.c = at as u32;
            }
            let r = out.push(j, place);
            if let Some(&f) = b.fact_of.get(v as usize).filter(|f| **f != 0) {
                out.fact_of.resize(r.0 as usize, 0);
                out.fact_of.push(f);
            }
            map[v as usize] = r;
        }
        out.end();
    }
    if !out.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
    std::mem::swap(b, out);
    true
}

/// Where a way ends if it does nothing but choose constants.
fn goal(b: &Body, to: u32, args: &[u32]) -> (Goal, Vec<u32>) {
    let q = &b.blocks[to as usize];
    if q.end - q.start == 1 && b.insts[q.start as usize].op == Op::Return {
        return (Goal::Return, b.list(b.insts[q.start as usize].c).to_vec());
    }
    (Goal::To(to), args.to_vec())
}

fn plan(b: &Body, k: usize, next: u64, made: &mut Vec<Table>) -> Option<Plan> {
    let i = &b.insts[b.blocks[k].end as usize - 1];
    let l = b.list(i.c);
    if i.op != Op::Switch || known(b, i.a).is_some() {
        return None;
    }
    let other = (l[0], l[2..2 + l[1] as usize].to_vec());
    let mut at = 2 + l[1] as usize;
    let mut ways: Vec<(u64, Goal, Vec<u32>)> = vec![];
    let mask = low(i.ty.bytes());
    while at < l.len() {
        let n = l[at + 2] as usize;
        let (g, args) = goal(b, l[at + 1], &l[at + 3..at + 3 + n]);
        if ways.first().is_some_and(|w| w.1 != g) {
            return None;
        }
        ways.push((known(b, Ref(l[at]))? & mask, g, args));
        at += 3 + n;
    }
    if ways.len() < LEAST {
        return None;
    }
    let goal_of = ways[0].1;
    // The smallest as an unsigned or as a signed number, so that -1, 0, 1 stand together.
    let sign = 1 << (8 * i.ty.bytes() - 1);
    let far = |first: u64| ways.iter().map(|w| w.0.wrapping_sub(first) & mask).max().unwrap();
    let first = [0, sign].map(|s| ways.iter().map(|w| w.0).min_by_key(|v| v ^ s).unwrap()).into_iter().min_by_key(|&f| far(f))?;
    if far(first) >= MOST {
        return None;
    }
    let count = far(first) + 1;
    let holes = count as usize != ways.len();
    let q = &b.blocks[other.0 as usize];
    let never = q.end - q.start == 1 && b.insts[q.start as usize].op == Op::Never;
    let rest = goal(b, other.0, &other.1);
    let mut full: Vec<Option<&[u32]>> = vec![None; count as usize];
    ways.iter().for_each(|w| full[(w.0.wrapping_sub(first) & mask) as usize] = Some(&w.2));
    if holes && !never && !plant(18) {
        if rest.0 != goal_of || count as usize > ways.len() * 3 {
            return None;
        }
        full.iter_mut().filter(|f| f.is_none()).for_each(|f| *f = Some(&rest.1));
    }
    let types: Vec<Ty> = match goal_of {
        Goal::Return => b.sig_results(&b.sigs[0]).iter().map(|a| a.ty).collect(),
        Goal::To(t) => b.insts[b.blocks[t as usize].start as usize..][..b.blocks[t as usize].params as usize].iter().map(|p| p.ty).collect(),
    };
    if types.len() != ways[0].2.len() {
        return None;
    }
    let some = full.iter().flatten().next()?;
    let mut table = Table::default();
    let mut columns = vec![];
    for (c, &ty) in types.iter().enumerate() {
        let all = || full.iter().map(|f| f.map(|f| Ref(f[c])));
        let one = Ref(some[c]);
        if all().flatten().all(|r| r == one) {
            columns.push((ty, Column::Same(one)));
            continue;
        }
        if !matches!(ty.bytes(), 1 | 2 | 4 | 8) {
            return None;
        }
        let global = |r: Ref| match r.kind() {
            Kind::Sym(s) => match b.syms[s as usize] {
                Sym::Global(g) => Some(g),
                _ => None,
            },
            _ => None,
        };
        // Each way must have a number or, for a pointer, an address.
        if !all().flatten().all(|r| known(b, r).is_some() || ty == Ty::Ptr && global(r).is_some()) {
            return None;
        }
        let bits = low(ty.bytes());
        let numbers: Option<Vec<Option<u64>>> = all().map(|r| r.map_or(Some(None), |r| known(b, r).map(|v| Some(v & bits)))).collect();
        let mut bytes = ty.bytes();
        if let Some(n) = &numbers
            && ty.is_int()
        {
            let zero = n.iter().enumerate().find_map(|(k, v)| v.map(|v| v.wrapping_sub(k as u64))).unwrap() & bits;
            if n.iter().enumerate().all(|(k, v)| v.is_none_or(|v| v == zero.wrapping_add(k as u64) & bits)) {
                columns.push((ty, Column::Line(zero)));
                continue;
            }
            let most = n.iter().flatten().max().unwrap();
            if *most == 1 && count <= 64 {
                columns.push((ty, Column::Bits(n.iter().enumerate().fold(0, |m, (k, v)| m | v.unwrap_or(0) << k))));
                continue;
            }
            bytes = bytes.min(if *most <= 0xff || plant(20) { 1 } else if *most <= 0xffff { 2 } else if *most <= 0xffff_ffff { 4 } else { 8 });
        }
        while !table.bytes.len().is_multiple_of(bytes as usize) {
            table.bytes.push(0);
        }
        columns.push((ty, Column::Load(table.bytes.len() as u32, bytes)));
        for r in all() {
            if let Some(g) = r.and_then(global) {
                table.places.push((table.bytes.len() as u32, g));
            }
            let v = r.and_then(|r| known(b, r)).unwrap_or(0);
            table.bytes.extend_from_slice(&v.to_le_bytes()[..bytes as usize]);
        }
    }
    // A long table with little in it costs more than the comparisons.
    if table.bytes.len() > 64 && table.bytes.len() > ways.len() * 24 * types.len() {
        return None;
    }
    let table = (!table.bytes.is_empty()).then(|| {
        let n = made.iter().position(|t| *t == table).unwrap_or_else(|| {
            made.push(table);
            made.len() - 1
        });
        next + n as u64
    });
    Some(Plan { goal: goal_of, first, count, other: (!never || plant(18)).then_some(other), columns, table })
}

fn emit(p: &Plan, i: &Inst, place: u32, x: Ref, new: &dyn Fn(Ref) -> Ref, to: &[u32], out: &mut Body) {
    let none = Ref::NONE;
    let cold = out.blocks.last().unwrap().cold != 0;
    let mut o = Out { body: out, place };
    let index = if p.first == 0 {
        x
    } else {
        let f = o.int(p.first, i.ty.bytes());
        o.push(Op::Sub, i.ty, 0, x, f, 0)
    };
    if let Some((t, args)) = &p.other
        && (p.count - 1 < low(i.ty.bytes()))
    {
        let n = o.int(p.count + plant(19) as u64, i.ty.bytes());
        let c = o.push(Op::Cmp, i.ty, Cond::ULt as u16, index, n, 0);
        let mut l = vec![o.body.blocks.len() as u32, 0, to[*t as usize], args.len() as u32];
        l.extend(args.iter().map(|&a| new(Ref(a)).0));
        let l = o.body.add_list(&l);
        o.push(Op::Branch, Ty::None, 0, c, none, l);
        o.body.end();
        o.body.begin(cold, false);
    } else if p.other.is_some() {
        // Every value has a way, but the numbers of the blocks count on this one.
        let l = o.body.add_list(&[o.body.blocks.len() as u32, 0]);
        o.push(Op::Jump, Ty::None, 0, none, none, l);
        o.body.end();
        o.body.begin(cold, false);
    }
    let wide = o.widen(index, i.ty);
    let table = p.table.map(|t| o.body.sym(Sym::Global(t)));
    let mut values = vec![];
    for (ty, c) in &p.columns {
        values.push(match *c {
            Column::Same(r) => new(r).0,
            Column::Line(zero) => {
                let z = o.int(zero, 8);
                let v = if zero == 0 { wide } else { o.push(Op::Add, Ty::I64, 0, wide, z, 0) };
                o.narrow(v, *ty).0
            }
            Column::Bits(m) => {
                let m = o.int(m, 8);
                let v = o.push(Op::LShr, Ty::I64, 0, m, wide, 0);
                let v = o.and(v, 1);
                o.narrow(v, *ty).0
            }
            Column::Load(at, bytes) => {
                let log = bytes.trailing_zeros();
                let a = o.push(Op::Offset, Ty::Ptr, log as u16, table.unwrap(), wide, at);
                let from = if bytes == ty.bytes() { *ty } else { [Ty::I8, Ty::I16, Ty::I32][log as usize] };
                let v = o.push(Op::Load, from, Mem::CONSTANT | (log as u16) << Mem::ALIGN, a, none, 0);
                if from == *ty { v.0 } else { o.push(Op::ZExt, *ty, 0, v, none, from as u32).0 }
            }
        });
    }
    match p.goal {
        Goal::Return => {
            let l = o.body.add_list(&values);
            o.push(Op::Return, Ty::None, 0, none, none, l);
        }
        Goal::To(t) => {
            let mut l = vec![to[t as usize], values.len() as u32];
            l.extend(values);
            let l = o.body.add_list(&l);
            o.push(Op::Jump, Ty::None, 0, none, none, l);
        }
    }
}
