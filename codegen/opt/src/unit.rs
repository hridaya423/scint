//! All functions of one unit: callees first, calls into bodies, slots into values, until no call to a small known function is left.
use crate::Opt;
use crate::inline::{Card, Wish, args_of, direct};
use crate::origin::{Known, Own};
use crate::team::{Crew, each};
use form::*;
use std::sync::{Mutex, OnceLock};

pub struct Func {
    pub sym: u32,
    pub body: Body,
    pub wish: Wish,
    /// The program will use exactly this body.
    pub exact: bool,
    /// Nobody outside the unit can name it.
    pub hidden: bool,
    /// What the new numbers in `body` mean. Empty at first.
    pub own: Own,
}

/// In instructions, 5 of LLVM's cost units each.
#[derive(Clone, Copy)]
pub struct Limits {
    pub plain: i32,
    pub hint: i32,
    pub cold: i32,
    /// The only call of a hidden function. Then the body stands once either way, and what the caller knows about the arguments removes
    /// parts of it; a limit here made one program 15% larger or smaller by chance.
    pub only: i32,
    /// A caller of this many instructions takes only what makes it smaller.
    pub caller: usize,
    /// Stop growing a large caller except for small wrappers and mandated inlines.
    pub growth: usize,
    /// Smaller budget for repeated work outside loops in large callers and for widely shared functions.
    pub repeated: Option<i32>,
    /// A callee of up to so many times the limit is looked at with the arguments of the call.
    pub look: i32,
    /// Percent on top of the limit: for a callee that is half vectors, and for one that runs a single block.
    pub vector: i32,
    pub one: i32,
    pub rounds: u32,
    pub threads: u32,
    pub loops: u32,
    /// To find a wrong function: only so many get the loop stage.
    pub upto: u32,
    /// A function that runs at most so many times takes only what it takes on cold ways, outside its loops.
    pub few: u32,
    /// The symbol that the program starts with, NO if this is not known.
    pub start: u32,
    /// LLVM cannot take over: every form is checked before others take it in, and a function that fails is optimized again, carefully.
    pub alone: bool,
    /// Whether a value that got lost counts, which costs nothing.
    pub checked: bool,
    /// For a test: the function that `crate::WRECK` is for, and the pass.
    pub broken: (u32, &'static str),
}
impl Limits {
    pub fn aggressive(&mut self) {
        self.plain = 250;
        self.hint = 250;
        self.growth = 6144;
        self.repeated = Some(30);
    }
}
impl Default for Limits {
    fn default() -> Self {
        let get = |k: &str, d: i32| form::switch(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        Limits { plain: get("INLINE", 50), hint: get("INLINE_HINT", 65), cold: get("INLINE_COLD", 9), only: get("INLINE_ONLY", 100_000), caller: get("INLINE_CALLER", 20_000) as usize, growth: 1024, repeated: None, look: get("INLINE_LOOK", 6), vector: get("INLINE_VECTOR", 150), one: get("INLINE_ONE", 50), rounds: get("INLINE_ROUNDS", 4) as u32, threads: get("THREAD_ROUNDS", 2) as u32, loops: get("LOOP_ROUNDS", 3) as u32, upto: get("LOOP_UPTO", i32::MAX) as u32, few: get("INLINE_FEW", 1000) as u32, start: NO, alone: false, checked: true, broken: (NO, "") }
    }
}

const NO: u32 = u32::MAX;

/// Which functions somebody needs, starting with those that `stay` and `pinned` symbols. `whole`: every name in the table of the function
/// is in use, as in a body that nobody changed.
fn needed(funcs: &[Func], at: &[u32], pinned: &[u32], stay: impl Fn(&Func) -> bool, whole: impl Fn(usize) -> bool) -> Vec<bool> {
    let mut alive = vec![false; funcs.len()];
    let mut stack: Vec<u32> = (0..funcs.len() as u32).filter(|&f| stay(&funcs[f as usize])).collect();
    stack.extend(pinned.iter().map(|&s| at[s as usize]).filter(|&f| f != NO));
    while let Some(f) = stack.pop() {
        if std::mem::replace(&mut alive[f as usize], true) {
            continue;
        }
        let b = &funcs[f as usize].body;
        if whole(f as usize) {
            stack.extend(b.syms.iter().filter_map(|s| if let Sym::Global(g) = s { Some(at[*g as usize]) } else { None }).filter(|&g| g != NO && !alive[g as usize]));
            continue;
        }
        let mut see = |r: Ref| {
            if let Kind::Sym(s) = r.kind() && r != Ref::NONE && let Sym::Global(g) = b.syms[s as usize] && at[g as usize] != NO {
                stack.push(at[g as usize]);
            }
        };
        for i in &b.insts {
            let [x, y, z] = i.op.operands();
            if x {
                see(i.a);
            }
            if y {
                see(i.b);
            }
            if z {
                see(Ref(i.c));
            }
            if i.op.has_list() {
                let l = b.list(i.c);
                b.list_operands(i, |k| see(Ref(l[k])));
            }
        }
    }
    alive
}

/// For each function the nearest one that all its calls go through, NO where somebody else can call it. `order` has callees first.
/// Source: the immediate dominator, by Cooper, Harvey and Kennedy, "A Simple, Fast Dominance Algorithm", here on calls without circles.
fn owners(funcs: &[Func], calls: &[Vec<u32>], order: &[u32], circles: &[bool], pinned: impl Iterator<Item = u32>) -> Vec<u32> {
    let mut owner = vec![NO; funcs.len()];
    let mut depth = vec![0u32; funcs.len()];
    let mut free: Vec<bool> = funcs.iter().zip(circles).map(|(f, &c)| !f.hidden || c).collect();
    pinned.filter(|&p| p != NO).for_each(|p| free[p as usize] = true);
    let mut seen = free.clone();
    for &f in order.iter().rev() {
        if owner[f as usize] != NO {
            depth[f as usize] = depth[owner[f as usize] as usize] + 1;
        }
        for &g in &calls[f as usize] {
            let g = g as usize;
            if free[g] {
                continue;
            }
            if !std::mem::replace(&mut seen[g], true) {
                owner[g] = f;
                continue;
            }
            let (mut x, mut y) = (owner[g], f);
            while x != y && x != NO && y != NO {
                if depth[x as usize] >= depth[y as usize] {
                    x = owner[x as usize];
                } else {
                    y = owner[y as usize];
                }
            }
            owner[g] = if x == y { x } else { NO };
        }
    }
    owner
}

/// The blocks that may lie inside a loop, as ranges of instructions in order. Blocks stand in reverse postorder, so a loop lies between its
/// first block and the last way back; what else stands there counts too.
fn loops(b: &Body, spans: &mut Vec<(u32, u32)>) {
    spans.clear();
    for (k, q) in b.blocks.iter().enumerate() {
        b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| {
            if to as usize <= k {
                let mut from = b.blocks[to as usize].start;
                while let Some(&(x, y)) = spans.last().filter(|s| s.1 >= from) {
                    from = from.min(x);
                    debug_assert!(y <= q.end);
                    spans.pop();
                }
                spans.push((from, q.end));
            }
        });
    }
}
fn inside(spans: &[(u32, u32)], v: u32) -> bool {
    spans.get(spans.partition_point(|s| s.1 <= v)).is_some_and(|s| s.0 <= v)
}

/// How often each function runs at most, NO if nobody can say: the start runs once, and so does what only the start hands on, which is how
/// Rust's `main` is called. `order` has callees first. It is an estimate that decides about size, never about what is right.
/// Source: static estimates of call counts (Wagner, Maverick, Graham, Harrison 1994), here only from the start down.
fn times(funcs: &[Func], at: &[u32], alive: &[bool], order: &[u32], circles: &[bool], pinned: &[u32], start: u32) -> Vec<u32> {
    let Some(start) = at.get(start as usize).copied().filter(|&f| f != NO) else { return vec![NO; funcs.len()] };
    let mut n: Vec<u32> = funcs.iter().zip(circles).map(|(f, &c)| if !f.hidden || c { NO } else { 0 }).collect();
    pinned.iter().map(|&s| at[s as usize]).filter(|&f| f != NO).for_each(|f| n[f as usize] = NO);
    let mut spans = vec![];
    n[start as usize] = 1;
    // Who has its address taken: once by the start, or in any other way.
    for (f, _) in alive.iter().enumerate().filter(|a| *a.1) {
        let b = &funcs[f].body;
        let mut see = |r: Ref| {
            if r != Ref::NONE && let Kind::Sym(s) = r.kind() && let Sym::Global(g) = b.syms[s as usize] && at[g as usize] != NO {
                let g = &mut n[at[g as usize] as usize];
                *g = if f as u32 == start { g.saturating_add(1) } else { NO };
            }
        };
        for i in &b.insts {
            let [x, y, z] = i.op.operands();
            if x && !(matches!(i.op, Op::Call | Op::Invoke) && direct(b, i).is_some()) {
                see(i.a);
            }
            if y {
                see(i.b);
            }
            if z {
                see(Ref(i.c));
            }
            if i.op.has_list() {
                let l = b.list(i.c);
                b.list_operands(i, |k| see(Ref(l[k])));
            }
        }
    }
    for &f in order.iter().rev().filter(|&&f| alive[f as usize]) {
        let b = &funcs[f as usize].body;
        loops(b, &mut spans);
        for (v, i) in b.insts.iter().enumerate().filter(|(_, i)| matches!(i.op, Op::Call | Op::Invoke)) {
            if let Some(g) = direct(b, i).map(|g| at[g as usize]).filter(|&g| g != NO) {
                let more = if inside(&spans, v as u32) { NO } else { n[f as usize] };
                n[g as usize] = n[g as usize].saturating_add(more);
            }
        }
    }
    n
}

/// The call graph's functions in the order in which a depth-first walk is done with them, and their strongly connected components
/// (Tarjan 1972). A callee stands before its callers, except for the calls that close a circle.
fn order(calls: &[Vec<u32>]) -> (Vec<u32>, Vec<u32>) {
    let n = calls.len();
    let (mut index, mut low, mut group) = (vec![NO; n], vec![0u32; n], vec![NO; n]);
    let (mut out, mut open, mut work): (Vec<u32>, Vec<u32>, Vec<(u32, usize)>) = (vec![], vec![], vec![]);
    let (mut count, mut groups) = (0, 0);
    for root in 0..n as u32 {
        if index[root as usize] != NO {
            continue;
        }
        work.push((root, 0usize));
        while let Some((f, k)) = work.last_mut() {
            let v = *f as usize;
            if *k == 0 {
                (index[v], low[v]) = (count, count);
                count += 1;
                open.push(v as u32);
            }
            if let Some(&to) = calls[v].get(*k) {
                *k += 1;
                if index[to as usize] == NO {
                    work.push((to, 0));
                } else if group[to as usize] == NO {
                    low[v] = low[v].min(index[to as usize]);
                }
                continue;
            }
            // A leaf comes here with k = 0 only once, because it is popped now.
            work.pop();
            out.push(v as u32);
            if let Some(&(up, _)) = work.last() {
                low[up as usize] = low[up as usize].min(low[v]);
            }
            if low[v] == index[v] {
                while let Some(x) = open.pop() {
                    group[x as usize] = groups;
                    if x as usize == v {
                        break;
                    }
                }
                groups += 1;
            }
        }
    }
    (out, group)
}

#[derive(Default, Debug)]
pub struct Count {
    pub before: usize,
    pub inlined: usize,
    pub after: usize,
    pub dropped: usize,
    /// By function, run the local optimizer at emission if the call survived.
    pub deferred: Vec<bool>,
    pub inline_ns: u64,
    pub slots_ns: u64,
    pub walk_ns: u64,
    pub thread_ns: u64,
    pub scan_ns: u64,
    /// The most time in functions that must wait for each other: no number of threads can be faster.
    pub chain_ns: u64,
    pub longest_ns: u64,
    /// Functions that a pass broke or panicked in. With `Limits::alone` they are made again.
    pub failed: usize,
    /// Of those, the ones that stay as they were.
    pub left: usize,
    /// Where the first of them did.
    pub why: String,
    pub threads: usize,
}

/// What the others may know about a finished function.
struct Done {
    body: Body,
    own: Own,
    card: Card,
    quiet: bool,
    /// By argument, as in `Arg::flags`; empty if nothing is promised.
    promises: Vec<u8>,
    ns: u64,
}

/// Everything that is fixed before the first function is touched, so that no result depends on the order of the work.
struct Plan<'a> {
    funcs: &'a [Func],
    at: Vec<u32>,
    calls: Vec<Vec<u32>>,
    /// Functions of a lower level are finished before this one needs them.
    level: Vec<u32>,
    /// Functions that lead back to themselves.
    circles: Vec<bool>,
    called: Vec<u32>,
    /// The function that every call goes through, or NO. Functions between the two have it as their owner too.
    owner: Vec<u32>,
    deferred: Vec<bool>,
    /// Whether it runs a few times only.
    few: Vec<bool>,
    limits: &'a Limits,
    known: Known<'a>,
    done: Vec<OnceLock<Option<Done>>>,
}

fn copy(from: &Body, to: &mut Body) {
    to.clear();
    to.needs = from.needs;
    to.insts.extend_from_slice(&from.insts);
    to.blocks.extend_from_slice(&from.blocks);
    to.lists.extend_from_slice(&from.lists);
    to.consts.extend_from_slice(&from.consts);
    to.syms.extend_from_slice(&from.syms);
    to.slots.extend_from_slice(&from.slots);
    to.types.extend_from_slice(&from.types);
    to.sigs.extend_from_slice(&from.sigs);
    to.args.extend_from_slice(&from.args);
    to.fact_of.extend_from_slice(&from.fact_of);
    to.facts.extend_from_slice(&from.facts);
    to.place.extend_from_slice(&from.place);
}

impl Plan<'_> {
    /// Function `g` for one of level `level`. Waits for it if another thread has it.
    fn get(&self, g: u32, level: u32) -> Option<&Done> {
        if g == NO || self.level[g as usize] >= level {
            return None;
        }
        self.done[g as usize].wait().as_ref()
    }

    /// `b` is the function's body and `out` room for another; both stay with the thread.
    fn one(&self, o: &mut Opt, f: u32, last: bool, b: &mut Body, out: &mut Body, own: &mut Own, n: &mut Count) -> (Card, bool, Vec<u8>) {
        let limits = self.limits;
        let level = self.level[f as usize];
        let clock = std::time::Instant::now;
        let is_quiet = |g: u64| self.get(self.at[g as usize], level).is_some_and(|d| d.quiet);
        n.before += b.insts.len();
        self.promise(b, level);
        let (few, mut spans) = (self.few[f as usize], vec![]);
        let defer = self.deferred[f as usize];
        for round in 0..limits.rounds {
            let t = clock();
            let mut size = b.insts.len();
            let mut inline = std::mem::take(&mut o.inline);
            let data = &o.walk.data;
            let prices = &mut o.price;
            // Of several calls to a function that only this one uses, those on ways that nobody can take are gone after the first round,
            // and those in functions between the two have come here.
            let only = |b: &Body, g: u32| {
                self.owner[g as usize] == f && (self.called[g as usize] == 1 || round > 0 && {
                    let calls = b.insts.iter().filter(|i| matches!(i.op, Op::Call | Op::Invoke)).filter_map(|i| direct(b, i)).map(|x| self.at[x as usize]);
                    let mut n = 0;
                    for x in calls.filter(|&x| x != NO && self.owner[x as usize] == f) {
                        n += if x == g { 1 } else { 2 * (self.level[x as usize] > self.level[g as usize]) as u32 };
                    }
                    n == 1
                })
            };
            if few || limits.repeated.is_some() {
                loops(b, &mut spans);
            }
            let mut pick = |b: &Body, v: u32, cold: bool| {
                let cold = cold || few && !inside(&spans, v);
                let i = &b.insts[v as usize];
                let g = self.at[direct(b, i)? as usize];
                let to = self.funcs.get(g as usize)?;
                // After the first round its calls may come from itself, and each copy would bring more of them.
                if !to.exact || to.wish == Wish::Never || round > 0 && self.circles[g as usize] {
                    return None;
                }
                let d = self.get(g, level)?;
                // A chain of single calls can put tens of thousands of instructions
                // on one worker. Keep small wrappers and explicit always-inline calls.
                let added = d.body.insts.len();
                if to.wish != Wish::Always && added > 20 && size.saturating_add(added) > limits.growth {
                    return None;
                }
                let price = d.card.price(b, i, args_of(b, i));
                let limit = match to.wish {
                    _ if size > limits.caller => 0,
                    Wish::Always => i32::MAX,
                    _ if to.hidden && only(b, g) => limits.only,
                    _ if cold => limits.cold,
                    wish => {
                        let usual = if wish == Wish::Hint { limits.hint } else { limits.plain };
                        if let Some(cap) = limits.repeated
                            && (size >= 512 || self.called[g as usize] >= 12)
                            && d.card.vectors == 0
                            && !inside(&spans, v)
                        {
                            usual.min(cap)
                        } else {
                            usual
                        }
                    }
                };
                let mut fits = price <= limit;
                if !fits && !cold && limit > 0 && d.card.weight as i32 <= limits.look * limit {
                    let (price, one) = prices.of(b, i, &d.body, data);
                    let mut limit = limit;
                    // Code on vectors is written to be fast, and gains the most from what is known around it.
                    match d.card.vectors * 10 / d.card.weight.max(1) {
                        5.. => limit += limit * limits.vector / 100,
                        1.. => limit += limit * limits.vector / 200,
                        _ => {}
                    }
                    if one {
                        limit += limit * limits.one / 100;
                    }
                    fits = price <= limit;
                }
                fits.then(|| {
                    size += added;
                    (&d.body, &d.card, &d.own)
                })
            };
            let did = inline.run(b, out, &mut pick, &is_quiet, self.known, own);
            o.inline = inline;
            n.inlined += did;
            if did > 0 {
                std::mem::swap(b, out);
                crate::check_late("inline", b);
            }
            n.inline_ns += t.elapsed().as_nanos() as u64;
            if defer && !b.insts.iter().any(|i| i.op == Op::Same) {
                break;
            }
            if did == 0 && round > 0 {
                break;
            }
            let t = clock();
            o.slots.run(b, out);
            crate::check("slots", b);
            n.slots_ns += t.elapsed().as_nanos() as u64;
            let t = clock();
            o.walk.run(b, out);
            crate::check_late("walk", b);
            n.walk_ns += t.elapsed().as_nanos() as u64;
        }
        let t = clock();
        crate::rest::meet(b, out);
        crate::check_late("meet", b);
        if defer {
            crate::walk::close(b, out);
        } else {
            o.ways(b, out, limits.threads, if last { limits.loops } else { 0 });
            if last {
                o.bytes(b, out);
            }
            o.close(b, out);
        }
        crate::check("close", b);
        n.thread_ns += t.elapsed().as_nanos() as u64;
        let card = Card::of(b, &is_quiet);
        let quiet = self.funcs[f as usize].exact && !card.throws;
        let mut promises = vec![];
        if self.funcs[f as usize].exact && self.called[f as usize] != 0 && !self.circles[f as usize] && b.sig_args(&b.sigs[0]).iter().any(|a| a.ty == Ty::Ptr) {
            o.touch.read(b);
            o.touch.promises(b, &mut promises);
        }
        (card, quiet, promises)
    }
    /// Writes into the signatures of calls what the finished callees promise about their arguments.
    fn promise(&self, b: &mut Body, level: u32) {
        let mut made = std::collections::HashMap::new();
        for v in 0..b.insts.len() {
            let i = b.insts[v];
            if !matches!(i.op, Op::Call | Op::Invoke) {
                continue;
            }
            let Some(g) = direct(b, &i).map(|g| self.at[g as usize]) else { continue };
            let Some(d) = self.get(g, level).filter(|d| !d.promises.is_empty()) else { continue };
            b.insts[v].b = *made.entry((i.b, g)).or_insert_with(|| {
                let s = *b.sig(&i);
                let (mut args, results) = (b.sig_args(&s).to_vec(), b.sig_results(&s).to_vec());
                if args.len() == d.promises.len() {
                    args.iter_mut().zip(&d.promises).for_each(|(a, &f)| a.flags |= f);
                }
                b.add_sig(s.conv, s.flags, &args, &results)
            });
        }
    }
}

struct Queue {
    first: usize,
    taken: Vec<bool>,
}

impl Queue {
    fn take(&mut self, ready: impl Fn(usize) -> bool) -> usize {
        // A skipped head waits only for earlier levels. Their jobs have all been
        // claimed, so at least one worker can finish even if inlining discovers
        // a dependency that wasn't visible in the original call graph.
        let end = self.taken.len().min(self.first + 512);
        let k = (self.first..end).find(|&k| !self.taken[k] && ready(k)).unwrap_or(self.first);
        self.taken[k] = true;
        while self.taken.get(self.first) == Some(&true) {
            self.first += 1;
        }
        k
    }
}

#[test]
fn take_ready_jobs_once_and_keep_the_oldest_as_a_fallback() {
    let mut queue = Queue { first: 0, taken: vec![false; 6] };
    assert_eq!(queue.take(|_| true), 0);
    assert_eq!(queue.take(|k| k >= 3), 3);
    assert_eq!(queue.take(|k| k >= 3), 4);
    assert_eq!(queue.take(|_| false), 1);
    assert_eq!(queue.take(|_| true), 2);
    assert_eq!(queue.take(|_| false), 5);
    assert_eq!(queue.first, 6);
}

/// `symbols` is the number of symbols, `pinned` those whose address stands in data. Returns who is still needed.
/// Any number of threads gives the same bodies.
pub fn run(o: &mut Opt, funcs: &mut [Func], symbols: usize, pinned: &[u32], limits: &Limits, crew: &mut dyn Crew, known: Known) -> (Vec<bool>, Count) {
    let mut n = Count::default();
    let mut at = vec![NO; symbols];
    for (k, f) in funcs.iter().enumerate() {
        at[f.sym as usize] = k as u32;
    }
    let t = std::time::Instant::now();
    let first = needed(funcs, &at, pinned, |f| !f.hidden, |_| false);
    let mut called = vec![0u32; funcs.len()];
    let calls: Vec<Vec<u32>> = (funcs.iter().zip(&first))
        .map(|(f, &alive)| {
            let mut to = vec![];
            if alive {
                for i in f.body.insts.iter().filter(|i| matches!(i.op, Op::Call | Op::Invoke)) {
                    if let Some(g) = direct(&f.body, i).map(|g| at[g as usize]).filter(|&g| g != NO) {
                        called[g as usize] += 1;
                        to.push(g);
                    }
                }
            }
            to
        })
        .collect();
    for &p in pinned.iter().map(|&s| &at[s as usize]).filter(|&&f| f != NO) {
        called[p as usize] += 1;
    }
    let (order, group) = order(&calls);
    let mut members = vec![0u32; funcs.len()];
    group.iter().for_each(|&g| members[g as usize] += 1);
    let circles: Vec<bool> = (0..funcs.len()).map(|f| members[group[f] as usize] > 1 || calls[f].contains(&(f as u32))).collect();
    let few = times(funcs, &at, &first, &order, &circles, pinned, limits.start).into_iter().map(|n| n <= limits.few).collect();
    let owner = owners(funcs, &calls, &order, &circles, pinned.iter().map(|&s| at[s as usize]));
    let mut level = vec![NO; funcs.len()];
    for &f in &order {
        // Callees without a level yet close a circle. They get a higher one than this, so nobody waits for them.
        level[f as usize] = calls[f as usize].iter().map(|&c| level[c as usize]).filter(|&l| l != NO).max().map_or(0, |l| l + 1);
    }
    // Large ones first within a level, so that no thread is left with one at the end.
    let mut list: Vec<u32> = order.into_iter().filter(|&f| first[f as usize]).collect();
    list.sort_unstable_by_key(|&f| (level[f as usize], usize::MAX - funcs[f as usize].body.insts.len(), f));
    // A private function with one call normally disappears into its caller. Inline
    // its callees first, then simplify the combined body with the actual arguments.
    // Across a CPU feature boundary the call must survive, so finish its callee here.
    let deferred = funcs.iter().enumerate().map(|(i, f)| {
        owner[i] != NO && called[i] == 1 && f.exact && f.wish != Wish::Never && limits.rounds != 0
            && f.body.needs & !funcs[owner[i] as usize].body.needs == 0
    }).collect();
    let bodies: Vec<Mutex<Body>> = funcs.iter_mut().map(|f| Mutex::new(std::mem::take(&mut f.body))).collect();
    let done: Vec<OnceLock<Option<Done>>> = first.iter().map(|&f| if f { OnceLock::new() } else { OnceLock::from(None) }).collect();
    let plan = Plan { funcs, at, calls, level, circles, called, deferred, few, owner, limits, known, done };
    n.scan_ns += t.elapsed().as_nanos() as u64;

    let own = Mutex::new(Some(&mut *o));
    let data = own.lock().unwrap().as_ref().unwrap().walk.data.clone();
    let queue = Mutex::new(Queue { first: 0, taken: vec![false; list.len()] });
    let parts = each(crew, list.len(), |next| {
        let mut fresh = Opt::default();
        fresh.walk.data = data.clone();
        let mut first = own.lock().unwrap().take();
        let mut n = Count::default();
        let (mut b, mut out) = (Body::default(), Body::default());
        while next().is_some() {
            let k = queue.lock().unwrap().take(|k| {
                let f = list[k] as usize;
                plan.calls[f].iter().all(|&g| plan.level[g as usize] >= plan.level[f] || plan.done[g as usize].get().is_some())
            });
            let f = list[k];
            let t = std::time::Instant::now();
            let mut body = std::mem::take(&mut *bodies[f as usize].lock().unwrap());
            copy(&body, &mut b);
            let o = first.as_deref_mut().unwrap_or(&mut fresh);
            let mut own = Own::default();
            crate::WRECK.set(if plan.funcs[f as usize].sym == limits.broken.0 { limits.broken.1 } else { "" });
            // Somebody may wait for this function, so a panic must not leave without a word.
            let done = match crate::quiet::catch(|| {
                crate::LOST.set(false);
                let r = plan.one(o, f, k < limits.upto as usize, &mut b, &mut out, &mut own, &mut n);
                if limits.alone && let Err(e) = crate::verify(&b) {
                    panic!("a wrong form: {e}");
                } else if !limits.alone && crate::LOST.take() && limits.checked {
                    panic!("a value was lost on the way");
                }
                r
            }) {
                Ok((card, quiet, promises)) => {
                    copy(&b, &mut body);
                    Some(Done { body, own, card, quiet, promises, ns: t.elapsed().as_nanos() as u64 })
                }
                Err(why) => {
                    n.failed += 1;
                    let fresh = |o: &mut Opt| {
                        *o = Opt::default();
                        o.walk.data = data.clone();
                    };
                    fresh(o);
                    let mut made = None;
                    let again = if limits.alone {
                        copy(&body, &mut b);
                        own = Own::default();
                        crate::carefully(&mut b, |b| made = Some(plan.one(o, f, k < limits.upto as usize, b, &mut out, &mut own, &mut n)))
                    } else {
                        Err(String::new())
                    };
                    n.why = match &again {
                        Ok(dropped) => format!("{why}; again without {}", dropped.first().map_or("a fault", |d| d)),
                        Err(more) => format!("{why}{}{more}", if more.is_empty() { "" } else { "; again: " }),
                    };
                    if again.is_ok() && let Some((_, quiet, promises)) = made {
                        // What was taken back last may have changed the size that the card tells.
                        let card = Card::of(&b, &|_| false);
                        copy(&b, &mut body);
                        let quiet = quiet && !card.throws;
                        Some(Done { body, own, card, quiet, promises, ns: t.elapsed().as_nanos() as u64 })
                    } else {
                        fresh(o);
                        n.left += 1;
                        *bodies[f as usize].lock().unwrap() = body;
                        None
                    }
                }
            };
            crate::WRECK.set("");
            let _ = plan.done[f as usize].set(done);
        }
        n
    });
    n.threads = parts.len();
    for p in parts {
        n.before += p.before;
        n.inlined += p.inlined;
        n.inline_ns += p.inline_ns;
        n.slots_ns += p.slots_ns;
        n.walk_ns += p.walk_ns;
        n.thread_ns += p.thread_ns;
        n.failed += p.failed;
        n.left += p.left;
        if n.why.is_empty() {
            n.why.clone_from(&p.why);
        }
    }
    let Plan { done, calls, at, deferred, .. } = plan;
    n.deferred = deferred;
    // When each function is ready if it starts as soon as its callees are.
    let mut ready = vec![0u64; funcs.len()];
    for &f in &list {
        let own = done[f as usize].get().unwrap().as_ref().map_or(0, |d| d.ns);
        let wait = calls[f as usize].iter().map(|&c| ready[c as usize]).max().unwrap_or(0);
        ready[f as usize] = wait + own;
        n.chain_ns = n.chain_ns.max(wait + own);
        n.longest_ns = n.longest_ns.max(own);
    }
    for (f, (d, b)) in funcs.iter_mut().zip(done.into_iter().zip(bodies)) {
        (f.body, f.own) = d.into_inner().flatten().map_or_else(|| (b.into_inner().unwrap(), Own::default()), |mut d| {
            d.own.told = !d.promises.is_empty();
            (d.body, d.own)
        });
    }
    let t = std::time::Instant::now();
    let alive = needed(funcs, &at, pinned, |f| !f.hidden, |_| false);
    n.scan_ns += t.elapsed().as_nanos() as u64;
    n.dropped = alive.iter().filter(|a| !**a).count();
    n.after = funcs.iter().zip(&alive).filter(|x| *x.1).map(|x| x.0.body.insts.len()).sum();
    (alive, n)
}

/// For builds without optimization: only calls to functions that ask to be inlined always are replaced, and nothing else changes.
/// A function without such a call is not touched. Returns who is still needed and how many calls went.
pub fn always(o: &mut Opt, funcs: &mut [Func], symbols: usize, pinned: &[u32], known: Known) -> (Vec<bool>, usize) {
    if funcs.iter().all(|f| f.wish != Wish::Always) {
        return (vec![true; funcs.len()], 0);
    }
    let mut at = vec![NO; symbols];
    for (k, f) in funcs.iter().enumerate() {
        at[f.sym as usize] = k as u32;
    }
    let must: Vec<bool> = funcs.iter().map(|f| f.wish == Wish::Always && f.exact).collect();
    let wanted = |b: &Body, i: &Inst| -> Option<u32> {
        let g = at[matches!(i.op, Op::Call | Op::Invoke).then(|| direct(b, i))?? as usize];
        (g != NO && must[g as usize]).then_some(g)
    };
    let names = |b: &Body| b.syms.iter().any(|s| matches!(s, Sym::Global(g) if at[*g as usize] != NO && must[at[*g as usize] as usize]));
    let calls: Vec<Vec<u32>> = funcs.iter().map(|f| if names(&f.body) { f.body.insts.iter().filter_map(|i| wanted(&f.body, i)).collect() } else { vec![] }).collect();
    let mut cards: Vec<Option<Card>> = vec![None; funcs.len()];
    let (mut out, mut did, mut changed) = (Body::default(), 0, vec![false; funcs.len()]);
    let (order, group) = order(&calls);
    let mut left = vec![0; funcs.len()];
    group.iter().for_each(|&g| left[g as usize] += 1);
    let size = left.clone();
    let mut one = |funcs: &mut [Func], f: usize, cards: &[Option<Card>]| {
        let b = std::mem::take(&mut funcs[f].body);
        let mut own = std::mem::take(&mut funcs[f].own);
        let mut pick = |b: &Body, v: u32, _: bool| {
            let g = *at.get(direct(b, &b.insts[v as usize])? as usize).filter(|&&g| g != NO && g != f as u32)? as usize;
            Some((&funcs[g].body, cards[g].as_ref()?, &funcs[g].own))
        };
        let n = o.inline.run(&b, &mut out, &mut pick, &|_| false, known, &mut own);
        did += n;
        changed[f] |= n > 0;
        if n > 0 {
            crate::check("inline (always)", &mut out);
        }
        funcs[f].body = if n > 0 { std::mem::replace(&mut out, b) } else { b };
        funcs[f].own = own;
    };
    // LLVM leaves the calls of one that calls itself.
    let card = |funcs: &[Func], f: usize| {
        let b = &funcs[f].body;
        (must[f] && !b.insts.iter().any(|i| wanted(b, i) == Some(f as u32))).then(|| Card::of(b, &|_| false))
    };
    for f in order {
        let g = group[f as usize] as usize;
        left[g] -= 1;
        // Everything that a circle calls is done when the last of it comes.
        if left[g] > 0 {
            continue;
        }
        let (alone, circle);
        let members: &[usize] = if size[g] == 1 {
            if !must[f as usize] && calls[f as usize].is_empty() {
                continue;
            }
            alone = [f as usize];
            &alone
        } else {
            circle = (0..funcs.len()).filter(|&f| group[f] as usize == g).collect::<Vec<_>>();
            &circle
        };
        for &f in members.iter().filter(|&&f| !calls[f].is_empty()) {
            one(funcs, f, &cards);
        }
        // Inside a circle LLVM goes in the order of the unit: the first goes into the others, which may then call themselves.
        for &f in members {
            cards[f] = card(funcs, f);
            if members.len() > 1 && cards[f].is_some() {
                let mut only = vec![None; funcs.len()];
                only[f] = cards[f].clone();
                for &to in members.iter().filter(|&&to| to != f) {
                    one(funcs, to, &only);
                }
            }
        }
        // Those that came first have taken in others since.
        if members.len() > 1 {
            for &f in members {
                cards[f] = cards[f].take().map(|_| Card::of(&funcs[f].body, &|_| false));
            }
        }
    }
    let mut alive = vec![true; funcs.len()];
    if did > 0 {
        // Only what was inlined may go, as in stock.
        alive = needed(funcs, &at, pinned, |f| !f.hidden || f.wish != Wish::Always, |f| !changed[f]);
    }
    (alive, did)
}
