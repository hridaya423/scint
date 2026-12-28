//! Pointers that are never null, and the tests for null that this answers. A slice iterator hands out `Some(&x[i])`, and whoever takes
//! it apart asks whether that address is null. It is not if the slice's is not and the step stays inside an object, which is what
//! `ptr::add` and every place in a reference promise. Around a loop: the pointer is not null on the way in, and each round steps from one
//! that is not. Source: the language's rules for pointer steps; the reasoning around loops is that of sparse conditional constants
//! (Wegman, Zadeck 1991), which assumes the best and takes it back.
use crate::tidy::{known, plant};
use form::*;

/// Of an `Offset`: if the address in `a` is not null, the result is not either.
pub const INSIDE: u32 = 16;
/// Of an `Offset` with `INSIDE`: the scaled index is not negative and did not overflow. Of the `Mul` or `Shl` that makes such an index:
/// it did not overflow either.
pub const AHEAD: u32 = 32;
/// So many values are looked at for one answer.
const MANY: usize = 64;

/// A pointer that a comparison tests for null.
fn asked(b: &Body, i: &Inst) -> Option<Ref> {
    if i.op != Op::Cmp || !matches!(Cond::ALL[i.aux as usize], Cond::Eq | Cond::Ne) || !matches!(i.ty, Ty::Ptr | Ty::I64) {
        return None;
    }
    let Kind::Value(v) = i.a.kind() else { return None };
    let d = &b.insts[v as usize];
    let p = if i.ty == Ty::Ptr {
        i.a
    } else if d.op == Op::Bits && d.c == Ty::Ptr as u32 {
        d.a
    } else {
        return None;
    };
    let null = match i.b.kind() {
        Kind::Value(z) => b.insts[z as usize].op == Op::Bits && known(b, b.insts[z as usize].a) == Some(0),
        _ => known(b, i.b) == Some(0),
    };
    null.then_some(p)
}

/// The blocks from which each block is reached, made for the first question that needs them.
#[derive(Default)]
pub struct From {
    at: Vec<u32>,
    /// Block, and a block that goes there; in order and each pair once.
    pub ways: Vec<(u32, u32)>,
}
impl From {
    /// For a new body, or after its blocks have changed.
    pub fn clear(&mut self) {
        self.at.clear();
    }
    /// Where the ways into block `k` stand in `ways`.
    pub fn of(&mut self, b: &Body, k: usize) -> std::ops::Range<usize> {
        if self.at.is_empty() {
            self.ways.clear();
            for (n, q) in b.blocks.iter().enumerate() {
                b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| self.ways.push((to, n as u32)));
            }
            self.ways.sort_unstable();
            self.ways.dedup();
            let mut at = 0;
            for k in 0..=b.blocks.len() as u32 {
                while at < self.ways.len() && self.ways[at].0 < k {
                    at += 1;
                }
                self.at.push(at as u32);
            }
        }
        self.at[k] as usize..self.at[k + 1] as usize
    }
}
#[derive(Default)]
pub struct Real {
    pub from: From,
    todo: Vec<u32>,
}

impl Real {
    /// Answers what can be answered. Returns whether there was any.
    pub fn run(&mut self, b: &mut Body) -> bool {
        self.from.clear();
        let mut any = false;
        for v in 0..b.insts.len() {
            if b.insts[v].op != Op::Cmp {
                continue;
            }
            if let Some(p) = asked(b, &b.insts[v]) && self.never(b, p) {
                let is = (b.insts[v].aux == Cond::Ne as u16) as i64;
                b.insts[v] = Inst { op: Op::Same, ty: b.insts[v].ty, aux: 0, a: Ref::int(is).unwrap(), b: Ref::NONE, c: 0 };
                any = true;
            }
        }
        any
    }
    fn never(&mut self, b: &Body, p: Ref) -> bool {
        self.todo.clear();
        let mut at = 0;
        if !self.see(p) {
            return false;
        }
        while at < self.todo.len() {
            let v = self.todo[at];
            at += 1;
            let (i, f) = (&b.insts[v as usize], b.fact(v).flags);
            let fine = f & NOT_NULL != 0
                || match i.op {
                    Op::SlotAddr => true,
                    Op::Same => self.see(i.a),
                    Op::Offset => (f & INSIDE != 0 || plant(41)) && self.see(i.a),
                    Op::Select => self.see(i.b) && self.see(Ref(i.c)),
                    Op::Param => self.come(b, v),
                    _ => false,
                };
            if !fine {
                return false;
            }
        }
        true
    }
    /// Notes a value to be looked at. False if it is none or if there are too many.
    fn see(&mut self, r: Ref) -> bool {
        if r == Ref::NONE {
            return false;
        }
        let Kind::Value(v) = r.kind() else { return false };
        if !self.todo.contains(&v) {
            self.todo.push(v);
        }
        self.todo.len() <= MANY
    }
    /// What every way into the block brings for parameter `v`.
    fn come(&mut self, b: &Body, v: u32) -> bool {
        let k = b.blocks.partition_point(|q| q.start <= v) - 1;
        if k == 0 || b.blocks[k].landing != 0 {
            return false;
        }
        let nth = v - b.blocks[k].start;
        let mut fine = true;
        for w in self.from.of(b, k) {
            let end = b.insts[b.blocks[self.from.ways[w].1 as usize].end as usize - 1];
            b.edges(&end, |to, args, before, _| {
                if to as usize == k {
                    fine = fine && nth >= before && self.see(Ref(args[(nth - before) as usize]));
                }
            });
        }
        fine
    }
}
