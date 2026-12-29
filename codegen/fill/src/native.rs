//! x86-64 Linux backend that has no dependency on rustc_codegen_llvm.
use super::*;
use rustc_codegen_ssa::target_features::internal_target_features;
use std::convert::Infallible;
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
            thin_lto_supported: false,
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
        ongoing.downcast::<OngoingCodegen<Fill>>().unwrap().join(sess, incr, info)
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

impl WriteBackendMethods for Fill {
    type Module = Module;
    type TargetMachine = ();
    type ModuleBuffer = Infallible;
    type ThinData = Infallible;

    fn target_machine_factory(&self, _: &Session, _: OptLevel) -> TargetMachineFactoryFn<Self> {
        Arc::new(|_, _| ())
    }

    fn optimize_and_codegen_fat_lto(sess: &Session, _: &CodegenContext, _: &SharedEmitter, _: TargetMachineFactoryFn<Self>, _: &[String], _: &[PathBuf], _: Vec<FatLtoInput<Self>>) -> CompiledModule {
        sess.dcx().fatal("fat LTO reached native-only Scint")
    }

    fn run_thin_lto(_: &CodegenContext, _: &SelfProfilerRef, dcx: DiagCtxtHandle<'_>, _: &[String], _: &[PathBuf], _: Vec<ThinLtoInput<Self>>) -> (Vec<ThinModule<Self>>, Vec<WorkProduct>) {
        dcx.fatal("thin LTO reached native-only Scint")
    }

    fn optimize(_: &CodegenContext, _: &SelfProfilerRef, _: &SharedEmitter, _: &mut ModuleCodegen<Module>, _: &ModuleConfig) {}

    fn optimize_and_codegen_thin(_: &CodegenContext, _: &SelfProfilerRef, _: &SharedEmitter, _: TargetMachineFactoryFn<Self>, thin: ThinModule<Self>) -> CompiledModule {
        match thin.shared.data {}
    }

    fn codegen(cgcx: &CodegenContext, _: &SelfProfilerRef, emitter: &SharedEmitter, module: ModuleCodegen<Module>, config: &ModuleConfig) -> CompiledModule {
        write_module(cgcx, emitter, module, config)
    }

    fn serialize_module(_: Module, _: bool) -> Infallible {
        unreachable!("native-only Scint rejects bitcode before code generation")
    }
}
