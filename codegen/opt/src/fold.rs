//! What one instruction is worth when its operands are known: constants, identities, and shapes that rustc's traits produce.
//! Source: arithmetic. Everything here holds for the values as FORM.md defines them.
use crate::tidy::{Out, known, low, plant};
use form::*;

const NONE: Ref = Ref::NONE;

pub fn def(b: &Body, r: Ref) -> Option<&Inst> {
    match r.kind() {
        Kind::Value(v) if r != NONE => Some(&b.insts[v as usize]),
        _ => None,
    }
}
fn signed(v: u64, bytes: u32) -> i64 {
    let s = 64 - 8 * bytes.min(8);
    (v << s) as i64 >> s
}
/// The bits that can be set in the value; those above its type's width are 0.
pub fn bits(b: &Body, r: Ref, ty: Ty, deep: u32) -> u64 {
    let n = ty.bytes().min(8);
    let all = low(n);
    if let Some(v) = known(b, r) {
        return v & all;
    }
    let Some(i) = def(b, r) else { return all };
    if deep == 0 {
        return all;
    }
    let of = |r: Ref, ty: Ty| bits(b, r, ty, deep - 1);
    let below = |n: u32| if n >= 64 { u64::MAX } else { (1 << n) - 1 };
    let upto = |v: u64| below(64 - v.leading_zeros());
    let by = known(b, i.b).map(|k| k & 0xff).filter(|k| *k < 8 * n as u64);
    let m = match i.op {
        Op::Cmp => 1,
        Op::Second if ty == Ty::I8 && def(b, i.a).is_some_and(|m| matches!(m.op, Op::AddO | Op::SubO | Op::MulO | Op::AddC | Op::SubB | Op::CmpXchg)) => 1,
        Op::ZExt => of(i.a, i.from()),
        Op::And => of(i.a, ty) & of(i.b, ty),
        Op::Or | Op::Xor => of(i.a, ty) | of(i.b, ty),
        Op::Select => of(i.b, ty) | of(Ref(i.c), ty),
        Op::Trunc => of(i.a, i.from()),
        Op::LShr => match by {
            Some(k) => of(i.a, ty) >> k,
            _ => upto(of(i.a, ty)),
        },
        Op::Shl => match by {
            Some(k) => of(i.a, ty) << k,
            _ => all,
        },
        Op::Clz | Op::Ctz | Op::Pop => upto(8 * n as u64),
        Op::Tops => if def(b, i.a).is_some_and(|v| v.ty == Ty::V128) { 0xffff } else { all },
        _ => {
            let Kind::Value(v) = r.kind() else { return all };
            let f = b.fact(v);
            if f.flags & RANGE != 0 && f.lo <= f.hi { upto(f.hi) } else { all }
        }
    };
    m & all
}
/// How many low bits of the value can be set.
pub fn width(b: &Body, r: Ref, ty: Ty, deep: u32) -> u32 {
    64 - bits(b, r, ty, deep).leading_zeros()
}
/// A value that is 0 or 1.
pub fn bit(b: &Body, r: Ref) -> bool {
    width(b, r, Ty::I8, 4) <= 1
}

pub fn compare(c: Cond, x: u64, y: u64, bytes: u32) -> bool {
    let (u, v) = (x & low(bytes), y & low(bytes));
    let (s, t) = (signed(x, bytes), signed(y, bytes));
    match c {
        Cond::Eq => u == v,
        Cond::Ne => u != v,
        Cond::ULt => u < v,
        Cond::ULe => u <= v,
        Cond::UGt => u > v,
        Cond::UGe => u >= v,
        Cond::SLt => s < t,
        Cond::SLe => s <= t,
        Cond::SGt => s > t,
        _ => s >= t,
    }
}
fn zeros(b: &Body, r: Ref) -> bool {
    def(b, r).is_some_and(|d| matches!(d.op, Op::Join | Op::Splat) && known(b, d.a) == Some(0) && (d.op == Op::Splat || known(b, d.b) == Some(0)))
}
/// Two halves that were loaded side by side just now are one load. Not from a slot: it may just have been written by halves, and then
/// the processor waits.
fn group(b: &Body, i: &Inst) -> Option<Inst> {
    const FAR: usize = 8;
    let (Kind::Value(l), Kind::Value(h)) = (i.a.kind(), i.b.kind()) else { return None };
    let first = l.min(h) as usize;
    let (x, y) = (b.insts[l as usize], b.insts[h as usize]);
    let same = (x.op, y.op, x.ty, y.ty) == (Op::Load, Op::Load, Ty::I64, Ty::I64) && x.a == y.a && y.c == x.c.wrapping_add(8);
    let plain = (x.aux | y.aux) & (Mem::ORDER | Mem::VOLATILE) == 0;
    if !same || !plain || first + FAR < b.insts.len() || first < b.blocks.last()?.start as usize || def(b, x.a).is_some_and(|d| d.op == Op::SlotAddr) {
        return None;
    }
    let quiet = b.insts[first..].iter().all(|j| !j.op.acts() || plant(75));
    quiet.then(|| Inst { aux: x.aux & !(Mem::CONSTANT & !y.aux), ..x })
}
fn float(bits: u64, ty: Ty) -> f64 {
    if ty == Ty::F32 { f32::from_bits(bits as u32) as f64 } else { f64::from_bits(bits) }
}
/// The whole number `x` of `bytes` bytes as a float, rounded once.
fn number_bits(x: u64, bytes: u32, sign: bool, ty: Ty) -> u64 {
    match (ty, sign) {
        (Ty::F32, true) if plant(150) => (signed(x, bytes) as f64 as f32).to_bits() as u64,
        (Ty::F32, true) => (signed(x, bytes) as f32).to_bits() as u64,
        (Ty::F32, false) => ((x & low(bytes)) as f32).to_bits() as u64,
        (_, true) => (signed(x, bytes) as f64).to_bits(),
        _ => ((x & low(bytes)) as f64).to_bits(),
    }
}
fn compare_floats(c: Cond, x: f64, y: f64) -> bool {
    let nan = x.is_nan() || y.is_nan();
    match c {
        Cond::OEq => x == y,
        Cond::ONe => !nan && x != y,
        Cond::OLt => x < y,
        Cond::OLe => x <= y,
        Cond::OGt => x > y,
        Cond::OGe => x >= y,
        Cond::Ord => !nan,
        Cond::UEq => nan || x == y,
        Cond::UNe => x != y,
        Cond::FULt => nan || x < y,
        Cond::FULe => nan || x <= y,
        Cond::FUGt => nan || x > y,
        Cond::FUGe => nan || x >= y,
        _ => nan,
    }
}
/// The condition with its sides exchanged, and the one that holds when this one does not. Only of integers.
pub fn swapped(c: Cond) -> Cond {
    match c {
        Cond::ULt => Cond::UGt,
        Cond::ULe => Cond::UGe,
        Cond::UGt => Cond::ULt,
        Cond::UGe => Cond::ULe,
        Cond::SLt => Cond::SGt,
        Cond::SLe => Cond::SGe,
        Cond::SGt => Cond::SLt,
        Cond::SGe => Cond::SLe,
        c => c,
    }
}
fn unsigned(c: Cond) -> Cond {
    match c {
        Cond::SLt => Cond::ULt,
        Cond::SLe => Cond::ULe,
        Cond::SGt => Cond::UGt,
        Cond::SGe => Cond::UGe,
        c => c,
    }
}
pub fn not(c: Cond) -> Cond {
    match c {
        Cond::Eq => Cond::Ne,
        Cond::Ne => Cond::Eq,
        Cond::ULt => Cond::UGe,
        Cond::ULe => Cond::UGt,
        Cond::UGt => Cond::ULe,
        Cond::UGe => Cond::ULt,
        Cond::SLt => Cond::SGe,
        Cond::SLe => Cond::SGt,
        Cond::SGt => Cond::SLe,
        _ => Cond::SLt,
    }
}

/// Two values that are compared, and whether as signed numbers (`None`: only for being the same).
pub struct Pair3 {
    pub a: Ref,
    pub b: Ref,
    ty: Ty,
    signed: Option<bool>,
}
impl Pair3 {
    pub fn signed(&self) -> bool {
        self.signed.is_some()
    }
}
/// What the I8 `r` is if `a` is less than, equal to and greater than `b`, for a value that depends on nothing else: `a.cmp(&b)`, its
/// reverse, tests of it, and the same written by hand.
pub fn order(b: &Body, r: Ref, p: &mut Option<Pair3>, deep: u32) -> Option<[u64; 3]> {
    if let Some(v) = known(b, r) {
        return Some([v & 0xff; 3]);
    }
    let &i = def(b, r)?;
    if deep == 0 {
        return None;
    }
    let of = |r: Ref, p: &mut Option<Pair3>| order(b, r, p, deep - 1);
    let each = |f: &dyn Fn(usize) -> u64| Some([0, 1, 2].map(f));
    match i.op {
        Op::Cmp if !i.ty.is_float() => {
            let c = Cond::ALL[i.aux as usize];
            if i.ty == Ty::I8
                && let Some(y) = known(b, i.b)
                && def(b, i.a).is_some_and(|d| matches!(d.op, Op::Select | Op::Cmp))
            {
                let x = of(i.a, p)?;
                return each(&|k| compare(c, x[k], y, 1) as u64);
            }
            let signed = match c {
                Cond::Eq | Cond::Ne => None,
                Cond::SLt | Cond::SLe | Cond::SGt | Cond::SGe => Some(true),
                _ => Some(false),
            };
            let q = p.get_or_insert(Pair3 { a: i.a, b: i.b, ty: i.ty, signed });
            let turned = (q.a, q.b) == (i.b, i.a);
            if q.ty != i.ty || !turned && (q.a, q.b) != (i.a, i.b) || signed.is_some() && q.signed.is_some() && signed != q.signed && !plant(101) {
                return None;
            }
            q.signed = q.signed.or(signed);
            // The outcome as a number beside 0; unsigned conditions see 0, 1, 2 beside 1.
            each(&|k| compare(c, if turned && !plant(100) { 2 - k as u64 } else { k as u64 }, 1, 8) as u64)
        }
        Op::Select if i.ty == Ty::I8 => {
            let (c, x, y) = (of(i.a, p)?, of(i.b, p)?, of(Ref(i.c), p)?);
            each(&|k| if c[k] != 0 { x[k] } else { y[k] })
        }
        Op::And | Op::Or | Op::Xor if i.ty == Ty::I8 => {
            let (x, y) = (of(i.a, p)?, of(i.b, p)?);
            each(&|k| match i.op { Op::And => x[k] & y[k], Op::Or => x[k] | y[k], _ => x[k] ^ y[k] })
        }
        _ => None,
    }
}
/// The one comparison that is true for these outcomes.
pub fn one_of(p: &Pair3, is: [bool; 3]) -> Option<Inst> {
    let signed = p.signed == Some(true);
    let c = match is {
        [true, false, false] => if signed { Cond::SLt } else { Cond::ULt },
        [true, true, false] => if signed { Cond::SLe } else { Cond::ULe },
        [false, false, true] => if signed { Cond::SGt } else { Cond::UGt },
        [false, true, true] => if signed { Cond::SGe } else { Cond::UGe },
        [false, true, false] => Cond::Eq,
        [true, false, true] => if plant(25) { Cond::Eq } else { Cond::Ne },
        _ => return None,
    };
    (p.signed.is_some() || matches!(c, Cond::Eq | Cond::Ne)).then_some(Inst { op: Op::Cmp, ty: p.ty, aux: c as u16, a: p.a, b: p.b, c: 0 })
}
/// A value made of several comparisons of one pair becomes one comparison, or -1, 0 and 1 in the shape that is known.
fn ordered(o: &mut Out, i: &Inst) -> Option<Fold> {
    let simple = |r: Ref| def(o.body, r).is_some_and(|d| d.op == Op::Cmp);
    let inner = |r: Ref| known(o.body, r).is_some() || def(o.body, r).is_some_and(|d| matches!(d.op, Op::Cmp | Op::Select));
    let made = i.op == Op::Select && simple(i.a) && known(o.body, i.b) == Some(u64::MAX) && simple(Ref(i.c));
    if !inner(i.a) || !inner(i.b) || i.op == Op::Select && !inner(Ref(i.c)) {
        return None;
    }
    // The instruction itself is not in the body yet.
    let mut p = None;
    let (b, k) = (&*o.body, [0, 1, 2]);
    let (x, y) = (order(b, i.a, &mut p, 4)?, order(b, i.b, &mut p, 4)?);
    let v = match i.op {
        Op::Cmp => k.map(|k| compare(Cond::ALL[i.aux as usize], x[k], y[k], 1) as u64),
        Op::Select => {
            let z = order(b, Ref(i.c), &mut p, 4)?;
            k.map(|k| if x[k] != 0 { y[k] } else { z[k] })
        }
        Op::And => k.map(|k| x[k] & y[k]),
        Op::Or => k.map(|k| x[k] | y[k]),
        _ => k.map(|k| x[k] ^ y[k]),
    };
    let p = p?;
    if v[0] == v[1] && v[1] == v[2] {
        return Some(Fold::Same(o.int(v[0], 1)));
    }
    if v.iter().all(|&x| x <= 1) {
        return one_of(&p, v.map(|x| x == 1)).map(Fold::Keep);
    }
    let first = match v {
        _ if made => return None,
        [0xff, 0, 1] => [true, false, false],
        [1, 0, 0xff] => [false, false, true],
        _ => return None,
    };
    let (less, other) = (one_of(&p, first)?, one_of(&p, [true, false, true])?);
    let less = o.body.push(less, o.place);
    let other = o.body.push(other, o.place);
    Some(Fold::Keep(Inst { op: Op::Select, ty: Ty::I8, aux: 0, a: less, b: Ref::int(-1).unwrap(), c: other.0 }))
}

/// An address that is certainly not null: a slot, one that is promised, or one inside the object at such an address.
pub fn there(b: &Body, r: Ref) -> bool {
    let mut r = r;
    for _ in 0..6 {
        let (Some(d), Kind::Value(v)) = (def(b, r), r.kind()) else { return false };
        let f = b.fact(v).flags;
        if d.op == Op::SlotAddr || f & NOT_NULL != 0 {
            return true;
        }
        if d.op != Op::Offset || f & crate::real::INSIDE == 0 {
            return false;
        }
        r = d.a;
    }
    false
}
/// `x` if `r` is the distance to the end of `x` elements of `size` bytes, which is how a slice iterator tells its length.
fn elements(b: &Body, r: Ref, size: u64) -> Option<Ref> {
    let ends = |r: Ref| def(b, r).filter(|d| d.op == Op::Bits && d.from() == Ty::Ptr).map(|d| d.a);
    let d = def(b, r).filter(|d| d.op == Op::Sub)?;
    let (end, start) = (ends(d.a)?, ends(d.b)?);
    let says = |r: Ref| matches!(r.kind(), Kind::Value(v) if b.fact(v).flags & crate::real::AHEAD != 0 || plant(123));
    let &e = def(b, end).filter(|e| e.op == Op::Offset && e.a == start && e.c == 0 && says(end))?;
    if 1 << e.aux == size {
        return Some(e.b);
    }
    let &m = def(b, e.b).filter(|m| e.aux == 0 && m.ty == Ty::I64 && says(e.b))?;
    let by = known(b, m.b)?;
    (m.op == Op::Mul && by == size || m.op == Op::Shl && 1 << (by & 63) == size).then_some(m.a)
}
/// The greatest number that the value can be, seen as unsigned.
pub fn most(b: &Body, r: Ref, ty: Ty, deep: u32) -> u64 {
    let w = width(b, r, ty, deep);
    let all = if w >= 64 { u64::MAX } else { (1 << w) - 1 };
    let Some(i) = def(b, r) else { return known(b, r).map_or(all, |v| v & low(ty.bytes())) };
    if deep == 0 {
        return all;
    }
    let of = |r: Ref| most(b, r, ty, deep - 1);
    let y = known(b, i.b).map(|y| y & low(ty.bytes()));
    let top = match (i.op, y) {
        (Op::URem, Some(m)) if m > 0 => of(i.a).min(if plant(102) { m - 2 } else { m - 1 }),
        (Op::UDiv, Some(m)) if m > 0 => of(i.a) / m,
        (Op::And, _) => of(i.a).min(of(i.b)),
        (Op::Select, _) => of(i.b).max(of(Ref(i.c))),
        (Op::ZExt, _) => most(b, i.a, i.from(), deep - 1),
        _ => return known(b, r).unwrap_or(all),
    };
    top.min(all)
}

/// `x << c | x >> (bits - c)` is a rotation, and so with `+` and `^`, because the two pieces share no bit.
fn turned(b: &Body, i: &Inst) -> Option<(Op, Ref, u64)> {
    let (&d, &e) = (def(b, i.a)?, def(b, i.b)?);
    let (l, r) = match (d.op, e.op) {
        (Op::Shl, Op::LShr) => (d, e),
        (Op::LShr, Op::Shl) => (e, d),
        _ => return None,
    };
    let (x, y) = (known(b, l.b)? & 0xff, known(b, r.b)? & 0xff);
    let all = i.ty.bytes() as u64 * 8;
    let whole = x + y == all || crate::tidy::plant(43) && x + y == all + 1;
    (l.a == r.a && (l.ty, r.ty) == (i.ty, i.ty) && x > 0 && y > 0 && whole).then_some((Op::RotL, l.a, x))
}

/// `x - y` of 64 bits, if both are known distances from one value. Such sums wrap, so this holds for any distance.
fn apart(b: &Body, x: Ref, y: Ref) -> Option<u64> {
    let from = |mut r: Ref| {
        let mut at = 0u64;
        for _ in 0..8 {
            let Some(d) = def(b, r) else { break };
            let step = match d.op {
                Op::Bits if d.from().bytes() == 8 => 0,
                Op::Offset => match known(b, d.b) {
                    Some(n) => (n << d.aux).wrapping_add(d.c as i32 as u64),
                    None => break,
                },
                Op::Add if d.ty == Ty::I64 => match known(b, d.b) {
                    Some(n) => n,
                    None => break,
                },
                _ => break,
            };
            at = at.wrapping_add(step);
            r = d.a;
        }
        (r, at)
    };
    // Most differences are of two unrelated values, and one look says so.
    let far = |r: Ref| def(b, r).is_some_and(|d| matches!(d.op, Op::Bits | Op::Offset | Op::Add));
    if !far(x) && !far(y) {
        return None;
    }
    let (p, q) = (from(x), from(y));
    (p.0 == q.0 || crate::tidy::plant(24)).then(|| p.1.wrapping_sub(q.1))
}

pub(crate) fn two(op: Op, x: u64, y: u64, bytes: u32) -> Option<u64> {
    let bits = bytes as u64 * 8;
    let (u, v) = (x & low(bytes), y & low(bytes));
    let (s, t) = (signed(x, bytes), signed(y, bytes));
    Some(match op {
        Op::Add => u.wrapping_add(v),
        Op::Sub => u.wrapping_sub(v),
        Op::Mul => u.wrapping_mul(v),
        Op::And => u & v,
        Op::Or => u | v,
        Op::Xor => u ^ v,
        // Undefined cases stay for the machine, which never meets them.
        Op::UDiv if v != 0 => u / v,
        Op::URem if v != 0 => u % v,
        Op::SDiv if t != 0 && t != -1 => (s / t) as u64,
        Op::SRem if t != 0 && t != -1 => (s % t) as u64,
        Op::Shl if y < bits => u << y,
        Op::LShr if y < bits => u >> y,
        Op::AShr if y < bits => (s >> y) as u64,
        _ => return None,
    })
}

/// `second` is what the instruction's second result becomes, if the first is folded.
pub enum Fold {
    Same(Ref),
    Pair(Ref, Ref),
    /// The instruction, perhaps with better operands.
    Keep(Inst),
}

/// Simplifies `i`, whose operands are already those of the new body. May add instructions in front.
pub fn fold(o: &mut Out, mut i: Inst) -> Fold {
    let n = i.ty.bytes();
    let k = |o: &Out, r: Ref| if r == NONE { None } else { known(o.body, r) };
    use Fold::*;
    match i.op {
        Op::Add | Op::Mul | Op::And | Op::Or | Op::Xor | Op::Sub | Op::UDiv | Op::SDiv | Op::URem | Op::SRem | Op::Shl | Op::LShr | Op::AShr if i.ty.is_int() => {
            let shift = matches!(i.op, Op::Shl | Op::LShr | Op::AShr);
            if matches!(i.op, Op::Add | Op::Mul | Op::And | Op::Or | Op::Xor) && k(o, i.a).is_some() {
                (i.a, i.b) = (i.b, i.a);
            }
            if let (Some(x), Some(y)) = (k(o, i.a), k(o, i.b))
                && let Some(v) = two(i.op, x, if shift { y & 0xff } else { y }, n)
            {
                return Same(o.int(v, n));
            }
            if i.a == i.b && !shift {
                match i.op {
                    Op::Sub | Op::Xor => return Same(o.int(0, n)),
                    Op::And | Op::Or => return Same(i.a),
                    _ => {}
                }
            }
            if i.op == Op::Sub && i.ty == Ty::I64 && let Some(d) = apart(o.body, i.a, i.b) {
                return Same(o.int(d, 8));
            }
            if matches!(i.op, Op::Or | Op::Add | Op::Xor) && let Some((op, x, by)) = turned(o.body, &i) {
                return Keep(Inst { op, ty: i.ty, aux: 0, a: x, b: o.int(by, 8), c: 0 });
            }
            if i.ty == Ty::I8 && matches!(i.op, Op::And | Op::Or | Op::Xor) && let Some(f) = ordered(o, &i) {
                return f;
            }
            let Some(y) = k(o, i.b) else { return Keep(i) };
            let y = if shift { y & 0xff } else { y & low(n) };
            if i.op == Op::Sub {
                (i.op, i.b) = (Op::Add, o.int(y.wrapping_neg(), n));
                return fold(o, i);
            }
            if let (Op::UDiv, m, _) | (Op::LShr, _, m) = (i.op, y, 1 << (y & 63))
                && i.ty == Ty::I64
                && let Some(x) = elements(o.body, i.a, m)
            {
                return Same(x);
            }
            match (i.op, y) {
                (Op::Add | Op::Or | Op::Xor | Op::Shl | Op::LShr | Op::AShr, 0) | (Op::Mul | Op::UDiv | Op::SDiv, 1) => return Same(i.a),
                (Op::Mul | Op::And, 0) | (Op::URem, 1) => return Same(o.int(0, n)),
                (Op::And, m) if m == low(n) => return Same(i.a),
                (Op::Or, m) if m == low(n) => return Same(o.int(m, n)),
                (Op::Mul, m) if m.is_power_of_two() => {
                    (i.op, i.b) = (Op::Shl, o.int(m.trailing_zeros() as u64, 8));
                    return fold(o, i);
                }
                (Op::UDiv, m) if m.is_power_of_two() => {
                    (i.op, i.b) = (Op::LShr, o.int(m.trailing_zeros() as u64, 8));
                    return fold(o, i);
                }
                (Op::URem, m) if m.is_power_of_two() => {
                    (i.op, i.b) = (Op::And, o.int(m - 1, n));
                    return fold(o, i);
                }
                (Op::Xor, 1) if i.ty == Ty::I8 && let Some(&d) = def(o.body, i.a) && d.op == Op::Cmp && !d.ty.is_float() => {
                    return Keep(Inst { aux: not(Cond::ALL[d.aux as usize]) as u16, ..d });
                }
                (Op::And, m) => {
                    let x = bits(o.body, i.a, i.ty, 4);
                    if x & !m == 0 || plant(116) && x & !m == 1 {
                        return Same(i.a);
                    }
                    if x & m == 0 {
                        return Same(o.int(0, n));
                    }
                }
                _ => {}
            }
            // (x op c) op d
            if let Some(&d) = def(o.body, i.a)
                && d.op == i.op
                && d.ty == i.ty
                && let Some(x) = k(o, d.b)
            {
                let v = match i.op {
                    Op::Add | Op::Mul | Op::And | Op::Or | Op::Xor => two(i.op, x, y, n),
                    Op::Shl | Op::LShr if (x & 0xff) + y < n as u64 * 8 => Some((x & 0xff) + y),
                    Op::Shl | Op::LShr if x & 0xff < n as u64 * 8 && y < n as u64 * 8 => return Same(o.int(0, n)),
                    _ => None,
                };
                if let Some(v) = v {
                    (i.a, i.b) = (d.a, o.int(v, if shift { 8 } else { n }));
                    return fold(o, i);
                }
            }
            Keep(i)
        }
        Op::AddO | Op::SubO | Op::MulO if i.ty.is_int() => {
            if i.op != Op::SubO && k(o, i.a).is_some() {
                (i.a, i.b) = (i.b, i.a);
            }
            let zero = Ref::int(0).unwrap();
            let Some(y) = k(o, i.b) else { return Keep(i) };
            if let Some(x) = k(o, i.a) {
                let (x, y) = if i.aux & 1 != 0 { (signed(x, n) as i128, signed(y, n) as i128) } else { ((x & low(n)) as i128, (y & low(n)) as i128) };
                let v = match i.op {
                    Op::AddO => x + y,
                    Op::SubO => x - y,
                    _ => match x.checked_mul(y) {
                        Some(v) => v,
                        None => return Keep(i),
                    },
                };
                let fits = if i.aux & 1 != 0 { v == signed(v as u64, n) as i128 } else { v == (v as u64 & low(n)) as i128 };
                return Pair(o.int(v as u64, n), Ref::int(!fits as i64).unwrap());
            }
            match (i.op, y & low(n)) {
                (Op::AddO | Op::SubO, 0) => Pair(i.a, zero),
                (Op::MulO, 1) if n > 1 || i.aux & 1 == 0 => Pair(i.a, zero),
                (Op::MulO, 0) => Pair(o.int(0, n), zero),
                _ => Keep(i),
            }
        }
        Op::Offset => {
            if let Some(x) = k(o, i.b) {
                let sum = (x << i.aux).wrapping_add(i.c as i32 as u64);
                if sum as i64 == sum as i32 as i64 {
                    (i.b, i.aux, i.c) = (Ref::int(0).unwrap(), 0, sum as u32);
                    if sum == 0 && matches!(i.a.kind(), Kind::Value(_)) {
                        return Same(i.a);
                    }
                }
            }
            if let Some(&d) = def(o.body, i.b) {
                // The amounts wrap at 64 bits on both ways.
                if d.op == Op::Add && d.ty == Ty::I64 && let Some(x) = k(o, d.b) {
                    let sum = (x << i.aux).wrapping_add(i.c as i32 as u64);
                    if sum as i64 == sum as i32 as i64 {
                        (i.b, i.c) = (d.a, sum as u32);
                        return fold(o, i);
                    }
                }
                if d.op == Op::Shl && d.ty == Ty::I64 && let Some(x) = k(o, d.b) && x + i.aux as u64 <= 3 {
                    (i.b, i.aux) = (d.a, i.aux + x as u16);
                    return fold(o, i);
                }
            }
            if let Some(&d) = def(o.body, i.a)
                && d.op == Op::Offset
                && let Some(c) = (d.c as i32).checked_add(i.c as i32)
            {
                if k(o, d.b) == Some(0) {
                    (i.a, i.c) = (d.a, c as u32);
                    return fold(o, i);
                }
                if k(o, i.b) == Some(0) {
                    return fold(o, Inst { c: c as u32, ..d });
                }
            }
            Keep(i)
        }
        Op::Cmp if matches!(i.ty, Ty::F32 | Ty::F64) => match (k(o, i.a), k(o, i.b)) {
            (Some(x), Some(y)) => Same(Ref::int(compare_floats(Cond::ALL[i.aux as usize], float(x, i.ty), float(y, i.ty)) as i64).unwrap()),
            _ => Keep(i),
        },
        Op::FAdd | Op::FSub | Op::FMul | Op::FDiv if matches!(i.ty, Ty::F32 | Ty::F64) => {
            let (x, y) = (k(o, i.a).map(|x| float(x, i.ty)), k(o, i.b).map(|y| float(y, i.ty)));
            if let (Some(x), Some(y)) = (x, y) {
                let of = |x: f64, y: f64| match i.op {
                    Op::FAdd => x + y,
                    Op::FSub => x - y,
                    Op::FMul => x * y,
                    _ => x / y,
                };
                // f64 has more than twice the bits of f32, so rounding twice gives what rounding once does.
                let r = of(x, y);
                // Which NaN comes out is the processor's choice.
                return match r.is_nan() {
                    true => Keep(i),
                    false if i.ty == Ty::F32 => Same(o.int((r as f32).to_bits() as u64, 4)),
                    false => Same(o.int(r.to_bits(), 8)),
                };
            }
            let nothing = |x: Option<f64>, n: f64| x.is_some_and(|x| x.to_bits() == n.to_bits() && !plant(73) || plant(73) && x == n);
            match i.op {
                Op::FMul if nothing(y, 1.0) => Same(i.a),
                Op::FMul if nothing(x, 1.0) => Same(i.b),
                Op::FDiv if nothing(y, 1.0) => Same(i.a),
                Op::FAdd if nothing(y, -0.0) => Same(i.a),
                Op::FAdd if nothing(x, -0.0) => Same(i.b),
                Op::FSub if nothing(y, 0.0) => Same(i.a),
                _ => Keep(i),
            }
        }
        Op::Cmp if !i.ty.is_float() && i.ty.bytes() <= 8 => {
            let truth = |v: bool| Same(Ref::int(v as i64).unwrap());
            let mut c = Cond::ALL[i.aux as usize];
            if k(o, i.a).is_some() {
                (i.a, i.b, c) = (i.b, i.a, swapped(c));
                i.aux = c as u16;
            }
            if i.a == i.b {
                return truth(compare(c, 0, 0, n));
            }
            // The number of an address: the address itself is compared, so no copy of it is needed.
            if i.ty == Ty::I64
                && let Some(p) = def(o.body, i.a).filter(|d| d.op == Op::Bits && d.from() == Ty::Ptr).map(|d| d.a)
            {
                let q = if k(o, i.b) == Some(0) { Some(i.b) } else { def(o.body, i.b).filter(|d| d.op == Op::Bits && d.from() == Ty::Ptr).map(|d| d.a) };
                if let Some(q) = q {
                    return fold(o, Inst { ty: Ty::Ptr, a: p, b: q, aux: c as u16, ..i });
                }
            }
            if i.ty == Ty::Ptr && matches!(c, Cond::Eq | Cond::Ne) {
                // The address some bytes behind another one is the same only if they are none.
                for (p, q) in [(i.a, i.b), (i.b, i.a)] {
                    if let Some(&d) = def(o.body, p) && d.op == Op::Offset && d.a == q {
                        if k(o, d.b) == Some(0) {
                            return truth((d.c == 0) == (c == Cond::Eq));
                        }
                        // A step inside an object does not overflow, so only no elements are no bytes.
                        let whole = matches!(p.kind(), Kind::Value(v) if o.body.fact(v).flags & crate::real::INSIDE != 0) || plant(124);
                        if (d.aux == 0 || whole) && d.c == 0 {
                            return fold(o, Inst { ty: Ty::I64, a: d.b, b: Ref::int(0).unwrap(), ..i });
                        }
                    }
                }
                if let (Some(&d), Some(&e)) = (def(o.body, i.a), def(o.body, i.b))
                    && (d.op, d.a, d.aux) == (Op::Offset, e.a, e.aux)
                    && e.op == Op::Offset
                    && let (Kind::Value(v), Kind::Value(w)) = (i.a.kind(), i.b.kind())
                    && (d.aux == 0 || o.body.fact(v).flags & o.body.fact(w).flags & crate::real::INSIDE != 0)
                {
                    if d.c == e.c {
                        return fold(o, Inst { ty: Ty::I64, a: d.b, b: e.b, ..i });
                    }
                    // The end of a slice asked of the counter: its step is mostly there already.
                    let far = d.c as i32 as i64 - e.c as i32 as i64;
                    let counts = |r: Ref| def(o.body, r).is_some_and(|p| p.op == Op::Param);
                    if far & ((1 << d.aux) - 1) == 0 && known(o.body, d.b).is_none() && known(o.body, e.b).is_none() {
                        let far = if plant(127) { -(far >> d.aux) } else { far >> d.aux };
                        let (x, y, far) = if counts(d.b) { (d.b, e.b, far) } else { (e.b, d.b, -far) };
                        if counts(x) {
                            let far = o.int(far as u64, 8);
                            let x = o.push(Op::Add, Ty::I64, 0, x, far, 0);
                            return fold(o, Inst { ty: Ty::I64, a: x, b: y, ..i });
                        }
                    }
                }
            }
            if matches!(c, Cond::Eq | Cond::Ne) && n == 8 && let Some(d) = apart(o.body, i.a, i.b) {
                return truth((d == 0) == (c == Cond::Eq));
            }
            let Some(y) = k(o, i.b) else {
                // A remainder is less than what it was divided by.
                for (x, y, c) in [(i.a, i.b, c), (i.b, i.a, swapped(c))] {
                    if def(o.body, x).is_some_and(|d| d.op == Op::URem && d.b == y) {
                        match c {
                            Cond::ULt | Cond::ULe | Cond::Ne => return truth(true),
                            Cond::UGt | Cond::UGe | Cond::Eq => return truth(false),
                            _ => {}
                        }
                    }
                }
                // Both made longer the same way.
                if let (Some(&d), Some(&e)) = (def(o.body, i.a), def(o.body, i.b)) && d.op == e.op && d.c == e.c && matches!(d.op, Op::ZExt | Op::SExt) {
                    if d.op == Op::ZExt && !plant(103) {
                        (c, i.aux) = (unsigned(c), unsigned(c) as u16);
                    }
                    let same = matches!(c, Cond::Eq | Cond::Ne);
                    if same || (d.op == Op::SExt) == matches!(c, Cond::SLt | Cond::SLe | Cond::SGt | Cond::SGe) || plant(103) {
                        return fold(o, Inst { ty: d.from(), a: d.a, b: e.a, ..i });
                    }
                }
                return Keep(i);
            };
            if let Some(x) = k(o, i.a) {
                return truth(compare(c, x, y, n));
            }
            let y = y & low(n);
            match (c, y) {
                (Cond::ULt, 0) => return truth(false),
                (Cond::UGe, 0) => return truth(true),
                (Cond::UGt, 0) => (c, i.aux) = (Cond::Ne, Cond::Ne as u16),
                (Cond::ULe, 0) | (Cond::ULt, 1) => (c, i.aux, i.b) = (Cond::Eq, Cond::Eq as u16, Ref::int(0).unwrap()),
                (Cond::UGe, 1) => (c, i.aux, i.b) = (Cond::Ne, Cond::Ne as u16, Ref::int(0).unwrap()),
                (Cond::ULe, m) if m == low(n) => return truth(true),
                (Cond::UGt, m) if m == low(n) => return truth(false),
                _ => {}
            }
            let y = if c == Cond::Eq || c == Cond::Ne { k(o, i.b).unwrap() & low(n) } else { y };
            let Some(&d) = def(o.body, i.a) else { return Keep(i) };
            if i.ty == Ty::Ptr {
                if y == 0 && matches!(c, Cond::Eq | Cond::Ne) && there(o.body, i.a) {
                    return truth(c == Cond::Ne);
                }
                return Keep(i);
            }
            // Widened numbers are not negative.
            if d.op == Op::ZExt && y <= low(n) / 2 && c as u16 > Cond::UGe as u16 {
                c = unsigned(c);
                i.aux = c as u16;
            }
            if i.ty == Ty::I8
                && matches!(d.op, Op::Select | Op::Cmp)
                && let Some(f) = ordered(o, &i)
            {
                return f;
            }
            let w = width(o.body, i.a, i.ty, 4);
            if w < 64 && y >> w != 0 {
                // Everything the value can be is smaller, as long as its top bit is clear.
                match c {
                    Cond::Eq | Cond::UGt | Cond::UGe => return truth(false),
                    Cond::Ne | Cond::ULt | Cond::ULe => return truth(true),
                    _ => {}
                }
            }
            if matches!(d.op, Op::URem | Op::UDiv | Op::And | Op::ZExt | Op::Select) {
                let top = most(o.body, i.a, i.ty, 4);
                match c {
                    Cond::Eq | Cond::UGe if y > top => return truth(false),
                    Cond::Ne | Cond::ULt if y > top => return truth(true),
                    Cond::UGt if y >= top => return truth(false),
                    Cond::ULe if y >= top => return truth(true),
                    _ => {}
                }
            }
            if matches!(c, Cond::Eq | Cond::Ne) {
                if w <= 1 {
                    // A truth value compared with 0 or 1.
                    let same = (c == Cond::Eq) == (y == 1);
                    let v = if i.ty == Ty::I8 {
                        i.a
                    } else if d.op == Op::ZExt && d.from() == Ty::I8 {
                        d.a
                    } else {
                        o.push(Op::Trunc, Ty::I8, 0, i.a, NONE, i.ty as u32)
                    };
                    return if same { Same(v) } else { fold(o, Inst { op: Op::Xor, ty: Ty::I8, aux: 0, a: v, b: Ref::int(1).unwrap(), c: 0 }) };
                }
                if d.op == Op::Add && let Some(x) = k(o, d.b) {
                    (i.a, i.b) = (d.a, o.int(y.wrapping_sub(x), n));
                    return fold(o, i);
                }
                // Two numbers without a difference are the same.
                if matches!(d.op, Op::Sub | Op::Xor) && d.ty == i.ty && y == plant(161) as u64 && k(o, d.a).is_none() && k(o, d.b).is_none() {
                    (i.a, i.b) = (d.a, d.b);
                    return fold(o, i);
                }
            }
            if d.op == Op::Select
                && let (Some(p), Some(q)) = (k(o, d.b), k(o, Ref(d.c)))
            {
                let (p, q) = (compare(c, p, y, n), compare(c, q, y, n));
                return match (p, q) {
                    _ if p == q => truth(p),
                    (true, _) if bit(o.body, d.a) => Same(d.a),
                    (false, _) if bit(o.body, d.a) => fold(o, Inst { op: Op::Xor, ty: Ty::I8, aux: 0, a: d.a, b: Ref::int(1).unwrap(), c: 0 }),
                    _ => Keep(i),
                };
            }
            if d.op == Op::ZExt && c as u16 <= Cond::UGe as u16 && y <= low(d.from().bytes()) {
                (i.ty, i.a, i.b) = (d.from(), d.a, o.int(y, d.from().bytes()));
                return fold(o, i);
            }
            Keep(i)
        }
        Op::Select => {
            let c = Ref(i.c);
            if let Some(x) = k(o, i.a) {
                return Same(if x & 0xff != 0 { i.b } else { c });
            }
            if i.b == c {
                return Same(c);
            }
            if i.ty == Ty::I8 && let Some(f) = ordered(o, &i) {
                return f;
            }
            if i.ty.is_int() && bit(o.body, i.a) {
                let (x, y) = (k(o, i.b).map(|v| v & low(n)), k(o, c).map(|v| v & low(n)));
                let v = match (x, y) {
                    (Some(1), Some(0)) => i.a,
                    (Some(0), Some(1)) => match fold(o, Inst { op: Op::Xor, ty: Ty::I8, aux: 0, a: i.a, b: Ref::int(1).unwrap(), c: 0 }) {
                        Same(r) => r,
                        Keep(i) => o.body.push(i, o.place),
                        Pair(r, _) => r,
                    },
                    _ => return Keep(i),
                };
                return if i.ty == Ty::I8 { Same(v) } else { Keep(Inst { op: Op::ZExt, ty: i.ty, aux: 0, a: v, b: NONE, c: Ty::I8 as u32 }) };
            }
            Keep(i)
        }
        Op::ZExt | Op::SExt | Op::Trunc => {
            let from = i.from();
            if let Some(x) = k(o, i.a) {
                let v = if i.op == Op::SExt { signed(x, from.bytes()) as u64 } else { x & low(from.bytes()) };
                return Same(o.int(v, n));
            }
            let Some(&d) = def(o.body, i.a) else { return Keep(i) };
            match (i.op, d.op) {
                (Op::Trunc, Op::Trunc) | (Op::ZExt, Op::ZExt) | (Op::SExt, Op::SExt) => {
                    (i.a, i.c) = (d.a, d.c);
                    fold(o, i)
                }
                (Op::SExt, Op::ZExt) => {
                    (i.op, i.a, i.c) = (Op::ZExt, d.a, d.c);
                    fold(o, i)
                }
                (Op::Trunc, Op::ZExt | Op::SExt) => {
                    let inner = d.from().bytes();
                    if inner == n {
                        return Same(d.a);
                    }
                    (i.op, i.a, i.c) = (if inner < n { d.op } else { Op::Trunc }, d.a, d.c);
                    fold(o, i)
                }
                (Op::Trunc, Op::And) if k(o, d.b).is_some_and(|m| m & low(n) == low(n)) => {
                    i.a = d.a;
                    fold(o, i)
                }
                // Whoever loads a byte makes it long anyway.
                (Op::ZExt, Op::And) if let Some(m) = k(o, d.b) => {
                    let x = match fold(o, Inst { a: d.a, ..i }) {
                        Same(r) | Pair(r, _) => r,
                        Keep(i) => o.body.push(i, o.place),
                    };
                    let m = o.int(m & low(from.bytes()), n);
                    fold(o, Inst { op: Op::And, ty: i.ty, aux: 0, a: x, b: m, c: 0 })
                }
                (Op::ZExt, Op::Trunc) if width(o.body, d.a, d.from(), 4) <= from.bytes() * 8 => {
                    let big = d.from().bytes();
                    if big == n {
                        return Same(d.a);
                    }
                    (i.op, i.a, i.c) = (if big < n { Op::ZExt } else { Op::Trunc }, d.a, d.c);
                    fold(o, i)
                }
                _ => Keep(i),
            }
        }
        Op::IToF if matches!(i.ty, Ty::F32 | Ty::F64) => {
            let from = i.from().bytes();
            match k(o, i.a) {
                Some(x) if from <= 8 => Same(o.int(number_bits(x, from, i.aux == 1 || plant(149), i.ty), n)),
                _ => Keep(i),
            }
        }
        Op::Bits => {
            if let Some(d) = def(o.body, i.a) && d.op == Op::Bits {
                let (from, a) = (d.from(), d.a);
                if from == i.ty && matches!(a.kind(), Kind::Value(_)) {
                    return Same(a);
                }
                (i.a, i.c) = (a, from as u32);
            }
            Keep(i)
        }
        #[cfg(target_arch = "aarch64")]
        Op::Vec if i.ty == Ty::V128 => {
            let Some(by) = def(o.body, i.b).filter(|d| d.op == Op::Splat) else { return Keep(i) };
            let Some(amount) = known(o.body, by.a) else { return Keep(i) };
            let (width, immediate) = match vector::LIST[i.aux as usize].name {
                "lshl8" => (1, "psllb"), "lshr8" => (1, "psrlb"), "lsar8" => (1, "psrab"),
                "lshl16" => (2, "psllw"), "lshr16" => (2, "psrlw"), "lsar16" => (2, "psraw"),
                "lshl32" => (4, "pslld"), "lshr32" => (4, "psrld"), "lsar32" => (4, "psrad"),
                "lshl64" => (8, "psllq"), "lshr64" => (8, "psrlq"), "lsar64" => (8, "psraq"),
                _ => return Keep(i),
            };
            if by.from().bytes() != width || amount > 255 {
                return Keep(i);
            }
            if amount == 0 { return Same(i.a); }
            Keep(Inst { aux: vector::number(immediate), b: i.a, c: amount as u32, ..i })
        }
        Op::Join => match group(o.body, &i) {
            Some(l) => Same(o.push(Op::Load, Ty::V128, l.aux, l.a, NONE, l.c)),
            None => Keep(i),
        },
        // The top bit of a byte says whether it is below 0.
        Op::Tops => match def(o.body, i.a) {
            Some(d) if d.op == Op::LaneCmp && d.aux == Cond::SGt as u16 && d.c == Ty::I8 as u32 && (zeros(o.body, d.a) || plant(74)) => Keep(Inst { a: d.b, ..i }),
            _ => Keep(i),
        },
        Op::Half => match def(o.body, i.a) {
            Some(d) if d.op == Op::Join => Same(if i.aux == 0 { d.a } else { d.b }),
            _ => Keep(i),
        },
        _ => Keep(i),
    }
}

/// `x << 2 | y` without common bits is a sum, which the processor computes together with the shift. The last step of all: every other pass
/// reads more out of an `or`. Returns how many there were.
pub fn sums(b: &mut Body) -> usize {
    let mut n = 0;
    for v in 0..b.insts.len() {
        let i = b.insts[v];
        if i.op != Op::Or || !matches!(i.ty, Ty::I32 | Ty::I64) || known(b, i.b).is_some() {
            continue;
        }
        let short = |r: Ref| def(b, r).is_some_and(|d| d.op == Op::Shl && known(b, d.b).is_some_and(|k| (1..=3).contains(&k)));
        if (short(i.a) || short(i.b)) && (bits(b, i.a, i.ty, 5) & bits(b, i.b, i.ty, 5) == 0 || plant(118)) {
            b.insts[v].op = Op::Add;
            n += 1;
        }
    }
    n
}
