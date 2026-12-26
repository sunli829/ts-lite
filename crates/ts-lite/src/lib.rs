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
mod declarations;
mod error;
mod host;
mod jit;
#[cfg(feature = "js")]
mod js;
mod load;
mod native;
mod register;
mod send_vm;
mod std_core;
mod value;

use std::{collections::HashMap, marker::PhantomData};

pub use asyncs::IntoAsyncHostFn;
pub use binary::{CompiledModule, ExportSig};
pub use bindgen::generate_rust_bindings;
pub use callback::{GcRef, Root, TsFunc};
pub use class::{CtorResult, HostClass, HostRef, IntoHostCtor, IntoHostMethod};
pub use error::{Error, Result};
pub use host::{HostError, HostModule, HostResult, IntoHostFn};
pub use jit::jit_available;
#[cfg(feature = "js")]
pub use js::{JsModule, JsOptions, JsProgram, Jsx, JS_RUNTIME};
pub use send_vm::SendVm;
pub use tsl_abi;
pub use tsl_diagnostics::{Diagnostic, Diagnostics, FileId, Severity, SourceMap, Span};
use tsl_driver::ExportInfo;
pub use tsl_driver::{FileModules, Input, Inputs, Project, Transforms};
use tsl_hir::HostSig;
pub use tsl_hir::Ty as Type;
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

/// What calling a host function every VM has does (see
/// [`tsl_driver::builtin_hosts`]).
fn builtin_host_fn(sig: &HostSig) -> HostFn {
    match (sig.prim, sig.name.as_str()) {
        // (Only called when the runtime evaluates one directly.)
        (Some(tsl_hir::Prim::Math(op)), _) => Box::new(move |_, args: &[Raw]| {
            let a = args.first().map_or(0.0, |&x| f64::from_bits(x));
            let b = args.get(1).map_or(a, |&x| f64::from_bits(x));
            Ok(tsl_hir::eval_math(op, a, b).to_bits())
        }),
        (Some(_), _) => Box::new(|_, _: &[Raw]| {
            Err(RuntimeError::host(
                "primitive host function called directly",
            ))
        }),
        (None, "__timerStart") => Box::new(asyncs::timer_start),
        (None, "__timerCancel") => Box::new(asyncs::timer_cancel),
        (None, name) => unreachable!("no built-in host function `{name}`"),
    }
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
        let host_sigs = tsl_driver::builtin_hosts();
        let host_fns = host_sigs.iter().map(builtin_host_fn).collect();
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

    fn is_loaded(&self) -> bool {
        self.machine.is_some()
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
                return Err(Error::compile(&self.sources, diags));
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

    /// Where the host's values are: with the machine once a module is loaded.
    fn host_data(&mut self) -> &mut HostData {
        match &mut self.machine {
            Some(m) => m.data_mut(),
            None => &mut self.data,
        }
    }

    /// Makes `value` available to host functions as `cx.data::<T>()`
    /// (replacing an earlier value of the same type).
    pub fn set_data<T: 'static>(&mut self, value: T) {
        self.host_data()
            .insert(std::any::TypeId::of::<T>(), Box::new(value));
    }

    /// The host's value of type `T`.
    pub fn data<T: 'static>(&mut self) -> Option<&mut T> {
        self.host_data()
            .get_mut(&std::any::TypeId::of::<T>())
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
        self.set_data(tsl_runtime::Console(Box::new(f)));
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

    pub(crate) fn machine_mut(&mut self) -> Result<&mut Machine> {
        self.machine
            .as_mut()
            .ok_or_else(|| Error::State("no module is loaded".into()))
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
