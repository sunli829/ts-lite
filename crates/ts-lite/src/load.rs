//! Compiling a module and running its top-level code.

use std::sync::Arc;

use tsl_hir::HostKind;
use tsl_interp::Machine;

use crate::{
    asyncs, binary, CompiledModule, Diagnostics, Error, LoadTimings, Result, Severity, Vm,
};

impl Vm {
    /// Compiles `source` into a reusable [`CompiledModule`] (bytecode, MIR, and
    /// export signatures) without executing its top-level code.
    ///
    /// The returned artifact can be serialized with
    /// [`CompiledModule::to_bytes`] into a `.tslc` file and loaded later into a
    /// VM with the same registered host API via [`Vm::load_compiled`] or
    /// [`Vm::load_bytes`], skipping the parser, type checker, prelude
    /// compilation, and MIR optimization passes.
    pub fn compile(&mut self, name: &str, source: &str) -> Result<CompiledModule> {
        if self.machine.is_some() {
            return Err(Error::State(
                "compile must be called before loading a module".into(),
            ));
        }
        self.validate_extension_requires()?;
        let file = self.sources.add(name, source);
        // P1 notes are only shown by `tsl check --perf-verbose`.
        let without_notes = |mut diags: Diagnostics| {
            diags.retain(|d| !(d.is_perf() && d.severity == Severity::Info));
            diags
        };
        let compiled =
            tsl_driver::compile_project(&mut self.sources, file, &self.host_sigs, &self.project)
                .and_then(|c| match c.warnings.has_errors() {
                    true => Err(c.warnings),
                    false => Ok(c),
                })
                .map_err(|diags| Error::compile(&self.sources, without_notes(diags)))?;
        Ok(CompiledModule {
            bytecode: compiled.bytecode.into(),
            mir: Some(tsl_mir::Packed::new(compiled.mir).into()),
            exports: compiled.exports,
            warnings: without_notes(compiled.warnings),
            host_sig_hash: binary::host_sig_hash(&self.host_sigs),
            host_count: self.host_sigs.len() as u32,
        })
    }

    /// Loads a precompiled [`CompiledModule`] and runs its top-level code
    /// without running the frontend compiler. The module's code is shared
    /// (reference-counted), not copied.
    pub fn load_compiled(&mut self, module: &CompiledModule) -> Result<()> {
        self.load_compiled_inner(module.clone(), LoadTimings::default())
    }

    /// Loads a shared `Arc<CompiledModule>` (for example, compiled once and
    /// shared across multiple VMs in a thread pool) and runs its top-level
    /// code. Like [`Vm::load_compiled`], it shares the module's code rather
    /// than copying it.
    pub fn load_shared(&mut self, module: &Arc<CompiledModule>) -> Result<()> {
        self.load_compiled(module)
    }

    /// Decodes a `.tslc` binary produced by [`CompiledModule::to_bytes`] and
    /// runs its top-level code. Only for binaries from a trusted source (see
    /// [`CompiledModule::from_bytes`]).
    pub fn load_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        let start = std::time::Instant::now();
        let module = self.decode(bytes)?;
        let decode_time = start.elapsed();
        self.load_compiled_inner(
            module,
            LoadTimings {
                decode: decode_time,
                ..LoadTimings::default()
            },
        )
    }

    /// A `.tslc` binary's module, its host classes this VM's.
    pub(crate) fn decode(&self, bytes: &[u8]) -> Result<CompiledModule> {
        CompiledModule::from_bytes_with(bytes, &|name| {
            self.host_sigs
                .iter()
                .find(|h| matches!(h.kind, HostKind::Class) && h.name == name)
                .map(|h| h.ret)
        })
    }

    pub(crate) fn load_compiled_inner(
        &mut self,
        module: CompiledModule,
        // The compile or decode time (the rest is measured here).
        timings: LoadTimings,
    ) -> Result<()> {
        if self.machine.is_some() {
            return Err(Error::State(
                "this version supports one module per VM".into(),
            ));
        }
        self.validate_extension_requires()?;
        let vm_hosts = self.host_sigs.len() as u32;
        if module.host_count != vm_hosts
            || module.host_sig_hash != binary::host_sig_hash(&self.host_sigs)
        {
            return Err(Error::Binary(format!(
                "compiled module was built for a different set of host functions (module expects {} host entries, VM has {})",
                module.host_count, vm_hosts
            )));
        }
        // (Before anything changes: the VM can load another module when this
        // fails.)
        let jit_start = std::time::Instant::now();
        let native = self.native_code(&module)?;
        let jitted_at = std::time::Instant::now();
        self.exports = (module.exports.into_iter())
            .map(|e| (e.name.clone(), e))
            .collect();
        self.warnings = module.warnings;
        let hosts = std::mem::take(&mut self.host_fns);
        static NEXT_MODULE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.module_id = NEXT_MODULE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let machine = self.machine.insert(Machine::with_native(
            module.bytecode,
            hosts,
            self.config,
            native,
        ));
        *machine.data_mut() = std::mem::take(&mut self.data);
        machine.data_mut().insert(
            std::any::TypeId::of::<asyncs::AsyncQueue>(),
            Box::new(asyncs::AsyncQueue::default()),
        );
        machine.set_interrupt_flag(self.interrupt.clone());
        let result = machine.run_init();
        let micro = match result {
            Ok(()) => self.run_microtasks(),
            Err(e) => Err(Error::from(e)),
        };
        self.timings = LoadTimings {
            compile: timings.compile,
            decode: timings.decode,
            jit: jitted_at - jit_start,
            init: jitted_at.elapsed(),
        };
        micro
    }

    /// Compiles `source` and runs its top-level code.
    pub fn load(&mut self, name: &str, source: &str) -> Result<()> {
        let start = std::time::Instant::now();
        let compiled = self.compile(name, source)?;
        let compile = start.elapsed();
        self.load_compiled_inner(
            compiled,
            LoadTimings {
                compile,
                ..LoadTimings::default()
            },
        )
    }
}
