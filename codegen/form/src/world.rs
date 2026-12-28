//! A whole program in the form: functions, data and a small libc. It runs what the interpreter defines, so its output must be that of
//! the machine code of any other compiler.
use std::collections::HashMap;
use std::rc::Rc;

use crate::run::{Around, Callee, End, Memory, run_in};
use crate::{Body, Sym};

/// Read from the text that the back end writes, one file per unit:
///
/// ```text
/// symbol function|data|weak NAME         the k-th such line is symbol k of the unit
/// data K HEX OFFSET:K:ADD,...
/// function K                             a body as text, up to a line `end`
/// refused K WHY
/// ```
#[derive(Default)]
pub struct Program {
    units: Vec<Vec<String>>,
    functions: Vec<(usize, u32, Result<Body, String>)>,
    data: Vec<(usize, u32, Vec<u8>, Vec<(u32, u32, i64)>)>,
    weak: std::collections::HashSet<String>,
}
impl Program {
    /// `unit` keeps apart the names that begin with a dot, which belong to one unit only.
    pub fn read(&mut self, unit: &str, text: &str) -> Result<(), String> {
        let u = self.units.len();
        self.units.push(vec![]);
        let mut lines = text.lines();
        let number = |s: Option<&str>| s.and_then(|s| s.parse::<u32>().ok()).ok_or("a damaged line");
        while let Some(line) = lines.next() {
            let mut w = line.splitn(3, ' ');
            match w.next() {
                Some("symbol") => {
                    let kind = w.next();
                    let name = w.next().ok_or("a symbol without a name")?;
                    if kind == Some("weak") {
                        self.weak.insert(name.into());
                    }
                    self.units[u].push(if name.starts_with('.') { format!("{name}@{unit}") } else { name.into() });
                }
                Some("data") => {
                    let k = number(w.next())?;
                    let (hex, places) = w.next().and_then(|r| r.split_once(' ')).ok_or("damaged data")?;
                    let hex = hex.trim_start_matches('-');
                    let bytes = (0..hex.len() / 2).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| "damaged bytes")).collect::<Result<_, _>>()?;
                    let mut all = vec![];
                    for p in places.split(',').filter(|p| !p.is_empty()) {
                        let mut q = p.split(':');
                        all.push((number(q.next())?, number(q.next())?, q.next().and_then(|s| s.parse().ok()).ok_or("a damaged place")?));
                    }
                    self.data.push((u, k, bytes, all));
                }
                Some("function") => {
                    let k = number(w.next())?;
                    let body: Vec<&str> = lines.by_ref().take_while(|l| *l != "end").collect();
                    self.functions.push((u, k, Ok(crate::text::read(&body.join("\n"))?)));
                }
                Some("refused") => self.functions.push((u, number(w.next())?, Err(w.next().unwrap_or("").into()))),
                _ => return Err(format!("what is this: {line}")),
            }
        }
        Ok(())
    }
    pub fn bodies(&mut self) -> impl Iterator<Item = &mut Body> {
        self.functions.iter_mut().filter_map(|f| f.2.as_mut().ok())
    }
}

pub struct World {
    names: HashMap<String, u64>,
    all: Vec<Entry>,
    by_address: HashMap<u64, u64>,
    pub memory: Memory,
    pub output: Vec<u8>,
    pub errors: Vec<u8>,
    bodies: Vec<Option<Rc<Body>>>,
}
struct Entry {
    name: String,
    address: u64,
    refused: Option<String>,
}

impl World {
    pub fn new(program: Program) -> World {
        let mut w = World {
            names: HashMap::new(),
            all: Vec::new(),
            by_address: HashMap::new(),
            memory: Memory::with_garbage(0xa5),
            output: vec![],
            errors: vec![],
            bodies: vec![],
        };
        let numbers: Vec<Vec<u64>> = program.units.iter().map(|u| u.iter().map(|n| w.symbol_named(n)).collect()).collect();
        for (u, k, body) in program.functions {
            let n = numbers[u][k as usize] as usize;
            match body {
                Ok(mut b) if w.bodies[n].is_none() => {
                    for s in &mut b.syms {
                        if let Sym::Global(g) = s {
                            *g = numbers[u][*g as usize];
                        }
                    }
                    w.bodies[n] = Some(Rc::new(b));
                }
                Ok(_) => {}
                Err(why) => w.all[n].refused = Some(why),
            }
        }
        // What rustc puts between a program and std's allocator.
        for (what, by) in [("___rust_alloc", "___rdl_alloc"), ("___rust_dealloc", "___rdl_dealloc"), ("___rust_realloc", "___rdl_realloc"), ("___rust_alloc_zeroed", "___rdl_alloc_zeroed")] {
            let find = |end: &str| w.all.iter().position(|e| e.name.ends_with(end));
            if let (Some(a), Some(b)) = (find(what), find(by)) {
                w.bodies[a] = w.bodies[b].clone();
            }
        }
        let mut places = Vec::new();
        for (u, k, bytes, p) in program.data {
            let at = w.all[numbers[u][k as usize] as usize].address;
            *w.memory.piece(at).unwrap() = bytes.into_iter().map(Some).collect();
            places.extend(p.into_iter().map(|(offset, to, add)| (at + offset as u64, numbers[u][to as usize] as usize, add)));
        }
        for (at, to, add) in places {
            let known = w.bodies[to].is_some() || !program.weak.contains(&w.all[to].name);
            w.memory.write(at, 8, if known { w.all[to].address.wrapping_add(add as u64) } else { 0 }).unwrap();
        }
        w
    }
    pub fn symbol_named(&mut self, name: &str) -> u64 {
        if let Some(&n) = self.names.get(name) {
            return n;
        }
        let n = self.all.len() as u64;
        let address = self.memory.add(vec![]);
        self.by_address.insert(address, n);
        self.names.insert(name.into(), n);
        self.all.push(Entry { name: name.into(), address, refused: None });
        self.bodies.push(None);
        n
    }
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.all.iter().map(|e| e.name.as_str())
    }
    pub fn run(&mut self, name: &str, args: &[u64], mut steps: u64) -> Result<Result<[u64; 2], u64>, String> {
        let s = self.symbol_named(name);
        let mut m = std::mem::take(&mut self.memory);
        let r = self.call(&mut m, Callee::Symbol(s), args, &mut steps);
        self.memory = m;
        r
    }

    /// Runs a function of the type `fn() -> String`; its text goes to `output`.
    pub fn run_for_text(&mut self, name: &str, steps: u64) -> Result<Result<[u64; 2], u64>, String> {
        let place = self.memory.add(vec![None; 24]);
        let r = self.run(name, &[place], steps)?;
        if r.is_ok() {
            // A String is a capacity, a pointer and a length; the pointer is the word that is an address here.
            let words = [0, 8, 16].map(|k| self.memory.read(place + k, 8));
            let [a, b, c] = [words[0].clone()?, words[1].clone()?, words[2].clone()?];
            let (at, n) = if a >> 32 != 0 { (a, c) } else { (b, c) };
            for x in self.memory.at(at, n)? {
                self.output.push(x.ok_or("text that was never written")?);
            }
        }
        Ok(r)
    }

    fn library(&mut self, m: &mut Memory, name: &str, a: &[u64]) -> Result<[u64; 2], String> {
        let bytes = |m: &mut Memory, at: u64, n: u64| -> Result<Vec<u8>, String> {
            if n == 0 { Ok(vec![]) } else { m.at(at, n)?.iter().map(|x| x.ok_or_else(|| "a library function reads memory that was never written".to_string())).collect() }
        };
        let (f, d) = (|k: usize| f32::from_bits(a[k] as u32), |k: usize| f64::from_bits(a[k]));
        let single = |v: f32| [v.to_bits() as u64, 0];
        let double = |v: f64| [v.to_bits(), 0];
        let wide = |k: usize| a[k] as u128 | (a[k + 1] as u128) << 64;
        let both = |v: u128| [v as u64, (v >> 64) as u64];
        Ok(match name {
            _ if name.ends_with("___rust_no_alloc_shim_is_unstable_v2") => [0, 0],
            _ if name.contains("u128_by_u64_div_rem") => [(wide(0) / a[2] as u128) as u64, (wide(0) % a[2] as u128) as u64],
            _ if name.contains("12u128_div_rem") => {
                let (q, r) = (wide(1) / wide(3), wide(1) % wide(3));
                for (k, v) in [q as u64, (q >> 64) as u64, r as u64, (r >> 64) as u64].into_iter().enumerate() {
                    m.write(a[0] + 8 * k as u64, 8, v)?;
                }
                [0, 0]
            }
            // getrandom, with the same numbers every time.
            "syscall" if a[0] == 318 => {
                m.at(a[1], a[2])?.iter_mut().enumerate().for_each(|(k, x)| *x = Some((k as u8).wrapping_mul(37).wrapping_add(11)));
                [a[2], 0]
            }
            "malloc" => [m.add(vec![None; a[0] as usize]), 0],
            "calloc" => [m.add(vec![Some(0); (a[0] * a[1]) as usize]), 0],
            "aligned_alloc" => [m.add(vec![None; a[1] as usize]), 0],
            "posix_memalign" => {
                let p = m.add(vec![None; a[2] as usize]);
                m.write(a[0], 8, p)?;
                [0, 0]
            }
            "realloc" => {
                let mut old = std::mem::take(m.piece(a[0])?);
                old.resize(a[1] as usize, None);
                [m.add(old), 0]
            }
            "free" => {
                if a[0] != 0 {
                    *m.piece(a[0])? = Vec::new();
                }
                [0, 0]
            }
            "memcmp" | "bcmp" => {
                let (x, y) = (bytes(m, a[0], a[2])?, bytes(m, a[1], a[2])?);
                [x.cmp(&y) as i32 as u32 as u64, 0]
            }
            "strlen" => {
                let mut n = 0;
                while m.read(a[0] + n, 1)? != 0 {
                    n += 1;
                }
                [n, 0]
            }
            "write" => {
                let b = bytes(m, a[1], a[2])?;
                if a[0] as u32 == 1 { &mut self.output } else { &mut self.errors }.extend(b);
                [a[2], 0]
            }
            "writev" => {
                let mut n = 0;
                for k in 0..a[2] {
                    let (p, l) = (m.read(a[1] + 16 * k, 8)?, m.read(a[1] + 16 * k + 8, 8)?);
                    let b = bytes(m, p, l)?;
                    if a[0] as u32 == 1 { &mut self.output } else { &mut self.errors }.extend(b);
                    n += l;
                }
                [n, 0]
            }
            "getenv" | "__cxa_thread_atexit_impl" | "pthread_key_create" | "pthread_setspecific" | "_Unwind_DeleteException" => [0, 0],
            "__errno_location" => [m.add(vec![Some(0); 4]), 0],
            "fmodf" => single(f(0) % f(1)),
            "fmod" => double(d(0) % d(1)),
            "floorf" => single(f(0).floor()),
            "floor" => double(d(0).floor()),
            "ceilf" => single(f(0).ceil()),
            "ceil" => double(d(0).ceil()),
            "truncf" => single(f(0).trunc()),
            "trunc" => double(d(0).trunc()),
            "roundf" => single(f(0).round()),
            "round" => double(d(0).round()),
            "rintf" => single(f(0).round_ties_even()),
            "rint" => double(d(0).round_ties_even()),
            "powf" => single(f(0).powf(f(1))),
            "pow" => double(d(0).powf(d(1))),
            "__powisf2" => single(f(0).powi(a[1] as i32)),
            "__powidf2" => double(d(0).powi(a[1] as i32)),
            "fmaf" => single(f(0).mul_add(f(1), f(2))),
            "fma" => double(d(0).mul_add(d(1), d(2))),
            "sin" => double(d(0).sin()),
            "cos" => double(d(0).cos()),
            "exp" => double(d(0).exp()),
            "log" => double(d(0).ln()),
            "__udivti3" => both(wide(0) / wide(2)),
            "__umodti3" => both(wide(0) % wide(2)),
            "__divti3" => both((wide(0) as i128 / wide(2) as i128) as u128),
            "__modti3" => both((wide(0) as i128 % wide(2) as i128) as u128),
            "__floatuntidf" => double(wide(0) as f64),
            "__floattidf" => double(wide(0) as i128 as f64),
            "__floatuntisf" => single(wide(0) as f32),
            "__floattisf" => single(wide(0) as i128 as f32),
            "__fixdfti" => both(d(0) as i128 as u128),
            "__fixunsdfti" => both(d(0) as u128),
            "__fixsfti" => both(f(0) as i128 as u128),
            "__fixunssfti" => both(f(0) as u128),
            "__rust_u128_mulo" | "__rust_i128_mulo" => {
                let (v, o) = if name == "__rust_u128_mulo" {
                    wide(0).overflowing_mul(wide(2))
                } else {
                    let (v, o) = (wide(0) as i128).overflowing_mul(wide(2) as i128);
                    (v as u128, o)
                };
                m.write(a[4], 4, o as u64)?;
                both(v)
            }
            _ => return Err(format!("{name} is not part of this world")),
        })
    }
}

impl Around for World {
    fn symbol(&mut self, s: u64) -> Result<u64, String> {
        Ok(self.all[s as usize].address)
    }
    fn call(&mut self, m: &mut Memory, to: Callee, args: &[u64], steps: &mut u64) -> Result<Result<[u64; 2], u64>, String> {
        let s = match to {
            Callee::Symbol(s) => s,
            Callee::Address(a) => *self.by_address.get(&a).ok_or_else(|| format!("calls {a:#x}, which is no function"))?,
        } as usize;
        let name = self.all[s].name.clone();
        if name == "_Unwind_RaiseException" {
            return Ok(Err(args[0]));
        }
        let Some(b) = self.bodies[s].clone() else {
            let r = self.library(m, &name, args);
            return match &self.all[s].refused {
                Some(why) => r.map_err(|e| format!("{e}; it was refused: {why}")),
                None => r,
            }
            .map(Ok);
        };
        match run_in(&b, args, m, self, steps).map_err(|e| format!("{e} of {name}"))? {
            End::Returns(r) => Ok(Ok([r.first().copied().unwrap_or(0), r.get(1).copied().unwrap_or(0)])),
            End::Throws(e) => Ok(Err(e)),
            End::Traps => Err(format!("{name} stops the program")),
        }
    }
}
