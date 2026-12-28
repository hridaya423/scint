//! Stores beside each other whose values are made by the same operations from neighbours are made at once, 16 bytes at a time.
//! Everything of such a group moves down to its last store, so nothing between may touch the memory that it writes. Its loads happen at the
//! last of the single loads if nothing between these writes there, or else also at the store. Two groups that pass each other need no
//! check of their own: of any two accesses in a wrong order, one lies in the way of the group that ends later. Groups that are only worth
//! it together, since they read the same, are taken together.
//!
//! Source: the idea of Larsen and Amarasinghe, "Exploiting Superword Level Parallelism with Multimedia Instruction Sets" (2000):
//! start at neighbours in memory and follow the operands. Order, checks and costs are our own.
use crate::bytes::rewrite;
use crate::lanes::{ADD, FLOATS, SUB, split};
use crate::tidy::{Out, known, low, plant};
use crate::touch::Touch;
use form::touch::Place;
use form::vector::number;
use form::*;

const NO: u32 = u32::MAX;
const NONE: Ref = Ref::NONE;
/// So far apart may the first and the last instruction of a group be.
const FAR: u32 = 256;
const DEPTH: u32 = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Node {
    Same(Ref, Ty),
    Bits(u64, u64),
    /// The lowest load; the others follow it in memory. It happens before that instruction, or at the store if that is `NO`.
    Load(u32, u32),
    /// The first of the instructions, and the nodes of its operands.
    Op(u32, u32, u32),
    /// Two values that are put together.
    Two(Ref, Ref, Ty),
    /// A vector that is there already.
    Held(Ref),
    /// Four single floats.
    Four([Ref; 4]),
    /// Bytes, or constants from 0 to 255, that become four floats.
    Bytes([Ref; 4]),
}
struct Group {
    stores: Vec<u32>,
    nodes: Vec<Node>,
    root: u32,
    /// What it saves without the nodes that other groups may have too.
    gain: i32,
    block: usize,
}
#[derive(Default)]
pub struct Sides {
    touch: Touch,
    uses: Vec<u32>,
}
pub(crate) struct Tree<'a> {
    pub b: &'a Body,
    pub uses: &'a [u32],
    pub touch: &'a Touch,
    /// For `bundle`: everything happens at `to`, and what cannot be made is put together from single values.
    pub whole: bool,
    /// All instructions that it replaces must stand here.
    pub from: u32,
    pub to: u32,
    pub made: Vec<(Vec<Ref>, u32)>,
    pub nodes: Vec<Node>,
    pub loads: Vec<u32>,
    pub gain: i32,
}

pub(crate) fn value(r: Ref) -> Option<u32> {
    (r.0 < 1 << 30).then_some(r.0)
}
fn plain(i: &Inst) -> bool {
    i.aux & (Mem::ORDER | Mem::VOLATILE) == 0
}
/// Whether the store `w` may write what the load or store `r` reaches.
fn meet(b: &Body, touch: &Touch, w: u32, r: u32) -> bool {
    let place = |v: u32| {
        let i = &b.insts[v as usize];
        Place { at: i.a, offset: i.c as i32 as i64, size: i.ty.bytes() as u64 }
    };
    let (x, y) = (place(w), place(r));
    let ((kx, cx), (ky, cy)) = (split(b, x.at, x.offset), split(b, y.at, y.offset));
    if kx == ky {
        return cx < cy.wrapping_add(y.size as i64) && cy < cx.wrapping_add(x.size as i64);
    }
    touch.may(x, y)
}
/// What a node costs that several groups can use, and nothing if only one can.
fn price(n: &Node) -> i32 {
    match n {
        Node::Bits(..) => 1,
        Node::Load(_, at) => (*at != NO) as i32,
        Node::Same(..) => 2,
        Node::Two(..) => 3,
        _ => 0,
    }
}

impl Tree<'_> {
    pub fn node(&mut self, v: Vec<Ref>, ty: Ty, depth: u32) -> Option<u32> {
        if let Some(x) = self.made.iter().find(|x| x.0 == v) {
            return Some(x.1);
        }
        let n = v.len() as i32;
        let new = if v.iter().all(|x| known(self.b, *x).is_some()) {
            self.gain -= 1;
            let size = ty.bytes();
            let mut w = [0u64; 2];
            for (k, x) in v.iter().enumerate() {
                let at = k as u32 * size;
                w[(at / 8) as usize] |= (known(self.b, *x)? & low(size)) << (8 * (at % 8));
            }
            Node::Bits(w[0], w[1])
        } else if let Some(x) = whole(self.b, &v, ty) {
            Node::Held(x)
        } else if v.iter().all(|x| *x == v[0]) {
            self.gain -= 2;
            Node::Same(v[0], ty)
        } else {
            match self.equal(&v, ty, depth) {
                Some(x) => x,
                None if n == 2 && v.iter().all(|x| value(*x).is_some() || known(self.b, *x).is_some()) => {
                    self.gain -= 3;
                    Node::Two(v[0], v[1], ty)
                }
                None if let Some((x, gain)) = self.bytes(&v, ty) => {
                    self.gain += gain;
                    x
                }
                None if self.whole && n == 4 => Node::Four([v[0], v[1], v[2], v[3]]),
                None => return None,
            }
        };
        self.nodes.push(new);
        let k = self.nodes.len() as u32 - 1;
        self.made.push((v, k));
        Some(k)
    }

    /// Floats made from bytes, at least two of them.
    fn bytes(&self, v: &[Ref], ty: Ty) -> Option<(Node, i32)> {
        if ty != Ty::F32 {
            return None;
        }
        let (mut from, mut alone) = ([NONE; 4], 0);
        for (to, &x) in from.iter_mut().zip(v) {
            *to = match known(self.b, x) {
                Some(c) => {
                    let c = c as u32;
                    let n = f32::from_bits(c) as u8;
                    if (n as f32).to_bits() != c { return None }
                    Ref::int(n as i64)?
                }
                None => {
                    let i = self.b.insts[value(x)? as usize];
                    if i.op != Op::IToF || i.from() != Ty::I8 || i.aux != 0 && !plant(151) || value(i.a).is_none() { return None }
                    alone += (self.uses[value(x)? as usize] == 1) as i32;
                    i.a
                }
            };
        }
        let n = Node::Bytes(from);
        (from.iter().filter(|r| value(**r).is_some()).count() > 1).then(|| (n, 2 * alone - bytes_cost(self.b, &from)))
    }

    /// The same operation in all lanes.
    fn equal(&mut self, v: &[Ref], ty: Ty, depth: u32) -> Option<Node> {
        let all: Vec<u32> = v.iter().map(|x| value(*x)).collect::<Option<_>>()?;
        if depth == 0 || all.iter().any(|x| !(self.from..self.to).contains(x)) || (1..all.len()).any(|k| all[..k].contains(&all[k])) {
            return None;
        }
        let first = self.b.insts[all[0] as usize];
        let insts: Vec<&Inst> = all.iter().map(|x| &self.b.insts[*x as usize]).collect();
        if first.ty != ty || insts.iter().any(|i| (i.op, i.ty) != (first.op, first.ty)) {
            return None;
        }
        // Whoever else needs the single values keeps the old instructions.
        let gain = if all.iter().all(|x| self.uses[*x as usize] == 1) { all.len() as i32 - 1 } else { -1 };
        if first.op == Op::Load {
            let (key, at) = split(self.b, first.a, first.c as i32 as i64);
            for (k, i) in insts.iter().enumerate() {
                if !plain(i) || split(self.b, i.a, i.c as i32 as i64) != (key, at.wrapping_add(k as i64 * ty.bytes() as i64)) {
                    return None;
                }
            }
            let (first, last) = (*all.iter().min()?, *all.iter().max()?);
            let last = if self.whole { self.to } else { last };
            let still = (first..last).all(|v| {
                let i = &self.b.insts[v as usize];
                match i.op {
                    Op::Store => plain(i) && (plant(if self.whole { 130 } else { 85 }) || !all.iter().any(|&l| l < v && meet(self.b, self.touch, v, l))),
                    Op::Watch => true,
                    _ => !i.op.acts(),
                }
            });
            if !still && self.whole {
                return None;
            }
            if !still {
                self.loads.extend(&all);
            }
            self.gain += gain;
            return Some(Node::Load(all[0], if still { last } else { NO }));
        }
        let two = match first.op {
            Op::FAdd | Op::FSub | Op::FMul | Op::FDiv | Op::Add | Op::Sub | Op::And | Op::Or | Op::Xor => true,
            Op::Sqrt | Op::FNeg => false,
            _ => return None,
        };
        // A branch that comes to nothing must not leave its loads and costs behind.
        let before = (self.nodes.len(), self.made.len(), self.loads.len(), self.gain);
        let made = (|| {
            let a = self.node(insts.iter().map(|i| i.a).collect(), ty, depth - 1)?;
            let b = if two { self.node(insts.iter().map(|i| i.b).collect(), ty, depth - 1)? } else { a };
            Some(Node::Op(all[0], a, b))
        })();
        if made.is_none() {
            self.nodes.truncate(before.0);
            self.made.truncate(before.1);
            self.loads.truncate(before.2);
            self.gain = before.3;
        } else {
            self.gain += gain;
        }
        made
    }
}

/// What four bytes are put together from: a value or constant, how many of its low bytes, and where they go.
pub(crate) fn pieces(b: &Body, v: &[Ref; 4]) -> Vec<(Ref, u32, u32)> {
    // Byte `k` of a wider value.
    let of = |r: Ref| {
        let i = value(r).map(|v| b.insts[v as usize]).filter(|i| i.op == Op::Trunc)?;
        let by = value(i.a).map(|v| b.insts[v as usize]).filter(|s| s.op == Op::LShr).and_then(|s| Some((s.a, known(b, s.b)?)));
        match by {
            Some((x, by)) if by % 8 == 0 && by / 8 < i.from().bytes() as u64 => Some((x, by as u32 / 8)),
            _ => Some((i.a, 0)),
        }
    };
    let mut all = vec![];
    let mut k = 0;
    while k < 4 {
        let n = match of(v[k]) {
            Some((x, 0)) if value(x).is_some() => {
                let n = (1..4 - k).take_while(|&j| of(v[k + j]).is_some_and(|y| y.0 == x && (y.1 == j as u32 || plant(152)))).count() + 1;
                let n = if n == 3 { 2 } else { n };
                if n > 1 { all.push((x, n as u32, k as u32)) }
                n
            }
            _ => 1,
        };
        if n == 1 {
            all.push((v[k], 1, k as u32));
        }
        k += n;
    }
    all
}
/// Each piece is made long, moved and added; then one step into a vector, two to widen, one to convert, and a zero.
pub(crate) fn bytes_cost(b: &Body, v: &[Ref; 4]) -> i32 {
    let (values, rest): (Vec<_>, Vec<_>) = pieces(b, v).into_iter().partition(|p| value(p.0).is_some());
    values.iter().map(|p| 2 + (p.2 > 0) as i32).sum::<i32>() - 1 + rest.iter().any(|p| known(b, p.0) != Some(0)) as i32 + 5
}

/// Keeps the groups that are worth it if the nodes they share are paid for by all who use them.
fn together(g: &mut Vec<Group>) {
    loop {
        let users = |n: &Node, g: &[Group]| g.iter().filter(|x| x.nodes.contains(n)).count() as i32;
        let net = |x: &Group, g: &[Group]| 60 * x.gain - x.nodes.iter().filter(|n| price(n) > 0).map(|n| 60 * price(n) / users(n, g)).sum::<i32>();
        let Some((k, n)) = (0..g.len()).map(|k| (k, net(&g[k], g))).min_by_key(|x| x.1) else { return };
        if n > 0 {
            return;
        }
        g.remove(k);
    }
}

/// Drops what nobody needs any more, and what only that needed.
pub(crate) fn clean(b: &mut Body, out: &mut Body, uses: &mut Vec<u32>) {
    b.count_uses(uses);
    for v in (0..b.insts.len()).rev() {
        let i = b.insts[v];
        if uses[v] > 0 || i.op.acts() || i.op.has_list() || i.op == Op::Load && !plain(&i) {
            continue;
        }
        let [x, y, z] = i.op.operands();
        for r in [(x, i.a), (y, i.b), (z, Ref(i.c))].iter().filter(|r| r.0) {
            if let Some(w) = value(r.1) {
                uses[w as usize] -= 1;
            }
        }
        b.insts[v] = Inst { op: Op::Same, ty: i.ty, aux: 0, a: Ref::int(0).unwrap(), b: NONE, c: 0 };
    }
    b.copy_into(out, &mut vec![], uses, |_, i| i);
    std::mem::swap(b, out);
}

impl Sides {
    /// Returns how many groups were made.
    pub fn run(&mut self, b: &mut Body, out: &mut Body) -> usize {
        let (mut groups, mut maybe): (Vec<Group>, Vec<Group>) = (vec![], vec![]);
        let mut ready = false;
        let mut stores: Vec<(u32, (Ref, Ref, u16), i64)> = vec![];
        for k in 0..b.blocks.len() {
            let q = b.blocks[k];
            if q.cold != 0 {
                continue;
            }
            let good = |v: u32| {
                let i = &b.insts[v as usize];
                // A value that was only loaded is copied elsewhere (`wide`).
                i.op == Op::Store && plain(i) && i.ty.bytes() <= 8 && i.ty != Ty::Ptr && value(i.b).is_some_and(|w| (q.start + q.params as u32..q.end).contains(&w) && !matches!(b.insts[w as usize].op, Op::Load | Op::Call))
            };
            if (q.start..q.end).filter(|&v| good(v)).take(2).count() < 2 {
                continue;
            }
            stores.clear();
            stores.extend((q.start..q.end).filter(|&v| good(v)).map(|v| {
                let i = &b.insts[v as usize];
                let (key, at) = split(b, i.a, i.c as i32 as i64);
                (v, key, at)
            }));
            if !ready {
                b.count_uses(&mut self.uses);
                self.touch.read(b);
                ready = true;
            }
            let mut used = vec![false; stores.len()];
            for s in 0..stores.len() {
                let (v, key, at) = stores[s];
                let ty = b.insts[v as usize].ty;
                let size = ty.bytes() as i64;
                // Only from the lowest that is left.
                let find = |at: i64, used: &[bool]| (0..stores.len()).find(|&t| !used[t] && (stores[t].1, stores[t].2) == (key, at) && b.insts[stores[t].0 as usize].ty == ty);
                if used[s] || find(at.wrapping_sub(size), &used).is_some() {
                    continue;
                }
                let mut low = at;
                loop {
                    let run: Vec<usize> = (0..16 / size).map_while(|k| find(low.wrapping_add(k * size), &used)).collect();
                    if run.len() < (16 / size) as usize {
                        break;
                    }
                    let mine: Vec<u32> = run.iter().map(|&t| stores[t].0).collect();
                    match self.group(b, q.start + q.params as u32, &mine) {
                        Some((g, alone)) => {
                            run.iter().for_each(|&t| used[t] = true);
                            (if alone { &mut groups } else { &mut maybe }).push(Group { block: k, ..g });
                            low += 16;
                        }
                        _ => low += size,
                    }
                }
            }
            together(&mut maybe);
            groups.append(&mut maybe);
        }
        if groups.is_empty() {
            return 0;
        }
        self.write(b, out, &groups);
        std::mem::swap(b, out);
        clean(b, out, &mut self.uses);
        groups.len()
    }

    /// The group, and whether it is worth it alone.
    fn group(&self, b: &Body, start: u32, stores: &[u32]) -> Option<(Group, bool)> {
        let (first, last) = (*stores.iter().min()?, *stores.iter().max()?);
        let from = start.max(last.saturating_sub(FAR));
        if first < from {
            return None;
        }
        let mut t = Tree { b, uses: &self.uses, touch: &self.touch, whole: false, from, to: last, made: vec![], nodes: vec![], loads: vec![], gain: stores.len() as i32 - 1 };
        let ty = b.insts[stores[0] as usize].ty;
        let root = t.node(stores.iter().map(|&v| b.insts[v as usize].b).collect(), ty, DEPTH)?;
        let gain = t.gain + t.nodes.iter().map(price).sum::<i32>();
        if gain <= 0 || !matches!(t.nodes[root as usize], Node::Op(..) | Node::Held(_)) {
            return None;
        }
        // Everything goes to where the last store is.
        let first = t.loads.iter().copied().min().map_or(first, |l| l.min(first));
        let meet = |w: u32, r: u32| meet(b, &self.touch, w, r);
        for v in first..last {
            let i = &b.insts[v as usize];
            match i.op {
                Op::Store if !stores.contains(&v) => {
                    if !plain(i) || t.loads.iter().any(|&l| l < v && !plant(57) && meet(v, l)) || stores.iter().any(|&s| s < v && !plant(58) && (meet(v, s) || meet(s, v))) {
                        return None;
                    }
                }
                Op::Load => {
                    if !plain(i) || stores.iter().any(|&s| s < v && !plant(59) && meet(s, v)) {
                        return None;
                    }
                }
                Op::Store | Op::Watch => {}
                _ if i.op.acts() => return None,
                _ => {}
            }
        }
        Some((Group { stores: stores.to_vec(), nodes: t.nodes, root, gain, block: 0 }, t.gain > 0))
    }

    fn write(&self, b: &Body, out: &mut Body, groups: &[Group]) {
        let mut gone = vec![NO; b.insts.len()];
        for (k, g) in groups.iter().enumerate() {
            g.stores.iter().for_each(|&s| gone[s as usize] = k as u32);
        }
        let mut early: Vec<(u32, Node)> = groups.iter().flat_map(|g| &g.nodes).filter_map(|n| match n {
            Node::Load(_, at) if *at != NO => Some((*at, *n)),
            _ => None,
        }).collect();
        early.sort_by_key(|x| x.0);
        early.dedup();
        let (mut early, mut there, mut block): (_, Vec<(Node, Ref)>, _) = (early.into_iter().peekable(), vec![], usize::MAX);
        rewrite(b, out, &mut |v, out, get| {
            while let Some((_, n)) = early.next_if(|x| x.0 == v) {
                if !there.iter().any(|x| x.0 == n) {
                    let new = make(b, &mut Out { body: out, place: b.place[v as usize] }, n, &[], get);
                    there.push((n, new));
                }
            }
            let g = groups.get(gone[v as usize] as usize)?;
            if g.stores.iter().any(|&s| s > v) {
                return Some(NONE);
            }
            let mut o = Out { body: out, place: b.place[v as usize] };
            if block != g.block {
                block = g.block;
                there.retain(|x| matches!(x.0, Node::Load(..)));
            }
            let mut done: Vec<Ref> = vec![];
            for n in &g.nodes {
                let new = there.iter().find(|x| x.0 == *n && price(n) > 0).map(|x| x.1);
                let new = new.unwrap_or_else(|| make(b, &mut o, *n, &done, get));
                if price(n) > 0 {
                    there.push((*n, new));
                }
                done.push(new);
            }
            let s = &b.insts[g.stores[0] as usize];
            Some(o.push(Op::Store, Ty::V128, s.aux, get(s.a), done[g.root as usize], s.c))
        });
    }
}

/// Lane `k` of the vector `x`.
pub(crate) fn lane(o: &mut Out, x: Ref, ty: Ty, k: u32) -> Ref {
    let half = k * ty.bytes() / 8;
    let h = o.push(Op::Half, Ty::I64, half as u16, x, NONE, 0);
    let h = o.shr(h, 8 * (k * ty.bytes() % 8));
    o.narrow(h, ty)
}
/// The vector whose lanes, all and in order, these are; as `lane` makes them.
fn whole(b: &Body, v: &[Ref], ty: Ty) -> Option<Ref> {
    if !matches!(ty, Ty::F32 | Ty::F64) {
        return None;
    }
    let at = |r: Ref, op: Op| value(r).map(|v| b.insts[v as usize]).filter(|i| i.op == op);
    let of = |r: Ref| {
        let (mut h, mut k) = (at(r, Op::Bits)?.a, 0);
        if ty == Ty::F32 {
            h = at(h, Op::Trunc).filter(|i| i.c == Ty::I64 as u32)?.a;
            if let Some(s) = at(h, Op::LShr) {
                (h, k) = (s.a, (known(b, s.b)? == 32) as u32);
                if k == 0 { return None }
            }
        }
        let i = at(h, Op::Half)?;
        Some((i.a, k + i.aux as u32 * 8 / ty.bytes()))
    };
    let first = of(v[0])?;
    v.iter().enumerate().all(|(k, &r)| of(r) == Some((first.0, k as u32))).then_some(first.0)
}

pub(crate) fn make(b: &Body, o: &mut Out, n: Node, done: &[Ref], get: &dyn Fn(Ref) -> Ref) -> Ref {
    match n {
        Node::Bits(x, y) => {
            let (x, y) = (o.int(x, 8), o.int(y, 8));
            o.push(Op::Join, Ty::V128, 0, x, y, 0)
        }
        Node::Same(r, ty) => {
            let x = get(r);
            match ty.bytes() {
                8 => {
                    let x = o.view(x, ty, Ty::I64);
                    o.push(Op::Join, Ty::V128, 0, x, x, 0)
                }
                4 => {
                    let x = o.view(x, ty, Ty::I32);
                    o.push(Op::Splat, Ty::V128, 0, x, NONE, Ty::I32 as u32)
                }
                _ => o.push(Op::Splat, Ty::V128, 0, x, NONE, ty as u32),
            }
        }
        Node::Two(x, y, ty) => {
            let (x, y) = (get(x), get(y));
            let (x, y) = (o.view(x, ty, Ty::I64), o.view(y, ty, Ty::I64));
            o.push(Op::Join, Ty::V128, 0, x, y, 0)
        }
        Node::Held(x) => get(x),
        Node::Four(v) => {
            let v = v.map(|x| {
                let x = get(x);
                let x = o.view(x, Ty::F32, Ty::I32);
                o.push(Op::Splat, Ty::V128, 0, x, NONE, Ty::I32 as u32)
            });
            let mut two = |x, y| o.push(Op::Vec, Ty::V128, number("punpckldq"), x, y, 0);
            let (x, y) = (two(v[0], v[2]), two(v[1], v[3]));
            two(x, y)
        }
        Node::Bytes(v) => {
            let mut sum = o.int(0, 8);
            let mut fixed = 0;
            for (x, n, at) in pieces(b, &v) {
                if let Some(c) = known(b, x) {
                    fixed |= (c & 0xff) << (8 * at);
                    continue;
                }
                let ty = b.insts[value(x).unwrap() as usize].ty;
                let mut x = get(x);
                let to = [Ty::I8, Ty::I8, Ty::I16, Ty::I16, Ty::I32][n as usize];
                if ty != to {
                    x = o.push(Op::Trunc, to, 0, x, NONE, ty as u32);
                }
                let x = o.widen(x, to);
                let x = o.shl(x, 8 * at);
                sum = o.or(sum, x);
            }
            let fixed = o.int(fixed, 8);
            sum = o.or(sum, fixed);
            let zero = o.int(0, 8);
            let x = o.push(Op::Join, Ty::V128, 0, sum, zero, 0);
            let zero = o.push(Op::Join, Ty::V128, 0, zero, zero, 0);
            let mut vec = |name, x, y| o.push(Op::Vec, Ty::V128, number(name), x, y, 0);
            let x = vec("punpcklbw", x, zero);
            let x = vec("punpcklwd", x, zero);
            vec("cvtdq2ps", x, x)
        }
        Node::Load(v, _) => {
            let i = &b.insts[v as usize];
            o.push(Op::Load, Ty::V128, i.aux, get(i.a), NONE, i.c)
        }
        Node::Op(v, x, y) => {
            let i = &b.insts[v as usize];
            let (x, y) = (done[x as usize], done[y as usize]);
            let w = i.ty.bytes().trailing_zeros() as usize;
            let mut vec = |name, x, y| o.push(Op::Vec, Ty::V128, name, x, y, 0);
            match i.op {
                Op::Add => vec(ADD[w], x, y),
                Op::Sub => vec(SUB[w], x, y),
                Op::FAdd | Op::FSub | Op::FMul | Op::FDiv => vec(FLOATS[(i.op as usize - Op::FAdd as usize) * 2 + (i.ty == Ty::F64) as usize], x, y),
                Op::Sqrt => vec(if i.ty == Ty::F32 { number("sqrtps") } else { number("sqrtpd") }, x, x),
                Op::FNeg => {
                    let s = if i.ty == Ty::F32 { 0x8000_0000_8000_0000 } else { 1 << 63 };
                    let s = o.int(s, 8);
                    let s = o.push(Op::Join, Ty::V128, 0, s, s, 0);
                    o.push(Op::Xor, Ty::V128, 0, x, s, 0)
                }
                op => o.push(op, Ty::V128, 0, x, y, 0),
            }
        }
    }
}
