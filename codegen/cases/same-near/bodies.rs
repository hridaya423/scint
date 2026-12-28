// Random bodies beside a copy that differs in one thing: `same` puts equal ones together and keeps the others apart, callers included.
#![feature(rustc_private)]
#![allow(dead_code)]
extern crate rustc_data_structures;
extern crate rustc_driver;
#[path = "same.rs"]
mod same;
use form::*;
use random::Rng;
use same::One;

const KINDS: [&str; 16] = ["constant", "wide constant", "callee", "itself", "slot size", "slot alignment", "function alignment", "location", "fact", "argument flag", "argument place", "signature flag", "memory", "needs", "edge", "cold"];

fn pick(r: &mut Rng, all: Vec<usize>) -> Option<usize> {
    if all.is_empty() { None } else { Some(all[r.next(all.len())]) }
}
fn calls(b: &Body) -> Vec<usize> {
    (0..b.insts.len()).filter(|&k| matches!(b.insts[k].op, Op::Call | Op::Invoke)).collect()
}
/// A signature that is used: the body's own, or that of a call, which then gets one for itself.
fn signature(r: &mut Rng, b: &mut Body) -> usize {
    let Some(k) = pick(r, calls(b)).filter(|_| r.next(3) > 0) else { return 0 };
    let s = *b.sig(&b.insts[k]);
    let first = b.args.len() as u32;
    b.args.extend_from_within(s.first as usize..s.first as usize + s.args as usize + s.results as usize);
    b.sigs.push(Sig { first, ..s });
    b.insts[k].b = Ref::int(b.sigs.len() as i64 - 1).unwrap();
    b.sigs.len() - 1
}
/// Changes one thing; false if this body has nothing of the kind.
fn change(r: &mut Rng, kind: &str, b: &mut Body, align: &mut u32, own: u32) -> bool {
    let live = |b: &Body| (0..b.insts.len()).filter(|&k| b.insts[k].op != Op::Watch).collect::<Vec<_>>();
    match kind {
        "constant" => {
            let Some(k) = pick(r, live(b).into_iter().filter(|&k| b.insts[k].op.operands()[1] && matches!(b.insts[k].b.kind(), Kind::Int(_))).collect()) else { return false };
            let Kind::Int(v) = b.insts[k].b.kind() else { unreachable!() };
            b.insts[k].b = Ref::int(v as i64 + [1, -1, 256, 1 << 20][r.next(4)]).unwrap();
        }
        "wide constant" => {
            let Some(k) = pick(r, live(b).into_iter().filter(|&k| b.insts[k].op == Op::Copy).collect()) else { return false };
            let Kind::Const(c) = Ref(b.insts[k].c).kind() else { return false };
            let Const::Bits(v) = b.consts[c as usize] else { return false };
            b.insts[k].c = b.constant(Const::Bits(v ^ 1 << r.next(64))).0;
        }
        "callee" | "itself" => {
            let Some(k) = pick(r, calls(b)) else { return false };
            b.insts[k].a = b.sym(Sym::Global(if kind == "itself" { own as u64 } else { 100 + r.next(50) as u64 }));
        }
        "slot size" | "slot alignment" => {
            let k = r.next(b.slots.len());
            let s = &mut b.slots[k];
            let c = if kind == "slot size" { &mut s.size } else { &mut s.align };
            let Const::Bits(v) = *c else { return false };
            *c = Const::Bits(v << (1 + r.next(3)));
        }
        "function alignment" => *align <<= 1,
        "location" => {
            let Some(k) = pick(r, calls(b).into_iter().filter(|&k| b.insts[k].op == Op::Call).collect()) else { return false };
            let s = b.sym(Sym::Global(160 + r.next(20) as u64));
            let at = b.insts[k].c as usize + 1;
            b.lists[at] = s.0;
        }
        "fact" => {
            let Some(k) = pick(r, live(b)) else { return false };
            let mut f = b.fact(k as u32);
            match r.next(3) {
                0 => f.flags ^= [RANGE, NOT_NULL, ALONE, FRESH, INSIDE][r.next(5)],
                1 => f.lo ^= 1 << r.next(64),
                _ => f.hi ^= 1 << r.next(64),
            }
            b.know(k as u32, f);
        }
        "argument flag" | "argument place" => {
            let s = signature(r, b);
            let s = b.sigs[s];
            if s.args == 0 {
                return false;
            }
            let a = &mut b.args[s.first as usize + r.next(s.args as usize)];
            match r.next(3) {
                _ if kind == "argument flag" => a.flags ^= [READ_ONLY, NOT_KEPT, KEPT_TO_READ][r.next(3)],
                0 => a.how = How::Stack,
                1 => a.align += 1,
                _ => a.size += 8,
            }
        }
        "signature flag" => {
            let s = signature(r, b);
            b.sigs[s].flags ^= [NO_UNWIND, NO_RETURN][r.next(2)];
        }
        "memory" => {
            let Some(k) = pick(r, live(b).into_iter().filter(|&k| matches!(b.insts[k].op, Op::Load | Op::Store | Op::Copy | Op::Set)).collect()) else { return false };
            if r.next(2) == 0 && matches!(b.insts[k].op, Op::Load | Op::Store) { b.insts[k].c += 1 } else { b.insts[k].aux ^= [Mem::VOLATILE, 1 << Mem::ALIGN][r.next(2)] }
        }
        "needs" => b.needs ^= 1 << r.next(8),
        "edge" => {
            let Some(k) = pick(r, live(b).into_iter().filter(|&k| b.insts[k].op == Op::Branch).collect()) else { return false };
            let i = b.insts[k];
            let mut at = vec![];
            b.list_blocks(&i, |k| at.push(k));
            let at = i.c as usize + 1 + at[r.next(at.len())];
            b.lists[at] ^= 1;
        }
        "cold" => {
            let k = r.next(b.blocks.len());
            b.blocks[k].cold ^= 1;
        }
        _ => unreachable!(),
    }
    true
}
/// The same function written down differently.
fn disguise(r: &mut Rng, b: &mut Body) {
    let n = b.syms.len() as u32;
    b.syms.reverse();
    let turn = |x: &mut u32| {
        if let Kind::Sym(s) = Ref(*x).kind() && Ref(*x) != Ref::NONE {
            *x = Ref::sym(n - 1 - s).0
        }
    };
    for k in 0..b.insts.len() {
        let i = b.insts[k];
        let o = i.op.operands();
        if o[0] { turn(&mut b.insts[k].a.0) }
        if o[1] && !matches!(i.op, Op::Call | Op::Invoke) { turn(&mut b.insts[k].b.0) }
        if o[2] { turn(&mut b.insts[k].c) }
        if i.op.has_list() {
            let mut at = vec![];
            b.list_operands(&i, |k| at.push(k));
            at.into_iter().for_each(|w| turn(&mut b.lists[i.c as usize + 1 + w]));
        }
        if i.op == Op::Watch { b.insts[k].c = r.next(50) as u32 }
    }
    b.place.iter_mut().for_each(|p| *p += 7);
    b.facts.push(Fact { lo: 1, hi: 2, flags: RANGE });
}
fn caller(to: u32) -> Body {
    let mut b = Body::default();
    let a = Arg { ty: Ty::I64, how: How::Plain, align: 0, flags: 0, size: 0 };
    let s = b.add_sig(Conv::Rust, 0, &[a], &[a]);
    b.begin(false, false);
    let p = b.push(Inst { op: Op::Param, ty: Ty::I64, aux: 0, a: Ref::NONE, b: Ref::NONE, c: 0 }, 1);
    let (f, l) = (b.sym(Sym::Global(to as u64)), b.add_list(&[p.0]));
    let v = b.push(Inst { op: Op::Call, ty: Ty::I64, aux: 0, a: f, b: s, c: l }, 1);
    let l = b.add_list(&[v.0]);
    b.push(Inst { op: Op::Return, ty: Ty::None, aux: 0, a: Ref::NONE, b: Ref::NONE, c: l }, 1);
    b.end();
    b
}
fn main() {
    let mut a = std::env::args().skip(1).map(|x| x.parse::<u64>().unwrap());
    let (seed, count) = (a.next().unwrap(), a.next().unwrap());
    let (mut tried, mut bad) = ([0; KINDS.len()], [0; KINDS.len()]);
    let mut apart = 0;
    for n in 0..count {
        let mut r = Rng((seed + n).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let k = n as usize % KINDS.len();
        let mut b = Body::default();
        let size = 20 + r.next(100);
        random::body(&mut r, size, false, &mut b);
        let (mut copy, mut other, mut align) = (b.clone(), b.clone(), 16);
        if !change(&mut r, KINDS[k], &mut other, &mut align, 202) {
            continue;
        }
        disguise(&mut r, &mut copy);
        tried[k] += 1;
        let ups = [200, 201, 202].map(caller);
        let one = |sym, align, body, name| One { sym, align, body: Some(body), shown: false, name };
        let all = [one(200, 16, &b, "a"), one(201, 16, &copy, "b"), one(202, align, &other, "c"), one(203, 16, &ups[0], "d"), one(204, 16, &ups[1], "e"), one(205, 16, &ups[2], "f")];
        let s = same::same(&all, 210);
        apart += (s[201] != 200 || s[204] != 203) as u32;
        bad[k] += (s[202] != 202 || s[205] != 205) as u32;
    }
    for (k, name) in KINDS.iter().enumerate() {
        println!("{name}: {} pairs, {} wrongly shared", tried[k], bad[k]);
    }
    println!("equal ones not shared: {apart}");
    std::process::exit((bad.iter().any(|b| *b > 0) || apart > 0 || tried.iter().any(|t| *t == 0)) as i32);
}
