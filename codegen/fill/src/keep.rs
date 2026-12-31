//! A filled unit as the form that LTO reads, and the unit made of all of them, see `form/LTO.md`. `FILL_KEEP=DIR` writes one file per unit.
use std::fmt::Write as _;

use form::store::{self, Data, Home, Program, What, Writer};
use form::{Body, Sym};
use opt::inline::Wish;
use rustc_hir::attrs::Linkage;
use rustc_middle::mono::Visibility;

use crate::Unit;
use crate::cx::{self, Function, Kind, Named, Raw};

/// Optimizing a library function uses only that function. Write the results in
/// symbol order. On failure the serial path reports the original first error.
fn together(of: &[Option<&Function>], checked: bool) -> Option<impl Iterator<Item = Body>> {
    if of.len() < 256 {
        return None;
    }
    let input: Vec<_> = of.iter().flatten().map(|f| f.body.as_ref().ok()).collect::<Option<_>>()?;
    let size = input.iter().map(|b| b.insts.len()).sum::<usize>();
    if size < 20_000 || input.len() < 2 {
        return None;
    }
    let mut crew = crate::crew::Crew::new(size);
    if !crew.parallel() {
        return None;
    }
    let bodies: Vec<_> = input.iter().map(|_| std::sync::OnceLock::new()).collect();
    let complete = opt::team::each(&mut crew, input.len(), |next| {
        let mut opt = opt::Opt::default();
        opt::quiet::catch(|| {
            while let Some(k) = next() {
                let mut b = input[k].clone();
                opt::LOST.set(false);
                opt.run(&mut b);
                if checked && opt::verify(&b).is_err() {
                    return false;
                }
                let _ = bodies[k].set(b);
            }
            true
        }).unwrap_or(false)
    });
    complete.into_iter().all(|ok| ok).then(|| bodies.into_iter().map(|b| b.into_inner().unwrap()))
}

/// The functions of `unit`, with `optimize` each after the passes that look at one function alone, its data, and what a debugger wants to know.
pub fn keep(unit: &mut Unit, stamp: u64, options: u64, optimize: bool) -> Result<Vec<u8>, String> {
    let mut w = Writer::new(stamp, options);
    let mut of = vec![None; unit.symbols.len()];
    unit.functions.iter().for_each(|f| of[f.sym as usize] = Some(f));
    #[cfg(not(feature = "native-only"))]
    if unit.assembly.count > 0 {
        return Err("assembly in a form for LTO".into());
    }
    let debug = crate::inform::write(unit)?;
    for (n, f) in unit.symbols.iter().zip(&of) {
        let mut flags = match n.linkage.map(|l| l.0) {
            None | Some(Linkage::External) => store::GLOBAL,
            Some(Linkage::Internal) => 0,
            Some(_) => store::GLOBAL | store::WEAK,
        };
        let on = |b: bool, flag: u16| if b { flag } else { 0 };
        #[cfg(feature = "native-only")]
        if !unit.assembly.local.is_empty() {
            let name = n.name.strip_prefix('\u{1}').unwrap_or(&n.name);
            flags |= on(unit.assembly.local.iter().any(|s| s == name), store::ASM_LOCAL);
        }
        flags |= on(n.weak, store::WEAK);
        flags |= on(matches!(n.linkage, Some((_, Visibility::Protected))), store::PROTECTED);
        flags |= n.data.as_ref().map_or(0, |d| on(d.mutable, store::MUTABLE) | on(d.kept, store::USED) | on(d.coverage, store::COVERAGE));
        flags |= f.map_or(0, |f| match f.wish {
            Wish::None => 0,
            Wish::Hint => store::INLINE,
            Wish::Always => store::ALWAYS,
            Wish::Never => store::NEVER,
        });
        flags |= on(unit.raw.iter().any(|r| of[r.sym as usize].is_none() && std::ptr::eq(n, &unit.symbols[r.sym as usize])), store::RAW);
        let home = match n.linkage {
            None => Home::Elsewhere,
            Some(_) => Home::Form,
        };
        let what = match n.kind {
            Kind::Function => What::Function,
            Kind::Data => What::Data,
            Kind::Thread => What::Thread,
        };
        let align = f.map_or(n.data.as_ref().map_or(0, |d| d.align as u32), |f| f.align);
        let section = f.and_then(|f| f.section.as_deref());
        w.symbol(&store::Symbol { name: n.name.strip_prefix('\u{1}').unwrap_or(&n.name), what, home, flags, align, section });
    }
    let mut opt = opt::Opt::default();
    let (broken, checked) = (crate::wrecks("store", unit), std::env::var("FILL_CHECK").as_deref() != Ok("0"));
    let mut ready = if optimize && broken.1.is_empty() { together(&of, checked) } else { None };
    for (k, (n, f)) in unit.symbols.iter().zip(&of).enumerate() {
        if let Some(f) = f {
            if let Some(bodies) = &mut ready {
                w.body(k as u32, &bodies.next().unwrap());
                continue;
            }
            let mut b = f.body.as_ref().map_err(|e| e.clone())?.clone();
            if optimize {
                opt::WRECK.set(if broken.0 == k as u32 { broken.1 } else { "" });
                opt::LOST.set(false);
                opt.run(&mut b);
                opt::WRECK.set("");
                // Here LLVM can still take over. Whoever reads the form can not.
                if checked {
                    opt::verify(&b).map_err(|e| format!("a wrong form for LTO, {}: {e}", n.name))?;
                }
            }
            w.body(k as u32, &b);
        } else if let Some(d) = &n.data {
            w.data(k as u32, &Data { bytes: d.bytes.clone(), places: d.places.clone(), section: d.section.as_deref().unwrap_or_default().into() });
        }
    }
    // Such a function is only bytes. The sizes of its frame stand where data has its section.
    for r in &unit.raw {
        let mut frame = String::new();
        r.frame.iter().for_each(|(at, size)| write!(frame, "{at}:{size},").unwrap());
        w.data(r.sym, &Data { bytes: r.code.clone(), places: vec![], section: frame });
    }
    #[cfg(feature = "native-only")]
    if unit.assembly.count != 0 {
        // Assemble here, before the source and any .incbin inputs can go away.
        let object = unit.assembly.object().map_err(|e| format!("global assembly: {e}"))?;
        return Ok(w.finish_with_object(&debug, object));
    }
    Ok(w.finish(&debug))
}

/// What `roots` need of the program, as one unit. Nothing else keeps a name that others can see.
pub fn join(p: &Program, roots: &[u32]) -> Result<Unit, String> {
    let ids = p.reached(roots.iter().copied())?;
    let mut new = vec![u32::MAX; p.len()];
    ids.iter().enumerate().for_each(|(k, id)| new[*id as usize] = k as u32);
    let mut open = vec![false; p.len()];
    roots.iter().for_each(|r| open[*r as usize] = true);
    let mut u = Unit { functions: vec![], raw: vec![], symbols: Vec::with_capacity(ids.len()), places: vec![], assembly: Default::default(), scopes: vec![], variables: vec![], watched: vec![], types: vec![], spaces: vec![], globals: vec![], scripts: vec![], debug: None, #[cfg(feature = "native-only")] dwarf: None, #[cfg(feature = "native-only")] embedded: None, #[cfg(windows)] checksums: Default::default(), refused: None, nanoseconds: 0 };
    let told = crate::inform::read(&p.units.iter().map(|r| r.debug).collect::<Vec<_>>(), &mut u)?;
    for (k, &id) in ids.iter().enumerate() {
        let s = p.symbol(id)?;
        let has = |flag: u16| s.flags & flag != 0;
        let mut n = Named {
            name: s.name.into(),
            kind: match s.what { What::Function => Kind::Function, What::Data => Kind::Data, What::Thread => Kind::Thread },
            linkage: (s.home == Home::Form).then_some((
                if open[id as usize] { Linkage::External } else { Linkage::Internal },
                if has(store::PROTECTED) { Visibility::Protected } else { Visibility::Default },
            )),
            weak: s.home != Home::Form && has(store::WEAK),
            data: None,
        };
        if s.home == Home::Form && s.what == What::Function && p.is_data(id)? {
            let d = p.data(id)?;
            let frame = d.section.split_terminator(',').map(|x| x.split_once(':').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))).collect::<Option<_>>().ok_or("a damaged frame")?;
            u.raw.push(Raw { sym: k as u32, code: d.bytes, frame });
        } else if s.home == Home::Form && s.what == What::Function {
            let mut body = Body::default();
            p.body(id, &mut body)?;
            for g in &mut body.syms {
                if let Sym::Global(g) = g {
                    *g = new[*g as usize] as u64;
                }
            }
            let scope = told[p.unit(id) as usize].place(p.number_in_unit(id), &mut body)?;
            let wish = if has(store::ALWAYS) { Wish::Always } else if has(store::NEVER) { Wish::Never } else if has(store::INLINE) { Wish::Hint } else { Wish::None };
            u.functions.push(Function { sym: k as u32, align: s.align, section: s.section.map(Into::into), scope, body: Ok(body), wish });
        } else if s.home == Home::Form {
            let mut d = p.data(id)?;
            // A downstream crate can inline a function unused in its own crate.
            // llvm-cov keeps the first multi-region record, even if it is a stub.
            if has(store::COVERAGE) && d.section == "__llvm_covfun" && !s.name.ends_with('u')
                && let Some(used) = p.find(&format!("{}u", s.name))
                && p.symbol(used)?.flags & store::COVERAGE != 0
            {
                u.symbols.push(n);
                continue;
            }
            d.places.iter_mut().for_each(|x| x.1 = new[x.1 as usize]);
            n.data = Some(cx::Data { bytes: d.bytes, places: d.places, align: s.align as u64, mutable: has(store::MUTABLE), section: (!d.section.is_empty()).then(|| d.section.into_boxed_str()), kept: has(store::USED), coverage: has(store::COVERAGE) });
        }
        u.symbols.push(n);
    }
    for (unit, t) in told.into_iter().enumerate() {
        for (sym, g) in t.globals {
            let id = p.number(unit as u32, sym)?;
            if new[id as usize] != u32::MAX && (p.unit(id), p.number_in_unit(id)) == (unit as u32, sym) {
                u.globals.push((new[id as usize], g));
            }
        }
    }
    Ok(u)
}
