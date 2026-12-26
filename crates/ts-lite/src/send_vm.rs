//! A `Send` wrapper around [`crate::Vm`] for moving VMs across threads or
//! running pools of isolated VMs (design doc 6.6–6.7).
//!
//! [`crate::Vm`] itself is `!Send` so single-threaded embeddings can freely
//! register `!Send` closures (`Rc` / `RefCell`) and `!Send` host data.
//! [`SendVm`] restricts registration to `Send + 'static` host functions,
//! `Send + 'static` host data, and stateless `tsl-abi` extensions, allowing
//! the VM to be safely moved between threads (it remains `!Sync`, so only one
//! thread may access a given VM at a time).

use std::sync::Arc;

use tsl_diagnostics::Diagnostics;
use tsl_runtime::{GcStats, Raw, RuntimeError};

use crate::{
    Args, CompiledModule, HeapTypeStats, HostCx, InterruptHandle, LoadTimings, Result, Ret, Type,
    TypedFunc, Vm, VmConfig,
};

/// A movable (`Send`, `!Sync`) TypeScript virtual machine.
pub struct SendVm {
    inner: Vm,
}

// SAFETY: Every host closure (`register_fn`), host data (`set_data`), and
// extension (`register_extension`) registered through `SendVm` is `Send +
// 'static`. `tsl_gc::Heap`, `CompiledModule`, `NativeCode`, and all internal VM
// tables are owned exclusively by this VM and never shared unsafely across
// threads.
unsafe impl Send for SendVm {}

impl Default for SendVm {
    fn default() -> Self {
        Self::new()
    }
}

impl SendVm {
    /// Creates a new `SendVm` with default configuration.
    pub fn new() -> Self {
        Self { inner: Vm::new() }
    }

    /// Creates a new `SendVm` with the given configuration.
    pub fn with_config(config: VmConfig) -> Self {
        Self {
            inner: Vm::with_config(config),
        }
    }

    /// Stores `Send + 'static` host data accessible via `cx.data::<T>()`.
    pub fn set_data<T: Send + 'static>(&mut self, value: T) {
        self.inner.set_data(value);
    }

    /// Registers a `Send + 'static` Rust host function.
    pub fn register_fn(
        &mut self,
        name: &str,
        params: &[Type],
        ret: Type,
        f: impl Fn(&mut HostCx<'_>, &[Raw]) -> std::result::Result<Raw, RuntimeError> + Send + 'static,
    ) -> Result<()> {
        self.inner.register_fn(name, params, ret, f)
    }

    /// Registers a statically-linked `tsl-abi` extension (such as `tsl_std_*`).
    pub fn register_extension(&mut self, entry: tsl_abi::EntryFn) -> Result<String> {
        self.inner.register_extension(entry)
    }

    /// Adds a source file that can be imported by relative path during
    /// `load`/`compile`.
    pub fn add_source(&mut self, name: &str, source: &str) -> Result<()> {
        self.inner.add_source(name, source)
    }

    /// Sets script arguments visible via `process` / `HostCx::vm_args`.
    pub fn set_args(&mut self, args: Vec<String>) {
        self.inner.set_args(args);
    }

    /// Compiles `source` into a shareable [`CompiledModule`] (`Send + Sync`).
    pub fn compile(&mut self, name: &str, source: &str) -> Result<CompiledModule> {
        self.inner.compile(name, source)
    }

    /// Compiles and executes `source`.
    pub fn load(&mut self, name: &str, source: &str) -> Result<()> {
        self.inner.load(name, source)
    }

    /// Loads a precompiled [`CompiledModule`] and runs its top-level code.
    pub fn load_compiled(&mut self, module: &CompiledModule) -> Result<()> {
        self.inner.load_compiled(module)
    }

    /// Loads a shared `Arc<CompiledModule>` (compiled once and shared across
    /// multiple VMs in a thread pool) and runs its top-level code.
    pub fn load_shared(&mut self, module: &Arc<CompiledModule>) -> Result<()> {
        self.inner.load_shared(module)
    }

    /// Decodes and loads `.tslc` precompiled bytes.
    pub fn load_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        self.inner.load_bytes(bytes)
    }

    /// Looks up a typed handle to an exported TypeScript function.
    pub fn get_func<A: Args, R: Ret>(&self, name: &str) -> Result<TypedFunc<A, R>> {
        self.inner.get_func(name)
    }

    /// Calls an exported TypeScript function obtained via [`Self::get_func`].
    pub fn call<A: Args, R: Ret>(&mut self, func: TypedFunc<A, R>, args: A) -> Result<R> {
        func.call(&mut self.inner, args)
    }

    /// Runs queued promise microtasks until empty.
    pub fn run_microtasks(&mut self) -> Result<()> {
        self.inner.run_microtasks()
    }

    /// Drives pending async tasks and microtasks on the current thread until
    /// idle.
    pub fn block_on_idle(&mut self) -> Result<()> {
        self.inner.block_on_idle()
    }

    /// Forces a full stop-the-world major garbage collection.
    pub fn collect_gc(&mut self) {
        self.inner.collect_gc();
    }

    /// Returns garbage collector statistics.
    pub fn gc_stats(&self) -> GcStats {
        self.inner.gc_stats()
    }

    /// Returns a per-type breakdown of live heap objects.
    pub fn heap_dump(&self) -> Vec<HeapTypeStats> {
        self.inner.heap_dump()
    }

    /// Returns load phase timings.
    pub fn load_timings(&self) -> LoadTimings {
        self.inner.load_timings()
    }

    /// Returns compiler warnings from the loaded module.
    pub fn warnings(&self) -> &Diagnostics {
        self.inner.warnings()
    }

    /// Returns a thread-safe handle to interrupt execution from another thread.
    pub fn interrupt_handle(&self) -> InterruptHandle {
        self.inner.interrupt_handle()
    }

    /// Sets remaining fuel.
    pub fn set_fuel(&mut self, fuel: u64) {
        self.inner.set_fuel(fuel);
    }

    /// Returns remaining fuel, if fuel limiting is enabled.
    pub fn fuel(&self) -> Option<u64> {
        self.inner.fuel()
    }
}
