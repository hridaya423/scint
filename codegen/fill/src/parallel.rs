//! Lower contiguous parts of an optimized unit in the frontend pool. Publish the
//! symbols in source order before optimizing the combined call graph.
use rustc_data_structures::fx::FxHashMap;
use rustc_data_structures::sync::par_map;
use rustc_hir::def_id::DefId;
use rustc_middle::middle::codegen_fn_attrs::CodegenFnAttrFlags;
use rustc_middle::mono::{CodegenUnit, MonoItem};
use rustc_middle::ty::TyCtxt;
use rustc_session::config::{DebugInfo, OptLevel};

use crate::cx::{Cx, Function, Named, Place, Raw, Scope};
use crate::types::Declarations;
use crate::{Item, define, predefine};

#[derive(Clone, Copy, Eq, PartialEq, Hash)]
enum Local {
    Allocation(usize),
    Import(DefId),
}

struct Part<'tcx> {
    declared: usize,
    symbols: Vec<Named>,
    functions: Vec<Function>,
    local: FxHashMap<u32, Local>,
    raw: FxHashMap<u32, Raw>,
    places: Vec<Place>,
    scopes: Vec<Scope>,
    declarations: Declarations<'tcx>,
    scripts: Vec<u8>,
    refused: Option<&'static str>,
}

fn lower<'tcx>(tcx: TyCtxt<'tcx>, unit: &'tcx CodegenUnit<'tcx>, items: &[Item<'tcx>]) -> Part<'tcx> {
    let mut cx = Cx::with_capacity(tcx, unit, items.len());
    predefine(&mut cx, items);
    let declared = cx.symbols.get_mut().len();
    define(&mut cx, items);
    let declarations = cx.declarations();
    assert!(cx.variables.get_mut().is_empty() && cx.watched.get_mut().is_empty() && cx.globals.get_mut().is_empty());
    let symbols = cx.symbols.into_inner();
    // These interned allocation addresses are compared only within this TyCtxt.
    let mut local: FxHashMap<_, _> = cx.allocations.into_inner().into_iter().map(|(a, id)| (id, Local::Allocation(a.addr()))).collect();
    for (def, id) in cx.statics.into_inner() {
        if id as usize >= declared && symbols[id as usize].data.is_some() {
            local.insert(id, Local::Import(def));
        }
    }
    Part {
        declared, symbols, functions: cx.done.into_inner(), local,
        raw: cx.raw.into_inner().into_iter().map(|r| (r.sym, r)).collect(),
        declarations, places: cx.places.into_inner(), scopes: cx.scopes.into_inner(),
        scripts: cx.scripts.into_inner(), refused: cx.llvm.get(),
    }
}

fn merge<'tcx>(cx: &mut Cx<'tcx>, mut part: Part<'tcx>, known: &mut FxHashMap<Local, u32>) {
    let scope = cx.scopes.get_mut().len() as u32;
    // Every part has its own sentinel for an unknown source location.
    let place = (cx.places.get_mut().len() - 1) as u32;
    for mut s in part.scopes {
        match &mut s {
            Scope::Function(r) => cx.import_routine(&part.declarations, r),
            Scope::Block { parent } | Scope::File { parent, .. } => *parent += scope,
        }
        cx.scopes.get_mut().push(s);
    }
    for mut p in part.places.into_iter().skip(1) {
        p.scope += scope;
        if p.inlined_at != 0 {
            p.inlined_at += place;
        }
        cx.places.get_mut().push(p);
    }
    if !part.scripts.is_empty() {
        *cx.scripts.get_mut() = part.scripts;
    }
    let mut ids = Vec::with_capacity(part.symbols.len());
    let mut data = Vec::new();
    for (i, mut symbol) in part.symbols.into_iter().enumerate() {
        let n = i as u32;
        let id = if i >= part.declared && symbol.data.is_some() {
            let add = || {
                symbol.name = format!(".Lanon.{}", cx.symbols.get_mut().len());
                let id = cx.add_symbol(symbol);
                data.push(id);
                id
            };
            match part.local.get(&n) {
                Some(&key) => *known.entry(key).or_insert_with(add),
                // const_str creates a fresh private constant for each panic message.
                None => add(),
            }
        } else if let Some(mut r) = part.raw.remove(&n) {
            if let Some(old) = cx.raw.get_mut().iter().find(|old| old.code == r.code) {
                old.sym
            } else {
                symbol.name = format!(".Lasm.{}", cx.raw.get_mut().len());
                let id = cx.add_symbol(symbol);
                r.sym = id;
                cx.raw.get_mut().push(r);
                id
            }
        } else {
            let id = cx.outside(&symbol.name, symbol.kind);
            let out = &mut cx.symbols.get_mut()[id as usize];
            out.weak |= symbol.weak;
            if let Some(value) = symbol.data {
                out.data = Some(value);
                data.push(id);
            }
            id
        };
        ids.push(id);
    }
    assert!(part.raw.is_empty());
    for id in data {
        for (_, target, _) in &mut cx.symbols.get_mut()[id as usize].data.as_mut().unwrap().places {
            *target = ids[*target as usize];
        }
    }
    for mut f in part.functions {
        f.sym = ids[f.sym as usize];
        f.scope = f.scope.map(|s| s + scope);
        if let Ok(body) = &mut f.body {
            if place != 0 {
                for p in &mut body.place {
                    if *p != 0 {
                        *p += place;
                    }
                }
            }
            for sym in &mut body.syms {
                if let form::Sym::Global(id) = sym {
                    *id = u64::from(ids[*id as usize]);
                }
            }
        }
        cx.done.get_mut().push(f);
    }
    if part.refused.is_some() {
        cx.llvm.set(part.refused);
    }
}

pub fn fill<'tcx>(tcx: TyCtxt<'tcx>, unit: &'tcx CodegenUnit<'tcx>, items: &[Item<'tcx>]) -> Option<Cx<'tcx>> {
    let opts = &tcx.sess.opts;
    let threads = opts.jobs.frontend?.get();
    if threads < 2 || opts.optimize == OptLevel::No || opts.incremental.is_some() || tcx.dep_graph.is_fully_enabled()
        || opts.debuginfo == DebugInfo::Full || items.len() < 64 || tcx.sess.instrument_coverage()
    {
        return None;
    }
    let size = items.iter().map(|(_, data)| data.size_estimate).sum::<usize>();
    if size < 4096 || items.iter().any(|(item, _)| match item {
        MonoItem::Fn(instance) => tcx.codegen_instance_attrs(instance.def).flags.contains(CodegenFnAttrFlags::NAKED),
        MonoItem::Static(_) => false,
        MonoItem::GlobalAsm(_) => true,
    }) {
        return None;
    }
    let target = size.div_ceil(threads.min(items.len()) * 2).max(2048);
    let mut chunks = Vec::new();
    let (mut start, mut weight) = (0, 0);
    for (i, (_, data)) in items.iter().enumerate() {
        weight += data.size_estimate;
        if weight >= target {
            chunks.push(&items[start..=i]);
            start = i + 1;
            weight = 0;
        }
    }
    if start != items.len() {
        chunks.push(&items[start..]);
    }
    let parts: Vec<_> = par_map(chunks, |chunk| lower(tcx, unit, chunk));
    let mut cx = Cx::new(tcx, unit);
    for p in &parts {
        for n in &p.symbols[..p.declared] {
            let id = cx.outside(&n.name, n.kind);
            cx.symbols.get_mut()[id as usize].linkage = n.linkage;
        }
    }
    let mut known = FxHashMap::default();
    for p in parts {
        merge(&mut cx, p, &mut known);
    }
    Some(cx)
}
