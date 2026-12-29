//! Gives the functions that we refuse a codegen unit of their own, before anything is generated. LLVM then makes that unit
//! and we make the rest, so no object mixes two producers.
//!
//! LLVM's half of a unit holds the refused functions, their own copies of private `#[inline]` functions, and, with
//! optimization, small functions that they call: moved if nobody else calls them, else as `available_externally` copies.
use rustc_data_structures::fx::{FxHashMap, FxHashSet, FxIndexMap, FxIndexSet};
use rustc_hir::attrs::{InlineAttr, Linkage};
use rustc_hir::def_id::DefId;
use rustc_middle::middle::codegen_fn_attrs::CodegenFnAttrFlags as Flags;
use rustc_middle::mir::interpret::{AllocId, GlobalAlloc};
use rustc_middle::mir::visit::Visitor;
use rustc_middle::mir::{ConstOperand, Location, TerminatorKind};
use rustc_middle::mono::{CodegenUnit, CollectionMode, MonoItem, MonoItemData, MonoItemPartitions, Visibility};
use rustc_middle::ty::{self, FloatTy, Instance, Ty, TyCtxt};
use rustc_session::config::OptLevel;
use rustc_span::Symbol;

/// Statements up to which LLVM gets the body of a function that it can also call. Its own limit is about this size.
const SMALL: usize = 100;
const MARK: &str = "-llvm";

pub fn is_llvms(name: Symbol) -> bool {
    name.as_str().ends_with(MARK)
}

pub fn split<'tcx>(tcx: TyCtxt<'tcx>, old: MonoItemPartitions<'tcx>) -> MonoItemPartitions<'tcx> {
    let start = std::time::Instant::now();
    let whole = tcx.sess.opts.optimize != OptLevel::No && tcx.sess.opts.incremental.is_none() && form::switch_os("FILL_UNITS").is_none();
    let joined = whole.then(|| join(tcx, old.codegen_units)).flatten();
    if cfg!(feature = "native-only") {
        // Keep the optimizer's view of the crate without trial-compiling candidates for LLVM.
        return joined.map_or(old, |units| finish(tcx, old, units));
    }
    let mut units = Vec::new();
    let mut changed = joined.is_some();
    for u in joined.as_deref().unwrap_or(old.codegen_units) {
        match split_unit(tcx, u) {
            Some((ours, theirs)) => {
                changed = true;
                units.extend(ours);
                units.push(theirs);
            }
            None => units.push(copy(u, u.name(), u.items().clone())),
        }
    }
    if form::switch_os("FILL_TIMES").is_some() {
        let n: usize = old.codegen_units.iter().map(|u| u.items().len()).sum();
        eprintln!("SPLIT {} {n} items {} us", tcx.crate_name(rustc_hir::def_id::LOCAL_CRATE), start.elapsed().as_micros());
    }
    if !changed {
        return old;
    }
    finish(tcx, old, units)
}

fn finish<'tcx>(tcx: TyCtxt<'tcx>, old: MonoItemPartitions<'tcx>, mut units: Vec<CodegenUnit<'tcx>>) -> MonoItemPartitions<'tcx> {
    if !units.iter().any(|u| u.is_primary()) {
        units[0].make_primary();
    }
    units.sort_by(|a, b| a.name().as_str().cmp(b.name().as_str()));
    MonoItemPartitions { codegen_units: tcx.arena.alloc_from_iter(units), all_mono_items: old.all_mono_items }
}

/// Makes one unit of all, so that the optimizer sees the whole crate, LLVM's half gets every small function that it calls, and each
/// `#[inline]` function is made once.
fn join<'tcx>(tcx: TyCtxt<'tcx>, units: &[CodegenUnit<'tcx>]) -> Option<Vec<CodegenUnit<'tcx>>> {
    // Assembly can name symbols that nobody else knows of, so such a unit stays as it is, and so do all names.
    let odd = |u: &CodegenUnit<'tcx>| u.items().keys().any(|i| matches!(i, MonoItem::GlobalAsm(_)));
    let (all, rest): (Vec<_>, Vec<_>) = units.iter().partition(|u| !odd(u) && !u.is_code_coverage_dead_code_cgu());
    if all.len() < 2 {
        return None;
    }
    let mut items: FxIndexMap<MonoItem<'tcx>, MonoItemData> = Default::default();
    for (&x, &d) in all.iter().flat_map(|u| u.items()) {
        items.entry(x).or_insert(d);
    }
    let mut outside: FxHashSet<MonoItem<'tcx>> = Default::default();
    let mut known = !units.iter().any(odd) && !tcx.sess.link_dead_code();
    for x in rest.iter().flat_map(|u| u.items().keys()) {
        outside.insert(*x);
        match used(tcx, *x) {
            Some(to) => outside.extend(to),
            None => known = false,
        }
    }
    if known {
        for (x, d) in &mut items {
            if d.linkage == Linkage::External && d.visibility == Visibility::Hidden && !outside.contains(x) && can_be_private(tcx, *x) {
                (d.linkage, d.visibility) = (Linkage::Internal, Visibility::Default);
            }
        }
    }
    let first = all.iter().find(|u| u.is_primary()).unwrap_or(&all[0]);
    let mut out: Vec<_> = rest.iter().map(|u| copy(u, u.name(), u.items().clone())).collect();
    out.push(copy(first, first.name(), items));
    Some(out)
}
/// Whether nobody outside of the crate can know the name of a hidden item. rustc's `mono_item_visibility` has the same exceptions.
fn can_be_private<'tcx>(tcx: TyCtxt<'tcx>, x: MonoItem<'tcx>) -> bool {
    let id = x.def_id();
    if x.explicit_linkage(tcx).is_some() || tcx.is_entrypoint(id) || tcx.is_reachable_non_generic(id) {
        return false;
    }
    !tcx.def_kind(id).has_codegen_attrs() || !tcx.codegen_fn_attrs(id).flags.intersects(Flags::RUSTC_STD_INTERNAL_SYMBOL | Flags::EXTERNALLY_IMPLEMENTABLE_ITEM | Flags::NAKED | Flags::USED_COMPILER | Flags::USED_LINKER)
}

pub fn copy<'tcx>(u: &CodegenUnit<'tcx>, name: Symbol, items: FxIndexMap<MonoItem<'tcx>, MonoItemData>) -> CodegenUnit<'tcx> {
    let mut n = CodegenUnit::new(name);
    *n.items_mut() = items;
    n.compute_size_estimate();
    n.set_symbol_name(u.symbol_name());
    if u.is_primary() && !is_llvms(name) {
        n.make_primary();
    }
    if u.is_code_coverage_dead_code_cgu() {
        n.make_code_coverage_dead_code_cgu();
    }
    n
}

type Halves<'tcx> = (Option<CodegenUnit<'tcx>>, CodegenUnit<'tcx>);

fn split_unit<'tcx>(tcx: TyCtxt<'tcx>, u: &CodegenUnit<'tcx>) -> Option<Halves<'tcx>> {
    let mut reasons: FxIndexMap<MonoItem<'tcx>, String> = Default::default();
    for (&item, &data) in u.items() {
        if let Some(why) = refusal(tcx, item, data) {
            reasons.insert(item, why);
        }
    }
    if reasons.is_empty() {
        return None;
    }
    // Who uses whom inside this unit. If rustc cannot say, the unit stays whole and goes to LLVM as one.
    let mut uses: FxHashMap<MonoItem<'tcx>, Vec<MonoItem<'tcx>>> = Default::default();
    for &item in u.items().keys() {
        let mut to = used(tcx, item)?;
        to.retain(|x| *x != item && u.items().contains_key(x));
        uses.insert(item, to);
    }
    let optimized = tcx.sess.opts.optimize != OptLevel::No;
    // Code written for a feature of the processor is a hot loop around such instructions. A call to each of them would cost more than
    // the rest of it, so it goes along with an instruction that only LLVM has.
    let special = |x: &MonoItem<'tcx>| matches!(x, MonoItem::Fn(i) if !tcx.codegen_instance_attrs(i.def).target_features.is_empty());
    while optimized {
        let more: Vec<_> = (u.items().keys())
            .filter(|x| !reasons.contains_key(*x) && special(x) && uses[*x].iter().any(|y| reasons.contains_key(y) && u.items()[y].inlined && special(y)))
            .copied()
            .collect();
        if more.is_empty() {
            break;
        }
        more.into_iter().for_each(|x| drop(reasons.insert(x, "uses an instruction of LLVM's".into())));
    }
    let entry = tcx.entry_fn(()).map(|e| e.0);
    let helps = |item: MonoItem<'tcx>, data: &MonoItemData| {
        let MonoItem::Fn(i) = item else { return false };
        optimized && Some(i.def_id()) != entry && (data.size_estimate <= SMALL || matches!(tcx.codegen_instance_attrs(i.def).inline, InlineAttr::Always | InlineAttr::Force { .. }))
    };
    let mut theirs: FxIndexSet<MonoItem<'tcx>> = reasons.keys().copied().collect();
    let mut k = 0;
    while let Some(&item) = theirs.get_index(k) {
        k += 1;
        for &x in &uses[&item] {
            let d = &u.items()[&x];
            if d.inlined || helps(x, d) {
                theirs.insert(x);
            }
        }
    }
    // Ours: everything that is shared or has another user, and the private copies that those need.
    let mut users: FxHashMap<MonoItem<'tcx>, Vec<MonoItem<'tcx>>> = Default::default();
    for (&a, to) in &uses {
        for &b in to {
            users.entry(b).or_default().push(a);
        }
    }
    let private = |d: &MonoItemData| d.linkage == Linkage::Internal;
    // A private function moves if all its users are LLVM's and none of them stays with us as well.
    let mut moved: FxIndexSet<MonoItem<'tcx>> = reasons.keys().copied().collect();
    loop {
        let more: Vec<_> = theirs
            .iter()
            .filter(|x| !moved.contains(*x) && private(&u.items()[*x]) && users.get(*x).is_some_and(|v| v.iter().all(|w| moved.contains(w))))
            .copied()
            .collect();
        if more.is_empty() {
            break;
        }
        moved.extend(more);
    }
    let mut ours: FxIndexSet<MonoItem<'tcx>> = u.items().iter().filter(|(x, d)| !d.inlined && !moved.contains(*x)).map(|(&x, _)| x).collect();
    let mut k = 0;
    while let Some(&item) = ours.get_index(k) {
        k += 1;
        for &x in &uses[&item] {
            if u.items()[&x].inlined && !reasons.contains_key(&x) {
                ours.insert(x);
            }
        }
    }
    let shared = |d: &MonoItemData| MonoItemData { linkage: Linkage::External, visibility: Visibility::Hidden, ..*d };
    let used_by = |half: &FxIndexSet<MonoItem<'tcx>>, x: &MonoItem<'tcx>| users.get(x).is_some_and(|v| v.iter().any(|w| half.contains(w)));
    let mut a = FxIndexMap::default();
    let mut b = FxIndexMap::default();
    for (&x, d) in u.items() {
        let (in_a, in_b) = (ours.contains(&x), theirs.contains(&x));
        // A refused `#[inline]` function has one body for both halves.
        let own = d.inlined && !reasons.contains_key(&x);
        if in_a {
            a.insert(x, if !own && private(d) && used_by(&theirs, &x) { shared(d) } else { *d });
        }
        if in_b {
            let data = match () {
                _ if own => *d,
                _ if in_a => MonoItemData { linkage: Linkage::AvailableExternally, visibility: Visibility::Default, ..*d },
                // Other units have copies of the same `#[inline]` function.
                _ if d.inlined && used_by(&ours, &x) => MonoItemData { linkage: Linkage::WeakODR, visibility: Visibility::Hidden, ..*d },
                _ if private(d) && used_by(&ours, &x) => shared(d),
                _ => *d,
            };
            b.insert(x, data);
        }
    }
    let name = Symbol::intern(&format!("{}{MARK}", u.name()));
    let mut counts: FxIndexMap<&str, usize> = Default::default();
    for why in reasons.values() {
        *counts.entry(why).or_default() += 1;
    }
    for (why, n) in counts {
        crate::log(name.as_str(), n, why);
    }
    if b.len() > reasons.len() {
        crate::log(name.as_str(), b.len() - reasons.len(), "called by those, for inlining");
    }
    let mut theirs = copy(u, name, b);
    theirs.set_symbol_name(Symbol::intern(&format!("{}llvm", u.symbol_name())));
    Some(((!a.is_empty()).then(|| copy(u, u.name(), a)), theirs))
}

/// Why LLVM has to make this item. Only suspects are filled to find out; the rest is found while it is generated.
fn refusal<'tcx>(tcx: TyCtxt<'tcx>, item: MonoItem<'tcx>, data: MonoItemData) -> Option<String> {
    match item {
        MonoItem::GlobalAsm(_) => Some("assembly outside of functions".into()),
        MonoItem::Static(def) => (!tcx.codegen_fn_attrs(def).foreign_item_symbol_aliases.is_empty()).then(|| "a variable with several names".into()),
        MonoItem::Fn(i) => {
            #[cfg(target_os = "windows")]
            if cleanup_is_nontrivial(tcx, i) {
                return Some("a cleanup that runs on unwind on Windows".into());
            }
            if has_tail_calls(tcx, i) {
                // Not tried first, because rustc warns while it goes through one, and then LLVM's turn would warn again.
                return Some("a tail call".into());
            }
            if !suspect(tcx, i) {
                return None;
            }
            let mut one = CodegenUnit::new(Symbol::intern("trial"));
            // A private function without a caller would be dropped before the machine code sees it.
            one.items_mut().insert(item, MonoItemData { linkage: Linkage::External, ..data });
            one.compute_size_estimate();
            crate::unit_module(tcx, tcx.arena.alloc(one)).err()
        }
    }
}
/// Windows has no funclets in our output, so a cleanup block that is not just another resume must be LLVM's.
#[cfg(target_os = "windows")]
fn cleanup_is_nontrivial<'tcx>(tcx: TyCtxt<'tcx>, i: Instance<'tcx>) -> bool {
    use rustc_middle::mir::{BasicBlock, TerminatorKind, UnwindAction};
    let body = tcx.instance_mir(i.def);
    let mut seen = vec![false; body.basic_blocks.len()];
    let mut work: Vec<BasicBlock> = Vec::new();
    for bb in body.basic_blocks.iter() {
        let unwind = match &bb.terminator().kind {
            TerminatorKind::Call { unwind, .. }
            | TerminatorKind::Assert { unwind, .. }
            | TerminatorKind::Drop { unwind, .. }
            | TerminatorKind::FalseUnwind { unwind, .. }
            | TerminatorKind::InlineAsm { unwind, .. } => unwind,
            _ => continue,
        };
        if let UnwindAction::Cleanup(bb) = unwind {
            if !seen[bb.index()] {
                seen[bb.index()] = true;
                work.push(*bb);
            }
        }
    }
    while let Some(bb) = work.pop() {
        match &body.basic_blocks[bb].terminator().kind {
            TerminatorKind::UnwindResume | TerminatorKind::Unreachable => {}
            TerminatorKind::Goto { target } => {
                if !seen[target.index()] {
                    seen[target.index()] = true;
                    work.push(*target);
                }
            }
            _ => return true,
        }
    }
    false
}

fn has_tail_calls<'tcx>(tcx: TyCtxt<'tcx>, i: Instance<'tcx>) -> bool {
    tcx.features().explicit_tail_calls() && tcx.instance_mir(i.def).basic_blocks.iter().any(|b| matches!(b.terminator().kind, TerminatorKind::TailCall { .. }))
}
fn suspect<'tcx>(tcx: TyCtxt<'tcx>, i: Instance<'tcx>) -> bool {
    if cfg!(target_os = "windows") {
        // The Windows backend still refuses many constructs; trial-fill every function so one refusal cannot take its
        // whole codegen unit to LLVM with it.
        return true;
    }
    let a = tcx.codegen_instance_attrs(i.def);
    if !a.target_features.is_empty() || a.link_section.is_some() || a.patchable_function_entry.is_some() || a.instrument_fn.is_some() || !a.foreign_item_symbol_aliases.is_empty() || a.flags.contains(Flags::NAKED) {
        return true;
    }
    let odd = |t: Ty<'tcx>| match t.kind() {
        ty::Float(FloatTy::F16 | FloatTy::F128) => true,
        ty::Adt(d, _) => d.repr().simd(),
        _ => false,
    };
    // Reading every body costs an edit more than it saves: units are small there, and one that turns out to be LLVM's goes to it whole.
    if tcx.sess.opts.incremental.is_some() {
        return false;
    }
    if i.args.types().any(odd) {
        return true;
    }
    let body = tcx.instance_mir(i.def);
    // `f16::MAX as u32` has no local of that type.
    struct Constants<F>(F, bool);
    impl<'tcx, F: Fn(Ty<'tcx>) -> bool> Visitor<'tcx> for Constants<F> {
        fn visit_const_operand(&mut self, c: &ConstOperand<'tcx>, _: Location) {
            self.1 |= (self.0)(c.const_.ty());
        }
    }
    let mut constants = Constants(odd, false);
    constants.visit_body(body);
    constants.1
        || body.local_decls.iter().any(|l| odd(l.ty))
        || body.basic_blocks.iter().any(|b| match &b.terminator().kind {
            TerminatorKind::InlineAsm { .. } | TerminatorKind::TailCall { .. } => true,
            TerminatorKind::Call { func, unwind, .. } => {
                func.const_fn_def().is_some_and(|(def, _)| {
                    tcx.intrinsic(def).is_some_and(|n| n.name.as_str().starts_with("simd_") || n.name.as_str().starts_with("va_"))
                        || tcx.is_foreign_item(def) && tcx.codegen_fn_attrs(def).symbol_name.is_some_and(|n| n.as_str().starts_with("llvm."))
                }) || cfg!(target_os = "windows") && matches!(unwind, rustc_middle::mir::UnwindAction::Terminate(_))
            }
            TerminatorKind::Assert { unwind, .. } => {
                cfg!(target_os = "windows") && matches!(unwind, rustc_middle::mir::UnwindAction::Terminate(_))
            }
            TerminatorKind::Drop { .. } => cfg!(target_os = "windows"),
            _ => false,
        })
}

/// What an item refers to, as rustc's collector sees it.
fn used<'tcx>(tcx: TyCtxt<'tcx>, item: MonoItem<'tcx>) -> Option<Vec<MonoItem<'tcx>>> {
    let mut to = Vec::new();
    match item {
        MonoItem::Fn(i) => to.extend(tcx.items_of_instance((i, CollectionMode::UsedItems)).ok()?.0.iter().map(|s| s.node)),
        MonoItem::Static(def) => {
            let mut seen = FxIndexSet::default();
            let a = tcx.eval_static_initializer(def).ok()?;
            a.inner().provenance().ptrs().values().for_each(|p| reach(tcx, p.alloc_id(), &mut seen, &mut to));
        }
        // Its operands are not asked for here, so a unit with them stays whole.
        MonoItem::GlobalAsm(id) => {
            let rustc_hir::ItemKind::GlobalAsm { asm, .. } = tcx.hir_item(id).kind else { return None };
            if !asm.operands.is_empty() {
                return None;
            }
        }
    }
    Some(to)
}
fn reach<'tcx>(tcx: TyCtxt<'tcx>, id: AllocId, seen: &mut FxIndexSet<AllocId>, to: &mut Vec<MonoItem<'tcx>>) {
    if !seen.insert(id) {
        return;
    }
    let memory = match tcx.global_alloc(id) {
        GlobalAlloc::Function { instance, .. } => return to.push(MonoItem::Fn(instance)),
        GlobalAlloc::Static(def) => return to.push(MonoItem::Static(def as DefId)),
        GlobalAlloc::Memory(m) => m,
        GlobalAlloc::VTable(t, dynamic) => return reach(tcx, tcx.vtable_allocation((t, dynamic.principal().map(|p| tcx.instantiate_bound_regions_with_erased(p)))), seen, to),
        _ => return,
    };
    memory.inner().provenance().ptrs().values().for_each(|p| reach(tcx, p.alloc_id(), seen, to));
}
