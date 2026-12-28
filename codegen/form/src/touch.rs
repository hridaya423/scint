//! Can two accesses to memory touch each other? Answers from what rustc knows about pointers. "No" is a promise, "yes" means not proved.
use crate::*;

/// Bytes `at + offset .. at + offset + size`; `size` 0 means unknown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Place {
    pub at: Ref,
    pub offset: i64,
    pub size: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Root {
    /// A slot, by its number.
    Slot(u32),
    /// What an allocator just returned.
    Fresh(u32),
    /// A parameter of the function that nothing else points to (rustc's `noalias`).
    Alone(u32),
    /// Any other parameter of the function.
    Param(u32),
    Sym(u32),
    /// Loaded, returned, joined or computed.
    Unknown(u32),
}

/// One scan of a body answers any number of questions about it. After a change, scan again.
#[derive(Default)]
pub struct Touch {
    root: Vec<Root>,
    /// The nearest pointer from which only constant offsets lead here, and their sum.
    near: Vec<(u32, i64)>,
    /// By slot, and by value for the others: may a copy of the address be somewhere that this scan does not follow?
    slot_out: Vec<bool>,
    out: Vec<bool>,
    slot_value: Vec<u32>,
}

impl Touch {
    pub fn of(b: &Body) -> Touch {
        let mut t = Touch::default();
        t.read(b);
        t
    }
    /// As `of`, in the memory of an earlier scan.
    pub fn read(&mut self, b: &Body) {
        let n = b.insts.len();
        self.root.clear();
        self.near.clear();
        self.out.clear();
        self.out.resize(n, false);
        self.slot_out.clear();
        self.slot_out.resize(b.slots.len(), false);
        self.slot_value.clear();
        self.slot_value.resize(b.slots.len(), u32::MAX);
        // The parameters of the first block are the function's, unless something jumps back to it.
        let mut own = b.blocks.first().map_or(0, |q| q.params as u32);
        for q in &b.blocks {
            b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| if to == 0 { own = 0 });
        }
        for (v, i) in b.insts.iter().enumerate() {
            let v = v as u32;
            let (mut root, mut near) = (Root::Unknown(v), (v, 0));
            match i.op {
                Op::SlotAddr => {
                    let first = &mut self.slot_value[i.c as usize];
                    if *first == u32::MAX {
                        *first = v;
                    }
                    (root, near) = (Root::Slot(i.c), (*first, 0));
                }
                Op::Param if v < own => root = if b.fact(v).flags & ALONE != 0 { Root::Alone(v) } else { Root::Param(v) },
                _ if b.fact(v).flags & FRESH != 0 => root = Root::Fresh(v),
                Op::Same if matches!(i.a.kind(), Kind::Value(_)) => (root, near) = self.value(i.a),
                Op::Offset => {
                    (root, _) = self.from(i.a, v);
                    if let (Kind::Value(a), Kind::Int(k)) = (i.a.kind(), i.b.kind()) {
                        let (w, o) = self.near[a as usize];
                        near = (w, o.wrapping_add((k as i64) << i.aux).wrapping_add(i.c as i32 as i64));
                    }
                }
                _ => {}
            }
            self.root.push(root);
            self.near.push(near);
            // Whatever is not known to leave the address alone may keep it.
            let [a, y, c] = i.op.operands();
            let (keep_a, keep_b) = match i.op {
                Op::Load | Op::Set | Op::Copy | Op::Offset | Op::Same | Op::Watch => (false, i.op == Op::Offset),
                Op::Store | Op::Rmw | Op::CmpXchg => (false, true),
                Op::Cmp if matches!(i.b.kind(), Kind::Int(_)) => (false, false),
                _ => (true, true),
            };
            if a && keep_a {
                self.keep(i.a);
            }
            if y && keep_b {
                self.keep(i.b);
            }
            if c {
                self.keep(Ref(i.c));
            }
            if i.op.has_list() {
                b.list_operands(i, |k| self.keep(Ref(b.list(i.c)[k])));
            }
        }
    }
    fn value(&self, r: Ref) -> (Root, (u32, i64)) {
        let Kind::Value(v) = r.kind() else { unreachable!() };
        (self.root[v as usize], self.near[v as usize])
    }
    fn from(&self, r: Ref, or: u32) -> (Root, u32) {
        match r.kind() {
            Kind::Value(v) => (self.root[v as usize], v),
            Kind::Sym(s) => (Root::Sym(s), or),
            _ => (Root::Unknown(or), or),
        }
    }
    fn keep(&mut self, r: Ref) {
        if let Kind::Value(v) = r.kind() {
            match self.root[v as usize] {
                Root::Slot(s) => self.slot_out[s as usize] = true,
                Root::Fresh(v) | Root::Alone(v) => self.out[v as usize] = true,
                _ => {}
            }
        }
    }
    /// For tests of the tests: forget where addresses went.
    pub fn forget(&mut self) {
        self.slot_out.fill(false);
        self.out.fill(false);
    }
    /// For tests of the tests: believe that every parameter is alone.
    pub fn trust(&mut self) {
        for r in &mut self.root {
            if let Root::Param(v) = *r {
                *r = Root::Alone(v);
            }
        }
    }

    /// The pointer that both offsets start from, if it is the same for `a` and `b`, and the two offsets from it.
    pub fn same_start(&self, a: Place, b: Place) -> Option<(Ref, i64, i64)> {
        match (a.at.kind(), b.at.kind()) {
            (Kind::Value(v), Kind::Value(w)) => {
                let ((p, x), (q, y)) = (self.near[v as usize], self.near[w as usize]);
                (p == q).then(|| (Ref::value(p), x.wrapping_add(a.offset), y.wrapping_add(b.offset)))
            }
            (Kind::Sym(s), Kind::Sym(t)) if s == t => Some((a.at, a.offset, b.offset)),
            _ => None,
        }
    }

    /// `false`: while the function runs, no byte belongs to both places if at least one of the two accesses writes.
    /// Both places are meant with the values of one moment, so this says nothing about two rounds of a loop.
    /// It says nothing about calls: a callee can reach everything that `escapes`.
    pub fn may(&self, a: Place, b: Place) -> bool {
        if let Some((_, x, y)) = self.same_start(a, b) {
            let apart = |x: i64, n: u64, y: i64| n != 0 && x as i128 + n as i128 <= y as i128;
            return !(apart(x, a.size, y) || apart(y, b.size, x));
        }
        let (p, q) = (self.from(a.at, u32::MAX).0, self.from(b.at, u32::MAX).0);
        p == q || !(self.apart(p, q) || self.apart(q, p))
    }
    /// Can memory behind `r` be reached by a pointer that this function does not see, such as one inside a callee?
    pub fn escapes(&self, r: Ref) -> bool {
        match self.from(r, u32::MAX).0 {
            Root::Slot(s) => self.slot_out[s as usize],
            Root::Fresh(v) | Root::Alone(v) => self.out[v as usize],
            _ => true,
        }
    }
    /// For two different roots, from the side of `p`.
    fn apart(&self, p: Root, q: Root) -> bool {
        match (p, q) {
            // Not there when the function began, and nobody else's.
            (Root::Slot(_) | Root::Fresh(_), Root::Slot(_) | Root::Fresh(_) | Root::Alone(_) | Root::Param(_) | Root::Sym(_)) => true,
            (Root::Alone(_), Root::Alone(_) | Root::Param(_) | Root::Sym(_)) => true,
            // Anything unknown can only be a copy of an address that got out.
            (Root::Slot(s), Root::Unknown(_)) => !self.slot_out[s as usize],
            (Root::Fresh(v) | Root::Alone(v), Root::Unknown(_)) => !self.out[v as usize],
            _ => false,
        }
    }
}

/// The places that an instruction reads or writes by itself, with whether it writes. Calls are not among them.
pub fn places(i: &Inst, mut f: impl FnMut(Place, bool)) {
    let size = |r: Ref| match r.kind() {
        Kind::Int(n) if n > 0 => n as u64,
        _ => 0,
    };
    let at = |at, offset, size| Place { at, offset, size };
    let n = i.ty.bytes() as u64;
    match i.op {
        Op::Load => f(at(i.a, i.c as i32 as i64, n), false),
        Op::Store => f(at(i.a, i.c as i32 as i64, n), true),
        Op::Copy => {
            f(at(i.a, 0, size(Ref(i.c))), true);
            f(at(i.b, 0, size(Ref(i.c))), false);
        }
        Op::Set => f(at(i.a, 0, size(Ref(i.c))), true),
        Op::Rmw | Op::CmpXchg => f(at(i.a, 0, n), true),
        _ => {}
    }
}
