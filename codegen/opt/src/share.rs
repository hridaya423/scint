//! Slots that are never live at the same time become one, so a frame holds sixteen inlined calls' buffers in the room of one.
//! The marks `live` and `dead` decide; a slot without them is live throughout. Last step before machine code: the merged slot tells the
//! alias query less. Source: interference of intervals, colored greedily, the largest first.
use crate::tidy::plant;
use form::*;

const NO: u32 = u32::MAX;
/// Bits of the conflict table; a function with more marked slots keeps the rest apart.
const MOST: usize = 4096;

pub fn share(b: &mut Body) {
    if b.slots.len() < 2 {
        return;
    }
    let mut index = vec![NO; b.slots.len()];
    let mut marked: Vec<u32> = vec![];
    for i in b.insts.iter().filter(|i| i.op == Op::Live) {
        if index[i.c as usize] == NO && marked.len() < MOST {
            index[i.c as usize] = marked.len() as u32;
            marked.push(i.c);
        }
    }
    if marked.len() < 2 {
        return;
    }
    let (n, w) = (b.blocks.len(), marked.len().div_ceil(64));
    // Which may be live at the start of a block.
    let mut live = vec![0u64; n * w];
    let mut now = vec![0u64; w];
    let mut conflict = vec![0u64; marked.len() * w];
    let mut seen = vec![false; n];
    seen[0] = true;
    let mut again = true;
    while again {
        again = false;
        for k in 0..n {
            if !seen[k] {
                continue;
            }
            now.copy_from_slice(&live[k * w..k * w + w]);
            let q = &b.blocks[k];
            for i in &b.insts[q.start as usize..q.end as usize] {
                let s = if matches!(i.op, Op::Live | Op::Dead) { index[i.c as usize] as usize } else { continue };
                if s == NO as usize {
                    continue;
                }
                if i.op == Op::Live {
                    conflict[s * w..s * w + w].iter_mut().zip(&now).for_each(|(c, x)| *c |= x);
                    now[s / 64] |= 1 << (s % 64);
                } else {
                    now[s / 64] &= !(1 << (s % 64));
                }
            }
            b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| {
                let to = to as usize;
                let mut more = !std::mem::replace(&mut seen[to], true);
                for (x, y) in live[to * w..to * w + w].iter_mut().zip(&now) {
                    more |= *y & !*x != 0;
                    *x |= y;
                }
                again |= more && to <= k;
            });
        }
    }
    let meets = |x: usize, y: usize| conflict[x * w + y / 64] >> (y % 64) & 1 != 0 || conflict[y * w + x / 64] >> (x % 64) & 1 != 0;
    let bits = |c: Const| if let Const::Bits(v) = c { v } else { u64::MAX };
    let mut order: Vec<usize> = (0..marked.len()).collect();
    order.sort_by_key(|&x| std::cmp::Reverse(bits(b.slots[marked[x] as usize].size)));
    let mut groups: Vec<Vec<usize>> = vec![];
    for x in order {
        match groups.iter_mut().find(|g| plant(14) || g.iter().all(|&y| !meets(x, y))) {
            Some(g) => g.push(x),
            None => groups.push(vec![x]),
        }
    }
    if groups.len() == marked.len() {
        return;
    }
    let mut to: Vec<u32> = (0..b.slots.len() as u32).collect();
    let mut shared = vec![false; b.slots.len()];
    for g in &groups {
        let first = marked[g[0]];
        let align = g.iter().map(|&x| bits(b.slots[marked[x] as usize].align)).max().unwrap();
        b.slots[first as usize].align = Const::Bits(align);
        for &x in g {
            to[marked[x] as usize] = first;
            shared[marked[x] as usize] = g.len() > 1;
        }
    }
    // The slots that are left, in their order.
    let mut place = vec![NO; b.slots.len()];
    let mut kept = vec![];
    for s in 0..b.slots.len() {
        if to[s] == s as u32 {
            place[s] = kept.len() as u32;
            kept.push(b.slots[s]);
        }
    }
    b.slots = kept;
    for i in &mut b.insts {
        match i.op {
            // A second `dead` on a way out would end what the next one has begun. An address that nobody uses is no code.
            Op::Dead if shared[i.c as usize] => *i = Inst { op: Op::SlotAddr, ty: Ty::Ptr, aux: 0, a: Ref::NONE, b: Ref::NONE, c: place[to[i.c as usize] as usize] },
            Op::SlotAddr | Op::Live | Op::Dead => i.c = place[to[i.c as usize] as usize],
            _ => {}
        }
    }
}
