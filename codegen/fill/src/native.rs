//! Standalone backend that has no dependency on rustc_codegen_llvm.
use super::*;
use rustc_codegen_ssa::target_features::internal_target_features;
#[cfg(target_arch = "aarch64")]
use rustc_session::config::{PrintKind, PrintRequest};
use rustc_codegen_ssa::back::write::TargetMachineFactoryConfig;
use std::sync::Arc;

#[cfg(not(any(all(target_os = "linux", target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"))))]
compile_error!("native-only requires x86-64 Linux or Apple Silicon");

#[cfg(target_arch = "x86_64")]
fn host(feature: &str) -> bool {
    use std::arch::x86_64::__cpuid;
    macro_rules! detect {
        ($($name:tt),*) => {
            match feature {
                $($name => std::is_x86_feature_detected!($name),)*
                "clflushopt" => __cpuid(0).eax >= 7 && __cpuid(7).ebx & (1 << 23) != 0,
                "lahfsahf" => __cpuid(0x8000_0001).ecx & 1 != 0,
                "prfchw" => __cpuid(0x8000_0001).ecx & (1 << 8) != 0,
                _ => false,
            }
        };
    }
    detect!("adx", "aes", "avx", "avx2", "avx512bf16", "avx512bitalg", "avx512bw",
        "avx512cd", "avx512dq", "avx512f", "avx512fp16", "avx512ifma", "avx512vbmi",
        "avx512vbmi2", "avx512vl", "avx512vnni", "avx512vp2intersect", "avx512vpopcntdq",
        "avxifma", "avxneconvert", "avxvnni", "avxvnniint8", "avxvnniint16", "bmi1",
        "bmi2", "cmpxchg16b", "f16c", "fma", "gfni", "kl", "lzcnt", "movbe", "pclmulqdq",
        "popcnt", "rdrand", "rdseed", "rtm", "sha", "sha512", "sm3", "sm4", "sse3",
        "sse4.1", "sse4.2", "sse4a", "ssse3", "tbm", "vaes", "vpclmulqdq", "widekl",
        "xsave", "xsavec", "xsaveopt", "xsaves")
}

#[cfg(target_arch = "aarch64")]
const APPLE_CPUS: [&str; 6] = ["generic", "apple-m1", "apple-m2", "apple-m3", "apple-m4", "apple-m5"];

#[cfg(target_arch = "aarch64")]
fn apple_cpu() -> Option<&'static str> {
    use std::ffi::{c_char, c_int, c_void};
    unsafe extern "C" {
        fn sysctlbyname(name: *const c_char, out: *mut c_void, size: *mut usize,
                        input: *const c_void, len: usize) -> c_int;
    }
    static CPU: std::sync::OnceLock<Option<&str>> = std::sync::OnceLock::new();
    *CPU.get_or_init(|| {
        let mut family = 0u32;
        let mut size = size_of::<u32>();
        // SAFETY: the output length matches family, and this read has no input.
        let result = unsafe {
            sysctlbyname(c"hw.cpufamily".as_ptr(), (&raw mut family).cast(), &mut size,
                         std::ptr::null(), 0)
        };
        if result != 0 || size != size_of::<u32>() {
            return None;
        }
        // XNU mach/machine.h. Unknown families need their own feature check.
        match family {
            // Darwin guests may report CPUFAMILY_UNKNOWN.
            0 => Some("generic"),
            0x1b588bb3 => Some("apple-m1"),
            0xda33d83d => Some("apple-m2"),
            0x8765edea | 0xfa33415e | 0x72015832 | 0x5f4dea93 => Some("apple-m3"),
            0x6f5129ac | 0x17d5b93a | 0x75d4acb9 | 0x204526d0 => Some("apple-m4"),
            0x1d5a87e8 | 0xf76c5b1a | 0xab345f09 | 0x01d7a72b => Some("apple-m5"),
            _ => None,
        }
    })
}

#[cfg(target_arch = "aarch64")]
fn apple_name(cpu: &str) -> &str {
    if cpu == "native" { apple_cpu().unwrap_or(cpu) } else { cpu }
}

// Rust 1.100's aarch64-apple-darwin default is apple-m1. Include the
// unstable features too. rustc uses them while compiling the standard library.
#[cfg(target_arch = "aarch64")]
fn base(cpu: &str, feature: &str) -> bool {
    if cpu == "generic" {
        return feature == "neon";
    }
    if cpu != "apple-m1" && matches!(feature,
        "bf16" | "bti" | "ecv" | "i8mm" | "v8.5a" | "v8.6a")
    {
        return true;
    }
    if matches!(cpu, "apple-m4" | "apple-m5") && matches!(feature,
        "sme" | "sme-f64f64" | "sme-i16i64" | "sme2" | "v8.7a" | "wfxt")
    {
        return true;
    }
    if cpu == "apple-m5" && matches!(feature,
        "cssc" | "hbc" | "mte" | "sme-b16b16" | "sme-f16f16" | "sme2p1" | "sve-b16b16")
    {
        return true;
    }
    matches!(feature,
        "aes" | "crc" | "dit" | "dotprod" | "dpb" | "dpb2" | "fcma" | "fhm" | "flagm" | "flagm2" |
        "fp16" | "frintts" | "jsconv" | "lor" | "lse" | "lse2" | "neon" | "paca" | "pacg" | "pan" |
        "pmuv3" | "ras" | "rcpc" | "rcpc2" | "rdm" | "sb" | "sha2" | "sha3" | "ssbs" |
        "v8.1a" | "v8.2a" | "v8.3a" | "v8.4a" | "vh")
}

#[cfg(target_arch = "x86_64")]
fn base(cpu: &str, feature: &str) -> bool {
    if matches!(feature, "x87" | "fxsr" | "sse" | "sse2") {
        return true;
    }
    if cpu == "native" {
        return host(feature);
    }
    match feature {
        "cmpxchg16b" | "lahfsahf" | "popcnt" | "sse4.2" => matches!(cpu, "x86-64-v2" | "x86-64-v3"),
        "avx2" | "bmi1" | "bmi2" | "f16c" | "fma" | "lzcnt" | "movbe" | "xsave" => cpu == "x86-64-v3",
        _ => false,
    }
}

impl CodegenBackend for Fill {
    fn name(&self) -> &'static str {
        "scint"
    }

    fn init(&mut self, sess: &EarlySession) -> CodegenBackendInit {
        #[cfg(target_arch = "aarch64")]
        if (!supported_target(&sess.opts) || !APPLE_CPUS.contains(&apple_name(sess.opts.cg.target_cpu.as_deref().unwrap_or(&sess.target.cpu))))
            && !(sess.opts.prints.len() == 1 && sess.opts.prints[0].kind == PrintKind::TargetFeatures)
        {
            sess.dcx().fatal("native-only Scint requires aarch64-apple-darwin with a supported Apple Silicon CPU");
        }
        #[cfg(target_arch = "x86_64")]
        if !supported_target(&sess.opts) || !matches!(sess.opts.cg.target_cpu.as_deref(), None | Some("x86-64" | "x86-64-v2" | "x86-64-v3" | "native")) {
            sess.dcx().fatal("native-only Scint requires x86_64-unknown-linux-gnu with a supported x86-64 CPU");
        }
        for option in sess.opts.cg.target_feature.split(',').filter(|s| !s.is_empty()) {
            let Some(name) = option.strip_prefix(['+', '-']) else {
                sess.dcx().fatal(format!("native-only Scint requires a sign on target feature {option}"));
            };
            if matches!(option, "-neon" | "-sse" | "-sse2" | "-fxsr" | "-x87") || !sess.target.rust_target_features().iter().any(|&(f, _, _)| f == name) {
                sess.dcx().fatal(format!("native-only Scint does not support target feature {option}"));
            }
        }
        CodegenBackendInit {
            fallback_intrinsics: vec![rustc_span::sym::type_id_eq],
            thin_lto_supported: sess.opts.cg.lto == LtoCli::Thin
                && (lto::wanted(&sess.opts, &sess.opts.crate_types) || lto::embed(&sess.opts, &sess.opts.crate_types)),
            ..Default::default()
        }
    }

    fn target_config(&self, sess: &EarlySession) -> TargetConfig {
        let cpu = sess.opts.cg.target_cpu.as_deref().unwrap_or(&sess.target.cpu);
        #[cfg(target_arch = "aarch64")]
        let cpu = apple_name(cpu);
        let features = internal_target_features::<0>(sess, |_| Default::default(), |f| base(cpu, f));
        TargetConfig {
            internal_target_features: features,
            has_reliable_f16: true,
            has_reliable_f16_math: true,
            has_reliable_f16b: cfg!(target_arch = "aarch64"),
            has_reliable_f128: true,
            has_reliable_f128_math: false,
        }
    }

    #[cfg(target_arch = "aarch64")]
    fn print(&self, req: &PrintRequest, out: &mut String, sess: &Session) {
        // Build scripts query the language's feature names for a target without
        // compiling for it. No target sysroot or instruction selector is needed.
        use std::fmt::Write;
        if req.kind == PrintKind::TargetCPUs {
            writeln!(out, "Available CPUs for this target:").unwrap();
            if let Some(cpu) = apple_cpu() {
                writeln!(out, "    native - Select the CPU of the current host (currently {cpu}).").unwrap();
            }
            for cpu in APPLE_CPUS {
                writeln!(out, "    {cpu}").unwrap();
            }
        } else if req.kind == PrintKind::TargetFeatures {
            let mut names: Vec<_> = sess.target.rust_target_features().iter()
                // As in the pinned rustc, transactional memory is unavailable.
                .filter(|(name, gate, _)| gate.in_cfg() && *name != "tme")
                .map(|(name, _, _)| *name)
                .collect();
            names.push("crt-static");
            names.sort_unstable();
            writeln!(out, "Features supported by rustc for this target:").unwrap();
            for name in names {
                writeln!(out, "    {name}").unwrap();
            }
            out.push('\n');
        }
    }

    fn target_cpu(&self, sess: &Session) -> String {
        let cpu = sess.opts.cg.target_cpu.as_deref().unwrap_or(&sess.target.cpu);
        #[cfg(target_arch = "aarch64")]
        let cpu = apple_name(cpu);
        cpu.to_string()
    }

    fn provide(&self, p: &mut Providers) {
        partition(p);
    }

    fn codegen_crate(&self, tcx: TyCtxt<'_>) -> Box<dyn Any> {
        if tcx.sess.opts.output_types.should_codegen() {
            if let Some(why) = all_llvm(&tcx.sess.opts, tcx.crate_types()) {
                tcx.dcx().fatal(format!("native-only Scint cannot compile this crate ({why})"));
            }
        }
        bx::LINES.with_borrow_mut(Vec::clear);
        let mut backend = self.clone();
        if lto::wanted(&tcx.sess.opts, tcx.crate_types()) {
            backend.dwarf = split(tcx, &lto_name(tcx.sess));
        }
        let result = codegen_crate(backend, tcx);
        types::forget();
        Box::new(result)
    }

    fn join_codegen(&self, ongoing: Box<dyn Any>, sess: &Session, incr: Option<&IncrCompSession>, _: &OutputFilenames, info: &CrateInfo) -> (CompiledModules, WorkProductMap) {
        let (mut compiled, products) = ongoing.downcast::<OngoingCodegen<Fill>>().unwrap().join(sess, incr, info);
        if let Some(allocator) = self.allocator.lock().unwrap().module.take() {
            assert!(compiled.allocator_module.replace(allocator).is_none());
        }
        (compiled, products)
    }

    fn link(&self, sess: &Session, modules: CompiledModules, mut info: CrateInfo, metadata: EncodedMetadata, out: &OutputFilenames) {
        if lto::wanted(&sess.opts, &info.crate_types) && !matches!(&info.crate_types[..], [CrateType::Rlib]) {
            // LTO takes the forms. The linker still needs the machine code in the standard library.
            info.is_no_builtins.extend(info.used_crates.iter().copied());
            // rustc omits symbols.o under LTO because it expects all inputs to have been joined.
            // A version script alone won't extract unreferenced exports from a machine-code rlib.
            for (&kind, linked) in &mut info.linked_symbols {
                if matches!(kind, CrateType::Dylib | CrateType::Cdylib | CrateType::Sdylib) && linked.is_empty() {
                    linked.extend(info.exported_symbols[&kind].iter().map(|s| (s.link_name.as_ref().unwrap_or(&s.name).clone(), s.kind)));
                }
            }
        }
        link_binary(sess, &ArArchiveBuilderBuilder, modules, info, metadata, out, self.name());
    }
}

pub(super) fn compile(tcx: TyCtxt<'_>, name: Symbol) -> (ModuleCodegen<Module>, u64) {
    let start = Instant::now();
    let unit = tcx.codegen_unit(name);
    let (module, _) = tcx.dep_graph.with_task(unit.codegen_dep_node(tcx), tcx, || {
        // The name is stable across edits. Read the current set of monomorphizations inside the task that caches the object.
        unit_module(tcx, tcx.codegen_unit(name)).unwrap_or_else(|why| tcx.dcx().fatal(format!("native-only Scint cannot emit {name}: {why}")))
    }, None);
    if !matches!(module, Module::Native { .. }) {
        log(name.as_str(), unit.items().len(), "ours");
    }
    (ModuleCodegen::new_regular(name.to_string(), module), start.elapsed().as_nanos() as u64)
}

pub(super) fn split(tcx: TyCtxt<'_>, name: &str) -> Option<Arc<object::Split>> {
    use rustc_span::RemapPathScopeComponents;
    let sess = tcx.sess;
    // Apple links directly against object DWARF, including with dsymutil.
    if sess.target.is_like_darwin || sess.opts.debuginfo == rustc_session::config::DebugInfo::None || sess.split_debuginfo() == rustc_target::spec::SplitDebuginfo::Off {
        return None;
    }
    let file = tcx.output_filenames(()).split_dwarf_path(sess.split_debuginfo(), sess.opts.unstable_opts.split_dwarf_kind, name)?;
    let path = sess.source_map().path_mapping().to_real_filename(sess.psess.source_map().working_dir(), file);
    Some(Arc::new(object::Split { name: path.path(RemapPathScopeComponents::DEBUGINFO).to_string_lossy().into_owned(), data: Default::default() }))
}

pub(super) fn write_dwarf(cgcx: &CodegenContext, name: &str, separate: Option<Arc<object::Split>>) -> Result<bool, String> {
    let Some(split) = separate else { return Ok(false) };
    let data = split.data.get().ok_or_else(|| format!("missing split debug sections for {name}"))?;
    write_new(&cgcx.output_filenames.temp_path_dwo_for_cgu(name), data)?;
    Ok(true)
}

fn lto_name(sess: &Session) -> String {
    format!("{}.lto", sess.opts.crate_name.as_deref().unwrap_or("program"))
}

#[derive(Default)]
pub(super) struct Allocator {
    module: Option<CompiledModule>,
    pub(super) shims: Vec<(String, Option<String>)>,
}

#[derive(Clone)]
pub struct Target {
    stamp: u64,
    name: String,
    allocator: Arc<Mutex<Allocator>>,
    dwarf: Option<Arc<object::Split>>,
}

impl Target {
    pub(super) fn prepare(&self, mut unit: Unit) -> Unit {
        unit.dwarf = self.dwarf.clone();
        let mut allocator = self.allocator.lock().unwrap();
        if allocator.module.is_some() {
            let shims = std::mem::take(&mut allocator.shims);
            drop(allocator);
            forward_allocator_calls(&mut unit, shims);
        }
        unit
    }
}

/// Only direct calls to the jump and return stubs emitted for this link. The stubs themselves
/// stay in the allocator object for address-taking, other objects and exported symbols.
fn forward_allocator_calls(unit: &mut Unit, shims: Vec<(String, Option<String>)>) {
    use form::{Op, Ref, Sym, Ty};
    use rustc_hir::attrs::Linkage;
    let mut redirects = Vec::new();
    for (name, target) in shims {
        let Some(from) = unit.symbols.iter().position(|s| s.name == name && matches!(s.kind, Kind::Function) && s.linkage.is_none() && !s.weak) else { continue };
        let to = if let Some(name) = target {
            let index = if let Some(k) = unit.symbols.iter().position(|s| s.name == name) {
                let s = &unit.symbols[k];
                if !matches!(s.kind, Kind::Function) || s.weak || matches!(s.linkage, Some((Linkage::Internal, _))) {
                    continue;
                }
                k
            } else {
                unit.symbols.push(Named { name, kind: Kind::Function, linkage: None, weak: false, data: None });
                unit.symbols.len() - 1
            };
            Some(index as u64)
        } else {
            None
        };
        redirects.push((from as u64, to));
    }
    if redirects.is_empty() {
        return;
    }
    for f in &mut unit.functions {
        let Ok(b) = &mut f.body else { continue };
        if !b.syms.iter().any(|s| matches!(s, Sym::Global(g) if redirects.iter().any(|(id, _)| id == g))) {
            continue;
        }
        for n in 0..b.insts.len() {
            let i = b.insts[n];
            if matches!(i.op, Op::Call | Op::Invoke)
                && let Some(sym) = opt::inline::direct(b, &i)
                && let Some(&(_, to)) = redirects.iter().find(|&&(id, _)| id == sym)
            {
                if let Some(to) = to {
                    b.insts[n].a = b.sym(Sym::Global(to));
                } else if i.op == Op::Call && i.ty == Ty::None && b.list(i.c).is_empty() && b.sig_results(b.sig(&i)).is_empty() {
                    b.replace(n as u32, Ref::int(0).unwrap());
                }
            }
        }
    }
}

fn finish(dcx: DiagCtxtHandle<'_>, cgcx: &CodegenContext, tm: TargetMachineFactoryFn<Fill>, exported: &[String], rlibs: &[PathBuf], modules: Vec<FatLtoInput<Fill>>) -> CompiledModule {
    let target = tm(dcx, TargetMachineFactoryConfig::new(cgcx, "lto"));
    let fatal = |why: String| -> ! { dcx.fatal(format!("native-only Scint LTO: {why}")) };
    let mut forms = Vec::with_capacity(modules.len());
    let mut beside = vec![];
    for input in modules {
        let FatLtoInput::InMemory(mut module) = input else { dcx.fatal("native-only Scint cannot read incremental LTO modules") };
        match &mut module.module_llvm {
            Module::Form(form) => forms.push(std::mem::take(form)),
            Module::Object(object) => {
                write_object(cgcx, &module.name, object).unwrap_or_else(|e| fatal(e));
                beside.push(std::mem::take(object));
                let allocator = module.into_compiled_module(true, false, false, false, false, &cgcx.output_filenames);
                if target.allocator.lock().unwrap().module.replace(allocator).is_some() {
                    dcx.fatal("native-only Scint received multiple allocator objects");
                }
            }
            _ => dcx.fatal("native-only Scint expected a form for LTO"),
        }
    }
    let level = cgcx.opt_level;
    let bytes = lto::program(target.stamp, exported, rlibs, forms, &beside, level, &target).unwrap_or_else(|e| fatal(e));
    write_object(cgcx, &target.name, &bytes).unwrap_or_else(|e| fatal(e));
    let separate = write_dwarf(cgcx, &target.name, target.dwarf).unwrap_or_else(|e| fatal(e));
    ModuleCodegen::new_regular(target.name, Module::Object(vec![])).into_compiled_module(true, separate, false, false, false, &cgcx.output_filenames)
}

impl WriteBackendMethods for Fill {
    type Module = Module;
    type TargetMachine = Target;
    type ModuleBuffer = Buffer;
    type ThinData = Pending;

    fn target_machine_factory(&self, sess: &Session, _: OptLevel) -> TargetMachineFactoryFn<Self> {
        let target = Target {
            stamp: lto::stamp(sess.cfg_version),
            name: lto_name(sess),
            dwarf: self.dwarf.clone(),
            allocator: self.allocator.clone(),
        };
        Arc::new(move |_, _| target.clone())
    }

    fn optimize_and_codegen_fat_lto(sess: &Session, cgcx: &CodegenContext, _: &SharedEmitter, tm: TargetMachineFactoryFn<Self>, exported: &[String], rlibs: &[PathBuf], modules: Vec<FatLtoInput<Self>>) -> CompiledModule {
        finish(sess.dcx(), cgcx, tm, exported, rlibs, modules)
    }

    fn run_thin_lto(cgcx: &CodegenContext, _: &SelfProfilerRef, dcx: DiagCtxtHandle<'_>, exported: &[String], rlibs: &[PathBuf], modules: Vec<ThinLtoInput<Self>>) -> (Vec<ThinModule<Self>>, Vec<WorkProduct>) {
        thin_work(cgcx, dcx, exported, rlibs, modules)
    }

    fn optimize(_: &CodegenContext, _: &SelfProfilerRef, _: &SharedEmitter, _: &mut ModuleCodegen<Module>, _: &ModuleConfig) {}

    fn optimize_and_codegen_thin(cgcx: &CodegenContext, _: &SelfProfilerRef, emitter: &SharedEmitter, tm: TargetMachineFactoryFn<Self>, thin: ThinModule<Self>) -> CompiledModule {
        let pending = &thin.shared.data;
        let modules = std::mem::take(&mut *pending.modules.lock().unwrap());
        finish(DiagCtxt::new(Box::new(emitter.clone())).handle(), cgcx, tm, &pending.exported, &pending.rlibs, modules)
    }

    fn codegen(cgcx: &CodegenContext, _: &SelfProfilerRef, emitter: &SharedEmitter, module: ModuleCodegen<Module>, config: &ModuleConfig) -> CompiledModule {
        write_module(cgcx, emitter, module, config)
    }

    fn serialize_module(module: Module, _: bool) -> Buffer {
        match module {
            Module::Form(form) => Buffer::Ours(true, form),
            Module::Object(object) => Buffer::Ours(false, object),
            _ => unreachable!("native-only Scint serializes only LTO inputs"),
        }
    }
}
