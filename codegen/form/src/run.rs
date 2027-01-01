//! What a body does: the definition of every operation, as an interpreter. It refuses whatever is undefined, so a body that ran here
//! must do the same after every pass and as machine code.
use crate::*;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum End {
    Returns(Vec<u64>),
    /// The exception left the function.
    Throws(u64),
    Traps,
}

/// The outside: number of the function, arguments; results, or an exception (not 0).
pub type Outside<'a> = &'a mut dyn FnMut(u64, &[u64]) -> Result<[u64; 2], u64>;

/// Each piece of memory starts at (its number + 1) << 32, so an address outside of it is never another piece.
#[derive(Default)]
pub struct Memory {
    pieces: Vec<Vec<Option<u8>>>,
    /// Real programs copy values that were never written. If set, such bytes read as this; otherwise they are an error.
    garbage: Option<u8>,
    /// Checks every "no" of `Touch::may` against the addresses that really come: 1. Two faults that must be noticed:
    /// 2 forgets which addresses got out, 3 believes that every parameter is alone.
    pub promises: u8,
    /// Stops when a value is not what its `RANGE` or `NOT_NULL` says.
    pub facts: bool,
    /// After `dead` a slot has no bytes until the next `live`.
    pub strict: bool,
    /// How many pairs of accesses were promised to be apart, and were.
    pub kept: u64,
}
/// The accesses of one call, for `Memory::promises`.
#[derive(Default)]
struct Seen {
    touch: crate::touch::Touch,
    /// Address, size, start of the constant offsets, by instruction; only the latest of each.
    all: Vec<(u32, crate::touch::Place, bool, u64, u64)>,
}
impl Seen {
    fn check(&mut self, b: &Body, n: u32, m: &mut Memory, get: &dyn Fn(Ref) -> Result<u64, String>) -> Result<(), String> {
        let i = &b.insts[n as usize];
        let real = if matches!(i.op, Op::Copy | Op::Set) { get(Ref(i.c))? } else { i.ty.bytes() as u64 };
        let mut new = vec![];
        crate::touch::places(i, |p, w| new.push((p, w)));
        for (p, w) in new {
            let at = get(p.at)?.wrapping_add(p.offset as u64);
            for (k, q, v, from, size) in &self.all {
                if (w || *v) && real > 0 && *size > 0 && !self.touch.may(p, *q) {
                    // Two rounds of a loop: the common start has moved, and nothing was promised.
                    if let Some((s, x, _)) = self.touch.same_start(*q, p) {
                        if from.wrapping_sub(x as u64) != get(s)? {
                            continue;
                        }
                    }
                    if at < from + size && *from < at + real {
                        return Err(format!("v{n} and v{k} touch, but were promised not to"));
                    }
                    m.kept += 1;
                }
            }
            self.all.retain(|x| x.0 != n || x.1 != p);
            if self.all.len() == 64 {
                self.all.remove(0);
            }
            self.all.push((n, p, w, at, real));
        }
        Ok(())
    }
}
/// Whether the value `v` of the instruction `n` is what its fact says.
fn holds(b: &Body, n: u32, v: u64) -> Result<(), String> {
    let f = b.fact(n);
    if f.flags & RANGE != 0 && (if f.lo <= f.hi { v < f.lo || v > f.hi } else { v < f.lo && v > f.hi }) {
        return Err(format!("v{n}: {v:#x} is outside of its range {:#x} to {:#x}", f.lo, f.hi));
    }
    if f.flags & NOT_NULL != 0 && v == 0 {
        return Err(format!("v{n}: null, and its fact says never"));
    }
    Ok(())
}
impl Memory {
    pub fn with_garbage(b: u8) -> Memory {
        Memory { garbage: Some(b), ..Memory::default() }
    }
    /// A new piece; its address.
    pub fn add(&mut self, bytes: Vec<Option<u8>>) -> u64 {
        self.pieces.push(bytes);
        (self.pieces.len() as u64) << 32
    }
    /// The whole piece at `address`, which must be its start.
    pub fn piece(&mut self, address: u64) -> Result<&mut Vec<Option<u8>>, String> {
        if address & 0xffff_ffff != 0 {
            return Err(format!("{address:#x} is not the start of a piece"));
        }
        self.pieces.get_mut((address >> 32).wrapping_sub(1) as usize).ok_or_else(|| format!("no memory at {address:#x}"))
    }
    pub fn at(&mut self, address: u64, n: u64) -> Result<&mut [Option<u8>], String> {
        if n == 0 {
            return Ok(&mut []);
        }
        let (piece, from) = ((address >> 32).wrapping_sub(1) as usize, (address & 0xffff_ffff) as usize);
        let p = self.pieces.get_mut(piece).ok_or_else(|| format!("no memory at {address:#x}"))?;
        p.get_mut(from..from + n as usize).ok_or_else(|| format!("{n} bytes at {address:#x} leave their piece"))
    }
    pub fn read(&mut self, address: u64, n: u64) -> Result<u64, String> {
        let (mut v, garbage) = (0, self.garbage);
        for (k, x) in self.at(address, n)?.iter().enumerate() {
            v |= (x.or(garbage).ok_or("reads memory that was never written")? as u64) << (8 * k);
        }
        Ok(v)
    }
    pub fn write(&mut self, address: u64, n: u64, v: u64) -> Result<(), String> {
        self.at(address, n)?.iter_mut().enumerate().for_each(|(k, x)| *x = Some((v >> (8 * k)) as u8));
        Ok(())
    }
}

const fn mask(t: Ty) -> u64 {
    u64::MAX >> (64 - t.bytes() * 8)
}
const fn signed(v: u64, t: Ty) -> i64 {
    let s = 64 - t.bytes() * 8;
    ((v << s) as i64) >> s
}

/// Runs a final body. `memory` is the piece that a pointer argument with the value `ARGUMENT` points to; it holds what the function left there.
pub const ARGUMENT: u64 = 1 << 32;
pub fn run(b: &Body, args: &[u64], memory: &mut [u8], outside: Outside, mut steps: u64) -> Result<End, String> {
    struct Alone<'a>(Outside<'a>);
    impl Around for Alone<'_> {
        fn symbol(&mut self, _: u64) -> Result<u64, String> {
            Err("the address of a symbol has no number here".into())
        }
        fn call(&mut self, _: &mut Memory, to: Callee, args: &[u64], _: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
            match to {
                Callee::Symbol(f) => Ok((self.0)(f, args)),
                Callee::Address(_) => Err("calls through pointers cannot run here".into()),
            }
        }
    }
    let mut m = Memory { pieces: vec![memory.iter().map(|&x| Some(x)).collect()], ..Memory::default() };
    let end = run_in(b, args, &mut m, &mut Alone(outside), &mut steps)?;
    memory.iter_mut().zip(&m.pieces[0]).for_each(|(x, y)| *x = y.unwrap());
    Ok(end)
}

#[derive(Clone, Copy, Debug)]
pub enum Callee {
    Symbol(u64),
    Address(u64),
}
/// What a function sees of the program around it.
pub trait Around {
    /// The address of a symbol; for a thread-local one, that of the only thread's copy.
    fn symbol(&mut self, s: u64) -> Result<u64, String>;
    /// The outer error means that the program did something undefined, the inner one is an exception.
    fn call(&mut self, m: &mut Memory, to: Callee, args: &[u64], steps: &mut u64) -> Result<Result<[u64; 2], u64>, String>;
}

/// Runs a final body in memory that it shares with others.
pub fn run_in(b: &Body, args: &[u64], m: &mut Memory, around: &mut dyn Around, steps: &mut u64) -> Result<End, String> {
    let bits = |c: Const| if let Const::Bits(v) = c { Ok(v) } else { Err("a template cannot run".to_string()) };
    if cfg!(target_arch = "aarch64") && b.sigs.iter().any(|s| b.sig_results(s).iter().map(|a| a.ty.words()).sum::<usize>() > 2) {
        return Err("the interpreter only models two return words".into());
    }
    let slots = m.pieces.len();
    for s in &b.slots {
        m.pieces.push(vec![None; bits(s.size)? as usize]);
    }
    // Symbols first, because the loop below borrows them.
    let mut symbol = Vec::new();
    for s in &b.syms {
        symbol.push(if let Sym::Global(g) = *s { around.symbol(g) } else { Err("a template cannot run".into()) });
    }
    let mut value = vec![0u64; b.insts.len()];
    // The words of vectors above the first, if there are any.
    let mut high = vec![[0u64; 3]; if b.insts.iter().any(|i| i.ty.words() > 1) { b.insts.len() } else { 0 }];
    let mut block = 0;
    let mut given = args.to_vec();
    let mut second = 0;
    let mut seen = (m.promises > 0).then(Seen::default);
    if let Some(s) = &mut seen {
        s.touch.read(b);
        match m.promises {
            2 => s.touch.forget(),
            3 => s.touch.trust(),
            _ => {}
        }
    }
    let end = 'run: loop {
        let q = b.blocks[block];
        let mut words = given.iter().copied();
        for k in q.start as usize..q.start as usize + q.params as usize {
            let v = words.next().ok_or("too few arguments")?;
            let more = b.insts[k].ty.words();
            if more > 1 {
                value[k] = v;
                for h in &mut high[k][..more - 1] {
                    *h = words.next().ok_or("too few arguments")?;
                }
            } else {
                value[k] = v & mask(b.insts[k].ty);
            }
            if m.facts && more == 1 {
                holds(b, k as u32, value[k])?;
            }
        }
        for n in q.start + q.params as u32..q.end {
            *steps = steps.checked_sub(1).ok_or("runs for too long")?;
            let i = &b.insts[n as usize];
            let get = |r: Ref| match r.kind() {
                Kind::Value(v) => Ok(value[v as usize]),
                Kind::Int(v) => Ok(v as i64 as u64),
                Kind::Const(c) => bits(b.consts[c as usize]),
                Kind::Sym(s) => symbol[s as usize].clone(),
            };
            let of = |r: Ref| if let Kind::Value(v) = r.kind() { b.insts[v as usize].ty } else { Ty::None };
            let t = i.ty;
            let (x, y) = (|| get(i.a), || get(i.b));
            // A vector is several words here and everywhere outside of `value`.
            let push = |r: Ref, to: &mut Vec<u64>| -> Result<(), String> {
                to.push(get(r)?);
                if let Kind::Value(v) = r.kind()
                    && let more @ 2.. = b.insts[v as usize].result().words()
                {
                    to.extend(&high[v as usize][..more - 1]);
                }
                Ok(())
            };
            let list = |from: usize, n: usize| {
                let mut all = vec![];
                b.list(i.c)[from..from + n].iter().try_for_each(|&w| push(Ref(w), &mut all)).map(|()| all)
            };
            let vector = |r: Ref| -> Result<vector::Bytes, String> {
                let Kind::Value(v) = r.kind() else { return Err(format!("v{n}: a constant as a vector")) };
                let mut all = [0; 32];
                all[..8].copy_from_slice(&value[v as usize].to_le_bytes());
                high[v as usize].iter().enumerate().for_each(|(k, h)| all[8 * k + 8..8 * k + 16].copy_from_slice(&h.to_le_bytes()));
                // What a shorter value left there before does not count.
                all[b.insts[v as usize].result().bytes() as usize..].fill(0);
                Ok(all)
            };
            let both = |f: fn(u8, u8) -> u8| -> Result<Option<vector::Bytes>, String> {
                let (p, q) = (vector(i.a)?, vector(i.b)?);
                Ok(Some(std::array::from_fn(|k| f(p[k], q[k]))))
            };
            let big = t.words() > 1;
            let float = |f: &dyn Fn(f64, f64) -> f64, g: &dyn Fn(f32, f32) -> f32| -> Result<u64, String> {
                Ok(if t == Ty::F32 { g(f32::from_bits(x()? as u32), f32::from_bits(y()? as u32)).to_bits() as u64 } else { f(f64::from_bits(x()?), f64::from_bits(y()?)).to_bits() })
            };
            // Integers are kept with zeros above their width.
            let wide = |s: bool| -> Result<(i128, i128), String> {
                Ok(if s { (signed(x()?, t) as i128, signed(y()?, t) as i128) } else { ((x()? & mask(t)) as i128, (y()? & mask(t)) as i128) })
            };
            let fits = |v: i128, s: bool| if s { v == signed(v as u64, t) as i128 } else { v == (v as u64 & mask(t)) as i128 };
            if let Some(s) = &mut seen {
                s.check(b, n, m, &get)?;
            }
            if matches!(i.op, Op::Branch | Op::Select) && x()? & 0xff > 1 {
                return Err(format!("v{n}: {:#x} as a truth value", x()?));
            }
            let made: Option<vector::Bytes> = match i.op {
                Op::Load if big => {
                    let at = x()?.wrapping_add(i.c as i32 as i64 as u64);
                    m.at(at, t.bytes() as u64).map_err(|e| format!("v{n}: {e}"))?;
                    let mut r = [0; 32];
                    for k in 0..t.words() {
                        r[8 * k..8 * k + 8].copy_from_slice(&m.read(at + 8 * k as u64, 8)?.to_le_bytes());
                    }
                    Some(r)
                }
                Op::Store if big => {
                    let (at, v) = (x()?.wrapping_add(i.c as i32 as i64 as u64), vector(i.b)?);
                    m.at(at, t.bytes() as u64).map_err(|e| format!("v{n}: {e}"))?;
                    for k in 0..t.words() {
                        m.write(at + 8 * k as u64, 8, u64::from_le_bytes(v[8 * k..8 * k + 8].try_into().unwrap()))?;
                    }
                    continue;
                }
                Op::And if big => both(|p, q| p & q)?,
                Op::Or if big => both(|p, q| p | q)?,
                Op::Xor if big => both(|p, q| p ^ q)?,
                Op::Select if big => Some(vector(if x()? & 0xff != 0 { i.b } else { Ref(i.c) })?),
                Op::Join if t == Ty::V256 => {
                    let (mut r, high) = (vector(i.a)?, vector(i.b)?);
                    r[16..].copy_from_slice(&high[..16]);
                    Some(r)
                }
                Op::Join => {
                    let mut r = [0; 32];
                    r[..8].copy_from_slice(&x()?.to_le_bytes());
                    r[8..16].copy_from_slice(&y()?.to_le_bytes());
                    Some(r)
                }
                Op::Splat | Op::LaneCmp => {
                    let lane = i.from();
                    let w = lane.bytes() as usize;
                    let two = if i.op == Op::LaneCmp { (vector(i.a)?, vector(i.b)?) } else { ([0; 32], [0; 32]) };
                    let mut r = [0; 32];
                    for k in (0..t.bytes() as usize).step_by(w) {
                        let v = if i.op == Op::Splat {
                            x()?
                        } else {
                            let of = |x: &[u8]| x[k..k + w].iter().rev().fold(0u64, |n, &b| n << 8 | b as u64);
                            if condition(Cond::ALL[i.aux as usize], of(&two.0), of(&two.1), lane) { u64::MAX } else { 0 }
                        };
                        r[k..k + w].copy_from_slice(&v.to_le_bytes()[..w]);
                    }
                    Some(r)
                }
                Op::Vec => {
                    let x = &vector::LIST[i.aux as usize];
                    let wide = t == Ty::V256 || matches!(x.shape, vector::Shape::Test(_)) && i.c == Ty::V256 as u32;
                    let r = vector::compute(i.aux, wide, &vector(i.a)?, &vector(i.b)?, i.c).ok_or_else(|| format!("v{n}: {} cannot run", x.name))?;
                    if !big {
                        value[n as usize] = r[0] as u64;
                        continue;
                    }
                    Some(r)
                }
                _ => None,
            };
            if let Some(r) = made {
                let word = |k: usize| u64::from_le_bytes(r[8 * k..8 * k + 8].try_into().unwrap());
                (value[n as usize], high[n as usize]) = (word(0), [word(1), word(2), word(3)]);
                continue;
            }
            let result: u64 = match i.op {
                Op::Half => u64::from_le_bytes(vector(i.a)?[8 * i.aux as usize..][..8].try_into().unwrap()),
                Op::Tops => vector(i.a)?.iter().enumerate().map(|(k, &x)| (x as u64 >> 7) << k).sum(),
                Op::Add => x()?.wrapping_add(y()?),
                Op::Sub => x()?.wrapping_sub(y()?),
                Op::Mul => x()?.wrapping_mul(y()?),
                Op::And => x()? & y()?,
                Op::Or => x()? | y()?,
                Op::Xor => x()? ^ y()?,
                Op::UDiv | Op::URem | Op::SDiv | Op::SRem | Op::DivRem => {
                    let signed = matches!(i.op, Op::SDiv | Op::SRem) || i.op == Op::DivRem && i.aux == 1;
                    let (p, q) = wide(signed)?;
                    if q == 0 {
                        return Err(format!("v{n}: divides by zero"));
                    }
                    if !fits(p / q, signed) {
                        return Err(format!("v{n}: the quotient does not fit"));
                    }
                    second = (p % q) as u64 & mask(t);
                    (if matches!(i.op, Op::UDiv | Op::SDiv | Op::DivRem) { p / q } else { p % q }) as u64
                }
                Op::Shl | Op::LShr | Op::AShr => {
                    let by = y()? & if of(i.b) == Ty::None { u64::MAX } else { mask(of(i.b)) };
                    if by >= t.bytes() as u64 * 8 {
                        return Err(format!("v{n}: shifts by {by}"));
                    }
                    match i.op {
                        Op::Shl => x()? << by,
                        Op::LShr => (x()? & mask(t)) >> by,
                        _ => (signed(x()?, t) >> by) as u64,
                    }
                }
                Op::AddO | Op::SubO | Op::MulO | Op::MulWide => {
                    let (p, q) = wide(i.aux == 1)?;
                    // A product of two unsigned 64-bit numbers needs all 128 bits, so it is made without a sign.
                    let product = if i.aux == 1 { (p * q) as u128 } else { p as u128 * q as u128 };
                    let r = match i.op {
                        Op::AddO => p + q,
                        Op::SubO => p - q,
                        _ => product as i128,
                    };
                    second = if i.op == Op::MulWide { (product >> (t.bytes() * 8)) as u64 & mask(t) } else { !fits(r, i.aux == 1) as u64 };
                    r as u64
                }
                Op::AddC | Op::SubB => {
                    let ((p, q), c) = (wide(false)?, (get(Ref(i.c))? & 0xff) as i128);
                    if c > 1 {
                        return Err(format!("v{n}: a carry of {c}"));
                    }
                    let r = if i.op == Op::AddC { p + q + c } else { p - q - c };
                    second = !fits(r, false) as u64;
                    r as u64
                }
                Op::Second => second,
                Op::FAdd => float(&|a, b| a + b, &|a, b| a + b)?,
                Op::FSub => float(&|a, b| a - b, &|a, b| a - b)?,
                Op::FMul => float(&|a, b| a * b, &|a, b| a * b)?,
                Op::FDiv => float(&|a, b| a / b, &|a, b| a / b)?,
                Op::FNeg => x()? ^ 1 << (t.bytes() * 8 - 1),
                Op::Clz | Op::Ctz if i.aux == 1 && x()? & mask(t) == 0 => return Err(format!("v{n}: 0, which was promised not to come")),
                Op::Clz => ((x()? & mask(t)).leading_zeros() - (64 - t.bytes() * 8)) as u64,
                Op::Ctz => (x()? & mask(t)).trailing_zeros().min(t.bytes() * 8) as u64,
                Op::Pop => (x()? & mask(t)).count_ones() as u64,
                Op::Swap => x()?.swap_bytes() >> (64 - t.bytes() * 8),
                Op::Sqrt if t == Ty::F32 => f32::from_bits(x()? as u32).sqrt().to_bits() as u64,
                Op::Sqrt => f64::from_bits(x()?).sqrt().to_bits(),
                Op::RotL | Op::RotR => {
                    let (v, w) = (x()? & mask(t), t.bytes() * 8);
                    let by = (y()? % w as u64) as u32;
                    let by = if i.op == Op::RotL { by } else { (w - by) % w };
                    if by == 0 { v } else { v << by | v >> (w - by) }
                }
                Op::Cmp => {
                    let y = condition(Cond::ALL[i.aux as usize], x()?, y()?, t) as u64;
                    value[n as usize] = y;
                    continue;
                }
                Op::Select => {
                    if x()? & 0xff != 0 {
                        y()?
                    } else {
                        get(Ref(i.c))?
                    }
                }
                Op::ZExt | Op::Trunc | Op::Bits => x()? & mask(i.from()),
                Op::SExt => signed(x()?, i.from()) as u64,
                Op::FExt => (f32::from_bits(x()? as u32) as f64).to_bits(),
                Op::FTrunc => (f64::from_bits(x()?) as f32).to_bits() as u64,
                Op::IToF => {
                    let (v, s) = (x()? & mask(i.from()), signed(x()?, i.from()));
                    match (t, i.aux) {
                        (Ty::F32, 1) => (s as f32).to_bits() as u64,
                        (Ty::F32, _) => (v as f32).to_bits() as u64,
                        (_, 1) => (s as f64).to_bits(),
                        _ => (v as f64).to_bits(),
                    }
                }
                Op::FToI => {
                    let v = if i.from() == Ty::F32 { f32::from_bits(x()? as u32) as f64 } else { f64::from_bits(x()?) };
                    match (t, i.aux) {
                        (Ty::I8, 1) => v as i8 as u64,
                        (Ty::I16, 1) => v as i16 as u64,
                        (Ty::I32, 1) => v as i32 as u64,
                        (_, 1) => v as i64 as u64,
                        (Ty::I8, _) => v as u8 as u64,
                        (Ty::I16, _) => v as u16 as u64,
                        (Ty::I32, _) => v as u32 as u64,
                        _ => v as u64,
                    }
                }
                Op::SlotAddr => ((slots + i.c as usize + 1) as u64) << 32,
                Op::ThreadAddr => x()?,
                Op::VaList => return Err("the interpreter has no C argument list".into()),
                Op::Offset => x()?.wrapping_add(y()? << i.aux).wrapping_add(i.c as i32 as i64 as u64),
                Op::Load => m.read(x()?.wrapping_add(i.c as i32 as i64 as u64), t.bytes() as u64).map_err(|e| format!("v{n}: {e}"))?,
                Op::Store => {
                    m.write(x()?.wrapping_add(i.c as i32 as i64 as u64), t.bytes() as u64, y()?).map_err(|e| format!("v{n}: {e}"))?;
                    0
                }
                Op::Copy => {
                    let (to, from, size) = (x()?, y()?, get(Ref(i.c))?);
                    if i.aux & Mem::OVERLAP == 0 && to != from && to < from + size && from < to + size {
                        return Err(format!("v{n}: copies between places that overlap"));
                    }
                    let bytes = m.at(from, size)?.to_vec();
                    m.at(to, size)?.copy_from_slice(&bytes);
                    0
                }
                Op::Set => {
                    let byte = y()? as u8;
                    m.at(x()?, get(Ref(i.c))?)?.fill(Some(byte));
                    0
                }
                Op::Rmw => {
                    let (at, v) = (x()?, y()? & mask(t));
                    let old = m.read(at, t.bytes() as u64)?;
                    let (s, z) = (signed(old, t), signed(v, t));
                    let new = match Change::ALL[(i.aux >> Atomic::CHANGE) as usize] {
                        Change::Xchg => v,
                        Change::Add => old.wrapping_add(v),
                        Change::Sub => old.wrapping_sub(v),
                        Change::And => old & v,
                        Change::Nand => !(old & v),
                        Change::Or => old | v,
                        Change::Xor => old ^ v,
                        Change::Max => s.max(z) as u64,
                        Change::Min => s.min(z) as u64,
                        Change::UMax => old.max(v),
                        Change::UMin => old.min(v),
                    };
                    m.write(at, t.bytes() as u64, new)?;
                    old
                }
                Op::CmpXchg => {
                    let old = m.read(x()?, t.bytes() as u64)?;
                    second = (old == y()? & mask(t)) as u64;
                    if second == 1 {
                        m.write(x()?, t.bytes() as u64, get(Ref(i.c))?)?;
                    }
                    old
                }
                Op::Live | Op::Dead => {
                    let n = if m.strict && i.op == Op::Dead { 0 } else { bits(b.slots[i.c as usize].size)? as usize };
                    m.pieces[slots + i.c as usize] = vec![None; n];
                    0
                }
                Op::Fence | Op::Pause | Op::Watch => 0,
                Op::Call | Op::Invoke => {
                    let to = match i.a.kind() {
                        Kind::Sym(f) => match b.syms[f as usize] {
                            Sym::Global(f) => Callee::Symbol(f),
                            _ => return Err("a template cannot run".into()),
                        },
                        _ => Callee::Address(x()?),
                    };
                    let l = b.list(i.c);
                    let (from, count) = if i.op == Op::Call { (0, l.len()) } else { (1, l[0] as usize) };
                    let mut given_to = list(from, count)?;
                    if b.sig_args(b.sig(i)).iter().all(|a| a.ty.words() == 1) {
                        given_to.iter_mut().zip(b.sig_args(b.sig(i))).for_each(|(v, a)| *v &= mask(a.ty));
                    }
                    // The callee may write to the copy that it gets on the stack.
                    let mut at = 0;
                    for a in b.sig_args(b.sig(i)) {
                        if a.how == How::Stack {
                            let copy = m.at(given_to[at], a.size as u64)?.to_vec();
                            given_to[at] = m.add(copy);
                        }
                        at += a.ty.words();
                    }
                    let answer = around.call(m, to, &given_to, steps).map_err(|e| format!("{e}\n  called from v{n}"))?;
                    if i.op == Op::Call {
                        match answer {
                            Err(e) => break 'run End::Throws(e),
                            Ok(r) => {
                                second = r[1];
                                if t == Ty::V128 {
                                    high[n as usize][0] = r[1];
                                }
                                r[0]
                            }
                        }
                    } else {
                        let ways = edges(b, i, &push)?;
                        let (way, first) = match answer {
                            Ok(r) => (&ways[0], r[..b.sig_results(b.sig(i)).iter().map(|a| a.ty.words()).sum()].to_vec()),
                            Err(e) => (&ways[1], vec![e]),
                        };
                        given = first;
                        given.extend(&way.1);
                        block = way.0 as usize;
                        continue 'run;
                    }
                }
                Op::Jump | Op::Branch | Op::Switch => {
                    let ways = edges(b, i, &push)?;
                    let k = match i.op {
                        Op::Jump => 0,
                        Op::Branch => (x()? & 0xff == 0) as usize,
                        _ => {
                            let (l, w, mut k, mut found) = (b.list(i.c), mask(t), 0, 0);
                            for n in 0..ways.len() {
                                if n > 0 && get(Ref(l[k]))? & w == x()? & w {
                                    found = n;
                                    break;
                                }
                                k += (n > 0) as usize;
                                k += 2 + l[k + 1] as usize;
                            }
                            found
                        }
                    };
                    given = ways[k].1.clone();
                    block = ways[k].0 as usize;
                    continue 'run;
                }
                Op::Return => {
                    let r = list(0, b.list(i.c).len())?;
                    break 'run End::Returns(if b.sig_results(&b.sigs[0]).iter().all(|a| a.ty.words() == 1) { r.iter().zip(b.sig_results(&b.sigs[0])).map(|(v, a)| v & mask(a.ty)).collect() } else { r });
                }
                Op::Resume => break 'run End::Throws(x()?),
                Op::Trap => break 'run End::Traps,
                Op::Never => return Err(format!("v{n}: reached what is never reached")),
                _ => return Err(format!("v{n}: {} cannot run", i.op.name())),
            };
            if i.result() != Ty::None {
                value[n as usize] = if t == Ty::V128 { result } else { result & mask(t) };
                if m.facts && i.result().words() == 1 {
                    holds(b, n, value[n as usize])?;
                }
            }
        }
        return Err("a block without an end".into());
    };
    // Nobody may use the slots any more. Their numbers are not given out again, so whoever does is found.
    m.pieces[slots..slots + b.slots.len()].fill(Vec::new());
    Ok(end)
}

fn edges(b: &Body, i: &Inst, push: &dyn Fn(Ref, &mut Vec<u64>) -> Result<(), String>) -> Result<Vec<(u32, Vec<u64>)>, String> {
    let mut all = Vec::new();
    b.edges(i, |to, args, _, _| {
        let mut words = Vec::new();
        all.push(args.iter().try_for_each(|&w| push(Ref(w), &mut words)).map(|()| (to, words)));
    });
    all.into_iter().collect()
}

fn condition(c: Cond, x: u64, y: u64, t: Ty) -> bool {
    use Cond::*;
    if t.is_float() {
        let f = |v: u64| if t == Ty::F32 { f32::from_bits(v as u32) as f64 } else { f64::from_bits(v) };
        let (x, y) = (f(x), f(y));
        let nan = x.is_nan() || y.is_nan();
        return match c {
            OEq => x == y,
            ONe => !nan && x != y,
            OLt => x < y,
            OLe => x <= y,
            OGt => x > y,
            OGe => x >= y,
            Ord => !nan,
            UEq => nan || x == y,
            UNe => x != y,
            FULt => nan || x < y,
            FULe => nan || x <= y,
            FUGt => nan || x > y,
            FUGe => nan || x >= y,
            _ => nan,
        };
    }
    let (p, q) = (x & mask(t), y & mask(t));
    let (s, z) = (signed(x, t), signed(y, t));
    match c {
        Eq => p == q,
        Ne => p != q,
        ULt => p < q,
        ULe => p <= q,
        UGt => p > q,
        UGe => p >= q,
        SLt => s < z,
        SLe => s <= z,
        SGt => s > z,
        _ => s >= z,
    }
}
