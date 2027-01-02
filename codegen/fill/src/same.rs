//! Functions whose finished form is the same get one machine code and one or more names, as stock does at opt-level 2, 3, s and z:
//! addresses of Rust functions are not significant. Lines and variables do not count, as they do not in LLVM either.
//! What is known and promised does: later passes go by it, and the callers of the function that goes did not promise it.
use form::{Body, Const, Kind, Op, Ref, Sym};
use rustc_data_structures::fx::FxHashMap;

const NONE: u32 = u32::MAX;

/// A body in words that do not depend on how its tables are ordered.
#[derive(Default)]
struct Words {
    out: Vec<u32>,
    /// The number of each value, counted without what makes no code.
    number: Vec<u32>,
}
impl Words {
    fn wide(&mut self, tag: u32, v: u64) {
        self.out.extend([tag, v as u32, (v >> 32) as u32]);
    }
    fn operand(&mut self, b: &Body, own: u32, same: &[u32], r: Ref, value: bool) -> Option<()> {
        if r == Ref::NONE {
            self.out.push(NONE);
            return Some(());
        }
        match r.kind() {
            Kind::Value(v) => self.out.extend([1, if value { self.number[v as usize] } else { v }]),
            Kind::Int(v) => self.out.extend([2, v as u32]),
            Kind::Const(c) => match b.consts[c as usize] {
                Const::Bits(v) => self.wide(3, v),
                _ => return None,
            },
            Kind::Sym(s) => match b.syms[s as usize] {
                Sym::Global(g) if g == own as u64 => self.out.push(4),
                Sym::Global(g) => self.wide(5, same.get(g as usize).map_or(g, |s| *s as u64)),
                _ => return None,
            },
        }
        Some(())
    }
    fn signature(&mut self, b: &Body, s: &form::Sig) {
        self.out.extend([s.conv as u32, s.flags as u32, s.args as u32, s.results as u32]);
        for a in b.sig_args(s).iter().chain(b.sig_results(s)) {
            self.out.extend([a.ty as u32 | (a.how as u32) << 8 | (a.align as u32) << 16 | (a.flags as u32) << 24, a.size]);
        }
    }
    /// Nothing for a body that is not finished.
    fn write(&mut self, b: &Body, align: u32, own: u32, same: &[u32]) -> Option<()> {
        self.out.clear();
        self.number.clear();
        self.out.extend([align, b.needs, b.slots.len() as u32]);
        self.signature(b, b.sigs.first()?);
        for s in &b.slots {
            let (Const::Bits(size), Const::Bits(align)) = (s.size, s.align) else { return None };
            self.wide(7, size);
            self.wide(8, align);
        }
        let mut n = 0;
        for i in &b.insts {
            self.number.push(n);
            match i.op {
                Op::Watch => {}
                Op::Same if i.a.0 < 1 << 30 => *self.number.last_mut().unwrap() = self.number[i.a.0 as usize],
                Op::Same => return None,
                _ => n += 1,
            }
        }
        for k in &b.blocks {
            self.out.extend([self.number.get(k.start as usize).copied().unwrap_or(n), k.params as u32, k.cold as u32, k.landing as u32]);
            for v in k.start..k.end {
                let i = &b.insts[v as usize];
                if matches!(i.op, Op::Watch | Op::Same) {
                    continue;
                }
                if i.op.typed() {
                    return None;
                }
                let f = b.fact(v);
                if f != form::Fact::default() {
                    // No operation has this number.
                    self.out.push(0xff | f.flags << 8);
                    self.wide(10, f.lo);
                    self.wide(11, f.hi);
                }
                self.out.push(i.op as u32 | (i.ty as u32) << 8 | (i.aux as u32) << 16);
                let [x, y, z] = i.op.operands();
                self.operand(b, own, same, i.a, x)?;
                if matches!(i.op, Op::Call | Op::Invoke) {
                    self.signature(b, b.sig(i));
                } else {
                    self.operand(b, own, same, i.b, y)?;
                }
                if i.op.has_list() {
                    let l = b.list(i.c);
                    let (mut at, mut fine) = (0, Some(()));
                    self.out.push(l.len() as u32);
                    b.list_operands(i, |k| {
                        self.out.extend_from_slice(&l[at..k]);
                        at = k + 1;
                        fine = fine.and_then(|()| self.operand(b, own, same, Ref(l[k]), true));
                    });
                    fine?;
                    self.out.extend_from_slice(&l[at..]);
                } else if z {
                    self.operand(b, own, same, Ref(i.c), true)?;
                } else {
                    self.out.push(i.c);
                }
            }
        }
        Some(())
    }
    fn hash(&self) -> u64 {
        self.out.iter().fold(self.out.len() as u64, |h, &w| (h ^ w as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29))
    }
}

fn rough(b: &Body) -> u64 {
    b.insts.iter().filter(|i| !matches!(i.op, Op::Watch | Op::Same)).fold(b.blocks.len() as u64, |h, i| (h ^ (i.op as u64 | (i.ty as u64) << 8 | (i.aux as u64) << 16)).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29))
}

pub struct One<'a> {
    pub sym: u32,
    pub align: u32,
    /// Nothing if it must stay as it is.
    pub body: Option<&'a Body>,
    /// A name that others can see is the one that stays, and among those the smallest, as in stock: backtraces show it.
    pub shown: bool,
    pub name: &'a str,
}
/// For each symbol the one that stands for it, itself for most. The result depends on nothing but the functions and their order.
pub fn same(all: &[One], symbols: usize) -> Vec<u32> {
    let mut same: Vec<u32> = (0..symbols as u32).collect();
    let (mut words, mut other) = (Words::default(), Words::default());
    // Most functions are the only one with their operations: those need no closer look.
    let rough: Vec<Option<u64>> = all.iter().map(|f| f.body.map(rough)).collect();
    let mut count: FxHashMap<u64, u32> = FxHashMap::default();
    rough.iter().flatten().for_each(|h| *count.entry(*h).or_default() += 1);
    let mut left: Vec<_> = (0..all.len()).filter(|&k| rough[k].is_some_and(|h| count[&h] > 1)).map(|k| (k, None)).collect();
    // Callers become the same once their callees are.
    loop {
        let mut classes: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
        let mut order = vec![];
        for (k, cached) in &mut left {
            let f = &all[*k];
            if cached.is_none() {
                *cached = words.write(f.body.unwrap(), f.align, f.sym, &same).map(|()| words.hash());
            }
            if let Some(h) = *cached {
                classes.entry(h).or_insert_with(|| {
                    order.push(h);
                    vec![]
                }).push(*k);
            }
        }
        let mut gone = vec![];
        let before = same.clone();
        for h in order {
            let mut c = std::mem::take(classes.get_mut(&h).unwrap());
            c.sort_by_key(|&k| (!all[k].shown, all[k].name));
            while c.len() > 1 {
                let first = c.remove(0);
                words.write(all[first].body.unwrap(), all[first].align, all[first].sym, &before);
                c.retain(|&k| {
                    other.write(all[k].body.unwrap(), all[k].align, all[k].sym, &before);
                    let equal = words.out == other.out;
                    if equal {
                        same[all[k].sym as usize] = all[first].sym;
                        gone.push(k);
                    }
                    !equal
                });
            }
        }
        if gone.is_empty() {
            return same;
        }
        // One that stood for others may have gone itself.
        for k in 0..same.len() {
            while same[same[k] as usize] != same[k] {
                same[k] = same[same[k] as usize];
            }
        }
        gone.sort_unstable();
        left.retain_mut(|(k, cached)| {
            if cached.is_none() || gone.binary_search(k).is_ok() {
                return false;
            }
            // Only references to a symbol with a new representative can change the words of a surviving body.
            if all[*k].body.unwrap().syms.iter().any(|s| matches!(s, Sym::Global(g) if before.get(*g as usize) != same.get(*g as usize))) {
                *cached = None;
            }
            true
        });
    }
}
