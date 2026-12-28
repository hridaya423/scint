//! The step of a loop's counter stands behind the last use of the counter. Rust's iterators step first and then use the old value, so both
//! would live at once: a second register, a move back to the head, and a jump for the block with that move. Runs right before `near`.
//! Source: our own; the reason is the usual one for joining a value with the parameter it becomes (Sreedhar and others 1999).
use crate::hoist::Loops;
use crate::pick::{know, put, tables};
use crate::tidy::{known, low, plant};
use form::*;

const NONE: Ref = Ref::NONE;
const NO: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct Step {
    /// What the parameter becomes.
    new: u32,
    head: u32,
    block: u32,
    /// The last use of the old one in that block, and the first use of the new one there.
    last: u32,
    first: u32,
    /// A test for equality with a number, asked of the old one, that the new one can answer.
    test: u32,
    good: bool,
}

impl Step {
    /// The old one is used behind the step, and nobody in between wants the new one.
    fn moves(&self, b: &Body) -> bool {
        self.last.max(if self.test == NO { 0 } else { self.test }) > self.new && (self.last < self.first || plant(97)) && self.last + 1 < b.blocks[self.block as usize].end
    }
}

#[derive(Default)]
pub struct Sink {
    loops: Loops,
    of: Vec<u32>,
    steps: Vec<Step>,
}

impl Sink {
    /// Returns how many steps moved.
    pub fn run(&mut self, b: &mut Body, out: &mut Body) -> usize {
        self.steps.clear();
        self.of.clear();
        self.of.resize(b.insts.len(), NO);
        for k in 0..b.blocks.len() as u32 {
            let (steps, of) = (&mut self.steps, &mut self.of);
            b.edges(&b.insts[b.blocks[k as usize].end as usize - 1], |h, args, _, _| {
                if h > k {
                    return;
                }
                for (j, &a) in args.iter().enumerate() {
                    let old = b.blocks[h as usize].start + j as u32;
                    let Kind::Value(new) = Ref(a).kind() else { continue };
                    let i = &b.insts[new as usize];
                    let block = b.blocks.partition_point(|q| q.end <= new) as u32;
                    if matches!(i.op, Op::Add | Op::Offset) && i.a == Ref::value(old) && !matches!(i.b.kind(), Kind::Value(_)) && block >= h && block <= k && of[old as usize] == NO && of[new as usize] == NO {
                        of[old as usize] = steps.len() as u32;
                        of[new as usize] = steps.len() as u32;
                        steps.push(Step { new, head: h, block, last: 0, first: NO, test: NO, good: true });
                    }
                }
            });
        }
        if self.steps.is_empty() {
            return 0;
        }
        // First only the blocks with a step: mostly no step is left then.
        let mut own: Vec<u32> = self.steps.iter().map(|s| s.block).collect();
        own.sort_unstable();
        own.dedup();
        self.look(b, &own);
        self.steps.iter_mut().for_each(|s| s.good &= s.moves(b));
        if !self.steps.iter().any(|s| s.good) || !self.loops.read(b) {
            return 0;
        }
        self.steps.iter_mut().for_each(|s| s.good &= self.loops.inner[s.block as usize] == s.head);
        let Some(first) = self.steps.iter().filter(|s| s.good).map(|s| s.block).min() else { return 0 };
        let rest: Vec<u32> = (first + 1..b.blocks.len() as u32).filter(|k| own.binary_search(k).is_err()).collect();
        self.look(b, &rest);
        // A block with a step may stand behind another one.
        self.steps.retain(|s| s.good);
        if self.steps.is_empty() {
            return 0;
        }
        self.write(b, out);
        self.steps.len()
    }

    /// Notes the uses of the old and new values in these blocks.
    fn look(&mut self, b: &Body, blocks: &[u32]) {
        for &k in blocks {
            let q = b.blocks[k as usize];
            for v in q.start + q.params as u32..q.end {
                let i = &b.insts[v as usize];
                let mut read = |r: Ref| {
                    let Kind::Value(x) = r.kind() else { return };
                    let n = self.of[x as usize];
                    if n == NO {
                        return;
                    }
                    let s = &mut self.steps[n as usize];
                    if x == s.new {
                        if k == s.block {
                            s.first = s.first.min(v);
                        }
                    } else if v == s.new {
                    } else if k > s.block {
                        s.good = false;
                    } else if k == s.block {
                        let next = b.insts.get(v as usize + 1);
                        if i.op == Op::Cmp && i.a == r && i.b != r && matches!(Cond::ALL[i.aux as usize], Cond::Eq | Cond::Ne) && b.insts[s.new as usize].op == Op::Add && known(b, i.b).is_some() && v + 2 == q.end && next.is_some_and(|j| j.op == Op::Branch && j.a == Ref::value(v)) {
                            s.test = v;
                        } else {
                            // Its second result stands directly behind it.
                            s.last = v + (i.op.has_second() && next.is_some_and(|j| j.op == Op::Second)) as u32;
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
        }
    }

    fn write(&mut self, b: &mut Body, out: &mut Body) {
        self.steps.sort_unstable_by_key(|s| s.last.max(s.new));
        tables(b, out);
        let to: Vec<u32> = (0..b.blocks.len() as u32).collect();
        let mut map = vec![NONE; b.insts.len()];
        self.of.iter_mut().for_each(|x| *x = NO);
        for (n, s) in self.steps.iter().enumerate() {
            self.of[s.new as usize] = n as u32;
        }
        let mut at = 0;
        for q in &b.blocks {
            out.begin(q.cold != 0, false);
            out.blocks.last_mut().unwrap().landing = q.landing;
            for v in q.start..q.end {
                if b.insts[v as usize].op == Op::Cmp && let Some(s) = self.steps.iter().find(|s| s.test == v) {
                    let (mut i, by) = (b.insts[v as usize], known(b, b.insts[s.new as usize].b).unwrap());
                    let bits = 64 - 8 * i.ty.bytes();
                    let to = known(b, i.b).unwrap().wrapping_add(if plant(96) { 0 } else { by }) & low(i.ty.bytes());
                    (i.a, i.b) = (map[s.new as usize], out.int((to << bits) as i64 >> bits));
                    map[v as usize] = out.push(i, b.place[v as usize]);
                } else if self.of[v as usize] == NO {
                    let r = put(b, v, &mut map, &to, out);
                    know(out, r, b.fact_of.get(v as usize));
                }
                while let Some(s) = self.steps.get(at).filter(|s| s.last.max(s.new) == v) {
                    let r = put(b, s.new, &mut map, &to, out);
                    know(out, r, b.fact_of.get(s.new as usize));
                    at += 1;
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
