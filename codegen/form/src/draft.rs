//! For a builder that opens blocks and adds to them in any order, as rustc's traits do. `finish` writes the ordered body.
use crate::*;

const NONE: u32 = u32::MAX;

#[derive(Default)]
pub struct Draft {
    /// Tables, lists and instructions in the order in which they came. Its `blocks` hold only the marks.
    pub body: Body,
    /// Pieces of blocks: block, first instruction. A piece ends where the next one starts.
    pieces: Vec<(u32, u32)>,
    /// The piece that goes on with the block of this one.
    chain: Vec<u32>,
    /// First and last piece of each block.
    ends: Vec<(u32, u32)>,
    order: Vec<u32>,
    stack: Vec<(u32, u32)>,
    next: Vec<u32>,
    number: Vec<u32>,
    map: Vec<Ref>,
}

impl Draft {
    pub fn clear(&mut self) {
        self.body.clear();
        self.pieces.clear();
    }
    pub fn block(&mut self, cold: bool, landing: bool) -> u32 {
        self.body.blocks.push(Block { cold: cold as u8, landing: landing as u8, ..Block::default() });
        self.body.blocks.len() as u32 - 1
    }
    /// Adds to the end of `block`. Slot addresses may stand anywhere; they move to the first block.
    pub fn push(&mut self, block: u32, i: Inst, place: u32) -> Ref {
        if self.pieces.last().is_none_or(|p| p.0 != block) {
            self.pieces.push((block, self.body.insts.len() as u32));
        }
        self.body.push(i, place)
    }
    /// A call that ends `block`. Its results get a small block of their own that goes on to `then`, because `then` may have other
    /// ways in. A later pass joins the two if not.
    pub fn invoke(&mut self, block: u32, callee: Ref, sig: Ref, args: &[Ref], then: u32, landing: u32, truth: [bool; 2], place: u32) -> [Ref; 2] {
        let s = *self.body.sig(&Inst { op: Op::Invoke, ty: Ty::None, aux: 0, a: callee, b: sig, c: 0 });
        let mut to = then;
        let mut results = [Ref::NONE; 2];
        if s.results > 0 {
            to = self.block(false, false);
            for (k, r) in results.iter_mut().enumerate().take(s.results as usize) {
                let ty = self.body.sig_results(&s)[k].ty;
                *r = self.push(to, Inst { op: Op::Param, ty, aux: 0, a: Ref::NONE, b: Ref::NONE, c: k as u32 }, place);
            }
            for (r, _) in results.iter_mut().zip(truth).filter(|(_, t)| *t) {
                let one = self.body.int(1);
                *r = self.push(to, Inst { op: Op::And, ty: Ty::I8, aux: 0, a: *r, b: one, c: 0 }, place);
            }
            let c = self.body.add_list(&[then, 0]);
            self.push(to, Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c }, place);
        }
        let c = self.body.lists.len() as u32;
        self.body.lists.push(args.len() as u32 + 5);
        self.body.lists.push(args.len() as u32);
        self.body.lists.extend(args.iter().map(|r| r.0));
        self.body.lists.extend([to, 0, landing, 0]);
        self.push(block, Inst { op: Op::Invoke, ty: Ty::None, aux: s.results, a: callee, b: sig, c }, place);
        results
    }

    /// Writes the blocks that block 0 reaches, each after all blocks that it depends on, and the normal way right after a call.
    pub fn finish(&mut self, out: &mut Body) {
        out.clear();
        let d = &self.body;
        let n = d.insts.len() as u32;
        // The pieces of each block as a chain, in the order in which they came.
        self.ends.clear();
        self.ends.resize(d.blocks.len(), (NONE, NONE));
        self.chain.clear();
        self.chain.resize(self.pieces.len(), NONE);
        for (k, p) in self.pieces.iter().enumerate() {
            let (first, last) = &mut self.ends[p.0 as usize];
            if *first == NONE {
                *first = k as u32;
            } else {
                self.chain[*last as usize] = k as u32;
            }
            *last = k as u32;
        }
        let end = |piece: u32| self.pieces.get(piece as usize + 1).map_or(n, |q| q.1);

        // Depth first with the successors on one shared stack; the last successor is visited first.
        self.number.clear();
        self.number.resize(d.blocks.len(), NONE);
        self.order.clear();
        self.stack.clear();
        self.next.clear();
        let ends = &self.ends;
        let open = |b: u32, next: &mut Vec<u32>, stack: &mut Vec<(u32, u32)>, number: &mut [u32]| {
            number[b as usize] = 0;
            stack.push((b, next.len() as u32));
            let last = ends[b as usize].1;
            if last != NONE {
                d.edges(&d.insts[end(last) as usize - 1], |to, _, _, _| next.push(to));
            }
        };
        open(0, &mut self.next, &mut self.stack, &mut self.number);
        while let Some(&(b, from)) = self.stack.last() {
            if self.next.len() as u32 > from {
                let to = self.next.pop().unwrap();
                if self.number[to as usize] == NONE {
                    open(to, &mut self.next, &mut self.stack, &mut self.number);
                }
            } else {
                self.stack.pop();
                self.order.push(b);
            }
        }
        self.order.reverse();
        self.order.iter().enumerate().for_each(|(k, &b)| self.number[b as usize] = k as u32);

        d.copy_tables(out);
        out.insts.reserve_exact(n as usize);
        out.place.reserve_exact(n as usize);
        out.blocks.reserve_exact(self.order.len());
        out.lists.reserve_exact(d.lists.len());
        self.map.clear();
        self.map.resize(n as usize, Ref::NONE);
        let facts = !d.fact_of.is_empty();
        let number = &self.number;
        let put = |v: u32, i: Inst, out: &mut Body, map: &mut [Ref]| {
            let mut i = i;
            if i.op == Op::Same {
                map[v as usize] = renamed(map, i.a);
                return;
            }
            let [a, b, c] = i.op.operands();
            if a {
                i.a = renamed(map, i.a);
            }
            if b {
                i.b = renamed(map, i.b);
            }
            if c {
                i.c = renamed(map, Ref(i.c)).0;
            }
            if i.op.has_list() {
                i.c = copy_list(d, &i, map, number, &mut out.lists);
            }
            map[v as usize] = out.push(i, d.place[v as usize]);
            if facts {
                out.fact_of.push(d.fact_of.get(v as usize).copied().unwrap_or(0));
            }
        };
        for (k, &b) in self.order.iter().enumerate() {
            let mark = d.blocks[b as usize];
            out.begin(mark.cold != 0, false);
            out.blocks.last_mut().unwrap().landing = mark.landing;
            let mut slots = k == 0;
            let mut piece = self.ends[b as usize].0;
            while piece != NONE {
                for v in self.pieces[piece as usize].1..end(piece) {
                    let i = d.insts[v as usize];
                    if slots && i.op != Op::Param {
                        slots = false;
                        d.insts.iter().enumerate().filter(|s| s.1.op == Op::SlotAddr).for_each(|(s, &i)| put(s as u32, i, out, &mut self.map));
                    }
                    if i.op != Op::SlotAddr {
                        put(v, i, out, &mut self.map);
                    }
                }
                piece = self.chain[piece as usize];
            }
            out.end();
        }
    }
}

/// Copies the list of `i` with its new operands and blocks; gives its new place.
fn copy_list(d: &Body, i: &Inst, map: &[Ref], number: &[u32], lists: &mut Vec<u32>) -> u32 {
    let l = d.list(i.c);
    let at = lists.len() as u32;
    lists.push(l.len() as u32);
    let value = |&r: &u32| renamed(map, Ref(r)).0;
    let edge = |k: usize, lists: &mut Vec<u32>| {
        let end = k + 2 + l[k + 1] as usize;
        lists.extend_from_slice(&[number[l[k] as usize], l[k + 1]]);
        lists.extend(l[k + 2..end].iter().map(value));
        end
    };
    match i.op {
        Op::Call | Op::Return => lists.extend(l.iter().map(value)),
        Op::Jump | Op::Branch => {
            let mut k = 0;
            while k < l.len() {
                k = edge(k, lists);
            }
        }
        Op::Invoke => {
            let n = 1 + l[0] as usize;
            lists.push(l[0]);
            lists.extend(l[1..n].iter().map(value));
            let k = edge(n, lists);
            edge(k, lists);
        }
        Op::Switch => {
            let mut k = edge(0, lists);
            while k < l.len() {
                lists.push(value(&l[k]));
                k = edge(k + 1, lists);
            }
        }
        _ => lists.extend_from_slice(l),
    }
    at
}
