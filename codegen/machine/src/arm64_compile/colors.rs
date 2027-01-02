//! Reserve a register in every block between a definition and its uses.
//! A range that stays clear of calls and the entry shuffle can use x2..x8 or x15,
//! leaving more of x19..x28 for values that have to survive a call.
use super::{Body, NONE, REGISTER, Ty};

const PRESERVED: u32 = (1 << 10) - 1;
pub(super) const TEMP: [u8; 8] = [2, 3, 4, 5, 6, 7, 8, super::X15R];
const CLOBBER: u32 = 1 << (10 + TEMP.len());
const VOLATILE: u32 = CLOBBER - (1 << 10);

#[derive(Default)]
struct Links {
    head: Vec<u32>,
    links: Vec<(u32, u32)>,
}

impl Links {
    fn reset(&mut self, count: usize) {
        self.head.clear();
        self.head.resize(count, NONE);
        self.links.clear();
    }

    fn add(&mut self, key: usize, item: u32) {
        let at = self.links.len() as u32;
        self.links.push((item, self.head[key]));
        self.head[key] = at;
    }

    fn push(&self, key: usize, stack: &mut Vec<u32>) {
        let mut at = self.head[key];
        while at != NONE {
            let (item, next) = self.links[at as usize];
            stack.push(item);
            at = next;
        }
    }
}

#[derive(Default)]
pub(super) struct Colors {
    consumers: Links,
    predecessors: Links,
    order: Vec<u32>,
    stack: Vec<u32>,
    seen: Vec<u32>,
    live: Vec<usize>,
    pub(super) reserved: Vec<u32>,
    vectors: Vec<u16>,
}

impl Colors {
    pub(super) fn reset(&mut self, b: &Body) {
        self.consumers.reset(b.insts.len());
        self.order.clear();
        self.vectors.clear();
        self.reserved.clear();
        self.reserved.resize(b.blocks.len(), 0);
        // The entry shuffle must preserve all argument registers.
        self.reserved[0] = VOLATILE;
    }

    pub(super) fn clobber(&mut self, block: usize) {
        self.reserved[block] |= CLOBBER | VOLATILE;
    }

    pub(super) fn call_free(&self, block: usize) -> bool {
        block != 0 && self.reserved[block] & CLOBBER == 0
    }

    pub(super) fn volatile(&self, block: usize) -> u32 {
        let used = self.reserved[block] & VOLATILE;
        if self.call_free(block) { used >> 10 } else { 0 }
    }

    pub(super) fn cross(&mut self, v: u32, block: u32) {
        if self.consumers.head[v as usize] == NONE {
            self.order.push(v);
        }
        self.consumers.add(v as usize, block);
    }

    pub(super) fn global(&self, v: usize) -> bool {
        self.consumers.head[v] != NONE
    }

    pub(super) fn vectors(&self, k: usize) -> u16 {
        self.vectors.get(k).copied().unwrap_or(0)
    }

    pub(super) fn assign(&mut self, b: &Body, uses: &[u32], last: &[u32], home: &mut [u32]) -> usize {
        if self.order.is_empty() {
            return 0;
        }
        self.predecessors.reset(b.blocks.len());
        for (k, q) in b.blocks.iter().enumerate() {
            let tail = &b.insts[q.end as usize - 1];
            b.list_blocks(tail, |idx| {
                self.predecessors.add(b.list(tail.c)[idx] as usize, k as u32);
            });
        }
        self.seen.clear();
        self.seen.resize(b.blocks.len(), NONE);
        self.order.sort_unstable_by_key(|&v| (u32::MAX - uses[v as usize], v));
        // Bound work on huge control flow graphs. Remaining values spill.
        let mut budget = 12 * b.insts.len();
        let mut saved = 0;
        for &v in &self.order {
            let vector = b.insts[v as usize].result() == Ty::V128;
            let mut free = if vector {
                if last[v as usize] == NONE {
                    continue;
                }
                if self.vectors.is_empty() {
                    self.vectors.resize(b.blocks.len(), 0);
                }
                u16::MAX as u32
            } else {
                VOLATILE | PRESERVED
            };
            self.stack.clear();
            self.live.clear();
            self.consumers.push(v as usize, &mut self.stack);
            let mut reaches_def = false;
            while let Some(block) = self.stack.pop() {
                if budget == 0 {
                    return saved;
                }
                budget -= 1;
                let k = block as usize;
                if self.seen[k] == v {
                    continue;
                }
                self.seen[k] = v;
                self.live.push(k);
                if vector {
                    // Darwin preserves neither half of v16..v31 across a call.
                    free &= if self.reserved[k] & CLOBBER == 0 { !self.vectors[k] as u32 } else { 0 };
                } else {
                    free &= !self.reserved[k];
                }
                if free == 0 {
                    break;
                }
                let q = b.blocks[k];
                if (q.start..q.end).contains(&v) {
                    reaches_def = true;
                } else {
                    self.predecessors.push(k, &mut self.stack);
                }
            }
            // An unreachable use may have no path back to the definition.
            // Its register would then be unreserved in the defining block.
            if !reaches_def {
                continue;
            }
            if free != 0 && vector {
                let index = free.trailing_zeros();
                for &k in &self.live {
                    self.vectors[k] |= 1 << index;
                }
                home[v as usize] = REGISTER | (16 + index);
            } else if free != 0 {
                let index = if free & VOLATILE != 0 {
                    31 - free.leading_zeros()
                } else {
                    free.trailing_zeros()
                };
                for &k in &self.live {
                    self.reserved[k] |= 1 << index;
                }
                home[v as usize] = if index < 10 {
                    saved = saved.max(index as usize + 1);
                    REGISTER | (19 + index)
                } else {
                    REGISTER | TEMP[index as usize - 10] as u32
                };
            }
        }
        saved
    }
}
