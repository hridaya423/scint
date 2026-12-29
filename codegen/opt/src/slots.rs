//! Slots become values. rustc's traits have no joins, so every variable that two paths write arrives as a slot.
//! Construction: Braun, Buchwald, Hack, Leißa, Mallon, Zwinkau, "Simple and Efficient Construction of Static Single Assignment
//! Form", 2013, in block order. Liveness decides which parameters exist. The parts of a slot and the rest are ours (../slots-design.md).
use crate::tidy::{Out, known, low, plant};
use form::*;

const NO: u32 = u32::MAX;
/// Larger slots are arrays and buffers.
const LARGEST: u64 = 512;
/// Neighbouring bytes that are only copied become values up to this many; above, a block copy is cheaper than its pieces.
const ONLY_COPIED: u32 = 64;
/// In `var_at`: the byte belongs to a part and not to a variable.
const PART: u32 = 1 << 31;

#[derive(Clone, Copy, Default)]
struct Var {
    slot: u32,
    off: u32,
    size: u32,
    ty: Option<Ty>,
}

/// Bytes of a slot that stay in memory, as a slot of their own.
#[derive(Clone, Copy)]
struct Part {
    slot: u32,
    off: u32,
    size: u32,
    number: u32,
    align: u32,
}

/// One end of a copy, or of a piece of it.
#[derive(Clone, Copy)]
enum End {
    Vars(u32, u32),
    /// `at` bytes behind an address that is aligned to `1 << align`.
    Memory { p: Ref, at: u32, align: u32 },
}
impl End {
    fn aux(p: u32, at: u32, shift: u32) -> u16 {
        (p.min(if at == 0 { 15 } else { at.trailing_zeros() }) << shift) as u16
    }
}

#[derive(Clone, Copy)]
struct Both {
    to: u32,
    to_off: u32,
    from: u32,
    from_off: u32,
    n: u32,
}

#[derive(Default)]
pub struct Slots {
    /// By value: the slot that it points into, and where.
    at: Vec<(u32, i64)>,
    stays: Vec<bool>,
    /// By slot: its first byte in `joined`, `first` and `var_at`.
    base: Vec<u32>,
    joined: Vec<bool>,
    /// By byte: whether a load or a store reaches it, here or behind copies.
    touched: Vec<bool>,
    first: Vec<(u32, Ty)>,
    copies_itself: Vec<bool>,
    both: Vec<Both>,
    var_at: Vec<u32>,
    vars: Vec<Var>,
    /// By slot: its variables.
    of_slot: Vec<(u32, u32)>,
    parts: Vec<Part>,
    /// By slot: its parts.
    parts_of: Vec<(u32, u32)>,
    watched: Vec<u32>,
    number: Vec<u32>,

    edges: Vec<(u32, u32)>,
    edge_from: Vec<u32>,
    into_from: Vec<u32>,
    into: Vec<u32>,
    until: Vec<u32>,
    words: usize,
    needs: Vec<u64>,
    kills: Vec<u64>,
    stores: Vec<u64>,
    alive: Vec<u64>,

    now: Vec<Ref>,
    pool: Vec<Ref>,
    edge_pool: Vec<u32>,
    entry_from: Vec<u32>,
    entry: Vec<Ref>,
    is_param: Vec<bool>,
    map: Vec<Ref>,
    new: Vec<(u32, Ref)>,
    list: Vec<u32>,
    pub promoted: u64,
    /// Those of them that keep a part in memory.
    pub cut: u64,
    pub refused_size: u64,
}

fn set(bits: &mut [u64], k: u32) {
    bits[k as usize / 64] |= 1 << (k % 64);
}
fn has(bits: &[u64], k: u32) -> bool {
    bits[k as usize / 64] >> (k % 64) & 1 != 0
}
fn each(bits: &[u64], mut f: impl FnMut(u32)) {
    for (w, &x) in bits.iter().enumerate() {
        let mut x = x;
        while x != 0 {
            f(w as u32 * 64 + x.trailing_zeros());
            x &= x - 1;
        }
    }
}
fn int_of(bytes: u32) -> Ty {
    match bytes {
        1 => Ty::I8,
        2 => Ty::I16,
        4 => Ty::I32,
        _ => Ty::I64,
    }
}

impl Slots {
    /// Repeats while addresses that were kept in one slot free another. `spare` is any body; its content is lost.
    pub fn run(&mut self, b: &mut Body, spare: &mut Body) {
        for _ in 0..4 {
            if !self.once(b, spare) {
                break;
            }
        }
    }

    fn once(&mut self, b: &mut Body, out: &mut Body) -> bool {
        if b.slots.is_empty() {
            return false;
        }
        self.follow(b);
        self.divide(b);
        if self.vars.is_empty() {
            return false;
        }
        self.find_edges(b);
        self.words = self.vars.len().div_ceil(64);
        if self.words * b.blocks.len() > 1 << 22 {
            self.refused_size += 1;
            return false;
        }
        self.find_alive(b);
        if !self.rewrite(b, out, false) {
            // Two ways into one loop: ask at every header for everything.
            assert!(self.rewrite(b, out, true));
        }
        self.promoted += self.of_slot.iter().filter(|s| s.1 > s.0).count() as u64;
        self.cut += self.parts_of.iter().filter(|s| s.1 > s.0).count() as u64;
        std::mem::swap(b, out);
        true
    }

    fn target(&self, r: Ref) -> Option<(u32, i64)> {
        match r.kind() {
            Kind::Value(v) => Some(self.at[v as usize]).filter(|x| x.0 != NO),
            _ => None,
        }
    }
    /// The variables' slot behind an address, if that slot is one of those that go.
    fn goes(&self, r: Ref) -> Option<(u32, u32)> {
        self.target(r).filter(|x| !self.stays[x.0 as usize]).map(|(s, o)| (s, o as u32))
    }

    /// Finds what every address points to, and slots whose address is used for more than plain accesses.
    fn follow(&mut self, b: &Body) {
        self.at.clear();
        self.stays.clear();
        self.base.clear();
        self.both.clear();
        let mut bytes = 0;
        for s in &b.slots {
            let n = if let Const::Bits(n) = s.size { n } else { u64::MAX };
            self.stays.push(n == 0 || n > LARGEST);
            self.base.push(bytes);
            bytes += if n > LARGEST { 0 } else { n as u32 };
        }
        self.joined.clear();
        self.joined.resize(bytes as usize, false);
        self.first.clear();
        self.first.resize(bytes as usize, (0, Ty::None));
        self.touched.clear();
        self.touched.resize(bytes as usize, false);
        self.copies_itself.clear();
        self.copies_itself.resize(b.slots.len(), false);
        for i in &b.insts {
            let mut to = (NO, 0);
            let keep = |s: &mut Self, r: Ref| {
                if let Some((slot, _)) = s.target(r) {
                    s.stays[slot as usize] = true;
                }
            };
            match i.op {
                Op::SlotAddr => to = (i.c, 0),
                Op::Same => to = self.target(i.a).unwrap_or(to),
                Op::Offset => {
                    if let (Some((s, o)), Some(k)) = (self.target(i.a), known(b, i.b)) {
                        to = (s, o.wrapping_add((k << i.aux) as i64).wrapping_add(i.c as i32 as i64));
                    } else {
                        keep(self, i.a);
                    }
                    keep(self, i.b);
                }
                Op::Load | Op::Store => {
                    if i.op == Op::Store {
                        keep(self, i.b);
                    }
                    self.access(b, i, i.a, i.c as i32 as i64, i.ty.bytes(), i.ty);
                }
                Op::Set => {
                    keep(self, i.b);
                    keep(self, Ref(i.c));
                    let n = self.size(b, Ref(i.c));
                    self.access(b, i, i.a, 0, n, Ty::None);
                }
                Op::Copy => {
                    keep(self, Ref(i.c));
                    let n = self.size(b, Ref(i.c));
                    self.access(b, i, i.a, 0, n, Ty::None);
                    self.access(b, i, i.b, 0, n, Ty::None);
                    if let (Some((t, x)), Some((f, y))) = (self.target(i.a), self.target(i.b))
                        && !self.stays[t as usize]
                        && !self.stays[f as usize]
                    {
                        self.copies_itself[t as usize] |= t == f;
                        self.both.push(Both { to: t, to_off: x as u32, from: f, from_off: y as u32, n });
                    }
                }
                Op::Watch => {}
                _ => {
                    let [x, y, z] = i.op.operands();
                    if x {
                        keep(self, i.a);
                    }
                    if y {
                        keep(self, i.b);
                    }
                    if z {
                        keep(self, Ref(i.c));
                    }
                    if i.op.has_list() {
                        let l = b.list(i.c);
                        b.list_operands(i, |k| keep(self, Ref(l[k])));
                    }
                }
            }
            self.at.push(to);
        }
    }
    fn size(&self, b: &Body, r: Ref) -> u32 {
        known(b, r).filter(|&n| n <= LARGEST).map_or(NO, |n| n as u32)
    }
    fn access(&mut self, b: &Body, i: &Inst, at: Ref, more: i64, n: u32, ty: Ty) {
        let Some((s, o)) = self.target(at) else { return };
        let o = o.wrapping_add(more);
        let Const::Bits(size) = b.slots[s as usize].size else { return };
        let plain = i.aux & (Mem::ORDER | Mem::VOLATILE) == 0;
        if !plain || n == NO || o < 0 || o as u64 + n as u64 > size {
            self.stays[s as usize] = true;
        }
        if self.stays[s as usize] || ty == Ty::None {
            return;
        }
        let at = self.base[s as usize] as usize + o as usize;
        self.touched[at..at + n as usize].fill(true);
        let (n, times, ty) = if n == 16 { (8, 2, Ty::I64) } else { (n, 1, ty) };
        for k in (0..times).map(|k| at + 8 * k) {
            self.joined[k + 1..k + n as usize].fill(true);
            if self.first[k].0 < n {
                self.first[k] = (n, ty);
            }
        }
    }

    /// Cuts the slots into variables of at most 8 bytes and parts that stay in memory: what is only copied and long, and what overlapping
    /// accesses hold together.
    fn divide(&mut self, b: &Body) {
        self.vars.clear();
        self.of_slot.clear();
        self.parts.clear();
        self.parts_of.clear();
        self.var_at.clear();
        self.var_at.resize(self.joined.len(), NO);
        let (stays, base) = (&self.stays, &self.base);
        self.both.retain(|c| !stays[c.to as usize] && !stays[c.from as usize]);
        // What is one value on one side of a copy is one value on the other.
        loop {
            let mut changed = false;
            for c in &self.both {
                let (t, f) = ((base[c.to as usize] + c.to_off) as usize, (base[c.from as usize] + c.from_off) as usize);
                for k in 0..c.n as usize {
                    if !plant(71) && self.touched[t + k] != self.touched[f + k] {
                        (self.touched[t + k], self.touched[f + k]) = (true, true);
                        changed = true;
                    }
                    if k > 0 && self.joined[t + k] != self.joined[f + k] {
                        (self.joined[t + k], self.joined[f + k]) = (true, true);
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for (s, slot) in b.slots.iter().enumerate() {
            let from = self.vars.len() as u32;
            let parts = self.parts.len();
            self.of_slot.push((from, from));
            self.parts_of.push((parts as u32, parts as u32));
            let (Const::Bits(size), false) = (slot.size, self.stays[s]) else { continue };
            let size = size as u32;
            let at = self.base[s] as usize;
            let mut k = 0;
            while k < size {
                let mut n = 1;
                let copied = |x: u32| x < size && !self.touched[at + x as usize];
                let long = if copied(k) {
                    while copied(k + n) {
                        n += 1;
                    }
                    n > ONLY_COPIED
                } else {
                    while k + n < size && self.joined[at + (k + n) as usize] {
                        n += 1;
                    }
                    n > 8
                };
                if long && !plant(69) {
                    match self.parts[parts..].last_mut() {
                        Some(p) if p.off + p.size == k => p.size += n,
                        _ => {
                            let align = if let Const::Bits(a) = slot.align { a.trailing_zeros().min(15) } else { 0 };
                            self.parts.push(Part { slot: s as u32, off: k, size: n, number: NO, align });
                        }
                    }
                    k += n;
                    continue;
                }
                if copied(k) {
                    let end = k + n;
                    n = 8;
                    while !k.is_multiple_of(n) || k + n > end {
                        n /= 2;
                    }
                }
                let (m, ty) = self.first[at + k as usize];
                let ty = (m == n).then_some(ty);
                self.vars.push(Var { slot: s as u32, off: k, size: n, ty });
                k += n;
            }
            let whole = self.parts[parts..].first().is_some_and(|p| p.size == size);
            if whole || self.copies_itself[s] && !plant(66) && self.parts.len() > parts {
                self.stays[s] = true;
                self.vars.truncate(from as usize);
                self.parts.truncate(parts);
            }
            self.of_slot[s].1 = self.vars.len() as u32;
            self.parts_of[s].1 = self.parts.len() as u32;
        }
        for (v, x) in self.vars.iter().enumerate() {
            let at = (self.base[x.slot as usize] + x.off) as usize;
            self.var_at[at..at + x.size as usize].fill(v as u32);
        }
        for (v, x) in self.parts.iter().enumerate() {
            let at = (self.base[x.slot as usize] + x.off) as usize;
            self.var_at[at..at + x.size as usize].fill(v as u32 | PART);
        }
        // A pointer stays a pointer on its way through slots that are only copied.
        let stays = &self.stays;
        self.both.retain(|c| !stays[c.to as usize] && !stays[c.from as usize]);
        for _ in 0..3 {
            for c in &self.both {
                let (t, f) = (self.base[c.to as usize] + c.to_off, self.base[c.from as usize] + c.from_off);
                let mut k = 0;
                while k < c.n {
                    let (x, y) = (self.var_at[(t + k) as usize] as usize, self.var_at[(f + k) as usize] as usize);
                    if x < PART as usize && y < PART as usize && self.vars[x].size == self.vars[y].size && self.vars[x].off + c.from_off == self.vars[y].off + c.to_off {
                        let ty = self.vars[x].ty.or(self.vars[y].ty);
                        (self.vars[x].ty, self.vars[y].ty) = (self.vars[x].ty.or(ty), self.vars[y].ty.or(ty));
                    }
                    k += 1;
                }
            }
        }
    }

    fn find_edges(&mut self, b: &Body) {
        self.edges.clear();
        self.edge_from.clear();
        let n = b.blocks.len();
        self.until.clear();
        self.until.resize(n, 0);
        self.into_from.clear();
        self.into_from.resize(n + 1, 0);
        for (k, q) in b.blocks.iter().enumerate() {
            self.edge_from.push(self.edges.len() as u32);
            b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| {
                self.edges.push((k as u32, to));
                self.into_from[to as usize + 1] += 1;
                if to as usize <= k {
                    self.until[to as usize] = k as u32 + 1;
                }
            });
        }
        self.edge_from.push(self.edges.len() as u32);
        for k in 0..n {
            self.into_from[k + 1] += self.into_from[k];
        }
        self.into.clear();
        self.into.resize(self.edges.len(), 0);
        let mut next = std::mem::take(&mut self.list);
        next.clear();
        next.extend_from_slice(&self.into_from[..n]);
        for (e, &(_, to)) in self.edges.iter().enumerate() {
            self.into[next[to as usize] as usize] = e as u32;
            next[to as usize] += 1;
        }
        self.list = next;
        // A loop reaches as far as the loops that start in it.
        for k in (0..n).rev() {
            let mut x = k + 1;
            while x < self.until[k] as usize {
                self.until[k] = self.until[k].max(self.until[x]);
                x = (self.until[x] as usize).max(x + 1);
            }
        }
    }

    /// The variables under bytes `o..o + n` of a slot, and whether all their bytes are.
    fn under(&self, s: u32, o: u32, n: u32, mut f: impl FnMut(u32, bool)) {
        let mut k = o;
        while k < o + n {
            let v = self.var_at[(self.base[s as usize] + k) as usize];
            if let Some(p) = self.part(s, k) {
                k = p.off + p.size;
                continue;
            }
            let x = self.vars[v as usize];
            f(v, x.off >= o && x.off + x.size <= o + n);
            k = x.off + x.size;
        }
    }

    fn find_alive(&mut self, b: &Body) {
        let (w, n) = (self.words, b.blocks.len());
        for x in [&mut self.needs, &mut self.kills, &mut self.stores, &mut self.alive] {
            x.clear();
            x.resize(w * n, 0);
        }
        let (mut needs, mut kills, mut stores) = (std::mem::take(&mut self.needs), std::mem::take(&mut self.kills), std::mem::take(&mut self.stores));
        for (k, q) in b.blocks.iter().enumerate() {
            let at = k * w..k * w + w;
            let (needs, kills, stores) = (&mut needs[at.clone()], &mut kills[at.clone()], &mut stores[at]);
            for i in &b.insts[q.start as usize..q.end as usize] {
                let mut read = |r: Ref, more: u32, n: u32| {
                    if let Some((s, o)) = self.goes(r) {
                        let o = o.wrapping_add(more);
                        self.under(s, o, n, |v, _| if !has(kills, v) { set(needs, v) });
                    }
                };
                match i.op {
                    Op::Load => read(i.a, i.c, i.ty.bytes()),
                    Op::Copy => read(i.b, 0, self.size(b, Ref(i.c))),
                    _ => {}
                }
                let written = match i.op {
                    Op::Store => self.goes(i.a).map(|(s, o)| ((s, o.wrapping_add(i.c)), i.ty.bytes())),
                    Op::Copy | Op::Set => self.goes(i.a).map(|x| (x, self.size(b, Ref(i.c)))),
                    Op::Live | Op::Dead if !self.stays[i.c as usize] => {
                        let Const::Bits(n) = b.slots[i.c as usize].size else { continue };
                        Some(((i.c, 0), n as u32))
                    }
                    _ => None,
                };
                if let Some(((s, o), n)) = written {
                    self.under(s, o, n, |v, all| {
                        if !all && !has(kills, v) {
                            set(needs, v);
                        }
                        if all {
                            set(kills, v);
                        }
                        set(stores, v);
                    });
                }
            }
        }
        // Only a back edge can reach a predecessor already visited in this sweep.
        let mut end = n;
        while end != 0 {
            for k in (0..std::mem::take(&mut end)).rev() {
                let mut changed = false;
                for x in 0..w {
                    let mut out = 0;
                    for e in self.edge_from[k]..self.edge_from[k + 1] {
                        out |= self.alive[self.edges[e as usize].1 as usize * w + x];
                    }
                    let new = needs[k * w + x] | out & !kills[k * w + x];
                    changed |= new != self.alive[k * w + x];
                    self.alive[k * w + x] = new;
                }
                if changed {
                    end = end.max(self.until[k] as usize);
                }
            }
        }
        (self.needs, self.kills, self.stores) = (needs, kills, stores);
    }

    /// One walk in block order. False if a loop changed a variable that its header took for unchanged.
    fn rewrite(&mut self, b: &Body, out: &mut Body, all: bool) -> bool {
        out.clear();
        out.needs = b.needs;
        out.consts.extend_from_slice(&b.consts);
        out.syms.extend_from_slice(&b.syms);
        out.types.extend_from_slice(&b.types);
        out.sigs.extend_from_slice(&b.sigs);
        out.args.extend_from_slice(&b.args);
        out.facts.extend_from_slice(&b.facts);
        self.number.clear();
        for (s, slot) in b.slots.iter().enumerate() {
            self.number.push(out.slots.len() as u32);
            if self.stays[s] {
                out.slots.push(*slot);
            }
            for p in &mut self.parts[self.parts_of[s].0 as usize..self.parts_of[s].1 as usize] {
                p.number = out.slots.len() as u32;
                out.slots.push(Slot { size: Const::Bits(p.size as u64), align: slot.align });
            }
        }
        let w = self.words;
        self.watched.clear();
        self.watched.resize(b.slots.len(), NO);
        self.now.clear();
        self.now.resize(self.vars.len(), Ref::NONE);
        self.pool.clear();
        self.edge_pool.clear();
        self.entry_from.clear();
        self.entry.clear();
        self.is_param.clear();
        self.map.clear();
        self.map.resize(b.insts.len(), Ref::NONE);
        let mut stored = vec![0u64; w];
        for (k, q) in b.blocks.iter().enumerate() {
            out.begin(q.cold != 0, false);
            out.blocks.last_mut().unwrap().landing = q.landing;
            let mut o = Out { body: out, place: 0 };
            for v in q.start..q.start + q.params as u32 {
                o.place = b.place[v as usize];
                o.body.push(b.insts[v as usize], o.place);
                self.map[v as usize] = Ref::value(o.body.insts.len() as u32 - 1);
                self.fact(b, o.body, v);
            }
            self.enter(k, o.body, b, all, &mut stored);
            for v in q.start + q.params as u32..q.end {
                o.place = b.place[v as usize];
                self.step(b, v, &mut o);
            }
            out.end();
            // The values on the ways out.
            for e in self.edge_from[k]..self.edge_from[k + 1] {
                let to = self.edges[e as usize].1 as usize;
                let from = self.pool.len();
                self.edge_pool.push(from as u32);
                each(&self.alive[to * w..to * w + w], |v| self.pool.push(self.now[v as usize]));
                if to <= k {
                    let at = self.entry_from[to] as usize;
                    for j in 0..self.pool.len() - from {
                        let have = self.pool[from + j];
                        if !self.is_param[at + j] && have != self.entry[at + j] && have != Ref::NONE {
                            return false;
                        }
                    }
                }
            }
        }
        self.finish_edges(b, out);
        if !b.fact_of.is_empty() {
            out.fact_of.resize(out.insts.len(), 0);
        }
        true
    }

    fn fact(&self, b: &Body, out: &mut Body, v: u32) {
        if !b.fact_of.is_empty() {
            out.fact_of.resize(out.insts.len() - 1, 0);
            out.fact_of.push(b.fact_of[v as usize]);
        }
    }

    /// The variables at the start of block `k`: what all ways in agree on, or a parameter.
    fn enter(&mut self, k: usize, out: &mut Body, b: &Body, all: bool, stored: &mut [u64]) {
        let w = self.words;
        self.entry_from.push(self.entry.len() as u32);
        let header = self.until[k] > 0;
        if header {
            stored.fill(0);
            for x in self.stores[k * w..self.until[k] as usize * w].chunks_exact(w) {
                stored.iter_mut().zip(x).for_each(|(s, x)| *s |= x);
            }
        }
        let place = b.place[b.blocks[k].start as usize];
        let mut j = 0;
        let alive = std::mem::take(&mut self.alive);
        each(&alive[k * w..k * w + w], |v| {
            let mut value = Ref::NONE;
            let mut differ = header && (all || has(stored, v));
            let mut undefined = false;
            for &e in &self.into[self.into_from[k] as usize..self.into_from[k + 1] as usize] {
                if self.edges[e as usize].0 as usize >= k {
                    continue;
                }
                let x = self.pool[self.edge_pool[e as usize] as usize + j];
                if x == Ref::NONE {
                    undefined = true;
                } else if value == Ref::NONE {
                    value = x;
                } else {
                    differ |= value != x;
                }
            }
            // A value may not stand before all of this block if one way in never had it. A constant may.
            differ |= undefined && matches!(value.kind(), Kind::Value(_));
            if differ {
                let ty = self.vars[v as usize].ty.unwrap_or(int_of(self.vars[v as usize].size));
                value = out.push(Inst { op: Op::Param, ty, aux: 0, a: Ref::NONE, b: Ref::NONE, c: 0 }, place);
            }
            self.is_param.push(differ);
            self.entry.push(value);
            self.now[v as usize] = value;
            j += 1;
        });
        self.alive = alive;
    }

    fn type_of(&self, v: u32) -> Ty {
        let x = self.vars[v as usize];
        x.ty.unwrap_or(int_of(x.size))
    }
    fn renamed(&self, r: Ref) -> Ref {
        if let Kind::Value(v) = r.kind() { self.map[v as usize] } else { r }
    }
    fn var(&self, s: u32, o: u32) -> u32 {
        self.var_at[(self.base[s as usize] + o) as usize]
    }

    fn part(&self, s: u32, o: u32) -> Option<Part> {
        let v = self.var(s, o);
        (v & PART != 0).then(|| self.parts[(v & !PART) as usize])
    }
    /// The end of a copy at byte `o` of a slot, and how far it goes on in the same way.
    fn end(&self, s: u32, o: u32, n: u32, out: &mut Out) -> (End, u32) {
        if let Some(p) = self.part(s, o) {
            let a = out.push(Op::SlotAddr, Ty::Ptr, 0, Ref::NONE, Ref::NONE, p.number);
            return (End::Memory { p: a, at: if plant(68) { o } else { o - p.off }, align: p.align }, (p.off + p.size - o).min(n));
        }
        let (from, to) = self.parts_of[s as usize];
        let next = self.parts[from as usize..to as usize].iter().map(|p| p.off).find(|&x| x > o);
        (End::Vars(s, o), next.map_or(n, |x| if plant(67) { n } else { (x - o).min(n) }))
    }

    /// The end of a load or store, and whether it lies in one part. The halves of a vector may not.
    fn end_of(&self, s: u32, o: u32, ty: Ty, out: &mut Out) -> (End, bool) {
        let within = self.part(s, o).is_some_and(|p| o + ty.bytes() <= p.off + p.size);
        if within { (self.end(s, o, ty.bytes(), out).0, true) } else { (End::Vars(s, o), false) }
    }

    /// Bytes `o..o + n` of a slot as an I64 with zeros above; `n` is at most 8.
    fn wide(&self, s: u32, o: u32, n: u32, out: &mut Out) -> Ref {
        let mut all = Ref::int(0).unwrap();
        let mut k = o;
        while k < o + n {
            let v = self.var(s, k);
            let x = self.vars[v as usize];
            let end = (x.off + x.size).min(o + n);
            let now = self.now[v as usize];
            if now != Ref::NONE {
                let mut y = out.widen(now, self.type_of(v));
                y = out.shr(y, 8 * (k - x.off));
                if end < x.off + x.size {
                    y = out.and(y, low(end - k));
                }
                y = out.shl(y, 8 * (k - o));
                all = out.or(all, y);
            }
            k = end;
        }
        all
    }
    fn read(&self, s: u32, o: u32, ty: Ty, out: &mut Out) -> Ref {
        if ty == Ty::V128 {
            let (l, h) = (self.read(s, o, Ty::I64, out), self.read(s, o + 8, Ty::I64, out));
            return out.join(l, h);
        }
        if let (End::Memory { p, at, align }, _) = self.end_of(s, o, ty, out) {
            return out.push(Op::Load, ty, End::aux(align, at, Mem::ALIGN), p, Ref::NONE, at);
        }
        let v = self.var(s, o);
        let x = self.vars[v as usize];
        let now = self.now[v as usize];
        if now == Ref::NONE && o + ty.bytes() <= x.off + x.size {
            return Ref::int(0).unwrap();
        }
        if (x.off, x.size) == (o, ty.bytes()) {
            return out.view(now, self.type_of(v), ty);
        }
        let y = if o + ty.bytes() <= x.off + x.size {
            let y = out.widen(now, self.type_of(v));
            out.shr(y, 8 * (o - x.off))
        } else {
            self.wide(s, o, ty.bytes(), out)
        };
        out.narrow(y, ty)
    }
    /// Variable `v` with bytes `o..o + n` replaced by the I64 `x`, which has zeros above.
    fn with(&self, v: u32, o: u32, n: u32, x: Ref, out: &mut Out) -> Ref {
        let y = self.vars[v as usize];
        let ty = self.type_of(v);
        let shift = 8 * (o - y.off);
        let mut x = out.shl(x, shift);
        let now = self.now[v as usize];
        if n < y.size && now != Ref::NONE {
            let old = out.widen(now, ty);
            let old = out.and(old, !(low(n) << shift));
            x = out.or(old, x);
        }
        out.narrow(x, ty)
    }
    fn write(&mut self, s: u32, o: u32, ty: Ty, x: Ref, out: &mut Out) {
        if ty == Ty::V128 {
            for h in 0..2 {
                let y = out.push(Op::Half, Ty::I64, h, x, Ref::NONE, 0);
                self.write(s, o + 8 * h as u32, Ty::I64, y, out);
            }
            return;
        }
        if let (End::Memory { p, at, align }, _) = self.end_of(s, o, ty, out) {
            out.push(Op::Store, ty, End::aux(align, at, Mem::ALIGN), p, x, at);
            return;
        }
        let v = self.var(s, o);
        let y = self.vars[v as usize];
        let new = if (y.off, y.size) == (o, ty.bytes()) {
            out.view(x, ty, self.type_of(v))
        } else {
            let x = out.widen(x, ty);
            self.with(v, o, ty.bytes(), x, out)
        };
        self.assign(v, new, out);
    }
    fn assign(&mut self, v: u32, x: Ref, out: &mut Out) {
        self.now[v as usize] = x;
        let s = self.vars[v as usize].slot as usize;
        if self.watched[s] != NO {
            out.push(Op::Watch, Ty::None, 0, x, Ref::NONE, self.watched[s]);
        }
    }

    fn step(&mut self, b: &Body, v: u32, out: &mut Out) {
        let mut i = b.insts[v as usize];
        match i.op {
            Op::Same => {
                self.map[v as usize] = self.renamed(i.a);
                return;
            }
            Op::SlotAddr => {
                if !self.stays[i.c as usize] {
                    return;
                }
                i.c = self.number[i.c as usize];
            }
            Op::Offset if self.goes(i.a).is_some() => return,
            Op::Live | Op::Dead => {
                let s = i.c as usize;
                if !self.stays[s] {
                    let (from, to) = self.of_slot[s];
                    self.now[from as usize..to as usize].fill(Ref::NONE);
                    let (from, to) = self.parts_of[s];
                    for p in &self.parts[from as usize..to as usize] {
                        out.push(i.op, Ty::None, 0, Ref::NONE, Ref::NONE, p.number);
                    }
                    return;
                }
                i.c = self.number[s];
            }
            Op::Load => {
                if let Some((s, o)) = self.goes(i.a) {
                    if let (End::Memory { p, at, align }, true) = self.end_of(s, o.wrapping_add(i.c), i.ty, out) {
                        i.aux = i.aux & 0xff | End::aux(align, at, Mem::ALIGN);
                        (i.a, i.c) = (p, at);
                        self.map[v as usize] = out.body.push(i, out.place);
                        self.fact(b, out.body, v);
                        return;
                    }
                    self.map[v as usize] = self.read(s, o.wrapping_add(i.c), i.ty, out);
                    return;
                }
            }
            Op::Store => {
                if let Some((s, o)) = self.goes(i.a) {
                    let x = self.renamed(i.b);
                    if let (End::Memory { p, at, align }, true) = self.end_of(s, o.wrapping_add(i.c), i.ty, out) {
                        i.aux = i.aux & 0xff | End::aux(align, at, Mem::ALIGN);
                        (i.a, i.b, i.c) = (p, x, at);
                        out.body.push(i, out.place);
                        return;
                    }
                    self.write(s, o.wrapping_add(i.c), i.ty, x, out);
                    return;
                }
            }
            Op::Set => {
                if let Some((s, o)) = self.goes(i.a) {
                    let n = self.size(b, Ref(i.c));
                    let byte = self.renamed(i.b);
                    let mut x = out.widen(byte, Ty::I8);
                    x = match known(out.body, x) {
                        Some(x) => out.int(x.wrapping_mul(0x0101_0101_0101_0101), 8),
                        None => {
                            let m = out.int(0x0101_0101_0101_0101, 8);
                            out.push(Op::Mul, Ty::I64, 0, x, m, 0)
                        }
                    };
                    let mut k = 0;
                    while k < n {
                        let (end, m) = self.end(s, o + k, n - k, out);
                        match end {
                            End::Vars(s, o) => self.gather(s, o, m, out, |_, _, n, out| out.and(x, low(n)), |_, _, _| Ref::NONE),
                            End::Memory { p, at, align } => {
                                let p = out.behind(p, at);
                                out.push(Op::Set, Ty::None, i.aux & 0xff | End::aux(align, at, Mem::ALIGN), p, byte, Ref::int(m as i64).unwrap().0);
                            }
                        }
                        k += m;
                    }
                    return;
                }
            }
            Op::Copy => {
                let (to, from, n) = (self.goes(i.a), self.goes(i.b), self.size(b, Ref(i.c)));
                if to.is_some() || from.is_some() {
                    let mut far = |r: Ref, shift: u32| {
                        let r = self.renamed(r);
                        End::Memory { p: out.address(r), at: 0, align: i.aux as u32 >> shift & 15 }
                    };
                    let outside = (if to.is_none() { Some(far(i.a, Mem::ALIGN)) } else { None }).or_else(|| from.is_none().then(|| far(i.b, Mem::ALIGN_FROM)));
                    let mut k = 0;
                    while k < n {
                        let mut end = |x: Option<(u32, u32)>| match (x, outside) {
                            (Some((s, o)), _) => self.end(s, o + k, n - k, out),
                            (None, Some(End::Memory { p, at, align })) => (End::Memory { p, at: at + k, align }, n - k),
                            _ => unreachable!(),
                        };
                        let ((t, x), (f, y)) = (end(to), end(from));
                        self.copy(i.aux, t, f, if plant(72) { x } else { x.min(y) }, out);
                        k += x.min(y);
                    }
                    return;
                }
            }
            Op::Watch => {
                if let Some((s, o)) = self.goes(i.a) {
                    let (from, to) = self.of_slot[s as usize];
                    let mut x = Ref::NONE;
                    if i.aux == 1 && o == 0 && to == from + 1 && self.parts_of[s as usize].0 == self.parts_of[s as usize].1 {
                        self.watched[s as usize] = i.c;
                        x = self.now[from as usize];
                    }
                    out.push(Op::Watch, Ty::None, 0, x, Ref::NONE, i.c);
                    return;
                }
            }
            _ => {}
        }
        let [x, y, z] = i.op.operands();
        if x {
            i.a = self.renamed(i.a);
        }
        if y {
            i.b = self.renamed(i.b);
        }
        if z {
            i.c = self.renamed(Ref(i.c)).0;
        }
        if matches!(i.op, Op::Load | Op::Store | Op::Offset | Op::Copy | Op::Set | Op::Rmw | Op::CmpXchg | Op::Call | Op::Invoke) {
            i.a = out.address(i.a);
        }
        if i.op == Op::Copy {
            i.b = out.address(i.b);
        }
        if i.op.has_list() {
            let l = b.list(i.c);
            let at = out.body.add_list(l);
            b.list_operands(&i, |k| out.body.lists[at as usize + 1 + k] = self.renamed(Ref(l[k])).0);
            i.c = at;
        }
        self.map[v as usize] = out.body.push(i, out.place);
        self.fact(b, out.body, v);
    }

    /// New values for the variables under a range, all computed before the first is assigned. `piece` gives bytes of the source as
    /// an I64, `whole` may give a whole variable at once; both get the distance from the start.
    fn gather(&mut self, s: u32, o: u32, n: u32, out: &mut Out, mut piece: impl FnMut(&Self, u32, u32, &mut Out) -> Ref, mut whole: impl FnMut(u32, Ty, &mut Out) -> Ref) {
        let mut new = std::mem::take(&mut self.new);
        new.clear();
        let mut k = o;
        while k < o + n {
            let v = self.var(s, k);
            let x = self.vars[v as usize];
            let end = (x.off + x.size).min(o + n);
            let ty = self.type_of(v);
            let mut y = if (k, end) == (x.off, x.off + x.size) && (x.size.is_power_of_two() || plant(70)) { whole(k - o, ty, out) } else { Ref::NONE };
            if y == Ref::NONE {
                let p = piece(self, k - o, end - k, out);
                y = self.with(v, k, end - k, p, out);
            }
            new.push((v, y));
            k = end;
        }
        for &(v, y) in &new {
            self.assign(v, y, out);
        }
        self.new = new;
    }

    fn copy(&mut self, aux: u16, to: End, from: End, n: u32, out: &mut Out) {
        match (to, from) {
            (End::Vars(t, x), End::Vars(f, y)) => {
                // `whole` cannot borrow the variables too, so exact parts are looked up before.
                let mut exact = vec![];
                self.under(t, x, n, |v, all| {
                    let q = self.vars[v as usize];
                    if all {
                        let u = self.var(f, y + q.off - x);
                        let p = self.vars[u as usize];
                        if (p.off, p.size) == (y + q.off - x, q.size) {
                            exact.push((q.off - x, self.now[u as usize], self.type_of(u)));
                        }
                    }
                });
                self.gather(t, x, n, out, |s, k, n, out| s.wide(f, y + k, n, out), |k, ty, out| {
                    let Some(e) = exact.iter().find(|e| e.0 == k) else { return Ref::NONE };
                    if e.1 == Ref::NONE { Ref::int(0).unwrap() } else { out.view(e.1, e.2, ty) }
                });
            }
            (End::Vars(t, x), End::Memory { p, at, align }) => {
                let load = |k: u32, ty: Ty, out: &mut Out| out.push(Op::Load, ty, End::aux(align, at + k, Mem::ALIGN), p, Ref::NONE, at + k);
                self.gather(t, x, n, out, |_, k, n, out| {
                    let (mut all, mut at) = (Ref::int(0).unwrap(), 0);
                    while at < n {
                        let m = 1 << (n - at).ilog2();
                        let y = load(k + at, int_of(m), out);
                        let y = out.widen(y, int_of(m));
                        let y = out.shl(y, 8 * at);
                        all = out.or(all, y);
                        at += m;
                    }
                    all
                }, load);
            }
            (End::Memory { p, at: start, align }, End::Vars(f, y)) => {
                let mut k = y;
                while k < y + n {
                    let v = self.var(f, k);
                    let x = self.vars[v as usize];
                    let end = (x.off + x.size).min(y + n);
                    let now = self.now[v as usize];
                    if now != Ref::NONE {
                        if (k, end) == (x.off, x.off + x.size) && (x.size.is_power_of_two() || plant(70)) {
                            out.push(Op::Store, self.type_of(v), End::aux(align, start + k - y, Mem::ALIGN), p, now, start + k - y);
                        } else {
                            let mut at = k;
                            while at < end {
                                let m = 1 << (end - at).ilog2();
                                let z = self.read(f, at, int_of(m), out);
                                out.push(Op::Store, int_of(m), End::aux(align, start + at - y, Mem::ALIGN), p, z, start + at - y);
                                at += m;
                            }
                        }
                    }
                    k = end;
                }
            }
            (End::Memory { p, at, align }, End::Memory { p: q, at: from, align: also }) => {
                let aux = aux & 0xff | End::aux(align, at, Mem::ALIGN) | End::aux(also, from, Mem::ALIGN_FROM);
                let (p, q) = (out.behind(p, at), out.behind(q, from));
                out.push(Op::Copy, Ty::None, aux, p, q, Ref::int(n as i64).unwrap().0);
            }
        }
    }

    /// Gives every edge the arguments for the new parameters of its target.
    fn finish_edges(&mut self, b: &Body, out: &mut Body) {
        let mut l = std::mem::take(&mut self.list);
        for k in 0..b.blocks.len() {
            if self.edge_from[k] == self.edge_from[k + 1] {
                continue;
            }
            let end = out.blocks[k].end as usize - 1;
            let i = out.insts[end];
            let old = out.list(i.c);
            l.clear();
            let mut at = if i.op == Op::Invoke { 1 + old[0] as usize } else { 0 };
            l.extend_from_slice(&old[..at]);
            for e in self.edge_from[k]..self.edge_from[k + 1] {
                if i.op == Op::Switch && e > self.edge_from[k] {
                    l.push(old[at]);
                    at += 1;
                }
                let (to, n) = (old[at] as usize, old[at + 1] as usize);
                let count = l.len() + 1;
                l.extend_from_slice(&old[at..at + 2 + n]);
                at += 2 + n;
                let (from, pool) = (self.entry_from[to] as usize, self.edge_pool[e as usize] as usize);
                let alive = self.entry_from.get(to + 1).map_or(self.entry.len(), |&x| x as usize) - from;
                for j in (0..alive).filter(|&j| self.is_param[from + j]) {
                    let x = self.pool[pool + j];
                    l.push(if x == Ref::NONE { Ref::int(0).unwrap().0 } else { x.0 });
                    l[count] += 1;
                }
            }
            out.insts[end].c = out.add_list(&l);
        }
        self.list = l;
    }
}
