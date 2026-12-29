//! Follows every value through finished code. For each register and each word of the frame it keeps what that place holds, over all
//! ways through the function, and says where an instruction reads a place that does not hold what the form asks for.
//!
//! It believes the compiler in three things only (`Mark`): where the code of a block and of an instruction begins, and which
//! register has a result once that instruction is done. Everything else comes from the bytes and from the form. It does not know
//! what an instruction computes; the tests that run code are for that.
use crate::compile::{room, Frame, KEPT, LIB, Row, given_to, large_result, places, Where};
use crate::decode::{Ins, NO_REG, RIP, Rm, decode};
use crate::x64::{Fix, Reloc};
use form::vector::{Needs, Shape};
use form::{Body, How, Kind, Op, Ref, Ty, VARIADIC};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    Block(u32),
    Inst(u32),
    /// The register holds this value from here on.
    Def(u32, u8),
    /// The next jumps that depend on something take the branch's second edge, or the first.
    Away(bool),
    /// From here on the code is on the way of the branch's second edge, or of the first.
    Way(bool),
}

/// Something that a place may hold.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Is {
    /// A value, or its lower 8 bytes.
    Value(u32),
    Upper(u32),
    /// Its upper 16 bytes: one entry for a register, the same in two words of the frame.
    Far(u32),
    Const(u64),
    /// The address so many bytes from where rsp was at the beginning.
    Frame(i64),
    /// The address of a symbol and a distance; whether through the table of addresses.
    Sym(u32, i32),
    /// The same three, but left there by an earlier instruction of the form. Whoever reads one must have asked for exactly it, in
    /// the whole width of its operand: the upper half of a 32-bit -1 is not that of a 64-bit one.
    OldConst(u64),
    OldFrame(i64),
    OldSym(u32, i32),
    /// The address of this byte of the function's own code.
    Code(u32),
    /// What the caller had in this register.
    Kept(u8),
    /// Made by this instruction of the form, for itself or as its result.
    Own(u32),
    /// What a call of this instruction gave back, first or second.
    Back(u32, u8),
    Thrown,
}
type Set = Vec<Is>;
/// What stands above the lowest 8 bytes, in pieces of 8.
type Rest<'a> = [Option<&'a Set>; 3];
fn in_reg(s: &State, k: usize) -> Rest<'_> {
    if k < 16 { [None; 3] } else { [Some(&s.regs[k + 16]), Some(&s.regs[k + 32]), Some(&s.regs[k + 32])] }
}
fn in_words(s: &State, at: i64) -> Rest<'_> {
    [8, 16, 24].map(|d| s.words.get(&(at + d)))
}

impl Is {
    fn aged(self) -> Is {
        match self {
            Is::Const(v) => Is::OldConst(v),
            Is::Frame(d) => Is::OldFrame(d),
            Is::Sym(y, d) => Is::OldSym(y, d),
            x => x,
        }
    }
}

const NONE: u32 = u32::MAX;
/// Flags that a zeroing left behind.
const RUBBISH: u32 = u32::MAX - 1;

#[derive(Clone, PartialEq, Debug)]
struct State {
    /// 16 registers, the lower halves of the xmm ones, their upper halves.
    /// The whole-number ones, the lowest 8 bytes of the others, the next 8, and the upper 16.
    regs: [Set; 64],
    /// Words of the frame by their distance from the first rsp.
    words: BTreeMap<i64, Set>,
    rsp: i64,
    /// Which instruction made the flags.
    flags: u32,
    /// Operands of the present instruction that were read.
    seen: BTreeSet<u32>,
    /// Slots whose content may count here. The place of any other may hold values.
    open: BTreeSet<u32>,
    /// Inside a switch: its edges that this way may still take, counted as in its list, the one for all other values first.
    left: BTreeSet<u32>,
    /// What r11 has is the switch's value less this.
    less: Option<u64>,
    /// The flags compare the switch's value less the first with the second.
    compared: Option<(u64, u64)>,
}

/// The finished function. Places count from its first byte.
pub struct Finished<'a> {
    pub code: &'a [u8],
    pub relocs: &'a [Reloc],
    /// Added to `Reloc::at`.
    pub start: u32,
    pub marks: &'a [(u32, Mark)],
    pub rows: &'a [Row],
    pub frame: &'a [(u32, Frame)],
    /// Where slots begin and end, from rsp.
    pub slots: &'a [(u32, u32)],
    pub slot_at: &'a [u32],
    /// For each entry of the jump tables, which stand at the end of the code, the number of its table's first one.
    pub tables: &'a [u32],
}
#[derive(Default, Debug, Clone, Copy)]
pub struct Count {
    pub instructions: u64,
    pub reads: u64,
    pub edges: u64,
    pub calls: u64,
}

/// Where a walk begins: byte, next mark, block and instruction of the form.
type Node = (u32, usize, u32, u32);

struct Follow<'a> {
    b: &'a Body,
    f: &'a Finished<'a>,
    global: &'a dyn Fn(u32) -> u32,
    coded: Vec<bool>,
    /// What each instruction reads, with folded ones seen through.
    reads: Vec<Vec<u32>>,
    /// Parts of the stack that came as arguments, by address: the parameter.
    given: BTreeMap<i64, u32>,
    nodes: BTreeMap<Node, State>,
    work: BTreeSet<Node>,
    count: Count,
}

pub fn follow(b: &Body, f: &Finished, global: &dyn Fn(u32) -> u32) -> Result<Count, String> {
    let mut coded = vec![false; b.insts.len()];
    for m in f.marks {
        if let Mark::Inst(n) = m.1 {
            coded[n as usize] = true;
        }
    }
    let mut w = Follow { b, f, global, coded, reads: vec![], given: BTreeMap::new(), nodes: BTreeMap::new(), work: BTreeSet::new(), count: Count::default() };
    w.reads = (0..b.insts.len()).map(|n| if w.coded[n] { w.reads_of(n as u32) } else { vec![] }).collect();
    let s = w.beginning()?;
    w.join((0, 0, NONE, NONE), s)?;
    while let Some(n) = w.work.pop_first() {
        let s = w.nodes[&n].clone();
        w.walk(n, s)?;
    }
    Ok(w.count)
}

/// Where the calling convention puts results: rax then rdx, xmm0 then xmm1, each kind counted by itself.
fn results(b: &Body, s: &form::Sig) -> [u8; 2] {
    let (mut ints, mut floats, mut to) = (0, 0, [0xff; 2]);
    for (to, a) in to.iter_mut().zip(b.sig_results(s)) {
        if matches!(a.ty, Ty::F32 | Ty::F64 | Ty::V128) {
            *to = 16 + floats;
            floats += 1;
        } else {
            *to = 2 * ints;
            ints += 1;
        }
    }
    to
}

fn has(s: &Set, x: Is) -> bool {
    s.contains(&x)
}
fn mask(t: Ty) -> u64 {
    match t {
        Ty::I8 => 0xff,
        Ty::I16 => 0xffff,
        Ty::I32 | Ty::F32 => 0xffff_ffff,
        _ => u64::MAX,
    }
}

impl Follow<'_> {
    fn ty(&self, v: u32) -> Ty {
        self.b.insts[v as usize].result()
    }
    fn slot_of(&self, v: u32) -> Option<u32> {
        let i = &self.b.insts[v as usize];
        (i.op == Op::SlotAddr && crate::compile::fixed_slot(self.b, v)).then(|| self.f.slot_at[i.c as usize])
    }
    fn reads_of(&self, n: u32) -> Vec<u32> {
        let i = &self.b.insts[n as usize];
        let mut l = vec![];
        if matches!(i.op, Op::Watch | Op::Second | Op::Live | Op::Dead) {
            return l;
        }
        let mut leaf = |r: Ref| {
            if let Kind::Value(v) = r.kind() && self.slot_of(v).is_none() && !l.contains(&v) {
                l.push(v);
            }
        };
        let mut add = |r: Ref| {
            let Kind::Value(v) = r.kind() else { return };
            let x = &self.b.insts[v as usize];
            match x.op {
                _ if self.coded[v as usize] => leaf(r),
                Op::Offset | Op::Cmp => {
                    leaf(x.a);
                    leaf(x.b);
                }
                Op::Second => {}
                Op::ZExt | Op::Shl | Op::Mul => leaf(x.a),
                _ => leaf(r),
            }
        };
        let [x, y, z] = i.op.operands();
        for (is, r) in [(x, i.a), (y, i.b), (z, Ref(i.c))] {
            if is {
                add(r);
            }
        }
        if matches!(i.op, Op::Call | Op::Invoke) {
            given_to(self.b, i).iter().for_each(|&r| add(Ref(r)));
        }
        if i.op == Op::Return {
            self.b.list(i.c).iter().for_each(|&r| add(Ref(r)));
            if let Some(r) = large_result(self.b) {
                add(r);
            }
        }
        l
    }

    /// Whether instruction `n` asks for this constant or address, which an earlier one left where it is.
    fn asked(&self, s: &State, n: u32, x: Is) -> bool {
        let fits = |r: Ref, t: Ty| match (x, r.kind()) {
            (_, Kind::Value(v)) => self.slot_of(v).is_some_and(|at| x == Is::OldFrame(s.rsp + at as i64)),
            (Is::OldSym(y, 0), Kind::Sym(k)) => (self.global)(k) == y,
            (Is::OldConst(v), _) => crate::compile::number(self.b, r).is_some_and(|c| (c ^ v) & mask(t) == 0),
            _ => false,
        };
        // What an operand is, or what a folded one is made of.
        let deep = |r: Ref, t: Ty| {
            fits(r, t)
                || matches!(r.kind(), Kind::Value(v) if !self.coded[v as usize] && {
                    let i = &self.b.insts[v as usize];
                    match i.op {
                        Op::Offset => fits(i.a, Ty::Ptr) || fits(i.b, Ty::I64),
                        Op::Cmp => fits(i.a, i.ty) || fits(i.b, i.ty),
                        _ => false,
                    }
                })
        };
        let i = &self.b.insts[n as usize];
        let [a, b, c] = match i.op {
            Op::Load | Op::Call | Op::Invoke => [Ty::Ptr, Ty::I64, Ty::I64],
            Op::Store | Op::Rmw | Op::CmpXchg => [Ty::Ptr, i.ty, i.ty],
            Op::Copy => [Ty::Ptr, Ty::Ptr, Ty::I64],
            Op::Set => [Ty::Ptr, Ty::I8, Ty::I64],
            Op::Offset => [Ty::Ptr, Ty::I64, Ty::I64],
            Op::Branch => [Ty::I8, Ty::I8, Ty::I8],
            Op::Select => [Ty::I8, i.ty, i.ty],
            // Of any type; the processor looks at the lowest byte.
            Op::Shl | Op::LShr | Op::AShr | Op::RotL | Op::RotR => [i.ty, Ty::I8, Ty::I8],
            Op::Join => [if i.ty == Ty::V256 { Ty::V128 } else { Ty::I64 }; 3],
            Op::AddC | Op::SubB => [i.ty, i.ty, Ty::I8],
            Op::Splat => [i.from(); 3],
            op if op.converts() => [i.from(); 3],
            _ => [i.ty; 3],
        };
        let is = i.op.operands();
        if is[0] && deep(i.a, a) || is[1] && deep(i.b, b) || is[2] && deep(Ref(i.c), c) {
            return true;
        }
        match i.op {
            Op::Call | Op::Invoke => {
                let types = self.b.sig_args(self.b.sig(i));
                given_to(self.b, i).iter().enumerate().any(|(k, &r)| deep(Ref(r), types.get(k).map_or(Ty::I64, |a| a.ty)))
            }
            Op::Return => {
                let types = self.b.sig_results(&self.b.sigs[0]);
                self.b.list(i.c).iter().enumerate().any(|(k, &r)| deep(Ref(r), types.get(k).map_or(Ty::I64, |a| a.ty)))
            }
            _ => false,
        }
    }

    fn beginning(&mut self) -> Result<State, String> {
        let mut s = State { regs: std::array::from_fn(|_| vec![]), words: BTreeMap::new(), rsp: 0, flags: NONE, seen: BTreeSet::new(), open: (0..self.b.slots.len() as u32).collect(), left: BTreeSet::new(), less: None, compared: None };
        // One that begins somewhere is not there before.
        for i in self.b.insts.iter().filter(|i| i.op == Op::Live) {
            s.open.remove(&i.c);
        }
        for r in 0..16u8 {
            if KEPT >> r & 1 == 1 {
                s.regs[r as usize] = vec![Is::Kept(r)];
            }
        }
        let mut given = vec![];
        places(self.b, &self.b.sigs[0], &[], |k, w, a| given.push((k as u32, w, a)))?;
        for (k, w, a) in given {
            let whole = self.b.insts[k as usize].ty == Ty::V128 && a.size != 8;
            match w {
                Where::Reg(r) => {
                    s.regs[r as usize] = vec![Is::Value(k)];
                    if whole {
                        s.regs[r as usize + 16] = vec![Is::Upper(k)];
                    } else if r >= 16 && self.ty(k) == Ty::V128 {
                        s.regs[r as usize + 16] = vec![Is::Upper(k)];
                    }
                }
                Where::Stack(off) => {
                    s.words.insert(8 + off as i64, vec![Is::Value(k)]);
                    if whole {
                        s.words.insert(16 + off as i64, vec![Is::Upper(k)]);
                    }
                }
                Where::Bytes(off, _) => drop(self.given.insert(8 + off as i64, k)),
            }
        }
        Ok(s)
    }

    fn join(&mut self, n: Node, s: State) -> Result<(), String> {
        let Some(old) = self.nodes.get_mut(&n) else {
            self.nodes.insert(n, s);
            self.work.insert(n);
            return Ok(());
        };
        if old.rsp != s.rsp {
            return Err(format!("{:#x}: rsp is {} on one way and {} on another", n.0, old.rsp, s.rsp));
        }
        let mut changed = false;
        for (a, b) in old.regs.iter_mut().zip(&s.regs) {
            let k = a.len();
            a.retain(|x| b.contains(x));
            changed |= a.len() != k;
        }
        old.words.retain(|at, a| {
            let k = a.len();
            match s.words.get(at) {
                Some(b) => a.retain(|x| b.contains(x)),
                None => a.clear(),
            }
            changed |= a.len() != k;
            !a.is_empty()
        });
        if old.flags != s.flags && old.flags != NONE {
            old.flags = NONE;
            changed = true;
        }
        let k = old.open.len();
        old.open.extend(&s.open);
        changed |= old.open.len() != k;
        let k = old.left.len();
        old.left.extend(&s.left);
        changed |= old.left.len() != k || old.less != s.less && old.less.is_some() || old.compared != s.compared && old.compared.is_some();
        old.less = old.less.filter(|_| old.less == s.less);
        old.compared = old.compared.filter(|_| old.compared == s.compared);
        let k = old.seen.len();
        old.seen.retain(|x| s.seen.contains(x));
        changed |= old.seen.len() != k;
        if changed {
            self.work.insert(n);
        }
        Ok(())
    }

    /// Whether this content (with its upper half) is the operand.
    fn is(&self, s: &State, low: &Set, rest: Rest, r: Ref, t: Ty) -> bool {
        match r.kind() {
            Kind::Value(v) => match self.slot_of(v) {
                Some(at) => has(low, Is::Frame(s.rsp + at as i64)) || has(low, Is::OldFrame(s.rsp + at as i64)),
                None => {
                    let part = |k: usize, x: Is| rest[k].is_some_and(|h: &Set| has(h, x));
                    has(low, Is::Value(v)) && (!matches!(t, Ty::V128 | Ty::V256) || part(0, Is::Upper(v))) && (t != Ty::V256 || part(1, Is::Far(v)) && part(2, Is::Far(v)))
                }
            },
            Kind::Sym(y) => has(low, Is::Sym((self.global)(y), 0)) || has(low, Is::OldSym((self.global)(y), 0)),
            _ => {
                let c = crate::compile::number(self.b, r).unwrap_or(0) & mask(t);
                low.iter().any(|x| matches!(x, Is::Const(v) | Is::OldConst(v) if v & mask(t) == c))
            }
        }
    }
    fn holds(&self, s: &State, w: Where, base: i64, r: Ref, t: Ty) -> bool {
        const EMPTY: &Set = &vec![];
        match w {
            Where::Reg(k) => self.is(s, &s.regs[k as usize], in_reg(s, k as usize), r, t),
            Where::Stack(off) | Where::Bytes(off, _) => {
                let at = base + off as i64;
                self.is(s, s.words.get(&at).unwrap_or(EMPTY), in_words(s, at), r, t)
            }
        }
    }
    fn mark_seen(s: &mut State, r: Ref) {
        if let Kind::Value(v) = r.kind() {
            s.seen.insert(v);
        }
    }

    /// Blocks that a jump from `block` to byte `at` may mean, each with what its parameters get. Blocks that make no code and
    /// only jump on may have been left out.
    fn ways(&self, block: u32, at: Option<u32>, way: Option<bool>, left: &BTreeSet<u32>, led: bool) -> Vec<(usize, u32, Vec<(u32, Ref, u8)>)> {
        let mut found = vec![];
        let mut open = vec![(block, vec![], 0)];
        while let Some((k, renamed, depth)) = open.pop() {
            let last = &self.b.insts[self.b.blocks[k as usize].end as usize - 1];
            if depth > 0 && !self.is_empty(k) || depth > 0 && last.op != Op::Jump && crate::compile::settled(self.b, last).is_none() || depth > self.b.blocks.len() {
                continue;
            }
            let mut count = 0;
            self.b.edges(last, |to, args, before, unwinds| {
                let own = count;
                count += 1;
                if depth == 0 && (last.op == Op::Branch && way.is_some_and(|w| w != (own > 0)) || last.op == Op::Switch && !left.contains(&own)) {
                    return;
                }
                if at.is_none() && !unwinds && depth == 0 {
                    return;
                }
                let mut list: Vec<(u32, Ref, u8)> = renamed.clone();
                let t = &self.b.blocks[to as usize];
                for p in 0..t.params as u32 {
                    let v = t.start + p;
                    if p < before {
                        list.push((v, Ref::NONE, if unwinds { 2 } else { p as u8 }));
                    } else if let Some(&a) = args.get((p - before) as usize) {
                        list.push((v, Ref(a), 0xff));
                    }
                }
                let mut here = false;
                if let Some(at) = at {
                    let first = self.f.marks.partition_point(|m| m.0 < at);
                    for (n, m) in self.f.marks[first..].iter().enumerate().take_while(|m| m.1.0 == at) {
                        if m.1 == Mark::Block(to) {
                            found.push((first + n, to, list.clone()));
                            here = true;
                        }
                    }
                    if !here && led {
                        for (n, m) in self.f.marks.iter().enumerate().filter(|m| m.1.1 == Mark::Block(to)) {
                            if self.leads(m.0, at) {
                                found.push((n, to, list.clone()));
                                here = true;
                            }
                        }
                    }
                } else {
                    found.push((usize::MAX, to, list.clone()));
                    here = true;
                }
                if !here {
                    open.push((to, list, depth + 1));
                }
            });
        }
        found
    }
    /// Whether the code at `from` is nothing but jumps that end at `to`. A jump to `from` may then go to `to` at once, and what the marks say at `from` still holds.
    fn leads(&self, mut from: u32, to: u32) -> bool {
        for _ in 0..self.b.blocks.len() + 1 {
            match decode(&self.f.code[from as usize..]) {
                Some(i) if matches!(i.op, 0xe9 | 0xeb) && self.reloc(from, &i).is_none() => from = (from as i64 + i.len as i64 + i.imm) as u32,
                _ => return false,
            }
            if from == to {
                return true;
            }
        }
        false
    }
    /// Whether a block has no code, or only a jump.
    fn is_empty(&self, k: u32) -> bool {
        let m = self.f.marks;
        let end = Mark::Inst(self.b.blocks[k as usize].end - 1);
        (0..m.len()).filter(|&n| m[n].1 == Mark::Block(k)).any(|n| {
            let Some(last) = m[n..].iter().position(|x| x.1 == end).map(|x| n + x) else { return false };
            m[last].0 == m[n].0 && (m.get(last + 1).is_some_and(|x| x.0 == m[n].0) || matches!(decode(&self.f.code[m[n].0 as usize..]), Some(Ins { op: 0xe9 | 0xeb, .. })))
        })
    }
    /// The state behind an edge: what was an argument is now a parameter as well.
    fn renamed(&self, mut s: State, from: u32, lists: &[&Vec<(u32, Ref, u8)>]) -> State {
        s.flags = NONE;
        s.seen.clear();
        s.left.clear();
        (s.less, s.compared) = (None, None);
        // One edge after the other along blocks that were left out, so a list may name its own earlier parameters.
        let steps = lists.iter().map(|l| l.len()).max().unwrap_or(0);
        let t = |p: u32| self.ty(p);
        // All parameters that get their value from the state before this edge change at once.
        let fits = |s: &State, low: &Set, rest: Rest, (p, r, k): (u32, Ref, u8), chain: &[(u32, Vec<bool>)], place: usize| -> bool {
            if k == 2 {
                return has(low, Is::Thrown);
            }
            if k < 2 {
                return has(low, Is::Back(from, k));
            }
            if let Kind::Value(v) = r.kind() && let Some(c) = chain.iter().rev().find(|c| c.0 == v) {
                return c.1[place];
            }
            self.is(s, low, rest, r, t(p))
        };
        let keys: Vec<i64> = s.words.keys().copied().collect();
        let total = 32 + keys.len();
        let mut result: Vec<(u32, Vec<bool>)> = vec![];
        for l in lists {
            let mut chain: Vec<(u32, Vec<bool>)> = vec![];
            for &e in l.iter().take(steps) {
                let mut ok = vec![false; total];
                for (place, ok) in ok.iter_mut().enumerate() {
                    let (low, rest) = if place < 32 {
                        (&s.regs[place], in_reg(&s, place))
                    } else {
                        let at = keys[place - 32];
                        (&s.words[&at], in_words(&s, at))
                    };
                    // A block's parameters all get their values at once: a list that names one of its own means the old one.
                    let own = self.block_of(e.0);
                    let before: Vec<(u32, Vec<bool>)> = chain.iter().filter(|c| self.block_of(c.0) != own).cloned().collect();
                    *ok = fits(&s, low, rest, e, &before, place);
                }
                chain.push((e.0, ok));
            }
            for (p, ok) in chain {
                match result.iter_mut().find(|r| r.0 == p) {
                    Some(r) => r.1.iter_mut().zip(ok).for_each(|(a, b)| *a |= b),
                    None => result.push((p, ok)),
                }
            }
        }
        if form::switch_os("FOLLOW").is_some() {
            for (p, ok) in &result {
                let l: Vec<String> = (0..total).filter(|&k| ok[k]).map(|k| if k < 32 { format!("r{k}") } else { format!("[{}]", keys[k - 32]) }).collect();
                eprintln!("edge from v{from}: v{p} in {l:?}; lists {lists:?}");
            }
        }
        let gone = |x: &Is| match *x {
            Is::Value(v) | Is::Upper(v) | Is::Far(v) => result.iter().any(|r| r.0 == v),
            Is::Own(_) | Is::Back(..) | Is::Thrown => true,
            _ => false,
        };
        s.regs.iter_mut().for_each(|r| r.retain(|x| !gone(x)));
        s.words.values_mut().for_each(|r| r.retain(|x| !gone(x)));
        for (p, ok) in &result {
            for place in (0..total).filter(|&k| ok[k]) {
                let (wide, far) = (matches!(t(*p), Ty::V128 | Ty::V256), t(*p) == Ty::V256);
                if place < 32 {
                    s.regs[place].push(Is::Value(*p));
                    if wide && place >= 16 {
                        s.regs[place + 16].push(Is::Upper(*p));
                    }
                    if far && place >= 16 {
                        s.regs[place + 32].push(Is::Far(*p));
                    }
                } else {
                    let at = keys[place - 32];
                    s.words.get_mut(&at).unwrap().push(Is::Value(*p));
                    if wide {
                        s.words.entry(at + 8).or_default().push(Is::Upper(*p));
                    }
                    if far {
                        s.words.entry(at + 16).or_default().push(Is::Far(*p));
                        s.words.entry(at + 24).or_default().push(Is::Far(*p));
                    }
                }
            }
        }
        s
    }
    fn block_of(&self, v: u32) -> usize {
        self.b.blocks.partition_point(|b| b.end <= v)
    }

    /// Goes on at byte `at`, by a jump.
    fn go(&mut self, s: State, at: u32, mark: usize, (block, n): (u32, u32), way: Option<bool>) -> Result<(), String> {
        let ways = if n != NONE && self.b.insts[n as usize].op.ends_block() { self.ways(block, Some(at), way, &s.left, true) } else { vec![] };
        if ways.is_empty() {
            // A jump to the end of this instruction, led on by the jump that stands there.
            let end = self.f.marks[mark..].iter().find(|m| matches!(m.1, Mark::Inst(_) | Mark::Block(_))).map_or(at, |m| m.0);
            let at = if n != NONE && at != end && self.leads(end, at) { end } else { at };
            let own = (0..mark).rev().find(|&k| self.f.marks[k].1 == Mark::Inst(n)).map_or(0, |k| k + 1);
            let k = self.f.marks.partition_point(|m| m.0 < at).max(if self.f.marks.get(own.wrapping_sub(1)).is_some_and(|m| m.0 >= at) { own } else { 0 });
            return self.join((at, k, block, n), s);
        }
        self.all_lead(&s, block, n, at)?;
        self.enter(s, n, ways)
    }
    /// A way out of a switch is right for every value that may still take it.
    fn all_lead(&self, s: &State, block: u32, n: u32, at: u32) -> Result<(), String> {
        match s.left.iter().find(|&&k| self.ways(block, Some(at), None, &BTreeSet::from([k]), true).is_empty()) {
            Some(0) => Err(format!("{at:#x}: v{n} comes here with a value that is none of its cases")),
            Some(k) => Err(format!("{at:#x}: v{n} comes here with its case {}", self.cases(n)[*k as usize - 1].1)),
            None => Ok(()),
        }
    }
    fn enter(&mut self, s: State, from: u32, ways: Vec<(usize, u32, Vec<(u32, Ref, u8)>)>) -> Result<(), String> {
        let mut to: Vec<usize> = ways.iter().map(|w| w.0).collect();
        to.sort_unstable();
        to.dedup();
        let mut all: Vec<_> = to
            .into_iter()
            .map(|k| {
                let lists: Vec<_> = ways.iter().filter(|w| w.0 == k).map(|w| &w.2).collect();
                (k, ways.iter().find(|w| w.0 == k).unwrap().1, self.renamed(s.clone(), from, &lists))
            })
            .collect();
        // Several blocks may begin at this byte. The one whose parameters all have a value here is meant.
        if all.len() > 1 {
            let lost = |(_, block, s): &(usize, u32, State)| {
                let t = &self.b.blocks[*block as usize];
                (t.start..t.start + t.params as u32).any(|p| !s.regs.iter().chain(s.words.values()).any(|x| has(x, Is::Value(p))) && self.is_used(p))
            };
            let lost: Vec<bool> = all.iter().map(lost).collect();
            if lost.contains(&false) {
                let mut lost = lost.into_iter();
                all.retain(|_| !lost.next().unwrap());
            }
        }
        for (k, block, s) in all {
            self.count.edges += 1;
            self.join((self.f.marks[k].0, k + 1, block, NONE), s)?;
        }
        Ok(())
    }

    fn is_used(&self, v: u32) -> bool {
        let mut used = self.reads.iter().any(|r| r.contains(&v));
        for block in &self.b.blocks {
            self.b.edges(&self.b.insts[block.end as usize - 1], |_, args, _, _| used |= args.iter().any(|&a| Ref(a).kind() == Kind::Value(v)));
        }
        used
    }

    /// An instruction of the form is done: it must have read everything that it names.
    fn finished(&self, s: &State, n: u32) -> Result<(), String> {
        if n == NONE {
            return Ok(());
        }
        let i = &self.b.insts[n as usize];
        let nothing = match i.op {
            // Only one of the two is read on each way.
            Op::Select => Ty::is_float(i.ty) || matches!(i.ty, Ty::V128 | Ty::V256),
            // A register against itself: zeros or ones, whatever it holds.
            Op::Xor | Op::LaneCmp if i.a == i.b => true,
            // Only the way that is taken for all other values.
            Op::Switch => { let l = self.b.list(i.c); l.len() == 2 + l[1] as usize }
            Op::Copy | Op::Set => crate::compile::number(self.b, Ref(i.c)) == Some(0),
            // The answer is in the carry of the sum, for whoever reads it from there.
            Op::Cmp => crate::compile::sum_compared(self.b, i).is_some_and(|x| x.0 == s.flags),
            Op::URem | Op::SRem | Op::Mul | Op::And => crate::compile::number(self.b, i.b).is_some() || crate::compile::number(self.b, i.a).is_some(),
            _ => false,
        };
        match self.reads[n as usize].iter().find(|v| !s.seen.contains(v)) {
            Some(v) if !nothing => Err(format!("v{n} ({}) never reads v{v}", i.op.name())),
            _ => Ok(()),
        }
    }

    fn walk(&mut self, node: Node, mut s: State) -> Result<(), String> {
        let (mut at, mut mark, mut block, mut n) = node;
        // The branch's edge that a jump takes from here, and the one that the code itself is on.
        let (mut away, mut way) = (None, None);
        // Whether the branch has jumped on its condition. A walk that begins inside a branch came there by such a jump.
        let mut jumped = n != NONE;
        loop {
            while let Some(&(place, m)) = self.f.marks.get(mark).filter(|m| m.0 <= at) {
                if place < at {
                    return Err(format!("{at:#x}: a mark inside an instruction"));
                }
                mark += 1;
                match m {
                    Mark::Inst(k) => {
                        self.finished(&s, n).map_err(|e| format!("{at:#x}: {e}"))?;
                        n = k;
                        (away, way, jumped) = (None, None, false);
                        s.seen.clear();
                        s.regs.iter_mut().chain(s.words.values_mut()).flatten().for_each(|x| *x = x.aged());
                        let i = &self.b.insts[k as usize];
                        if i.op == Op::Switch {
                            let mut count = 0;
                            self.b.edges(i, |_, _, _, _| { s.left.insert(count); count += 1 });
                            (s.less, s.compared) = (None, None);
                        }
                        if i.op == Op::Live {
                            let (from, to) = self.f.slots[i.c as usize];
                            let rsp = s.rsp;
                            s.words.retain(|w, _| *w + 8 <= rsp + from as i64 || *w >= rsp + to as i64);
                            s.open.insert(i.c);
                        } else if i.op == Op::Dead {
                            s.open.remove(&i.c);
                        }
                        let wants = |x: &form::Slot| matches!(x.align, form::Const::Bits(16..));
                        if (s.rsp - 8) % 16 != 0 && self.b.slots.iter().any(wants) {
                            return Err(format!("{at:#x}: a slot wants 16 bytes and the frame is not aligned"));
                        }
                    }
                    Mark::Away(k) => away = Some(k),
                    Mark::Way(k) => way = Some(k),
                    Mark::Def(v, r) => self.define(&mut s, at, n, v, r)?,
                    Mark::Block(k) if n == NONE && block == NONE => block = k,
                    Mark::Block(k) => {
                        if !jumped && let Some(v) = self.condition(n) {
                            // Both ways begin at this byte: the condition decides nothing. Each is followed by itself, for what one
                            // hands on must not stand in for what the other should.
                            s.seen.extend(self.reads_of(n));
                            s.seen.insert(v);
                            self.finished(&s, n).map_err(|e| format!("{at:#x}: {e}"))?;
                            for w in [false, true] {
                                let ways = self.ways(block, Some(at), Some(w), &s.left, false);
                                if ways.is_empty() {
                                    return Err(format!("{at:#x}: v{n} never jumps, and one of its ways does not begin here"));
                                }
                                self.enter(s.clone(), n, ways)?;
                            }
                            return Ok(());
                        }
                        self.finished(&s, n).map_err(|e| format!("{at:#x}: {e}"))?;
                        let mut ways: Vec<_> = self.ways(block, Some(at), way, &s.left, false).into_iter().filter(|w| w.0 >= mark - 1).collect();
                        if ways.is_empty() {
                            ways = self.ways(block, Some(at), way, &s.left, true);
                        }
                        if ways.is_empty() {
                            return Err(format!("{at:#x}: block {block} runs into block {k}"));
                        }
                        self.all_lead(&s, block, n, at)?;
                        return self.enter(s, n, ways);
                    }
                }
            }
            let i = decode(&self.f.code[at as usize..]).ok_or_else(|| format!("{at:#x}: no instruction that is known: {:02x?}", &self.f.code[at as usize..][..8.min(self.f.code.len() - at as usize)]))?;
            self.count.instructions += 1;
            let next = at + i.len;
            match i.op {
                0xe9 | 0xeb => {
                    let to = (next as i64 + i.imm) as u32;
                    if self.reloc(at, &i).is_some() {
                        return Err(format!("{at:#x}: a jump out of the function"));
                    }
                    if !jumped && let Some(v) = self.condition(n) {
                        // Without a jump on the condition both ways have to lead there.
                        s.seen.extend(self.reads_of(n));
                        s.seen.insert(v);
                        for w in [false, true] {
                            if self.ways(block, Some(to), Some(w), &s.left, true).is_empty() {
                                return Err(format!("{at:#x}: v{n} never jumps on its condition"));
                            }
                            self.leaving(&s, at, to, (block, n), Some(w))?;
                            self.go(s.clone(), to, mark, (block, n), Some(w))?;
                        }
                        return Ok(());
                    }
                    self.leaving(&s, at, to, (block, n), way)?;
                    return self.go(s, to, mark, (block, n), way);
                }
                0x70..0x80 | 0x180..0x190 => {
                    let to = (next as i64 + i.imm) as u32;
                    if let [Is::Frame(end)] = s.regs[11][..] && n == NONE {
                        // The loop that touches each page ends once rsp is there.
                        s.rsp = end;
                    } else {
                        jumped = true;
                        self.flags_read(&mut s, at, n)?;
                        if n != NONE && s.flags != n {
                            // Its condition is in the flags of the comparison.
                            s.seen.insert(s.flags);
                        }
                        let (taken, stays) = self.parted(&s, n, i.op as u8 & 15);
                        if taken.is_empty() && !s.left.is_empty() {
                            return Err(format!("{at:#x}: v{n} jumps for a case that was already decided"));
                        }
                        let mut t = s.clone();
                        (t.left, s.left) = (taken, stays);
                        self.leaving(&t, at, to, (block, n), away)?;
                        self.go(t, to, mark, (block, n), away)?;
                    }
                }
                0xff if i.reg & 7 == 4 => return self.table(s, at, mark, block, n),
                0xc3 => return self.back(&s, at, n),
                0x10b => return Ok(()),
                _ => {
                    self.wide_enough(&s, at, &i, n)?;
                    self.compares(&mut s, &i, n);
                    self.step(&mut s, at, &i, n)?
                }
            }
            at = next;
        }
    }
    /// Keeps track of what is compared with the value of the switch `n`.
    fn compares(&self, s: &mut State, i: &Ins, n: u32) {
        s.compared = None;
        let Some(x) = self.b.insts.get(n as usize).filter(|x| x.op == Op::Switch) else { return };
        let all = mask(x.ty);
        // Without optimization the value may be a constant.
        let own = crate::compile::number(self.b, x.a).map(|c| c & all);
        let is = |r: u8| {
            r < 16 && s.regs[r as usize].iter().any(|y| match *y {
                Is::Value(v) => x.a == Ref::value(v),
                Is::Const(c) => own == Some(c & all),
                _ => false,
            })
        };
        let number = |r: u8| s.regs[r as usize].iter().find_map(|x| if let Is::Const(c) = x { Some(*c) } else { None });
        let whole = i.size as u32 >= x.ty.bytes() as u32;
        // What a register has in terms of the value.
        let less = |r: u8| if is(r) { Some(0) } else if r == 11 { s.less } else { None };
        let reg_rm = if let Rm::Reg(r) = i.rm { Some(r) } else { None };
        match (i.op, reg_rm) {
            (0x80 | 0x81 | 0x83, Some(r)) if i.reg & 7 == 7 && whole => s.compared = less(r).map(|d| (d, i.imm as u64 & all)),
            (0x3c | 0x3d, _) if whole => s.compared = less(0).map(|d| (d, i.imm as u64 & all)),
            (0x84 | 0x85, Some(r)) if r == i.reg && whole => s.compared = less(r).map(|d| (d, 0)),
            (0x38 | 0x39, Some(r)) if whole => s.compared = less(r).zip(number(i.reg)).map(|(d, c)| (d, c & all)),
            (0x3a | 0x3b, Some(r)) if whole => s.compared = less(i.reg).zip(number(r)).map(|(d, c)| (d, c & all)),
            (0x89, Some(11)) => s.less = is(i.reg).then_some(0),
            (0x8b, Some(r)) if i.reg == 11 => s.less = is(r).then_some(0),
            (0x8d, _) if i.reg == 11 => s.less = if let Rm::Mem(b, NO_REG, d) = i.rm && is(b) { Some((d as i64 as u64).wrapping_neg() & all) } else { None },
            (0x01, Some(11)) if let Some(c) = number(11) => s.less = is(i.reg).then_some(c.wrapping_neg() & all),
            (0x03, Some(r)) if i.reg == 11 && let Some(c) = number(11) => s.less = is(r).then_some(c.wrapping_neg() & all),
            // The row of the table.
            (0x63, _) if i.reg == 11 && !matches!(i.rm, Rm::Mem(_, 11, _)) => s.less = None,
            (0x1b6 | 0x1b7, Some(11)) if i.reg == 11 => {}
            (0xb8..0xc0, _) | (0xc7, Some(11)) => s.less = None,
            _ => {}
        }
    }
    /// The edges of the switch `n` that are left when the jump with this condition is taken, and when not.
    fn parted(&self, s: &State, n: u32, condition: u8) -> (BTreeSet<u32>, BTreeSet<u32>) {
        let Some((less, with)) = s.compared.filter(|_| matches!(condition, 4 | 7)) else { return (s.left.clone(), s.left.clone()) };
        let all = mask(self.b.insts[n as usize].ty);
        let (mut taken, mut stays) = (BTreeSet::new(), BTreeSet::new());
        for (k, v) in self.cases(n) {
            let v = v.wrapping_sub(less) & all;
            if s.left.contains(&k) {
                if if condition == 4 { v == with } else { v > with } { &mut taken } else { &mut stays }.insert(k);
            }
        }
        if s.left.contains(&0) {
            stays.insert(0);
            if condition == 7 || !self.cases(n).iter().any(|c| c.1.wrapping_sub(less) & all == with) {
                taken.insert(0);
            }
        }
        (taken, stays)
    }
    /// The edges of the switch `n` that belong to one value, with it.
    fn cases(&self, n: u32) -> Vec<(u32, u64)> {
        let i = &self.b.insts[n as usize];
        let (l, all) = (self.b.list(i.c), mask(i.ty));
        let (mut k, mut found) = (2 + l[1] as usize, vec![]);
        while k < l.len() {
            found.push((found.len() as u32 + 1, crate::compile::number(self.b, Ref(l[k])).unwrap_or(0) & all));
            k += 3 + l[k + 2] as usize;
        }
        found
    }
    /// A difference is taken from the first operand, not from the second; twice a value is made of that value only.
    fn in_order(&self, s: &State, at: u32, n: u32, to: usize, from: usize) -> Result<(), String> {
        if n != NONE && let i = &self.b.insts[n as usize] && matches!(i.op, Op::Add | Op::AddO) && i.a == i.b && let Kind::Value(a) = i.a.kind()
            && ![to, from].iter().all(|&k| has(&s.regs[k], Is::Value(a)) || has(&s.regs[k], Is::Own(n)))
        {
            return Err(format!("{at:#x}: v{n} adds something else to v{a}"));
        }
        if n != NONE && let i = &self.b.insts[n as usize] && matches!(i.op, Op::Sub | Op::SubO | Op::SubB)
            && let (Kind::Value(a), Kind::Value(b)) = (i.a.kind(), i.b.kind()) && a != b
        {
            let only = |k: usize, one: u32, other: u32| has(&s.regs[k], Is::Value(one)) && !has(&s.regs[k], Is::Value(other));
            if only(to, b, a) || only(from, a, b) {
                return Err(format!("{at:#x}: v{n} takes its first operand from its second"));
            }
        }
        Ok(())
    }
    /// What the branch `n` depends on, if its way is not known beforehand.
    fn condition(&self, n: u32) -> Option<u32> {
        let i = self.b.insts.get(n as usize).filter(|i| i.op == Op::Branch && crate::compile::settled(self.b, i).is_none())?;
        if let Kind::Value(v) = i.a.kind() { Some(v) } else { None }
    }
    /// A jump away from an instruction that ends its block must have read its operands, except for what the edge carries.
    fn leaving(&self, s: &State, at: u32, to: u32, (block, n): (u32, u32), way: Option<bool>) -> Result<(), String> {
        if n != NONE && self.b.insts[n as usize].op.ends_block() && !self.ways(block, Some(to), way, &s.left, true).is_empty() {
            self.finished(s, n).map_err(|e| format!("{at:#x}: {e}"))?;
        }
        Ok(())
    }
    fn flags_read(&self, s: &mut State, at: u32, n: u32) -> Result<(), String> {
        let folded = |n: u32| {
            let i = &self.b.insts[n as usize];
            if i.op == Op::Cmp {
                return n;
            }
            if matches!(i.op, Op::Add | Op::Sub) {
                for r in [i.b, i.a] {
                    if let Kind::Value(v) = r.kind() && !self.coded[v as usize] && self.b.insts[v as usize].op == Op::ZExt
                        && let Kind::Value(c) = self.b.insts[v as usize].a.kind() && self.b.insts[c as usize].op == Op::Cmp
                    {
                        return c;
                    }
                }
                return NONE;
            }
            let Kind::Value(v) = i.a.kind() else { return NONE };
            let x = &self.b.insts[v as usize];
            if i.op == Op::Branch && x.op == Op::Second && !self.coded[v as usize] && let Kind::Value(v) = x.a.kind() {
                v
            } else if matches!(i.op, Op::Branch | Op::Select) && x.op == Op::Cmp {
                v
            } else {
                NONE
            }
        };
        if n != NONE && matches!(self.b.insts[n as usize].op, Op::AddC | Op::SubB) && s.flags != n {
            // The carry straight from the instruction that makes it: unsigned, and made by adding or subtracting.
            if let Kind::Value(c) = Ref(self.b.insts[n as usize].c).kind()
                && let second = &self.b.insts[c as usize]
                && !self.coded[c as usize]
                && second.op == Op::Second
                && s.flags < RUBBISH
                && second.a == Ref::value(s.flags)
                && let m = &self.b.insts[s.flags as usize]
                && (matches!(m.op, Op::AddC | Op::SubB) || matches!(m.op, Op::AddO | Op::SubO) && m.aux == 0)
            {
                return Ok(());
            }
        }
        // The carry of a sum says how it compares with a part of it: that comparison is read, with nothing else for it.
        if n != NONE
            && let c = folded(n)
            && c != NONE
            && s.flags < RUBBISH
            && crate::compile::sum_compared(self.b, &self.b.insts[c as usize]).is_some_and(|x| x.0 == s.flags)
        {
            s.seen.extend(self.reads_of(c));
            s.seen.insert(c);
            return Ok(());
        }
        if s.flags == NONE || s.flags != n && (n == NONE || s.flags != folded(n)) {
            return Err(format!("{at:#x}: v{n} reads flags that are {}", if s.flags == RUBBISH { "lost".into() } else { format!("of v{}", s.flags) }));
        }
        Ok(())
    }

    fn define(&mut self, s: &mut State, at: u32, n: u32, v: u32, r: u8) -> Result<(), String> {
        let k = r as usize;
        let i = &self.b.insts[n as usize];
        let second = (v != n) as u8;
        let ok = s.regs[k].iter().any(|x| match *x {
            Is::Back(m, k) => m == n && k == second,
            Is::Own(m) => m == n,
            // What two values make is neither of them, only `x & x` and `x | x` are x.
            Is::Value(_) if matches!(i.op, Op::Add | Op::Sub | Op::Mul | Op::And | Op::Or | Op::Xor | Op::AddO | Op::SubO | Op::MulO | Op::MulWide | Op::DivRem) && (i.a != i.b || !matches!(i.op, Op::And | Op::Or)) && [i.a, i.b].iter().all(|r| matches!(r.kind(), Kind::Value(_))) => false,
            Is::Value(x) => self.reads[n as usize].contains(&x) && !matches!(i.op, Op::Load | Op::Call | Op::Cmp | Op::Vec),
            Is::Const(_) | Is::Frame(_) | Is::Sym(..) => !matches!(i.op, Op::Load | Op::Call | Op::Vec),
            Is::OldConst(_) | Is::OldFrame(_) | Is::OldSym(..) => !matches!(i.op, Op::Load | Op::Call | Op::Vec) && self.asked(s, n, *x),
            _ => false,
        });
        if !ok {
            return Err(format!("{at:#x}: register {r} should have the result v{v} ({}) and holds {:?}", i.op.name(), s.regs[k]));
        }
        for x in s.regs[k].clone() {
            if let Is::Value(x) = x {
                s.seen.insert(x);
            }
        }
        for x in s.regs.iter_mut().chain(s.words.values_mut()) {
            x.retain(|x| !matches!(*x, Is::Value(k) | Is::Upper(k) | Is::Far(k) if k == v));
        }
        let low = std::mem::replace(&mut s.regs[k], vec![Is::Value(v)]);
        if r >= 16 {
            if self.ty(v) == Ty::V256 {
                // The upper half has to come from the same place as the lower one.
                let made = |x: &Is| matches!(*x, Is::Own(m) if m == n) || matches!(x, Is::Const(_));
                let alike = low.iter().any(|x| (made(x) || matches!(*x, Is::Value(o) if has(&s.regs[k + 32], Is::Far(o)))) && (matches!(x, Is::Value(_)) || has(&s.regs[k + 32], *x)));
                if !alike {
                    return Err(format!("{at:#x}: v{v} has 32 bytes; the lower ones are {low:?}, the upper ones {:?}", s.regs[k + 32]));
                }
            }
            s.regs[k + 16] = if matches!(self.ty(v), Ty::V128 | Ty::V256) { vec![Is::Upper(v)] } else { vec![] };
            s.regs[k + 32] = if self.ty(v) == Ty::V256 { vec![Is::Far(v)] } else { vec![] };
        }
        Ok(())
    }

    fn reloc(&self, at: u32, i: &Ins) -> Option<&Reloc> {
        if i.field == 0 {
            return None;
        }
        let at = self.f.start + at + i.field;
        self.f.relocs.binary_search_by_key(&at, |r| r.at).ok().map(|k| &self.f.relocs[k])
    }
    /// A place that is read other than for copying it: it must hold an operand, or something that this instruction made.
    fn read(&mut self, s: &mut State, at: u32, n: u32, set: &Set, what: &str) -> Result<(), String> {
        self.count.reads += 1;
        if n == NONE {
            return Ok(());
        }
        let mut ok = false;
        for x in set {
            match *x {
                Is::Value(v) | Is::Upper(v) | Is::Far(v) if self.reads[n as usize].contains(&v) => {
                    s.seen.insert(v);
                    ok = true;
                }
                Is::Own(m) => ok |= m == n,
                Is::Const(_) | Is::Frame(_) | Is::Sym(..) | Is::Code(_) => ok = true,
                Is::OldConst(_) | Is::OldFrame(_) | Is::OldSym(..) => ok |= self.asked(s, n, *x),
                _ => {}
            }
        }
        if ok { Ok(()) } else { Err(format!("{at:#x}: v{n} ({}) reads {what}, which holds {set:?} and not one of {:?}", self.b.insts[n as usize].op.name(), self.reads[n as usize])) }
    }
    fn read_reg(&mut self, s: &mut State, at: u32, n: u32, r: u8) -> Result<(), String> {
        let set = s.regs[r as usize].clone();
        self.read(s, at, n, &set, &format!("register {r}"))
    }
    /// All 16 bytes of a register: if it holds a vector, that must be all of it.
    fn read_whole(&mut self, s: &mut State, at: u32, n: u32, r: u8) -> Result<(), String> {
        self.read_reg(s, at, n, r)?;
        let (low, high) = (&s.regs[r as usize], &s.regs[r as usize + 16]);
        let lost = low.iter().any(|x| matches!(*x, Is::Value(v) if room(self.ty(v)) > 8 && !has(high, Is::Upper(v))));
        if lost && !low.iter().any(|x| matches!(x, Is::Own(_))) {
            return Err(format!("{at:#x}: v{n} reads all of register {r}, whose upper half is lost"));
        }
        Ok(())
    }
    /// The word of the frame that this place is, if it is one that the compiler owns. Registers in an address are read.
    fn word(&mut self, s: &mut State, at: u32, n: u32, rm: Rm) -> Result<Option<i64>, String> {
        let Rm::Mem(base, index, far) = rm else { return Ok(None) };
        if index < 16 {
            self.read_reg(s, at, n, index)?;
        }
        if base == 4 {
            // The form itself asks for bytes behind a slot: only code that never runs does. The place is right, what it holds is nobody's.
            if index == NO_REG && n != NONE && let i = &self.b.insts[n as usize] && matches!(i.op, Op::Load | Op::Store)
                && let Kind::Value(v) = i.a.kind() && let Some(slot) = self.slot_of(v)
                && let (from, end) = self.f.slots[self.b.insts[v as usize].c as usize]
                && far == slot as i32 + i.c as i32 && (far < from as i32 || far + i.ty.bytes() as i32 > end as i32)
            {
                return Ok(None);
            }
            let is_slot = index != NO_REG || s.open.iter().any(|&k| (self.f.slots[k as usize].0 as i32..self.f.slots[k as usize].1 as i32).contains(&far));
            return Ok((!is_slot).then_some(s.rsp + far as i64));
        }
        if base < 16 {
            self.read_reg(s, at, n, base)?;
        }
        Ok(None)
    }
    /// A constant of the function that stands behind its code.
    fn constant(&self, at: u32, i: &Ins) -> Option<u64> {
        let Rm::Mem(RIP, _, far) = i.rm else { return None };
        if self.reloc(at, i).is_some() {
            return None;
        }
        let from = (at + i.len) as i64 + far as i64;
        Some(u64::from_le_bytes(self.f.code.get(from as usize..from as usize + 8)?.try_into().unwrap()))
    }

    /// An operation on 64 bits is done with instructions of 64 bits.
    fn wide_enough(&self, s: &State, at: u32, i: &Ins, n: u32) -> Result<(), String> {
        if n == NONE || i.size >= 8 {
            return Ok(());
        }
        let x = &self.b.insts[n as usize];
        let all = matches!(x.op, Op::Add | Op::Sub | Op::Mul | Op::Or | Op::Xor | Op::Cmp | Op::Offset | Op::AddC | Op::SubB | Op::AddO | Op::SubO | Op::MulO);
        let shifts = matches!(x.op, Op::Shl | Op::LShr | Op::AShr | Op::RotL | Op::RotR);
        let zeroes = matches!(i.op, 0x31 | 0x33) && i.rm == Rm::Reg(i.reg);
        let does = match i.op {
            // Brings the carry back into the flags.
            0x80 if i.size == 1 && matches!(x.op, Op::AddC | Op::SubB) => false,
            0..0x40 | 0x80 | 0x81 | 0x83 | 0x84 | 0x85 | 0x8d | 0x69 | 0x6b | 0x1af | 0xf7 => all && !zeroes,
            0xc1 | 0xd1 | 0xd3 => all || shifts,
            _ => false,
        };
        // The carry that comes in is one byte, and so is what a comparison makes.
        let touches = |k: u8| s.regs[k as usize].iter().any(|v| matches!(*v, Is::Value(v) if matches!(self.ty(v), Ty::I64 | Ty::Ptr)) || *v == Is::Own(n));
        let byte = i.size == 1 && !touches(i.reg) && !matches!(i.rm, Rm::Reg(k) if touches(k));
        if does && !byte && matches!(x.ty, Ty::I64 | Ty::Ptr) {
            return Err(format!("{at:#x}: v{n} ({}) has 64 bits and an instruction ({:#x}) of {}", x.op.name(), i.op, 8 * i.size as u32));
        }
        Ok(())
    }

    fn step(&mut self, s: &mut State, at: u32, i: &Ins, n: u32) -> Result<(), String> {
        // Its operand is only there for the length.
        if i.op == 0x11f {
            return Ok(());
        }
        let own = || vec![Is::Own(n)];
        let (op, reg) = (i.op, i.reg as usize);
        let digit = i.reg & 7;
        let same = i.rm == Rm::Reg(i.reg);
        let word = self.word(s, at, n, i.rm)?;
        let reg_rm = if let Rm::Reg(r) = i.rm { Some(r) } else { None };
        let load = |s: &State, w: i64| s.words.get(&w).cloned().unwrap_or_default();
        macro_rules! source {
            // What stands in the second place of a whole-number instruction is read.
            () => {
                match (reg_rm, word) {
                    (Some(r), _) => self.read_reg(s, at, n, r)?,
                    (_, Some(w)) => {
                        let set = load(s, w);
                        self.read(s, at, n, &set, &format!("the word {w} of the frame"))?
                    }
                    _ => {}
                }
            };
        }
        // Writing to a place that is not in the frame's own words needs nothing here.
        macro_rules! result {
            ($set:expr) => {
                match (reg_rm, word) {
                    (Some(r), _) => {
                        if r == 4 {
                            return Err(format!("{at:#x}: rsp is overwritten"));
                        }
                        s.regs[r as usize] = $set
                    }
                    (_, Some(w)) => drop(s.words.insert(w, $set)),
                    _ => {}
                }
            };
        }
        match op {
            0..0x40 => {
                let what = (op >> 3 & 7) as u8;
                let (to_reg, by) = (op & 7 == 2 || op & 7 == 3, op & 7 >= 4);
                if by {
                    self.read_reg(s, at, n, 0)?;
                    if matches!(what, 2 | 3) {
                        self.flags_read(s, at, n)?;
                    }
                    if what != 7 {
                        s.regs[0] = own();
                    }
                } else if what == 6 && same {
                    // v ^ v is 0 whatever v is, but it counts as read.
                    for x in s.regs[reg].clone() {
                        if let Is::Value(v) = x {
                            s.seen.insert(v);
                        }
                    }
                    s.regs[reg] = vec![Is::Const(0)];
                    s.flags = RUBBISH;
                    return Ok(());
                } else if what == 7 && n == NONE && (reg == 4 || reg_rm == Some(4)) {
                    return Ok(());
                } else {
                    if matches!(what, 2 | 3) {
                        self.flags_read(s, at, n)?;
                    }
                    if matches!(what, 0 | 5) && let Some(rm) = reg_rm {
                        let (to, from) = if to_reg { (reg, rm as usize) } else { (rm as usize, reg) };
                        self.in_order(s, at, n, to, from)?;
                    }
                    self.read_reg(s, at, n, i.reg)?;
                    source!();
                    match (what, to_reg) {
                        (7, _) => {}
                        (_, true) => s.regs[reg] = own(),
                        _ => result!(own()),
                    }
                }
                s.flags = n;
            }
            0x80 | 0x81 | 0x83 => {
                if reg_rm == Some(4) {
                    match digit {
                        5 => s.rsp -= i.imm,
                        0 => s.rsp += i.imm,
                        _ => return Err(format!("{at:#x}: something else is done to rsp")),
                    }
                    // What is below rsp may change at any time.
                    let rsp = s.rsp;
                    s.words.retain(|w, _| *w >= rsp);
                    return Ok(());
                }
                if n == NONE && digit == 5 && let Some(r) = reg_rm && let [Is::Frame(d)] = s.regs[r as usize][..] {
                    s.regs[r as usize] = vec![Is::Frame(d - i.imm)];
                    return Ok(());
                }
                if matches!(digit, 2 | 3) {
                    self.flags_read(s, at, n)?;
                    if n != NONE && s.flags != n {
                        s.seen.insert(s.flags);
                    }
                }
                source!();
                if digit != 7 {
                    result!(own());
                }
                s.flags = n;
            }
            0x50..0x58 => {
                s.rsp -= 8;
                let set = s.regs[reg].clone();
                s.words.insert(s.rsp, set);
            }
            0x58..0x60 => {
                s.regs[reg] = load(s, s.rsp);
                s.words.remove(&s.rsp);
                s.rsp += 8;
            }
            0x84 | 0x85 => {
                self.read_reg(s, at, n, i.reg)?;
                source!();
                s.flags = n;
            }
            0xa8 | 0xa9 => {
                self.read_reg(s, at, n, 0)?;
                s.flags = n;
            }
            0x88 | 0x89 => {
                let set = if reg == 4 { vec![Is::Frame(s.rsp)] } else { s.regs[reg].clone() };
                if i.size == 8 && (reg_rm.is_some() || word.is_some()) {
                    result!(set);
                } else {
                    self.read(s, at, n, &set, &format!("register {reg}"))?;
                    result!(own());
                }
            }
            0x8a | 0x8b => {
                if i.fs {
                    s.regs[reg] = own();
                } else if let (8, Some(w)) = (i.size, word) {
                    s.regs[reg] = load(s, w);
                } else if let Some(r) = self.reloc(at, i) {
                    s.regs[reg] = if r.fix == Fix::Got { vec![Is::Sym(r.sym, r.add + 4)] } else { own() };
                } else {
                    source!();
                    s.regs[reg] = own();
                }
            }
            0x8d => {
                let Rm::Mem(base, index, far) = i.rm else { return Err(format!("{at:#x}: lea of a register")) };
                s.regs[reg] = if base == RIP {
                    match self.reloc(at, i) {
                        Some(r) => vec![Is::Sym(r.sym, r.add + 4)],
                        None => vec![Is::Code((at + i.len) as i32 as u32 + far as u32)],
                    }
                } else if base == 4 && index == NO_REG {
                    let d = s.rsp + far as i64;
                    let mut l = vec![Is::Frame(d), Is::Own(n)];
                    l.extend(self.given.get(&d).map(|&k| Is::Value(k)));
                    l
                } else {
                    own()
                };
            }
            0x63 | 0x1b6 | 0x1b7 | 0x1be | 0x1bf => {
                source!();
                s.regs[reg] = own();
            }
            0x69 | 0x6b => {
                source!();
                s.regs[reg] = own();
                s.flags = n;
            }
            0x1af => {
                self.read_reg(s, at, n, i.reg)?;
                source!();
                s.regs[reg] = own();
                s.flags = n;
            }
            0x1b8 | 0x1bc | 0x1bd => {
                source!();
                s.regs[reg] = own();
                s.flags = n;
            }
            0x86 | 0x87 => {
                self.read_reg(s, at, n, i.reg)?;
                source!();
                s.regs[reg] = own();
                result!(own());
            }
            0x1c0 | 0x1c1 => {
                self.read_reg(s, at, n, i.reg)?;
                s.regs[reg] = own();
                s.flags = n;
            }
            0x1b0 | 0x1b1 => {
                self.read_reg(s, at, n, 0)?;
                self.read_reg(s, at, n, i.reg)?;
                s.regs[0] = own();
                s.flags = n;
            }
            0x90 => {}
            0x99 => {
                self.read_reg(s, at, n, 0)?;
                s.regs[2] = own();
            }
            0xb8..0xc0 => s.regs[reg] = vec![Is::Const(i.imm as u64)],
            0xc6 | 0xc7 => match (reg_rm, word) {
                (None, None) => {}
                _ => result!(vec![Is::Const(i.imm as u64)]),
            },
            0xc0 | 0xc1 | 0xd0..=0xd3 => {
                if op >= 0xd2 {
                    self.read_reg(s, at, n, 1)?;
                }
                source!();
                result!(own());
                s.flags = n;
            }
            0x1a4 | 0x1a5 | 0x1ac | 0x1ad => {
                if op & 1 == 1 {
                    self.read_reg(s, at, n, 1)?;
                }
                self.read_reg(s, at, n, i.reg)?;
                source!();
                result!(own());
                s.flags = n;
            }
            0x1a3 | 0x1ba => {
                if op == 0x1a3 {
                    self.read_reg(s, at, n, i.reg)?;
                }
                source!();
                if op == 0x1ba && digit != 4 {
                    result!(own());
                }
                s.flags = n;
            }
            0xf6 | 0xf7 => {
                source!();
                match digit {
                    0 | 1 => s.flags = n,
                    2 => result!(own()),
                    3 => {
                        result!(own());
                        s.flags = n;
                    }
                    _ => {
                        self.read_reg(s, at, n, 0)?;
                        if digit >= 6 && i.size > 1 {
                            self.read_reg(s, at, n, 2)?;
                        }
                        s.regs[0] = own();
                        if i.size > 1 {
                            s.regs[2] = own();
                        }
                        s.flags = n;
                    }
                }
            }
            0x1c8..0x1d0 => {
                self.read_reg(s, at, n, i.reg)?;
                s.regs[reg] = own();
            }
            0x140..0x150 => {
                self.flags_read(s, at, n)?;
                if n != NONE && s.flags != n {
                    s.seen.insert(s.flags);
                }
                // The comparison may read the same values, so that they were read says nothing about the two to choose from.
                if n != NONE && let x = &self.b.insts[n as usize] && x.op == Op::Select
                    && let (Kind::Value(b), Kind::Value(c)) = (x.b.kind(), Ref(x.c).kind())
                    && self.slot_of(b).is_none() && self.slot_of(c).is_none()
                    && let Some(from) = reg_rm.map(|r| &s.regs[r as usize])
                {
                    let to = &s.regs[reg];
                    let one = |to_is: u32, from_is: u32| (has(to, Is::Value(to_is)) || has(to, Is::Own(n))) && has(from, Is::Value(from_is));
                    if !one(b, c) && !one(c, b) {
                        return Err(format!("{at:#x}: v{n} chooses between {to:?} and {from:?}"));
                    }
                }
                self.read_reg(s, at, n, i.reg)?;
                source!();
                s.regs[reg] = own();
            }
            0x190..0x1a0 => {
                if n != NONE && self.b.insts[n as usize].op == Op::Vec && !matches!(self.listed(n).shape, Shape::Test(cc) if cc as u16 == op & 0xff) {
                    return Err(format!("{at:#x}: v{n} asks for another condition"));
                }
                self.flags_read(s, at, n)?;
                result!(own());
            }
            0xe8 => {
                let r = *self.reloc(at, i).ok_or_else(|| format!("{at:#x}: a call without a target"))?;
                self.call(s, at, i, n, Some(r))?;
            }
            0xff if digit == 2 => self.call(s, at, i, n, None)?,
            0x1ae => {}
            0x110..=0x17f | 0x1c2 | 0x1c6 | 0x1d0..0x400 => self.vector(s, at, i, n, word)?,
            _ => return Err(format!("{at:#x}: opcode {op:#x} is not known here")),
        }
        Ok(())
    }

    fn listed(&self, n: u32) -> &'static form::vector::Vector {
        &form::vector::LIST[self.b.insts[n as usize].aux as usize]
    }
    /// The one instruction that a `Vec` is: the same opcode, operands in their places, the same number. False for a copy before it.
    fn instruction(&mut self, s: &mut State, at: u32, i: &Ins, n: u32) -> Result<bool, String> {
        let (x, v) = (self.b.insts[n as usize], self.listed(n));
        if (i.op, i.prefix) != ((v.map as u16) << 8 | v.op as u16, v.prefix) {
            let copies = matches!((i.op, i.prefix), (0x110 | 0x111 | 0x128 | 0x129, 0) | (0x16f | 0x17f, 0x66 | 0xf3));
            return if copies { Ok(false) } else { Err(format!("{at:#x}: v{n} is {} and this is {:#x}", v.name, i.op)) };
        }
        let Rm::Reg(rm) = i.rm else { return Err(format!("{at:#x}: v{n} ({}) from memory", v.name)) };
        let (one, two) = v.operands(x.ty, x.c);
        let holds = |s: &State, r: u8, a: Ref, t: Ty| self.holds(s, Where::Reg(r + 16), 0, a, t);
        // With VEX the first operand is named by itself, except by `ptest`, which has no result.
        let (reg, second) = (i.reg, if two == Ty::None { x.a } else { x.b });
        let head = if i.vex && i.first != NO_REG { i.first } else { reg };
        if i.long != (x.ty == Ty::V256 || one == Ty::V256) || i.size == 8 && !v.is_long() || v.is_long() && i.size != 8 {
            return Err(format!("{at:#x}: v{n} ({}) in another width", v.name));
        }
        let right = match v.shape {
            Shape::ShiftBy(d) => i.reg & 7 == d && holds(s, rm, x.a, one),
            Shape::Take => holds(s, reg, x.a, one),
            _ if two == Ty::None => holds(s, rm, x.a, one),
            _ => holds(s, head, x.a, one) && holds(s, rm, x.b, two) || v.swaps && holds(s, head, x.b, two) && holds(s, rm, x.a, one),
        };
        if !right || v.number && i.imm as u8 != x.c as u8 {
            return Err(format!("{at:#x}: v{n} ({}) has the wrong operands or number: {:?} and {:?}, {}", v.name, s.regs[reg as usize + 16], s.regs[rm as usize + 16], i.imm));
        }
        for r in [x.a, second] {
            Self::mark_seen(s, r);
        }
        if let Shape::Test(_) = v.shape {
            s.flags = n;
        } else {
            let to = match v.shape {
                Shape::ShiftBy(_) if i.vex => i.first,
                Shape::ShiftBy(_) | Shape::Take => rm,
                _ => reg,
            } as usize + 16;
            for (k, x) in [Is::Own(n), Is::Own(n), if i.long && v.shape != Shape::Take { Is::Own(n) } else { Is::Const(0) }].into_iter().enumerate() {
                s.regs[to + 16 * k] = vec![x];
            }
        }
        Ok(true)
    }

    fn vector(&mut self, s: &mut State, at: u32, i: &Ins, n: u32, word: Option<i64>) -> Result<(), String> {
        if i.vex != (self.b.needs & Needs::Avx.bit() != 0) {
            return Err(format!("{at:#x}: {:#x} in the other encoding than the function's", i.op));
        }
        if i.op == 0x177 {
            s.regs[48..].fill(vec![Is::Const(0)]);
            return Ok(());
        }
        let own = || vec![Is::Own(n)];
        let x = i.reg + 16;
        let k = x as usize;
        let from = if let Rm::Reg(r) = i.rm { Some(r + 16) } else { None };
        // The first operand; without VEX it is where the result goes.
        let first = if i.vex && i.first != NO_REG { i.first + 16 } else { x };
        let scalar = matches!(i.prefix, 0xf2 | 0xf3) && !matches!(i.op, 0x170 | 0x17e | 0x1e6);
        if n != NONE && self.b.insts[n as usize].op == Op::Vec && self.instruction(s, at, i, n)? {
            return Ok(());
        }
        if n != NONE && self.b.insts[n as usize].op == Op::Join && self.b.insts[n as usize].ty == Ty::V256 {
            let j = self.b.insts[n as usize];
            if (i.op, i.prefix) == (0x318, 0x66) {
                let holds = |r: u8, a: Ref| self.holds(s, Where::Reg(r), 0, a, Ty::V128);
                if !i.long || i.imm as u8 != 1 || !holds(first, j.a) || !from.is_some_and(|r| holds(r, j.b)) {
                    return Err(format!("{at:#x}: v{n} is not joined of its halves"));
                }
                Self::mark_seen(s, j.a);
                Self::mark_seen(s, j.b);
                (s.regs[k], s.regs[k + 16], s.regs[k + 32]) = (own(), own(), own());
                return Ok(());
            }
            if !matches!((i.op, i.prefix), (0x110 | 0x111 | 0x128 | 0x129, 0) | (0x16f | 0x17f, 0x66 | 0xf3)) {
                return Err(format!("{at:#x}: v{n} is a join and this is {:#x}", i.op));
            }
        }
        // Three pieces: 8 bytes, 8 bytes, 16 bytes. With VEX a short instruction clears the last.
        let above = |far: Set| if i.long { far } else { vec![Is::Const(0)] };
        let set = |s: &mut State, low: Set, high: Set, far: Set| {
            (s.regs[k], s.regs[k + 16]) = (low, high);
            if i.vex {
                s.regs[k + 32] = above(far);
            }
        };
        let load = |s: &State, w: i64| s.words.get(&w).cloned().unwrap_or_default();
        // Nobody may take the lower half of 32 bytes for the whole.
        let b = self.b;
        let half = |s: &State, r: u8| !i.long && s.regs[r as usize].iter().any(|x| matches!(*x, Is::Value(v) if b.insts[v as usize].result() == Ty::V256));
        match (i.op, i.prefix) {
            // Copies of all bytes.
            (0x110 | 0x128, 0) | (0x16f, 0x66 | 0xf3) => match (from, word) {
                (Some(r), _) => {
                    let r = r as usize;
                    let (a, b, c) = (s.regs[r].clone(), s.regs[r + 16].clone(), s.regs[r + 32].clone());
                    set(s, a, b, c);
                }
                (_, Some(w)) => {
                    let (a, b, mut c, d) = (load(s, w), load(s, w + 8), load(s, w + 16), load(s, w + 24));
                    c.retain(|x| has(&d, *x));
                    set(s, a, b, c);
                }
                _ => set(s, own(), own(), own()),
            },
            (0x111 | 0x129, 0) | (0x17f, 0x66 | 0xf3) => match word {
                Some(w) => {
                    let (a, b, c) = (s.regs[k].clone(), s.regs[k + 16].clone(), s.regs[k + 32].clone());
                    s.words.insert(w, a);
                    s.words.insert(w + 8, b);
                    if i.long {
                        s.words.insert(w + 16, c.clone());
                        s.words.insert(w + 24, c);
                    }
                }
                None => {
                    if half(s, x) {
                        return Err(format!("{at:#x}: v{n} stores half of a vector"));
                    }
                    self.read_whole(s, at, n, x)?
                }
            },
            // The lower 8 bytes; from memory the rest becomes zero.
            (0x110, 0xf2) if from.is_none() => {
                let low = match (word, self.constant(at, i)) {
                    (Some(w), _) => load(s, w),
                    (_, Some(v)) => vec![Is::Const(v)],
                    _ => own(),
                };
                set(s, low, vec![Is::Const(0)], vec![]);
            }
            (0x111, 0xf2) => match word {
                Some(w) => {
                    let a = s.regs[k].clone();
                    s.words.insert(w, a);
                }
                None => self.read_reg(s, at, n, x)?,
            },
            (0x110, 0xf3) if from.is_none() => {
                if let Some(w) = word {
                    let a = load(s, w);
                    self.read(s, at, n, &a, "a word of the frame")?;
                }
                set(s, own(), vec![Is::Const(0)], vec![]);
            }
            (0x111, 0xf3) => {
                self.read_reg(s, at, n, x)?;
                if let Some(w) = word {
                    s.words.insert(w, own());
                }
            }
            // The same 8 bytes four times.
            (0x219, 0x66) if i.long && from.is_none() => {
                let v = self.constant(at, i).map_or(Is::Own(n), Is::Const);
                set(s, vec![v], vec![v], vec![v]);
            }
            // Between the two kinds of registers.
            (0x16e, _) => {
                if let Some(r) = from {
                    self.read_reg(s, at, n, r - 16)?;
                }
                set(s, own(), vec![Is::Const(0)], vec![]);
            }
            (0x12a, _) => {
                if first != x {
                    return Err(format!("{at:#x}: the upper half of another register"));
                }
                if let Some(r) = from {
                    self.read_reg(s, at, n, r - 16)?;
                }
                s.regs[k] = own();
                if i.vex {
                    s.regs[k + 32] = vec![Is::Const(0)];
                }
            }
            (0x17e, 0x66) => {
                self.read_reg(s, at, n, x)?;
                if let Some(r) = from {
                    s.regs[r as usize - 16] = own();
                }
            }
            (0x12c, _) => {
                if let Some(r) = from {
                    self.read_reg(s, at, n, r)?;
                }
                s.regs[i.reg as usize] = own();
            }
            (0x1d7 | 0x150, _) => {
                if let Some(r) = from {
                    if half(s, r) {
                        return Err(format!("{at:#x}: v{n} takes the bits of half of a vector"));
                    }
                    self.read_whole(s, at, n, r)?;
                }
                s.regs[i.reg as usize] = own();
            }
            (0x12e, _) => {
                self.read_reg(s, at, n, x)?;
                if let Some(r) = from {
                    self.read_reg(s, at, n, r)?;
                }
                s.flags = n;
            }
            (0x157 | 0x1ef, _) if from == Some(first) => set(s, vec![Is::Const(0)], vec![Is::Const(0)], vec![Is::Const(0)]),
            (0x174..=0x176, _) if from == Some(first) => set(s, vec![Is::Const(u64::MAX)], vec![Is::Const(u64::MAX)], vec![Is::Const(u64::MAX)]),
            (0x171..=0x173, _) => {
                let r = from.unwrap();
                self.read_whole(s, at, n, r)?;
                let to = if i.vex { first } else { r } as usize;
                (s.regs[to], s.regs[to + 16]) = (own(), own());
                if i.vex {
                    s.regs[to + 32] = above(own());
                }
            }
            _ => {
                // The first operand counts unless the result does not depend on it.
                let one = if i.vex { i.first == NO_REG } else { matches!(i.op, 0x151 | 0x15a | 0x15b | 0x170 | 0x1e6 | 0x17e) } || scalar && matches!(i.op, 0x151 | 0x15a);
                let low = scalar || matches!((i.op, i.prefix), (0x17e | 0x1e6, 0xf3)) || matches!(i.op, 0x114 | 0x160..=0x162 | 0x16c | 0x258 | 0x259 | 0x278 | 0x279 | 0x318) && matches!(i.prefix, 0 | 0x66);
                if scalar && first != x {
                    return Err(format!("{at:#x}: the upper half of another register"));
                }
                for r in [(!one).then_some(first), from].into_iter().flatten() {
                    if half(s, r) {
                        return Err(format!("{at:#x}: v{n} reads half of a vector"));
                    }
                    if low && i.op != 0x170 { self.read_reg(s, at, n, r)? } else { self.read_whole(s, at, n, r)? }
                }
                if let Some(w) = word {
                    let a = load(s, w);
                    self.read(s, at, n, &a, "a word of the frame")?;
                }
                s.regs[k] = own();
                if !scalar {
                    s.regs[k + 16] = own();
                }
                if i.vex {
                    s.regs[k + 32] = above(own());
                }
            }
        }
        Ok(())
    }

    /// The frame table at this byte: size, and where the caller's registers are.
    fn frame(&self, s: &State, at: u32, ends: bool) -> Result<(), String> {
        let (mut size, mut saved, mut old) = (8, BTreeMap::new(), None);
        // The register that the size counts from, by DWARF's number: 7 is rsp.
        let mut base = 7;
        for &(_, f) in self.f.frame.iter().take_while(|f| f.0 <= at) {
            match f {
                Frame::Size(n) => size = n,
                Frame::Base(r, n) => (base, size) = (r, n),
                Frame::Saved(r, off) => drop(saved.insert(r, off)),
                Frame::Remember => old = Some((size, saved.clone())),
                Frame::Restore => (size, saved) = old.take().ok_or("the frame table restores nothing")?,
            }
        }
        if base != 7 {
            return Err(format!("{at:#x}: the frame table counts from register {base}"));
        }
        if size as i64 != 8 - s.rsp {
            return Err(format!("{at:#x}: the frame table says {size} bytes, there are {}", 8 - s.rsp));
        }
        if ends {
            // Behind each pop the table still names the word, which stays as it was below rsp.
            return Ok(());
        }
        for (r, dwarf) in [(3u8, 3u8), (5, 6), (12, 12), (13, 13), (14, 14), (15, 15)] {
            let ok = match saved.get(&dwarf) {
                Some(&off) => s.words.get(&(8 - off as i64)).is_some_and(|w| has(w, Is::Kept(r))),
                None => has(&s.regs[r as usize], Is::Kept(r)),
            };
            if !ok {
                return Err(format!("{at:#x}: the frame table does not find the caller's register {r}"));
            }
        }
        Ok(())
    }

    fn call(&mut self, s: &mut State, at: u32, i: &Ins, n: u32, target: Option<Reloc>) -> Result<(), String> {
        self.count.calls += 1;
        let wrong = |w: String| Err(format!("{at:#x}: v{n}: {w}"));
        if n == NONE {
            return wrong("a call before the first instruction".into());
        }
        // The prefixes of the call for a thread's address belong to it.
        if (s.rsp - 8) % 16 != 0 {
            return wrong("the stack is not aligned at a call".into());
        }
        self.frame(s, at, false)?;
        let x = self.b.insts[n as usize];
        let mut stack = 0;
        let mut back = [0xff; 2];
        let mut args: Vec<(Ref, Where, Ty, bool)> = vec![];
        match x.op {
            Op::Call | Op::Invoke => {
                let sig = *self.b.sig(&x);
                let l = given_to(self.b, &x).to_vec();
                let mut floats = 0;
                let mut k = 0;
                stack = places(self.b, &sig, &l, |_, w, a| {
                    if matches!(w, Where::Reg(16..)) {
                        floats += 1;
                    }
                    let t = if a.ty == Ty::V128 && a.size == 8 { Ty::F64 } else { a.ty };
                    args.push((Ref(l[k]), w, t, matches!(a.how, How::ZExt | How::SExt) && a.ty.bytes() < 4));
                    k += 1;
                })?.0;
                if sig.flags & VARIADIC != 0 && !has(&s.regs[0], Is::Const(floats)) {
                    return wrong("al does not say how many floats there are".into());
                }
                match (target, x.a.kind()) {
                    (Some(r), Kind::Sym(y)) if r.sym == (self.global)(y) => {}
                    (None, Kind::Value(_)) if i.rm == Rm::Reg(11) && self.is(s, &s.regs[11], [None; 3], x.a, Ty::Ptr) => Self::mark_seen(s, x.a),
                    _ => return wrong("calls something else".into()),
                }
                back = results(self.b, &sig);
            }
            Op::Copy | Op::Set => {
                let want = match x.op {
                    Op::Set => LIB + 2,
                    _ => LIB + (x.aux & form::Mem::OVERLAP != 0) as u32,
                };
                if target.is_none_or(|r| r.sym != want) {
                    return wrong("calls the wrong function of the library".into());
                }
                let r: [u8; 3] = if cfg!(target_os = "windows") { [1, 2, 8] } else { [7, 6, 2] };
                args = vec![(x.a, Where::Reg(r[0]), Ty::Ptr, false), (x.b, Where::Reg(r[1]), if x.op == Op::Set { Ty::I8 } else { Ty::Ptr }, false), (Ref(x.c), Where::Reg(r[2]), Ty::I64, false)];
            }
            Op::Resume => {
                let r = if cfg!(target_os = "windows") { 1 } else { 7 };
                args = vec![(x.a, Where::Reg(r), Ty::Ptr, false)];
            }
            Op::ThreadAddr => back = [0, 0xff],
            _ => return wrong(format!("a call for {}", x.op.name())),
        }
        for (r, w, t, extended) in args {
            if let Where::Bytes(..) = w {
                continue;
            }
            let own = extended && matches!(w, Where::Reg(k) if has(&s.regs[k as usize], Is::Own(n)));
            if !own && !self.holds(s, w, s.rsp, r, t) {
                let is = match w {
                    Where::Reg(k) => format!("{:?}", s.regs[k as usize]),
                    Where::Stack(o) | Where::Bytes(o, _) => format!("{:?}", s.words.get(&(s.rsp + o as i64))),
                };
                return wrong(format!("the argument {:?} should be in {w:?}, which holds {is}", r.kind()));
            }
            Self::mark_seen(s, r);
        }
        // What the callee may change.
        for r in 0..64 {
            if r >= 16 || KEPT >> r & 1 == 0 && r != 4 {
                s.regs[r].clear();
            }
        }
        let rsp = s.rsp;
        s.words.retain(|w, _| *w >= rsp + stack as i64);
        s.flags = NONE;
        let row = self.f.rows.iter().find(|r| r.start <= at && at < r.end);
        let Some(row) = row else { return wrong("a call without a row".into()) };
        if x.op == Op::Invoke {
            let Some((pad, catches)) = row.pad else { return wrong("an invoke whose row leads nowhere".into()) };
            let ways = self.ways(self.block_of(n) as u32, None, None, &s.left, true);
            if ways.iter().any(|w| (self.b.blocks[w.1 as usize].landing == form::HANDLER) != catches) {
                return wrong("the row does not say rightly whether the exception ends here".into());
            }
            let mut t = s.clone();
            t.regs[0] = vec![Is::Thrown];
            t.regs[2] = vec![Is::Thrown];
            let block = self.block_of(n) as u32;
            let direct = self.ways_unwinding(block, pad);
            if direct.is_empty() {
                let k = self.f.marks.partition_point(|m| m.0 < pad);
                self.join((pad, k, block, n), t)?;
            } else {
                self.enter(t, n, direct)?;
            }
        } else if row.pad.is_some() {
            return wrong("a row that leads somewhere for a call that has no such edge".into());
        }
        for (k, &r) in back.iter().enumerate().filter(|x| *x.1 != 0xff) {
            s.regs[r as usize] = vec![Is::Back(n, k as u8)];
            if r >= 16 {
                s.regs[r as usize + 16] = vec![Is::Back(n, k as u8)];
            }
        }
        Ok(())
    }
    fn ways_unwinding(&self, block: u32, at: u32) -> Vec<(usize, u32, Vec<(u32, Ref, u8)>)> {
        let first = self.f.marks.partition_point(|m| m.0 < at);
        let mut l = self.ways(block, None, None, &BTreeSet::new(), true);
        l.retain_mut(|w| {
            let k = self.f.marks[first..].iter().take_while(|m| m.0 == at).position(|m| m.1 == Mark::Block(w.1));
            w.0 = k.map_or(0, |k| first + k);
            k.is_some()
        });
        l
    }

    fn table(&mut self, s: State, at: u32, mark: usize, block: u32, n: u32) -> Result<(), String> {
        // The table's address was added just before the jump, and is still in its register.
        let add = self.f.code[..at as usize].last_chunk::<3>().filter(|c| c[0] & 0xfb == 0x49 && c[1] == 1 && c[2] & 0xc7 == 0xc3);
        let from = add.map(|c| (c[2] >> 3 & 7 | (c[0] & 4) << 1) as usize);
        let base = from.and_then(|r| s.regs[r].iter().find_map(|x| if let Is::Code(c) = x { Some(*c) } else { None }));
        let all = self.f.code.len() - 4 * self.f.tables.len();
        let first = base.filter(|b| *b as usize >= all).map(|b| (b as usize - all) / 4).ok_or_else(|| format!("{at:#x}: a jump without a table"))?;
        self.finished(&s, n).map_err(|e| format!("{at:#x}: {e}"))?;
        let less = s.less.ok_or_else(|| format!("{at:#x}: v{n} jumps through a table with another value"))?;
        let cases: BTreeMap<u64, u32> = self.cases(n).into_iter().map(|(k, v)| (v.wrapping_sub(less) & mask(self.b.insts[n as usize].ty), k)).collect();
        // Which edges come to each place.
        let mut to: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
        for (row, k) in (0..self.f.tables.len()).filter(|&k| self.f.tables[k] as usize == first).enumerate() {
            let far = i32::from_le_bytes(self.f.code[all + 4 * k..][..4].try_into().unwrap());
            let edge = cases.get(&(row as u64)).copied().unwrap_or(0);
            to.entry((all as i64 + 4 * first as i64 + far as i64) as u32).or_default().extend(s.left.get(&edge));
        }
        if to.is_empty() {
            return Err(format!("{at:#x}: an empty table"));
        }
        for (t, left) in to.into_iter().filter(|t| !t.1.is_empty()) {
            let mut s = s.clone();
            s.left = left;
            self.go(s, t, mark, (block, n), None)?;
        }
        Ok(())
    }

    fn back(&mut self, s: &State, at: u32, n: u32) -> Result<(), String> {
        let wrong = |w: String| Err(format!("{at:#x}: {w}"));
        if s.rsp != 0 {
            return wrong(format!("returns with rsp off by {}", s.rsp));
        }
        for r in (0..16u8).filter(|r| KEPT >> r & 1 == 1) {
            if !has(&s.regs[r as usize], Is::Kept(r)) {
                return wrong(format!("returns without the caller's register {r}, which holds {:?}", s.regs[r as usize]));
            }
        }
        self.frame(s, at, true)?;
        if n == NONE || self.b.insts[n as usize].op != Op::Return {
            return wrong("returns although the form does not".into());
        }
        let own = self.b.sigs[0];
        let l = self.b.list(self.b.insts[n as usize].c);
        let to = results(self.b, &own);
        for (k, (&r, a)) in l.iter().zip(self.b.sig_results(&own)).enumerate() {
            let extended = matches!(a.how, How::ZExt | How::SExt) && a.ty.bytes() < 4 && has(&s.regs[to[k] as usize], Is::Own(n));
            let t = if a.ty == Ty::V128 && a.size == 8 { Ty::F64 } else { a.ty };
            if !extended && !self.holds(s, Where::Reg(to[k]), 0, Ref(r), t) {
                return wrong(format!("the result {:?} should be in register {}, which holds {:?}", Ref(r).kind(), to[k], s.regs[to[k] as usize]));
            }
        }
        if let Some(r) = large_result(self.b) && !self.holds(s, Where::Reg(0), 0, r, Ty::Ptr) {
            return wrong("rax does not have the address of the large result".into());
        }
        Ok(())
    }
}

/// One of the two that `same` compares; places count from the first byte.
pub struct Code<'a> {
    pub code: &'a [u8],
    /// Where the instructions end and the pool and the tables begin.
    pub end: u32,
    pub relocs: &'a [Reloc],
    /// Added to `Reloc::at`.
    pub start: u32,
    pub rows: &'a [Row],
}

impl Code<'_> {
    fn reloc(&self, at: u32) -> Option<&Reloc> {
        let k = self.relocs.binary_search_by_key(&(at + self.start), |r| r.at).ok()?;
        Some(&self.relocs[k])
    }
    fn pad(&self, at: u32) -> Option<(u32, bool)> {
        // Rows are in order and apart.
        self.rows.get(self.rows.partition_point(|r| r.end < at)).filter(|r| r.start < at).and_then(|r| r.pad)
    }
    /// Entry `k` of the jump tables, `all` in number, which stand last: where it leads if its table begins with entry `first`.
    fn entry(&self, all: usize, k: usize, first: usize) -> u32 {
        let t = self.code.len() - 4 * all;
        (t as i64 + 4 * first as i64 + i32::from_le_bytes(self.code[t + 4 * k..][..4].try_into().unwrap()) as i64) as u32
    }
}

/// Both functions do the same, instruction by instruction, on every way through them; only where they jump differs. `tables` has
/// for each entry of their jump tables the number of its table's first one.
pub fn same(one: &Code, two: &Code, firsts: &[u32]) -> Result<(), String> {
    let tables = firsts.len();
    // Mostly one place of the second belongs to one of the first.
    let (mut seen, mut more) = (vec![NONE; one.code.len() + 1], BTreeSet::new());
    let mut open = vec![(0, 0)];
    let mut entries = 0..tables;
    while let Some((mut a, mut b)) = open.pop() {
        loop {
            let read = |c: &Code, mut at: u32| {
                for _ in 0..1000 {
                    let i = (at < c.end).then(|| decode(&c.code[at as usize..])).flatten().ok_or_else(|| format!("{at:#x}: no instruction"))?;
                    // Bytes before a loop that do nothing; `pause` begins with f3.
                    if i.op == 0x11f || i.op == 0x90 && c.code[at as usize] != 0xf3 {
                        at += i.len;
                        continue;
                    }
                    if !matches!(i.op, 0xe9 | 0xeb) || c.reloc(at + 1).is_some() {
                        return Ok((at, i));
                    }
                    at = (at as i64 + i.len as i64 + i.imm) as u32;
                }
                Err(format!("{at:#x}: jumps without end"))
            };
            let (i, j);
            ((a, i), (b, j)) = match (read(one, a), read(two, b)) {
                (Ok(x), Ok(y)) => (x, y),
                // An endless loop of jumps, or bytes that nothing reaches, in both.
                (Err(_), Err(_)) => break,
                (Err(e), _) | (_, Err(e)) => return Err(format!("one of two: {e}")),
            };
            match seen[a as usize] {
                NONE => seen[a as usize] = b,
                x if x == b || !more.insert((a, b)) => break,
                _ => {}
            }
            let (x, y) = (&one.code[a as usize..][..i.len as usize], &two.code[b as usize..][..j.len as usize]);
            let wrong = |w: &str| Err(format!("{a:#x} and {b:#x} after merging: {w}, {x:02x?} and {y:02x?}"));
            let to = |at: u32, i: &Ins| (at as i64 + i.len as i64 + i.imm) as u32;
            if matches!(i.op, 0x70..0x80 | 0x180..0x190) {
                if !matches!(j.op, 0x70..0x80 | 0x180..0x190) || (i.op ^ j.op) & 15 != 0 {
                    // Both ways of the first became one in the second: then each does what the second does from here.
                    open.push((to(a, &i), b));
                    a += i.len;
                    continue;
                }
                open.push((to(a, &i), to(b, &j)));
                (a, b) = (a + i.len, b + j.len);
                continue;
            }
            if matches!(j.op, 0x70..0x80 | 0x180..0x190) {
                // The same the other way round.
                open.push((a, to(b, &j)));
                b += j.len;
                continue;
            }
            let part = i.field as usize;
            if x.len() != y.len() || i.field != j.field {
                return wrong("another instruction");
            }
            let relative = part > 0 && (matches!(i.op, 0xe8 | 0xe9) || matches!(i.rm, Rm::Mem(RIP, ..)));
            if relative {
                if x[..part] != y[..part] || x[part + 4..] != y[part + 4..] {
                    return wrong("another instruction");
                }
                match (one.reloc(a + i.field), two.reloc(b + j.field)) {
                    (Some(r), Some(s)) if r.sym == s.sym && r.add == s.add && r.fix == s.fix => {}
                    // The pool and the tables, counted from the end because that is where they stand.
                    (None, None) => {
                        let far = |c: &Code, at: u32, i: &Ins| {
                            let Rm::Mem(_, _, d) = i.rm else { return -1 };
                            c.code.len() as i64 - (at as i64 + i.len as i64 + d as i64)
                        };
                        let (f, g) = (far(one, a, &i), far(two, b, &j));
                        if f != g || f <= 0 || f > (one.code.len() - one.end as usize).min(two.code.len() - two.end as usize) as i64 {
                            return wrong("another address");
                        }
                        // The bytes there, except in the tables, whose entries are compared by where they lead.
                        let n = (f as usize).saturating_sub(4 * tables);
                        if n > 0 && one.code[one.code.len() - f as usize..][..n] != two.code[two.code.len() - f as usize..][..n] {
                            return wrong("another constant");
                        }
                    }
                    _ => return wrong("another relocation"),
                }
            } else if x != y || one.reloc(a + i.field).is_some() != two.reloc(b + j.field).is_some() {
                return wrong("another instruction");
            }
            let (a_end, b_end) = (a + i.len, b + j.len);
            if i.op == 0xe8 || i.op == 0xff && i.reg & 7 == 2 {
                match (one.pad(a_end), two.pad(b_end)) {
                    (None, None) => {}
                    (Some(p), Some(q)) if p.1 == q.1 => open.push((p.0, q.0)),
                    _ => return wrong("another landing pad"),
                }
            }
            if i.op == 0xff && i.reg & 7 == 4 {
                // Which table it is was compared where its address was taken; all entries lead to the same places.
                // So once is enough for all such jumps.
                for k in std::mem::take(&mut entries) {
                    let first = firsts[k] as usize;
                    open.push((one.entry(tables, k, first), two.entry(tables, k, first)));
                }
                break;
            }
            if matches!(i.op, 0xc3 | 0x10b | 0xe9) {
                break;
            }
            (a, b) = (a_end, b_end);
        }
    }
    Ok(())
}
