//! A value that moves from one slot to another had better be there from the start: `let y = x`, `Ok(x)`, a result that is returned. If
//! nobody writes one of the two while the other still matters, both get one place, and the copy is gone. Source: coalescing of copies
//! with interference on writes (Chaitin 1982), here for memory; the rest is our own. What a call may do comes from `touch`.
use crate::tidy::{known, plant};
use crate::touch::{Object, Touch};
use form::touch::places;
use form::*;

const NO: u32 = u32::MAX;
const ROUNDS: usize = 6;
/// Blocks times pairs that one function may cost.
const BUDGET: usize = 1 << 20;
const READ: u8 = 1;
const WRITE: u8 = 2;
/// The content becomes garbage.
const MARK: u8 = 4;
/// By somebody who found the address somewhere: only if it has got out before.
const MAY_READ: u8 = 16;
const MAY_WRITE: u8 = 64;
/// From here on the address is out.
const LEAK: u8 = 32;
/// The same, by a value that has the address: it can be older than a mark and still be used behind it, while a store or a call has to
/// come again.
const HELD: u8 = 128;
/// Besides `MARK`: from here to the next `live` nobody may use the slot.
const DEAD: u8 = 8;

/// Slot `part` could stand in slot `whole` at `at`, because `bytes` are copied between the two at this distance.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Pair {
    bytes: u32,
    whole: u32,
    part: u32,
    at: i64,
}
/// What instruction `v` does to bytes `from..to` of a slot.
#[derive(Clone, Copy)]
struct Access {
    v: u32,
    does: u8,
    from: i64,
    to: i64,
}
/// `store` writes to slot `to` what `load` has read from slot `from`; both can be the same `Copy`.
#[derive(Clone, Copy)]
struct Move {
    load: u32,
    store: u32,
    from: (u32, i64),
    to: (u32, i64),
    n: u32,
}

/// What one instruction does to the part and to the whole, by bytes of the place that they would share.
#[derive(Clone, Copy, Default)]
struct Event {
    v: u32,
    read: [u128; 2],
    write: [u128; 2],
    /// Written for certain and to the last byte.
    kill: [u128; 2],
    /// Written with what is there already.
    moved: [u128; 2],
    does: [u8; 2],
    /// Reads and writes of the whole outside that place.
    rest: u8,
}
impl Event {
    fn add(&mut self, e: &Event) {
        for k in 0..2 {
            self.read[k] |= e.read[k];
            self.write[k] |= e.write[k];
            self.kill[k] |= e.kill[k];
            self.moved[k] |= e.moved[k];
            self.does[k] |= e.does[k];
        }
        self.rest |= e.rest;
    }
    fn accesses(&self) -> bool {
        self.read[0] | self.read[1] | self.write[0] | self.write[1] | self.moved[0] | self.moved[1] != 0 || self.rest != 0
    }
}
#[derive(Clone, Copy, Default, PartialEq)]
struct State {
    bytes: [u128; 2],
    out: [bool; 2],
    held: [bool; 2],
    rest: bool,
}
impl State {
    fn add(&mut self, x: &State) {
        for k in 0..2 {
            self.bytes[k] |= x.bytes[k];
            self.out[k] |= x.out[k];
            self.held[k] |= x.held[k];
        }
        self.rest |= x.rest;
    }
}

#[derive(Default)]
pub struct Join {
    touch: Touch,
    uses: Vec<u32>,
    map: Vec<Ref>,
    /// By place, then in order: only the places that stand in a pair, each from `first` on.
    all: Vec<(u32, Access)>,
    first: Vec<u32>,
    wanted: Vec<bool>,
    /// What may be done through addresses that have got out, in order; and by place, what may be done to it in this way.
    strays: Vec<(u32, u8)>,
    out: Vec<u8>,
    moves: Vec<Move>,
    edges: Vec<u32>,
    edge_start: Vec<usize>,
    /// One past the last predecessor already visited in a backward sweep, or zero.
    back_end: Vec<usize>,
    /// May the program learn the slot's address?
    seen: Vec<bool>,
    /// Parameters of the function that lead to a place of its own: that of the result, and those of arguments passed by address.
    /// They stand behind the slots, but can only be the whole.
    given: Vec<u32>,
    pub joined: u64,
    pub hidden: u64,
}

/// The place that only constant offsets lead from to `r`, and their sum.
fn slot(b: &Body, given: &[u32], mut r: Ref, mut at: i64) -> Option<(u32, i64)> {
    loop {
        let Kind::Value(v) = r.kind() else { return None };
        let i = &b.insts[v as usize];
        match (i.op, i.b.kind()) {
            (Op::SlotAddr, _) => return Some((i.c, at)),
            (Op::Param, _) => return given.iter().position(|&g| g == v).map(|k| ((b.slots.len() + k) as u32, at)),
            (Op::Offset, Kind::Int(k)) => {
                at = at.wrapping_add((k as i64) << i.aux).wrapping_add(i.c as i32 as i64);
                r = i.a;
            }
            _ => return None,
        }
    }
}
/// Bytes and alignment of a place, if they are known.
fn extent(b: &Body, given: &[u32], s: u32) -> (Option<i64>, Option<i64>) {
    if let Some(s) = b.slots.get(s as usize) {
        let bits = |c| if let Const::Bits(n) = c { Some(n as i64) } else { None };
        return (bits(s.size), bits(s.align).map(|n| n.max(1)));
    }
    let a = &b.sig_args(&b.sigs[0])[given[s as usize - b.slots.len()] as usize];
    (Some(a.size as i64), Some(1 << a.align))
}
fn given(b: &Body, out: &mut Vec<u32>) {
    out.clear();
    let args = b.sig_args(&b.sigs[0]);
    let mut own = b.blocks[0].params as usize == args.len();
    for q in &b.blocks {
        b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| own &= to != 0);
    }
    if own {
        out.extend((0..args.len() as u32).filter(|&v| {
            let a = &args[v as usize];
            a.size > 0 && b.fact(v).flags & ALONE != 0 && (a.how == How::Result || a.how == How::Address && a.flags & READ_ONLY == 0)
        }));
    }
}
const fn loose(does: u8) -> u8 {
    (does & READ) * MAY_READ | (does & WRITE) / WRITE * MAY_WRITE
}
fn plain(i: &Inst) -> bool {
    i.aux & (Mem::ORDER | Mem::VOLATILE) == 0
}

impl Join {
    /// `told`: see `origin::Own`. Returns whether anything changed.
    pub fn run(&mut self, b: &mut Body, out: &mut Body, told: bool) -> bool {
        let mut any = false;
        let mut budget = BUDGET;
        for _ in 0..ROUNDS {
            let pairs = self.pairs(b);
            if pairs.is_empty() {
                break;
            }
            self.read(b, &pairs);
            let mut taken = vec![false; b.slots.len() + self.given.len()];
            let mut done: Vec<(Pair, Vec<u32>)> = vec![];
            for p in pairs {
                if taken[p.whole as usize] || taken[p.part as usize] || budget < b.blocks.len() + self.strays.len() {
                    continue;
                }
                if told && self.only_read(b, p.whole) && !plant(65) {
                    continue;
                }
                if self.seen[p.whole as usize] && self.seen[p.part as usize] && !plant(47) {
                    self.hidden += 1;
                    continue;
                }
                budget -= b.blocks.len() + self.strays.len();
                if let Some(marks) = self.fits(b, &p) {
                    (taken[p.whole as usize], taken[p.part as usize]) = (true, true);
                    done.push((p, marks));
                }
            }
            if done.is_empty() {
                break;
            }
            self.joined += done.len() as u64;
            self.write(b, out, &done);
            any = true;
        }
        any
    }

    /// The most bytes first.
    fn pairs(&mut self, b: &Body) -> Vec<Pair> {
        self.moves.clear();
        given(b, &mut self.given);
        let given = &self.given;
        let slot = |r: Ref, at: i64| slot(b, given, r, at);
        for (v, i) in b.insts.iter().enumerate() {
            let v = v as u32;
            let m = match i.op {
                Op::Store if plain(i) => {
                    let Kind::Value(l) = i.b.kind() else { continue };
                    let j = &b.insts[l as usize];
                    if j.op != Op::Load || !plain(j) || j.ty.bytes() != i.ty.bytes() {
                        continue;
                    }
                    let (Some(to), Some(from)) = (slot(i.a, i.c as i32 as i64), slot(j.a, j.c as i32 as i64)) else { continue };
                    Move { load: l, store: v, from, to, n: i.ty.bytes() }
                }
                Op::Copy if i.aux & Mem::VOLATILE == 0 => {
                    let (Some(to), Some(from), Some(n)) = (slot(i.a, 0), slot(i.b, 0), known(b, Ref(i.c)).filter(|&n| n > 0 && n < 1 << 20)) else { continue };
                    Move { load: v, store: v, from, to, n: n as u32 }
                }
                _ => continue,
            };
            if m.from.0 != m.to.0 {
                self.moves.push(m);
            }
        }
        // A load in another block may be long ago.
        let block = |v: u32| b.blocks.partition_point(|q| q.start <= v);
        self.moves.retain(|m| m.load == m.store || block(m.load) == block(m.store));
        let size = |s: u32| extent(b, given, s).0.unwrap_or(-1);
        let align = |s: u32| extent(b, given, s).1.unwrap_or(0);
        let own = |s: u32| (s as usize) < b.slots.len();
        let mut pairs: Vec<Pair> = vec![];
        for m in &self.moves {
            let (x, y) = (size(m.from.0), size(m.to.0));
            let ((whole, w), (part, p)) = if !own(m.from.0) || own(m.to.0) && (x > y || x == y && m.from.0 < m.to.0) { (m.from, m.to) } else { (m.to, m.from) };
            let at = w - p;
            if own(part) && (own(whole) || align(whole) >= align(part)) && x > 0 && y > 0 && at >= 0 && at + size(part) <= size(whole) && align(part) > 0 && align(whole) > 0 && at % align(part) == 0 {
                pairs.push(Pair { bytes: m.n, whole, part, at });
            }
        }
        pairs.sort_unstable_by_key(|p| (p.whole, p.part, p.at));
        pairs.dedup_by(|x, y| {
            let same = (x.whole, x.part, x.at) == (y.whole, y.part, y.at);
            if same {
                y.bytes += x.bytes;
            }
            same
        });
        pairs.sort_unstable_by(|x, y| y.cmp(x));
        pairs
    }

    /// Who does what to each slot.
    fn read(&mut self, b: &Body, pairs: &[Pair]) {
        self.touch.read(b);
        self.edges.clear();
        self.edge_start.clear();
        self.back_end.clear();
        self.back_end.resize(b.blocks.len(), 0);
        for (k, q) in b.blocks.iter().enumerate() {
            self.edge_start.push(self.edges.len());
            b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| {
                self.edges.push(to);
                if to as usize <= k {
                    self.back_end[to as usize] = k + 1;
                }
            });
        }
        self.edge_start.push(self.edges.len());
        let own = b.slots.len();
        let n = own + self.given.len();
        let given = &self.given;
        self.wanted.clear();
        self.wanted.resize(n, false);
        pairs.iter().for_each(|p| (self.wanted[p.whole as usize], self.wanted[p.part as usize]) = (true, true));
        self.strays.clear();
        self.seen.clear();
        let touch = &self.touch;
        let out = |s: u32| if (s as usize) < own { touch.out(s) } else { touch.stray(Ref::value(given[s as usize - own])) };
        let object = |o: Object| match o {
            Object::Slot(s) => Some(s),
            Object::Alone(v) => given.iter().position(|&g| g == v).map(|k| (own + k) as u32),
        };
        self.out.clear();
        self.out.extend((0..n as u32).map(out));
        self.seen.extend(self.out.iter().map(|&o| o != 0));
        let (all, wanted) = (&mut self.all, &self.wanted);
        all.clear();
        let mut add = |s: u32, v: u32, does: u8, from: i64, to: i64| {
            if wanted[s as usize] {
                all.push((s, Access { v, does, from, to }));
            }
        };
        for (k, &v) in given.iter().enumerate() {
            // The caller has filled an argument.
            let filled = if b.sig_args(&b.sigs[0])[v as usize].how == How::Address { WRITE } else { 0 };
            add((own + k) as u32, v, filled | if self.out[own + k] != 0 { LEAK } else { 0 }, 0, i64::MAX);
        }
        for &(s, v, at) in &self.touch.leaks {
            let again = v == at && matches!(b.insts[v as usize].op, Op::Store | Op::Rmw | Op::CmpXchg | Op::Call | Op::Invoke | Op::Return);
            let (at, does) = if plant(200) { (v, LEAK) } else { (at, if again { LEAK } else { LEAK | HELD }) };
            add(s, at, does, 0, i64::MAX);
        }
        for (v, i) in b.insts.iter().enumerate() {
            let v = v as u32;
            places(i, |p, writes| {
                let does = if matches!(i.op, Op::Rmw | Op::CmpXchg) { READ | WRITE } else if writes { WRITE } else { READ };
                if let Some((s, at)) = slot(b, given, p.at, p.offset) {
                    let (from, to) = if p.size == 0 { (0, i64::MAX) } else { (at, at.saturating_add(p.size as i64)) };
                    add(s, v, does, from, to);
                } else if let Some(s) = touch.object(p.at).and_then(object) {
                    add(s, v, does, 0, i64::MAX);
                } else {
                    self.strays.push((v, does));
                }
            });
            match i.op {
                Op::Live | Op::Dead => add(i.c, v, if i.op == Op::Dead { MARK | DEAD } else { MARK }, 0, i64::MAX),
                Op::Call | Op::Invoke | Op::Fence | Op::Rmw | Op::CmpXchg => {
                    self.strays.push((v, READ | WRITE));
                    if matches!(i.op, Op::Call | Op::Invoke) {
                        for (s, does) in touch.gets(v).filter_map(|(o, does)| object(o).map(|s| (s, does))) {
                            add(s, v, does, 0, i64::MAX);
                        }
                        let l = b.list(i.c);
                        let l = if i.op == Op::Call { l } else { &l[1..][..l[0] as usize] };
                        let args = b.sig_args(b.sig(i));
                        for (k, &r) in l.iter().enumerate() {
                            // Who writes a result does not tell where; nor does a copy on the stack.
                            let tells = args.len() != l.len() || !matches!(args[k].how, How::Result | How::Stack);
                            if tells && let Some(s) = touch.object(Ref(r)).and_then(object) {
                                self.seen[s as usize] = true;
                            }
                        }
                    }
                }
                Op::Return => {
                    for (k, &r) in given.iter().enumerate() {
                        if b.sig_args(&b.sigs[0])[r as usize].how == How::Result {
                            add((own + k) as u32, v, READ, 0, i64::MAX);
                        }
                    }
                }
                Op::Load | Op::Store | Op::Offset | Op::Copy | Op::Set | Op::Watch => {}
                _ => {
                    // An address compared or turned into a number.
                    let [x, y, z] = i.op.operands();
                    for (is, r) in [(x, i.a), (y, i.b), (z, Ref(i.c))] {
                        if is && r != Ref::NONE && let Some(s) = touch.object(r).and_then(object) {
                            self.seen[s as usize] = true;
                        }
                    }
                }
            }
        }
        self.all.sort_unstable_by_key(|(s, a)| (*s as u64) << 32 | a.v as u64);
        self.first.clear();
        let mut k = 0;
        for s in 0..=n as u32 {
            while self.all.get(k).is_some_and(|a| a.0 < s) {
                k += 1;
            }
            self.first.push(k as u32);
        }
    }
    /// Whether `s` is an argument that nobody writes to yet.
    fn only_read(&self, b: &Body, s: u32) -> bool {
        let Some(&v) = (s as usize).checked_sub(b.slots.len()).map(|k| &self.given[k]) else { return false };
        b.sig_args(&b.sigs[0])[v as usize].how == How::Address && self.out[s as usize] & WRITE == 0 && self.of(s).iter().all(|(_, a)| a.v == v || a.does & WRITE == 0)
    }
    fn of(&self, s: u32) -> &[(u32, Access)] {
        &self.all[self.first[s as usize] as usize..self.first[s as usize + 1] as usize]
    }
    /// What may be done to `s` between two instructions through an address that has got out.
    fn strays(&self, s: u32, after: u32, until: u32) -> impl Iterator<Item = (u32, u8)> {
        let out = self.out[s as usize];
        let from = if out == 0 { self.strays.len() } else { self.strays.partition_point(|x| x.0 <= after) };
        self.strays[from..].iter().take_while(move |x| x.0 < until).map(move |x| (x.0, loose(x.1 & out)))
    }

    /// Whether no byte of the two ever matters for both at the same time. If so: the marks that stay, for both together.
    fn fits(&self, b: &Body, p: &Pair) -> Option<Vec<u32>> {
        let n = extent(b, &self.given, p.part).0?;
        // One bit for `unit` bytes of the place that both would share.
        let unit = (n + 127) / 128;
        let whole = |from: i64, to: i64| if from >= to { 0 } else { u128::MAX >> (128 - (to - from)) << from };
        let some = |from: i64, to: i64| whole(from.clamp(0, n) / unit, (to.clamp(0, n) + unit - 1) / unit);
        let full = |from: i64, to: i64| whole((from.clamp(0, n) + unit - 1) / unit, if to >= n { (n + unit - 1) / unit } else { to.max(0) / unit });
        let every = some(0, n);
        // 0 is the part, 1 the whole.
        let mut events: Vec<Event> = vec![];
        for (k, s, start) in [(0, p.part, 0), (1, p.whole, p.at)] {
            // Nobody has an address before the first instruction.
            events.extend(self.strays(s, 0, u32::MAX).map(|(v, d)| {
                let mut e = Event { v, ..Event::default() };
                e.does[k] = d;
                e
            }));
            for (_, a) in self.of(s) {
                let mut e = Event { v: a.v, ..Event::default() };
                let (from, to) = (a.from.saturating_sub(start), a.to.saturating_sub(start));
                e.does[k] = a.does & (MARK | DEAD | LEAK | HELD);
                if a.does & READ != 0 {
                    e.read[k] = some(from, to);
                }
                if a.does & WRITE != 0 {
                    e.write[k] = some(from, to);
                    e.kill[k] = if a.to == i64::MAX { 0 } else { full(from, to) };
                }
                if k == 1 && (from < 0 || to > n) {
                    e.rest = a.does & (READ | WRITE);
                }
                events.push(e);
            }
        }
        let mut ignored = vec![];
        for m in &self.moves {
            let (from, to, by) = if (m.from.0, m.to.0) == (p.part, p.whole) {
                (0, 1, m.to.1 - m.from.1)
            } else if (m.from.0, m.to.0) == (p.whole, p.part) {
                (1, 0, m.from.1 - m.to.1)
            } else {
                continue;
            };
            if by != p.at {
                continue;
            }
            // What was read must still be there when it is written.
            if m.load != m.store {
                if self.strays(m.from.0, m.load, m.store).any(|x| x.1 & MAY_WRITE != 0) && !plant(45) {
                    return None;
                }
                let source = self.of(m.from.0);
                let first = source.partition_point(|(_, a)| a.v <= m.load);
                for (_, a) in source[first..].iter().take_while(|(_, a)| a.v < m.store) {
                    if a.does & MARK != 0 {
                        ignored.push(a.v);
                    } else if a.does & WRITE != 0 && a.from < m.from.1 + m.n as i64 && m.from.1 < a.to && !plant(45) {
                        return None;
                    }
                }
            }
            // The read happens where it is written.
            let at = if from == 0 { m.from.1 } else { m.to.1 };
            let mut e = Event { v: m.store, ..Event::default() };
            e.read[from] = some(at, at + m.n as i64);
            e.moved[to] = e.read[from];
            events.push(e);
        }
        ignored.sort_unstable();
        events.sort_unstable_by_key(|e| e.v);
        events.dedup_by(|e, previous| {
            if e.v != previous.v {
                return false;
            }
            previous.add(e);
            true
        });
        let mut all = events;
        for e in &mut all {
            for k in 0..2 {
                if e.moved[k] != 0 {
                    e.write[k] = 0;
                }
                if e.does[k] & MARK != 0 && ignored.binary_search(&e.v).is_ok() {
                    e.does[k] = 0;
                }
            }
        }
        let blocks = b.blocks.len();
        let successors = |k: usize| &self.edges[self.edge_start[k]..self.edge_start[k + 1]];
        let mut at = Vec::with_capacity(blocks + 1);
        let mut e = 0;
        for q in &b.blocks {
            at.push(e);
            while e < all.len() && all[e].v < q.end {
                e += 1;
            }
        }
        at.push(e);
        // What only somebody with a stray address does is real if the address may be out.
        let real = |x: &State, e: &mut Event| {
            for k in 0..2 {
                if (x.out[k] || e.does[k] & LEAK != 0) && !plant(48) {
                    e.read[k] |= if e.does[k] & MAY_READ != 0 { every } else { 0 };
                    e.write[k] |= if e.does[k] & MAY_WRITE != 0 { every } else { 0 };
                    if k == 1 {
                        e.rest |= if e.does[k] & MAY_READ != 0 { READ } else { 0 } | if e.does[k] & MAY_WRITE != 0 { WRITE } else { 0 };
                    }
                }
            }
        };
        // Forward: what may have been written since the last mark, and may the address be out.
        let step = |mut x: State, e: &Event| {
            for k in 0..2 {
                if e.does[k] & MARK != 0 {
                    (x.bytes[k], x.out[k]) = (0, x.held[k] && e.does[k] & DEAD == 0);
                    x.rest &= k == 0;
                }
                x.bytes[k] |= e.write[k] | e.moved[k];
                x.out[k] |= e.does[k] & LEAK != 0;
                x.held[k] |= e.does[k] & HELD != 0;
            }
            x.rest |= e.rest & WRITE != 0;
            x
        };
        let mut begun = vec![State::default(); blocks];
        // Only a back edge can change a block whose turn has passed.
        let mut start = 0;
        while start < blocks {
            let pending = start..blocks;
            start = blocks;
            for k in pending {
                let x = all[at[k]..at[k + 1]].iter().fold(begun[k], |x, e| {
                    let mut e = *e;
                    real(&x, &mut e);
                    step(x, &e)
                });
                for &to in successors(k) {
                    let state = &mut begun[to as usize];
                    let old = *state;
                    state.add(&x);
                    if to as usize <= k && old != *state {
                        start = start.min(to as usize);
                    }
                }
            }
        }
        for k in 0..blocks {
            all[at[k]..at[k + 1]].iter_mut().fold(begun[k], |x, e| {
                real(&x, e);
                step(x, e)
            });
        }
        // Backward: what may still be read.
        let back = |mut x: State, e: &Event| {
            for k in 0..2 {
                if e.does[k] & MARK != 0 {
                    x.bytes[k] = 0;
                    x.rest &= k == 0;
                }
                x.bytes[k] = x.bytes[k] & !e.kill[k] | e.read[k];
            }
            x.rest |= e.rest & READ != 0;
            x
        };
        let after = |needed: &[State], k: usize| {
            let mut x = State::default();
            for &to in successors(k) {
                let y = &needed[to as usize];
                x.bytes[0] |= y.bytes[0];
                x.bytes[1] |= y.bytes[1];
                x.rest |= y.rest;
            }
            x
        };
        let mut needed = vec![State::default(); blocks];
        let mut end = blocks;
        while end > 0 {
            let pending = 0..end;
            end = 0;
            for k in pending.rev() {
                let x = all[at[k]..at[k + 1]].iter().rev().fold(after(&needed, k), back);
                if self.back_end[k] > end && needed[k] != x {
                    end = self.back_end[k];
                }
                needed[k] = x;
            }
        }
        let mut stay = vec![false; all.len()];
        let mut later = vec![];
        for k in 0..blocks {
            if at[k] == at[k + 1] {
                continue;
            }
            let mut x = after(&needed, k);
            later.clear();
            for e in all[at[k]..at[k + 1]].iter().rev() {
                later.push(x);
                x = back(x, e);
            }
            let mut x = begun[k];
            for (e, stay) in all[at[k]..at[k + 1]].iter().zip(&mut stay[at[k]..at[k + 1]]) {
                let y = later.pop().unwrap();
                let matters = [0, 1].map(|k| x.bytes[k] & y.bytes[k]);
                for (me, other) in [(0, 1), (1, 0)] {
                    if e.write[me] & (matters[other] | e.read[other] | e.write[other]) != 0 && !plant(46) {
                        return None;
                    }
                }
                // A mark makes garbage of everything in the place.
                *stay = e.does[0] & MARK != 0 && matters[1] == 0 && !(x.rest && y.rest) || e.does[1] & MARK != 0 && matters[0] == 0 || plant(49);
                x = step(x, e);
            }
        }
        // The caller's places have no marks.
        if p.whole as usize >= b.slots.len() {
            return Some(vec![]);
        }
        // Every access must stand behind a `live` on all ways; if not, the place lives throughout.
        let run = |mut x: bool, k: usize, bad: &mut bool| {
            let e = &all[k];
            if (e.does[0] | e.does[1]) & MARK != 0 {
                if stay[k] {
                    x = b.insts[e.v as usize].op == Op::Live;
                }
            } else {
                *bad |= !x && e.accesses();
            }
            x
        };
        let mut lives = vec![true; blocks];
        lives[0] = false;
        let mut bad = false;
        let mut start = 0;
        while start < blocks {
            let pending = start..blocks;
            start = blocks;
            for k in pending {
                let x = (at[k]..at[k + 1]).fold(lives[k], |x, e| run(x, e, &mut false));
                if !x {
                    for &to in successors(k) {
                        if std::mem::replace(&mut lives[to as usize], false) && to as usize <= k {
                            start = start.min(to as usize);
                        }
                    }
                }
            }
        }
        for k in 0..blocks {
            (at[k]..at[k + 1]).fold(lives[k], |x, e| run(x, e, &mut bad));
        }
        Some(if bad { vec![] } else { (0..all.len()).filter(|&e| stay[e] && (all[e].does[0] | all[e].does[1]) & MARK != 0).map(|e| all[e].v).collect() })
    }

    fn write(&mut self, b: &mut Body, out: &mut Body, done: &[(Pair, Vec<u32>)]) {
        let n = b.slots.len();
        let mut to = vec![(NO, 0i64); n + self.given.len()];
        let mut whole = vec![false; n + self.given.len()];
        let mut stay: Vec<u32> = done.iter().flat_map(|d| d.1.iter().copied()).collect();
        stay.sort_unstable();
        for (p, _) in done {
            to[p.part as usize] = (p.whole, p.at);
            whole[p.whole as usize] = true;
            if (p.whole as usize) < n {
                let (Const::Bits(x), Const::Bits(y)) = (b.slots[p.part as usize].align, b.slots[p.whole as usize].align) else { unreachable!() };
                b.slots[p.whole as usize].align = Const::Bits(x.max(y));
            }
        }
        let same = Inst { op: Op::Same, ty: Ty::None, aux: 0, a: Ref::int(0).unwrap(), b: Ref::NONE, c: 0 };
        for m in &self.moves {
            let at = |(s, at): (u32, i64)| if to[s as usize].0 != NO { (to[s as usize].0, at + to[s as usize].1) } else { (s, at) };
            if at(m.from) == at(m.to) {
                b.insts[m.store as usize] = same;
            }
        }
        for (v, i) in b.insts.iter_mut().enumerate() {
            if matches!(i.op, Op::Live | Op::Dead) && (whole[i.c as usize] || to[i.c as usize].0 != NO) {
                if stay.binary_search(&(v as u32)).is_err() {
                    *i = same;
                } else if to[i.c as usize].0 != NO {
                    i.c = to[i.c as usize].0;
                }
            }
        }
        let given = &self.given;
        b.copy_into(out, &mut self.map, &mut self.uses, |out, mut i| {
            if i.op == Op::SlotAddr && to[i.c as usize].0 != NO {
                let (s, at) = to[i.c as usize];
                if s as usize >= n {
                    // The parameters come first and stay.
                    return Inst { op: Op::Offset, ty: Ty::Ptr, aux: 0, a: Ref::value(given[s as usize - n]), b: Ref::int(0).unwrap(), c: at as u32 };
                }
                i.c = s;
                if at != 0 {
                    let a = out.push(i, 0);
                    return Inst { op: Op::Offset, ty: Ty::Ptr, aux: 0, a, b: Ref::int(0).unwrap(), c: at as u32 };
                }
            }
            i
        });
        std::mem::swap(b, out);
    }
}
