//! The machine: a loaded program, its heap and its host.

use native::Env;
use tsl_bytecode::Program;
use tsl_runtime::{
    aux_of,
    native::{NativeCode, VmCtx},
    GcConfig, Heap, Raw, RuntimeError,
};

use super::{
    enter::{Outer, State, Unwind, FSTACK_CAP, SEGS_CAP, TRACE_CAP},
    errors::error_of_object,
    host::{HostData, HostFn, SharedPins},
    limits::Limits,
    native,
    run::run,
};
use crate::enter::{call_entry, collect, Loaded};

/// Live object count and byte footprint for one human-readable heap type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeapTypeStats {
    pub name: String,
    pub count: u64,
    pub bytes: usize,
}

/// Execution mode for running TypeScript code (design doc 5.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExecMode {
    /// Use native JIT compilation if enabled at build time and executable
    /// memory is permitted at runtime; otherwise fall back to the interpreter.
    #[default]
    Auto,
    /// Always run in the register bytecode interpreter.
    Interpreter,
    /// Require native JIT compilation (fails if JIT is unavailable).
    Jit,
}

/// Machine options.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub gc: GcConfig,
    /// Collect at every safepoint that follows an allocation. Slow; used by
    /// tests to expose missing GC roots.
    pub gc_stress: bool,
    /// Execution mode (`Auto`, `Interpreter`, or `Jit`; design doc 5.4).
    /// Setting `jit: false` also forces interpreter execution for backwards
    /// compatibility.
    pub exec_mode: ExecMode,
    /// Compile functions to native code when possible (requires the `jit`
    /// feature of `ts-lite`; ignored otherwise).
    pub jit: bool,
    /// Compile each function on its first call (with the functions it
    /// calls directly) instead of all when the module is loaded.
    pub jit_lazy: bool,
    /// Tiered compilation (with `jit_lazy`): a function is
    /// interpreted for its first `jit_tier_calls` calls from interpreted
    /// code or the host before it is compiled (0: compile on the first
    /// call). Calls from native code compile at once.
    pub jit_tier_calls: u32,
    /// How many times interpreted code goes round the loops of a function
    /// before it goes on in native code (and the function's next call is
    /// native).
    pub jit_loop_rounds: u32,
    /// Chooses the functions to compile by index and name (all when not
    /// set); the others are interpreted. For testing calls between native
    /// and interpreted code.
    pub jit_select: Option<fn(u32, &str) -> bool>,
    /// Total fuel: each loop iteration and call uses one unit; execution
    /// stops when it runs out (`None`: unlimited).
    pub fuel: Option<u64>,
    /// Maximum bytes of live heap objects; execution stops when a
    /// collection leaves more.
    pub max_heap: Option<usize>,
    /// Allow stopping execution from another thread
    /// (`Vm::interrupt_handle`).
    pub interruptible: bool,
}

impl Options {
    /// Whether execution checks for interrupts and limits.
    pub fn limits(&self) -> bool {
        self.fuel.is_some() || self.max_heap.is_some() || self.interruptible
    }
}

/// One program loaded into an interpreter.
pub struct Machine {
    vm: Loaded,
    heap: Heap,
    globals: Vec<Raw>,
    regs: Vec<Raw>,
    /// Flat `u32` GC type id per function (0 if not a closure), pointed to by
    /// `VmCtx::closure_types` for inline closure allocation.
    _closure_type_ids: Box<[u32]>,
    /// Method tables for native code ([`VmCtx::vtables`],
    /// [`VmCtx::itables`]).
    _dispatch: (Box<[u32]>, Box<[u32]>),
    ctx: VmCtx,
    /// Packed `(func, loc)` entries of native frames of the last native error.
    trace: Box<[u64; TRACE_CAP]>,
    /// Packed `(func, loc)` entries of native frames that may call the
    /// interpreter.
    fstack: Box<[u64]>,
    /// Suspended native segments (see `VmCtx::segs`).
    segs: Box<[usize]>,
    data: HostData,
    limits: Limits,
}

impl Machine {
    /// Prepares `prog` for execution. `hosts` must match `prog.hosts`.
    pub fn new(
        prog: impl Into<std::sync::Arc<Program>>,
        hosts: Vec<HostFn>,
        options: Options,
    ) -> Self {
        Self::with_native(prog, hosts, options, None)
    }

    /// Like [`Machine::new`], with natively compiled functions.
    pub fn with_native(
        prog: impl Into<std::sync::Arc<Program>>,
        hosts: Vec<HostFn>,
        options: Options,
        native: Option<NativeCode>,
    ) -> Self {
        let prog: std::sync::Arc<Program> = prog.into();
        assert_eq!(prog.hosts.len(), hosts.len(), "host functions do not match");
        let mut heap = Heap::new(options.gc);
        heap.ics = vec![[u32::MAX, 0]; prog.n_ics as usize];
        let strings = prog
            .strings
            .iter()
            .map(|s| heap.alloc_str(s.as_str()))
            .collect();
        let globals = vec![0; prog.globals.len()];
        let ptr_globals = prog
            .globals
            .iter()
            .enumerate()
            .filter(|(_, t)| t.is_ref())
            .map(|(i, _)| i as u32)
            .collect();
        let class_types: Vec<_> = prog
            .classes
            .iter()
            .map(|c| heap.register_class(&c.ptr_offsets))
            .collect();
        let first_class = class_types.first().map(|t| t.0).unwrap_or(0);
        let closure_types: Vec<Option<tsl_runtime::GcTypeId>> = prog
            .funcs
            .iter()
            .map(|f| {
                f.captures.as_ref().map(|caps| {
                    let offsets: Vec<u32> = caps
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| **r)
                        .map(|(i, _)| 8 + 8 * i as u32)
                        .collect();
                    heap.register_closure(&offsets)
                })
            })
            .collect();
        debug_assert!(class_types
            .iter()
            .enumerate()
            .all(|(i, t)| t.0 == first_class + i as u32));
        heap.register_array_types(prog.array_types.len() as u32);
        let closure_type_ids: Box<[u32]> = closure_types
            .iter()
            .map(|t| t.map_or(0, |id| id.0))
            .collect();
        let dispatch = dispatch_tables(&prog);
        let ctx = VmCtx {
            entries: native
                .as_ref()
                .map_or(std::ptr::null(), |n| n.entries_ptr()),
            vtables: dispatch.0.as_ptr(),
            itables: dispatch.1.as_ptr(),
            first_class,
            n_classes: prog.classes.len() as u32,
            vt_stride: dispatch.2,
            n_ifaces: prog.n_ifaces,
            array_types: heap.array_types_base(),
            direct: native.as_ref().map_or(std::ptr::null(), |n| n.direct_ptr()),
            alloc_runs: heap.runs_ptr(),
            ics: heap.ics_ptr(),
            dyn_ty: heap.dyn_type_id(),
            prim_box: heap.prim_box_base(),
            unit_strings: heap.unit_strings_ptr(),
            closure_types: closure_type_ids.as_ptr(),
            ..VmCtx::default()
        };
        let closure_ids = || closure_types.iter().flatten().map(|t| t.0);
        let closure_range = (
            closure_ids().min().unwrap_or(0),
            closure_ids().max().map_or(0, |last| last + 1),
        );
        Self {
            vm: Loaded {
                prog,
                ptr_globals,
                strings,
                hosts,
                pins: SharedPins::default(),
                class_types,
                first_class,
                closure_types,
                closure_range,
                native,
                gc_stress: options.gc_stress,
            },
            heap,
            globals,
            regs: Vec::new(),
            _closure_type_ids: closure_type_ids,
            _dispatch: (dispatch.0, dispatch.1),
            ctx,
            trace: Box::new([0; TRACE_CAP]),
            fstack: vec![0; FSTACK_CAP].into_boxed_slice(),
            segs: vec![0; SEGS_CAP].into_boxed_slice(),
            data: HostData::new(),
            limits: Limits {
                enabled: options.limits(),
                reserve: options.fuel,
                max_heap: options.max_heap,
                ..Limits::default()
            },
        }
    }

    /// Number of natively compiled functions.
    pub fn native_functions(&self) -> usize {
        self.vm.native.as_ref().map(|n| n.compiled()).unwrap_or(0)
    }

    /// Names of the natively compiled functions and of the interpreted
    /// ones.
    pub fn function_tiers(&self) -> (Vec<&str>, Vec<&str>) {
        let native = |i: usize| {
            self.vm
                .native
                .as_ref()
                .is_some_and(|n| n.is_compiled(i as u32))
        };
        let (n, i): (Vec<_>, Vec<_>) = self
            .vm
            .prog
            .funcs
            .iter()
            .enumerate()
            .partition(|(i, _)| native(*i));
        let n = n.into_iter().map(|(_, f)| f.name.as_str()).collect();
        let i = i.into_iter().map(|(_, f)| f.name.as_str()).collect();
        (n, i)
    }

    /// Uses `flag` to stop execution (shared with interrupt handles).
    pub fn set_interrupt_flag(&mut self, flag: std::sync::Arc<std::sync::atomic::AtomicBool>) {
        self.limits.interrupt = flag;
    }

    /// The flag that stops execution when set (if interruptible).
    pub fn interrupt_flag(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.limits.interrupt.clone()
    }

    /// Sets the remaining fuel (when fuel is limited).
    pub fn set_fuel(&mut self, fuel: u64) {
        self.limits.reserve = Some(fuel);
        self.ctx.fuel = 0;
    }

    /// The remaining fuel, if limited.
    pub fn fuel(&self) -> Option<u64> {
        self.limits.reserve.map(|r| r + self.ctx.fuel.max(0) as u64)
    }

    /// The objects pinned by the host.
    pub fn pins(&self) -> SharedPins {
        self.vm.pins.clone()
    }

    /// Calls a TypeScript function value with raw arguments.
    pub fn call_closure(
        &mut self,
        closure: Raw,
        args: &[Raw],
    ) -> Result<Option<Raw>, RuntimeError> {
        let mut all = Vec::with_capacity(args.len() + 1);
        all.push(closure);
        all.extend_from_slice(args);
        // SAFETY: `closure` is a live closure object of this machine.
        let callee = unsafe { aux_of(closure) };
        self.call(callee, &all)
    }

    /// The values the host makes available to its functions.
    pub fn data(&self) -> &HostData {
        &self.data
    }

    /// The values the host makes available to its functions.
    pub fn data_mut(&mut self) -> &mut HostData {
        &mut self.data
    }

    /// Statistics of the garbage collector.
    pub fn gc_stats(&self) -> tsl_runtime::GcStats {
        self.heap.stats()
    }

    /// Returns a per-type breakdown of all currently live heap objects, sorted
    /// by bytes descending (design doc 4.10).
    pub fn heap_dump(&self) -> Vec<HeapTypeStats> {
        let mut closure_names: std::collections::HashMap<u32, String> =
            std::collections::HashMap::new();
        for (fi, tid) in self.vm.closure_types.iter().enumerate() {
            if let Some(tid) = tid {
                closure_names.insert(tid.0, format!("Closure({})", self.vm.prog.funcs[fi].name));
            }
        }
        let n_classes = self.vm.prog.classes.len() as u32;
        self.heap
            .dump_by_type()
            .into_iter()
            .map(|u| {
                let name = if let Some(s) = self.heap.builtin_type_name(u.type_id) {
                    s.to_string()
                } else if u.type_id.0 >= self.vm.first_class
                    && u.type_id.0 - self.vm.first_class < n_classes
                {
                    let idx = (u.type_id.0 - self.vm.first_class) as usize;
                    self.vm.prog.classes[idx].name.clone()
                } else if let Some(c) = closure_names.get(&u.type_id.0) {
                    c.clone()
                } else {
                    format!("Type#{}", u.type_id.0)
                };
                HeapTypeStats {
                    name,
                    count: u.count,
                    bytes: u.bytes,
                }
            })
            .collect()
    }

    /// Runs a full stop-the-world major garbage collection immediately.
    pub fn collect_gc(&mut self) {
        let pins = self.vm.pins.lock().expect("pins lock");
        let seg = Outer::default();
        collect(
            &self.vm,
            &mut self.heap,
            &self.globals,
            &seg,
            &[pins.slots()],
            true,
        );
    }

    pub fn program(&self) -> &Program {
        &self.vm.prog
    }

    pub fn heap(&mut self) -> &mut Heap {
        &mut self.heap
    }

    /// Runs the module's top-level code.
    pub fn run_init(&mut self) -> Result<(), RuntimeError> {
        let init = self.vm.prog.init;
        self.call(init, &[]).map(|_| ())
    }

    /// Calls function `func` with raw arguments.
    pub fn call(&mut self, func: u32, args: &[Raw]) -> Result<Option<Raw>, RuntimeError> {
        let f = &self.vm.prog.funcs[func as usize];
        assert_eq!(f.n_params as usize, args.len(), "argument count");
        let has_ret = f.ret.is_some();
        // The host cannot be called back from TypeScript, so no native or
        // interpreted frames are live here.
        let c = &mut self.ctx;
        c.strings = self.vm.strings.as_ptr();
        c.trace = self.trace.as_mut_ptr();
        c.trace_cap = TRACE_CAP as u32;
        c.fstack = self.fstack.as_mut_ptr();
        c.fstack_top = 0;
        c.fstack_cap = self.fstack.len() as u32;
        c.segs = self.segs.as_mut_ptr();
        c.segs_top = 0;
        c.segs_cap = self.segs.len() as u32;
        c.exit_fp = 0;
        c.reentries = 0;
        c.env = std::ptr::null_mut();
        let (vm, heap, globals) = (&self.vm, &mut self.heap, &mut self.globals);
        let (data, limits) = (&mut self.data, &mut self.limits);
        let ctx: *mut VmCtx = &mut self.ctx;
        let entry = vm.native.as_ref().and_then(|n| n.entry_tiered(func));
        let result = match entry {
            Some(entry) => {
                let mut env = Env::new(vm, heap, data, limits, Outer::default());
                call_entry(entry, ctx, &mut env, globals, args).map(|v| has_ret.then_some(v))
            }
            None => {
                let state = State {
                    vm,
                    heap,
                    globals,
                    data,
                    limits,
                    regs: &mut self.regs,
                    ctx,
                    outer: None,
                    entered_at: None,
                };
                run(state, func, args)
            }
        };
        result.map_err(|u| match u {
            Unwind::Error(e) => e,
            Unwind::Thrown(exc) => {
                error_of_object(self.vm.prog.errors.as_ref().expect("error classes"), exc)
            }
        })
    }
}

/// Method tables for native code: `(vtables, itables, vt_stride)` (see
/// [`VmCtx::vtables`] and [`VmCtx::itables`]). Never empty, so that clamped
/// lookups stay in bounds. Only the rows of classes: native code dispatches
/// on strings and arrays through the runtime.
pub(crate) fn dispatch_tables(prog: &Program) -> (Box<[u32]>, Box<[u32]>, u32) {
    let vt_stride = tsl_mir::table_stride(prog.classes.iter().map(|c| c.vtable.len())) as usize;
    let mut vt = vec![u32::MAX; prog.classes.len().max(1) * vt_stride];
    for (c, class) in prog.classes.iter().enumerate() {
        vt[c * vt_stride..c * vt_stride + class.vtable.len()].copy_from_slice(&class.vtable);
    }
    // By class, where its row of `itable_index` starts; then the slots, each
    // of two words (its class, and where the entries of its itable are);
    // then the entries, itable after itable: its methods, then its fields
    // (`tsl_runtime::native::field_code`); and `u32::MAX`s for the free
    // slots, as many as the longest itable has entries.
    // (Native code clamps the class index to a class, 0 when there is none.)
    let index = &prog.itable_index;
    let n_classes = prog.classes.len();
    let heads = n_classes.max(1);
    let len = |t: &tsl_bytecode::ITable| t.methods.len() + t.fields.len();
    let longest = prog.itables.iter().map(len).max().unwrap_or(0).max(1);
    let entries: usize = prog.itables.iter().map(len).sum();
    let slots = index.slots();
    let mut it = Vec::with_capacity(heads + slots.len() * 2 + entries + longest);
    it.extend(
        index.bases()[..n_classes]
            .iter()
            .map(|b| heads as u32 + b * 2),
    );
    it.resize(heads, heads as u32);
    let first_entry = heads + slots.len() * 2;
    let mut places = Vec::with_capacity(prog.itables.len());
    let mut at = first_entry;
    for t in &prog.itables {
        places.push(at as u32);
        at += len(t);
    }
    for &(class, itable) in slots {
        it.push(class);
        it.push(match class {
            tsl_bytecode::ItableIndex::FREE => at as u32,
            _ => places[itable as usize],
        });
    }
    for t in &prog.itables {
        it.extend_from_slice(&t.methods);
        it.extend(
            t.fields
                .iter()
                .map(|&(off, size, is_ref)| tsl_runtime::native::field_code(off, size, is_ref)),
        );
    }
    it.resize(at + longest, u32::MAX);
    (
        vt.into_boxed_slice(),
        it.into_boxed_slice(),
        vt_stride as u32,
    )
}

/// Gives the fields of new object `obj` their initial values (`init`: the
/// class's [`tsl_bytecode::Class::init`]).
///
/// # Safety
///
/// `obj` must be a new object of the class.
#[inline(never)]
pub(crate) unsafe fn init_fields(obj: Raw, init: &[(u32, u64)]) {
    for &(off, w) in init {
        // SAFETY: guaranteed by the caller.
        unsafe { *((obj as *mut u8).add(off as usize) as *mut u64) = w };
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            gc: GcConfig::default(),
            gc_stress: false,
            exec_mode: ExecMode::Auto,
            jit: true,
            jit_lazy: true,
            jit_tier_calls: 100,
            jit_loop_rounds: 2000,
            jit_select: None,
            fuel: None,
            max_heap: None,
            interruptible: false,
        }
    }
}
