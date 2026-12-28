//! Cold blocks that do the same and go on to the same place become one: a function that indexes twenty times needs its call that reports
//! the wrong index once. Where line numbers were asked for and differ, both stay, so a backtrace names the right line.
//! Source: tail merging (Wulf et al., The Design of an Optimizing Compiler, 1975), here for whole blocks, from the last to the first.
use crate::pick::{know, put, tables};
use crate::tidy::plant;
use form::*;
use std::collections::HashMap;

const NO: u32 = u32::MAX;
/// Longer blocks are rare and would cost more to compare than they save.
const LONGEST: u32 = 64;

#[derive(Default)]
pub struct Alike {
    block: Vec<u32>,
    /// By block: may not be merged.
    stays: Vec<bool>,
    to: Vec<u32>,
    seen: HashMap<Vec<u32>, u32>,
    map: Vec<Ref>,
}

impl Alike {
    /// Returns how many blocks went. If none did, `b` is as it was.
    pub fn run(&mut self, b: &mut Body, out: &mut Body) -> usize {
        let ends = |q: &Block| b.insts[q.end as usize - 1].op == Op::Never;
        let cold = |q: &Block| {
            let i = &b.insts[q.end as usize - 1];
            q.cold != 0 || ends(q) || i.op == Op::Invoke && ends(&b.blocks[b.list(i.c)[1 + b.list(i.c)[0] as usize] as usize])
        };
        let short = |q: &Block| q.landing == 0 && q.end - q.start <= LONGEST && cold(q);
        if b.blocks.iter().filter(|q| short(q)).count() < 2 {
            return 0;
        }
        self.block.clear();
        self.stays.clear();
        for (k, q) in b.blocks.iter().enumerate() {
            self.block.resize(q.end as usize, k as u32);
            self.stays.push(k == 0 || !short(q));
        }
        for (k, q) in b.blocks.iter().enumerate() {
            for w in q.start..q.end {
                let i = &b.insts[w as usize];
                let mut read = |r: Ref| {
                    if r != Ref::NONE && let Kind::Value(v) = r.kind() {
                        let at = self.block[v as usize] as usize;
                        self.stays[at] |= at != k;
                    }
                };
                let [x, y, z] = i.op.operands();
                for (yes, r) in [(x, i.a), (y, i.b), (z, Ref(i.c))] {
                    if yes {
                        read(r);
                    }
                }
                if i.op.has_list() {
                    let l = b.list(i.c);
                    b.list_operands(i, |n| read(Ref(l[n])));
                }
            }
            // A loop keeps its first block and its way back.
            b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| {
                if to as usize <= k {
                    self.stays[to as usize] = true;
                    self.stays[k] = true;
                }
            });
        }
        self.to.clear();
        self.to.extend(0..b.blocks.len() as u32);
        self.seen.clear();
        let mut gone = 0;
        // A block that only says that nobody comes here is no code: it stays, but going to one is like going to another.
        let mut end = NO;
        let empty = |q: &Block| q.end - q.start == 1 && ends(q);
        let mut alias = vec![NO; b.blocks.len()];
        for k in (0..b.blocks.len()).filter(|&k| empty(&b.blocks[k])) {
            end = end.min(k as u32);
            alias[k] = end;
            self.stays[k] = true;
        }
        for k in (0..b.blocks.len()).rev().filter(|&k| !self.stays[k]) {
            let key = key(b, &b.blocks[k], |t| if alias[t as usize] != NO { alias[t as usize] } else { self.to[t as usize] });
            let keeps = *self.seen.entry(key).or_insert(k as u32);
            gone += (keeps != k as u32) as usize;
            self.to[k] = keeps;
        }
        if gone == 0 {
            return 0;
        }
        // From the last of its kind on, all ways in come before it.
        let mut next = 0;
        let mut number = vec![NO; b.blocks.len()];
        for k in 0..b.blocks.len() {
            if self.to[k] == k as u32 {
                number[k] = next;
                next += 1;
            }
        }
        self.to.iter_mut().for_each(|t| *t = number[*t as usize]);
        tables(b, out);
        self.map.clear();
        self.map.resize(b.insts.len(), Ref::NONE);
        for (k, q) in b.blocks.iter().enumerate().filter(|(k, _)| number[*k] != NO) {
            debug_assert_eq!(self.to[k], out.blocks.len() as u32);
            out.begin(q.cold != 0, false);
            out.blocks.last_mut().unwrap().landing = q.landing;
            for w in q.start..q.end {
                let r = put(b, w, &mut self.map, &self.to, out);
                know(out, r, b.fact_of.get(w as usize));
            }
            out.end();
        }
        if !out.fact_of.is_empty() {
            out.fact_of.resize(out.insts.len(), 0);
        }
        std::mem::swap(b, out);
        gone
    }
}

/// Equal for two blocks exactly if they do the same: values of the block itself count from its start.
fn key(b: &Body, q: &Block, to: impl Fn(u32) -> u32) -> Vec<u32> {
    let new = |r: Ref| match r.kind() {
        Kind::Value(v) if r != Ref::NONE && v >= q.start => [1, v - q.start],
        Kind::Value(_) if r != Ref::NONE && plant(179) => [0, 0],
        _ => [0, r.0],
    };
    let mut l = vec![];
    for w in q.start..q.end {
        let i = &b.insts[w as usize];
        l.extend([i.op as u32 | (i.ty as u32) << 8 | (i.aux as u32) << 16, b.place[w as usize]]);
        let f = b.fact(w);
        l.extend([f.lo as u32, (f.lo >> 32) as u32, f.hi as u32, (f.hi >> 32) as u32, f.flags]);
        let [x, y, z] = i.op.operands();
        l.extend(if x { new(i.a) } else { [0, i.a.0] });
        l.extend(if y { new(i.b) } else { [0, i.b.0] });
        if !i.op.has_list() {
            l.extend(if z { new(Ref(i.c)) } else { [0, i.c] });
            continue;
        }
        let (from, words) = (l.len() + 1, b.list(i.c));
        l.push(words.len() as u32);
        l.extend(words.iter().flat_map(|&w| [2, w]));
        b.list_operands(i, |n| l[from + 2 * n..][..2].copy_from_slice(&if plant(178) { [0, 0] } else { new(Ref(words[n])) }));
        b.list_blocks(i, |n| l[from + 2 * n + 1] = to(words[n]));
    }
    l
}
