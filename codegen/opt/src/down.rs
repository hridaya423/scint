//! What only later blocks need is made in the nearest one that stands above all uses, and never inside a loop that it was not in. Rust's iterators
//! step before the body runs: every way out of the loop would pay for the step, and the old and the new counter would live side by side.
//! Source: the idea is the sinking half of partial dead code elimination (Knoop, Ruething, Steffen 1994); the place is the
//! lowest common ancestor in the dominator tree (Click, Global Code Motion, Global Value Numbering, 1995).
use crate::hoist::Loops;
use crate::pick::{know, put, tables};
use crate::tidy::plant;
use form::*;

const NONE: Ref = Ref::NONE;
const NO: u32 = u32::MAX;

#[derive(Default)]
pub struct Down {
    loops: Loops,
    block: Vec<u32>,
    idom: Vec<u32>,
    /// By first block of a loop: the last one that jumps back.
    latch: Vec<u32>,
    /// By value: the lowest block above all uses, and in front of what it would stand there.
    uses: Vec<(u32, u32)>,
    /// What moves: in front of which instruction, and which.
    moved: Vec<(u32, u32)>,
}

fn may(b: &Body, v: usize) -> bool {
    let i = &b.insts[v];
    !(i.op.acts() || matches!(i.op, Op::Load | Op::Second | Op::Cmp | Op::SlotAddr | Op::ThreadAddr | Op::TagOf | Op::Same)) && b.insts.get(v + 1).is_none_or(|j| j.op != Op::Second)
}

/// The lowest block that stands above both.
fn above(idom: &[u32], mut x: u32, mut y: u32) -> u32 {
    while x != y {
        if x > y {
            x = idom[x as usize];
        } else {
            y = idom[y as usize];
        }
        // Nobody comes into a block without one.
        if x == NO || y == NO {
            return x.min(y);
        }
    }
    x
}

impl Down {
    /// Returns how many moved. If none did, `b` is as it was.
    pub fn run(&mut self, b: &mut Body, out: &mut Body) -> usize {
        self.moved.clear();
        if b.blocks.len() < 2 {
            return 0;
        }
        let mut back = false;
        for (k, q) in b.blocks.iter().enumerate() {
            b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| back |= to as usize <= k);
        }
        if back && !self.loops.read(b) {
            return 0;
        }
        self.block.clear();
        self.block.resize(b.insts.len(), 0);
        for (k, q) in b.blocks.iter().enumerate() {
            self.block[q.start as usize..q.end as usize].fill(k as u32);
        }
        self.idom.clear();
        self.idom.resize(b.blocks.len(), NO);
        self.idom[0] = 0;
        self.latch.clear();
        self.latch.resize(b.blocks.len(), NO);
        for (k, q) in b.blocks.iter().enumerate().filter(|_| !plant(125)) {
            if self.idom[k] == NO {
                continue;
            }
            b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| {
                let have = self.idom[to as usize];
                if to as usize <= k {
                    self.latch[to as usize] = k as u32;
                } else {
                    self.idom[to as usize] = if have == NO { k as u32 } else { above(&self.idom, have, k as u32) };
                }
            });
        }
        self.uses.clear();
        self.uses.resize(b.insts.len(), (NO, NO));
        for v in (0..b.insts.len()).rev() {
            let i = &b.insts[v];
            let (mut home, mut at) = (self.block[v], v as u32);
            if may(b, v) {
                let (mut to, mut first) = self.uses[v];
                while to != NO && to != home && back && self.deeper(home, to) {
                    to = self.idom[to as usize];
                    first = b.blocks[to as usize].end - 1;
                }
                if to != home && to != NO && self.fits(b, i, home, to, back) {
                    // A comparison stays in front of the branch that asks for it.
                    let q = b.blocks[to as usize];
                    if first + 1 == q.end && first > q.start + q.params as u32 && b.insts[first as usize - 1].op == Op::Cmp {
                        first -= 1;
                    }
                    self.moved.push((first, v as u32));
                    self.block[v] = to;
                    (home, at) = (to, first);
                }
            }
            if i.op == Op::Watch {
                continue;
            }
            let (uses, idom) = (&mut self.uses, &self.idom);
            let mut read = |r: Ref| {
                if r == NONE {
                    return;
                }
                if let Kind::Value(x) = r.kind() {
                    let u = &mut uses[x as usize];
                    if u.0 == NO || u.0 == home {
                        *u = (home, if plant(126) && u.0 != NO { u.1 } else { u.1.min(at) });
                    } else {
                        let to = above(idom, u.0, home);
                        *u = (to, if to == home { at } else if to == u.0 { u.1 } else { b.blocks[to as usize].end - 1 });
                    }
                }
            };
            let [x, y, z] = i.op.operands();
            if x {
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
        }
        if self.moved.is_empty() {
            return 0;
        }
        self.moved.sort_unstable();
        self.write(b, out);
        self.moved.len()
    }

    /// `to` is in a loop that `from` is not in.
    fn deeper(&self, from: u32, to: u32) -> bool {
        let (f, t) = (self.loops.inner[from as usize], self.loops.inner[to as usize]);
        t != NO && !(f != NO && self.loops.within(f, t))
    }
    /// No two values live longer for one that lives shorter. One from outside of a loop lives in all of it.
    fn fits(&self, b: &Body, i: &Inst, from: u32, to: u32, loops: bool) -> bool {
        if b.blocks[to as usize].cold != 0 && b.blocks[from as usize].cold == 0 {
            return true;
        }
        let around = if loops && self.loops.inner[to as usize] == self.loops.inner[from as usize] { self.loops.inner[from as usize] } else { NO };
        // Not every round comes there, so less is done.
        if around != NO && above(&self.idom, to, self.latch[around as usize]) != to {
            return true;
        }
        let longer = |x: u32| {
            let k = self.block[x as usize];
            self.uses[x as usize].0 != to && !(around != NO && self.loops.inner[k as usize] != around && k < around)
        };
        let [x, y, z] = i.op.operands();
        let is = |on: bool, r: Ref| on && r != NONE && matches!(r.kind(), Kind::Value(x) if longer(x));
        let (p, q, r) = (is(x, i.a), is(y, i.b) && !(x && i.a == i.b), is(z, Ref(i.c)));
        p as u32 + q as u32 + r as u32 <= 1
    }

    fn write(&mut self, b: &mut Body, out: &mut Body) {
        tables(b, out);
        let to: Vec<u32> = (0..b.blocks.len() as u32).collect();
        let mut map = vec![NONE; b.insts.len()];
        let mut goes = vec![false; b.insts.len()];
        self.moved.iter().for_each(|m| goes[m.1 as usize] = true);
        let mut at = 0;
        for k in 0..b.blocks.len() {
            let q = b.blocks[k];
            out.begin(q.cold != 0, false);
            out.blocks.last_mut().unwrap().landing = q.landing;
            for v in q.start..q.end {
                while let Some(&(_, w)) = self.moved.get(at).filter(|m| m.0 == v) {
                    let r = put(b, w, &mut map, &to, out);
                    know(out, r, b.fact_of.get(w as usize));
                    at += 1;
                }
                if !goes[v as usize] {
                    // A debugger's variable may stand where the value does not come any more: then it has none.
                    let i = b.insts[v as usize];
                    if i.op == Op::Watch && i.a != NONE && matches!(i.a.kind(), Kind::Value(x) if goes[x as usize] && above(&self.idom, self.block[x as usize], self.block[v as usize]) != self.block[x as usize]) {
                        b.insts[v as usize].a = NONE;
                    }
                    let r = put(b, v, &mut map, &to, out);
                    know(out, r, b.fact_of.get(v as usize));
                }
            }
            out.end();
        }
        if !out.fact_of.is_empty() {
            out.fact_of.resize(out.insts.len(), 0);
        }
        std::mem::swap(b, out);
    }
}
