//! What does not change inside a loop moves in front of it. Source: the textbook rule (Aho, Lam, Sethi, Ullman, section 9.5), with our alias query
//! for loads. A load moves only if entering the loop surely runs it: that an address lies inside a slot does not say that
//! something was written there.
use crate::tidy::plant;
use crate::touch::Touch;
use form::touch::{Place, places};
use form::*;

const NO: u32 = u32::MAX;
const NONE: Ref = Ref::NONE;

/// The loops of a body with its blocks in reverse postorder.
#[derive(Default)]
pub struct Loops {
    /// By block: the first block of the innermost loop around it.
    pub inner: Vec<u32>,
    /// By first block: that of the loop around.
    pub parent: Vec<u32>,
    pub heads: Vec<u32>,
    into: crate::thread::Into,
}
impl Loops {
    /// False if there are none, or one has two ways in.
    pub fn read(&mut self, b: &Body) -> bool {
        let n = b.blocks.len();
        self.heads.clear();
        let mut back = false;
        for (k, q) in b.blocks.iter().enumerate() {
            b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| back |= to as usize <= k);
        }
        if !back {
            return false;
        }
        for l in [&mut self.inner, &mut self.parent] {
            l.clear();
            l.resize(n, NO);
        }
        self.into.read(b);
        let mut stack = vec![];
        for h in (0..n as u32).rev() {
            stack.extend(self.into.of(h).iter().copied().filter(|&k| k >= h));
            if stack.is_empty() {
                continue;
            }
            if h == 0 {
                return false;
            }
            self.heads.push(h);
            while let Some(k) = stack.pop() {
                if k < h {
                    return false;
                }
                // From an inner loop go on at its first block.
                let mut at = k;
                let mut top = self.inner[k as usize];
                while top != NO && top != h {
                    at = top;
                    top = self.parent[top as usize];
                }
                if top == h || at == h {
                    continue;
                }
                if self.inner[at as usize] == at {
                    self.parent[at as usize] = h;
                } else {
                    self.inner[at as usize] = h;
                }
                stack.extend(self.into.of(at));
            }
            self.inner[h as usize] = h;
        }
        self.heads.reverse();
        true
    }
    /// Is block or loop `k`'s innermost loop `at` equal to `h` or inside it?
    pub fn within(&self, mut at: u32, h: u32) -> bool {
        while at != NO && at != h {
            at = self.parent[at as usize];
        }
        at == h
    }
}

struct Loop {
    writes: Vec<Inst>,
    calls: Vec<u32>,
    /// Something lets other threads write.
    others: bool,
    /// What surely runs once the loop is entered.
    sure: Vec<(u32, u32)>,
    /// With whether it surely runs there.
    moved: Vec<(u32, bool)>,
    /// The only way in, if it is a jump.
    entry: u32,
    ok: bool,
}

#[derive(Default)]
pub struct Hoist {
    pub loops: Loops,
    touch: Touch,
    to: Vec<u32>,
    pub moved: u64,
}

fn returns(i: &Inst) -> bool {
    !matches!(i.op, Op::Call | Op::Trap | Op::Never) && !i.op.typed()
}

impl Hoist {
    pub fn run(&mut self, b: &mut Body, out: &mut Body) -> bool {
        if !self.loops.read(b) {
            return false;
        }
        let n = b.blocks.len();
        self.touch.read(b);
        let mut all: Vec<Loop> = vec![];
        let mut index = vec![NO; n];
        for &h in &self.loops.heads {
            index[h as usize] = all.len() as u32;
            let entries: Vec<u32> = self.loops.into.of(h).iter().copied().filter(|&k| k < h).collect();
            let end = |k: u32| b.insts[b.blocks[k as usize].end as usize - 1].op;
            let mut l = Loop { writes: vec![], calls: vec![], others: false, sure: vec![], moved: vec![], entry: NO, ok: b.blocks[h as usize].landing == 0 && entries.iter().all(|&k| end(k) != Op::Invoke) };
            if let [k] = entries[..] && end(k) == Op::Jump {
                l.entry = k;
            }
            let mut at = h;
            loop {
                let q = &b.blocks[at as usize];
                let stop = (q.start..q.end).find(|&v| !returns(&b.insts[v as usize]));
                l.sure.push((q.start, stop.unwrap_or(q.end)));
                let i = &b.insts[q.end as usize - 1];
                if stop.is_some() || i.op != Op::Jump {
                    break;
                }
                let to = b.list(i.c)[0];
                if to <= at {
                    break;
                }
                at = to;
            }
            all.push(l);
        }
        for (k, q) in b.blocks.iter().enumerate() {
            let mut h = self.loops.inner[k];
            if h == NO {
                continue;
            }
            let acts: Vec<u32> = (q.start..q.end).filter(|&v| matches!(&b.insts[v as usize], i if i.op.acts() || i.op == Op::Load && i.aux & Mem::ORDER > order::RELAXED)).collect();
            while h != NO {
                let l = &mut all[index[h as usize] as usize];
                for &v in &acts {
                    let i = &b.insts[v as usize];
                    if matches!(i.op, Op::Call | Op::Invoke) {
                        l.calls.push(v);
                    }
                    if matches!(i.op, Op::Fence | Op::Rmw | Op::CmpXchg) || matches!(i.op, Op::Load | Op::Store) && i.aux & Mem::ORDER > order::RELAXED {
                        l.others = true;
                    }
                    if matches!(i.op, Op::Store | Op::Copy | Op::Set | Op::Rmw | Op::CmpXchg | Op::Live | Op::Dead) {
                        l.writes.push(*i);
                    }
                }
                h = self.loops.parent[h as usize];
            }
        }
        self.to.clear();
        self.to.resize(b.insts.len(), NO);
        let mut block = vec![0u32; b.insts.len()];
        let mut any = false;
        for (k, q) in b.blocks.iter().enumerate() {
            block[q.start as usize..q.end as usize].fill(k as u32);
            let l = self.loops.inner[k];
            if l == NO {
                continue;
            }
            for v in q.start + q.params as u32..q.end - 1 {
                let i = &b.insts[v as usize];
                if i.op.acts() || i.op.has_second() || matches!(i.op, Op::Second | Op::Cmp | Op::Same | Op::TagOf) || i.op == Op::Load && i.aux & (Mem::ORDER | Mem::VOLATILE) != 0 {
                    continue;
                }
                let [x, y, z] = i.op.operands();
                let mut h = l;
                let (mut to, mut certain) = (NO, false);
                while h != NO {
                    let fixed = |r: Ref| {
                        let Kind::Value(w) = r.kind() else { return true };
                        let at = match self.to[w as usize] {
                            NO => self.loops.inner[block[w as usize] as usize],
                            t => self.loops.parent[t as usize],
                        };
                        !self.loops.within(at, h)
                    };
                    let l = &all[index[h as usize] as usize];
                    let sure = l.sure.iter().any(|s| s.0 <= v && v < s.1);
                    if !(l.ok && (!x || fixed(i.a)) && (!y || fixed(i.b)) && (!z || fixed(Ref(i.c))) && self.may_move(b, i, sure, l)) {
                        break;
                    }
                    (to, certain) = (h, sure);
                    h = self.loops.parent[h as usize];
                }
                if to != NO {
                    self.to[v as usize] = to;
                    all[index[to as usize] as usize].moved.push((v, certain));
                    self.moved += 1;
                    any = true;
                }
            }
        }
        if any {
            self.write(b, out, &all, &index);
            std::mem::swap(b, out);
        }
        any
    }

    fn may_move(&self, b: &Body, i: &Inst, sure: bool, l: &Loop) -> bool {
        let number = |r: Ref| crate::tidy::known(b, r);
        match i.op {
            Op::UDiv | Op::URem => plant(7) || number(i.b).is_some_and(|x| x & crate::tidy::low(i.ty.bytes()) != 0),
            Op::SDiv | Op::SRem => number(i.b).is_some_and(|x| !matches!(x & crate::tidy::low(i.ty.bytes()), 0) && x & crate::tidy::low(i.ty.bytes()) != crate::tidy::low(i.ty.bytes())),
            Op::Shl | Op::LShr | Op::AShr => sure || number(i.b).is_some_and(|x| x < 8 * i.ty.bytes() as u64),
            Op::Clz | Op::Ctz => sure || i.aux == 0,
            Op::Load => {
                if !sure && !plant(4) && !(plant(13) && self.in_slot(b, i)) {
                    return false;
                }
                if i.aux & Mem::CONSTANT != 0 {
                    return true;
                }
                if l.writes.len() > 200 || l.calls.len() > 200 || !plant(5) && (l.others && self.touch.exposed(i.a) || l.calls.iter().any(|&v| self.touch.changes(v, i.a))) {
                    return false;
                }
                let me = Place { at: i.a, offset: i.c as i32 as i64, size: i.ty.bytes() as u64 };
                l.writes.iter().all(|w| {
                    let mut free = !matches!(w.op, Op::Live | Op::Dead) || self.slot(b, i.a).is_none_or(|s| s.0 != w.c);
                    places(w, |p, writes| free &= !writes || !self.touch.may(p, me));
                    free || plant(6)
                })
            }
            _ => true,
        }
    }
    /// The slot that an address leads into by constant steps.
    fn slot(&self, b: &Body, mut r: Ref) -> Option<(u32, i64)> {
        let mut at = 0i64;
        loop {
            let Kind::Value(v) = r.kind() else { return None };
            let i = &b.insts[v as usize];
            match i.op {
                Op::SlotAddr => return Some((i.c, at)),
                Op::Offset => {
                    let Kind::Int(k) = i.b.kind() else { return None };
                    at += ((k as i64) << i.aux) + i.c as i32 as i64;
                    r = i.a;
                }
                _ => return None,
            }
        }
    }
    fn in_slot(&self, b: &Body, i: &Inst) -> bool {
        let Some((s, at)) = self.slot(b, i.a) else { return false };
        let at = at + i.c as i32 as i64;
        matches!(b.slots[s as usize].size, Const::Bits(n) if at >= 0 && at as u64 + i.ty.bytes() as u64 <= n)
    }

    fn write(&mut self, b: &Body, out: &mut Body, all: &[Loop], index: &[u32]) {
        crate::pick::tables(b, out);
        let n = b.blocks.len();
        let mut map = vec![NONE; b.insts.len()];
        let (mut number, mut front) = (vec![NO; n], vec![NO; n]);
        // Positions of block numbers in lists, with whether the edge enters a loop.
        let mut fix: Vec<(usize, bool)> = vec![];
        // `sure`: it runs only where it ran before, so what is known about it still holds.
        let copy = |v: u32, map: &mut Vec<Ref>, out: &mut Body, sure: bool| {
            let mut i = b.insts[v as usize];
            let get = |r: Ref| if r.0 < 1 << 30 { map[r.0 as usize] } else { r };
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
                i.c = out.add_list(&l);
            }
            map[v as usize] = out.push(i, b.place[v as usize]);
            if let Some(&f) = b.fact_of.get(v as usize) && f != 0 && sure {
                out.fact_of.resize(map[v as usize].0 as usize, 0);
                out.fact_of.push(f);
            }
        };
        for (k, q) in b.blocks.iter().enumerate() {
            if let Some(l) = all.get(index[k] as usize) && l.entry == NO && !l.moved.is_empty() {
                front[k] = out.begin(q.cold != 0, false);
                let mut args = vec![];
                for v in q.start..q.start + q.params as u32 {
                    args.push(out.push(b.insts[v as usize], b.place[v as usize]).0);
                }
                l.moved.iter().for_each(|&(v, sure)| copy(v, &mut map, out, sure));
                let at = out.lists.len();
                out.lists.extend([2 + args.len() as u32, k as u32, args.len() as u32]);
                out.lists.extend(args);
                fix.push((at + 1, false));
                out.push(Inst { op: Op::Jump, ty: Ty::None, aux: 0, a: NONE, b: NONE, c: at as u32 }, b.place[q.start as usize]);
                out.end();
            }
            number[k] = out.begin(q.cold != 0, false);
            out.blocks.last_mut().unwrap().landing = q.landing;
            for v in q.start..q.end - 1 {
                if self.to[v as usize] == NO {
                    copy(v, &mut map, out, true);
                }
            }
            let end = &b.insts[q.end as usize - 1];
            if end.op == Op::Jump {
                let to = b.list(end.c)[0] as usize;
                if let Some(l) = all.get(index[to] as usize) && l.entry == k as u32 {
                    l.moved.iter().for_each(|&(v, sure)| copy(v, &mut map, out, sure));
                }
            }
            copy(q.end - 1, &mut map, out, true);
            if end.op.has_list() {
                let at = out.insts.last().unwrap().c as usize + 1;
                b.list_blocks(end, |x| fix.push((at + x, out.lists[at + x] as usize > k)));
            }
            out.end();
        }
        for (at, enters) in fix {
            let k = out.lists[at] as usize;
            out.lists[at] = if enters && front[k] != NO { front[k] } else { number[k] };
        }
        if !b.fact_of.is_empty() {
            out.fact_of.resize(out.insts.len(), 0);
        }
    }
}
