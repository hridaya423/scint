//! One codegen unit: its types, symbols, constants and signatures, and the function that is being filled.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use form::draft::Draft;
use form::{Arg, Body, Conv, How, NO_RETURN, NO_UNWIND, Ref, VARIADIC};
use rustc_abi::{AddressSpace, Align, BackendRepr, CanonAbi, FieldsShape, HasDataLayout, Primitive, Reg, RegKind, Scalar as Held, Size, TargetDataLayout, WrappingRange, X86Call};
use rustc_ast::{InlineAsmOptions, InlineAsmTemplatePiece};
use rustc_codegen_ssa::common::TypeKind;
use rustc_codegen_ssa::traits::*;
use rustc_data_structures::fx::{FxHashMap, FxIndexSet};
use rustc_hir::attrs::Linkage;
use rustc_hir::def_id::DefId;
use rustc_middle::middle::codegen_fn_attrs::CodegenFnAttrFlags;
use rustc_middle::mir::interpret::{ConstAllocation, GlobalAlloc, Scalar};
use rustc_middle::mono::{CodegenUnit, Visibility};
use rustc_middle::ty::layout::{FnAbiError, FnAbiOfHelpers, FnAbiRequest, HasTyCtxt, HasTypingEnv, LayoutError, LayoutOfHelpers, TyAndLayout, codegen_handle_fn_abi_err};
use rustc_middle::ty::{self, ExistentialTraitRef, Instance, Ty, TyCtxt};
use rustc_session::{PointerAuthSchema, Session};
use rustc_span::{DUMMY_SP, Span, Symbol};
use rustc_target::callconv::{ArgAttribute, ArgAttributes, ArgExtension, CastTarget, FnAbi, IndirectMode, PassMode};
use rustc_target::spec::{HasTargetSpec, HasX86AbiOpt, Target, X86Abi};

use crate::value::{Wide, Shape, T, V, Val};

/// A signature: what the form needs, and how rustc's own values are made of it.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Signature {
    pub conv: Conv,
    pub flags: u8,
    pub args: Vec<Arg>,
    pub results: Vec<Arg>,
    /// The types of the parameters as rustc counts them.
    pub params: Vec<T>,
    pub ret: T,
    /// Which of `args` are pointers that rustc calls `noalias`.
    pub alone: Vec<u32>,
    /// Which are never null.
    pub real: Vec<u32>,
    /// Arguments with the first and last value that they may have, which can wrap around.
    pub ranges: Vec<(u32, WrappingRange)>,
    /// Why no such call can be made here.
    pub refused: Option<&'static str>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Function,
    Data,
    Thread,
}

#[derive(Clone, Debug)]
pub struct Data {
    pub bytes: Vec<u8>,
    /// Offset, symbol, what to add.
    pub places: Vec<(u32, u32, i64)>,
    pub align: u64,
    pub mutable: bool,
    pub section: Option<Box<str>>,
    /// The linker must keep it. (`#[used(compiler)]` needs nothing here, because we drop no variables.)
    pub kept: bool,
    pub coverage: bool,
}

#[derive(Clone, Debug)]
pub struct Named {
    pub name: String,
    pub kind: Kind,
    /// None: defined elsewhere.
    pub linkage: Option<(Linkage, Visibility)>,
    pub weak: bool,
    pub data: Option<Data>,
}

pub struct Function {
    pub sym: u32,
    pub align: u32,
    pub section: Option<Box<str>>,
    pub scope: Option<u32>,
    pub body: Result<Body, String>,
    pub wish: opt::inline::Wish,
}

#[derive(Default)]
pub struct Filling {
    pub sym: Option<u32>,
    /// Its own entry in `Cx::scopes`.
    pub scope: Option<u32>,
    pub draft: Draft,
    pub params: Vec<Val>,
    pub refused: Option<String>,
    /// Which entry of the body's table a signature of the unit has.
    pub sigs: Vec<(u32, Ref)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Place {
    pub scope: u32,
    pub inlined_at: u32,
    pub line: u32,
    pub column: u32,
}

#[derive(Clone, Debug)]
pub enum Scope {
    Function(std::sync::Arc<object::Routine>),
    Block { parent: u32 },
    File { parent: u32, file: std::sync::Arc<str> },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Variable<N = Symbol> {
    pub name: N,
    /// Its place in `Unit::types`.
    pub ty: u32,
    pub scope: u32,
    /// From 1; 0 is a local.
    pub argument: u32,
    pub line: u32,
}

/// What `Op::Watch` says: where a variable, or a part of it, is from there on.
#[derive(Clone, Debug)]
pub struct Watched {
    pub variable: u32,
    /// The call through which it was inlined, as in `Place`.
    pub inlined_at: u32,
    /// Added to the operand's address. Then, for each of `more`: load an address from there and add this.
    pub offset: i64,
    pub more: Vec<u64>,
    /// Bytes of the variable; none for all of it.
    pub part: Option<(u64, u64)>,
}

/// A function that is only bytes, see `asm.rs`.
pub struct Raw {
    pub sym: u32,
    pub code: Vec<u8>,
    /// From which byte on the frame has which size.
    pub frame: Vec<(u32, u32)>,
}

#[derive(Default)]
pub struct Assembly {
    pub count: u32,
    #[cfg(feature = "native-only")]
    pub source: String,
    #[cfg(feature = "native-only")]
    pub local: Vec<String>,
    #[cfg(feature = "native-only")]
    pub assembled: Option<Vec<u8>>,
}

pub struct Cx<'tcx> {
    pub raw: RefCell<Vec<Raw>>,
    pub tcx: TyCtxt<'tcx>,
    pub unit: &'tcx CodegenUnit<'tcx>,
    #[cfg(all(feature = "native-only", target_arch = "x86_64"))]
    target_needs: u32,
    #[cfg(all(target_arch = "aarch64", target_os = "macos"))]
    lse: bool,
    #[cfg(feature = "native-only")]
    pub counters: RefCell<FxHashMap<Instance<'tcx>, u32>>,
    pub shapes: RefCell<FxIndexSet<Shape>>,
    pub sigs: RefCell<FxIndexSet<Signature>>,
    pub sig_of: RefCell<FxHashMap<*const (), u32>>,
    pub parts: RefCell<Vec<Val>>,
    pub symbols: RefCell<Vec<Named>>,
    pub by_name: RefCell<FxHashMap<String, u32>>,
    pub functions: RefCell<FxHashMap<Instance<'tcx>, u32>>,
    pub statics: RefCell<FxHashMap<DefId, u32>>,
    pub allocations: RefCell<FxHashMap<*const (), u32>>,
    pub vtables: RefCell<FxHashMap<(Ty<'tcx>, Option<ExistentialTraitRef<'tcx>>), Val>>,
    pub filling: RefCell<Filling>,
    pub done: RefCell<Vec<Function>>,
    /// What `fields` answers, by shape; entry 0 is an integer of two registers.
    fields_of: RefCell<Vec<Option<Option<Rc<[(u32, T)]>>>>>,
    /// Room for the registers and the operands of a call.
    pub flat: RefCell<Vec<Val>>,
    pub words: RefCell<Vec<u32>>,
    pub places: RefCell<Vec<Place>>,
    /// Places of calls that were inlined: equal ones must have one number, because blocks are told apart by them.
    pub calls: RefCell<FxHashMap<Place, u32>>,
    pub last_call: Cell<(u32, u32)>,
    /// The last one asked for: scope, call, position, number.
    pub last_place: Cell<(u32, u32, u32, u32)>,
    pub scopes: RefCell<Vec<Scope>>,
    #[cfg(windows)]
    pub checksums: RefCell<object::Checksums>,
    /// Names as text, by the address of the file, which the source map keeps alive.
    pub files: RefCell<FxHashMap<*const rustc_span::SourceFile, std::sync::Arc<str>>>,
    /// For the debugger.
    pub world: RefCell<Box<crate::types::World<'tcx>>>,
    pub used: RefCell<crate::types::Used>,
    pub used_spaces: RefCell<Vec<object::Within>>,
    pub globals: RefCell<Vec<(u32, object::Global)>>,
    pub variables: RefCell<FxIndexSet<Variable>>,
    pub watched: RefCell<Vec<Watched>>,
    pub scripts: RefCell<Vec<u8>>,
    /// The file of the last position.
    pub last_file: RefCell<Option<std::sync::Arc<rustc_span::SourceFile>>>,
    pub assembly: RefCell<Assembly>,
    /// Functions that the source wants at a multiple of more than 16 bytes.
    pub aligned: RefCell<FxHashMap<u32, u32>>,
    pub sections: FxHashMap<u32, Box<str>>,
    wish: Vec<opt::inline::Wish>,
    /// Functions that may use AVX.
    pub avx: RefCell<rustc_data_structures::fx::FxHashSet<u32>>,
    /// `form::Body::needs` of the functions that have any.
    pub needs: RefCell<rustc_data_structures::fx::FxHashMap<u32, u32>>,
    /// Why the whole unit has to be LLVM's.
    pub llvm: Cell<Option<&'static str>>,
}

/// Windows has no funclets here: blocks that only the unwinder would enter may only jump or stop. Anything else in them
/// (a drop, a call, a store) needs LLVM.
#[cfg(target_os = "windows")]
fn unwinding_cleanups_are_trivial(b: &Body) -> bool {
    let mut seen = vec![false; b.blocks.len()];
    let mut work = vec![0usize];
    if seen.is_empty() {
        return true;
    }
    seen[0] = true;
    while let Some(k) = work.pop() {
        let block = b.blocks[k];
        if block.start == block.end {
            continue;
        }
        let last = &b.insts[block.end as usize - 1];
        b.edges(last, |to, _, _, _| {
            if let Some(s) = seen.get_mut(to as usize) && !*s {
                *s = true;
                work.push(to as usize);
            }
        });
    }
    for (k, block) in b.blocks.iter().enumerate() {
        if seen[k] {
            continue;
        }
        for i in &b.insts[block.start as usize..block.end as usize] {
            if !matches!(i.op, form::Op::Jump | form::Op::Branch | form::Op::Switch | form::Op::Never | form::Op::Live | form::Op::Dead) {
                return false;
            }
        }
    }
    true
}

impl<'tcx> Cx<'tcx> {
    pub fn new(tcx: TyCtxt<'tcx>, unit: &'tcx CodegenUnit<'tcx>) -> Self {
        Self::with_capacity(tcx, unit, unit.items().len())
    }
    pub fn with_capacity(tcx: TyCtxt<'tcx>, unit: &'tcx CodegenUnit<'tcx>, count: usize) -> Self {
        Cx {
            tcx,
            unit,
            #[cfg(all(target_arch = "aarch64", target_os = "macos"))]
            lse: tcx.sess.internal_target_features.iter().any(|f| f.as_str() == "lse"),
            #[cfg(all(feature = "native-only", target_arch = "x86_64"))]
            target_needs: tcx.sess.internal_target_features.iter().fold(0, |n, f| n | crate::vectors::needs(f.as_str())),
            #[cfg(feature = "native-only")]
            counters: RefCell::default(),
            shapes: Default::default(),
            sigs: Default::default(),
            sig_of: RefCell::new(FxHashMap::with_capacity_and_hasher(count, Default::default())),
            parts: Default::default(),
            symbols: RefCell::new(Vec::with_capacity(2 * count)),
            by_name: RefCell::new(FxHashMap::with_capacity_and_hasher(2 * count, Default::default())),
            functions: RefCell::new(FxHashMap::with_capacity_and_hasher(count, Default::default())),
            statics: Default::default(),
            allocations: Default::default(),
            vtables: Default::default(),
            filling: Default::default(),
            done: RefCell::new(Vec::with_capacity(count)),
            fields_of: Default::default(),
            flat: Default::default(),
            words: Default::default(),
            places: RefCell::new(vec![Place { scope: u32::MAX, inlined_at: 0, line: 0, column: 0 }]),
            calls: Default::default(),
            last_call: Cell::new((0, 0)),
            last_place: Cell::new((u32::MAX, 0, 0, 0)),
            scopes: Default::default(),
            #[cfg(windows)]
            checksums: Default::default(),
            files: Default::default(),
            world: RefCell::new(crate::types::World::take(tcx)),
            used: Default::default(),
            used_spaces: Default::default(),
            globals: Default::default(),
            watched: Default::default(),
            scripts: Default::default(),
            last_file: Default::default(),
            variables: Default::default(),
            assembly: RefCell::default(),
            aligned: Default::default(),
            sections: Default::default(),
            wish: Vec::with_capacity(count),
            avx: Default::default(),
            needs: Default::default(),
            raw: Default::default(),
            llvm: Cell::new(None),
        }
    }

    pub fn file_name(&self, f: &rustc_span::SourceFile) -> std::sync::Arc<str> {
        self.files.borrow_mut().entry(f).or_insert_with(|| {
            let own = self.tcx.sess.psess.source_map().working_dir().path(rustc_span::RemapPathScopeComponents::DEBUGINFO);
            let path: std::sync::Arc<str> = path_for_debug(&f.name, own).into();
            #[cfg(windows)]
            {
                use rustc_span::SourceFileHashAlgorithm as Hash;
                let kind = match f.src_hash.kind {
                    Hash::Md5 => Some(1),
                    Hash::Sha1 => Some(2),
                    Hash::Sha256 => Some(3),
                    Hash::Blake3 => None,
                };
                let checksum = kind.map(|k| (k, f.src_hash.hash_bytes().to_vec()));
                // Two different sources can be remapped to the same debug path.
                self.checksums.borrow_mut().entry(path.clone()).and_modify(|old| {
                    if *old != checksum { *old = None; }
                }).or_insert(checksum);
            }
            path
        }).clone()
    }
    pub fn shape(&self, s: Shape) -> T {
        T::Shape(self.shapes.borrow_mut().insert_full(s).0 as u32)
    }
    pub fn vector(&self, lane: T, n: u64) -> T {
        let bytes = self.size(lane) * n;
        match lane.lane_type() {
            // On Linux x86-64, a one-lane vector uses the scalar ABI, including GPRs for integers.
            #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
            Some(_) if n == 1 => self.shape(Shape::Vector(lane, n)),
            Some(m) if bytes == 16 => T::Vector(m),
            Some(m) if bytes == 8 => T::Low(m, 8),
            #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
            Some(m) if matches!(bytes, 2 | 4) => T::Low(m, bytes as u8),
            _ => self.shape(Shape::Vector(lane, n)),
        }
    }
    pub fn the_shape(&self, i: u32) -> Shape {
        self.shapes.borrow()[i as usize].clone()
    }
    pub fn size(&self, t: T) -> u64 {
        match t {
            T::Shape(i) => match self.shapes.borrow()[i as usize] {
                Shape::Parts(_, n) => n as u64,
                Shape::Memory(n) => n,
                Shape::Array(e, n) | Shape::Vector(e, n) => self.size(e) * n,
            },
            t => t.bits().div_ceil(8) as u64,
        }
    }
    /// Offset and type of each part, or nothing if the type is no list of registers.
    pub fn fields(&self, t: T) -> Option<Rc<[(u32, T)]>> {
        let i = match t {
            T::Int(65..=128) => 0,
            T::Shape(i) => i as usize + 1,
            _ => return None,
        };
        if let Some(Some(f)) = self.fields_of.borrow().get(i) {
            return f.clone();
        }
        let f = self.new_fields(t);
        let mut all = self.fields_of.borrow_mut();
        if all.len() <= i {
            all.resize(i + 1, None);
        }
        all[i] = Some(f.clone());
        f
    }
    fn new_fields(&self, t: T) -> Option<Rc<[(u32, T)]>> {
        match t {
            T::Int(65..=128) => Some([(0, T::I64), (8, T::I64)].into()),
            T::Shape(i) => match self.the_shape(i) {
                Shape::Parts(f, _) => Some(f),
                #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
                Shape::Vector(e, 1) if e.lane_type().is_some() => Some([(0, e)].into()),
                // Internal vectors use pieces of 16 bytes, independent of the calling convention.
                Shape::Vector(e, n) if matches!(self.size(e) * n, 32 | 64 | 128 | 256 | 512) && e.lane_type().is_some() => {
                    let e = T::Vector(e.lane_type().unwrap());
                    Some((0..self.size(t) as u32 / 16).map(|k| (16 * k, e)).collect())
                }
                Shape::Array(e, n) if n <= 8 => Some((0..n).map(|k| ((k * self.size(e)) as u32, e)).collect()),
                _ => None,
            },
            _ => None,
        }
    }
    pub fn join(&self, ty: T, v: &[Val]) -> Val {
        let mut p = self.parts.borrow_mut();
        p.extend_from_slice(v);
        Val { ty, v: V::Parts((p.len() - v.len()) as u32, v.len() as u32) }
    }
    /// The parts of a value of a type with `fields`.
    pub fn split(&self, v: Val) -> Vec<Val> {
        let f = self.fields(v.ty).unwrap_or_default();
        match v.v {
            V::Parts(at, n) => self.parts.borrow()[at as usize..][..n as usize].to_vec(),
            _ => (0..f.len()).map(|k| self.part(v, &f, k)).collect(),
        }
    }
    /// Part `k` of a value whose type has the fields `f`.
    pub fn part(&self, v: Val, f: &[(u32, T)], k: usize) -> Val {
        let (o, t) = f[k];
        match v.v {
            V::Parts(at, _) => self.parts.borrow()[at as usize + k],
            V::Bits(b) => Val::bits(t, if o >= 16 { 0 } else { b.get() >> (8 * o) }),
            _ => Val::undef(t),
        }
    }
    /// The registers of a value, in order.
    pub fn registers(&self, v: Val, out: &mut Vec<Val>) {
        match v.ty {
            T::Void => {}
            t => match self.fields(t) {
                Some(f) => (0..f.len()).for_each(|k| self.registers(self.part(v, &f, k), out)),
                None => out.push(v),
            },
        }
    }
    /// The other way: a value of type `t` from registers.
    pub fn gather(&self, t: T, r: &mut impl Iterator<Item = Ref>) -> Val {
        if t == T::Void {
            return Val::undef(t);
        }
        match self.fields(t) {
            Some(f) => {
                if let [a, b] = f[..] {
                    let p = [self.gather(a.1, r), self.gather(b.1, r)];
                    return self.join(t, &p);
                }
                let p: Vec<Val> = f.iter().map(|&(_, t)| self.gather(t, r)).collect();
                self.join(t, &p)
            }
            None => r.next().map_or(Val::undef(t), |r| Val::at(t, r)),
        }
    }

    pub fn refuse(&self, why: impl Into<String>) {
        self.filling.borrow_mut().refused.get_or_insert(why.into());
    }

    pub fn add_symbol(&self, n: Named) -> u32 {
        let mut s = self.symbols.borrow_mut();
        let i = s.len() as u32;
        self.by_name.borrow_mut().insert(n.name.clone(), i);
        s.push(n);
        i
    }
    /// A symbol from elsewhere, unless this unit already knows the name.
    pub fn outside(&self, name: &str, kind: Kind) -> u32 {
        if let Some(&i) = self.by_name.borrow().get(name) {
            return i;
        }
        self.add_symbol(Named { name: name.into(), kind, linkage: None, weak: false, data: None })
    }
    pub(crate) fn private_data(&self, d: Data) -> u32 {
        let name = format!(".Lanon.{}", self.symbols.borrow().len());
        self.add_symbol(Named { name, kind: Kind::Data, linkage: Some((Linkage::Internal, Visibility::Default)), weak: false, data: Some(d) })
    }
    pub fn function_symbol(&self, instance: Instance<'tcx>) -> u32 {
        *self.functions.borrow_mut().entry(instance).or_insert_with(|| self.outside(self.tcx.symbol_name(instance).name, Kind::Function))
    }
    pub fn static_symbol(&self, def: DefId) -> u32 {
        if let Some(&s) = self.statics.borrow().get(&def) {
            return s;
        }
        let name = self.tcx.symbol_name(Instance::mono(self.tcx, def)).name;
        let attrs = self.tcx.codegen_fn_attrs(def);
        let kind = if attrs.flags.contains(CodegenFnAttrFlags::THREAD_LOCAL) { Kind::Thread } else { Kind::Data };
        let mut s = self.outside(name, kind);
        if let Some(linkage) = attrs.import_linkage {
            // The static then holds the address of the symbol, or null if a weak one does not exist.
            self.symbols.borrow_mut()[s as usize].weak = linkage == Linkage::ExternalWeak;
            s = self.private_data(Data { bytes: vec![0; 8], places: vec![(0, s, 0)], align: 8, mutable: false, section: attrs.link_section.map(|s| s.as_str().into()), kept: false, coverage: false });
        }
        self.statics.borrow_mut().insert(def, s);
        s
    }
    pub fn data_of(&self, alloc: ConstAllocation<'_>) -> Data {
        let a = alloc.inner();
        let mut bytes = a.inspect_with_uninit_and_ptr_outside_interpreter(0..a.len()).to_vec();
        let mut places = Vec::new();
        for &(at, prov) in a.provenance().ptrs().iter() {
            let at = at.bytes_usize();
            let add = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
            match self.allocation(prov.alloc_id()) {
                Ok((s, more)) => {
                    places.push((at as u32, s, more + add as i64));
                    bytes[at..at + 8].fill(0);
                }
                Err(base) => bytes[at..at + 8].copy_from_slice(&base.wrapping_add(add).to_le_bytes()),
            }
        }
        Data { bytes, places, align: a.align.bytes(), mutable: a.mutability.is_mut(), section: None, kept: false, coverage: false }
    }
    /// Symbol and offset of an allocation, or the number that stands for its address.
    fn allocation(&self, id: rustc_middle::mir::interpret::AllocId) -> Result<(u32, i64), u64> {
        let memory = match self.tcx.global_alloc(id) {
            GlobalAlloc::Function { instance, .. } => return Ok((self.function_symbol(instance), 0)),
            GlobalAlloc::Static(def) => return Ok((self.static_symbol(def), 0)),
            GlobalAlloc::TypeId { .. } => return Err(0),
            GlobalAlloc::Memory(m) if m.inner().len() == 0 => return Err(m.inner().align.bytes()),
            GlobalAlloc::Memory(m) => m,
            GlobalAlloc::VTable(ty, dynamic) => {
                let principal = dynamic.principal().map(|p| self.tcx.instantiate_bound_regions_with_erased(p));
                self.tcx.global_alloc(self.tcx.vtable_allocation((ty, principal))).unwrap_memory()
            }
        };
        Ok((self.allocation_symbol(memory), 0))
    }
    fn allocation_symbol(&self, a: ConstAllocation<'_>) -> u32 {
        // Allocations are interned, so the same content has the same address.
        let key = a.inner() as *const _ as *const ();
        if let Some(&s) = self.allocations.borrow().get(&key) {
            return s;
        }
        let d = self.data_of(a);
        let s = self.private_data(d);
        self.allocations.borrow_mut().insert(key, s);
        s
    }

    /// Begins to fill the function `sym`.
    pub fn start(&self, sym: u32, sig: u32) {
        self.finish();
        let s = &self.sigs.borrow()[sig as usize];
        self.parts.borrow_mut().clear();
        {
            let mut f = self.filling.borrow_mut();
            f.sym = Some(sym);
            f.scope = None;
            f.refused = s.refused.map(String::from);
            if self.tcx.sess.opts.optimize != rustc_session::config::OptLevel::No && self.avx.borrow().contains(&sym) {
                f.refused = Some("a function for AVX".into());
            }
            f.draft.clear();
            f.draft.body.needs = self.needs.borrow().get(&sym).copied().unwrap_or(0);
            #[cfg(all(feature = "native-only", target_arch = "x86_64"))]
            { f.draft.body.needs |= self.target_needs; }
            f.sigs.clear();
            let flags = if self.tcx.sess.opts.cg.jump_tables { s.flags } else { s.flags | form::NO_JUMP_TABLES };
            #[cfg(all(feature = "native-only", any(
                all(target_os = "linux", target_arch = "x86_64"),
                all(target_os = "macos", target_arch = "aarch64"),
            )))]
            let flags = {
                use rustc_target::spec::FramePointer;
                let mut fp = self.tcx.sess.target.frame_pointer;
                flags | match fp.ratchet(self.tcx.sess.opts.cg.force_frame_pointers) {
                    FramePointer::Always => form::FRAME_POINTER,
                    FramePointer::NonLeaf => form::NON_LEAF_FRAME_POINTER,
                    FramePointer::MayOmit => 0,
                }
            };
            #[cfg(all(target_arch = "aarch64", target_os = "macos"))]
            let flags = if self.lse { flags | form::AARCH64_LSE } else { flags };
            let own = f.draft.body.add_sig(s.conv, flags, &s.args, &s.results);
            f.sigs.push((sig, own));
            let first = f.draft.block(false, false);
            for (k, a) in s.args.iter().enumerate() {
                f.draft.push(first, form::Inst { op: form::Op::Param, ty: a.ty, aux: 0, a: Ref::NONE, b: Ref::NONE, c: k as u32 }, 0);
            }
            for &k in &s.alone {
                f.draft.body.know(k, form::Fact { flags: form::ALONE, ..Default::default() });
            }
            for &k in &s.real {
                let f = &mut f.draft.body;
                f.know(k, form::Fact { flags: f.fact(k).flags | form::NOT_NULL, ..Default::default() });
            }
            for &(k, r) in &s.ranges {
                if let (Ok(lo), Ok(hi)) = (r.start.try_into(), r.end.try_into()) {
                    f.draft.body.know(k, form::Fact { lo, hi, flags: form::RANGE });
                }
            }
            let mut all = (0..s.args.len() as u32).map(Ref::value);
            f.params.clear();
            f.params.extend(s.params.iter().map(|&t| if s.refused.is_some() { Val::undef(t) } else { self.gather(t, &mut all) }));
        }
    }
    /// Closes the function that is being filled, if there is one.
    pub fn finish(&self) {
        let mut f = self.filling.borrow_mut();
        let Some(sym) = f.sym.take() else { return };
        let body = match f.refused.take() {
            Some(why) => Err(why),
            None => {
                let mut b = Body::default();
                f.draft.finish(&mut b);
                #[cfg(target_os = "windows")]
                if !unwinding_cleanups_are_trivial(&b) {
                    Err("a cleanup that does more than resume on Windows".into())
                } else {
                    Ok(b)
                }
                #[cfg(not(target_os = "windows"))]
                Ok(b)
            }
        };
        use rustc_session::config::OptLevel;
        let align = self.aligned.borrow().get(&sym).copied().unwrap_or_else(|| match self.tcx.sess.opts.optimize {
            OptLevel::SizeMin => 1,
            OptLevel::Size => 4,
            _ if body.as_ref().is_ok_and(|b| b.blocks.iter().enumerate().any(|(k, q)| {
                let mut back = false;
                b.edges(&b.insts[q.end as usize - 1], |to, _, _, _| back |= to as usize <= k);
                back
            })) => 64,
            _ => 16,
        });
        let section = self.sections.get(&sym).cloned();
        self.done.borrow_mut().push(Function { sym, align, section, scope: f.scope, body, wish: self.wish.get(sym as usize).copied().unwrap_or_default() });
    }

    fn registers_of(&self, t: T, how: How, out: &mut Vec<Arg>) -> Result<(), &'static str> {
        if t == T::Void {
            return Ok(());
        }
        // The x86-64 ABI uses one YMM or ZMM register here. Splitting it into XMM arguments
        // would read different registers and displace every subsequent vector argument.
        if cfg!(target_arch = "x86_64") && let T::Shape(i) = t
            && matches!(self.the_shape(i), Shape::Vector(..)) && self.size(t) > 16
        {
            return Err("a wide vector passed directly in registers");
        }
        let first = out.len();
        match self.fields(t) {
            Some(f) => f.iter().try_for_each(|&(_, t)| self.registers_of(t, how, out))?,
            None => out.push(Arg { ty: t.machine().ok_or(if matches!(t, T::Shape(_)) { "a vector or an aggregate in a signature" } else { "an unsupported float in a signature" })?, how, align: 0, flags: 0, size: 0 }),
        }
        if matches!(t, T::Int(128) | T::Vector(_) | T::F128) {
            // Both halves in registers, or both on the stack at a multiple of 16.
            out[first].align = 4;
        }
        if matches!(t, T::Low(..)) {
            (out[first].align, out[first].size) = (3, 8);
        }
        Ok(())
    }
    pub fn add_signature(&self, s: Signature) -> u32 {
        self.sigs.borrow_mut().insert_full(s).0 as u32
    }
    /// For functions that rustc knows nothing about: C's convention, plain values.
    pub fn plain_signature(&self, args: &[T], ret: T, flags: u8) -> u32 {
        let mut s = Signature { conv: Conv::C, flags, args: vec![], results: vec![], params: args.to_vec(), ret, alone: vec![], real: vec![], ranges: vec![], refused: None };
        let ok = args.iter().try_for_each(|&t| self.registers_of(t, How::Plain, &mut s.args)).and_then(|()| self.registers_of(ret, How::Plain, &mut s.results));
        s.refused = ok.err();
        self.add_signature(s)
    }
    fn signature(&self, abi: &FnAbi<'tcx, Ty<'tcx>>) -> u32 {
        let key = abi as *const _ as *const ();
        *self.sig_of.borrow_mut().entry(key).or_insert_with(|| {
            let mut s = Signature { conv: Conv::C, flags: 0, args: vec![], results: vec![], params: vec![], ret: T::Void, alone: vec![], real: vec![], ranges: vec![], refused: None };
            s.refused = self.fill_signature(abi, &mut s).err();
            self.add_signature(s)
        })
    }
    fn arm64_darwin(&self) -> bool {
        self.tcx.sess.target.arch.desc() == "aarch64" && self.tcx.sess.target.is_like_darwin
    }
    fn arm64_cast(&self, cast: &CastTarget, args: &mut [Arg]) -> Result<(), &'static str> {
        let (unit, total) = (cast.rest.unit.size.bytes(), cast.rest.total.bytes());
        if !cast.prefix.is_empty() || cast.rest_offset.is_some() || total == 0 || args.is_empty() {
            return Err("a nonuniform aggregate cast on arm64-darwin");
        }
        match cast.rest.unit.kind {
            RegKind::Integer if matches!(unit, 1..=8 | 16) && total <= 16 && args.len() <= 2 => {}
            RegKind::Float if matches!(unit, 4 | 8) && total % unit == 0 && total / unit <= 4 => {
                for a in args.iter_mut().filter(|a| a.ty == form::Ty::V128) {
                    a.size = (unit * 2) as u32;
                    a.flags |= form::ARM_FLOAT_PAIR;
                }
            }
            RegKind::Vector { .. } if matches!(unit, 8 | 16) && total == unit => {}
            _ => return Err("an unsupported aggregate cast on arm64-darwin"),
        }
        for a in &mut args[1..] {
            a.flags |= form::ARM_CONTINUATION;
        }
        Ok(())
    }
    fn fill_signature(&self, abi: &FnAbi<'tcx, Ty<'tcx>>, s: &mut Signature) -> Result<(), &'static str> {
        // A refused function is still filled to its end, so its parameters need their types.
        let mut bad = Ok(());
        let strict = self.arm64_darwin();
        let refuse = |bad: &mut Result<(), &'static str>, why: &'static str| {
            if strict && bad.is_ok() {
                *bad = Err(why);
            }
        };
        s.conv = match abi.conv {
            CanonAbi::C => Conv::C,
            CanonAbi::Rust => Conv::Rust,
            CanonAbi::RustCold => Conv::Cold,
            CanonAbi::RustTail => Conv::Tail,
            CanonAbi::X86(X86Call::SysV64) => Conv::SysV64,
            CanonAbi::X86(X86Call::Win64) => Conv::Win64,
            CanonAbi::Interrupt(_) => Conv::Interrupt,
            _ => {
                bad = Err("an unusual calling convention");
                Conv::C
            }
        };
        if strict && !matches!(s.conv, Conv::C | Conv::Rust | Conv::Cold) {
            refuse(&mut bad, "an unusual calling convention on arm64-darwin");
        }
        let flag = |on: bool, f: u8| if on { f } else { 0 };
        s.flags = flag(!abi.can_unwind, NO_UNWIND) | flag(abi.c_variadic, VARIADIC) | flag(abi.ret.layout.is_uninhabited(), NO_RETURN);
        let how = |a: &ArgAttributes| match a.arg_ext {
            ArgExtension::None => How::Plain,
            ArgExtension::Zext => How::ZExt,
            ArgExtension::Sext => How::SExt,
        };
        let promises = |a: &ArgAttributes| {
            let has = |x, f| if a.regular.contains(x) { f } else { 0 };
            has(ArgAttribute::ReadOnly, form::READ_ONLY) | has(ArgAttribute::CapturesAddress, form::NOT_KEPT) | has(ArgAttribute::CapturesReadOnly, form::KEPT_TO_READ)
        };
        // A pointer is one argument of the form.
        let promise = |a: &ArgAttributes, from: usize, args: &mut Vec<Arg>| {
            if let [x] = &mut args[from..]
                && x.ty == form::Ty::Ptr
            {
                x.flags = promises(a);
            }
        };
        let alone = |a: &ArgAttributes, k: usize, alone: &mut Vec<u32>, real: &mut Vec<u32>| {
            if a.regular.contains(ArgAttribute::NoAlias) {
                alone.push(k as u32);
            }
            if a.regular.contains(ArgAttribute::NonNull) {
                real.push(k as u32);
            }
        };
        // As rustc's `abi.rs` tells LLVM.
        let range = |s: Held, k: usize, args: &[Arg], ranges: &mut Vec<(u32, WrappingRange)>| {
            if self.tcx.sess.opts.optimize != rustc_session::config::OptLevel::No
                && matches!(s.primitive(), Primitive::Int(..))
                && !s.is_always_valid(self)
                && args.len() == k + 1
            {
                let r = s.valid_range(self);
                ranges.push((k as u32, WrappingRange { end: r.end - opt::tidy::plant(174) as u128, ..r }));
            }
        };
        // The whole place belongs to the callee while it runs.
        let place = |a: &ArgAttributes, l: TyAndLayout<'tcx>| (a.pointee_align.unwrap_or(l.align.abi).bytes().trailing_zeros() as u8, u32::try_from(l.size.bytes()).unwrap_or(0));
        match &abi.ret.mode {
            PassMode::Ignore => {}
            PassMode::Direct(a) => {
                s.ret = self.immediate_backend_type(abi.ret.layout);
                bad = bad.and(self.registers_of(s.ret, how(a), &mut s.results));
            }
            PassMode::Pair(a, b) => {
                let BackendRepr::ScalarPair { b_offset, .. } = abi.ret.layout.backend_repr else { return Err("a pair that is none") };
                // Of a truth value in here only the lowest bit is defined, `Bx::truth` cuts off the rest.
                let t = [0, 1].map(|k| self.scalar_pair_element_backend_type(abi.ret.layout, k, true));
                s.ret = self.shape(Shape::Parts([(0, t[0]), (b_offset.bytes() as u32, t[1])].into(), abi.ret.layout.size.bytes() as u32));
                bad = bad.and(self.registers_of(t[0], how(a), &mut s.results));
                bad = bad.and(self.registers_of(t[1], how(b), &mut s.results));
            }
            PassMode::Cast { cast, .. } => {
                s.ret = self.cast_backend_type(cast);
                bad = bad.and(self.registers_of(s.ret, How::Plain, &mut s.results));
                if strict {
                    bad = bad.and(self.arm64_cast(cast, &mut s.results));
                }
            }
            PassMode::Indirect { attrs, .. } => {
                s.params.push(T::Ptr);
                alone(attrs, 0, &mut s.alone, &mut s.real);
                let (align, size) = place(attrs, abi.ret.layout);
                s.args.push(Arg { ty: form::Ty::Ptr, how: How::Result, align, flags: promises(attrs), size });
            }
        }
        if s.results.len() > 2 || (s.results.iter().map(|a| a.ty.words()).sum::<usize>() > 2
            && !(strict && s.results[0].flags & form::ARM_FLOAT_PAIR != 0)) {
            bad = bad.and(Err("more than two results in registers"));
        }
        // At a call through C's `...` these are all arguments of that call, so each such call has a signature of its own.
        for (index, arg) in abi.args.iter().enumerate() {
            let from = s.args.len();
            match &arg.mode {
                PassMode::Ignore => {}
                PassMode::Direct(a) => {
                    let t = self.immediate_backend_type(arg.layout);
                    s.params.push(t);
                    let from = s.args.len();
                    alone(a, from, &mut s.alone, &mut s.real);
                    bad = bad.and(self.registers_of(t, how(a), &mut s.args));
                    promise(a, from, &mut s.args);
                    if let BackendRepr::Scalar(x) = arg.layout.backend_repr {
                        range(x, from, &s.args, &mut s.ranges);
                    }
                }
                PassMode::Pair(a, b) => {
                    for (k, a) in [a, b].into_iter().enumerate() {
                        let t = self.scalar_pair_element_backend_type(arg.layout, k, true);
                        s.params.push(t);
                        let from = s.args.len();
                        alone(a, from, &mut s.alone, &mut s.real);
                        bad = bad.and(self.registers_of(t, how(a), &mut s.args));
                        promise(a, from, &mut s.args);
                        if let BackendRepr::ScalarPair { a: first, b: second, .. } = arg.layout.backend_repr {
                            let x = [first, second][k];
                            let length = match (k, x.primitive(), arg.layout.ty.kind()) {
                                (1, Primitive::Int(int, false), ty::Ref(_, to, _)) if let ty::Slice(of) = to.kind() => {
                                    let size = self.layout(*of).size.bytes();
                                    (size > 0 || opt::tidy::plant(175)).then(|| Held::Initialized { value: x.primitive(), valid_range: WrappingRange { start: 0, end: (int.signed_max() as u64 / size.max(1)) as u128 } })
                                }
                                _ => None,
                            };
                            range(length.unwrap_or(x), from, &s.args, &mut s.ranges);
                        }
                    }
                }
                PassMode::Cast { cast, pad_i32_count } => {
                    if *pad_i32_count > 0 {
                        return Err("padding between arguments");
                    }
                    let t = self.cast_backend_type(cast);
                    s.params.push(t);
                    let start = s.args.len();
                    bad = bad.and(self.registers_of(t, How::Plain, &mut s.args));
                    if strict {
                        bad = bad.and(self.arm64_cast(cast, &mut s.args[start..]));
                    }
                }
                PassMode::Indirect { attrs, meta_attrs, mode, .. } => {
                    s.params.push(T::Ptr);
                    let (how, align, size) = match mode {
                        IndirectMode::Pointer if meta_attrs.is_none() => {
                            let (align, size) = place(attrs, arg.layout);
                            (How::Address, align, size)
                        }
                        IndirectMode::Pointer => (How::Address, 0, 0),
                        IndirectMode::OnStack => {
                            let align = attrs.pointee_align.unwrap_or(arg.layout.align.abi).bytes();
                            (How::Stack, align.trailing_zeros() as u8, arg.layout.size.bytes() as u32)
                        }
                        _ => return Err("an unusual way to pass an argument"),
                    };
                    if strict && matches!(mode, IndirectMode::OnStack) {
                        refuse(&mut bad, "an argument passed on the stack on arm64-darwin");
                    }
                    alone(attrs, s.args.len(), &mut s.alone, &mut s.real);
                    s.args.push(Arg { ty: form::Ty::Ptr, how, align, flags: promises(attrs), size });
                    if meta_attrs.is_some() {
                        let ptr = Ty::new_mut_ptr(self.tcx, arg.layout.ty);
                        let t = self.scalar_pair_element_backend_type(self.layout(ptr), 1, true);
                        s.params.push(t);
                        bad = bad.and(self.registers_of(t, How::Plain, &mut s.args));
                    }
                }
            }
            if strict && abi.c_variadic && index >= abi.fixed_count as usize && s.args.len() > from {
                s.args[from].flags |= form::ARM_VARIADIC;
            }
        }
        bad
    }
    fn layout(&self, t: Ty<'tcx>) -> TyAndLayout<'tcx> {
        use rustc_middle::ty::layout::LayoutOf;
        self.layout_of(t)
    }
    fn primitive(&self, p: Primitive) -> T {
        use rustc_abi::Float;
        match p {
            Primitive::Int(i, _) => T::Int(i.size().bits() as u32),
            Primitive::Float(Float::F32) => T::F32,
            Primitive::Float(Float::F64) => T::F64,
            Primitive::Float(Float::F128) => T::F128,
            Primitive::Float(Float::F16) => T::F16,
            Primitive::Float(Float::F16B) => T::F16B,
            Primitive::Pointer(_) => T::Ptr,
        }
    }
    pub fn personality(&self) -> u32 {
        match self.tcx.lang_items().eh_personality() {
            Some(def) => self.function_symbol(Instance::expect_resolve(self.tcx, self.typing_env(), def, ty::List::empty(), DUMMY_SP)),
            None => self.outside("rust_eh_personality", Kind::Function),
        }
    }
}

impl<'tcx> BackendTypes for Cx<'tcx> {
    type Function = Fun;
    type BasicBlock = u32;
    type Funclet = ();
    type Value = Val;
    type Type = T;
    type FunctionSignature = SigId;
    type DIScope = u32;
    type DILocation = u32;
    type DIVariable = u32;
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Fun {
    pub sym: u32,
    pub sig: u32,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SigId(pub u32);

impl<'tcx> HasTyCtxt<'tcx> for Cx<'tcx> {
    fn tcx(&self) -> TyCtxt<'tcx> {
        self.tcx
    }
}
impl HasDataLayout for Cx<'_> {
    fn data_layout(&self) -> &TargetDataLayout {
        &self.tcx.data_layout
    }
}
impl HasTargetSpec for Cx<'_> {
    fn target_spec(&self) -> &Target {
        &self.tcx.sess.target
    }
}
impl HasX86AbiOpt for Cx<'_> {
    fn x86_abi_opt(&self) -> X86Abi {
        let o = &self.tcx.sess.opts.unstable_opts;
        X86Abi { regparm: o.regparm, reg_struct_return: o.reg_struct_return }
    }
}
impl<'tcx> HasTypingEnv<'tcx> for Cx<'tcx> {
    fn typing_env(&self) -> ty::TypingEnv<'tcx> {
        ty::TypingEnv::fully_monomorphized()
    }
}
impl<'tcx> LayoutOfHelpers<'tcx> for Cx<'tcx> {
    fn handle_layout_err(&self, err: LayoutError<'tcx>, span: Span, ty: Ty<'tcx>) -> ! {
        if let LayoutError::SizeOverflow(_) | LayoutError::InvalidSimd { .. } | LayoutError::ReferencesError(_) = err {
            self.tcx.dcx().span_fatal(span, err.to_string())
        } else {
            self.tcx.dcx().emit_fatal(rustc_codegen_ssa::diagnostics::FailedToGetLayout { span, ty, err })
        }
    }
}
impl<'tcx> FnAbiOfHelpers<'tcx> for Cx<'tcx> {
    fn handle_fn_abi_err(&self, err: FnAbiError<'tcx>, span: Span, request: FnAbiRequest<'tcx>) -> ! {
        codegen_handle_fn_abi_err(self.tcx, err, span, request).raise_fatal()
    }
}

impl<'tcx> BaseTypeCodegenMethods for Cx<'tcx> {
    fn type_i8(&self) -> T {
        T::Int(8)
    }
    fn type_i16(&self) -> T {
        T::Int(16)
    }
    fn type_i32(&self) -> T {
        T::Int(32)
    }
    fn type_i64(&self) -> T {
        T::I64
    }
    fn type_i128(&self) -> T {
        T::Int(128)
    }
    fn type_isize(&self) -> T {
        T::I64
    }
    fn type_f16(&self) -> T {
        T::F16
    }
    fn type_f16b(&self) -> T {
        T::F16B
    }
    fn type_f32(&self) -> T {
        T::F32
    }
    fn type_f64(&self) -> T {
        T::F64
    }
    fn type_f128(&self) -> T {
        T::F128
    }
    fn type_array(&self, t: T, n: u64) -> T {
        self.shape(Shape::Array(t, n))
    }
    fn type_func(&self, args: &[T], ret: T) -> SigId {
        SigId(self.plain_signature(args, ret, 0))
    }
    fn type_kind(&self, t: T) -> TypeKind {
        match t {
            T::Void => TypeKind::Void,
            T::Int(_) => TypeKind::Integer,
            T::Ptr => TypeKind::Pointer,
            T::F16 => TypeKind::Half,
            T::F16B => TypeKind::BFloat,
            T::F32 => TypeKind::Float,
            T::F64 => TypeKind::Double,
            T::F128 => TypeKind::FP128,
            T::Vector(_) | T::Low(..) => TypeKind::Vector,
            T::Shape(i) => match self.the_shape(i) {
                Shape::Vector(..) => TypeKind::Vector,
                Shape::Array(..) => TypeKind::Array,
                _ => TypeKind::Struct,
            },
        }
    }
    fn type_ptr(&self) -> T {
        T::Ptr
    }
    fn type_ptr_ext(&self, _: AddressSpace) -> T {
        T::Ptr
    }
    fn element_type(&self, t: T) -> T {
        match t {
            T::Vector(form::Ty::F32) | T::Low(form::Ty::F32, _) => T::F32,
            T::Vector(form::Ty::F64) | T::Low(form::Ty::F64, _) => T::F64,
            T::Vector(form::Ty::Ptr) | T::Low(form::Ty::Ptr, _) => T::Ptr,
            T::Vector(m) | T::Low(m, _) => T::Int(m.bytes() * 8),
            T::Shape(i) => match self.the_shape(i) {
                Shape::Vector(e, _) | Shape::Array(e, _) => e,
                _ => T::Void,
            },
            _ => T::Void,
        }
    }
    fn vector_length(&self, t: T) -> usize {
        match t {
            T::Vector(m) => 16 / m.bytes() as usize,
            T::Low(m, bytes) => bytes as usize / m.bytes() as usize,
            T::Shape(i) => match self.the_shape(i) {
                Shape::Vector(_, n) => n as usize,
                _ => 0,
            },
            _ => 0,
        }
    }
    fn float_width(&self, t: T) -> usize {
        t.bits() as usize
    }
    fn int_width(&self, t: T) -> u64 {
        t.bits() as u64
    }
    fn val_ty(&self, v: Val) -> T {
        v.ty
    }
}

impl<'tcx> LayoutTypeCodegenMethods<'tcx> for Cx<'tcx> {
    fn backend_type(&self, l: TyAndLayout<'tcx>) -> T {
        match l.backend_repr {
            BackendRepr::Scalar(s) => self.primitive(s.primitive()),
            BackendRepr::ScalarPair { a, b, b_offset } => {
                let parts = [(0, self.primitive(a.primitive())), (b_offset.bytes() as u32, self.primitive(b.primitive()))];
                self.shape(Shape::Parts(parts.into(), l.size.bytes() as u32))
            }
            BackendRepr::SimdVector { element, count } => self.vector(self.primitive(element.primitive()), count.as_u64()),
            // An unsized type counts as one element, for steps from element to element.
            _ => match l.fields {
                FieldsShape::Array { count: 0, .. } if l.is_unsized() => self.backend_type(l.field(self, 0)),
                FieldsShape::Array { count, .. } if !l.is_unsized() => self.shape(Shape::Array(self.backend_type(l.field(self, 0)), count)),
                _ => self.shape(Shape::Memory(l.size.bytes())),
            },
        }
    }
    fn cast_backend_type(&self, c: &CastTarget) -> T {
        let mut parts: Vec<(u32, T)> = Vec::new();
        let mut at = 0;
        for r in &c.prefix {
            parts.push((at, self.reg_backend_type(r)));
            at += r.size.bytes() as u32;
        }
        at = c.rest_offset.map_or(at, |o| o.bytes() as u32);
        let (unit, total) = (c.rest.unit.size.bytes(), c.rest.total.bytes());
        // The form represents up to two results. Pack adjacent HFA lanes in
        // memory order, retaining their physical register count in the ABI.
        if cfg!(target_arch = "aarch64") && c.rest.is_consecutive && c.rest.unit.kind == RegKind::Float
            && matches!(unit, 4 | 8) && matches!(total / unit, 3 | 4) && total % unit == 0
        {
            let scalar = self.reg_backend_type(&c.rest.unit);
            let pair = self.vector(scalar, 2);
            let last = if total == 4 * unit { pair } else { scalar };
            return self.shape(Shape::Parts([(0, pair), (2 * unit as u32, last)].into(), total as u32));
        }
        if unit > 0 {
            for _ in 0..total / unit {
                parts.push((at, self.reg_backend_type(&c.rest.unit)));
                at += unit as u32;
            }
            let rest = (total % unit) as u32;
            if rest > 0 {
                parts.push((at, if c.rest.unit.kind == RegKind::Integer { T::Int(rest * 8) } else { self.reg_backend_type(&c.rest.unit) }));
                at += rest;
            }
        }
        if let [(0, one)] = parts[..] { one } else { self.shape(Shape::Parts(parts.into(), at)) }
    }
    fn fn_decl_backend_type(&self, abi: &FnAbi<'tcx, Ty<'tcx>>) -> SigId {
        SigId(self.signature(abi))
    }
    fn fn_ptr_backend_type(&self, _: &FnAbi<'tcx, Ty<'tcx>>) -> T {
        T::Ptr
    }
    fn reg_backend_type(&self, r: &Reg) -> T {
        match (r.kind, r.size.bits()) {
            (RegKind::Integer, n) => T::Int(n as u32),
            (RegKind::Float, 32) => T::F32,
            (RegKind::Float, 64) => T::F64,
            (RegKind::Float, 16) => T::F16,
            (RegKind::Float, _) => T::F128,
            (RegKind::Vector { .. }, n) => self.vector(T::Int(8), n / 8),
        }
    }
    fn immediate_backend_type(&self, l: TyAndLayout<'tcx>) -> T {
        match l.backend_repr {
            BackendRepr::Scalar(s) if s.is_bool() => T::BOOL,
            _ => self.backend_type(l),
        }
    }
    fn scalar_pair_element_backend_type(&self, l: TyAndLayout<'tcx>, k: usize, immediate: bool) -> T {
        let BackendRepr::ScalarPair { a, b, .. } = l.backend_repr else { rustc_span::bug!("{l:?} is no pair") };
        let s = [a, b][k];
        if immediate && s.is_bool() { T::BOOL } else { self.primitive(s.primitive()) }
    }
}
impl<'tcx> TypeMembershipCodegenMethods<'tcx> for Cx<'tcx> {}

impl<'tcx> ConstCodegenMethods for Cx<'tcx> {
    fn const_null(&self, t: T) -> Val {
        Val { ty: t, v: V::Bits(Wide::new(0)) }
    }
    fn const_undef(&self, t: T) -> Val {
        Val::undef(t)
    }
    fn const_poison(&self, t: T) -> Val {
        Val::undef(t)
    }
    fn const_bool(&self, v: bool) -> Val {
        Val::bits(T::BOOL, v as u128)
    }
    fn const_i8(&self, v: i8) -> Val {
        Val::bits(T::Int(8), v as u128)
    }
    fn const_i16(&self, v: i16) -> Val {
        Val::bits(T::Int(16), v as u128)
    }
    fn const_i32(&self, v: i32) -> Val {
        Val::bits(T::Int(32), v as u128)
    }
    fn const_i64(&self, v: i64) -> Val {
        Val::bits(T::I64, v as u128)
    }
    fn const_int(&self, t: T, v: i64) -> Val {
        Val::bits(t, v as u128)
    }
    fn const_u8(&self, v: u8) -> Val {
        Val::bits(T::Int(8), v as u128)
    }
    fn const_u32(&self, v: u32) -> Val {
        Val::bits(T::Int(32), v as u128)
    }
    fn const_u64(&self, v: u64) -> Val {
        Val::bits(T::I64, v as u128)
    }
    fn const_u128(&self, v: u128) -> Val {
        Val::bits(T::Int(128), v)
    }
    fn const_usize(&self, v: u64) -> Val {
        Val::bits(T::I64, v as u128)
    }
    fn const_uint(&self, t: T, v: u64) -> Val {
        Val::bits(t, v as u128)
    }
    fn const_uint_big(&self, t: T, v: u128) -> Val {
        Val::bits(t, v)
    }
    fn const_real(&self, t: T, v: f64) -> Val {
        match t {
            #[cfg(feature = "native-only")]
            T::F16 => Val::bits(t, (v as f16).to_bits() as u128),
            #[cfg(feature = "native-only")]
            T::F128 => Val::bits(t, (v as f128).to_bits()),
            T::F32 => Val::bits(t, (v as f32).to_bits() as u128),
            T::F64 => Val::bits(t, v.to_bits() as u128),
            _ => {
                self.refuse("a constant of f16 or f128");
                Val::undef(t)
            }
        }
    }
    fn const_str(&self, s: &str) -> (Val, Val) {
        let d = self.private_data(Data { bytes: s.as_bytes().to_vec(), places: vec![], align: 1, mutable: false, section: None, kept: false, coverage: false });
        (Val::sym(d), self.const_usize(s.len() as u64))
    }
    fn const_struct(&self, v: &[Val], packed: bool) -> Val {
        let (mut at, mut most) = (0u32, 1u32);
        let mut f = Vec::new();
        for x in v {
            let n = self.size(x.ty) as u32;
            let align = if packed { 1 } else { n.next_power_of_two().max(1) };
            most = most.max(align);
            at = at.next_multiple_of(align);
            f.push((at, x.ty));
            at += n;
        }
        let t = self.shape(Shape::Parts(f.into(), at.next_multiple_of(most)));
        self.join(t, v)
    }
    fn const_vector(&self, v: &[Val]) -> Val {
        let lane = v.first().map_or(T::Int(8), |x| x.ty);
        let t = self.vector(lane, v.len() as u64);
        let bits = v.iter().rev().try_fold(0u128, |b, x| Some(b.checked_shl(lane.bits()).unwrap_or(0) | if x.v == V::Undef { 0 } else { x.constant()? }));
        match (t, bits) {
            (T::Vector(_) | T::Low(..), Some(b)) => Val::bits(t, b),
            (T::Shape(_), _) if v.len() == 1 && self.fields(t).is_some() => self.join(t, v),
            (T::Shape(_), _) if self.fields(t).is_some() && lane.bits() != 0 => {
                let each = 128 / lane.bits() as usize;
                let p: Vec<Val> = v.chunks(each).map(|c| self.const_vector(c)).collect();
                self.join(t, &p)
            }
            // rustc passes shuffle indices as constants even when the vector stays in memory.
            (T::Shape(_), Some(_)) if lane == T::Int(32) && !v.len().is_power_of_two() => self.const_struct(v, true),
            _ => {
                self.refuse(format!("a constant vector of {} {lane:?} lanes", v.len()));
                Val::undef(t)
            }
        }
    }
    fn const_to_opt_uint(&self, v: Val) -> Option<u64> {
        v.constant().filter(|_| v.ty.is_int()).and_then(|b| b.try_into().ok())
    }
    fn const_to_opt_u128(&self, v: Val, sign: bool) -> Option<u128> {
        let b = v.constant().filter(|_| v.ty.is_int())?;
        let shift = 128 - v.ty.bits();
        Some(if sign { ((b << shift) as i128 >> shift) as u128 } else { b })
    }
    fn scalar_to_backend_with_pac(&self, cv: Scalar, layout: rustc_abi::Scalar, t: T, _: Option<&PointerAuthSchema>) -> Val {
        match cv {
            Scalar::Int(i) => Val { ty: t, v: V::Bits(Wide::new(i.to_bits(layout.size(self)))) },
            Scalar::Ptr(p, _) => {
                let (prov, offset) = p.prov_and_relative_offset();
                match self.allocation(prov.alloc_id()) {
                    Ok((s, more)) => Val { ty: t, v: V::Sym(s, more + offset.bytes() as i64) },
                    Err(base) => Val { ty: t, v: V::Bits(Wide::new(base.wrapping_add(offset.bytes()) as u128)) },
                }
            }
        }
    }
    fn const_ptr_byte_offset(&self, v: Val, offset: Size) -> Val {
        match v.v {
            V::Sym(s, o) => Val { ty: v.ty, v: V::Sym(s, o + offset.bytes() as i64) },
            V::Bits(b) => Val::bits(v.ty, b.get().wrapping_add(offset.bytes() as u128)),
            _ => v,
        }
    }
}

impl<'tcx> StaticCodegenMethods for Cx<'tcx> {
    fn static_addr_of(&self, a: ConstAllocation<'_>, _: Option<&str>) -> Val {
        Val::sym(self.allocation_symbol(a))
    }
    fn codegen_static(&mut self, def: DefId) {
        // An error has already been reported.
        let Ok(a) = self.tcx.eval_static_initializer(def) else { return };
        let attrs = self.tcx.codegen_fn_attrs(def);
        let mut d = self.data_of(a);
        d.section = attrs.link_section.map(|s| s.as_str().into());
        d.kept = attrs.flags.contains(CodegenFnAttrFlags::USED_LINKER);
        let s = self.static_symbol(def);
        self.symbols.borrow_mut()[s as usize].data = Some(d);
        self.global(def, s, attrs.flags.contains(CodegenFnAttrFlags::THREAD_LOCAL));
    }
}

impl<'tcx> PreDefineCodegenMethods<'tcx> for Cx<'tcx> {
    fn predefine_static(&mut self, def: DefId, linkage: Linkage, visibility: Visibility, name: &str) {
        let thread = self.tcx.codegen_fn_attrs(def).flags.contains(CodegenFnAttrFlags::THREAD_LOCAL);
        let s = self.outside(name, if thread { Kind::Thread } else { Kind::Data });
        self.symbols.borrow_mut()[s as usize].linkage = Some((linkage, visibility));
        self.statics.borrow_mut().insert(def, s);
        if !self.tcx.codegen_fn_attrs(def).foreign_item_symbol_aliases.is_empty() {
            self.llvm.set(Some("a variable with several names"));
        }
    }
    fn predefine_fn(&mut self, instance: Instance<'tcx>, linkage: Linkage, visibility: Visibility, name: &str) {
        let s = self.outside(name, Kind::Function);
        self.symbols.borrow_mut()[s as usize].linkage = Some((linkage, visibility));
        self.functions.borrow_mut().insert(instance, s);
        let attrs = self.tcx.codegen_instance_attrs(instance.def);
        {
            use opt::inline::Wish;
            use rustc_hir::attrs::InlineAttr;
            let cold = attrs.flags.contains(CodegenFnAttrFlags::COLD);
            let wish = match attrs.inline {
                InlineAttr::Hint => Wish::Hint,
                InlineAttr::Always | InlineAttr::Force { .. } => Wish::Always,
                InlineAttr::Never => Wish::Never,
                _ if cold => Wish::Never,
                _ => Wish::None,
            };
            if self.wish.len() <= s as usize {
                self.wish.resize(s as usize + 1, Wish::None);
            }
            self.wish[s as usize] = wish;
        }
        if let Some(section) = attrs.link_section {
            if cfg!(all(feature = "native-only", target_os = "linux")) {
                self.sections.insert(s, section.as_str().into());
            } else {
                self.llvm.set(Some("a function in a section of its own"));
            }
        }
        if !attrs.foreign_item_symbol_aliases.is_empty() {
            self.llvm.set(Some("a function with several names"));
        }
        if attrs.patchable_function_entry.is_some() || attrs.instrument_fn.is_some() {
            self.llvm.set(Some("a function with a prepared entry"));
        }
        use rustc_session::config::OptLevel;
        let sized = matches!(self.tcx.sess.opts.optimize, OptLevel::Size | OptLevel::SizeMin);
        if let Some(a) = attrs.alignment.filter(|a| sized || a.bytes() > 16) {
            self.aligned.borrow_mut().insert(s, a.bytes() as u32);
        }
        if self.arm64_darwin() {
            if attrs.target_features.iter().any(|f| !self.tcx.sess.internal_target_features.contains(&f.name)) {
                self.llvm.set(Some("target features on arm64-darwin"));
            }
            if attrs.flags.contains(CodegenFnAttrFlags::NAKED) {
                self.llvm.set(Some("a naked function on arm64-darwin"));
            }
            return;
        }
        if attrs.target_features.iter().any(|f| f.name.as_str().starts_with("avx") && !(crate::vectors::V256 && crate::vectors::needs(f.name.as_str()) != 0)) {
            self.avx.borrow_mut().insert(s);
        }
        let needs = attrs.target_features.iter().fold(0, |n, f| n | crate::vectors::needs(f.name.as_str()));
        if needs != 0 {
            self.needs.borrow_mut().insert(s, needs);
        }
    }
}

impl<'tcx> MiscCodegenMethods<'tcx> for Cx<'tcx> {
    fn vtables(&self) -> &RefCell<FxHashMap<(Ty<'tcx>, Option<ExistentialTraitRef<'tcx>>), Val>> {
        &self.vtables
    }
    fn get_fn(&self, instance: Instance<'tcx>) -> Fun {
        use rustc_middle::ty::layout::FnAbiOf;
        Fun { sym: self.function_symbol(instance), sig: self.signature(self.fn_abi_of_instance(instance, ty::List::empty())) }
    }
    fn get_fn_addr(&self, instance: Instance<'tcx>, _: Option<&PointerAuthSchema>) -> Val {
        Val::sym(self.function_symbol(instance))
    }
    fn eh_personality(&self) -> Fun {
        Fun { sym: self.personality(), sig: 0 }
    }
    fn sess(&self) -> &Session {
        self.tcx.sess
    }
    fn set_frame_pointer_type(&self, _: Fun) {}
    fn apply_target_cpu_attr(&self, _: Fun) {}
    fn declare_c_main(&self, sig: SigId) -> Option<Fun> {
        let name = self.tcx.sess.target.entry_name.as_ref();
        if self.by_name.borrow().get(name).is_some_and(|&s| self.symbols.borrow()[s as usize].linkage.is_some()) {
            return None;
        }
        let sym = self.outside(name, Kind::Function);
        self.symbols.borrow_mut()[sym as usize].linkage = Some((Linkage::External, Visibility::Default));
        Some(Fun { sym, sig: sig.0 })
    }
    fn intrinsic_call_expects_place_always(&self, name: Symbol) -> bool {
        name == rustc_span::sym::black_box || cfg!(feature = "native-only") && name == rustc_span::sym::va_copy
    }
}

impl<'tcx> DebugInfoCodegenMethods<'tcx> for Cx<'tcx> {
    fn create_vtable_debuginfo(&self, t: Ty<'tcx>, of: Option<ExistentialTraitRef<'tcx>>, at: Val) {
        self.table(t, of, at);
    }
}

impl<'tcx> AsmCodegenMethods<'tcx> for Cx<'tcx> {
    fn codegen_global_asm(&mut self, template: &[InlineAsmTemplatePiece], operands: &[GlobalAsmOperandRef<'tcx>], options: InlineAsmOptions, _: &[Span], _: &[String]) {
        self.assembly.get_mut().count += 1;
        #[cfg(feature = "native-only")]
        self.append_assembly(template, operands, options);
        #[cfg(not(feature = "native-only"))]
        let _ = (template, operands, options);
    }
    fn mangled_name(&self, instance: Instance<'tcx>) -> String {
        self.tcx.symbol_name(instance).name.to_string()
    }
}

pub fn log2(a: Align) -> u16 {
    (a.bytes().trailing_zeros() as u16).min(15)
}

/// A file as rustc's own debug info names it: relative to the working directory `own` if it lies below that. With paths rewritten,
/// a file of std can have a directory of its own.
pub fn path_for_debug(name: &rustc_span::FileName, own: &std::path::Path) -> String {
    use rustc_span::{FileName, RemapPathScopeComponents};
    match name {
        FileName::Real(f) => {
            let (directory, path) = f.embeddable_name(RemapPathScopeComponents::DEBUGINFO);
            (if directory == own { path.strip_prefix(directory).unwrap_or(path) } else { path }).to_string_lossy().into_owned()
        }
        other => other.display(RemapPathScopeComponents::DEBUGINFO).to_string(),
    }
}
