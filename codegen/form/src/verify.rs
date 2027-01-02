//! Says what is wrong with a body. For tests and debug builds.
use crate::*;

/// As `verify`, and nothing may still depend on a type: what the machine code is made from.
pub fn verify_final(b: &Body) -> Result<(), String> {
    verify(b)?;
    if b.is_template() {
        return Err("a table still asks about a type parameter".into());
    }
    match b.insts.iter().position(|i| i.op.typed() || i.op == Op::Same) {
        Some(v) => Err(format!("v{v} ({}) must be gone by now", b.insts[v].op.name())),
        None => Ok(()),
    }
}

/// Checks tables, lists, block structure and that every value is defined before it is used on every path.
pub fn verify(b: &Body) -> Result<(), String> {
    let n = b.insts.len();
    if b.place.len() != n || !b.fact_of.is_empty() && b.fact_of.len() != n {
        return Err("a table beside the instructions has another length".into());
    }
    if b.fact_of.iter().any(|&f| f as usize >= b.facts.len()) {
        return Err("a fact that is not in the table".into());
    }
    if b.blocks.is_empty() {
        return Err("no blocks".into());
    }
    let mut at = 0;
    let mut block_of = vec![0u32; n];
    for (k, q) in b.blocks.iter().enumerate() {
        if q.start != at || q.end <= q.start || q.end as usize > n {
            return Err(format!("block {k} does not follow the one before it, or is empty"));
        }
        at = q.end;
        for v in q.start..q.end {
            block_of[v as usize] = k as u32;
            let i = &b.insts[v as usize];
            if i.op.ends_block() != (v + 1 == q.end) {
                return Err(format!("v{v}: block {k} must end with exactly one jump, return or the like"));
            }
            if (i.op == Op::Param) != (v < q.start + q.params as u32) {
                return Err(format!("v{v}: parameters must stand first and be counted"));
            }
        }
    }
    if at as usize != n {
        return Err("instructions outside all blocks".into());
    }
    if b.blocks[0].landing != 0 {
        return Err("the first block cannot catch".into());
    }
    if b.blocks.iter().any(|q| q.landing > crate::HANDLER) {
        return Err("no such kind of landing block".into());
    }
    for s in &b.sigs {
        if s.first as usize + s.args as usize + s.results as usize > b.args.len() || s.results > 2 || (b.sig_results(s).iter().map(|a| a.ty.words()).sum::<usize>() > 2
            && !(cfg!(target_arch = "aarch64") && b.sig_results(s)[0].flags & crate::ARM_FLOAT_PAIR != 0)) {
            return Err("a damaged signature".into());
        }
    }
    let first = &b.blocks[0];
    let own = b.sigs.first().ok_or("the function has no signature")?;
    if first.params != own.args || b.sig_args(own).iter().zip(&b.insts).any(|(a, i)| a.ty != i.ty) {
        return Err("the first block does not take the function's arguments".into());
    }
    let dom = dominators(b)?;
    for v in 0..n as u32 {
        let i = &b.insts[v as usize];
        let k = block_of[v as usize];
        let bad = |s: String| Err(format!("v{v} ({}) in block {k}: {s}", i.op.name()));
        let see = |r: Ref| -> Result<Ty, String> {
            if r == Ref::NONE && i.op == Op::Watch {
                return Ok(Ty::None);
            }
            match r.kind() {
                Kind::Int(_) => Ok(Ty::None),
                Kind::Const(c) if (c as usize) < b.consts.len() => Ok(Ty::None),
                Kind::Sym(s) if (s as usize) < b.syms.len() => Ok(Ty::Ptr),
                Kind::Value(d) if (d as usize) < n => {
                    let from = block_of[d as usize];
                    let fine = d < v && (from == k || dom[k as usize] == u32::MAX || dominates(&dom, from, k));
                    if b.insts[d as usize].result() == Ty::None {
                        return Err(format!("v{d} has no value"));
                    }
                    if fine { Ok(b.insts[d as usize].result()) } else { Err(format!("v{d} is not defined on every path to here")) }
                }
                _ => Err(format!("operand {:#x} names nothing", r.0)),
            }
        };
        let used = i.op.operands();
        let mut types = [Ty::None; 3];
        for (x, r) in [i.a, i.b, Ref(i.c)].into_iter().enumerate() {
            if used[x] {
                match see(r) {
                    Ok(t) => types[x] = t,
                    Err(s) => return bad(s),
                }
            }
        }
        // A constant takes the type that the instruction asks for.
        let fits = |have: Ty, want: Ty| have == Ty::None && !matches!(want, Ty::V128 | Ty::V256) || have == want;
        match i.op {
            Op::Add | Op::Sub | Op::Mul | Op::UDiv | Op::SDiv | Op::URem | Op::SRem | Op::And | Op::Or | Op::Xor
            | Op::FAdd | Op::FSub | Op::FMul | Op::FDiv | Op::AddC | Op::SubB | Op::AddO | Op::SubO | Op::MulO | Op::MulWide | Op::DivRem
                if !fits(types[0], i.ty) || !fits(types[1], i.ty) =>
            {
                return bad("operands of another type".into());
            }
            Op::Clz | Op::Ctz | Op::Pop | Op::Swap | Op::RotL | Op::RotR if !i.ty.is_int() || !fits(types[0], i.ty) => return bad("wants an integer of its type".into()),
            Op::Join if i.ty == Ty::V256 && b.needs & vector::Needs::Avx2.bit() == 0 => return bad("32 bytes in a function without AVX2".into()),
            Op::Join if !match i.ty { Ty::V128 => fits(types[0], Ty::I64) && fits(types[1], Ty::I64), Ty::V256 => types[..2] == [Ty::V128; 2], _ => false } => return bad("makes a vector of two halves".into()),
            Op::Half if i.ty != Ty::I64 || i.aux > 1 || types[0] != Ty::V128 => return bad("takes a half of a vector".into()),
            Op::Tops if i.ty != Ty::I32 || !matches!(types[0], Ty::V128 | Ty::V256) => return bad("takes the top bits of a vector".into()),
            Op::Vec => {
                let Some(x) = vector::LIST.get(i.aux as usize) else { return bad("no such vector instruction".into()) };
                let made = match x.shape {
                    vector::Shape::Test(_) => i.ty == Ty::I32,
                    vector::Shape::Take | vector::Shape::Shrink => i.ty == Ty::V128,
                    vector::Shape::Put | vector::Shape::Cross => i.ty == Ty::V256,
                    _ => matches!(i.ty, Ty::V128 | Ty::V256),
                };
                let (one, two) = x.operands(i.ty, i.c);
                if !made || x.is_neon() && i.ty != Ty::V128 || types[0] != one || (if two == Ty::None { i.a != i.b } else { types[1] != two }) {
                    return bad(format!("{} with other types", x.name));
                }
                if x.number && i.c > x.max_immediate() || !x.number && i.c != 0 && i.ty != Ty::I32 || x.name.starts_with("cmpp") && i.c > 7 || x.name.starts_with("round") && i.c & 7 > 3 || x.name == "shufpd" && i.ty == Ty::V256 && !matches!(i.c, 0 | 5 | 10 | 15) {
                    return bad(format!("{} with the number {}", x.name, i.c));
                }
                let bits = x.bits(i.ty, i.c);
                if b.needs & bits != bits {
                    return bad(format!("{} in a function that does not need it", x.name));
                }
            }
            _ if i.ty == Ty::V256 && b.needs & vector::Needs::Avx.bit() == 0 => return bad("32 bytes in a function without AVX".into()),
            Op::Splat | Op::LaneCmp => {
                let Some(&lane) = Ty::ALL.get(i.c as usize) else { return bad("no such type".into()) };
                if !matches!(i.ty, Ty::V128 | Ty::V256) || !matches!(lane, Ty::I8 | Ty::I16 | Ty::I32 | Ty::I64) {
                    return bad("wants lanes of 1, 2, 4 or 8 bytes".into());
                }
                if i.op == Op::Splat && !fits(types[0], lane) || i.op == Op::LaneCmp && types[..2] != [i.ty; 2] {
                    return bad("operands of another type".into());
                }
                if i.op == Op::LaneCmp && lane == Ty::I64 && i.ty != Ty::V256 {
                    return bad("SSE2 compares no lanes of 8 bytes".into());
                }
                if i.op == Op::LaneCmp && i.aux != Cond::Eq as u16 && i.aux != Cond::SGt as u16 {
                    return bad("no such condition for lanes".into());
                }
            }
            Op::Sqrt if !i.ty.is_float() || !fits(types[0], i.ty) => return bad("wants a float of its type".into()),
            Op::Live | Op::Dead if i.c as usize >= b.slots.len() => return bad("no such slot".into()),
            Op::Shl | Op::LShr | Op::AShr if !fits(types[0], i.ty) => return bad("operand of another type".into()),
            Op::Cmp if i.aux as usize >= Cond::ALL.len() || (i.aux > Cond::SGe as u16) != i.ty.is_float() || i.ty == Ty::None => {
                return bad("no such condition for this type".into());
            }
            Op::Cmp if !fits(types[0], i.ty) || !fits(types[1], i.ty) => return bad("operands of another type".into()),
            op if op.converts() => {
                let Some(&from) = Ty::ALL.get(i.c as usize) else { return bad("no such type".into()) };
                let (x, y) = (from.bytes(), i.ty.bytes());
                let right = match op {
                    Op::ZExt | Op::SExt => from.is_int() && i.ty.is_int() && x < y,
                    Op::Trunc => from.is_int() && i.ty.is_int() && x > y,
                    Op::FExt => (from, i.ty) == (Ty::F32, Ty::F64),
                    Op::FTrunc => (from, i.ty) == (Ty::F64, Ty::F32),
                    Op::IToF => from.is_int() && i.ty.is_float(),
                    Op::FToI => from.is_float() && i.ty.is_int(),
                    _ => x == y && x > 0,
                };
                if !right || !fits(types[0], from) {
                    return bad(format!("cannot go from {}", from.name()));
                }
            }
            Op::FNeg if !fits(types[0], i.ty) || !i.ty.is_float() => return bad("wants a float".into()),
            Op::Switch if !i.ty.is_int() || !fits(types[0], i.ty) => return bad("wants an integer of its type".into()),
            Op::Offset if i.aux > 3 || i.ty != Ty::Ptr => return bad("the scale is 0 to 3, the result a pointer".into()),
            Op::Store if i.ty == Ty::None || !fits(types[1], i.ty) => return bad("stores another type".into()),
            Op::Load if i.ty == Ty::None => return bad("loads nothing".into()),
            Op::Branch | Op::Select if !fits(types[0], Ty::I8) => return bad("the condition is no truth value".into()),
            Op::Select if !fits(types[1], i.ty) || !fits(types[2], i.ty) => return bad("operands of another type".into()),
            Op::Load | Op::Store | Op::Offset if types[0] != Ty::Ptr => return bad("the address is no pointer".into()),
            Op::Copy if types[0] != Ty::Ptr || types[1] != Ty::Ptr => return bad("copies between no pointers".into()),
            op if op.typed() && i.c as usize >= b.types.len() => return bad("no such type".into()),
            Op::Move if types[0] != Ty::Ptr || types[1] != Ty::Ptr => return bad("moves between no pointers".into()),
            Op::TagOf | Op::SetTag | Op::DropVal if types[0] != Ty::Ptr => return bad("the address is no pointer".into()),
            Op::SlotAddr if i.c as usize >= b.slots.len() || i.ty != Ty::Ptr => return bad("no such slot".into()),
            Op::VaList if own.flags & VARIADIC == 0 || i.ty != Ty::Ptr => return bad("no variadic argument list".into()),
            Op::Invoke if i.aux > 2 || i.ty != Ty::None => return bad("at most two results, and they belong to the next block".into()),
            Op::ThreadAddr if !matches!(i.a.kind(), Kind::Sym(_)) => return bad("wants a symbol".into()),
            Op::ThreadAddr if !matches!(i.aux, 0 | TLS_INITIAL_EXEC) => return bad("unknown TLS model".into()),
            Op::Set if types[0] != Ty::Ptr => return bad("the address is no pointer".into()),
            Op::Load | Op::Store if i.aux & Mem::ORDER > order::SEQ_CST => return bad("no such ordering".into()),
            Op::Load if matches!(i.aux & Mem::ORDER, order::RELEASE | order::ACQ_REL) => return bad("a load cannot release".into()),
            Op::Store if matches!(i.aux & Mem::ORDER, order::ACQUIRE | order::ACQ_REL) => return bad("a store cannot acquire".into()),
            Op::Rmw | Op::CmpXchg | Op::Fence if !(1..=5).contains(&(i.aux & 7)) => return bad("no such ordering".into()),
            Op::Rmw | Op::CmpXchg if types[0] != Ty::Ptr => return bad("the address is no pointer".into()),
            Op::Rmw if !fits(types[1], i.ty) || (i.aux >> Atomic::CHANGE) as usize >= Change::ALL.len() => return bad("operand of another type, or no such change".into()),
            Op::CmpXchg if !fits(types[1], i.ty) || !fits(types[2], i.ty) => return bad("operands of another type".into()),
            Op::CmpXchg if !matches!(i.aux >> Atomic::FAILURE & 7, order::RELAXED | order::ACQUIRE | order::SEQ_CST) => return bad("no such ordering after a failure".into()),
            Op::Watch if i.aux > 1 => return bad("neither value nor address".into()),
            Op::Second => {
                if v == 0 || i.a != Ref::value(v - 1) || !b.insts[v as usize - 1].op.has_second() {
                    return bad("must directly follow an instruction with two results".into());
                }
            }
            _ => {}
        }
        if i.op.has_list() {
            check_list(b, i).or_else(|s| bad(s))?;
            let l = b.list(i.c);
            let mut wrong = None;
            let own = || b.sigs.first().ok_or("the function has no signature".to_string());
            let of = |x: &[u32], want: &[Arg]| {
                let have = |(&r, a): (&u32, &Arg)| see(Ref(r)).is_ok_and(|t| fits(t, a.ty));
                if x.len() == want.len() && x.iter().zip(want).all(have) { Ok(()) } else { Err("does not fit the signature".to_string()) }
            };
            match i.op {
                Op::Return => own().and_then(|s| of(l, b.sig_results(s))).or_else(|s| bad(s))?,
                Op::Call | Op::Invoke => {
                    let Some(s) = matches!(i.b.kind(), Kind::Int(k) if (k as usize) < b.sigs.len()).then(|| b.sig(i)) else { return bad("no such signature".into()) };
                    let (args, res) = (if i.op == Op::Call { l } else { &l[1..1 + l[0] as usize] }, b.sig_results(s));
                    of(args, b.sig_args(s)).or_else(|s| bad(s))?;
                    if i.op == Op::Call && res.first().map_or(Ty::None, |a| a.ty) != i.ty || i.op == Op::Invoke && res.len() != i.aux as usize {
                        return bad("results do not fit the signature".into());
                    }
                    if i.op == Op::Invoke && s.flags & NO_UNWIND != 0 {
                        return bad("the callee never unwinds".into());
                    }
                    if i.op == Op::Invoke {
                        let to = &b.blocks[l[1 + l[0] as usize] as usize];
                        if (to.params as usize) < res.len() || res.iter().enumerate().any(|(x, a)| b.insts[to.start as usize + x].ty != a.ty) {
                            return bad("the next block does not take the results".into());
                        }
                    }
                }
                _ => {}
            }
            b.list_operands(i, |x| {
                if let Err(s) = see(Ref(l[x])) {
                    wrong.get_or_insert(s);
                }
            });
            b.edges(i, |to, args, before, unwinds| {
                let q = &b.blocks[to as usize];
                if (q.landing != 0) != unwinds {
                    wrong.get_or_insert(format!("block {to} is entered in the wrong way"));
                }
                if args.len() + before as usize != q.params as usize {
                    wrong.get_or_insert(format!("{} arguments for block {to}", args.len()));
                    return;
                }
                for (x, &a) in args.iter().enumerate() {
                    let want = b.insts[q.start as usize + before as usize + x].ty;
                    if see(Ref(a)).is_ok_and(|have| !fits(have, want)) {
                        wrong.get_or_insert(format!("argument {x} for block {to} has another type"));
                    }
                }
            });
            if let Some(s) = wrong {
                return bad(s);
            }
        }
    }
    Ok(())
}

/// The counts inside a list must add up, before anything walks it.
fn check_list(b: &Body, i: &Inst) -> Result<(), String> {
    let bad = || "a damaged list".to_string();
    let len = *b.lists.get(i.c as usize).ok_or_else(bad)? as usize;
    let l = b.lists.get(i.c as usize + 1..i.c as usize + 1 + len).ok_or_else(bad)?;
    let edge = |k: usize| -> Option<usize> {
        let (&to, &n) = (l.get(k)?, l.get(k + 1)?);
        (to != 0 && (to as usize) < b.blocks.len()).then_some(k + 2 + n as usize).filter(|&e| e <= l.len())
    };
    let end = match i.op {
        Op::Call | Op::Return => Some(l.len()),
        Op::Invoke => l.first().and_then(|&n| edge(1 + n as usize)).and_then(edge),
        Op::Jump => edge(0),
        Op::Branch => edge(0).and_then(edge),
        _ => {
            let mut k = edge(0);
            while let Some(x) = k.filter(|&x| x < l.len()) {
                k = edge(x + 1);
            }
            k
        }
    };
    if end == Some(l.len()) { Ok(()) } else { Err(bad()) }
}

/// Immediate dominators (Cooper, Harvey, Kennedy). `u32::MAX` marks blocks that nothing reaches.
fn dominators(b: &Body) -> Result<Vec<u32>, String> {
    let n = b.blocks.len();
    let mut next: Vec<Vec<u32>> = vec![Vec::new(); n];
    for (k, q) in b.blocks.iter().enumerate() {
        let i = &b.insts[q.end as usize - 1];
        if i.op.has_list() {
            check_list(b, i).map_err(|s| format!("block {k}: {s}"))?;
            b.edges(i, |to, _, _, _| next[k].push(to));
        }
    }
    let (mut order, mut seen, mut stack) = (Vec::new(), vec![false; n], vec![(0u32, 0usize)]);
    seen[0] = true;
    while let Some((k, x)) = stack.last_mut() {
        if let Some(&to) = next[*k as usize].get(*x) {
            *x += 1;
            if !std::mem::replace(&mut seen[to as usize], true) {
                stack.push((to, 0));
            }
        } else {
            order.push(*k);
            stack.pop();
        }
    }
    let mut number = vec![0; n];
    order.iter().enumerate().for_each(|(i, &k)| number[k as usize] = i);
    let mut from: Vec<Vec<u32>> = vec![Vec::new(); n];
    order.iter().for_each(|&k| next[k as usize].iter().for_each(|&to| from[to as usize].push(k)));
    let mut dom = vec![u32::MAX; n];
    dom[0] = 0;
    let mut changed = true;
    while changed {
        changed = false;
        for &k in order.iter().rev().skip(1) {
            let mut d = u32::MAX;
            for &p in from[k as usize].iter().filter(|&&p| dom[p as usize] != u32::MAX) {
                if d == u32::MAX {
                    d = p;
                    continue;
                }
                let mut p = p;
                while p != d {
                    while number[p as usize] < number[d as usize] {
                        p = dom[p as usize];
                    }
                    while number[d as usize] < number[p as usize] {
                        d = dom[d as usize];
                    }
                }
            }
            changed |= std::mem::replace(&mut dom[k as usize], d) != d;
        }
    }
    Ok(dom)
}

fn dominates(dom: &[u32], a: u32, mut k: u32) -> bool {
    while k != a {
        if k == 0 || dom[k as usize] == u32::MAX {
            return false;
        }
        k = dom[k as usize];
    }
    true
}
