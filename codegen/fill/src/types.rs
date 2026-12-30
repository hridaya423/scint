//! Types, namespaces and declarations for the debugger, named and laid out as rustc describes them to LLVM.
use std::sync::Arc;

use object::{Member, Name, Routine, Space, Type, TypeKind, Variants as Parts, Within};
use rustc_abi::{FieldIdx, TagEncoding, VariantIdx, Variants};
use rustc_data_structures::fx::{FxHashMap, FxHashSet};
use rustc_codegen_ssa::debuginfo::type_names::{VTableNameKind, compute_debuginfo_type_name, compute_debuginfo_vtable_name, push_generic_args, push_item_name};
use rustc_codegen_ssa::debuginfo::{tag_base_type, wants_c_like_enum_debuginfo};
use rustc_hir::def::{CtorKind, DefKind};
use rustc_hir::def_id::DefId;
use rustc_index::bit_set::DenseBitSet;
use rustc_middle::dep_graph::{DepKind, DepNodeIndex};
use rustc_middle::ty::layout::{HasTypingEnv, LayoutOf, TyAndLayout};
use rustc_middle::ty::{self, consts::ConstExt as _, CoroutineArgs, CoroutineArgsExt, GenericArgsRef, Instance, Ty, TyCtxt, VariantDef};
use rustc_session::config::DebugInfo;
use rustc_target::callconv::FnAbi;

use crate::cx::Cx;
use crate::value::{V, Val};

const UNSIGNED: u8 = 7;
const SIGNED: u8 = 5;
const FLOAT: u8 = 4;
const BOOLEAN: u8 = 2;
const UTF: u8 = 16;

struct RoutineDef<'tcx> {
    name: String,
    generics: &'tcx ty::Generics,
    owner: Option<DefId>,
    source: Arc<rustc_span::SourceFile>,
    line: u32,
    main: bool,
    external: bool,
}

type Cached<K, V> = FxHashMap<K, (V, DepNodeIndex)>;

/// What is known about the crate's types, namespaces and declarations. All units that one thread fills share it, since most
/// types occur in many of them. Numbers count for the whole crate and depend on the order of the units; nothing that is written does.
pub struct World<'tcx> {
    /// None: not described yet.
    types: Vec<Option<Arc<Type>>>,
    type_of: FxHashMap<Ty<'tcx>, u32>,
    /// What the description was made from. A unit that uses it depends on that too.
    type_reads: Vec<DepNodeIndex>,
    /// Types that still need a description, each with its place in `around`: the types on the way to it.
    undescribed: Vec<(u32, Ty<'tcx>, u32)>,
    /// Each with the one before it. Entry 0 is none.
    around: Vec<(Ty<'tcx>, u32)>,
    /// Where the type stands that is being described.
    inside: u32,
    /// Types without their fields, see `expands`. Which ones that are depends on the way to them, so a unit with such a type
    /// describes all its types for itself: `own` has the numbers and descriptions while it does.
    shortened: FxHashSet<u32>,
    own: Option<(FxHashMap<Ty<'tcx>, u32>, FxHashMap<u32, Arc<Type>>)>,
    spaces: Vec<(Arc<Space>, DepNodeIndex)>,
    space_of: FxHashMap<DefId, u32>,
    definitions: Cached<DefId, RoutineDef<'tcx>>,
    suffixes: Cached<GenericArgsRef<'tcx>, String>,
    short: String,
    routines: FxHashMap<Instance<'tcx>, (Arc<Routine>, DepNodeIndex)>,
}
thread_local! {
    static WORLD: std::cell::RefCell<Option<Box<World<'static>>>> = const { std::cell::RefCell::new(None) };
}
/// Must run on this thread before its compiler session ends.
pub fn forget() {
    WORLD.set(None);
}
impl<'tcx> World<'tcx> {
    pub fn take(tcx: TyCtxt<'tcx>) -> Box<World<'tcx>> {
        // SAFETY: only the lifetime differs. `forget` runs before the session ends, so what is here belongs to the present one.
        let old = unsafe { std::mem::transmute::<Option<Box<World<'static>>>, Option<Box<World<'tcx>>>>(WORLD.take()) };
        old.unwrap_or_else(|| {
            Box::new(World {
                types: Vec::new(),
                type_of: Default::default(),
                type_reads: Vec::new(),
                undescribed: Vec::new(),
                around: vec![(tcx.types.unit, 0)],
                inside: 0,
                shortened: Default::default(),
                own: None,
                spaces: Vec::new(),
                space_of: Default::default(),
                definitions: Default::default(),
                suffixes: Default::default(),
                short: String::new(),
                routines: Default::default(),
            })
        })
    }
    fn put(self: Box<Self>) {
        // SAFETY: as above.
        WORLD.set(Some(unsafe { std::mem::transmute::<Box<World<'tcx>>, Box<World<'static>>>(self) }));
    }
    fn add(&mut self, t: Option<Type>) -> u32 {
        let n = self.types.len() as u32;
        self.types.push(None);
        self.type_reads.push(DepNodeIndex::from_u32(0));
        if let Some(t) = t {
            self.set(n, t);
        }
        n
    }
    fn set(&mut self, n: u32, t: Type) {
        match &mut self.own {
            Some((_, own)) => drop(own.insert(n, Arc::new(t))),
            None => self.types[n as usize] = Some(Arc::new(t)),
        }
    }
    fn get(&self, n: u32) -> &Arc<Type> {
        self.own.as_ref().and_then(|o| o.1.get(&n)).or(self.types[n as usize].as_ref()).unwrap()
    }
}

/// The types and namespaces that a unit needs, in an order that depends on the unit alone.
#[derive(Default)]
pub struct Used {
    pub types: Vec<(u32, Arc<Type>)>,
    pub spaces: Vec<(u32, Arc<Space>)>,
    /// Types that the unit itself names, as they came.
    roots: Vec<u32>,
    root: FxHashSet<u32>,
    routines: FxHashSet<*const Routine>,
}

#[cfg(feature = "native-only")]
pub struct Declarations<'tcx> {
    spaces: FxHashMap<u32, DefId>,
    routines: FxHashMap<usize, (Instance<'tcx>, DepNodeIndex)>,
}

#[cfg(feature = "native-only")]
impl<'tcx> Cx<'tcx> {
    pub fn declarations(&mut self) -> Declarations<'tcx> {
        let w = self.world.get_mut();
        Declarations {
            spaces: w.space_of.drain().map(|(def, n)| (n, def)).collect(),
            routines: w.routines.drain().map(|(instance, (r, reads))| (Arc::as_ptr(&r).addr(), (instance, reads))).collect(),
        }
    }

    /// A short name is interned per thread and a namespace per World.
    /// Reunite repeated instances before emitting any debug info.
    pub fn import_routine(&self, from: &Declarations<'tcx>, r: &mut Arc<Routine>) {
        let (instance, reads) = from.routines[&Arc::as_ptr(r).addr()];
        let known = self.world.borrow().routines.get(&instance).cloned();
        if let Some((known, dep)) = known {
            *r = known;
            self.tcx.dep_graph.read_index(dep);
        } else {
            let decl = Arc::make_mut(r);
            decl.short = decl.short.text.into();
            if let Within::Space(n) = decl.within {
                decl.within = self.space(from.spaces[&n]);
            }
            self.world.borrow_mut().routines.insert(instance, (r.clone(), reads));
        }
        self.use_space(r.within);
    }
}

impl<'tcx> Cx<'tcx> {
    /// Whether variables and types are wanted, not only lines.
    pub fn full(&self) -> bool {
        self.tcx.sess.opts.debuginfo == DebugInfo::Full
    }
    fn add_type(&self, name: impl AsRef<str>, within: Within, kind: TypeKind) -> u32 {
        self.world.borrow_mut().add(Some(Type { name: name.as_ref().into(), within, kind }))
    }
    /// The number of a type that this unit uses.
    pub fn described(&self, t: Ty<'tcx>) -> u32 {
        let n = self.number_of(t);
        self.root(n);
        n
    }
    fn root(&self, n: u32) {
        let mut u = self.used.borrow_mut();
        if u.root.insert(n) {
            u.roots.push(n);
        }
    }
    /// The number of a type. `finish_types` describes it later, so that types may contain themselves.
    fn number_of(&self, t: Ty<'tcx>) -> u32 {
        let t = if let ty::Pat(base, _) = *t.kind() { base } else { t };
        let w = &mut **self.world.borrow_mut();
        if let Some(&n) = w.own.as_ref().map_or(&w.type_of, |o| &o.0).get(&t) {
            return n;
        }
        let n = w.add(None);
        w.own.as_mut().map_or(&mut w.type_of, |o| &mut o.0).insert(t, n);
        w.undescribed.push((n, t, w.inside));
        n
    }
    /// Describes what is new, lists what the unit uses, and leaves the rest of the table for the next unit.
    pub fn finish_types(&self) {
        self.describe_all();
        let mut used = self.list();
        let alone = {
            let w = &mut **self.world.borrow_mut();
            let alone = !w.shortened.is_empty() && used.types.iter().any(|t| w.shortened.contains(&t.0));
            if alone {
                // The numbers of the types that the unit names stay, because variables and declarations have them.
                #[allow(rustc::potential_query_instability, reason = "the order is that of the unit's list")]
                let own: FxHashMap<Ty<'tcx>, u32> = w.type_of.iter().filter(|x| used.root.contains(x.1)).map(|(&t, &n)| (t, n)).collect();
                #[allow(rustc::potential_query_instability, reason = "as above")]
                let back: FxHashMap<u32, Ty<'tcx>> = own.iter().map(|(&t, &n)| (n, t)).collect();
                w.undescribed.extend(used.roots.iter().filter_map(|n| Some((*n, *back.get(n)?, 0))));
                w.own = Some((own, Default::default()));
            }
            alone
        };
        if alone {
            self.describe_all();
            self.used.replace(Used { roots: std::mem::take(&mut used.roots), ..Used::default() });
            used = self.list();
            self.world.borrow_mut().own = None;
        }
        self.used.replace(used);
        self.world.replace(World::take(self.tcx)).put();
    }
    fn describe_all(&self) {
        while let Some((n, t, around)) = { self.world.borrow_mut().undescribed.pop() } {
            self.world.borrow_mut().inside = around;
            let describe = || {
                if let ty::Adt(..) = t.kind() {
                    if self.expands(t, around) {
                        self.world.borrow_mut().shortened.insert(n);
                        // As in stock: the type is known by name and size only.
                        let size = self.layout_of(t).size.bytes();
                        let kind = TypeKind::Fields { union: false, size, members: vec![], params: vec![], variants: None };
                        return Type { name: Name::from(&*compute_debuginfo_type_name(self.tcx, t, false)), within: Within::Unit, kind };
                    }
                    let w = &mut **self.world.borrow_mut();
                    w.around.push((t, around));
                    w.inside = w.around.len() as u32 - 1;
                }
                self.describe(n, t)
            };
            let (d, reads) = self.tcx.dep_graph.with_anon_task(self.tcx, DepKind::TraitSelect, describe);
            let w = &mut **self.world.borrow_mut();
            w.set(n, d);
            if w.own.is_none() {
                w.type_reads[n as usize] = reads;
            }
        }
        self.world.borrow_mut().inside = 0;
    }
    /// Everything that the types named by the unit lead to.
    fn list(&self) -> Used {
        let mut u = self.used.take();
        let w = &**self.world.borrow();
        let mut seen = DenseBitSet::new_empty(w.types.len());
        let mut seen_space = DenseBitSet::new_empty(w.spaces.len());
        let mut open: Vec<u32> = u.roots.iter().rev().copied().collect();
        let space = |mut at: Within, out: &mut Vec<(u32, Arc<Space>)>, seen: &mut DenseBitSet<u32>| {
            while let Within::Space(n) = at
                && seen.insert(n)
            {
                let (s, reads) = &w.spaces[n as usize];
                self.tcx.dep_graph.read_index(*reads);
                out.push((n, s.clone()));
                at = s.within;
            }
        };
        let own = self.used_spaces.take();
        own.iter().for_each(|&s| space(s, &mut u.spaces, &mut seen_space));
        while let Some(n) = open.pop() {
            if !seen.insert(n) {
                continue;
            }
            let t = w.get(n);
            self.tcx.dep_graph.read_index(w.type_reads[n as usize]);
            space(t.within, &mut u.spaces, &mut seen_space);
            let from = open.len();
            t.refers(|m| open.push(m));
            open[from..].reverse();
            u.types.push((n, t.clone()));
        }
        self.used_spaces.replace(own);
        u
    }
    /// Whether `t` contains itself with ever larger parameters, as `struct S<T>(T, *const S<(T, T)>)` does. The rule is stock's.
    fn expands(&self, t: Ty<'tcx>, around: u32) -> bool {
        let w = self.world.borrow();
        let parts = |t: Ty<'tcx>| if let ty::Adt(d, args) = *t.kind() { (d.did(), args) } else { unreachable!() };
        let ((id, args), all) = (parts(t), &w.around);
        let mut at = all[around as usize].1;
        while at != 0 {
            let (before, next) = all[at as usize];
            let (other, old) = parts(before);
            let grows = |(new, old): (Ty<'tcx>, Ty<'tcx>)| {
                let mut k = around;
                new != old
                    && new.contains(old)
                    && std::iter::from_fn(move || (k != at).then(|| { let now = k; k = all[k as usize].1; now })).all(|k| parts(all[k as usize].0).1.types().any(|m| m.contains(old)))
            };
            if id == other && args.iter().zip(old.iter()).filter_map(|(a, b)| a.as_type().zip(b.as_type())).any(grows) {
                return true;
            }
            at = next;
        }
        false
    }
    /// A namespace that this unit uses without a type in it.
    fn use_space(&self, s: Within) -> Within {
        match s {
            Within::Space(_) => self.used_spaces.borrow_mut().push(s),
            Within::Type(n) => self.root(n),
            Within::Unit => {}
        }
        s
    }
    fn space(&self, id: DefId) -> Within {
        if let Some(&n) = self.world.borrow().space_of.get(&id) {
            return Within::Space(n);
        }
        let make = || {
            let within = self.space_around(id);
            let mut name = String::new();
            push_item_name(self.tcx, id, false, &mut name);
            Space { name: Name::from(&*name), within }
        };
        let (s, reads) = self.tcx.dep_graph.with_anon_task(self.tcx, DepKind::TraitSelect, make);
        let w = &mut **self.world.borrow_mut();
        w.spaces.push((Arc::new(s), reads));
        let n = w.spaces.len() as u32 - 1;
        w.space_of.insert(id, n);
        Within::Space(n)
    }
    fn space_around(&self, id: DefId) -> Within {
        self.tcx.def_key(id).parent.map_or(Within::Unit, |index| self.space(DefId { krate: id.krate, index }))
    }
    fn params(&self, generics: &'tcx ty::Generics, args: GenericArgsRef<'tcx>) -> Vec<(Name, u32)> {
        args.iter().take(generics.count()).enumerate().filter_map(|(k, a)| {
            let t = a.as_type()?;
            let name = generics.param_at(k, self.tcx).name;
            let ty = self.tcx.normalize_erasing_regions(self.typing_env(), ty::Unnormalized::new_wip(t));
            Some((name.as_str().into(), self.number_of(ty)))
        }).collect()
    }
    // with_anon_task records the first read. Each later use must depend on the same rustc queries.
    fn cached<'a, K: Eq + std::hash::Hash, V>(&self, map: &'a mut Cached<K, V>, key: K, make: impl FnOnce() -> V) -> &'a V {
        use std::collections::hash_map::Entry;
        match map.entry(key) {
            Entry::Occupied(e) => {
                let (v, reads) = e.into_mut();
                self.tcx.dep_graph.read_index(*reads);
                v
            }
            Entry::Vacant(e) => &e.insert(self.tcx.dep_graph.with_anon_task(self.tcx, DepKind::TraitSelect, make)).0,
        }
    }

    /// The declaration of a function.
    pub fn routine(&self, instance: Instance<'tcx>, abi: &FnAbi<'tcx, Ty<'tcx>>) -> Arc<Routine> {
        let known = self.world.borrow().routines.get(&instance).cloned();
        let (r, reads) = known.unwrap_or_else(|| {
            let new = self.tcx.dep_graph.with_anon_task(self.tcx, DepKind::TraitSelect, || self.new_routine(instance, abi));
            self.world.borrow_mut().routines.insert(instance, new.clone());
            new
        });
        if self.used.borrow_mut().routines.insert(Arc::as_ptr(&r)) {
            self.tcx.dep_graph.read_index(reads);
            self.use_space(r.within);
            r.result.iter().chain(r.params.iter().map(|p| &p.1)).for_each(|&n| self.root(n));
        }
        r
    }
    fn routine_def(&self, id: DefId) -> RoutineDef<'tcx> {
        let tcx = self.tcx;
        let mut name = String::new();
        push_item_name(tcx, id, cfg!(target_os = "windows"), &mut name);
        let (source, line) = self.source(tcx.def_span(id));
        RoutineDef {
            name,
            generics: tcx.generics_of(tcx.typeck_root_def_id(id)),
            owner: tcx.inherent_impl_of_assoc(id),
            source,
            line,
            main: tcx.entry_fn(()).is_some_and(|(main, _)| main == id),
            external: tcx.is_reachable_non_generic(id),
        }
    }
    fn new_routine(&self, instance: Instance<'tcx>, abi: &FnAbi<'tcx, Ty<'tcx>>) -> Arc<Routine> {
        let (tcx, id) = (self.tcx, instance.def_id());
        let mut world = self.world.borrow_mut();
        let World { definitions, suffixes, short, .. } = &mut **world;
        let item = self.cached(definitions, id, || self.routine_def(id));
        let RoutineDef { generics, owner, line, main, external, .. } = *item;
        let file = self.file_name(&item.source);
        // A closure's own arguments do not count.
        let args = if instance.args.len() == generics.count() { instance.args } else { instance.args.truncate_to(tcx, generics) };
        short.clear();
        short.push_str(&item.name);
        if !args.is_empty() {
            let suffix = self.cached(suffixes, args, || {
                let mut text = String::new();
                let normalized = tcx.normalize_erasing_regions(self.typing_env(), ty::Unnormalized::new_wip(args));
                push_generic_args(tcx, normalized, &mut text);
                text
            });
            short.push_str(suffix);
        }
        let short = Name::from(short.as_str());
        drop(world);
        let bare = tcx.sess.opts.debuginfo == DebugInfo::LineTablesOnly;
        // A method stands in its type, a method of a trait in the namespace of its `impl`.
        let own = owner.map(|i| tcx.instantiate_and_normalize_erasing_regions(instance.args, self.typing_env(), tcx.type_of(i)));
        let within = match own.map(|t| (t, t.kind())) {
            _ if bare => Within::Unit,
            Some((t, ty::Adt(def, _))) if !def.is_box() => {
                if self.full() { Within::Type(self.number_of(t)) } else { self.space(def.did()) }
            }
            _ => self.space_around(id),
        };
        Arc::new(Routine {
            name: object::keep(tcx.symbol_name(instance).name),
            short,
            file,
            line: if bare && !cfg!(target_os = "windows") { 0 } else { line },
            within,
            result: (self.full() && !abi.ret.is_ignore()).then(|| self.number_of(abi.ret.layout.ty)),
            params: if self.full() { self.params(generics, args) } else { Vec::new() },
            main,
            external,
        })
    }
    fn source(&self, at: rustc_span::Span) -> (Arc<rustc_span::SourceFile>, u32) {
        let at = at.lo();
        let f = self.tcx.sess.source_map().lookup_source_file(at);
        let line = f.lookup_line(f.relative_position(at)).map_or(0, |l| l as u32 + 1);
        (f, line)
    }
    /// A static variable, if the source gives it a name.
    pub fn global(&self, id: DefId, sym: u32, thread: bool) {
        let tcx = self.tcx;
        if !self.full() || matches!(tcx.def_kind(id), DefKind::Static { nested: true, .. }) {
            return;
        }
        let instance = Instance::mono(tcx, id);
        let (source, line) = self.source(rustc_span::hygiene::walk_chain_collapsed(tcx.def_span(id), rustc_span::DUMMY_SP));
        let file = self.file_name(&source);
        let g = object::Global {
            name: object::keep(tcx.symbol_name(instance).name),
            short: tcx.item_name(id).as_str().into(),
            file,
            line,
            within: self.use_space(self.space_around(id)),
            ty: self.described(instance.ty(tcx, self.typing_env())),
            thread,
            external: tcx.is_reachable_non_generic(id),
        };
        self.globals.borrow_mut().push((sym, g));
    }
    /// The table of a trait object: gdb finds the type behind a `dyn` through it.
    pub fn table(&self, t: Ty<'tcx>, of: Option<ty::ExistentialTraitRef<'tcx>>, at: Val) {
        let V::Sym(sym, _) = at.v else { return };
        if !self.full() {
            return;
        }
        let tcx = self.tcx;
        let entries = of.map_or(TyCtxt::COMMON_VTABLE_ENTRIES, |r| tcx.vtable_entries(tcx.erase_and_anonymize_regions(r.with_self_ty(tcx, t))));
        let (address, number) = (self.described(Ty::new_imm_ptr(tcx, tcx.types.unit)), self.described(tcx.types.usize));
        let member = |(k, e): (usize, &ty::VtblEntry<'tcx>)| {
            let (name, ty) = match e {
                ty::VtblEntry::MetadataDropInPlace => ("drop_in_place".into(), address),
                ty::VtblEntry::MetadataSize => ("size".into(), number),
                ty::VtblEntry::MetadataAlign => ("align".into(), number),
                ty::VtblEntry::Method(_) => (Name::from(&*format!("__method{k}")), address),
                ty::VtblEntry::TraitVPtr(_) => (Name::from(&*format!("__super_trait_ptr{k}")), address),
                ty::VtblEntry::Vacant => return None,
            };
            Some(Member { name, ty, at: k as u64 * 8 })
        };
        let kind = TypeKind::Table { of: self.described(t), size: entries.len() as u64 * 8, members: entries.iter().enumerate().filter_map(member).collect() };
        let ty = self.add_type(compute_debuginfo_vtable_name(tcx, t, of, VTableNameKind::Type), Within::Unit, kind);
        self.root(ty);
        let short = compute_debuginfo_vtable_name(tcx, t, of, VTableNameKind::GlobalVariable);
        let g = object::Global { name: "", short: Name::from(&*short), file: "".into(), line: 0, within: Within::Unit, ty, thread: false, external: false };
        self.globals.borrow_mut().push((sym, g));
    }

    fn member(&self, name: impl AsRef<str>, l: TyAndLayout<'tcx>, at: u64) -> Member {
        Member { name: name.as_ref().into(), ty: self.number_of(l.ty), at }
    }
    fn fields_of(&self, v: &VariantDef, l: TyAndLayout<'tcx>) -> Vec<Member> {
        let name = |k: usize| if v.ctor_kind() == Some(CtorKind::Fn) { format!("__{k}").into() } else { std::borrow::Cow::from(v.fields[FieldIdx::from_usize(k)].name.as_str().to_owned()) };
        (0..l.fields.count()).map(|k| self.member(name(k), l.field(self, k), l.fields.offset(k).bytes())).collect()
    }
    fn captured(&self, id: DefId, types: &[Ty<'tcx>], l: TyAndLayout<'tcx>) -> Vec<Member> {
        let names = self.tcx.closure_saved_names_of_captured_variables(id);
        types.iter().zip(names.iter()).enumerate().map(|(k, (&t, name))| self.member(name.as_str(), self.layout_of(t), l.fields.offset(k).bytes())).collect()
    }

    fn describe(&self, n: u32, t: Ty<'tcx>) -> Type {
        let tcx = self.tcx;
        let named = |qualified| compute_debuginfo_type_name(tcx, t, qualified);
        let fields = |size: u64, members, params| TypeKind::Fields { union: false, size, members, params, variants: None };
        let base = |encoding| (named(false), Within::Unit, TypeKind::Base { encoding, size: self.layout_of(t).size.bytes() as u8 });
        let (name, within, kind) = match *t.kind() {
            ty::Never | ty::Uint(_) => base(UNSIGNED),
            ty::Tuple(e) if e.is_empty() => base(UNSIGNED),
            ty::Bool => base(BOOLEAN),
            ty::Char => base(UTF),
            ty::Int(_) => base(SIGNED),
            ty::Float(_) => base(FLOAT),
            ty::Array(of, count) => (String::new(), Within::Unit, TypeKind::Array { of: self.number_of(of), count: count.try_to_target_usize(tcx) }),
            ty::Slice(of) => (String::new(), Within::Unit, TypeKind::Array { of: self.number_of(of), count: None }),
            ty::Str => (String::new(), Within::Unit, TypeKind::Array { of: self.number_of(tcx.types.u8), count: None }),
            ty::Dynamic(..) => (named(true), Within::Unit, fields(0, vec![], vec![])),
            ty::Foreign(id) => (named(false), self.space_around(id), fields(0, vec![], vec![])),
            ty::RawPtr(to, _) | ty::Ref(_, to, _) => return self.describe_pointer(t, to),
            ty::Adt(def, args) if def.is_box() && args.get(1).is_none_or(|a| self.layout_of(a.expect_ty()).is_1zst()) => return self.describe_pointer(t, t.expect_boxed_ty()),
            ty::FnDef(..) | ty::FnPtr(..) => {
                let s = tcx.normalize_erasing_late_bound_regions(self.typing_env(), t.fn_sig(tcx));
                let arguments = s.inputs().iter().map(|&a| self.number_of(a)).collect();
                let result = (!s.output().is_unit()).then(|| self.number_of(s.output()));
                (named(false), Within::Unit, TypeKind::Pointer(self.add_type(String::new(), Within::Unit, TypeKind::Routine { result, arguments })))
            }
            ty::Closure(id, _) | ty::CoroutineClosure(id, _) => {
                let types = match *t.kind() {
                    ty::Closure(_, args) => args.as_closure().upvar_tys(),
                    ty::CoroutineClosure(_, args) => args.as_coroutine_closure().upvar_tys(),
                    _ => unreachable!(),
                };
                let l = self.layout_of(t);
                (named(false), self.space_around(id), fields(l.size.bytes(), self.captured(id, types, l), vec![]))
            }
            ty::Tuple(e) => {
                let l = self.layout_of(t);
                let members = e.iter().enumerate().map(|(k, f)| self.member(format!("__{k}"), self.layout_of(f), l.fields.offset(k).bytes())).collect();
                (named(false), Within::Unit, fields(l.size.bytes(), members, vec![]))
            }
            ty::Coroutine(id, args) => {
                let (l, state) = (self.layout_of(t), tcx.coroutine_layout(id, args).unwrap());
                let common = self.captured(id, args.as_coroutine().upvar_tys(), l);
                let count = if let Variants::Multiple { variants, .. } = &l.variants { variants.len() } else { 0 };
                let variant = |k: usize| {
                    let v = VariantIdx::from_usize(k);
                    let of = l.for_variant(self, v);
                    let mut members: Vec<Member> = (0..of.fields.count())
                        .map(|f| {
                            let saved = state.variant_fields[v][FieldIdx::from_usize(f)];
                            let name = state.field_tys[saved].debuginfo_name.map_or_else(|| format!("__{f}"), |s| s.to_string());
                            self.member(name, of.field(self, f), of.fields.offset(f).bytes())
                        })
                        .collect();
                    members.extend(common.iter().cloned());
                    let ty = self.add_type(CoroutineArgs::variant_name(v), Within::Type(n), fields(l.size.bytes(), members, vec![]));
                    (Name::from(&*k.to_string()), v, ty)
                };
                let variants = Some(self.variants(l, "__state", (0..count).map(variant).collect()));
                (named(false), self.space_around(id), TypeKind::Fields { union: false, size: l.size.bytes(), members: vec![], params: vec![], variants })
            }
            ty::Adt(def, args) => {
                let l = self.layout_of(t);
                let within = self.space_around(def.did());
                let params = if args.types().next().is_some() { self.params(tcx.generics_of(def.did()), args) } else { Vec::new() };
                let size = l.size.bytes();
                let kind = if !def.is_enum() {
                    TypeKind::Fields { union: def.is_union(), size, members: self.fields_of(def.non_enum_variant(), l), params, variants: None }
                } else if wants_c_like_enum_debuginfo(tcx, l) {
                    let tag = tag_base_type(tcx, l);
                    let bits = self.layout_of(tag).size;
                    let signed = tag.is_signed();
                    let names = def.discriminants(tcx).map(|(v, d)| (def.variant(v).name.as_str().into(), extended(bits, d.val, signed))).collect();
                    TypeKind::Enumeration { of: self.number_of(tag), size: bits.bytes(), signed, names }
                } else {
                    let variant = |v: VariantIdx| {
                        let of = def.variant(v);
                        let kind = fields(size, self.fields_of(of, l.for_variant(self, v)), params.clone());
                        (of.name.as_str().into(), v, self.add_type(of.name.as_str(), Within::Type(n), kind))
                    };
                    let variants = Some(self.variants(l, "", def.variant_range().map(variant).collect()));
                    TypeKind::Fields { union: false, size, members: vec![], params: vec![], variants }
                };
                (named(false), within, kind)
            }
            ty::UnsafeBinder(inner) => {
                let l = self.layout_of(tcx.instantiate_bound_regions_with_erased(inner.into()));
                (named(true), Within::Unit, fields(l.size.bytes(), vec![self.member("inner", l, 0)], vec![]))
            }
            _ => rustc_span::bug!("a type without a description: {t:?}"),
        };
        Type { name: Name::from(&*name), within, kind }
    }
    fn describe_pointer(&self, t: Ty<'tcx>, to: Ty<'tcx>) -> Type {
        let tcx = self.tcx;
        let name = Name::from(&*compute_debuginfo_type_name(tcx, t, true));
        let of = self.number_of(match *to.kind() {
            ty::Slice(e) => e,
            ty::Str => tcx.types.u8,
            _ => to,
        });
        let l = self.layout_of(Ty::new_mut_ptr(tcx, to));
        if l.size.bytes() == 8 {
            return Type { name, within: Within::Unit, kind: TypeKind::Pointer(of) };
        }
        let names = match tcx.struct_tail_for_codegen(to, self.typing_env()).kind() {
            ty::Dynamic(..) => ["pointer", "vtable"],
            _ => ["data_ptr", "length"],
        };
        let address = self.add_type(String::new(), Within::Unit, TypeKind::Pointer(of));
        let members = vec![Member { name: names[0].into(), ty: address, at: 0 }, self.member(names[1], l.field(self, 1), 8)];
        Type { name, within: Within::Unit, kind: TypeKind::Fields { union: false, size: 16, members, params: vec![], variants: None } }
    }
    fn variants(&self, l: TyAndLayout<'tcx>, tag_name: &str, all: Vec<(Name, VariantIdx, u32)>) -> Parts {
        let Variants::Multiple { tag, tag_encoding, tag_field, .. } = &l.variants else {
            return Parts { tag: None, signed: false, all: all.into_iter().map(|(name, _, ty)| (name, None, ty)).collect() };
        };
        let base = tag_base_type(self.tcx, l);
        let (signed, size) = (base.is_signed(), tag.size(self));
        let value = |v: VariantIdx| match tag_encoding {
            TagEncoding::Direct => Some(extended(size, l.ty.discriminant_for_variant(self.tcx, v).unwrap().val, signed)),
            TagEncoding::Niche { untagged_variant, .. } if v == *untagged_variant => None,
            TagEncoding::Niche { niche_variants, niche_start, .. } => {
                Some(extended(size, (v.as_u32() as u128).wrapping_sub(niche_variants.start.as_u32() as u128).wrapping_add(*niche_start), signed))
            }
        };
        let tag = Member { name: tag_name.into(), ty: self.number_of(base), at: l.fields.offset(tag_field.as_usize()).bytes() };
        Parts { tag: Some(tag), signed, all: all.into_iter().map(|(name, v, ty)| (name, value(v), ty)).collect() }
    }
}

fn extended(size: rustc_abi::Size, v: u128, signed: bool) -> u128 {
    if signed { size.sign_extend(v) as u128 } else { size.truncate(v) }
}
