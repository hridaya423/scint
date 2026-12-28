//! Text form, one instruction per line, for tests: `write` and `read` are exact inverses.
//!
//! ```text
//! block 0 cold landing
//!   v0 = param.i64 0 _ _ 0 @12 !1,9,0,1
//!   v1 = add.i64 0 v0 7 0 @12
//!   v2 = ret.none 0 _ _ [v1] @13
//! ```
use crate::*;
use std::fmt::Write;

fn cst(c: Const) -> String {
    match c {
        Const::Bits(v) => format!("{v}"),
        Const::SizeOf(t) => format!("size:{t}"),
        Const::AlignOf(t) => format!("align:{t}"),
        Const::StrideOf(t) => format!("stride:{t}"),
    }
}
fn operand(r: Ref) -> String {
    if r == Ref::NONE {
        return "_".into();
    }
    match r.kind() {
        Kind::Value(v) => format!("v{v}"),
        Kind::Int(i) => format!("{i}"),
        Kind::Const(c) => format!("c{c}"),
        Kind::Sym(s) => format!("s{s}"),
    }
}

pub fn write(b: &Body) -> String {
    let mut o = String::new();
    for c in &b.consts {
        let _ = writeln!(o, "const {}", cst(*c));
    }
    for s in &b.syms {
        let _ = match s {
            Sym::Global(g) => writeln!(o, "sym global:{g}"),
            Sym::Method(t, m) => writeln!(o, "sym method:{t}:{m}"),
            Sym::Drop(t) => writeln!(o, "sym drop:{t}"),
        };
    }
    for s in &b.slots {
        let _ = writeln!(o, "slot {} {}", cst(s.size), cst(s.align));
    }
    for t in &b.types {
        let _ = match t {
            Type::Param(p) => writeln!(o, "type param:{p}"),
            Type::Known(k) => writeln!(o, "type known:{k}"),
        };
    }
    if b.needs != 0 {
        let _ = writeln!(o, "needs {}", b.needs);
    }
    for s in &b.sigs {
        let _ = write!(o, "sig {} {}", s.conv.name(), s.flags);
        for (k, a) in b.sig_args(s).iter().chain(b.sig_results(s)).enumerate() {
            let _ = write!(o, "{} {}.{}.{}.{}", if k == s.args as usize { " ->" } else { "" }, a.ty.name(), a.how.name(), a.align, a.size);
            if a.flags != 0 {
                let _ = write!(o, ".{}", a.flags);
            }
        }
        o.push('\n');
    }
    for (n, k) in b.blocks.iter().enumerate() {
        let _ = writeln!(o, "block {n}{}{}", if k.cold != 0 { " cold" } else { "" }, ["", " landing", " handler"][k.landing.min(2) as usize]);
        for v in k.start..k.end {
            let i = &b.insts[v as usize];
            let _ = write!(o, "  v{v} = {}.{} {} {} {} ", i.op.name(), i.ty.name(), i.aux, operand(i.a), operand(i.b));
            if i.op.has_list() {
                let l = b.list(i.c);
                let mut is = vec![false; l.len()];
                b.list_operands(i, |k| is[k] = true);
                let w: Vec<String> = l.iter().zip(is).map(|(&w, x)| if x { operand(Ref(w)) } else { format!("#{w}") }).collect();
                let _ = write!(o, "[{}]", w.join(","));
            } else if i.op.operands()[2] {
                o.push_str(&operand(Ref(i.c)));
            } else {
                let _ = write!(o, "{}", i.c);
            }
            let _ = write!(o, " @{}", b.place[v as usize]);
            if b.fact_of.get(v as usize).is_some_and(|&f| f != 0) {
                let f = b.fact(v);
                let _ = write!(o, " !{},{},{}", f.lo, f.hi, f.flags);
            }
            o.push('\n');
        }
    }
    o
}

fn read_const(s: &str) -> Option<Const> {
    Some(match s.split_once(':') {
        None => Const::Bits(s.parse().ok()?),
        Some(("size", t)) => Const::SizeOf(t.parse().ok()?),
        Some(("align", t)) => Const::AlignOf(t.parse().ok()?),
        Some(("stride", t)) => Const::StrideOf(t.parse().ok()?),
        _ => return None,
    })
}
fn read_operand(s: &str) -> Option<Ref> {
    let n = |s: &str| s.parse::<u32>().ok().filter(|&n| n < 1 << 30);
    Some(match s.as_bytes().first()? {
        b'_' if s.len() == 1 => Ref::NONE,
        b'v' => Ref::value(n(&s[1..])?),
        b'c' => Ref::constant(n(&s[1..])?),
        b's' => Ref::sym(n(&s[1..])?),
        _ => Ref::int(s.parse().ok()?)?,
    })
}

pub fn read(text: &str) -> Result<Body, String> {
    let mut b = Body::default();
    for (n, line) in text.lines().enumerate() {
        read_line(&mut b, line).ok_or_else(|| format!("line {}: cannot read `{line}`", n + 1))?;
    }
    if !b.blocks.is_empty() {
        b.end();
    }
    Ok(b)
}

fn read_line(b: &mut Body, line: &str) -> Option<()> {
    let w: Vec<&str> = line.split_whitespace().collect();
    match *w.first()? {
        "const" => b.consts.push(read_const(w.get(1)?)?),
        "sym" => {
            let p: Vec<&str> = w.get(1)?.split(':').collect();
            b.syms.push(match p[..] {
                ["global", g] => Sym::Global(g.parse().ok()?),
                ["method", t, m] => Sym::Method(t.parse().ok()?, m.parse().ok()?),
                ["drop", t] => Sym::Drop(t.parse().ok()?),
                _ => return None,
            });
        }
        "slot" => b.slots.push(Slot { size: read_const(w.get(1)?)?, align: read_const(w.get(2)?)? }),
        "type" => b.types.push(match w.get(1)?.split_once(':')? {
            ("param", p) => Type::Param(p.parse().ok()?),
            ("known", k) => Type::Known(k.parse().ok()?),
            _ => return None,
        }),
        "needs" => b.needs = w.get(1)?.parse().ok()?,
        "sig" => {
            let mut sides = [Vec::new(), Vec::new()];
            let mut side = 0;
            for x in w.get(3..)? {
                if *x == "->" {
                    side += 1;
                    continue;
                }
                let p: Vec<&str> = x.split('.').collect();
                let [ty, how, align, size, ref flags @ ..] = p[..] else { return None };
                let flags = flags.first().map_or(Some(0), |f| f.parse().ok())?;
                sides.get_mut(side)?.push(Arg { ty: Ty::parse(ty)?, how: How::parse(how)?, align: align.parse().ok()?, flags, size: size.parse().ok()? });
            }
            let n = b.sigs.len();
            b.add_sig(Conv::parse(w[1])?, w[2].parse().ok()?, &sides[0], &sides[1]);
            if b.sigs.len() == n {
                return None;
            }
        }
        "block" => {
            if !b.blocks.is_empty() {
                b.end();
            }
            if w.get(1)?.parse() != Ok(b.blocks.len()) || w[2..].iter().any(|x| !matches!(*x, "cold" | "landing" | "handler")) {
                return None;
            }
            b.begin(w.contains(&"cold"), w.contains(&"landing"));
            if w.contains(&"handler") {
                b.blocks.last_mut().unwrap().landing = crate::HANDLER;
            }
        }
        v => {
            if b.blocks.is_empty() || v.strip_prefix('v')?.parse() != Ok(b.insts.len()) || *w.get(1)? != "=" || w.len() > 9 {
                return None;
            }
            let (op, ty) = w.get(2)?.split_once('.')?;
            let op = Op::parse(op)?;
            let c = w.get(6)?;
            let c = if op.has_list() {
                let mut l = Vec::new();
                for x in c.strip_prefix('[')?.strip_suffix(']')?.split(',').filter(|x| !x.is_empty()) {
                    l.push(match x.strip_prefix('#') {
                        Some(n) => n.parse().ok()?,
                        None => read_operand(x)?.0,
                    });
                }
                b.add_list(&l)
            } else if op.operands()[2] {
                read_operand(c)?.0
            } else {
                c.parse().ok()?
            };
            let i = Inst { op, ty: Ty::parse(ty)?, aux: w.get(3)?.parse().ok()?, a: read_operand(w.get(4)?)?, b: read_operand(w.get(5)?)?, c };
            let r = b.push(i, w.get(7)?.strip_prefix('@')?.parse().ok()?);
            if let Some(f) = w.get(8) {
                let mut f: Vec<u64> = f.strip_prefix('!')?.split(',').map(|x| x.parse().ok()).collect::<Option<_>>()?;
                // Dumps before 27 December, 21:00 have a number in third place that nothing used.
                if f.len() == 4 {
                    f.remove(2);
                }
                let [lo, hi, flags] = f[..] else { return None };
                b.know(r.0, Fact { lo, hi, flags: flags.try_into().ok()? });
            } else if !b.fact_of.is_empty() {
                b.fact_of.push(0);
            }
        }
    }
    Some(())
}
