//! Fills the form from MIR, through the same builder that rustc's LLVM back end implements. Loaded with `-Zcodegen-backend`.
//! `FILL_DUMP=directory` writes every function and what was refused.
#![feature(rustc_private)]
#![cfg_attr(feature = "native-only", feature(f16, f128))]

extern crate rustc_abi;
extern crate rustc_ast;
#[cfg(not(feature = "native-only"))]
extern crate rustc_codegen_llvm;
extern crate rustc_codegen_ssa;
extern crate rustc_data_structures;
extern crate rustc_driver;
extern crate rustc_errors;
#[cfg(feature = "native-only")]
extern crate rustc_fs_util;
extern crate rustc_hir;
extern crate rustc_index;
extern crate rustc_metadata;
extern crate rustc_middle;
extern crate rustc_session;
extern crate rustc_span;
extern crate rustc_structures;
extern crate rustc_symbol_mangling;
extern crate rustc_target;

mod asm;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod arm64_atomic;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod arm64_macho;
mod assembler;
mod bx;
mod cost;
mod crew;
mod cx;
mod emit;
#[cfg(feature = "native-only")]
mod float;
#[cfg(feature = "native-only")]
mod global;
mod intrinsic;
mod inform;
mod keep;
mod lanes;
mod lto;
#[cfg(feature = "native-only")]
mod native;
#[cfg(feature = "native-only")]
mod coverage;
#[cfg(feature = "native-only")]
mod parallel;
mod vectors;
mod same;
mod split;
mod types;
mod value;
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
mod x86_64;

use std::any::Any;
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::Mutex;
#[cfg(not(feature = "native-only"))]
use std::sync::atomic::{AtomicPtr, Ordering::Relaxed};
use std::time::Instant;

use rustc_ast::expand::allocator::AllocatorMethod;
#[cfg(not(feature = "native-only"))]
use rustc_codegen_llvm::{LlvmCodegenBackend, ModuleLlvm};
use rustc_codegen_ssa::back::archive::ArArchiveBuilderBuilder;
use rustc_codegen_ssa::back::link::link_binary;
use rustc_codegen_ssa::back::lto::{SerializedModule, ThinModule, ThinShared};
use rustc_codegen_ssa::back::write::{CodegenContext, EmitObj, FatLtoInput, ModuleConfig, OngoingCodegen, SharedEmitter, TargetMachineFactoryFn, ThinLtoInput};
use rustc_codegen_ssa::base::{codegen_crate, maybe_create_entry_wrapper};
use rustc_codegen_ssa::mono_item::MonoItemExt;
use rustc_codegen_ssa::traits::*;
use rustc_codegen_ssa::{CompiledModule, CompiledModules, CrateInfo, ModuleCodegen, TargetConfig};
use rustc_data_structures::profiling::SelfProfilerRef;
use rustc_errors::{DiagCtxt, DiagCtxtHandle};
use rustc_hir::def_id::LOCAL_CRATE;
use rustc_metadata::EncodedMetadata;
#[cfg(not(feature = "native-only"))]
use rustc_middle::dep_graph::DepKind;
use rustc_middle::dep_graph::{WorkProduct, WorkProductMap};
use rustc_middle::mono::CodegenUnit;
use rustc_middle::mono::MonoItemPartitions;
use rustc_middle::ty::TyCtxt;
use rustc_middle::util::Providers;
use rustc_session::config::{CodegenOptions, InstrumentCoverage, LtoCli, OptLevel, Options, OutputFilenames, OutputType, UnstableOptions};
#[cfg(not(feature = "native-only"))]
use rustc_session::config::PrintRequest;
use rustc_session::{CodegenBackendInit, EarlySession, IncrCompSession, Session};
use rustc_span::Symbol;
use rustc_structures::CrateType;

use crate::bx::Bx;
use crate::cx::{Cx, Function, Kind, Named, Place};

/// A filled codegen unit.
pub struct Unit {
    pub functions: Vec<Function>,
    pub raw: Vec<cx::Raw>,
    pub symbols: Vec<Named>,
    pub places: Vec<Place>,
    pub assembly: cx::Assembly,
    pub scopes: Vec<cx::Scope>,
    /// For the debugger: what `Op::Watch` refers to, types, namespaces, static variables with their symbols, scripts.
    pub variables: Vec<cx::Variable<object::Name>>,
    pub watched: Vec<cx::Watched>,
    pub types: Vec<(u32, std::sync::Arc<object::Type>)>,
    pub spaces: Vec<(u32, std::sync::Arc<object::Space>)>,
    pub globals: Vec<(u32, object::Global)>,
    pub scripts: Vec<u8>,
    /// DWARF's version, then producer, name and directory of the unit, if debug info is wanted.
    pub debug: Option<(u8, [String; 3])>,
    #[cfg(feature = "native-only")]
    pub dwarf: Option<std::sync::Arc<object::Split>>,
    #[cfg(feature = "native-only")]
    pub embedded: Option<Vec<u8>>,
    #[cfg(windows)]
    pub checksums: object::Checksums,
    /// Why LLVM has to make it.
    pub refused: Option<String>,
    pub nanoseconds: u64,
}
pub enum Module {
    /// Only for counting and for the interpreter (`FILL_DUMP`).
    Filled(Unit),
    #[cfg(feature = "native-only")]
    Native { unit: Unit, hidden: bool, items: usize },
    /// Finished.
    Object(Vec<u8>),
    /// For the program's step of LTO.
    Form(Vec<u8>),
    #[cfg(not(feature = "native-only"))]
    Llvm(ModuleLlvm),
    #[cfg(not(feature = "native-only"))]
    Gone,
}
#[cfg(not(feature = "native-only"))]
type L = LlvmCodegenBackend;

#[cfg(not(feature = "native-only"))]
fn llvm() -> L {
    // SAFETY: it is an empty struct whose only field is private; the size is checked by `transmute`.
    unsafe { std::mem::transmute::<(), L>(()) }
}

fn supported_target(o: &Options) -> bool {
    match o.target_triple.tuple().as_ref() {
        "x86_64-unknown-linux-gnu" => cfg!(all(target_os = "linux", target_arch = "x86_64")),
        "x86_64-pc-windows-msvc" => cfg!(all(target_os = "windows", target_arch = "x86_64")),
        "aarch64-apple-darwin" => cfg!(all(target_os = "macos", target_arch = "aarch64")),
        _ => false,
    }
}

/// Why LLVM makes the whole crate, as in stock: somebody asks for its own formats, or for what we do not have.
fn all_llvm(o: &Options, types: &[CrateType]) -> Option<&'static str> {
    let c = &o.cg;
    let z = &o.unstable_opts;
    let formats = |t: &OutputType| matches!(t, OutputType::Assembly | OutputType::Bitcode | OutputType::LlvmAssembly | OutputType::ThinLinkBitcode);
    let lto = lto::wanted(o, types);
    let embed = lto::embed(o, types);
    let reasons = [
        (!lto && !embed && (!matches!(c.lto, LtoCli::Unspecified | LtoCli::No) || c.linker_plugin_lto.enabled()), "whole crate: LTO"),
        (!lto && !embed && c.embed_bitcode && types.contains(&CrateType::Rlib), "whole crate: a library with bitcode"),
        (o.output_types.keys().any(formats) || c.save_temps, "whole crate: assembly or bitcode asked for"),
        #[cfg(not(feature = "native-only"))]
        (c.target_cpu.is_some() || !c.target_feature.is_empty(), "whole crate: target-cpu or target-feature"),
        (!c.llvm_args.is_empty() || !c.passes.is_empty() || c.code_model.is_some(), "whole crate: options for LLVM"),
        ((!cfg!(all(feature = "native-only", target_os = "linux")) && c.instrument_coverage != InstrumentCoverage::No) || c.profile_generate.enabled() || c.profile_use.is_some(), "whole crate: coverage or profiles"),
        (z.sanitizer != Default::default(), "whole crate: a sanitizer"),
        (o.debuginfo == rustc_session::config::DebugInfo::LineDirectivesOnly, "whole crate: debug info of line directives only"),
        // A final LTO step may optimize a library built at opt-level 0.
        #[cfg(not(all(feature = "native-only", any(
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "macos", target_arch = "aarch64"),
        ))))]
        (o.debuginfo == rustc_session::config::DebugInfo::Full && (lto && matches!(types, [CrateType::Rlib]) || o.optimize != OptLevel::No) && form::switch("FILL_VARS").as_deref() != Ok("1"), "whole crate: variables for a debugger in optimized code"),
        // After `--remap-path-prefix` or trim-paths: stock's reader puts the directory of the unit that inlined a file before that of the file,
        // and the one unit of a joined program cannot say both.
        (lto && o.debuginfo != rustc_session::config::DebugInfo::None && !o.working_dir.path(rustc_span::RemapPathScopeComponents::DEBUGINFO).is_absolute(), "whole crate: lines with a relative directory, for LTO"),
        #[cfg(not(feature = "native-only"))]
        (matches!(o.optimize, OptLevel::Size | OptLevel::SizeMin), "whole crate: opt-level s or z"),
        #[cfg(not(feature = "native-only"))]
        (cfg!(target_os = "macos") && o.optimize != OptLevel::No, "whole crate: optimized code on Darwin"),
        (!supported_target(o), "whole crate: another target"),
        (cfg!(windows) && !matches!(o.debuginfo, rustc_session::config::DebugInfo::None | rustc_session::config::DebugInfo::LineTablesOnly), "whole crate: debug info on Windows"),
        (form::switch_os("FILL_LLVM").is_some(), "whole crate: FILL_LLVM"),
    ];
    reasons.iter().find(|r| r.0).map(|r| r.1).or_else(|| changed(o))
}
/// An option that changes the code or its form in a way that we do not know. Nothing of the kind may be dropped in silence.
fn changed(o: &Options) -> Option<&'static str> {
    macro_rules! look {
        ($now:expr, $stock:expr, $($name:ident)*) => {{
            let (now, stock) = ($now, $stock);
            $(if now.$name != stock.$name {
                return Some(concat!("whole crate: the option ", stringify!($name)));
            })*
        }};
    }
    #[cfg(not(all(feature = "native-only", target_os = "linux", target_arch = "x86_64")))]
    look!(&o.cg, CodegenOptions::default(), jump_tables);
    #[cfg(not(all(feature = "native-only", any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64"),
    ))))]
    look!(&o.cg, CodegenOptions::default(), force_frame_pointers);
    look!(&o.cg, CodegenOptions::default(), force_unwind_tables no_prepopulate_passes no_redzone no_vectorize_loops no_vectorize_slp profile_sample_use relocation_model remark);
    look!(&o.unstable_opts, UnstableOptions::default(),
        annotate_moves autodiff autodiff_post_passes branch_protection cf_protection codegen_emit_retag codegen_source_order debug_info_type_line_numbers debuginfo_compression
        debuginfo_for_profiling direct_access_external_data ehcont_guard embed_source emit_stack_sizes fixed_x18 function_return
        function_sections has_thread_local indirect_branch_cs_prefix inline_llvm instrument_mcount instrument_xray large_data_threshold lint_llvm_ir llvm_module_flag
        llvm_plugins llvm_target_feature llvm_time_trace llvm_writable merge_functions min_function_alignment no_generate_arange_section no_unique_section_names offload packed_stack
        panic_in_drop patchable_function_entry plt pointer_authentication print_codegen_stats print_codegen_stats_json print_llvm_passes reg_struct_return regparm
        relax_elf_relocations remark_dir retpoline retpoline_external_thunk small_data_threshold split_dwarf_inlining split_dwarf_kind split_lto_unit src_hash_algorithm
        stack_protector time_llvm_passes trap_unreachable tune_cpu use_ctors_section use_sync_unwind verbose_asm verify_llvm_ir
        virtual_function_elimination);
    if let Some(visibility) = o.unstable_opts.default_visibility
        && !(cfg!(feature = "native-only") && matches!(visibility, rustc_target::spec::SymbolVisibility::Protected))
    {
        return Some("whole crate: the option default_visibility");
    }
    if let Some(model) = o.unstable_opts.tls_model
        && !(cfg!(all(feature = "native-only", target_os = "linux", target_arch = "x86_64"))
            && matches!(model, rustc_target::spec::TlsModel::InitialExec | rustc_target::spec::TlsModel::GeneralDynamic))
    {
        return Some("whole crate: the option tls_model");
    }
    use rustc_target::spec::SplitDebuginfo;
    // Darwin's unpacked DWARF stays in the object. The linker records its location.
    if !cfg!(feature = "native-only") && o.cg.split_debuginfo.is_some_and(|s| s != SplitDebuginfo::Off && !(s == SplitDebuginfo::Unpacked && o.target_triple.tuple() == "aarch64-apple-darwin")) {
        return Some("whole crate: debug info in files of its own");
    }
    let dwarf = o.cg.dwarf_version.or(o.unstable_opts.dwarf_version);
    dwarf.is_some_and(|v| v < 4).then_some("whole crate: an old version of DWARF")
}
thread_local! {
    // Concurrent units report the checks done by their own workers.
    static CHECKED: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}
/// One line in `FILL_LOG`: name, functions, "ours" or the reason for LLVM.
fn log(name: &str, functions: usize, why: &str) {
    if let Some(to) = std::env::var_os("FILL_LOG") {
        // One write, because many compilers share the file.
        let line = format!("{name}\t{functions}\t{why}\n");
        let _ = std::fs::OpenOptions::new().append(true).create(true).open(&to).and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
        checked(name);
    }
}
/// A gate must be able to show that the checks ran: beside the log, name, functions with all checks, functions with the cheap ones.
fn checked(name: &str) {
    if let Some(mut beside) = std::env::var_os("FILL_LOG") {
        let [all, cheap] = CHECKED.take();
        beside.push(".checks");
        let line = format!("{name}\t{all}\t{cheap}\n");
        let _ = std::fs::OpenOptions::new().append(true).create(true).open(beside).and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
    }
}
fn dumps() -> bool {
    form::switch_os("FILL_DUMP").is_some()
}

static STOCK: std::sync::OnceLock<for<'a> fn(TyCtxt<'a>, ()) -> MonoItemPartitions<'a>> = std::sync::OnceLock::new();

fn partition(p: &mut Providers) {
    STOCK.get_or_init(|| p.queries.collect_and_partition_mono_items);
    p.queries.collect_and_partition_mono_items = |tcx, ()| {
        let units = STOCK.get().unwrap()(tcx, ());
        // Coverage puts unused functions in one specific archive member.
        if tcx.sess.instrument_coverage() || all_llvm(&tcx.sess.opts, tcx.crate_types()).is_some() || dumps() || form::switch_os("FILL_WHOLE").is_some() {
            return units;
        }
        let all = quiet("splitting", || split::split(tcx, units)).unwrap_or_else(|why| {
            log("split", 0, &why);
            units
        });
        types::forget();
        all
    };
}

#[derive(Clone, Default)]
struct Fill {
    #[cfg(feature = "native-only")]
    allocator: std::sync::Arc<Mutex<native::Allocator>>,
    #[cfg(feature = "native-only")]
    dwarf: Option<std::sync::Arc<object::Split>>,
}

#[cfg(not(feature = "native-only"))]
impl CodegenBackend for Fill {
    fn name(&self) -> &'static str {
        "llvm"
    }
    fn init(&mut self, sess: &EarlySession) -> CodegenBackendInit {
        #[cfg(feature = "plant")]
        opt::tidy::PLANT.store(form::switch("FILL_PLANT").map_or(0, |n| n.parse().unwrap()), std::sync::atomic::Ordering::Relaxed);
        let mut i = L::new().init(sess);
        if all_llvm(&sess.opts, &sess.opts.crate_types).is_none() {
            // Without the bodies that LLVM replaces, a function of ours that uses them could not be linked.
            i.replaced_intrinsics.clear();
            // Otherwise rustc warns that thin LTO is not to be had.
            i.thin_lto_supported = lto::wanted(&sess.opts, &sess.opts.crate_types) && sess.opts.cg.lto == LtoCli::Thin;
        }
        i
    }
    fn print(&self, req: &PrintRequest, out: &mut String, sess: &Session) {
        L::new().print(req, out, sess)
    }
    fn print_passes(&self) {
        L::new().print_passes()
    }
    fn print_version(&self) {
        L::new().print_version()
    }
    fn has_zstd(&self) -> bool {
        L::new().has_zstd()
    }
    fn has_mnemonic(&self, sess: &Session, m: &str) -> bool {
        L::new().has_mnemonic(sess, m)
    }
    fn target_config(&self, sess: &EarlySession) -> TargetConfig {
        L::new().target_config(sess)
    }
    fn target_cpu(&self, sess: &Session) -> String {
        L::new().target_cpu(sess)
    }
    fn provide(&self, p: &mut Providers) {
        L::new().provide(p);
        partition(p);
    }
    fn codegen_crate(&self, tcx: TyCtxt<'_>) -> Box<dyn Any> {
        let part = lto::choose(tcx);
        match all_llvm(&tcx.sess.opts, tcx.crate_types()) {
            Some(why) if !dumps() && part == lto::Part::None => {
                if std::env::var_os("FILL_LOG").is_some() && tcx.sess.opts.output_types.should_codegen() {
                    let units = tcx.collect_and_partition_mono_items(()).codegen_units;
                    log(tcx.crate_name(LOCAL_CRATE).as_str(), units.iter().map(|u| u.items().len()).sum(), why);
                }
                L::new().codegen_crate(tcx)
            }
            _ => {
                bx::LINES.with_borrow_mut(Vec::clear);
                let all = codegen_crate(self.clone(), tcx);
                types::forget();
                Box::new(all)
            }
        }
    }
    fn link(&self, sess: &Session, modules: CompiledModules, mut info: CrateInfo, metadata: EncodedMetadata, out: &OutputFilenames) {
        if matches!(lto::part(), lto::Part::Program { .. }) {
            // rustc leaves out what it thinks LTO has read. The linker takes from each library only the machine code that is asked for.
            let read = lto::READ.lock().unwrap();
            let rest = info.used_crates.iter().copied().filter(|c| !info.used_crate_source[c].rlib.as_ref().is_some_and(|p| read.contains(p)));
            info.is_no_builtins.extend(rest);
        }
        link_binary(sess, &ArArchiveBuilderBuilder, modules, info, metadata, out, self.name());
    }
    fn join_codegen(&self, ongoing: Box<dyn Any>, sess: &Session, incr: Option<&IncrCompSession>, out: &OutputFilenames, info: &CrateInfo) -> (CompiledModules, WorkProductMap) {
        match ongoing.downcast::<OngoingCodegen<Fill>>() {
            Ok(o) => {
                SESSION.store((sess as *const Session).cast_mut(), Relaxed);
                rustc_span::with_session_globals(|g| GLOBALS.store((g as *const rustc_span::SessionGlobals).cast_mut(), Relaxed));
                let mut all = o.join(sess, incr, info);
                SESSION.store(std::ptr::null_mut(), Relaxed);
                GLOBALS.store(std::ptr::null_mut(), Relaxed);
                all.0.modules.append(&mut lto::BESIDE.lock().unwrap());
                all
            }
            Err(o) => L::new().join_codegen(o, sess, incr, out, info),
        }
    }
}

#[cfg(not(feature = "native-only"))]
/// Whether LLVM makes the crate of a program that takes part in our LTO, because libraries have forms.
fn llvm_beside(tcx: TyCtxt<'_>) -> Option<&'static str> {
    matches!(lto::part(), lto::Part::Program { llvm: true }).then(|| all_llvm(&tcx.sess.opts, tcx.crate_types())).flatten()
}

impl ExtraBackendMethods for Fill {
    type Module = Module;
    fn codegen_allocator(&self, tcx: TyCtxt<'_>, name: &str, methods: &[AllocatorMethod]) -> Module {
        use rustc_ast::expand::allocator::{NO_ALLOC_SHIM_IS_UNSTABLE, default_fn_name, global_fn_name};
        use rustc_target::spec::SymbolVisibility;
        #[cfg(not(feature = "native-only"))]
        if dumps() || !supported_target(&tcx.sess.opts) {
            return Module::Llvm(llvm().codegen_allocator(tcx, name, methods));
        }
        let mangled = |n: &str| rustc_symbol_mangling::mangle_internal_symbol(tcx, n);
        let mut all: Vec<_> = methods.iter().map(|m| (mangled(&global_fn_name(m.name)), Some(mangled(&default_fn_name(m.name))))).collect();
        all.push((mangled(NO_ALLOC_SHIM_IS_UNSTABLE), None));
        #[cfg(not(feature = "native-only"))]
        if tcx.sess.target.arch.desc() == "x86_64" && tcx.sess.target.os.desc() == "linux" {
            *lto::ALLOCATOR.lock().unwrap() = all.clone();
        }
        let reach = match tcx.sess.default_visibility() {
            SymbolVisibility::Hidden => object::Reach::Hidden,
            SymbolVisibility::Protected => object::Reach::Protected,
            SymbolVisibility::Interposable => object::Reach::Global,
        };
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let result = arm64_macho::allocator(&all, reach);
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        let result = x86_64::allocator(&all, reach);
        #[cfg(feature = "native-only")]
        {
            let local = !matches!(reach, object::Reach::Global) || tcx.crate_types() == [CrateType::Executable];
            // A linker wrapper must see the original unresolved reference. A response file can request one too.
            let wrap = tcx.sess.opts.cg.link_args.iter().any(|arg| arg.contains("-wrap") || arg.contains('@'));
            self.allocator.lock().unwrap().shims = if local && !wrap { all } else { Vec::new() };
        }
        match result {
            Ok(o) => Module::Object(o),
            #[cfg(not(feature = "native-only"))]
            Err(_) => Module::Llvm(llvm().codegen_allocator(tcx, name, methods)),
            #[cfg(feature = "native-only")]
            Err(e) => tcx.dcx().fatal(format!("Scint could not emit {name}: {e}")),
        }
    }
    #[cfg(feature = "native-only")]
    fn compile_codegen_unit(&self, tcx: TyCtxt<'_>, name: Symbol, _: bool) -> (ModuleCodegen<Module>, u64) {
        native::compile(tcx, name)
    }
    #[cfg(not(feature = "native-only"))]
    fn compile_codegen_unit(&self, tcx: TyCtxt<'_>, name: Symbol, bitcode: bool) -> (ModuleCodegen<Module>, u64) {
        if split::is_llvms(name) {
            return as_ours(llvm().compile_codegen_unit(tcx, name, bitcode));
        }
        if let Some(why) = llvm_beside(tcx) {
            log(name.as_str(), tcx.codegen_unit(name).items().len(), why);
            return as_ours(llvm().compile_codegen_unit(tcx, name, bitcode));
        }
        let start = Instant::now();
        let ours = |r: Result<Module, String>| {
            log(name.as_str(), tcx.codegen_unit(name).items().len(), r.as_ref().err().map_or("ours", |w| w));
            r.ok()
        };
        // A task without a name, because only the one who makes the unit may record what the unit depends on. LLVM reads more than we do.
        let unit = tcx.codegen_unit(name);
        let (module, reads) = tcx.dep_graph.with_anon_task(tcx, DepKind::TraitSelect, || ours(unit_module(tcx, unit)));
        match module {
            Some(m) => {
                let (m, _) = tcx.dep_graph.with_task(unit.codegen_dep_node(tcx), tcx, || { tcx.dep_graph.read_index(reads); m }, None);
                let cost = start.elapsed().as_nanos() as u64;
                (ModuleCodegen::new_regular(name.to_string(), m), cost)
            }
            None => as_ours(llvm().compile_codegen_unit(tcx, name, bitcode)),
        }
    }
}
#[cfg(not(feature = "native-only"))]
fn as_ours((m, cost): (ModuleCodegen<ModuleLlvm>, u64)) -> (ModuleCodegen<Module>, u64) {
    (ModuleCodegen { name: m.name, module_llvm: Module::Llvm(m.module_llvm), kind: m.kind, thin_lto_buffer: m.thin_lto_buffer }, cost)
}
#[cfg(not(feature = "native-only"))]
/// The other way, if it is LLVM's.
fn as_llvm(m: &mut ModuleCodegen<Module>) -> Option<ModuleCodegen<ModuleLlvm>> {
    match std::mem::replace(&mut m.module_llvm, Module::Gone) {
        Module::Llvm(l) => Some(ModuleCodegen { name: std::mem::take(&mut m.name), module_llvm: l, kind: m.kind, thin_lto_buffer: m.thin_lto_buffer.take() }),
        other => {
            m.module_llvm = other;
            None
        }
    }
}

/// A panic of ours becomes a reason for LLVM. What the filling keeps from unit to unit may be half done then.
fn quiet<T>(what: &str, f: impl FnOnce() -> T) -> Result<T, String> {
    opt::quiet::catch_unless(f, |e| e.is::<rustc_errors::FatalErrorMarker>()).map_err(|why| {
        bx::LINES.with_borrow_mut(Vec::clear);
        types::forget();
        format!("a panic in {what}: {why}")
    })
}
/// `FILL_BREAK=form:PASS:NAME`: that pass of a unit or of LTO breaks the form of the function whose symbol ends with NAME; `store:PASS:NAME`
/// the same while a library writes its forms. PASS can be `all`. For tests.
fn wrecks(when: &str, unit: &Unit) -> (u32, &'static str) {
    static NAME: std::sync::LazyLock<Option<String>> = std::sync::LazyLock::new(|| form::switch("FILL_BREAK").ok());
    let of = |v: &'static String| {
        let (pass, name) = v.strip_prefix(when)?.strip_prefix(':')?.split_once(':')?;
        Some((unit.functions.iter().map(|f| f.sym).find(|&s| unit.symbols[s as usize].name.ends_with(name))?, pass))
    };
    NAME.as_ref().and_then(of).unwrap_or((u32::MAX, ""))
}
/// `FILL_BREAK=NAME`: a panic in the code generator for each function with that in its name; `fill:NAME` while it is filled. For tests.
fn breaks(filling: bool, name: &str) {
    static NAME: std::sync::LazyLock<Option<String>> = std::sync::LazyLock::new(|| form::switch("FILL_BREAK").ok());
    if let Some(v) = &*NAME {
        let (at, n) = v.strip_prefix("fill:").map_or((false, &v[..]), |n| (true, n));
        assert!(at != filling || !name.contains(n), "FILL_BREAK");
    }
}
pub fn unit_module<'tcx>(tcx: TyCtxt<'tcx>, whole: &'tcx CodegenUnit<'tcx>) -> Result<Module, String> {
    let mut cost = if whole.name().as_str() == "trial" { None } else { cost::Cost::new() };
    let start = Instant::now();
    let level = tcx.sess.opts.optimize;
    let optimize = level != OptLevel::No;
    let mut unit = quiet("filling", || fill_unit(tcx, whole))?;
    unit.nanoseconds = start.elapsed().as_nanos() as u64;
    if let Some(c) = &mut cost {
        c.lap(0);
    }
    if dumps() {
        return Ok(Module::Filled(unit));
    }
    // FILL_REPEAT=N, for cost.sh: fills again N times and prints statements, instructions, and the time of the first, the fastest and the machine code.
    if let Some(n) = form::switch("FILL_REPEAT").ok().and_then(|n| n.parse::<u32>().ok())
        && whole.name().as_str() != "trial"
    {
        let time = |f: &mut dyn FnMut()| {
            let s = Instant::now();
            f();
            s.elapsed().as_nanos() as u64
        };
        let again = (0..n).map(|_| time(&mut || drop(fill_unit(tcx, whole)))).min().unwrap_or(0);
        let code = (0..5).map(|_| { let mut u = Some(fill_unit(tcx, whole)); time(&mut || drop(emit::object(u.take().unwrap(), false, level, false, None))) }).min().unwrap_or(0);
        let insts: usize = unit.functions.iter().filter_map(|f| f.body.as_ref().ok()).map(|b| b.insts.len()).sum();
        let mir: usize = whole.items().values().map(|d| d.size_estimate).sum();
        eprintln!("COST {} {} {mir} {insts} {} {again} {code}", tcx.crate_name(LOCAL_CRATE), whole.items().len(), unit.nanoseconds);
    }
    #[cfg(not(feature = "native-only"))]
    if let Some(d) = form::switch_os("FILL_KEEP").filter(|_| whole.name().as_str() != "trial") {
        let form = keep::keep(&mut unit, 0, 0, optimize)?;
        std::fs::write(std::path::Path::new(&d).join(format!("{}.form", whole.name())), form).map_err(|e| e.to_string())?;
    }
    #[cfg(not(feature = "native-only"))]
    let save = lto::part() != lto::Part::None;
    #[cfg(feature = "native-only")]
    let save = (lto::wanted(&tcx.sess.opts, tcx.crate_types()) || lto::embed(&tcx.sess.opts, tcx.crate_types())) && {
        // rustc_codegen_ssa::back::link::ignored_for_lto links these crates as machine code.
        tcx.sess.target.no_builtins
            || tcx.crate_types() != [CrateType::Rlib]
            || !(tcx.is_compiler_builtins(LOCAL_CRATE) || rustc_hir::find_attr!(tcx.hir_krate_attrs(), NoBuiltins))
    };
    if save && whole.name().as_str() != "trial" {
        if let Some(why) = &unit.refused {
            return Err(why.clone());
        }
        let form = quiet("the form for LTO", || keep::keep(&mut unit, lto::stamp(tcx.sess.cfg_version), 0, optimize))??;
        if !lto::embed(&tcx.sess.opts, tcx.crate_types()) {
            return Ok(Module::Form(form));
        }
        #[cfg(feature = "native-only")]
        { unit.embedded = Some(form); }
    }
    #[cfg(feature = "native-only")]
    {
        unit.dwarf = native::split(tcx, whole.name().as_str());
        if (!optimize && cost.is_none()) || unit.dwarf.is_some() {
            return Ok(Module::Native { unit, hidden: tcx.is_compiler_builtins(LOCAL_CRATE), items: whole.items().len() });
        }
    }
    let (functions, insts) = (unit.functions.len(), if cost.is_some() { unit.functions.iter().filter_map(|f| f.body.as_ref().ok()).map(|b| b.insts.len()).sum() } else { 0 });
    let object = emit::object(unit, tcx.is_compiler_builtins(LOCAL_CRATE), level, false, cost.as_mut());
    if let (Some(c), Ok(_)) = (&mut cost, &object) {
        c.lap(2);
        let mir = whole.items().iter().filter(|(i, _)| matches!(i, rustc_middle::mono::MonoItem::Fn(_))).map(|(_, d)| d.size_estimate).sum();
        c.write(tcx.crate_name(LOCAL_CRATE).as_str(), whole.name().as_str(), [functions, mir, insts]);
    }
    object.map(Module::Object)
}

fn fill_unit<'tcx>(tcx: TyCtxt<'tcx>, unit: &'tcx CodegenUnit<'tcx>) -> Unit {
    let items = unit.items_in_deterministic_order(tcx);
    #[cfg(feature = "native-only")]
    if let Some(cx) = parallel::fill(tcx, unit, &items) {
        return finish_unit(cx);
    }
    let mut cx = Cx::new(tcx, unit);
    predefine(&mut cx, &items);
    define(&mut cx, &items);
    finish_unit(cx)
}

type Item<'tcx> = (rustc_middle::mono::MonoItem<'tcx>, rustc_middle::mono::MonoItemData);

fn predefine<'tcx>(cx: &mut Cx<'tcx>, items: &[Item<'tcx>]) {
    let name = cx.unit.name();
    for &(item, data) in items {
        item.predefine::<Bx<'_, '_>>(cx, name.as_str(), data.linkage, data.visibility);
    }
}

fn define<'tcx>(cx: &mut Cx<'tcx>, items: &[Item<'tcx>]) {
    let name = cx.unit.name();
    for &(item, data) in items {
        if !form::SHIPPED {
            breaks(true, item.symbol_name(cx.tcx).name);
        }
        item.define::<Bx<'_, '_>>(cx, name.as_str(), data);
        cx.finish();
    }
}

fn finish_unit<'tcx>(cx: Cx<'tcx>) -> Unit {
    let (tcx, unit, name) = (cx.tcx, cx.unit, cx.unit.name());
    maybe_create_entry_wrapper::<Bx<'_, '_>>(&cx, unit);
    cx.finish();
    #[cfg(feature = "native-only")]
    if tcx.sess.instrument_coverage() {
        coverage::finish(&cx);
    }
    cx.finish_types();
    let used = cx.used.take();
    // Resolve rustc symbols before moving the unit to a worker without session globals.
    let variables = cx.variables.take().into_iter().map(|cx::Variable { name, ty, scope, argument, line }| {
        cx::Variable { name: name.as_str().into(), ty, scope, argument, line }
    }).collect();
    Unit {
        refused: cx.llvm.get().map(String::from),
        functions: cx.done.take(),
        symbols: cx.symbols.take(),
        places: cx.places.take(),
        assembly: cx.assembly.into_inner(),
        scopes: cx.scopes.take(),
        variables,
        watched: cx.watched.take(),
        types: used.types,
        spaces: used.spaces,
        raw: cx.raw.take(),
        globals: cx.globals.take(),
        scripts: cx.scripts.take(),
        #[cfg(feature = "native-only")]
        dwarf: None,
        #[cfg(feature = "native-only")]
        embedded: None,
        #[cfg(windows)]
        checksums: cx.checksums.take(),
        debug: (tcx.sess.opts.debuginfo != rustc_session::config::DebugInfo::None).then(|| {
            use rustc_span::RemapPathScopeComponents;
            let main = tcx.sess.local_crate_source_file().map_or_else(|| tcx.crate_name(LOCAL_CRATE).to_string(), |f| f.path(RemapPathScopeComponents::DEBUGINFO).to_string_lossy().into_owned());
            let directory = tcx.sess.psess.source_map().working_dir().path(RemapPathScopeComponents::DEBUGINFO).to_string_lossy().into_owned();
            let version = if tcx.sess.dwarf_version() < 5 { 4 } else { 5 };
            // Stock's name for the producer: gdb looks at its beginning to decide how it skips prologues.
            (version, [format!("clang LLVM (rustc version {})", tcx.sess.cfg_version), format!("{main}/@/{name}"), directory])
        }),
        nanoseconds: 0,
    }
}

#[cfg(not(feature = "native-only"))]
static SESSION: AtomicPtr<Session> = AtomicPtr::new(std::ptr::null_mut());
#[cfg(not(feature = "native-only"))]
/// rustc sets them for its own threads only, and names of sections are in them.
static GLOBALS: AtomicPtr<rustc_span::SessionGlobals> = AtomicPtr::new(std::ptr::null_mut());
/// The program's step of thin LTO, until a thread takes it.
pub struct Pending {
    modules: Mutex<Vec<FatLtoInput<Fill>>>,
    exported: Vec<String>,
    rlibs: Vec<PathBuf>,
    #[cfg(not(feature = "native-only"))]
    files: Vec<PathBuf>,
}
pub enum Buffer {
    #[cfg(not(feature = "native-only"))]
    Llvm(<L as WriteBackendMethods>::ModuleBuffer),
    /// A form or an object.
    Ours(bool, Vec<u8>),
}
impl ModuleBufferMethods for Buffer {
    fn data(&self) -> &[u8] {
        match self {
            #[cfg(not(feature = "native-only"))]
            Buffer::Llvm(b) => b.data(),
            Buffer::Ours(_, b) => b,
        }
    }
}
#[cfg(not(feature = "native-only"))]
impl WriteBackendMethods for Fill {
    type Module = Module;
    type TargetMachine = <L as WriteBackendMethods>::TargetMachine;
    type ModuleBuffer = Buffer;
    type ThinData = Pending;

    fn target_machine_factory(&self, sess: &Session, level: OptLevel) -> TargetMachineFactoryFn<Self> {
        llvm().target_machine_factory(sess, level)
    }
    fn optimize_and_codegen_fat_lto(sess: &Session, cgcx: &CodegenContext, emitter: &SharedEmitter, _: TargetMachineFactoryFn<Self>, exported: &[String], rlibs: &[PathBuf], modules: Vec<FatLtoInput<Self>>) -> CompiledModule {
        let mut own = vec![];
        let mut llvms: Vec<FatLtoInput<L>> = vec![];
        let fatal = |e: String| -> ! { sess.dcx().fatal(format!("LTO: {e}")) };
        for m in modules {
            let mut m = match m {
                FatLtoInput::InMemory(m) => m,
                FatLtoInput::Serialized { name, bitcode_path } => {
                    llvms.push(FatLtoInput::Serialized { name, bitcode_path });
                    continue;
                }
            };
            if let Some(m) = as_llvm(&mut m) {
                llvms.push(FatLtoInput::InMemory(m));
            } else if let Module::Form(f) = &mut m.module_llvm {
                own.push(std::mem::take(f));
            } else if !matches!(m.module_llvm, Module::Gone) {
                let m = Self::codegen(cgcx, &sess.prof, emitter, m, &cgcx.module_config);
                lto::BESIDE.lock().unwrap().push(m);
            }
        }
        let read = |m: &CompiledModule| m.object.as_ref().map(std::fs::read).transpose().map(Option::unwrap_or_default).map_err(|e| e.to_string());
        let beside = lto::BESIDE.lock().unwrap().iter().map(read).collect::<Result<Vec<_>, _>>().unwrap_or_else(|e| fatal(e));
        let stock = |rlibs: &[PathBuf], kept: &[String]| {
            if rlibs.is_empty() && llvms.is_empty() {
                return Ok(None);
            }
            let m = lto::fat(cgcx, |cgcx| L::optimize_and_codegen_fat_lto(sess, cgcx, emitter, llvm().target_machine_factory(sess, cgcx.opt_level), kept, rlibs, llvms));
            let object = read(&m)?;
            lto::BESIDE.lock().unwrap().push(m);
            Ok(Some(object))
        };
        let (level, name) = (sess.opts.optimize, format!("{}.lto", sess.opts.crate_name.as_deref().unwrap_or("program")));
        let object = lto::program(lto::stamp(sess.cfg_version), exported, rlibs, own, &beside, level, stock).unwrap_or_else(|e| fatal(e));
        write_object(cgcx, &name, &object).unwrap_or_else(|e| fatal(e));
        ModuleCodegen::<Module>::new_regular(name, Module::Gone).into_compiled_module(true, false, false, false, false, &cgcx.output_filenames)
    }
    fn run_thin_lto(cgcx: &CodegenContext, _: &SelfProfilerRef, dcx: DiagCtxtHandle<'_>, exported: &[String], rlibs: &[PathBuf], modules: Vec<ThinLtoInput<Self>>) -> (Vec<ThinModule<Self>>, Vec<WorkProduct>) {
        thin_work(cgcx, dcx, exported, rlibs, modules)
    }
    fn optimize(cgcx: &CodegenContext, prof: &SelfProfilerRef, emitter: &SharedEmitter, module: &mut ModuleCodegen<Module>, config: &ModuleConfig) {
        if let Some(mut m) = as_llvm(module) {
            match lto::part() {
                lto::Part::None | lto::Part::Program { llvm: true } => L::optimize(cgcx, prof, emitter, &mut m, config),
                lto::Part::Library => lto::alone(cgcx, config, |cgcx, config| L::optimize(cgcx, prof, emitter, &mut m, config)),
                lto::Part::Program { llvm: false } => {
                    // Finished here: the step of LTO only wants to know what it names. `module` stays empty.
                    module.name = m.name.clone();
                    let done = lto::alone(cgcx, config, |cgcx, config| {
                        L::optimize(cgcx, prof, emitter, &mut m, config);
                        L::codegen(cgcx, prof, emitter, m, config)
                    });
                    return lto::BESIDE.lock().unwrap().push(done);
                }
            }
            *module = as_ours((m, 0)).0;
        }
    }
    fn optimize_and_codegen_thin(cgcx: &CodegenContext, _: &SelfProfilerRef, emitter: &SharedEmitter, tm: TargetMachineFactoryFn<Self>, thin: ThinModule<Self>) -> CompiledModule {
        // SAFETY: `join_codegen` waits for this and holds the session.
        let (sess, globals) = unsafe { SESSION.load(Relaxed).as_ref().zip(GLOBALS.load(Relaxed).as_ref()) }.expect("only `join_codegen` gets here");
        let p = &thin.shared.data;
        let modules = std::mem::take(&mut *p.modules.lock().unwrap());
        let m = rustc_span::set_session_globals_then(globals, || Self::optimize_and_codegen_fat_lto(sess, cgcx, emitter, tm, &p.exported, &p.rlibs, modules));
        p.files.iter().for_each(|f| drop(std::fs::remove_file(f)));
        m
    }
    fn codegen(cgcx: &CodegenContext, prof: &SelfProfilerRef, emitter: &SharedEmitter, mut module: ModuleCodegen<Module>, config: &ModuleConfig) -> CompiledModule {
        if let Some(m) = as_llvm(&mut module) {
            return if lto::part() == lto::Part::Library { lto::alone(cgcx, config, |cgcx, config| L::codegen(cgcx, prof, emitter, m, config)) } else { L::codegen(cgcx, prof, emitter, m, config) };
        }
        write_module(cgcx, emitter, module, config)
    }
    fn serialize_module(module: Module, thin: bool) -> Buffer {
        match module {
            Module::Llvm(m) => Buffer::Llvm(L::serialize_module(m, thin)),
            Module::Form(f) => Buffer::Ours(true, f),
            Module::Object(o) => Buffer::Ours(false, o),
            _ => Buffer::Ours(false, vec![]),
        }
    }
}

/// The same step as for fat LTO: the whole program at once costs us less than stock's summaries save. `optimize_and_codegen_thin` takes it.
fn thin_work(_cgcx: &CodegenContext, dcx: DiagCtxtHandle<'_>, exported: &[String], rlibs: &[PathBuf], modules: Vec<ThinLtoInput<Fill>>) -> (Vec<ThinModule<Fill>>, Vec<WorkProduct>) {
    #[cfg(not(feature = "native-only"))]
    let mut files = vec![];
    let modules = modules.into_iter().map(|m| {
        let ThinLtoInput::Red { name, buffer: SerializedModule::Local(b) } = m else { dcx.fatal("LTO: a module of an incremental build") };
        match b {
            #[cfg(not(feature = "native-only"))]
            Buffer::Ours(_, b) if b.is_empty() => FatLtoInput::InMemory(ModuleCodegen::new_regular(name, Module::Gone)),
            Buffer::Ours(form, b) => FatLtoInput::InMemory(ModuleCodegen::new_regular(name, if form { Module::Form(b) } else { Module::Object(b) })),
            #[cfg(not(feature = "native-only"))]
            Buffer::Llvm(b) => {
                let bitcode_path = _cgcx.output_filenames.temp_path_for_cgu(OutputType::Bitcode, &name);
                std::fs::write(&bitcode_path, b.data()).unwrap_or_else(|e| dcx.fatal(format!("LTO: could not write {}: {e}", bitcode_path.display())));
                files.push(bitcode_path.clone());
                FatLtoInput::Serialized { name, bitcode_path }
            }
        }
    }).collect();
    let data = Pending { modules: Mutex::new(modules), exported: exported.to_vec(), rlibs: rlibs.to_vec(), #[cfg(not(feature = "native-only"))] files };
    let shared = ThinShared { data, modules: vec![SerializedModule::FromRlib(vec![])], module_names: vec![c"program".into()] };
    (vec![ThinModule { shared: shared.into(), idx: 0 }], vec![])
}

fn write_object(cgcx: &CodegenContext, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let out = cgcx.output_filenames.temp_path_for_cgu(OutputType::Object, name);
    write_new(&out, bytes)?;
    Ok(out)
}

fn write_new(out: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    // The old file may be a hard link into the incremental directory.
    let _ = std::fs::remove_file(out);
    std::fs::write(out, bytes).map_err(|e| format!("could not write {}: {e}", out.display()))
}

fn write_module(cgcx: &CodegenContext, emitter: &SharedEmitter, mut module: ModuleCodegen<Module>, config: &ModuleConfig) -> CompiledModule {
    #[cfg(feature = "native-only")]
    let mut dwarf = None;
    let bytes = match std::mem::replace(&mut module.module_llvm, Module::Object(Vec::new())) {
        Module::Filled(u) => {
            dump(&PathBuf::from(form::switch_os("FILL_DUMP").unwrap()), &module.name, &u);
            empty_object()
        }
        Module::Object(o) => o,
        #[cfg(feature = "native-only")]
        Module::Native { unit, hidden, items } => {
            dwarf = unit.dwarf.clone();
            let object = emit::object(unit, hidden, cgcx.opt_level, false, None).unwrap_or_else(|why| {
                DiagCtxt::new(Box::new(emitter.clone())).handle().fatal(format!("native-only Scint cannot emit {}: {why}", module.name))
            });
            log(&module.name, items, "ours");
            object
        }
        Module::Form(f) => lto::wrap(&f).unwrap_or_else(|why| {
            DiagCtxt::new(Box::new(emitter.clone())).handle().fatal(format!("cannot store LTO input for {}: {why}", module.name))
        }),
        #[cfg(not(feature = "native-only"))]
        _ => unreachable!(),
    };
    let wanted = config.emit_obj != EmitObj::None;
    if wanted {
        if let Err(e) = write_object(cgcx, &module.name, &bytes) {
            DiagCtxt::new(Box::new(emitter.clone())).handle().err(e);
        }
    }
    #[cfg(feature = "native-only")]
    let separate = wanted && native::write_dwarf(cgcx, &module.name, dwarf).unwrap_or_else(|why| {
        DiagCtxt::new(Box::new(emitter.clone())).handle().fatal(why)
    });
    #[cfg(not(feature = "native-only"))]
    let separate = false;
    module.into_compiled_module(wanted, separate, false, false, false, &cgcx.output_filenames)
}

/// An object file without sections, until machine code exists.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn empty_object() -> Vec<u8> {
    object::macho::MachO::new().finish().expect("empty Mach-O object")
}
#[cfg(not(any(target_os = "windows", all(target_os = "macos", target_arch = "aarch64"))))]
fn empty_object() -> Vec<u8> {
    let mut o = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0\x01\0\x3e\0\x01\0\0\0".to_vec();
    o.resize(52, 0);
    o.extend([64, 0, 0, 0, 0, 0, 64, 0, 0, 0, 0, 0]);
    o
}
#[cfg(target_os = "windows")]
fn empty_object() -> Vec<u8> {
    let mut o = vec![0u8; 20];
    o[0..2].copy_from_slice(&0x8664u16.to_le_bytes());
    o
}

/// `<unit>.form`: what `form::world::Program::read` reads. `<unit>.txt`: a line for each function that was refused or is wrong, then the sums.
fn dump(to: &std::path::Path, name: &str, u: &Unit) {
    let (mut all, mut lines) = (String::new(), String::new());
    for s in &u.symbols {
        let kind = match s.kind {
            _ if s.weak => "weak",
            Kind::Function => "function",
            _ => "data",
        };
        writeln!(all, "symbol {kind} {}", s.name).unwrap();
    }
    for (k, s) in u.symbols.iter().enumerate() {
        if let Some(d) = &s.data {
            write!(all, "data {k} -").unwrap();
            d.bytes.iter().for_each(|b| write!(all, "{b:02x}").unwrap());
            all.push(' ');
            d.places.iter().for_each(|(at, to, add)| write!(all, "{at}:{to}:{add},").unwrap());
            all.push('\n');
        }
    }
    let (mut good, mut refused, mut wrong, mut insts, mut blocks) = (0, 0, 0, 0, 0);
    for f in &u.functions {
        let n = &u.symbols[f.sym as usize].name;
        match &f.body {
            Err(why) => {
                refused += 1;
                writeln!(lines, "refused\t{n}\t{why}").unwrap();
                writeln!(all, "refused {} {why}", f.sym).unwrap();
            }
            Ok(b) => {
                good += 1;
                insts += b.insts.len();
                blocks += b.blocks.len();
                if let Err(why) = form::verify::verify_final(b) {
                    wrong += 1;
                    writeln!(lines, "wrong\t{n}\t{why}").unwrap();
                }
                writeln!(all, "function {}\n{}end", f.sym, form::text::write(b)).unwrap();
            }
        }
    }
    writeln!(lines, "sum\tfunctions {good} refused {refused} wrong {wrong} instructions {insts} blocks {blocks} assembly {} microseconds {}", u.assembly.count, u.nanoseconds / 1000).unwrap();
    std::fs::create_dir_all(to).unwrap();
    std::fs::write(to.join(format!("{name}.form")), all).unwrap();
    std::fs::write(to.join(format!("{name}.txt")), lines).unwrap();
}

#[unsafe(no_mangle)]
pub fn __rustc_codegen_backend() -> Box<dyn CodegenBackend> {
    Box::new(Fill::default())
}
