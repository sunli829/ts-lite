//! Compiling a module and running its top-level code.

use std::sync::Arc;

use crate::{
    driver::plain_path,
    hir::HostKind,
    interp::Machine,
    mir::table::Bytes,
    vm::{asyncs, binary, CompiledModule, Diagnostics, Error, LoadTimings, Result, Severity, Vm},
};

/// The number of a program a VM runs.
fn next_module_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Vm {
    /// Compiles `source` into a reusable [`CompiledModule`] (bytecode, MIR, and
    /// export signatures) without executing its top-level code.
    ///
    /// The returned artifact can be serialized with
    /// [`CompiledModule::to_bytes`] into a `.nshsc` file and loaded later into
    /// a VM with the same registered host API via [`Vm::load_compiled`] or
    /// [`Vm::load_bytes`], skipping the parser, type checker, prelude
    /// compilation, and MIR optimization passes.
    pub fn compile(&mut self, name: &str, source: &str) -> Result<CompiledModule> {
        // (One to go on with is compiled while the other runs.)
        if self.machine.is_some() && self.project.link.is_none() {
            return Err(Error::State(
                "compile must be called before loading a module".into(),
            ));
        }
        self.validate_extension_requires()?;
        // (Named as the loader names the modules it imports, so that an
        // import back to it finds it.)
        let file = (self.sources).add(plain_path(name).into_owned(), source.to_owned());
        // P1 notes are only shown by `nshs check --perf-verbose`.
        let without_notes = |mut diags: Diagnostics| {
            diags.retain(|d| !(d.is_perf() && d.severity == Severity::Info));
            diags
        };
        let compiled =
            crate::driver::compile_project(&mut self.sources, file, &self.host_sigs, &self.project)
                .and_then(|c| match c.warnings.has_errors() {
                    true => Err(c.warnings),
                    false => Ok(c),
                })
                .map_err(|diags| Error::compile(&self.sources, without_notes(diags)))?;
        let mir = crate::mir::Packed::new(&compiled.mir, compiled.bytecode.dispatch.ifaces.clone());
        let funcs = compiled.mir.funcs.len();
        crate::mir::par::discard(compiled.mir, funcs);
        Ok(CompiledModule {
            bytecode: compiled.bytecode.into(),
            mir: Some(mir.into()),
            native: None,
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
        self.load_compiled_inner(module.clone(), LoadTimings::default(), &[])
    }

    /// [`Vm::load_compiled`] of a module others can go on from
    /// ([`Linking`](crate::vm::Linking)) in which the modules named `without`
    /// do not run: old versions, which only a program that had them needs.
    pub fn load_compiled_without(
        &mut self,
        module: &CompiledModule,
        without: &[String],
    ) -> Result<()> {
        self.load_compiled_inner(module.clone(), LoadTimings::default(), without)
    }

    /// Loads a shared `Arc<CompiledModule>` (for example, compiled once and
    /// shared across multiple VMs in a thread pool) and runs its top-level
    /// code. Like [`Vm::load_compiled`], it shares the module's code rather
    /// than copying it.
    pub fn load_shared(&mut self, module: &Arc<CompiledModule>) -> Result<()> {
        self.load_compiled(module)
    }

    /// Decodes a `.nshsc` binary produced by [`CompiledModule::to_bytes`] and
    /// runs its top-level code. Only for binaries from a trusted source (see
    /// [`CompiledModule::from_bytes`]).
    pub fn load_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        self.load_bytes_without(bytes, &[])
    }

    /// [`Vm::load_bytes`], as [`Vm::load_compiled_without`]. The program
    /// goes on using `bytes`: those of a file can stay there ([`map_file`]).
    ///
    /// [`map_file`]: crate::vm::map_file
    pub fn load_bytes_without(
        &mut self,
        bytes: impl Into<Bytes>,
        without: &[String],
    ) -> Result<()> {
        let start = std::time::Instant::now();
        let module = self.decode(&bytes.into())?;
        let decode_time = start.elapsed();
        self.load_compiled_inner(
            module,
            LoadTimings {
                decode: decode_time,
                ..LoadTimings::default()
            },
            without,
        )
    }

    /// A `.nshsc` binary's module, its host classes this VM's.
    pub(crate) fn decode(&self, bytes: &Bytes) -> Result<CompiledModule> {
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
        // See `load_compiled_without`.
        without: &[String],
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
        // (No more are registered.)
        self.host_sigs.shrink_to_fit();
        self.host_docs.shrink_to_fit();
        let mut hosts = std::mem::take(&mut self.host_fns);
        hosts.shrink_to_fit();
        self.module_id = next_module_id();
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
        if let Some(watch) = self.watch.take() {
            machine.set_watch(watch);
        }
        if let Some(clock) = self.clock.take() {
            machine.heap().set_clock(clock);
        }
        if let Some(intl) = self.intl.take() {
            machine.heap().set_intl(intl);
        }
        machine.set_to_run(without, false);
        let result = machine.run_init();
        let micro = match result {
            Ok(()) => self.jobs_after_loading(),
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

    /// [`Vm::replace`] with a `.nshsc` binary (see
    /// [`Vm::load_bytes_without`]).
    pub fn replace_bytes(&mut self, bytes: impl Into<Bytes>, without: &[String]) -> Result<()> {
        let module = self.decode(&bytes.into())?;
        self.replace(&module, without)
    }

    /// Goes on with `module`, compiled of the modules of the running program
    /// and others ([`Linking`](crate::vm::Linking)): it takes over the values
    /// of the running one, and the modules it has besides run, those named
    /// `without` excepted (old versions, which may have failed to). Calls
    /// made through functions got before fail; `Vm::get` gives those of
    /// `module`. No code of the VM may be running.
    ///
    /// Fails with [`Error::State`] and the VM as it was when a value of the
    /// running program has no place in `module`: the program must be loaded
    /// into another VM then.
    pub fn replace(&mut self, module: &CompiledModule, without: &[String]) -> Result<()> {
        if module.host_sig_hash != binary::host_sig_hash(&self.host_sigs) {
            return Err(Error::Binary(
                "compiled module was built for a different set of host functions".into(),
            ));
        }
        let native = self.native_code(module)?;
        let Some(machine) = &mut self.machine else {
            return Err(Error::State("no module is loaded".into()));
        };
        (machine.replace(module.bytecode.clone(), native)).map_err(Error::State)?;
        self.exports = (module.exports.iter())
            .map(|e| (e.name.clone(), e.clone()))
            .collect();
        self.module_id = next_module_id();
        machine.set_to_run(without, false);
        machine.run_init()?;
        self.jobs_after_loading()
    }

    /// Runs the modules named `names` of the running program, which it was
    /// loaded or went on ([`Vm::replace`]) without. When one fails, those
    /// after it do not run, now or later; when one fails after it waited at
    /// an `await`, [`Vm::skip_modules`] says so of them.
    pub fn run_modules(&mut self, names: &[String]) -> Result<()> {
        let Some(machine) = &mut self.machine else {
            return Err(Error::State("no module is loaded".into()));
        };
        machine.set_to_run(names, true);
        let ran = machine.run_init();
        if ran.is_err() {
            machine.set_to_run(names, false);
        }
        ran?;
        self.jobs_after_loading()
    }

    /// Those of the modules named `names` that did not run do not run any
    /// more with others.
    pub fn skip_modules(&mut self, names: &[String]) {
        if let Some(machine) = &mut self.machine {
            machine.set_to_run(names, false);
        }
    }

    /// Runs the microtasks a program's top-level code queued, unless the host
    /// does ([`VmConfig::host_runs_jobs`]).
    fn jobs_after_loading(&mut self) -> Result<()> {
        match self.config.host_runs_jobs {
            true => Ok(()),
            false => self.run_microtasks(),
        }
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
            &[],
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::{driver::plain_path, Vm};

    #[test]
    fn an_idle_program_forgets_what_it_decoded() {
        let source = r#"
class Named { constructor(public name: string) {} text(): string { return `<${this.name}>`; } }
export function run(name: string): string { return new Named(name).text(); }
"#;
        let module = Vm::default().compile("main.ts", source).unwrap();
        let mut vm = Vm::default();
        vm.load_bytes(&module.to_bytes().unwrap()).unwrap();
        for _ in 0..3 {
            let run = vm.get_func::<(String,), String>("run").unwrap();
            assert_eq!(run.call(&mut vm, ("a".to_string(),)).unwrap(), "<a>");
            let funcs =
                |vm: &Vm| (vm.machine.as_ref()).is_some_and(|m| m.program().funcs.has_decoded());
            assert!(funcs(&vm));
            vm.collect_gc();
            vm.trim_memory();
            assert!(!funcs(&vm));
        }
    }

    #[test]
    fn a_windows_verbatim_root_is_named_as_plain_path() {
        assert_eq!(plain_path(r"\\?\D:\a\x.ts"), r"D:\a\x.ts");
        assert_eq!(plain_path("//?/D:/a/x.ts"), "D:/a/x.ts");
        assert_eq!(plain_path(r"\\?\UNC\server\a\x.ts"), r"\\server\a\x.ts");
        assert_eq!(plain_path("//?/UNC/server/a/x.ts"), "//server/a/x.ts");
        assert_eq!(plain_path("/a/x.ts"), "/a/x.ts");
    }
}
