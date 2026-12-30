//! Floats that travel through a loop side by side, as the four sums of a pixel, become one vector parameter.
//!
//! Start: four f32 or two f64 parameters in a row at the head of a loop. Every edge that brings values to them brings one vector instead,
//! and every block that gets the same values as parameters in a row gets the vector too, so that nothing is taken apart in the loop.
//! The new values are made beside the old ones, at the end of the block; what is still needed alone is taken out of the vector where it is
//! needed, and old instructions without a use go. So the estimate below decides about speed only. No operation changes its order or its
//! operands, so floats stay the same bit for bit.
//!
//! Source: the groups and their operands come from `sides`; bundles over loop parameters and the estimate are our own.
use crate::hoist::Loops;
use crate::sides::{Node, Tree, bytes_cost, clean, lane, make, pieces, value};
use crate::tidy::{Out, plant};
use crate::touch::Touch;
use form::*;

const NO: u32 = u32::MAX;
const NONE: Ref = Ref::NONE;
const DEPTH: u32 = 12;
const FAR: u32 = 256;
/// Names a vector of `Work::held` in a node.
const HELD: u32 = 1 << 31;
const MOST: usize = 16;

/// One way into a block: the instruction at its end, where its arguments start in the list, and how many there are.
struct Edge {
    from: u32,
    to: u32,
    at: u32,
    n: u32,
    good: bool,
}
/// Values that are one vector.
struct Held {
    of: Vec<Ref>,
    ty: Ty,
    /// The block with the parameters, or the one that makes the values.
    block: u32,
    param: bool,
}
/// The vectors made at the end of a block.
struct End {
    block: u32,
    nodes: Vec<Node>,
    /// The first argument that becomes a vector: position in the list, node, and how many it replaces.
    args: Vec<(u32, u32, u32)>,
    /// Values of `held` made here, and their nodes.
    roots: Vec<(u32, u32)>,
    /// Nodes that a loop behind this block needs, and their names in `held`.
    early: Vec<(Node, u32)>,
}
#[derive(Default)]
struct Work {
    held: Vec<Held>,
    ends: Vec<End>,
    /// Block, value, vector and lane: single values needed behind the block that makes them.
    out: Vec<(u32, u32, u32, u32)>,
}
#[derive(Default)]
pub struct Bundle {
    touch: Touch,
    loops: Loops,
    uses: Vec<u32>,
}

fn block_of(b: &Body, v: u32) -> u32 {
    b.blocks.partition_point(|q| q.end <= v) as u32
}
/// The parameters in a row that these values are, as block and first number.
fn params(b: &Body, v: &[Ref]) -> Option<(u32, u32)> {
    let first = value(v[0])?;
    if b.insts[first as usize].op != Op::Param || (1..v.len()).any(|k| v[k] != Ref::value(first + k as u32)) {
        return None;
    }
    let k = block_of(b, first);
    let q = b.blocks[k as usize];
    (k > 0 && q.landing == 0 && first + v.len() as u32 <= q.start + q.params as u32).then_some((k, first - q.start))
}

impl Bundle {
    /// Returns how many loops got one.
    pub fn run(&mut self, b: &mut Body, out: &mut Body) -> usize {
        let many = |b: &Body, q: &Block| {
            let floats = |ty| (q.start..q.start + q.params as u32).filter(|&v| b.insts[v as usize].ty == ty).take(4).count();
            floats(Ty::F32) == 4 || floats(Ty::F64) >= 2
        };
        if !b.blocks.iter().any(|q| q.params > 1 && many(b, q)) || !self.loops.read(b) || !self.loops.heads.iter().any(|&h| many(b, &b.blocks[h as usize])) {
            return 0;
        }
        let mut edges = vec![];
        for (k, q) in b.blocks.iter().enumerate() {
            let i = &b.insts[q.end as usize - 1];
            let l = b.list(i.c).as_ptr() as usize;
            b.edges(i, |to, args, _, _| edges.push(Edge { from: k as u32, to, at: ((args.as_ptr() as usize - l) / 4) as u32, n: args.len() as u32, good: matches!(i.op, Op::Jump | Op::Branch) }));
        }
        b.count_uses(&mut self.uses);
        self.touch.read(b);
        let mut works: Vec<Work> = vec![];
        for &h in &self.loops.heads {
            let q = b.blocks[h as usize];
            let mut v = q.start;
            while v < q.start + q.params as u32 {
                let ty = b.insts[v as usize].ty;
                let n = if ty.is_float() { 16 / ty.bytes() } else { 0 };
                let fits = n > 0 && v + n <= q.start + q.params as u32 && (v..v + n).all(|w| b.insts[w as usize].ty == ty);
                let taken = |v: u32| works.iter().flat_map(|w| &w.held).any(|x| x.of.contains(&Ref::value(v)));
                if !fits || (v..v + n).any(taken) {
                    v += 1;
                    continue;
                }
                if let Some(w) = self.follow(b, &edges, h, v - q.start, n, ty)
                    && !w.held.iter().any(|x| x.of.iter().any(|r| value(*r).is_some_and(taken)))
                {
                    works.push(w);
                    v += n;
                } else {
                    v += 1;
                }
            }
        }
        if works.is_empty() {
            return 0;
        }
        let made = works.len();
        write(b, out, &works);
        std::mem::swap(b, out);
        clean(b, out, &mut self.uses);
        made
    }

    /// Everything that becomes a vector with these parameters, if it is worth it.
    fn follow(&self, b: &Body, edges: &[Edge], head: u32, first: u32, n: u32, ty: Ty) -> Option<Work> {
        let mut w = Work::default();
        let group = |k: u32, j: u32| (0..n).map(|x| Ref::value(b.blocks[k as usize].start + j + x)).collect::<Vec<_>>();
        w.held.push(Held { of: group(head, first), ty, block: head, param: true });
        // An argument list may become shorter only if all ways into the block can.
        let open = |k: u32| k > 0 && b.blocks[k as usize].landing == 0 && edges.iter().all(|e| e.to != k || e.good);
        let args = |e: &Edge, j: u32| b.list(b.insts[b.blocks[e.from as usize].end as usize - 1].c)[(e.at + j) as usize..][..n as usize].iter().map(|&r| Ref(r)).collect::<Vec<_>>();
        let mut at = 0;
        while at < w.held.len() {
            if w.held.len() > MOST {
                return None;
            }
            let (block, param, of) = (w.held[at].block, w.held[at].param, w.held[at].of.clone());
            at += 1;
            let mut found: Vec<(u32, u32)> = vec![];
            if param {
                if !open(block) {
                    return None;
                }
                let j = value(of[0])? - b.blocks[block as usize].start;
                for e in edges.iter().filter(|e| e.to == block) {
                    let v = args(e, j);
                    if let Some(p) = params(b, &v) {
                        if open(p.0) {
                            found.push(p);
                        }
                        continue;
                    }
                    let q = b.blocks[e.from as usize];
                    let own = v.iter().all(|r| value(*r).is_some_and(|x| (q.start + q.params as u32..q.end).contains(&x)));
                    if own && (1..v.len()).all(|k| !v[..k].contains(&v[k])) && !w.held.iter().any(|x| x.of == v) {
                        w.held.push(Held { of: v, ty, block: e.from, param: false });
                    }
                }
            }
            for e in edges.iter().filter(|e| e.good && e.n >= n) {
                let l = b.list(b.insts[b.blocks[e.from as usize].end as usize - 1].c);
                for j in 0..=e.n - n {
                    if l[(e.at + j) as usize] == of[0].0 && args(e, j) == of && open(e.to) {
                        found.push((e.to, j));
                    }
                }
            }
            for (k, j) in found {
                let of = group(k, j);
                if w.held.iter().any(|x| x.of == of) {
                    continue;
                }
                if w.held.iter().any(|x| x.param && x.of.iter().any(|r| of.contains(r))) {
                    return None;
                }
                w.held.push(Held { of, ty, block: k, param: true });
            }
        }
        // A value in two vectors would need two names.
        for (k, x) in w.held.iter().enumerate() {
            if !x.param && w.held[..k].iter().any(|y| y.of.iter().any(|r| x.of.contains(r))) {
                return None;
            }
        }
        self.ends(b, edges, n, ty, &mut w)?;
        self.worth(b, &mut w).then_some(w)
    }

    /// What each block has to make at its end.
    fn ends(&self, b: &Body, edges: &[Edge], n: u32, ty: Ty, w: &mut Work) -> Option<()> {
        let groups: Vec<(u32, u32)> = w.held.iter().filter(|x| x.param).map(|x| (x.block, value(x.of[0]).unwrap() - b.blocks[x.block as usize].start)).collect();
        let mut from: Vec<u32> = edges.iter().filter(|e| groups.iter().any(|g| g.0 == e.to)).map(|e| e.from).collect();
        from.dedup();
        for k in from {
            let q = b.blocks[k as usize];
            let to = q.end - 1;
            let start = (q.start + q.params as u32).max(to.saturating_sub(FAR));
            let mut t = Tree { b, uses: &self.uses, touch: &self.touch, whole: true, from: start, to, made: vec![], nodes: vec![], loads: vec![], gain: 0 };
            for (x, h) in w.held.iter().enumerate().filter(|x| x.1.param || x.1.block != k) {
                t.made.push((h.of.clone(), t.nodes.len() as u32));
                t.nodes.push(Node::Held(Ref(HELD + x as u32)));
            }
            let mut end = End { block: k, nodes: vec![], args: vec![], roots: vec![], early: vec![] };
            for e in edges.iter().filter(|e| e.from == k) {
                for g in groups.iter().filter(|g| g.0 == e.to) {
                    let v: Vec<Ref> = b.list(b.insts[to as usize].c)[(e.at + g.1) as usize..][..n as usize].iter().map(|&r| Ref(r)).collect();
                    let x = t.node(v.clone(), ty, DEPTH)?;
                    end.args.push((e.at + g.1, x, n));
                    if let Some(h) = w.held.iter().position(|h| !h.param && h.block == k && h.of == v) && !end.roots.iter().any(|r| r.0 == h as u32) {
                        end.roots.push((h as u32, x));
                    }
                }
            }
            end.nodes = t.nodes;
            w.ends.push(end);
        }
        // What does not change in the loop is made in front of it.
        for x in 0..w.ends.len() {
            let h = self.loops.inner[w.ends[x].block as usize];
            if h == NO {
                continue;
            }
            let mut ways = edges.iter().filter(|e| e.to == h && e.from < h);
            let (Some(e), None) = (ways.next(), ways.next()) else { continue };
            for j in 0..w.ends[x].nodes.len() {
                let node = w.ends[x].nodes[j];
                let still = |r: Ref| value(r).is_none_or(|v| v < b.blocks[h as usize].start);
                let good = match node {
                    Node::Bits(..) => true,
                    Node::Same(r, _) => still(r) || plant(131),
                    Node::Two(r, s, _) => still(r) && still(s),
                    Node::Four(r) | Node::Bytes(r) => r.iter().all(|r| still(*r)),
                    _ => false,
                };
                if !e.good || !good {
                    continue;
                }
                let at = match w.ends.iter().position(|y| y.block == e.from) {
                    Some(at) => at,
                    None => {
                        w.ends.push(End { block: e.from, nodes: vec![], args: vec![], roots: vec![], early: vec![] });
                        w.ends.len() - 1
                    }
                };
                let name = match w.ends[at].early.iter().find(|y| y.0 == node) {
                    Some(y) => y.1,
                    None => {
                        w.held.push(Held { of: vec![], ty, block: e.from, param: false });
                        w.ends[at].early.push((node, w.held.len() as u32 - 1));
                        w.held.len() as u32 - 1
                    }
                };
                w.ends[x].nodes[j] = Node::Held(Ref(HELD + name));
            }
        }
        Some(())
    }

    /// Counts what goes and what comes, each as often as its loops may run.
    fn worth(&self, b: &Body, w: &mut Work) -> bool {
        let often = |k: u32| {
            let (mut h, mut n) = (self.loops.inner[k as usize], 1i64);
            while h != NO && n < 512 {
                n *= 8;
                h = self.loops.parent[h as usize];
            }
            if b.blocks[k as usize].cold != 0 { 0 } else { n }
        };
        let mut uses = self.uses.clone();
        let mut cost = 0;
        for e in &w.ends {
            for n in e.nodes.iter().chain(e.early.iter().map(|x| &x.0)) {
                let refs = match n {
                    Node::Same(r, _) => vec![*r],
                    Node::Two(r, s, _) => vec![*r, *s],
                    Node::Four(r) => r.to_vec(),
                    Node::Bytes(r) => pieces(b, r).iter().map(|p| p.0).collect(),
                    Node::Load(v, _) => vec![b.insts[*v as usize].a],
                    _ => vec![],
                };
                refs.iter().filter_map(|r| value(*r)).filter(|v| *v < HELD).for_each(|v| uses[v as usize] += 1);
                cost += often(e.block) * match n {
                    Node::Held(_) => 0,
                    Node::Op(..) | Node::Load(..) | Node::Bits(..) => 1,
                    Node::Same(..) => 2,
                    Node::Two(..) => 3,
                    Node::Four(..) => 7,
                    Node::Bytes(r) => bytes_cost(b, r) as i64,
                };
            }
            let l = b.list(b.insts[b.blocks[e.block as usize].end as usize - 1].c);
            for a in &e.args {
                l[a.0 as usize..][..a.2 as usize].iter().filter_map(|&r| value(Ref(r))).for_each(|v| uses[v as usize] -= 1);
            }
        }
        // Values made for an edge that other blocks need alone.
        let roots: Vec<(u32, u32, u32, u32)> = w.held.iter().enumerate().filter(|x| !x.1.param).flat_map(|(h, x)| x.of.iter().enumerate().map(move |(k, r)| (value(*r).unwrap(), h as u32, k as u32, x.block))).collect();
        if roots.iter().any(|r| uses[r.0 as usize] > 0) {
            for (k, q) in b.blocks.iter().enumerate() {
                let mut see = |r: Ref| {
                    let Some(v) = value(r) else { return };
                    let Some(x) = roots.iter().find(|x| x.0 == v && x.3 != k as u32) else { return };
                    uses[v as usize] -= 1;
                    if !w.out.iter().any(|y| (y.0, y.1) == (k as u32, v)) {
                        w.out.push((k as u32, v, x.1, x.2));
                        cost += 2 * often(k as u32);
                    }
                };
                for v in q.start..q.end {
                    let i = &b.insts[v as usize];
                    if i.op == Op::Watch {
                        continue;
                    }
                    let [x, y, z] = i.op.operands();
                    [(x, i.a), (y, i.b), (z, Ref(i.c))].iter().filter(|r| r.0).for_each(|r| see(r.1));
                    if i.op.has_list() {
                        let l = b.list(i.c);
                        let gone = |x: usize| v + 1 == q.end && w.ends.iter().any(|e| e.block == k as u32 && e.args.iter().any(|a| (a.0 as usize..(a.0 + a.2) as usize).contains(&x)));
                        b.list_operands(i, |x| if !gone(x) { see(Ref(l[x])) });
                    }
                }
            }
        }
        let mut saved = 0;
        for (k, q) in b.blocks.iter().enumerate().rev() {
            for v in (q.start + q.params as u32..q.end).rev() {
                let i = &b.insts[v as usize];
                if uses[v as usize] > 0 || i.op.acts() || i.op.has_list() || i.op == Op::Load && i.aux & (Mem::ORDER | Mem::VOLATILE) != 0 {
                    continue;
                }
                // A conversion clears its register first.
                saved += often(k as u32) * if i.op == Op::IToF { 2 } else { 1 };
                let [x, y, z] = i.op.operands();
                for (read, r) in [(x, i.a), (y, i.b), (z, Ref(i.c))] {
                    // A lane extracted in this block already replaced the scalar use above.
                    if read && let Some(u) = value(r) && !w.out.iter().any(|x| (x.0, x.1) == (k as u32, u)) {
                        uses[u as usize] -= 1;
                    }
                }
            }
        }
        for x in w.held.iter().filter(|x| x.param) {
            cost += 2 * often(x.block) * x.of.iter().filter(|r| uses[value(**r).unwrap() as usize] > 0).count() as i64;
        }
        saved > cost
    }
}

fn write(b: &Body, out: &mut Body, works: &[Work]) {
    crate::pick::tables(b, out);
    let mut map = vec![NONE; b.insts.len()];
    let mut vecs: Vec<Vec<Ref>> = works.iter().map(|w| vec![NONE; w.held.len()]).collect();
    for (k, q) in b.blocks.iter().enumerate() {
        out.begin(q.cold != 0, false);
        out.blocks.last_mut().unwrap().landing = q.landing;
        let first = q.start + q.params as u32;
        let mut groups = vec![];
        for (n, w) in works.iter().enumerate() {
            groups.extend(w.held.iter().enumerate().filter(|x| x.1.param && x.1.block == k as u32).map(|(h, x)| (n, h, value(x.of[0]).unwrap(), x.of.len() as u32, x.ty)));
        }
        // The old names of what this block takes out of a vector.
        let mut back: Vec<(u32, Ref)> = vec![];
        for v in q.start..=q.end {
            if v == first {
                for &(n, h, from, len, ty) in &groups {
                    let mut o = Out { body: out, place: b.place[from as usize] };
                    for k in 0..len {
                        map[(from + k) as usize] = lane(&mut o, vecs[n][h], ty, if plant(132) { len - 1 - k } else { k });
                    }
                }
                for (n, w) in works.iter().enumerate() {
                    for x in w.out.iter().filter(|x| x.0 == k as u32) {
                        let mut o = Out { body: out, place: b.place[v as usize] };
                        let new = lane(&mut o, vecs[n][x.2 as usize], w.held[x.2 as usize].ty, x.3);
                        back.push((x.1, std::mem::replace(&mut map[x.1 as usize], new)));
                    }
                }
            }
            if v == q.end {
                break;
            }
            if let Some(&(n, h, from, ..)) = groups.iter().find(|g| (g.2..g.2 + g.3).contains(&v)) {
                if v == from {
                    vecs[n][h] = out.push(Inst { op: Op::Param, ty: Ty::V128, aux: 0, a: NONE, b: NONE, c: 0 }, b.place[v as usize]);
                }
                continue;
            }
            let mut i = b.insts[v as usize];
            let mut args: Vec<(u32, Ref, u32)> = vec![];
            if v + 1 == q.end {
                for (n, w) in works.iter().enumerate() {
                    for e in w.ends.iter().filter(|e| e.block == k as u32) {
                        let mut o = Out { body: out, place: b.place[v as usize] };
                        let get = |r: Ref| value(r).map_or(r, |v| map[v as usize]);
                        let mut done: Vec<Ref> = vec![];
                        for x in &e.nodes {
                            let new = match x {
                                Node::Held(r) if r.0 >= HELD && ((r.0 - HELD) as usize) < vecs[n].len() => vecs[n][(r.0 - HELD) as usize],
                                x => make(b, &mut o, *x, &done, &get),
                            };
                            done.push(new);
                        }
                        e.args.iter().for_each(|a| args.push((a.0, done[a.1 as usize], a.2)));
                        e.roots.iter().for_each(|r| vecs[n][r.0 as usize] = done[r.1 as usize]);
                        for (x, h) in &e.early {
                            vecs[n][*h as usize] = make(b, &mut o, *x, &[], &get);
                        }
                    }
                }
            }
            let get = |r: Ref| value(r).map_or(r, |v| map[v as usize]);
            let [x, y, z] = i.op.operands();
            if x {
                i.a = get(i.a);
            }
            if y {
                i.b = get(i.b);
            }
            if z {
                i.c = get(Ref(i.c)).0;
            }
            if i.op.has_list() {
                let mut l = b.list(i.c).to_vec();
                b.list_operands(&i, |k| l[k] = get(Ref(l[k])).0);
                args.sort_by_key(|a| std::cmp::Reverse(a.0));
                for (at, new, n) in args {
                    let mut count = 0;
                    b.edges(&b.insts[v as usize], |_, x, _, _| {
                        let first = (x.as_ptr() as usize - b.list(b.insts[v as usize].c).as_ptr() as usize) / 4;
                        if (first..first + x.len()).contains(&(at as usize)) {
                            count = first - 1;
                        }
                    });
                    l[count] -= n - 1;
                    l.splice(at as usize..(at + n) as usize, [new.0]);
                }
                i.c = out.add_list(&l);
            }
            map[v as usize] = out.push(i, b.place[v as usize]);
            if let Some(&f) = b.fact_of.get(v as usize) && f != 0 {
                out.fact_of.resize(map[v as usize].0 as usize, 0);
                out.fact_of.push(f);
            }
        }
        out.end();
        back.into_iter().for_each(|(v, old)| map[v as usize] = old);
    }
    if !b.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
}
