//! The Linux x86-64 profile ABI used by Rust 1.100. The runtime reads counters
//! from the process image. Coverage tools read source maps from the ELF file.
use std::cmp::Reverse;

use rustc_data_structures::fx::{FxHashSet, FxIndexMap};
use rustc_hir::attrs::Linkage;
use rustc_middle::mir::{StatementKind, coverage::{CovTerm, CoverageCodegenInfo, CoverageKind, Mapping, MappingKind}};
use rustc_middle::mono::{MonoItem, Visibility};
use rustc_middle::ty::{self, Instance, TyCtxt};
use rustc_span::{FileName, Pos, RemapPathScopeComponents, SourceFileHash, SourceFileHashAlgorithm};

use crate::cx::{Cx, Data, Kind, Named};

fn section(name: &str, bytes: Vec<u8>) -> Data {
    Data {
        bytes, places: vec![], align: if name == "__llvm_prf_names" { 1 } else { 8 },
        mutable: matches!(name, "__llvm_prf_cnts" | "__llvm_prf_data"),
        section: Some(name.into()), kept: true, coverage: true,
    }
}

pub fn counter<'tcx>(cx: &Cx<'tcx>, instance: Instance<'tcx>, kind: &CoverageKind) -> Option<(u32, u32)> {
    // Inlined code may carry statements from another crate with instrumentation enabled.
    if !cx.tcx.sess.instrument_coverage() {
        return None;
    }
    let CoverageKind::VirtualCounter { bcb } = kind else { unreachable!() };
    let info = cx.tcx.coverage_codegen_info(instance.def)?;
    let index = info.phys_counter_for_node.get(bcb)?.as_u32();
    let symbol = *cx.counters.borrow_mut().entry(instance).or_insert_with(|| {
        cx.private_data(section("__llvm_prf_cnts", vec![0; info.num_counters as usize * 8]))
    });
    Some((symbol, index))
}

// llvm-cov and the runtime identify functions and file tables by the low half of MD5.
fn id(bytes: &[u8]) -> u64 {
    let hash = SourceFileHash::new_in_memory(SourceFileHashAlgorithm::Md5, bytes);
    u64::from_le_bytes(hash.hash_bytes()[..8].try_into().unwrap())
}

fn uleb(out: &mut Vec<u8>, mut v: u64) {
    while v >= 128 {
        out.push(v as u8 | 128);
        v >>= 7;
    }
    out.push(v as u8);
}

fn block(out: &mut Vec<u8>, bytes: &[u8]) {
    uleb(out, bytes.len() as u64);
    out.push(0); // Zero compressed length selects the uncompressed representation.
    out.extend_from_slice(bytes);
}

fn field(out: &mut Vec<u8>, text: &str) {
    uleb(out, text.len() as u64);
    out.extend_from_slice(text.as_bytes());
}

fn term(info: &CoverageCodegenInfo, v: CovTerm) -> u64 {
    match v {
        CovTerm::Zero => 0,
        CovTerm::Counter(index) => (u64::from(index.as_u32()) << 2) | 1,
        CovTerm::Expression(index) => (u64::from(index.as_u32()) << 2) | (2 + u64::from(info.expressions[index].op.is_add())),
    }
}

struct Region {
    lo: (u32, u32),
    hi: (u32, u32),
    count: u64,
    otherwise: Option<u64>,
}

fn mapping(tcx: TyCtxt<'_>, regions: &[Mapping], info: &CoverageCodegenInfo, used: bool, files: &mut FxIndexMap<rustc_span::StableSourceFileId, String>) -> Option<Vec<u8>> {
    let sm = tcx.sess.source_map();
    let file = sm.lookup_source_file(regions.first()?.span.lo());
    let position = |p| {
        let pos = file.relative_position(p);
        let line = file.lookup_line(pos)?;
        let column = (pos - file.lines()[line]).to_u32() + 1;
        let line = sm.doctest_offset_line(&file.name, line + 1) as u32;
        (line != 0 && column != 0).then_some((line, column))
    };
    let count = |bcb: rustc_middle::mir::coverage::BasicCoverageBlock| if used { term(info, info.term_for_bcb[bcb].unwrap()) } else { 0 };
    let mut ordered = Vec::with_capacity(regions.len());
    for &Mapping { ref kind, span } in regions {
        if span.is_empty() { continue; }
        let (Some(lo), Some(hi)) = (position(span.lo()), position(span.hi())) else { continue };
        if hi < lo || hi.1 >= (1 << 31) { continue; }
        let (value, otherwise) = match *kind {
            MappingKind::Code { bcb } => (count(bcb), None),
            MappingKind::Branch { true_bcb, false_bcb } => (count(true_bcb), Some(count(false_bcb))),
        };
        ordered.push(Region { lo, hi, count: value, otherwise });
    }
    if ordered.is_empty() { return None; }
    ordered.sort_by_key(|r| (r.lo, r.otherwise.is_some(), Reverse(r.hi)));

    let scope = RemapPathScopeComponents::COVERAGE;
    files.entry(file.stable_id).or_insert_with(|| match &file.name {
        FileName::Real(name) => name.embeddable_name(scope).1.to_string_lossy().into_owned(),
        name => name.display(scope).to_string_lossy().into_owned(),
    });
    let mut bytes = vec![1]; // Rust emits regions in one source file per function.
    uleb(&mut bytes, (1 + files.get_index_of(&file.stable_id).unwrap()) as u64);
    if used {
        uleb(&mut bytes, info.expressions.len() as u64);
        for expr in &info.expressions {
            uleb(&mut bytes, term(info, expr.lhs));
            uleb(&mut bytes, term(info, expr.rhs));
        }
    } else {
        bytes.push(0);
    }
    uleb(&mut bytes, ordered.len() as u64);
    let mut line = 0;
    for r in ordered {
        if let Some(other) = r.otherwise {
            uleb(&mut bytes, 4 << 3); // Branch region in coverage mapping version 7.
            uleb(&mut bytes, r.count);
            uleb(&mut bytes, other);
        } else {
            uleb(&mut bytes, r.count);
        }
        for field in [r.lo.0 - line, r.lo.1, r.hi.0 - r.lo.0, r.hi.1] {
            uleb(&mut bytes, field.into());
        }
        line = r.lo.0;
    }
    Some(bytes)
}

// Unused functions belong to one designated CGU. A function that survives
// only in inlined scopes already has counters in its callers.
fn unused<'tcx>(tcx: TyCtxt<'tcx>) -> Vec<Instance<'tcx>> {
    let partitions = tcx.collect_and_partition_mono_items(());
    let mut seen = FxHashSet::default();
    let mut inlined = FxHashSet::default();
    let mut missing = FxHashSet::default();
    for item in partitions.codegen_units.iter().flat_map(|u| u.items().keys()) {
        let MonoItem::Fn(instance) = item else { continue };
        if !seen.insert(instance.def_id()) { continue; }
        let mir = tcx.instance_mir(instance.def);
        let mut own = false;
        for statement in mir.basic_blocks.iter().flat_map(|b| &b.statements) {
            if let StatementKind::Coverage(_) = statement.kind {
                if let Some(inner) = statement.source_info.scope.inlined_instance(&mir.source_scopes) {
                    inlined.insert(inner.def_id());
                } else {
                    own = true;
                }
            }
        }
        if !own && mir.coverage_mir_info.is_some() {
            missing.insert(instance.def_id());
        }
    }
    let mut entries = Vec::new();
    for &local in tcx.mir_keys(()) {
        let def = local.to_def_id();
        if !tcx.is_eligible_for_coverage(local) || inlined.contains(&def)
            || (partitions.all_mono_items.contains(&def) && !missing.contains(&def))
        {
            continue;
        }
        let args = ty::GenericArgs::for_item(tcx, def, |p, _| match p.kind {
            ty::GenericParamDefKind::Lifetime => tcx.lifetimes.re_erased.into(),
            _ => tcx.mk_param_from_def(p),
        });
        entries.push(Instance::new_raw(def, args));
    }
    entries
}

pub fn finish(cx: &Cx<'_>) {
    let tcx = cx.tcx;
    let mut functions: Vec<_> = cx.counters.take().into_iter().map(|(i, symbol)| (i, Some(symbol))).collect();
    if cx.unit.is_code_coverage_dead_code_cgu() {
        functions.extend(unused(tcx).into_iter().map(|i| (i, None)));
    }
    if functions.is_empty() { return; }
    functions.sort_by_cached_key(|&(i, sym)| (sym.is_none(), tcx.symbol_name(i).name));
    let mut names = Vec::new();
    let mut data = section("__llvm_prf_data", vec![]);
    let mut records = Vec::new();
    let mut files = FxIndexMap::default();
    for (instance, counter) in functions {
        let Some(mir) = tcx.instance_mir(instance.def).coverage_mir_info.as_deref() else { continue };
        let Some(info) = tcx.coverage_codegen_info(instance.def) else { continue };
        let name = tcx.symbol_name(instance).name;
        let key = id(name.as_bytes());
        let source = if counter.is_some() { mir.function_source_hash } else { 0 };
        let mapped = !tcx.sess.coverage_options().discard_all_spans_in_codegen;
        if let Some(bytes) = mapped.then(|| mapping(tcx, &mir.mappings, info, counter.is_some(), &mut files)).flatten() {
            records.push((key, source, bytes));
        } else if counter.is_none() { continue; }
        if !names.is_empty() { names.push(1); }
        names.extend_from_slice(name.as_bytes());
        if let Some(symbol) = counter {
            // LLVM 23 InstrProfData.inc, 64-bit ELF. CounterPtr at offset 16
            // is relative to the record base, not to the relocation site.
            let offset = data.bytes.len();
            data.places.push((u32::try_from(offset + 16).unwrap(), symbol, 16));
            data.bytes.extend_from_slice(&key.to_le_bytes());
            data.bytes.extend_from_slice(&source.to_le_bytes());
            data.bytes.resize(offset + 56, 0);
            data.bytes.extend_from_slice(&info.num_counters.to_le_bytes());
            data.bytes.resize(offset + 72, 0);
        }
    }
    if !data.bytes.is_empty() {
        cx.private_data(data);
        cx.add_symbol(Named {
            name: "__llvm_profile_filename".into(), kind: Kind::Data, weak: false,
            linkage: Some((Linkage::WeakODR, Visibility::Hidden)),
            data: Some(Data { bytes: b"default_%m_%p.profraw\0".to_vec(), places: vec![], align: 1, mutable: false, section: None, kept: true, coverage: false }),
        });
    }
    if !names.is_empty() {
        let mut packed = vec![];
        block(&mut packed, &names);
        cx.private_data(section("__llvm_prf_names", packed));
    }
    if records.is_empty() { return; }
    let mut paths = vec![];
    let scope = RemapPathScopeComponents::COVERAGE;
    field(&mut paths, &tcx.sess.source_map().working_dir().path(scope).to_string_lossy());
    for name in files.values() { field(&mut paths, name); }
    let mut table = vec![];
    uleb(&mut table, (1 + files.len()) as u64);
    block(&mut table, &paths);
    let reference = id(&table);
    let mut map = vec![];
    for value in [0, u32::try_from(table.len()).unwrap(), 0, 6] {
        map.extend_from_slice(&value.to_le_bytes());
    }
    map.extend(table);
    map.resize(map.len().next_multiple_of(8), 0);
    cx.private_data(section("__llvm_covmap", map));
    for (key, source, bytes) in records {
        let mut entries = Vec::with_capacity((28 + bytes.len()).next_multiple_of(8));
        entries.extend_from_slice(&key.to_le_bytes());
        entries.extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_le_bytes());
        entries.extend_from_slice(&source.to_le_bytes());
        entries.extend_from_slice(&reference.to_le_bytes());
        entries.extend(bytes);
        entries.resize(entries.len().next_multiple_of(8), 0);
        let suffix = if source == 0 { "" } else { "u" };
        cx.add_symbol(Named {
            name: format!("__covrec_{key:X}{suffix}"), kind: Kind::Data, weak: false,
            linkage: Some((Linkage::LinkOnceODR, Visibility::Hidden)),
            data: Some(section("__llvm_covfun", entries)),
        });
    }
}
