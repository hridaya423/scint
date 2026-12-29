//! x86-64 Linux backend that has no dependency on rustc_codegen_llvm.
use super::*;
use rustc_codegen_ssa::target_features::internal_target_features;
use rustc_codegen_ssa::back::write::TargetMachineFactoryConfig;
use std::sync::Arc;

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
compile_error!("native-only requires an x86-64 Linux host");

impl CodegenBackend for Fill {
    fn name(&self) -> &'static str {
        "scint"
    }

    fn init(&mut self, sess: &EarlySession) -> CodegenBackendInit {
        if !supported_target(&sess.opts) || sess.opts.cg.target_cpu.is_some() || !sess.opts.cg.target_feature.is_empty() {
            sess.dcx().fatal("the native-only Scint backend requires the default x86_64-unknown-linux-gnu CPU and features");
        }
        CodegenBackendInit {
            fallback_intrinsics: vec![rustc_span::sym::type_id_eq],
            thin_lto_supported: lto::wanted(&sess.opts, &sess.opts.crate_types) && sess.opts.cg.lto == LtoCli::Thin,
            ..Default::default()
        }
    }

    fn target_config(&self, sess: &EarlySession) -> TargetConfig {
        let features = internal_target_features::<0>(sess, |_| Default::default(), |f| matches!(f, "x87" | "fxsr" | "sse" | "sse2"));
        TargetConfig {
            internal_target_features: features,
            has_reliable_f16: true,
            has_reliable_f16_math: true,
            has_reliable_f16b: false,
            has_reliable_f128: true,
            has_reliable_f128_math: false,
        }
    }

    fn target_cpu(&self, sess: &Session) -> String {
        sess.target.cpu.to_string()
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
        let result = codegen_crate(self.clone(), tcx);
        types::forget();
        Box::new(result)
    }

    fn join_codegen(&self, ongoing: Box<dyn Any>, sess: &Session, incr: Option<&IncrCompSession>, _: &OutputFilenames, info: &CrateInfo) -> (CompiledModules, WorkProductMap) {
        let (mut compiled, products) = ongoing.downcast::<OngoingCodegen<Fill>>().unwrap().join(sess, incr, info);
        if let Some(allocator) = self.allocator.lock().unwrap().take() {
            assert!(compiled.allocator_module.replace(allocator).is_none());
        }
        (compiled, products)
    }

    fn link(&self, sess: &Session, modules: CompiledModules, mut info: CrateInfo, metadata: EncodedMetadata, out: &OutputFilenames) {
        if lto::wanted(&sess.opts, &info.crate_types) && !matches!(&info.crate_types[..], [CrateType::Rlib]) {
            // LTO takes the forms. The linker still needs the machine code in the standard library.
            info.is_no_builtins.extend(info.used_crates.iter().copied());
        }
        link_binary(sess, &ArArchiveBuilderBuilder, modules, info, metadata, out, self.name());
    }
}

pub(super) fn compile(tcx: TyCtxt<'_>, name: Symbol) -> (ModuleCodegen<Module>, u64) {
    let start = Instant::now();
    let unit = tcx.codegen_unit(name);
    let (module, _) = tcx.dep_graph.with_task(unit.codegen_dep_node(tcx), tcx, || {
        unit_module(tcx, unit).unwrap_or_else(|why| tcx.dcx().fatal(format!("native-only Scint cannot emit {name}: {why}")))
    }, None);
    if !matches!(module, Module::Native { .. }) {
        log(name.as_str(), unit.items().len(), "ours");
    }
    (ModuleCodegen::new_regular(name.to_string(), module), start.elapsed().as_nanos() as u64)
}

#[derive(Clone)]
pub struct Target {
    stamp: u64,
    name: String,
    allocator: Arc<Mutex<Option<CompiledModule>>>,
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
                if target.allocator.lock().unwrap().replace(allocator).is_some() {
                    dcx.fatal("native-only Scint received multiple allocator objects");
                }
            }
            _ => dcx.fatal("native-only Scint expected a form for LTO"),
        }
    }
    let level = cgcx.opt_level;
    let merge = matches!(level, OptLevel::More | OptLevel::Aggressive);
    let bytes = lto::program(target.stamp, exported, rlibs, &forms, &beside, level != OptLevel::No, merge).unwrap_or_else(|e| fatal(e));
    write_object(cgcx, &target.name, &bytes).unwrap_or_else(|e| fatal(e));
    ModuleCodegen::new_regular(target.name, Module::Object(vec![])).into_compiled_module(true, false, false, false, false, &cgcx.output_filenames)
}

impl WriteBackendMethods for Fill {
    type Module = Module;
    type TargetMachine = Target;
    type ModuleBuffer = Buffer;
    type ThinData = Pending;

    fn target_machine_factory(&self, sess: &Session, _: OptLevel) -> TargetMachineFactoryFn<Self> {
        let target = Target {
            stamp: lto::stamp(sess.cfg_version),
            name: format!("{}.lto", sess.opts.crate_name.as_deref().unwrap_or("program")),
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
