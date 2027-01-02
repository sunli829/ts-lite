//! The machine: a loaded program, its heap and its host.

use native::Env;

use super::{
    enter::{Outer, Stack, State, Unwind, FSTACK_CAP, SEGS_CAP, TRACE_CAP},
    errors::{describer, error_of_object},
    host::{HostData, HostFn, SharedPins},
    limits::Limits,
    native,
    run::run,
};
use crate::{
    bytecode::Program,
    interp::{
        enter::{call_entry, collect, in_env, Collect, Loaded},
        errors::make_error,
        HostCx,
    },
    mem::Zeroed,
    runtime::{
        aux_of,
        native::{NativeCode, VmCtx},
        str_ref, GcConfig, Heap, Raw, RuntimeError,
    },
};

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
    /// feature of `nshs`; ignored otherwise).
    pub jit: bool,
    /// Compile each function on its first call (with the functions it
    /// calls directly) instead of all when the module is loaded.
    pub jit_lazy: bool,
    /// Tiered compilation (with `jit_lazy`): a function is
    /// interpreted for its first `jit_tier_calls` calls from interpreted
    /// code or the host before it is compiled (0: compile on the first
    /// call).
    pub jit_tier_calls: u32,
    /// The same for functions whose native code was made ahead of time
    /// (`Vm::make_native`) and only has to be put in place.
    pub jit_ready_calls: u32,
    /// Compile functions on another thread, while they go on interpreted
    /// (with tiered compilation, where there are threads).
    pub jit_background: bool,
    /// For how long after the program is loaded nothing is compiled in the
    /// background, or until `Vm::compile_after` is called, which forgets
    /// what was asked for (default: zero). For a host whose user waits for
    /// what the program does first: the code generator would take the
    /// machine from it.
    pub jit_hold: std::time::Duration,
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
    /// Loading a program (`Vm::load`, `Vm::replace`) only runs its top-level
    /// code: the host then runs the microtasks (`Vm::run_jobs`) and asks for
    /// the rejections (`Vm::unhandled_rejection`), so that what goes wrong
    /// in them is not a failure to load.
    pub host_runs_jobs: bool,
}

impl Options {
    /// Whether execution checks for interrupts and limits.
    pub fn limits(&self) -> bool {
        self.fuel.is_some() || self.max_heap.is_some() || self.interruptible
    }
}

/// One program loaded into an interpreter.
pub struct Machine {
    pub(crate) vm: Loaded,
    /// The heap's number of types before those of the program.
    pub(crate) first_type: u32,
    pub(crate) heap: Heap,
    pub(crate) globals: Vec<Raw>,
    stack: Stack,
    pub(crate) ctx: VmCtx,
    /// Packed `(func, loc)` entries of native frames of the last native error.
    trace: Box<[u64; TRACE_CAP]>,
    /// Packed `(func, loc)` entries of native frames that may call the
    /// interpreter.
    fstack: Zeroed<u64>,
    /// Suspended native segments (see `VmCtx::segs`).
    segs: Zeroed<usize>,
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
        let first_type = heap.n_types();
        heap.own_lists = own_lists(&prog);
        let types = Types::register(&mut heap, &prog);
        let globals = vec![0; prog.globals.len()];
        let pins = SharedPins::default();
        let linked = link(
            &mut heap,
            prog,
            hosts,
            pins,
            types,
            native,
            options.gc_stress,
        );
        Self {
            vm: linked.vm,
            first_type,
            heap,
            globals,
            stack: Stack::default(),
            ctx: linked.ctx,
            trace: Box::new([0; TRACE_CAP]),
            fstack: Zeroed::new(FSTACK_CAP),
            segs: Zeroed::new(SEGS_CAP),
            data: HostData::default(),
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
        let infos = &self.vm.prog.infos;
        let (n, i): (Vec<_>, Vec<_>) = (0..infos.len()).partition(|i| native(*i));
        let names = |of: Vec<usize>| of.into_iter().map(|i| infos[i].name.as_str()).collect();
        (names(n), names(i))
    }

    /// Uses `flag` to stop execution (shared with interrupt handles).
    pub fn set_interrupt_flag(&mut self, flag: std::sync::Arc<std::sync::atomic::AtomicBool>) {
        self.limits.interrupt = flag;
    }

    /// Has `watch` asked now and then while code runs (when interruptible).
    pub fn set_watch(&mut self, watch: crate::interp::limits::Watch) {
        self.limits.watch = Some(watch);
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

    /// The error object of `err` for the program, which must have the error
    /// classes (one that calls async host functions does).
    pub fn error_object(&mut self, err: &RuntimeError) -> Raw {
        let prog = &self.vm.prog;
        let info = prog.errors.as_ref().expect("the program's error classes");
        make_error(&mut self.heap, prog, self.vm.first_class, info, err)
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
    pub fn gc_stats(&self) -> crate::runtime::GcStats {
        self.heap.stats()
    }

    /// Returns a per-type breakdown of all currently live heap objects, sorted
    /// by bytes descending (design doc 4.10).
    pub fn heap_dump(&self) -> Vec<HeapTypeStats> {
        (self.heap.dump_by_type().into_iter())
            .map(|u| HeapTypeStats {
                name: self.type_name(u.type_id),
                count: u.count,
                bytes: u.bytes,
            })
            .collect()
    }

    /// What objects of type `t` are.
    pub(crate) fn type_name(&self, t: crate::runtime::GcTypeId) -> String {
        if let Some(name) = self.heap.builtin_type_name(t) {
            return name.to_string();
        }
        if let Some(class) = self.vm.prog.class_of_type(t.0, self.vm.first_class) {
            return class.name.to_string();
        }
        match self.vm.closure_types.iter().position(|c| *c == t.0) {
            Some(f) => format!("Closure({})", self.vm.prog.infos[f].name),
            None => format!("Type#{}", t.0),
        }
    }

    /// Runs a full stop-the-world major garbage collection immediately.
    pub fn collect_gc(&mut self) {
        self.collect(Collect::All);
    }

    /// Puts native code in place that is ready and does some of the
    /// collection that will be due soon, while the program is idle; `false`:
    /// there is nothing more worth doing.
    pub fn work_while_idle(&mut self) -> bool {
        if let Some(native) = &self.vm.native {
            native.take_finished();
        }
        self.collect(Collect::Idle)
    }

    /// Counts the calls of functions anew: each is compiled after `calls`
    /// more (see `VmConfig::jit_tier_calls`), or after `ready_calls` when its
    /// code was made ahead of time (at once, if it has loops).
    pub fn compile_after(&mut self, calls: u32, ready_calls: u32) {
        if let Some(native) = &self.vm.native {
            native.count_anew(calls, ready_calls);
        }
    }

    fn collect(&mut self, how: Collect) -> bool {
        let pins = self.vm.pins.lock().expect("pins lock");
        let seg = Outer::default();
        collect(
            &self.vm,
            &mut self.heap,
            &self.globals,
            &seg,
            &[pins.slots()],
            how,
        )
    }

    /// Gives the memory that is free back to the system: for a program that
    /// is idle, after a collection.
    pub fn trim(&mut self) {
        // (The heap has the program too, as what its classes are. What is
        // decoded is kept when others have the program: machines that run
        // it, or a host that keeps its module.)
        self.heap.classes = None;
        if let Some(prog) = std::sync::Arc::get_mut(&mut self.vm.prog) {
            prog.forget_decoded();
        }
        self.heap.classes = Some(Classes::of(&self.vm.prog, self.vm.first_class));
        if let Some(native) = &self.vm.native {
            native.take_finished();
        }
        self.heap.trim();
        crate::mem::trim_allocator_aside();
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

    /// Readies the context for a run from outside: no native or interpreted
    /// frames are live.
    fn reset_ctx(&mut self) {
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
    }

    /// Runs `f` with what host functions get, outside any call: `f` can
    /// make values and call TypeScript functions as a host function does.
    pub fn enter<R>(&mut self, f: impl FnOnce(&mut HostCx<'_>) -> R) -> R {
        self.reset_ctx();
        let ctx: *mut VmCtx = &mut self.ctx;
        let mut env = Env::new(
            &self.vm,
            &mut self.heap,
            &mut self.data,
            &mut self.limits,
            Outer::default(),
        );
        in_env(ctx, &mut env, &mut self.globals, || {
            f(&mut HostCx::new(ctx))
        })
    }

    /// Calls function `func` with raw arguments.
    pub fn call(&mut self, func: u32, args: &[Raw]) -> Result<Option<Raw>, RuntimeError> {
        let f = &self.vm.prog.funcs[func as usize];
        assert_eq!(f.n_params as usize, args.len(), "argument count");
        let has_ret = f.ret.is_some();
        self.reset_ctx();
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
                    stack: &mut self.stack,
                    ctx,
                    outer: None,
                    entered_at: None,
                };
                run(state, func, args)
            }
        };
        let exc = match result {
            Ok(v) => return Ok(v),
            Err(Unwind::Error(e)) => return Err(e),
            Err(Unwind::Thrown(exc)) => exc,
        };
        let vm = &self.vm;
        let mut err = error_of_object(vm.prog.errors.as_ref().expect("error classes"), exc);
        if let Some(describe) = describer(&self.heap, &vm.prog, vm.first_class, exc) {
            if let Ok(Some(text)) = self.call(describe, &[exc]) {
                // SAFETY: the string it returned.
                err.message = unsafe { str_ref(text) }.to_string();
            }
        }
        Err(err)
    }
}

/// The heap's own-property lists of `prog`.
pub(crate) fn own_lists(prog: &Program) -> crate::runtime::OwnLists {
    struct OfProgram(crate::mir::table::Lists);
    impl crate::runtime::ProgramLists for OfProgram {
        fn len(&self) -> usize {
            self.0.len()
        }
        fn get(&self, i: usize) -> &[u32] {
            &self.0[i]
        }
    }
    crate::runtime::OwnLists::new(Box::new(OfProgram(prog.own_lists.clone())))
}

/// The classes of `prog`, whose class 0 is type
/// `first_class`.
struct Classes {
    prog: std::sync::Arc<Program>,
    first_class: u32,
}

impl Classes {
    fn of(prog: &std::sync::Arc<Program>, first_class: u32) -> Box<Self> {
        let prog = prog.clone();
        Box::new(Self { prog, first_class })
    }

    /// Method `func` of a class.
    fn method_of_class(&self, func: u32) -> crate::runtime::MethodOf {
        // (The same after the program is replaced.)
        let hasher = std::hash::BuildHasherDefault::<std::hash::DefaultHasher>::default();
        let name = &*self.prog.infos[func as usize].name;
        let seed = std::hash::BuildHasher::hash_one(&hasher, name) as u32;
        crate::runtime::MethodOf::Class { func, seed }
    }
}

impl crate::runtime::ProgramClasses for Classes {
    fn bigint(&self, type_id: u32) -> Option<crate::runtime::BigintLayout> {
        let class = self.prog.class_of_type(type_id, self.first_class)?;
        let field = |name: &str| class.fields.iter().find(|f| f.0 == name);
        (class.kind == crate::mir::ClassKind::BigInt).then_some(())?;
        Some(crate::runtime::BigintLayout {
            sign: field("sign")?.1 as u16,
            digits: field("digits")?.1 as u16,
        })
    }

    fn uses_this(&self, func: u32) -> bool {
        self.prog.dyn_sigs[func as usize].closure.uses_this
    }

    fn method(
        &self,
        type_id: u32,
        func: u32,
        name: &dyn Fn() -> Option<String>,
    ) -> Option<(String, crate::runtime::MethodOf)> {
        use crate::runtime::MethodOf;
        let own = &self.prog.dyn_sigs[func as usize].closure.name;
        let given = own.is_empty().then(name);
        let name = match &given {
            Some(name) => name.as_deref()?,
            None => own.as_str(),
        };
        let class = self.prog.class_of_type(type_id, self.first_class)?;
        // (An object literal has its functions as properties.)
        let is = |f: &&crate::interp::own::Field| {
            f.2.is_ref() && crate::interp::own::property_of(&f.0) == Some(name)
        };
        if let Some(f) = class.fields.iter().find(is) {
            return Some((name.to_string(), MethodOf::Field(f.1)));
        }
        let func = (self.prog).method_of_type(type_id, self.first_class, name)?;
        Some((name.to_string(), self.method_of_class(func)))
    }

    fn prototype_method(&self, func: u32) -> Option<crate::runtime::MethodOf> {
        let method = self.prog.dyn_sigs[func as usize].closure.method?;
        Some(self.method_of_class(method))
    }
}

/// The heap's types of a program's classes and closures.
pub(crate) struct Types {
    /// That of class 0 (the others follow).
    pub first_class: u32,
    /// By function: the type of its closures (0: it is of none).
    pub closures: Zeroed<u32>,
    /// The types of the closures.
    pub closure_range: (u32, u32),
}

impl Types {
    /// Registers the types of `prog`: of its classes, one after another, its
    /// closures and its arrays.
    pub(crate) fn register(heap: &mut Heap, prog: &Program) -> Self {
        let n_classes = prog.classes.len() as u32;
        let first_class = heap.register_program(crate::runtime::ProgramTypes {
            layouts: prog.layouts.iter(),
            types: &prog.type_layouts,
            n_classes,
            closures: (prog.closures.iter())
                .map(|entry| crate::mir::FnIdentity::from_number(entry[1]))
                .collect(),
        });
        let first_closure = first_class + n_classes;
        let mut closures = Zeroed::new(prog.funcs.len());
        for (entry, t) in prog.closures.iter().zip(first_closure..) {
            closures[entry[0] as usize] = t;
        }
        let closure_range = (first_closure, first_closure + prog.closures.len() as u32);
        Self {
            first_class,
            closures,
            closure_range,
        }
    }
}

/// What a machine has of a program ([`link`]).
pub(crate) struct Linked {
    pub vm: Loaded,
    pub ctx: VmCtx,
}

/// Makes what a machine needs to run `prog`, whose `types` are registered.
pub(crate) fn link(
    heap: &mut Heap,
    prog: std::sync::Arc<Program>,
    hosts: Vec<HostFn>,
    pins: SharedPins,
    types: Types,
    native: Option<NativeCode>,
    gc_stress: bool,
) -> Linked {
    heap.ics = vec![[u32::MAX, 0]; prog.n_ics as usize];
    heap.classes = Some(Classes::of(&prog, types.first_class));
    let strings = prog.strings.iter().map(|s| heap.alloc_str(s)).collect();
    let ptr_globals = prog
        .globals
        .iter()
        .enumerate()
        .filter(|(_, t)| t.is_ref())
        .map(|(i, _)| i as u32)
        .collect();
    let dispatch = &prog.dispatch;
    let ctx = VmCtx {
        entries: native
            .as_ref()
            .map_or(std::ptr::null(), |n| n.entries_ptr()),
        vtables: dispatch.vtables.as_ptr(),
        itables: dispatch.itables.as_ptr(),
        first_class: types.first_class,
        n_classes: prog.classes.len() as u32,
        vt_stride: dispatch.vt_stride,
        n_ifaces: prog.n_ifaces,
        array_types: heap.array_types_base(),
        direct: native.as_ref().map_or(std::ptr::null(), |n| n.direct_ptr()),
        alloc_runs: heap.runs_ptr(),
        ics: heap.ics_ptr(),
        dyn_ty: heap.dyn_type_id(),
        prim_box: heap.prim_box_base(),
        unit_strings: heap.unit_strings_ptr(),
        closure_types: types.closures.as_ptr(),
        ..VmCtx::default()
    };
    Linked {
        vm: Loaded {
            stacks: Default::default(),
            spare: Default::default(),
            prog,
            ptr_globals,
            strings,
            hosts,
            pins,
            first_class: types.first_class,
            closure_types: types.closures,
            closure_range: types.closure_range,
            native,
            gc_stress,
        },
        ctx,
    }
}

/// A new object of class `class`, its fields as they start.
#[inline]
pub(crate) fn alloc_new(heap: &mut Heap, prog: &Program, first_class: u32, class: u32) -> Raw {
    let new = prog.new_object(class);
    let object = heap.alloc_object(crate::runtime::GcTypeId(first_class + class), new.size());
    // SAFETY: it is of the class.
    unsafe { init_fields(object, new) };
    object
}

/// Gives the fields of new object `obj` their initial values.
///
/// # Safety
///
/// `obj` must be a new object of the class.
#[inline]
unsafe fn init_fields(obj: Raw, new: crate::bytecode::NewObject<'_>) {
    for (off, w) in new.words() {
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
            jit_ready_calls: 2,
            jit_background: true,
            jit_hold: std::time::Duration::ZERO,
            jit_loop_rounds: 2000,
            jit_select: None,
            fuel: None,
            max_heap: None,
            interruptible: false,
            host_runs_jobs: false,
        }
    }
}
