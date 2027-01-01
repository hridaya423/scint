//! Allocate the ten callee-saved general registers. A live-through value
//! occupies a register in the blocks between its definition and its uses.
//! The local scan may use the remaining registers within each block.
use super::{Body, NONE, REGISTER};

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
    pub(super) reserved: Vec<u16>,
}

impl Colors {
    pub(super) fn reset(&mut self, b: &Body) {
        self.consumers.reset(b.insts.len());
        self.order.clear();
        self.reserved.clear();
        self.reserved.resize(b.blocks.len(), 0);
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

    pub(super) fn assign(&mut self, b: &Body, uses: &[u32], home: &mut [u32]) -> usize {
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
            let mut free = 0x3ffu16;
            self.stack.clear();
            self.live.clear();
            self.consumers.push(v as usize, &mut self.stack);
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
                free &= !self.reserved[k];
                if free == 0 {
                    break;
                }
                let q = b.blocks[k];
                if !(q.start..q.end).contains(&v) {
                    self.predecessors.push(k, &mut self.stack);
                }
            }
            if free != 0 {
                let index = free.trailing_zeros();
                for &k in &self.live {
                    self.reserved[k] |= 1 << index;
                }
                saved = saved.max(index as usize + 1);
                home[v as usize] = REGISTER | (19 + index);
            }
        }
        saved
    }
}
