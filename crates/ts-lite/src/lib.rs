//! ts-lite: an embeddable TypeScript virtual machine.
//!
//! ```
//! use ts_lite::{Type, Vm};
//!
//! let mut vm = Vm::new();
//! vm.register_fn("log", &[Type::Str], Type::Void, |cx, args| {
//!     println!("{}", cx.str(args[0]));
//!     Ok(0)
//! })
//! .unwrap();
//! vm.load(
//!     "main.ts",
//!     "export function add(a: number, b: number): number { return a + b; }",
//! )
//! .unwrap();
//! let add = vm.get_func::<(i32, i32), i32>("add").unwrap();
//! assert_eq!(add.call(&mut vm, (1, 2)).unwrap(), 3);
//! ```

extern crate self as ts_lite;

mod asyncs;
mod binary;
mod bindgen;
mod cache;
mod callback;
mod class;
mod host;
#[cfg(feature = "js")]
mod js;
mod native;
mod send_vm;
mod std_core;
mod value;

use std::{collections::HashMap, fmt, marker::PhantomData, sync::Arc};

pub use asyncs::IntoAsyncHostFn;
pub use binary::{CompiledModule, ExportSig};
pub use bindgen::generate_rust_bindings;
pub use callback::{GcRef, Root, TsFunc};
pub use class::{CtorResult, HostClass, HostRef, IntoHostCtor, IntoHostMethod};
pub use host::{HostError, HostModule, HostResult, IntoHostFn};
#[cfg(feature = "js")]
pub use js::{JsModule, JsOptions, JsProgram, Jsx, JS_RUNTIME};
pub use send_vm::SendVm;
pub use tsl_abi;
pub use tsl_diagnostics::{Diagnostic, Diagnostics, FileId, Severity, SourceMap, Span};
use tsl_driver::ExportInfo;
pub use tsl_driver::{FileModules, Inputs, Project, Transforms};
pub use tsl_hir::Ty as Type;
use tsl_hir::{HostKind, HostSig};
use tsl_interp::Machine;
pub use tsl_interp::{
    ExecMode, HeapTypeStats, HostCx, HostData, HostFn, Options as VmConfig, ValueRef, ValueView,
};
pub use tsl_macros::{ts_class, ts_constructor, ts_fn, ts_module, TsValue};
pub use tsl_runtime::{ErrorKind, GcConfig, GcStats, Raw, RuntimeError};
/// The ts-lite AST and parsing, for [`Project::transforms`]
/// ([`syntax::SyntaxTransform`]).
pub use tsl_syntax as syntax;
pub use value::{__derive, AnyValue, Args, Ret, TsValue};

/// Errors returned by the embedding API.
#[derive(Debug)]
pub enum Error {
    /// The source did not compile; `rendered` is the human-readable report.
    Compile {
        diagnostics: Diagnostics,
        rendered: String,
    },
    /// TypeScript code failed at run time.
    Runtime(RuntimeError),
    /// No exported function with this name.
    NotFound(String),
    /// The Rust signature does not match the TypeScript one.
    Signature(String),
    /// The call is not valid in the VM's current state.
    State(String),
    /// A native module could not be loaded.
    Native(String),
    /// A precompiled `.tslc` binary could not be encoded, decoded, or loaded.
    Binary(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Compile { rendered, .. } => f.write_str(rendered),
            Error::Runtime(e) => write!(f, "{e}"),
            Error::NotFound(name) => write!(f, "no exported function named `{name}`"),
            Error::Signature(msg) | Error::State(msg) | Error::Native(msg) | Error::Binary(msg) => {
                f.write_str(msg)
            }
        }
    }
}

impl std::error::Error for Error {}

/// `diagnostics` rendered, the errors before the warnings (each in their
/// order): what failed comes first, ahead of the notes on the code's cost
/// (an embedder shows the start of it, as nsh's error overlay does).
fn render_errors_first(sources: &SourceMap, diagnostics: &Diagnostics) -> String {
    let (errors, rest): (Vec<&Diagnostic>, Vec<&Diagnostic>) = diagnostics
        .iter()
        .partition(|d| d.severity == Severity::Error);
    errors
        .into_iter()
        .chain(rest)
        .map(|d| sources.render(d))
        .collect::<Vec<_>>()
        .join("\n")
}

impl From<RuntimeError> for Error {
    fn from(e: RuntimeError) -> Self {
        Error::Runtime(e)
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// A virtual machine running one TypeScript module.
pub struct Vm {
    sources: SourceMap,
    host_sigs: Vec<HostSig>,
    host_fns: Vec<HostFn>,
    /// Host data set before a module is loaded.
    data: HostData,
    /// Names of the registered host modules.
    modules: Vec<String>,
    /// Number of built-in host signatures (timers + built-in `std_core`)
    /// omitted from user-facing `host_declarations()`.
    builtin_host_count: usize,
    /// `(extension_name, required_module_name)` pairs validated before load.
    ext_requires: Vec<(String, String)>,
    /// Parameter names and documentation of each host function.
    host_docs: Vec<(Vec<String>, Option<String>)>,
    interrupt: std::sync::Arc<std::sync::atomic::AtomicBool>,
    machine: Option<Machine>,
    /// Identifies the loaded module (unique in the process), so that a
    /// [`TypedFunc`] is only called on the module it was looked up in.
    module_id: u64,
    exports: HashMap<String, ExportInfo>,
    warnings: Diagnostics,
    config: VmConfig,
    timings: LoadTimings,
    /// Module settings of the project the scripts belong to.
    project: Project,
}

/// Stops a VM's execution from any thread ([`Vm::interrupt_handle`]).
#[derive(Debug, Clone)]
pub struct InterruptHandle(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl InterruptHandle {
    /// Requests the running TypeScript code to stop.
    pub fn interrupt(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The result of [`Vm::check`].
#[derive(Debug, Clone)]
pub struct CheckResult {
    /// Errors, warnings and performance notes (P1 notes have severity
    /// `Info`).
    pub diagnostics: Diagnostics,
    /// A per-function summary of the performance diagnostics.
    pub perf_report: String,
}

/// Durations of the phases of [`Vm::load`] (and [`Vm::load_bytes`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LoadTimings {
    /// Parsing, type checking and lowering to bytecode and MIR (zero for a
    /// precompiled module).
    pub compile: std::time::Duration,
    /// Decoding a `.tslc` binary ([`Vm::load_bytes`]).
    pub decode: std::time::Duration,
    /// Generating native code.
    pub jit: std::time::Duration,
    /// Running the module's top-level code.
    pub init: std::time::Duration,
}

impl Default for Vm {
    fn default() -> Self {
        Self::new()
    }
}

impl Vm {
    pub fn new() -> Self {
        Self::with_config(VmConfig::default())
    }

    pub fn with_config(config: VmConfig) -> Self {
        // The built-in host functions (timers, `native:math`), in the order of
        // `tsl_driver::builtin_hosts`.
        let host_sigs = tsl_driver::builtin_hosts();
        let mut host_fns: Vec<HostFn> = vec![
            Box::new(asyncs::timer_start),
            Box::new(asyncs::timer_cancel),
        ];
        // `native:math` (bound to primitives, so only called when the
        // runtime evaluates one directly).
        for &op in tsl_hir::MathOp::ALL.iter() {
            host_fns.push(Box::new(move |_, args: &[Raw]| {
                let a = args.first().map_or(0.0, |&x| f64::from_bits(x));
                let b = args.get(1).map_or(a, |&x| f64::from_bits(x));
                Ok(tsl_hir::eval_math(op, a, b).to_bits())
            }));
        }
        // `native:number`, `native:string`, `native:console`: always
        // compiled to their primitives.
        for _ in 0..tsl_driver::INTRINSIC_PRIM_HOSTS {
            host_fns.push(Box::new(|_, _: &[Raw]| {
                Err(RuntimeError::host(
                    "primitive host function called directly",
                ))
            }));
        }
        debug_assert_eq!(host_sigs.len(), host_fns.len());
        let host_docs = vec![(Vec::new(), None); host_sigs.len()];
        let mut data = HostData::new();
        data.insert(
            std::any::TypeId::of::<native::NativeData>(),
            Box::new(native::NativeData::default()),
        );
        data.insert(
            std::any::TypeId::of::<native::VmArgs>(),
            Box::new(native::VmArgs::default()),
        );
        let mut vm = Self {
            sources: SourceMap::new(),
            host_sigs,
            host_fns,
            data,
            modules: Vec::new(),
            builtin_host_count: 0,
            ext_requires: Vec::new(),
            host_docs,
            interrupt: Default::default(),
            machine: None,
            module_id: 0,
            exports: HashMap::new(),
            warnings: Diagnostics::new(),
            config,
            timings: LoadTimings::default(),
            project: Project::default(),
        };
        std_core::register(&mut vm);
        vm.builtin_host_count = vm.host_sigs.len();
        vm
    }

    /// Sets the module settings of the project the scripts belong to (a
    /// `tsconfig.json`'s `paths` and global declaration files), used by
    /// [`Vm::check`] and [`Vm::load`].
    pub fn set_project(&mut self, project: Project) {
        self.project = project;
    }

    /// Statistics of the garbage collector (all zero before a module is
    /// loaded).
    pub fn gc_stats(&self) -> GcStats {
        self.machine
            .as_ref()
            .map(|m| m.gc_stats())
            .unwrap_or_default()
    }

    /// Walks live heap objects and returns per-type object counts and byte
    /// footprints sorted by bytes descending (empty before a module is loaded).
    pub fn heap_dump(&self) -> Vec<HeapTypeStats> {
        self.machine
            .as_ref()
            .map(|m| m.heap_dump())
            .unwrap_or_default()
    }

    /// Forces a full stop-the-world major garbage collection (clearing dead
    /// weak references and ephemerons immediately).
    pub fn collect_gc(&mut self) {
        if let Some(m) = self.machine.as_mut() {
            m.collect_gc();
        }
    }

    /// Registers a Rust function that TypeScript code can call by `name`.
    /// Must be called before [`Vm::load`].
    pub fn register_fn(
        &mut self,
        name: &str,
        params: &[Type],
        ret: Type,
        f: impl Fn(&mut HostCx<'_>, &[Raw]) -> Result<Raw, RuntimeError> + 'static,
    ) -> Result<()> {
        if self.machine.is_some() {
            return Err(Error::State(
                "host functions must be registered before loading a module".into(),
            ));
        }
        self.host_docs.push((Vec::new(), None));
        self.host_sigs.push(HostSig {
            module: None,
            kind: HostKind::Function,
            name: name.to_string(),
            params: params.to_vec(),
            ret,
            allowed_importers: None,
            prim: None,
        });
        self.host_fns.push(Box::new(f));
        Ok(())
    }

    fn is_loaded(&self) -> bool {
        self.machine.is_some()
    }

    /// Whether a Rust host module with `name` is already registered.
    pub fn has_module(&self, name: &str) -> bool {
        self.modules.iter().any(|m| m == name)
    }

    /// Whether a virtual TypeScript module with `name` is already registered.
    pub fn has_ts_module(&self, name: &str) -> bool {
        (0..self.sources.len())
            .any(|i| self.sources.file(tsl_diagnostics::FileId(i as u32)).name == name)
    }

    /// Registers a virtual TypeScript module (such as `"buffer"` or
    /// `"fs"`) that scripts can import by bare specifier. Unimported modules
    /// are never parsed or compiled.
    pub fn register_ts_module(
        &mut self,
        name: impl Into<String>,
        source: impl Into<String>,
    ) -> Result<()> {
        if self.machine.is_some() {
            return Err(Error::State(
                "TypeScript modules must be registered before loading a module".into(),
            ));
        }
        let name = name.into();
        if self.has_ts_module(&name) {
            return Err(Error::State(format!(
                "TypeScript module `{name}` is already registered"
            )));
        }
        self.sources.add(name, source);
        Ok(())
    }

    /// Returns whether `name` is a pure-computation standard library module
    /// built directly into `ts-lite` (such as `"buffer"`, `"stream"`, `"url"`).
    pub fn is_builtin_std_module(name: &str) -> bool {
        std_core::is_core_module(name)
    }

    /// Lists all registered virtual TypeScript modules (`(name, source)`),
    /// including built-in standard library modules and extension TS wrappers.
    pub fn ts_modules(&self) -> Vec<(&str, &str)> {
        (0..self.sources.len())
            .map(|i| {
                let f = self.sources.file(tsl_diagnostics::FileId(i as u32));
                (f.name.as_str(), f.text.as_str())
            })
            .collect()
    }

    /// Type-checks `source` (named `name`) against the registered host API
    /// and the host functions declared in `declarations` (`(file name,
    /// text)` of `.d.ts` files), without compiling or running it. Errors in
    /// a declaration file are returned as [`Error::Compile`]; the script's
    /// own diagnostics, including performance notes, are in the result.
    pub fn check(
        &mut self,
        name: &str,
        source: &str,
        declarations: &[(&str, &str)],
    ) -> Result<CheckResult> {
        let mut hosts = self.host_sigs.clone();
        for (decl_name, text) in declarations {
            let file = self.sources.add(*decl_name, *text);
            let (sigs, diags) = tsl_driver::host_declarations(&self.sources, file);
            if diags.has_errors() {
                return Err(Error::Compile {
                    rendered: self.sources.render_all(&diags),
                    diagnostics: diags,
                });
            }
            hosts.extend(sigs);
        }
        let file = self.sources.add(name, source);
        let diagnostics = tsl_driver::check_project(&mut self.sources, file, &hosts, &self.project);
        let perf_report = tsl_driver::perf_report(&self.sources, file, &diagnostics);
        Ok(CheckResult {
            diagnostics,
            perf_report,
        })
    }

    /// The built-in prelude's TypeScript sources (`(logical name, text)`),
    /// for documentation tools (`tsl doc`).
    pub fn prelude_sources() -> Vec<(&'static str, &'static str)> {
        tsl_driver::prelude_sources()
    }

    /// Renders diagnostics (with source excerpts) like the compiler does.
    pub fn render(&self, diagnostics: &Diagnostics) -> String {
        self.sources.render_all(diagnostics)
    }

    /// Registers a module of host functions that TypeScript code can import.
    pub fn register_module(&mut self, module: HostModule) -> Result<()> {
        if self.machine.is_some() {
            return Err(Error::State(
                "host modules must be registered before loading a module".into(),
            ));
        }
        if self.modules.contains(&module.name) {
            return Err(Error::State(format!(
                "host module `{}` is already registered",
                module.name
            )));
        }
        self.modules.push(module.name.clone());
        let allowed = module.allowed_importers;
        for c in module.classes {
            // The class entry is never called.
            let class = self.host_sigs.len() as u32;
            self.host_docs.push((Vec::new(), None));
            self.host_sigs.push(HostSig {
                module: Some(module.name.clone()),
                kind: HostKind::Class,
                name: c.name.clone(),
                params: Vec::new(),
                ret: c.ty,
                allowed_importers: allowed.clone(),
                prim: None,
            });
            self.host_fns.push(Box::new(|_, _| {
                Err(RuntimeError::host("a host class is not a function"))
            }));
            let members = c
                .ctor
                .map(|f| (HostKind::Constructor(class), f))
                .into_iter()
                .chain(c.methods.into_iter().map(|f| (HostKind::Method(class), f)));
            for (kind, f) in members {
                self.host_docs.push((f.param_names, f.doc));
                self.host_sigs.push(HostSig {
                    module: Some(module.name.clone()),
                    kind,
                    name: f.name,
                    params: f.params,
                    ret: f.ret,
                    allowed_importers: allowed.clone(),
                    prim: None,
                });
                self.host_fns.push(f.f);
            }
        }
        for f in module.funcs {
            self.host_docs.push((f.param_names, f.doc));
            self.host_sigs.push(HostSig {
                module: Some(module.name.clone()),
                kind: if f.is_async {
                    HostKind::AsyncFunction
                } else {
                    HostKind::Function
                },
                name: f.name,
                params: f.params,
                ret: f.ret,
                allowed_importers: allowed.clone(),
                prim: None,
            });
            self.host_fns.push(f.f);
        }
        Ok(())
    }

    /// TypeScript declarations of the registered host functions (a
    /// `.d.ts` file), for checking scripts outside the host with
    /// `tsl check --decl`.
    pub fn host_declarations(&self) -> String {
        let decls: Vec<HostDecl<'_>> = self
            .host_sigs
            .iter()
            .zip(&self.host_docs)
            .map(|(sig, (names, doc))| HostDecl {
                sig,
                param_names: names,
                doc: doc.as_deref(),
            })
            .collect();
        declarations(&decls, self.builtin_host_count)
    }

    /// A handle that stops this VM's execution from any thread (requires
    /// `VmConfig::interruptible`). The running call returns an
    /// `Interrupted` error; later calls run normally.
    pub fn interrupt_handle(&self) -> InterruptHandle {
        InterruptHandle(self.interrupt.clone())
    }

    /// Sets the remaining fuel (requires `VmConfig::fuel`).
    pub fn set_fuel(&mut self, fuel: u64) {
        match &mut self.machine {
            Some(m) => m.set_fuel(fuel),
            None => self.config.fuel = Some(fuel),
        }
    }

    /// The remaining fuel, if limited.
    pub fn fuel(&self) -> Option<u64> {
        match &self.machine {
            Some(m) => m.fuel(),
            None => self.config.fuel,
        }
    }

    /// Makes `value` available to host functions as `cx.data::<T>()`
    /// (replacing an earlier value of the same type).
    pub fn set_data<T: 'static>(&mut self, value: T) {
        let data = match &mut self.machine {
            Some(m) => m.data_mut(),
            None => &mut self.data,
        };
        data.insert(std::any::TypeId::of::<T>(), Box::new(value));
    }

    /// The host's value of type `T`.
    pub fn data<T: 'static>(&mut self) -> Option<&mut T> {
        let data = match &mut self.machine {
            Some(m) => m.data_mut(),
            None => &mut self.data,
        };
        data.get_mut(&std::any::TypeId::of::<T>())
            .and_then(|b| b.downcast_mut())
    }

    /// Sets the VM's CLI / script argument list (exposed to native extensions
    /// via `tsl_native::HostCx::vm_args`, e.g. `process`'s
    /// `process.argv`).
    pub fn set_args(&mut self, args: Vec<String>) {
        self.set_data(native::VmArgs(args));
    }

    /// The VM's CLI / script argument list.
    pub fn args(&self) -> &[String] {
        let data = match &self.machine {
            Some(m) => m.data(),
            None => &self.data,
        };
        data.get(&std::any::TypeId::of::<native::VmArgs>())
            .and_then(|b| b.downcast_ref::<native::VmArgs>())
            .map(|a| a.0.as_slice())
            .unwrap_or(&[])
    }

    /// Where `console.log` / `console.info` / `console.debug` (`false`) and
    /// `console.error` / `console.warn` (`true`) write; by default standard
    /// output and standard error.
    pub fn set_console(&mut self, f: impl FnMut(bool, &str) + 'static) {
        let data = match &mut self.machine {
            Some(m) => m.data_mut(),
            None => &mut self.data,
        };
        data.insert(
            std::any::TypeId::of::<tsl_runtime::Console>(),
            Box::new(tsl_runtime::Console(Box::new(f))),
        );
    }

    /// Makes a TS file available to `import` without reading it from disk:
    /// `import { f } from "./util"` in a module named `main.ts` finds the
    /// source added as `util.ts` (paths are resolved relative to the
    /// importing module's name; files not added are read from disk).
    ///
    /// Like [`Vm::register_ts_module`], it fails after a module was loaded
    /// or when a source with that name was already added.
    pub fn add_source(&mut self, name: &str, source: &str) -> Result<()> {
        self.register_ts_module(name, source)
    }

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
        let prepare = |diags: &mut Diagnostics| {
            diags.retain(|d| !(d.is_perf() && d.severity == Severity::Info));
        };
        let compiled = match tsl_driver::compile_project(
            &mut self.sources,
            file,
            &self.host_sigs,
            &self.project,
        ) {
            Ok(mut c) => {
                prepare(&mut c.warnings);
                if c.warnings.has_errors() {
                    Err(c.warnings)
                } else {
                    Ok(c)
                }
            }
            Err(mut diags) => {
                prepare(&mut diags);
                Err(diags)
            }
        }
        .map_err(|diagnostics| Error::Compile {
            rendered: render_errors_first(&self.sources, &diagnostics),
            diagnostics,
        })?;
        Ok(CompiledModule {
            bytecode: compiled.bytecode.into(),
            mir: Some(tsl_mir::Packed::new(compiled.mir).into()),
            exports: compiled.exports,
            warnings: compiled.warnings,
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
    fn decode(&self, bytes: &[u8]) -> Result<CompiledModule> {
        CompiledModule::from_bytes_with(bytes, &|name| {
            self.host_sigs
                .iter()
                .find(|h| matches!(h.kind, HostKind::Class) && h.name == name)
                .map(|h| h.ret)
        })
    }

    fn load_compiled_inner(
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
        self.exports = module
            .exports
            .into_iter()
            .map(|e| (e.name.clone(), e))
            .collect();
        self.warnings = module.warnings;
        let hosts = std::mem::take(&mut self.host_fns);
        let jit_start = std::time::Instant::now();
        let use_jit = match self.config.exec_mode {
            ExecMode::Interpreter => false,
            ExecMode::Auto => self.config.jit && jit_available(),
            ExecMode::Jit => {
                if !jit_available() {
                    return Err(Error::State(
                        "ExecMode::Jit requested, but JIT compilation is unavailable on this platform or build"
                            .into(),
                    ));
                }
                true
            }
        };
        let native = if use_jit {
            let compiled = module
                .mir
                .as_ref()
                .and_then(|mir| compile_native(mir, &self.config));
            if self.config.exec_mode == ExecMode::Jit && compiled.is_none() {
                return Err(Error::State(
                    "ExecMode::Jit requested, but module has no MIR or native compilation failed"
                        .into(),
                ));
            }
            compiled
        } else {
            None
        };
        let jitted_at = std::time::Instant::now();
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

    /// Runs the callbacks of settled promises (and those they queue) until
    /// none are left. [`Vm::load`] does this after the module's top-level
    /// code; call it after calling into TypeScript (e.g. an `async`
    /// function) or settling promises from the host.
    pub fn run_microtasks(&mut self) -> Result<()> {
        let Some(func) = self.exports.get("__runMicrotasks").map(|e| e.func) else {
            return Ok(());
        };
        let machine = self.machine_mut()?;
        machine.call(func, &[])?;
        Ok(())
    }

    /// How long the phases of the last [`Vm::load`] took.
    pub fn load_timings(&self) -> LoadTimings {
        self.timings
    }

    /// Names of the loaded module's natively compiled functions and of its
    /// interpreted functions.
    pub fn function_tiers(&self) -> (Vec<&str>, Vec<&str>) {
        self.machine
            .as_ref()
            .map(|m| m.function_tiers())
            .unwrap_or_default()
    }

    /// Number of functions of the loaded module that run as native code.
    pub fn native_functions(&self) -> usize {
        self.machine
            .as_ref()
            .map(|m| m.native_functions())
            .unwrap_or(0)
    }

    /// Warnings produced while compiling the loaded module.
    pub fn warnings(&self) -> &Diagnostics {
        &self.warnings
    }

    /// The source files known to the VM, for rendering diagnostics.
    pub fn sources(&self) -> &SourceMap {
        &self.sources
    }

    /// Looks up an exported function and checks its signature against the
    /// Rust types `A` (a tuple of arguments) and `R`.
    pub fn get_func<A: Args, R: Ret>(&self, name: &str) -> Result<TypedFunc<A, R>> {
        let info = self
            .exports
            .get(name)
            .ok_or_else(|| Error::NotFound(name.to_string()))?;
        let params = A::types();
        if params != info.params || R::ts_type() != info.ret {
            let show = |ts: &[Type]| ts.iter().map(|t| t.name()).collect::<Vec<_>>().join(", ");
            return Err(Error::Signature(format!(
                "`{name}` is `({}) => {}` in TypeScript, but `({}) => {}` was requested",
                show(&info.params),
                info.ret,
                show(&params),
                R::ts_type()
            )));
        }
        Ok(TypedFunc {
            func: info.func,
            module_id: self.module_id,
            _marker: PhantomData,
        })
    }
}

/// A handle to an exported TypeScript function with a checked signature.
pub struct TypedFunc<A, R> {
    func: u32,
    module_id: u64,
    _marker: PhantomData<fn(A) -> R>,
}

impl<A, R> Clone for TypedFunc<A, R> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<A, R> Copy for TypedFunc<A, R> {}

impl Vm {
    pub(crate) fn machine_mut(&mut self) -> Result<&mut Machine> {
        self.machine
            .as_mut()
            .ok_or_else(|| Error::State("no module is loaded".into()))
    }
}

impl<A: Args, R: Ret> TypedFunc<A, R> {
    /// Calls the function in `vm`, which must be the VM (and module) it was
    /// looked up in (otherwise `Error::State`).
    pub fn call(&self, vm: &mut Vm, args: A) -> Result<R> {
        if vm.module_id != self.module_id {
            return Err(Error::State(
                "the function belongs to another VM or module".into(),
            ));
        }
        let machine = vm
            .machine
            .as_mut()
            .ok_or_else(|| Error::State("no module is loaded".into()))?;
        let raw = args.to_raws(machine.heap());
        let out = machine.call(self.func, &raw)?;
        Ok(R::from_raw(out))
    }
}

/// Returns whether native JIT compilation is compiled in and permitted by the
/// host operating system at runtime (W^X executable page probe, design doc
/// 5.4).
pub fn jit_available() -> bool {
    #[cfg(not(feature = "jit"))]
    {
        false
    }
    #[cfg(feature = "jit")]
    {
        static PROBE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *PROBE.get_or_init(probe_executable_memory)
    }
}

#[cfg(feature = "jit")]
fn probe_executable_memory() -> bool {
    #[cfg(any(target_os = "ios", target_arch = "wasm32"))]
    {
        false
    }
    #[cfg(all(windows, not(any(target_os = "ios", target_arch = "wasm32"))))]
    {
        const MEM_COMMIT: u32 = 0x1000;
        const MEM_RESERVE: u32 = 0x2000;
        const MEM_RELEASE: u32 = 0x8000;
        const PAGE_READWRITE: u32 = 0x04;
        const PAGE_EXECUTE_READ: u32 = 0x20;
        extern "system" {
            fn VirtualAlloc(addr: *mut u8, size: usize, alloc_type: u32, protect: u32) -> *mut u8;
            fn VirtualProtect(addr: *mut u8, size: usize, new_protect: u32, old: *mut u32) -> i32;
            fn VirtualFree(addr: *mut u8, size: usize, free_type: u32) -> i32;
        }
        // SAFETY: allocates a private page, toggles RW -> RX (W^X), and
        // immediately frees it.
        unsafe {
            let p = VirtualAlloc(
                std::ptr::null_mut(),
                4096,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            );
            if p.is_null() {
                return false;
            }
            let mut old = 0u32;
            let ok = VirtualProtect(p, 4096, PAGE_EXECUTE_READ, &mut old) != 0;
            let _ = VirtualFree(p, 0, MEM_RELEASE);
            ok
        }
    }
    #[cfg(all(unix, not(any(target_os = "ios", target_arch = "wasm32"))))]
    {
        const PROT_READ: i32 = 1;
        const PROT_WRITE: i32 = 2;
        const PROT_EXEC: i32 = 4;
        const MAP_PRIVATE: i32 = 2;
        #[cfg(any(
            target_vendor = "apple",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        ))]
        const MAP_ANON: i32 = 0x1000;
        #[cfg(not(any(
            target_vendor = "apple",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        )))]
        const MAP_ANON: i32 = 0x20;
        extern "C" {
            fn getpagesize() -> i32;
            fn mmap(
                addr: *mut u8,
                len: usize,
                prot: i32,
                flags: i32,
                fd: i32,
                offset: isize,
            ) -> *mut u8;
            fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
            fn munmap(addr: *mut u8, len: usize) -> i32;
        }
        // SAFETY: allocates one OS page of private anonymous memory, toggles
        // RW -> RX (matching Cranelift's JIT allocation), and unmaps it.
        unsafe {
            let ps = getpagesize();
            let page_size = if ps > 0 && (ps as usize).is_power_of_two() {
                ps as usize
            } else {
                4096
            };
            let p = mmap(
                std::ptr::null_mut(),
                page_size,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_ANON,
                -1,
                0,
            );
            if p == usize::MAX as *mut u8 {
                return false;
            }
            let ok = mprotect(p, page_size, PROT_READ | PROT_EXEC) == 0;
            let _ = munmap(p, page_size);
            ok
        }
    }
}

/// Compiles native code; falls back to interpreting everything when the
/// JIT is unavailable on this platform or fails.
#[cfg(feature = "jit")]
fn compile_native(
    mir: &tsl_mir::Packed,
    config: &VmConfig,
) -> Option<tsl_runtime::native::NativeCode> {
    let select = config.jit_select.as_ref().map(|f| f as tsl_jit::Select<'_>);
    tsl_jit::compile(
        mir,
        &tsl_interp::helper_table(),
        &tsl_jit::Config {
            select,
            lazy: config.jit_lazy,
            limits: config.limits(),
            inline_alloc: !config.gc_stress,
            tier_calls: config.jit_tier_calls,
            loop_rounds: config.jit_loop_rounds,
        },
    )
    .ok()
}

#[cfg(not(feature = "jit"))]
fn compile_native(_: &tsl_mir::Packed, _: &VmConfig) -> Option<tsl_runtime::native::NativeCode> {
    None
}

/// A type in TypeScript declaration syntax (function types name their
/// parameters).
fn decl_type(t: Type) -> String {
    use tsl_hir::TyKind;
    let wrap = |t: Type| match t.kind() {
        TyKind::Union(_) | TyKind::Func(..) => format!("({})", decl_type(t)),
        _ => decl_type(t),
    };
    match t.kind() {
        TyKind::Func(params, ret, rest) => {
            let n = params.len();
            let ps: Vec<String> = params
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let dots = if rest && i + 1 == n { "..." } else { "" };
                    format!("{dots}a{i}: {}", decl_type(*p))
                })
                .collect();
            format!("({}) => {}", ps.join(", "), decl_type(ret))
        }
        TyKind::Array(e) => format!("{}[]", wrap(e)),
        TyKind::Union(members) => {
            let mut parts: Vec<String> = members
                .iter()
                .filter(|m| !m.is_nullish())
                .map(|m| wrap(*m))
                .collect();
            for m in [Type::Null, Type::Undefined] {
                if members.contains(&m) {
                    parts.push(m.to_string());
                }
            }
            parts.join(" | ")
        }
        _ => t.to_string(),
    }
}

struct HostDecl<'a> {
    sig: &'a HostSig,
    param_names: &'a [String],
    doc: Option<&'a str>,
}

/// Renders host functions as TypeScript declarations.
fn declarations(decls: &[HostDecl<'_>], builtins: usize) -> String {
    use std::fmt::Write;
    let mut out = String::from("// Host functions of a ts-lite VM.\n");
    let signature = |out: &mut String, d: &HostDecl<'_>, indent: &str, prefix: &str| {
        if let Some(doc) = d.doc {
            out.push_str(indent);
            out.push_str("/**\n");
            for line in doc.lines() {
                // No trailing space on an empty line.
                let sep = if line.is_empty() { "" } else { " " };
                let _ = writeln!(out, "{indent} *{sep}{line}");
            }
            let _ = writeln!(out, "{indent} */");
        }
        // Methods do not declare the object parameter.
        let skip = matches!(d.sig.kind, HostKind::Method(_)) as usize;
        let params: Vec<String> = d.sig.params[skip..]
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let name = d
                    .param_names
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| format!("arg{i}"));
                format!("{name}: {}", decl_type(*t))
            })
            .collect();
        match d.sig.kind {
            HostKind::Constructor(_) => {
                let _ = writeln!(out, "{indent}constructor({});", params.join(", "));
            }
            HostKind::AsyncFunction => {
                let _ = writeln!(
                    out,
                    "{indent}{prefix}{}({}): Promise<{}>;",
                    d.sig.name,
                    params.join(", "),
                    decl_type(d.sig.ret)
                );
            }
            _ => {
                let _ = writeln!(
                    out,
                    "{indent}{prefix}{}({}): {};",
                    d.sig.name,
                    params.join(", "),
                    decl_type(d.sig.ret)
                );
            }
        }
    };
    let is_fn =
        |d: &&HostDecl<'_>| matches!(d.sig.kind, HostKind::Function | HostKind::AsyncFunction);
    // The built-in host functions and built-in internal modules come first
    // (and are not declared in user `.d.ts`).
    let user_decls = &decls[builtins.min(decls.len())..];
    for d in user_decls
        .iter()
        .filter(is_fn)
        .filter(|d| d.sig.module.is_none())
    {
        signature(&mut out, d, "", "declare function ");
    }
    let mut modules: Vec<&str> = Vec::new();
    for d in user_decls {
        if d.sig.allowed_importers.is_some() {
            continue;
        }
        if let Some(m) = d.sig.module.as_deref() {
            if !modules.contains(&m) {
                modules.push(m);
            }
        }
    }
    for m in modules {
        let _ = writeln!(out, "\ndeclare module {m:?} {{");
        for (i, d) in decls.iter().enumerate().skip(builtins) {
            if d.sig.module.as_deref() != Some(m) {
                continue;
            }
            match d.sig.kind {
                HostKind::Function | HostKind::AsyncFunction => {
                    signature(&mut out, d, "  ", "export function ")
                }
                HostKind::Class => {
                    let _ = writeln!(out, "  export class {} {{", d.sig.name);
                    for member in decls.iter().filter(|e| {
                        matches!(e.sig.kind,
                            HostKind::Constructor(c) | HostKind::Method(c) if c as usize == i)
                    }) {
                        signature(&mut out, member, "    ", "");
                    }
                    out.push_str("  }\n");
                }
                _ => {}
            }
        }
        out.push_str("}\n");
    }
    out
}

/// Element types of arrays that host functions can borrow as `&[T]` /
/// `&mut [T]` (with the macros): their array elements have `T`'s layout.
/// Rust integers other than `u8` cross as `number` and are not borrowable.
pub trait ArrayElem: TsValue + Copy + sealed::Sealed {}

mod sealed {
    pub trait Sealed {}
}

macro_rules! array_elem {
    ($($t:ty),*) => {
        $(
            impl sealed::Sealed for $t {}
            impl ArrayElem for $t {}
        )*
    };
}

array_elem!(u8, f64, bool);

#[doc(hidden)]
pub mod __private {
    //! Used by code generated by the macros.

    /// A `&str` argument of a host function (borrowed when the string is
    /// ASCII).
    ///
    /// # Safety
    ///
    /// `raw` must be a string argument of a running host function; the
    /// result must not outlive the call.
    pub unsafe fn str_arg<'a>(
        _: &mut crate::HostCx<'_>,
        raw: crate::Raw,
    ) -> std::borrow::Cow<'a, str> {
        // SAFETY: guaranteed by the caller.
        unsafe { tsl_runtime::str_ref(raw) }
    }

    pub fn ty<T: crate::TsValue>() -> crate::Type {
        T::ts_type()
    }

    pub fn str_ty() -> crate::Type {
        crate::Type::Str
    }

    pub fn slice_ty<T: crate::ArrayElem>() -> crate::Type {
        crate::Type::array(T::ts_type())
    }

    pub fn ret_ty<R: crate::HostResult>() -> crate::Type {
        R::ts_type()
    }

    pub fn arg<T: crate::TsValue>(_: &mut crate::HostCx<'_>, raw: crate::Raw) -> T {
        T::from_raw(raw)
    }

    pub fn ret<R: crate::HostResult>(
        cx: &mut crate::HostCx<'_>,
        r: R,
    ) -> Result<crate::Raw, crate::RuntimeError> {
        r.into_result(cx.heap())
    }

    pub fn start_async<R: crate::HostResult + 'static>(
        cx: &mut crate::HostCx<'_>,
        future: impl std::future::Future<Output = R> + 'static,
        fulfill: crate::Raw,
        reject: crate::Raw,
    ) -> Result<crate::Raw, crate::RuntimeError> {
        crate::asyncs::start(cx, future, fulfill, reject)
    }

    /// The elements of an array argument, borrowed immutably.
    ///
    /// # Safety
    ///
    /// `raw` must be an array argument of type `T[]` of a running host
    /// function; the result must not outlive the call.
    pub unsafe fn slice_arg_ref<'a, T: crate::ArrayElem>(
        _: &mut crate::HostCx<'_>,
        raw: crate::Raw,
    ) -> &'a [T] {
        // SAFETY: guaranteed by the caller; arrays of `T` store their
        // elements contiguously with `T`'s size (`ArrayElem`), after the
        // buffer header.
        unsafe {
            let len = tsl_runtime::array_len(raw) as usize;
            if len == 0 {
                return &[];
            }
            let buffer = *((raw as *const u8).add(8) as *const *const u8);
            std::slice::from_raw_parts(buffer.add(8) as *const T, len)
        }
    }

    /// The elements of an array argument, borrowed.
    ///
    /// # Safety
    ///
    /// `raw` must be an array argument of type `T[]` of a running host
    /// function; the result must not outlive the call, and no other
    /// reference to the elements may be in use.
    pub unsafe fn slice_arg<'a, T: crate::ArrayElem>(
        _: &mut crate::HostCx<'_>,
        raw: crate::Raw,
    ) -> &'a mut [T] {
        // SAFETY: guaranteed by the caller; arrays of `T` store their
        // elements contiguously with `T`'s size (`ArrayElem`), after the
        // buffer header.
        unsafe {
            let len = tsl_runtime::array_len(raw) as usize;
            if len == 0 {
                return &mut [];
            }
            let buffer = *((raw as *const u8).add(8) as *const *mut u8);
            std::slice::from_raw_parts_mut(buffer.add(8) as *mut T, len)
        }
    }
}

// `null` and `undefined` are part of the native module ABI.
const _: () = assert!(tsl_abi::TSL_NULL == tsl_runtime::NULL);
const _: () = assert!(tsl_abi::TSL_UNDEFINED == tsl_runtime::UNDEFINED);
