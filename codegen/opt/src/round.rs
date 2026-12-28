//! `round`, `trunc`, `floor`, `ceil` and `rint` as plain operations, for loops that then do several numbers at once. Outside of those the
//! calls stay: one number at a time the library is as fast or faster.
//!
//! Below 2^23 (2^52) the sum with that number has no room for a fraction, so adding and subtracting it rounds to the nearest whole number,
//! ties to even; then at most one is added or taken. From there on every number is whole. Source: own derivation from IEEE 754.
//! All 2^32 values of f32 agree with the library.
use crate::pick::{know, put, tables};
use crate::tidy::{Out, plant};
use form::*;

const NONE: Ref = Ref::NONE;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Way {
    Near,
    Zero,
    Down,
    Up,
    Even,
}
impl Way {
    /// By the name of the library's function.
    pub fn of(name: &str) -> Option<Way> {
        Some(match name {
            "round" | "roundf" => Way::Near,
            "trunc" | "truncf" => Way::Zero,
            "floor" | "floorf" => Way::Down,
            "ceil" | "ceilf" => Way::Up,
            "rint" | "rintf" => Way::Even,
            _ => return None,
        })
    }
}

/// The way this instruction rounds, if it is such a call.
pub(crate) fn way(b: &Body, i: &Inst, data: &crate::data::Data) -> Option<Way> {
    let Kind::Sym(s) = i.a.kind() else { return None };
    (i.op == Op::Call && matches!(i.ty, Ty::F32 | Ty::F64) && b.list(i.c).len() == 1).then(|| data.rounding(b.syms[s as usize])).flatten()
}

/// Those calls in the blocks `within` as plain operations.
pub(crate) fn expand(b: &mut Body, out: &mut Body, within: &[bool], data: &crate::data::Data) {
    tables(b, out);
    let to: Vec<u32> = (0..b.blocks.len() as u32).collect();
    let mut map = vec![NONE; b.insts.len()];
    for (k, q) in b.blocks.iter().enumerate() {
        out.begin(q.cold != 0, false);
        out.blocks.last_mut().unwrap().landing = q.landing;
        for v in q.start..q.end {
            let i = &b.insts[v as usize];
            if let Some(w) = within[k].then(|| way(b, i, data)).flatten() {
                let x = crate::peek::new(&map, Ref(b.list(i.c)[0]));
                map[v as usize] = whole(&mut Out { body: out, place: b.place[v as usize] }, w, i.ty, x);
            } else {
                let r = put(b, v, &mut map, &to, out);
                know(out, r, b.fact_of.get(v as usize));
            }
        }
        out.end();
    }
    if !out.fact_of.is_empty() {
        out.fact_of.resize(out.insts.len(), 0);
    }
    std::mem::swap(b, out);
}

fn whole(o: &mut Out, w: Way, t: Ty, x: Ref) -> Ref {
    let small = t == Ty::F32;
    let n = if small { Ty::I32 } else { Ty::I64 };
    let number = |o: &mut Out, v: f64| o.body.constant(Const::Bits(if small { (v as f32).to_bits() as u64 } else { v.to_bits() }));
    let bits = |o: &mut Out, x: Ref| o.push(Op::Bits, n, 0, x, NONE, t as u32);
    let float = |o: &mut Out, x: Ref| o.push(Op::Bits, t, 0, x, NONE, n as u32);
    let top = if small { 1 << 31 } else { 1u64 << 63 };
    let (limit, zero, one, half) = (number(o, if small { 8388608.0 } else { 4503599627370496.0 }), number(o, 0.0), number(o, 1.0), number(o, 0.5));
    let all = bits(o, x);
    let (sign, rest) = (o.int(top, n.bytes()), o.int(top - 1, n.bytes()));
    let sign = o.push(Op::And, n, 0, all, sign, 0);
    let a = o.push(Op::And, n, 0, all, rest, 0);
    let a = float(o, a);
    let r = o.push(Op::FAdd, t, 0, a, limit, 0);
    let r = o.push(Op::FSub, t, 0, r, limit, 0);
    let signed = |o: &mut Out, r: Ref| {
        let r = bits(o, r);
        let r = o.push(Op::Or, n, 0, r, sign, 0);
        float(o, r)
    };
    // One if `x` is related so to `y`.
    let step = |o: &mut Out, c: Cond, x: Ref, y: Ref| {
        let c = o.push(Op::Cmp, t, c as u16, x, y, 0);
        o.push(Op::Select, t, 0, c, one, zero.0)
    };
    let r = match w {
        Way::Near => {
            let left = o.push(Op::FSub, t, 0, a, r, 0);
            let k = step(o, if plant(94) { Cond::OGt } else { Cond::OGe }, left, half);
            o.push(Op::FAdd, t, 0, r, k, 0)
        }
        Way::Zero => {
            let k = step(o, Cond::OGt, r, a);
            o.push(Op::FSub, t, 0, r, k, 0)
        }
        Way::Down | Way::Up => {
            let q = signed(o, r);
            let down = w == Way::Down;
            let k = step(o, if down { Cond::OGt } else { Cond::OLt }, q, x);
            o.push(if down { Op::FSub } else { Op::FAdd }, t, 0, q, k, 0)
        }
        Way::Even => r,
    };
    let r = if plant(95) { r } else { signed(o, r) };
    let c = o.push(Op::Cmp, t, Cond::OLt as u16, a, limit, 0);
    o.push(Op::Select, t, 0, c, r, x.0)
}
