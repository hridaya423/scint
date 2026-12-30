//! With `tight`: which register, or the frame, each value that leaves its block has wherever a block begins, so that the ways
//! between blocks seldom move anything. The walk that writes code follows this where it can and puts values back at the edges
//! where it could not.
use super::*;

/// A value that lives in the frame: stored where it is made, fetched where it is read.
pub(super) const MEMORY: u8 = 254;
/// What an instruction in a cold block counts, against 1 for one that runs once per call.
const COLD: f32 = 0.1;
/// Registers that values with seats may take in one block, by class. The others are for what lives inside it.
const MOST: [u32; 2] = [11, 12];
/// In a loop that needs more for itself they get fewer, but this many always.
const LEAST: [u32; 2] = [6, 6];
/// In this order if nothing else speaks for one: rax, rcx and rdx have other work, and callee-saved ones cost a push and a pop.
const FIRST: [u8; 14] = [6, 7, 8, 9, 10, 3, 5, 14, 15, 12, 13, 2, 1, 0];

/// In `Seats::becomes`: not a parameter but a register, for an argument of a call or a result.
const REGISTER: u32 = NONE - 32;

#[derive(Default)]
pub(super) struct Seats {
    /// By number among the values that leave their block: a register, `MEMORY`, or `NO` for no opinion.
    pub of: Vec<u8>,
    /// For a value inside a block: the parameter that it becomes at the end, or the register in which its last reader wants it,
    /// by instruction.
    becomes: Vec<u32>,
    /// The register of a parameter once its block has been planned, by instruction.
    entry: Vec<u8>,
    /// By block: registers that are somebody's seat somewhere in it, and those that are still at its end.
    pub reserve: Vec<u32>,
    pub tail: Vec<u32>,
    head: Vec<u32>,
    ends: Vec<[u32; 32]>,
    begins: Vec<[u32; 32]>,
    pub(super) often: Vec<f32>,
    depth: Vec<i32>,
    known: Vec<Global>,
    /// Blocks into which a value lives on, each with the last reader or `NONE` if it lives on from there.
    lives: Vec<(u32, u32)>,
    order: Vec<u32>,
    hints: Vec<(u32, u32, f32)>,
    /// By block: how many registers values with seats may take.
    most: Vec<[u32; 2]>,
    /// How many values of a block, by class, are read for the last time at each of its instructions.
    done: Vec<[u32; 2]>,
}

#[derive(Clone, Copy, Default)]
struct Global {
    weight: f32,
    calls: f32,
    len: u32,
    last: u32,
    lives: (u32, u32),
    /// Its own block, and where in it it begins.
    block: u32,
    from: u32,
}

impl Compiler {
    pub(super) fn seat(&self, v: u32) -> u8 {
        let g = self.v[v as usize].global;
        if g == NONE || !self.seated { NO } else { self.seats.of[g as usize] }
    }
    /// The register where the value would best be.
    pub(super) fn wants(&self, v: u32) -> u8 {
        if !self.seated {
            return NO;
        }
        let g = self.v[v as usize].global;
        if g != NONE {
            return self.seats.of[g as usize];
        }
        match self.seats.becomes[v as usize] {
            NONE => NO,
            p if p >= REGISTER => (p - REGISTER) as u8,
            p if self.seats.entry[p as usize] != NO => self.seats.entry[p as usize],
            p => self.seat(p),
        }
    }

    pub(super) fn find_seats(&mut self, b: &Body) {
        let mut s = std::mem::take(&mut self.seats);
        self.seated = self.words > 0 && self.fill_seats(b, &mut s);
        self.seats = s;
    }

    fn fill_seats(&mut self, b: &Body, s: &mut Seats) -> bool {
        let (blocks, globals) = (b.blocks.len(), self.globals.len());
        let all: usize = self.live.iter().map(|w| w.count_ones() as usize).sum();
        if all > 1 << 22 {
            return false;
        }
        s.of.clear();
        s.of.resize(globals, NO);
        s.becomes.clear();
        s.becomes.resize(b.insts.len(), NONE);
        s.entry.clear();
        s.entry.resize(b.insts.len(), NO);
        for m in [&mut s.head, &mut s.tail, &mut s.reserve] {
            m.clear();
            m.resize(blocks, 0);
        }
        s.ends.clear();
        s.ends.resize(blocks, [0; 32]);
        s.begins.clear();
        s.begins.resize(blocks, [NONE; 32]);
        self.how_often(b, s);
        s.most.clear();
        s.most.resize(blocks, MOST);

        s.known.clear();
        s.known.resize(globals, Global::default());
        for l in self.live.chunks_exact(self.words) {
            for (w, &l) in l.iter().enumerate() {
                for g in ones(l) {
                    s.known[w * 64 + g].lives.1 += 1;
                }
            }
        }
        let mut at = 0;
        for k in &mut s.known {
            (k.lives, at) = ((at, at), at + k.lives.1);
        }
        s.lives.clear();
        s.lives.resize(all, (0, 0));
        s.hints.clear();
        for n in 0..self.order.len() {
            self.look_at_block(b, s, self.order[n] as usize);
        }
        // Where the function's own arguments come from.
        let _ = places(b, &b.sigs[0], &[], |k, w, _| {
            if let Where::Reg(r) = w
                && let Some(v) = self.v.get(k)
                && v.global != NONE
            {
                s.hints.push((v.global, r as u32, 1.0));
            }
        });
        s.hints.sort_unstable_by_key(|h| h.0);
        s.order.clear();
        s.order.extend(0..globals as u32);
        let dense = |g: u32| {
            let k = &s.known[g as usize];
            k.weight / ((k.len + 16) as f32).sqrt()
        };
        s.order.sort_unstable_by(|&x, &y| dense(y).total_cmp(&dense(x)).then(x.cmp(&y)));
        let mut used = 0;
        for n in 0..globals {
            self.find_seat(b, s, s.order[n], &mut used);
        }
        for k in 0..blocks {
            s.reserve[k] = s.head[k] | s.tail[k];
        }
        true
    }

    fn how_often(&self, b: &Body, s: &mut Seats) {
        let blocks = b.blocks.len();
        s.depth.clear();
        s.depth.resize(blocks + 1, 0);
        // The last block that leads back to each one ends its loop.
        s.often.clear();
        s.often.resize(blocks, -1.0);
        for k in 0..blocks {
            for w in self.bl[k].ways.0..self.bl[k].ways.1 {
                let to = self.ways[w as usize] as usize;
                if to <= k {
                    s.often[to] = s.often[to].max(k as f32);
                }
            }
        }
        for k in 0..blocks {
            if s.often[k] >= 0.0 {
                s.depth[k] += 1;
                s.depth[s.often[k] as usize + 1] -= 1;
            }
        }
        let mut depth = 0;
        for k in 0..blocks {
            depth += s.depth[k];
            s.often[k] = if b.blocks[k].cold != 0 { COLD } else { [1.0, 8.0, 64.0, 512.0][depth.clamp(0, 3) as usize] };
        }
    }

    fn look_at_block(&mut self, b: &Body, s: &mut Seats, k: usize) {
        self.live_out(k);
        let (block, often) = (b.blocks[k], s.often[k]);
        let calls = self.calls.partition_point(|&c| c < block.start)..self.calls.partition_point(|&c| c < block.end);
        let calls = &self.calls[calls];
        for n in block.start + block.params as u32..block.end {
            let own = &self.v[n as usize];
            if own.skip != 0 {
                continue;
            }
            for r in own.reads..own.reads + own.count {
                let g = self.v[self.reads[r as usize] as usize].global;
                if g != NONE {
                    let x = &mut s.known[g as usize];
                    x.weight += often;
                    x.last = n;
                }
            }
            let i = &b.insts[n as usize];
            match i.op {
                Op::Call | Op::Invoke => {
                    #[cfg(target_os = "windows")]
                    {
                        let sig = b.sig(i);
                        let given = given_to(b, i);
                        let _ = places(b, &sig, given, |k, w, _| {
                            if let Where::Reg(r) = w
                                && let Some(&a) = given.get(k)
                                && let Kind::Value(v) = Ref(a).kind()
                            {
                                let own = &self.v[v as usize];
                                if own.global != NONE {
                                    s.hints.push((own.global, r as u32, often));
                                } else if own.last == n && !self.crosses(v, n) {
                                    s.becomes[v as usize] = REGISTER + r as u32;
                                }
                            }
                        });
                    }
                    #[cfg(not(target_os = "windows"))]
                    {
                        let (mut ints, mut floats) = (0, 0);
                        for &a in given_to(b, i) {
                            let Kind::Value(v) = Ref(a).kind() else {
                                ints += 1;
                                continue;
                            };
                            let r = if is_float(b.insts[v as usize].result()) {
                                floats += 1;
                                15 + floats
                            } else {
                                ints += 1;
                                if ints > 6 { NONE } else { ARGS[ints - 1] as u32 }
                            };
                            let own = &self.v[v as usize];
                            if r >= 24 {
                            } else if own.global != NONE {
                                s.hints.push((own.global, r, often));
                            } else if own.last == n && !self.crosses(v, n) {
                                s.becomes[v as usize] = REGISTER + r;
                            }
                        }
                    }
                    if i.op == Op::Call && own.global != NONE {
                        s.hints.push((own.global, if is_float(i.ty) { 16 } else { 0 }, often));
                    }
                }
                // One factor or the dividend has to be in rax.
                Op::MulWide | Op::DivRem | Op::UDiv | Op::SDiv | Op::URem | Op::SRem if self.fixes.binary_search_by_key(&n, |x| x.0).is_ok() => {
                    for a in [i.a, i.b].into_iter().take(if i.op == Op::MulWide { 2 } else { 1 }) {
                        if let Kind::Value(v) = a.kind()
                            && self.v[v as usize].global == NONE
                            && self.v[v as usize].last == n
                            && !self.driven_out(v, n, 1)
                        {
                            s.becomes[v as usize] = REGISTER;
                            break;
                        }
                    }
                }
                Op::Return => {
                    let to = result_places(b, &b.sigs[0]);
                    for (&a, to) in b.list(i.c).iter().zip(to) {
                        if let Kind::Value(v) = Ref(a).kind() {
                            match self.v[v as usize].global {
                                NONE if !self.crosses(v, n) => s.becomes[v as usize] = REGISTER + to as u32,
                                NONE => {}
                                g => s.hints.push((g, to as u32, often)),
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for w in 0..self.words {
            for bit in ones(self.live[k * self.words + w]) {
                let x = &mut s.known[w * 64 + bit];
                let on = self.out[w] >> bit & 1 == 1;
                s.lives[x.lives.1 as usize] = (k as u32, if on { NONE } else { x.last });
                x.lives.1 += 1;
                let end = if on { block.end } else { x.last };
                x.len += end - block.start;
                x.calls += often * calls.partition_point(|&c| c < end) as f32;
            }
        }
        let end = self.bl.get(k + 1).map_or(self.globals.len() as u32, |x| x.first_global);
        for g in self.bl[k].first_global..end {
            let v = self.globals[g as usize];
            let x = &mut s.known[g as usize];
            (x.block, x.from) = (k as u32, if v < block.start + block.params as u32 { block.start } else { v });
            x.weight += often;
            x.len += block.end - x.from;
            x.calls += often * (calls.len() - calls.partition_point(|&c| c <= x.from)) as f32;
        }
        if often > 1.0 {
            self.leave_room(b, s, k);
        }
        b.edges(&b.insts[block.end as usize - 1], |to, args, before, unwinds| {
            let first = b.blocks[to as usize].start;
            for n in 0..before {
                let p = &self.v[(first + n) as usize];
                if p.global != NONE {
                    s.hints.push((p.global, if is_float(b.insts[(first + n) as usize].ty) { 16 } else if unwinds { 0 } else { 2 * n }, often));
                }
            }
            for (n, &a) in args.iter().enumerate() {
                let p = first + before + n as u32;
                let g = self.v[p as usize].global;
                if let Kind::Value(a) = Ref(a).kind() {
                    let x = self.v[a as usize].global;
                    if x == NONE {
                        // Of several ways the one that is taken most.
                        let old = s.becomes[a as usize];
                        if old >= REGISTER || s.often[b.blocks.partition_point(|x| x.start <= old) - 1] < s.often[to as usize] {
                            s.becomes[a as usize] = p;
                        }
                    } else if g != NONE && x != g {
                        s.hints.push((g, 32 + x, often));
                        s.hints.push((x, 32 + g, often));
                    }
                }
            }
        });
    }

    /// What a loop needs for the values that live inside one of its blocks is not given to values that only pass through:
    /// those would drive the others into the frame and back in every round.
    fn leave_room(&self, b: &Body, s: &mut Seats, k: usize) {
        let block = b.blocks[k];
        s.done.clear();
        s.done.resize((block.end - block.start) as usize, [0; 2]);
        let (mut now, mut top) = ([0u32; 2], [0u32; 2]);
        for n in block.start..block.end {
            let done = s.done[(n - block.start) as usize];
            let v = &self.v[n as usize];
            for c in 0..2 {
                now[c] -= done[c];
            }
            let made = v.skip == 0 || b.insts[n as usize].op == Op::Second;
            if made && v.uses > 0 && v.global == NONE && v.marks & WANTED == 0 {
                let c = is_float(b.insts[n as usize].result()) as usize;
                now[c] += 1;
                s.done[(v.last.min(block.end - 1) - block.start) as usize][c] += 1;
            }
            for c in 0..2 {
                top[c] = top[c].max(now[c]);
            }
        }
        for c in 0..2 {
            s.most[k][c] = [self.ints, FLOATS][c].count_ones().saturating_sub(top[c]).clamp(LEAST[c], MOST[c]);
        }
    }

    /// What the instructions of block `k` that need registers for themselves cost a value that lives there `from`..`last`.
    fn in_the_way(&self, b: &Body, s: &Seats, k: usize, from: u32, last: u32, cost: &mut [f32; 32]) {
        let end = last.min(b.blocks[k].end);
        for x in self.fixes[self.fixes.partition_point(|x| x.0 < from)..].iter().take_while(|x| x.0 < end).take(8) {
            for r in bits(x.1) {
                cost[r as usize] += s.often[k];
            }
        }
    }

    fn find_seat(&self, b: &Body, s: &mut Seats, g: u32, used: &mut u32) {
        let x = s.known[g as usize];
        let v = self.globals[g as usize];
        let float = is_float(b.insts[v as usize].result());
        let class = if float { FLOATS } else { self.ints };
        let own = x.block as usize;
        let mut free = class & !s.tail[own];
        for r in bits(s.head[own] & free) {
            if s.ends[own][r as usize] > x.from {
                free &= !(1 << r);
            }
        }
        let mut cost = [0f32; 32];
        let full = |k: usize| ((s.head[k] | s.tail[k]) & class).count_ones() >= s.most[k][float as usize];
        let mut is_full = full(own);
        for &(k, last) in &s.lives[x.lives.0 as usize..x.lives.1 as usize] {
            let k = k as usize;
            free &= !s.head[k];
            for r in bits(s.tail[k] & free) {
                if last == NONE || s.begins[k][r as usize] < last {
                    free &= !(1 << r);
                }
            }
            is_full |= full(k);
            if free == 0 || is_full {
                break;
            }
            self.in_the_way(b, s, k, b.blocks[k].start, last, &mut cost);
        }
        self.in_the_way(b, s, own, x.from + 1, if x.lives.0 != x.lives.1 { NONE } else { self.v[v as usize].last }, &mut cost);
        s.of[g as usize] = MEMORY;
        if free == 0 || is_full {
            return;
        }
        for r in 0..32 {
            if KEPT >> r & 1 == 0 {
                cost[r] += 3.0 * x.calls;
            } else if *used >> r & 1 == 0 {
                cost[r] += 1.0;
            }
        }
        let k = s.hints.partition_point(|h| h.0 < g);
        for h in s.hints[k..].iter().take_while(|h| h.0 == g) {
            let r = if h.1 < 32 { h.1 } else { s.of[h.1 as usize - 32] as u32 };
            if r < 32 {
                cost[r as usize] -= h.2;
            }
        }
        let mut best = (x.weight, MEMORY);
        let mut try_one = |n: usize, r: u8| {
            let c = cost[r as usize] + n as f32 * 0.01;
            if free >> r & 1 == 1 && c < best.0 {
                best = (c, r);
            }
        };
        if float {
            (0..15).for_each(|n| try_one(n, 16 + n as u8));
        } else {
            FIRST.iter().enumerate().for_each(|(n, &r)| try_one(n, r));
        }
        let r = best.1;
        if r == MEMORY {
            return;
        }
        s.of[g as usize] = r;
        *used |= 1 << r;
        s.tail[own] |= 1 << r;
        s.begins[own][r as usize] = x.from;
        for n in x.lives.0..x.lives.1 {
            let (k, last) = s.lives[n as usize];
            s.head[k as usize] |= 1 << r;
            s.ends[k as usize][r as usize] = last;
            if last == NONE {
                s.tail[k as usize] |= 1 << r;
                s.begins[k as usize][r as usize] = 0;
            }
        }
    }

    /// The function's arguments go to their seats.
    pub(super) fn sit_down(&mut self, b: &Body, u: &Unit) {
        self.moves.clear();
        let there = !self.empty & !self.temps;
        let (mut wanted, mut new) = (0u32, [NO; 32]);
        for r in bits(there) {
            let s = self.seat(self.at[r as usize]);
            if s < 32 {
                (wanted, new[r as usize]) = (wanted | 1 << s, s);
            }
        }
        for r in bits(there) {
            let v = self.at[r as usize];
            let t = b.insts[v as usize].ty;
            let s = self.seat(v);
            let from = Src::At(Place::Reg(r));
            if s == MEMORY {
                if !self.v[v as usize].loc.home {
                    let home = self.home_of(v, t);
                    self.moves.push(Move::new(Place::Stack(home), from, t));
                    self.v[v as usize].loc.home = true;
                }
            }
            if s >= 32 && wanted >> r & 1 == 1 {
                let free = if r < 16 { self.ints } else { FLOATS } & !KEPT & !wanted & !there & !self.reserved;
                if free != 0 {
                    wanted |= free & free.wrapping_neg();
                    new[r as usize] = lowest(free);
                } else if !self.v[v as usize].loc.home {
                    let home = self.home_of(v, t);
                    self.moves.push(Move::new(Place::Stack(home), from, t));
                    self.v[v as usize].loc.home = true;
                }
            } else if s >= 32 {
                new[r as usize] = r;
            }
            if new[r as usize] != NO && new[r as usize] != r {
                self.moves.push(Move::new(Place::Reg(new[r as usize]), from, t));
            }
        }
        self.make_moves(b, u);
        let old = self.at;
        bits(there).for_each(|r| self.free(r));
        for r in bits(there) {
            if new[r as usize] != NO {
                self.set(new[r as usize], old[r as usize]);
            }
        }
    }

    /// Takes a fresh result to its seat. The flags stay as they are.
    pub(super) fn settle_result(&mut self, b: &Body, v: u32) {
        let r = self.v[v as usize].loc.reg;
        if r == NO {
            return;
        }
        let s = self.seat(v);
        if s == MEMORY {
            self.send_home(b, v);
        } else if s < 32 && s != r && self.at[s as usize] == NONE {
            self.copy_reg(s, r);
            self.free(r);
            self.set(s, v);
        }
    }

    /// Where the values are when block `to` begins, decided once and for all ways into it.
    pub(super) fn plan_entry(&mut self, b: &Body, to: u32, args: &[u32], given: &[u8]) {
        let t = to as usize;
        let start = b.blocks[t].start;
        let first = self.entries.len() as u32;
        let single = self.bl[t].ways_in == 1;
        let reserve = self.seats.reserve[t];
        let mut taken = 0u32;
        for seated in [true, false] {
            for w in 0..self.words {
                for bit in ones(self.live[t * self.words + w]) {
                    let v = self.globals[w * 64 + bit];
                    let s = self.seats.of[w * 64 + bit];
                    if (s < 32) != seated {
                        continue;
                    }
                    let now = self.v[v as usize].loc;
                    debug_assert!(now != NOWHERE, "v{v} is needed in block {to} and nowhere");
                    let loc = if seated && !single {
                        Loc { reg: s, home: false }
                    } else if !single {
                        Loc { reg: NO, home: true }
                    } else if now.reg == NO || now.reg == s {
                        now
                    } else if (reserve | taken) >> now.reg & 1 == 0 {
                        now
                    } else if seated {
                        Loc { reg: s, ..now }
                    } else {
                        Loc { reg: NO, home: true }
                    };
                    if loc.reg != NO {
                        taken |= 1 << loc.reg;
                    }
                    self.entries.push(Entry { value: v, loc });
                }
            }
        }
        for k in 0..b.blocks[t].params as usize {
            let p = start + k as u32;
            if self.v[p as usize].uses == 0 {
                continue;
            }
            let ty = b.insts[p as usize].ty;
            let mut reg = self.seat(p);
            if reg == NO {
                let from = if k < given.len() { Src::At(Place::Reg(given[k])) } else { self.source(Ref(args[k - given.len()])) };
                let mut free = if is_float(ty) { FLOATS } else { self.ints } & !taken & !reserve;
                // In a loop also not where the next instruction wants what it reads.
                let until = if self.seats.often[t] > 1.0 { b.blocks[t].end } else { self.v[p as usize].last };
                let stays = free & !self.fixed(p, until);
                if !is_float(ty) && stays != 0 {
                    free = stays;
                }
                let crosses = self.crosses(p, self.v[p as usize].last);
                reg = match from {
                    Src::At(Place::Reg(r)) if free >> r & 1 == 1 && (!crosses || KEPT >> r & 1 == 1) => r,
                    _ => {
                        let good = free & (!KEPT | self.used_kept);
                        let empty = good & !KEPT & self.empty;
                        match (crosses && free & KEPT != 0, empty != 0, good & !KEPT != 0, good != 0, free != 0) {
                            (true, ..) if good & KEPT != 0 => lowest(good & KEPT),
                            (true, ..) => lowest(free & KEPT),
                            (_, true, ..) => lowest(empty),
                            (_, _, true, ..) => lowest(good & !KEPT),
                            (.., true, _) => lowest(good),
                            (.., true) => lowest(free),
                            _ => NO,
                        }
                    }
                };
            } else if reg == MEMORY {
                reg = NO;
            }
            self.seats.entry[p as usize] = reg;
            if reg != NO {
                taken |= 1 << reg;
                self.used_kept |= KEPT & 1 << reg;
            } else {
                self.home_of(p, ty);
            }
            self.entries.push(Entry { value: p, loc: Loc { reg, home: reg == NO } });
        }
        self.bl[t].entry = (first, self.entries.len() as u32);
    }
    /// The registers that instructions between the two need for themselves.
    fn fixed(&self, from: u32, to: u32) -> u32 {
        self.fixes[self.fixes.partition_point(|x| x.0 <= from)..].iter().take_while(|x| x.0 < to).take(8).fold(0, |m, x| m | x.1)
    }
    fn driven_out(&self, from: u32, to: u32, by: u32) -> bool {
        self.fixed(from, to) & by != 0 || self.crosses(from, to)
    }
    fn crosses(&self, from: u32, to: u32) -> bool {
        self.calls.get(self.calls.partition_point(|&c| c <= from)).is_some_and(|&c| c < to)
    }
}
