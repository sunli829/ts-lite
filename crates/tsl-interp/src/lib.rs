//! The bytecode interpreter.
//!
//! Frames live on one contiguous register stack; calls between TypeScript
//! functions do not recurse on the Rust stack.

mod dynamic;
mod inspect;
mod json;
mod native;
mod read;

pub use native::helper_table;
use native::Env;
pub use read::{ValueRef, ValueView};
use tsl_bytecode::{ConvOp, ExtOp, Op, PrimKind, Program, Reg, TypeTest, NO_REG};
use tsl_mir::{ClassKind, ElemKind};
use tsl_runtime::{
    array_get, array_get_u32_unchecked, array_get_u64_unchecked, array_get_u8_unchecked,
    array_get_unchecked, array_len, array_pop, array_set, array_set_u32_unchecked,
    array_set_u64_unchecked, array_set_u8_unchecked, aux_of, is_nullish,
    native::{NativeCode, VmCtx},
    num, read_ref_field, str_cmp, str_eq, str_len, str_ref,
    string::push_all_units,
    type_id_of, write_ref_field, ElemLayout, ErrorKind, GcConfig, Heap, Raw, RuntimeError,
    StrBuilder, ValueKind,
};

/// Maximum number of nested TypeScript calls.
pub const MAX_CALL_DEPTH: usize = 100_000;

/// Values of any type the host makes available to its functions, one per
/// type ([`HostCx::data`]).
pub type HostData = std::collections::HashMap<std::any::TypeId, Box<dyn std::any::Any>>;

/// Live object count and byte footprint for one human-readable heap type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeapTypeStats {
    pub name: String,
    pub count: u64,
    pub bytes: usize,
}

/// Objects pinned by the host (`Root` handles): GC roots until unpinned.
#[derive(Debug, Default)]
pub struct Pins {
    slots: Vec<Raw>,
    free: Vec<u32>,
}

impl Pins {
    /// Pins `raw` (a reference); returns its slot.
    pub fn pin(&mut self, raw: Raw) -> u32 {
        match self.free.pop() {
            Some(i) => {
                self.slots[i as usize] = raw;
                i
            }
            None => {
                self.slots.push(raw);
                self.slots.len() as u32 - 1
            }
        }
    }

    pub fn get(&self, slot: u32) -> Raw {
        self.slots[slot as usize]
    }

    pub(crate) fn slots(&self) -> &[Raw] {
        &self.slots
    }

    pub fn unpin(&mut self, slot: u32) {
        self.slots[slot as usize] = 0;
        self.free.push(slot);
    }
}

/// Fuel moved into `VmCtx::fuel` at a time.
const FUEL_SLICE: u64 = 10_000;

/// Resource limits of a machine (design doc 6.7). When enabled, loop back
/// edges and function entries decrement `VmCtx::fuel`; when it runs out,
/// [`Limits::tick`] checks for interrupts and limits and refills it.
#[derive(Debug, Default)]
pub struct Limits {
    pub enabled: bool,
    /// Set from any thread to stop execution.
    pub interrupt: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Fuel not yet moved into `VmCtx::fuel` (`None`: unlimited).
    pub reserve: Option<u64>,
    /// Maximum bytes of live heap objects after a collection.
    pub max_heap: Option<usize>,
    heap_exceeded: bool,
}

impl Limits {
    /// Called when `VmCtx::fuel` ran out.
    pub(crate) fn tick(&mut self, ctx: &mut VmCtx) -> Result<(), RuntimeError> {
        use std::sync::atomic::Ordering;
        if self.interrupt.swap(false, Ordering::Relaxed) {
            ctx.fuel = 0;
            return Err(RuntimeError::interrupted("execution was interrupted"));
        }
        if std::mem::take(&mut self.heap_exceeded) {
            ctx.fuel = 0;
            return Err(RuntimeError::interrupted(format!(
                "the heap limit of {} bytes was exceeded",
                self.max_heap.unwrap_or(0)
            )));
        }
        match &mut self.reserve {
            None => ctx.fuel = FUEL_SLICE as i64,
            Some(0) => {
                ctx.fuel = 0;
                return Err(RuntimeError::interrupted("out of fuel"));
            }
            Some(r) => {
                let take = (*r).min(FUEL_SLICE);
                *r -= take;
                ctx.fuel = take as i64;
            }
        }
        Ok(())
    }

    /// After a collection: notes whether live objects exceed the limit
    /// (execution stops at the next check).
    pub(crate) fn after_gc(&mut self, heap: &Heap, ctx: &mut VmCtx) {
        // Publish the write barrier's state to generated code.
        ctx.gc_marking = heap.is_marking() as u32;
        // While marking, garbage is not freed yet.
        if !heap.is_marking()
            && self
                .max_heap
                .is_some_and(|max| heap.stats().bytes_in_use > max)
        {
            self.heap_exceeded = true;
            ctx.fuel = -1;
        }
    }
}

/// The pins of a VM, shared with the `Root` handles.
pub type SharedPins = std::sync::Arc<std::sync::Mutex<Pins>>;

/// What host functions can access while they run.
pub struct HostCx<'a> {
    /// The running VM's context; its `env` is set during the call.
    ctx: *mut VmCtx,
    /// Text of string arguments converted by [`HostCx::str_for_call`].
    texts: Vec<Box<str>>,
    _env: std::marker::PhantomData<&'a mut ()>,
}

impl HostCx<'_> {
    pub(crate) fn new(ctx: *mut VmCtx) -> Self {
        Self {
            ctx,
            texts: Vec::new(),
            _env: std::marker::PhantomData,
        }
    }

    fn env(&mut self) -> &mut Env<'_> {
        // SAFETY: `ctx.env` points to the environment of this call.
        unsafe { native::env(self.ctx) }
    }

    /// The host's value of type `T` (set with `Vm::set_data`).
    pub fn data<T: 'static>(&mut self) -> Option<&mut T> {
        self.env()
            .data
            .get_mut(&std::any::TypeId::of::<T>())
            .and_then(|b| b.downcast_mut())
    }

    /// The VM's heap, for converting values.
    pub fn heap(&mut self) -> &mut Heap {
        self.env().heap
    }

    /// Reads `raw`, an argument of a parameter of type `any` (or of
    /// another reference type), in place.
    pub fn value(&mut self, raw: Raw) -> ValueRef<'_> {
        let env = self.env();
        // SAFETY: arguments are live during the call, and the borrow keeps
        // the heap from changing.
        unsafe { ValueRef::new(env.heap, env.prog, env.first_class, ElemKind::Ref, raw) }
    }

    /// The VM's pins, for keeping objects alive after the call.
    pub fn pins(&mut self) -> SharedPins {
        self.env().pins.clone()
    }

    /// Calls a TypeScript function value (`closure`) with raw arguments
    /// from inside a host function. An error thrown by the function is
    /// returned.
    pub fn call(&mut self, closure: Raw, args: &[Raw]) -> Result<Raw, RuntimeError> {
        let mut all = Vec::with_capacity(args.len() + 1);
        all.push(closure);
        all.extend_from_slice(args);
        // SAFETY: `closure` is a live closure object; the context belongs
        // to the running VM.
        unsafe {
            let callee = aux_of(closure);
            let r = native::call_func(self.ctx, callee, &all);
            let c = &mut *self.ctx;
            let code = std::mem::take(&mut c.pending);
            c.trace_len = 0;
            let e = native::env(self.ctx);
            match code {
                0 => Ok(r),
                tsl_runtime::native::pending::THROWN => {
                    let info = e.prog.errors.as_ref().expect("error classes");
                    Err(error_of_object(info, e.thrown))
                }
                tsl_runtime::native::pending::ERROR | tsl_runtime::native::pending::INTERRUPTED => {
                    Err(e.error.take().expect("a recorded error"))
                }
                code => Err(tsl_runtime::native::pending_error(code)),
            }
        }
    }

    /// Reads a `string` argument (unpaired surrogates become U+FFFD).
    pub fn str(&self, raw: Raw) -> std::borrow::Cow<'_, str> {
        // SAFETY: string registers always hold references created by this
        // VM's heap, which outlives `self`.
        unsafe { str_ref(raw) }
    }

    /// Reads a `string` argument as text that stays valid until the host
    /// function returns (for the native module interface, which borrows
    /// text): converted text is kept by the call.
    pub fn str_for_call(&mut self, raw: Raw) -> *const str {
        // SAFETY: as for `str`.
        match unsafe { str_ref(raw) } {
            std::borrow::Cow::Borrowed(s) => s,
            std::borrow::Cow::Owned(s) => {
                let text = s.into_boxed_str();
                // The text of a box does not move when the box does.
                let p: *const str = &*text;
                self.texts.push(text);
                p
            }
        }
    }

    /// Creates a `string` to return to TypeScript.
    pub fn alloc_str(&mut self, text: impl AsRef<str>) -> Raw {
        self.heap().alloc_str(text)
    }
}

/// A function provided by the Rust host. Arguments and the result are raw
/// values whose meaning follows the declared signature.
/// Host functions may run again while they run (when TypeScript code they
/// call calls them), so they are `Fn`; keep state in host data or cells.
pub type HostFn = Box<dyn Fn(&mut HostCx<'_>, &[Raw]) -> Result<Raw, RuntimeError>>;

struct Frame {
    func: u32,
    pc: usize,
    base: usize,
    ret_dst: Reg,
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

/// One program loaded into an interpreter.
pub struct Machine {
    prog: std::sync::Arc<Program>,
    heap: Heap,
    globals: Vec<Raw>,
    /// Indices of globals that hold references.
    ptr_globals: Vec<u32>,
    /// The program's string constants (permanent GC roots).
    strings: Vec<Raw>,
    hosts: Vec<HostFn>,
    regs: Vec<Raw>,
    gc_stress: bool,
    /// GC type of each class.
    class_types: Vec<tsl_runtime::GcTypeId>,
    /// GC type id of the first class; class `i` has id `first_class + i`.
    first_class: u32,
    /// GC type of each closure function's closure objects.
    closure_types: Vec<Option<tsl_runtime::GcTypeId>>,
    /// Flat `u32` GC type id per function (0 if not a closure), pointed to by
    /// `VmCtx::closure_types` for inline closure allocation.
    _closure_type_ids: Box<[u32]>,
    /// GC type ids of closures: `first_closure..end_closure`.
    closure_range: (u32, u32),
    /// Natively compiled functions, if any.
    native: Option<NativeCode>,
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
    pins: SharedPins,
    limits: Limits,
}

/// How a run ends abnormally.
pub(crate) enum Unwind {
    /// A runtime error (when the program has no error classes).
    Error(RuntimeError),
    /// An uncaught TypeScript error object.
    Thrown(Raw),
}

/// The interpreter frames of one run (a segment of the call stack) and the
/// segments below it, which are suspended in native code.
pub(crate) struct Outer<'a> {
    pub regs: &'a [Raw],
    pub frames: &'a [Frame],
    /// The current function, register base, and pc, if any.
    pub cur: Option<(u32, usize, usize)>,
    /// `VmCtx::fstack_top` when this segment called native code.
    pub fbase: u32,
    /// `VmCtx::fstack_top` when native code entered this segment (none for
    /// the bottom segment).
    pub entered_at: Option<u32>,
    pub parent: Option<&'a Outer<'a>>,
}

/// Everything one run of the interpreter works with.
pub(crate) struct State<'a> {
    pub prog: &'a Program,
    pub heap: &'a mut Heap,
    pub globals: &'a mut [Raw],
    pub ptr_globals: &'a [u32],
    pub strings: &'a [Raw],
    pub hosts: &'a [HostFn],
    pub data: &'a mut HostData,
    pub pins: &'a SharedPins,
    pub limits: &'a mut Limits,
    pub regs: &'a mut Vec<Raw>,
    pub gc_stress: bool,
    pub class_types: &'a [tsl_runtime::GcTypeId],
    pub first_class: u32,
    pub closure_types: &'a [Option<tsl_runtime::GcTypeId>],
    pub closure_range: (u32, u32),
    pub native: &'a Option<NativeCode>,
    pub ctx: *mut VmCtx,
    /// The segments below this run, when native code called it.
    pub outer: Option<&'a Outer<'a>>,
    pub entered_at: Option<u32>,
}

const TRACE_CAP: usize = 64;

/// Entries of the native frame stack.
const FSTACK_CAP: usize = 1 << 16;

/// Capacity of the native segment stack (`VmCtx::segs`).
const SEGS_CAP: usize = 1 << 16;

/// How much native stack compiled code may use below the point where it
/// is entered, when the size of the stack is unknown.
const NATIVE_STACK_BUDGET: usize = 512 << 10;

/// Stack space left for runtime helpers (and the host functions they call)
/// below the lowest point native code may reach.
pub(crate) const RED_ZONE: usize = 128 << 10;

/// Stack a nested interpreter run may use itself before the native code it
/// calls checks the limit (the frame of `run` is large in unoptimized
/// builds; without this, native code entered from a run that started with
/// little stack left found itself below the limit at once).
pub(crate) const RUN_FRAME: usize = 256 << 10;

/// Size of the stack segments allocated when native code calls the
/// interpreter with little stack left.
pub(crate) const STACK_SEGMENT: usize = 4 << 20;

/// Maximum number of nested interpreter runs started by native code.
pub(crate) const MAX_REENTRIES: u32 = 10_000;

/// The lowest stack address native code may use on the current stack (or
/// stack segment).
pub(crate) fn native_stack_limit() -> usize {
    let marker = 0u8;
    let sp = std::ptr::addr_of!(marker) as usize;
    match stacker::remaining_stack() {
        Some(left) => (sp - left.min(sp)).saturating_add(RED_ZONE),
        None => sp.saturating_sub(NATIVE_STACK_BUDGET),
    }
}

/// Calls native code for `func` if it has any. The stack of a returned
/// error lists the native frames (innermost first).
fn call_native(
    native: &Option<NativeCode>,
    ctx: *mut VmCtx,
    env: &mut Env<'_>,
    globals: &mut [Raw],
    func: u32,
    args: &[Raw],
) -> Option<Result<Raw, Unwind>> {
    let entry = native.as_ref()?.entry(func)?;
    Some(call_entry(entry, ctx, env, globals, args))
}

/// Calls the native code `entry`; see [`call_native`].
fn call_entry(
    entry: tsl_runtime::native::NativeFn,
    ctx: *mut VmCtx,
    env: &mut Env<'_>,
    globals: &mut [Raw],
    args: &[Raw],
) -> Result<Raw, Unwind> {
    // SAFETY: `ctx` is the machine's context; no native code runs above
    // this point while it is borrowed.
    let c = unsafe { &mut *ctx };
    let saved = (c.env, c.globals, c.stack_limit, c.trace_len);
    c.globals = globals.as_mut_ptr();
    c.env = env.as_ptr();
    if saved.0.is_null() {
        // The outermost entry sets the native stack limit; nested runs of
        // the interpreter set it for their stack segment.
        c.stack_limit = native_stack_limit();
    }
    c.trace_len = 0;
    c.pending = 0;
    // SAFETY: the entry was compiled for this program; `args` holds the
    // function's parameters as raw values; the context is set up.
    let r = unsafe {
        if native::enter_segment(ctx) {
            let r = entry(ctx, args.as_ptr());
            native::leave_segment(ctx);
            r
        } else {
            (*ctx).pending = tsl_runtime::native::pending::STACK_OVERFLOW;
            0
        }
    };
    // SAFETY: as above.
    let c = unsafe { &mut *ctx };
    let code = std::mem::take(&mut c.pending);
    let result = match code {
        0 => Ok(r),
        tsl_runtime::native::pending::THROWN => Err(Unwind::Thrown(env.thrown)),
        _ => {
            let mut err = if code == tsl_runtime::native::pending::ERROR
                || code == tsl_runtime::native::pending::INTERRUPTED
            {
                env.error.take().expect("a recorded error")
            } else {
                tsl_runtime::native::pending_error(code)
            };
            // SAFETY: native frames recorded `trace_len` entries.
            let trace = unsafe { std::slice::from_raw_parts(c.trace, c.trace_len as usize) };
            err.stack = trace
                .iter()
                .flat_map(|&entry| {
                    let (f, loc) = tsl_runtime::native::unpack_frame(entry);
                    env.prog.frames(f, tsl_bytecode::SourceLoc::unpack(loc))
                })
                .collect();
            Err(Unwind::Error(err))
        }
    };
    (c.env, c.globals, c.stack_limit, c.trace_len) = saved;
    result
}

/// Appends the formatted frames (`func (file:line)`) below a run (innermost
/// first): native frames recorded on the frame stack and the interpreter
/// segments.
fn outer_names(
    prog: &Program,
    ctx: *const VmCtx,
    entered_at: Option<u32>,
    outer: Option<&Outer<'_>>,
    out: &mut Vec<String>,
) {
    let (mut at, mut seg) = (entered_at, outer);
    while let (Some(end), Some(s)) = (at, seg) {
        // SAFETY: the frame stack holds `end` valid entries.
        let fstack = unsafe { std::slice::from_raw_parts((*ctx).fstack, end as usize) };
        for &entry in fstack[s.fbase as usize..].iter().rev() {
            let (f, loc) = tsl_runtime::native::unpack_frame(entry);
            prog.push_frames(f, tsl_bytecode::SourceLoc::unpack(loc), out);
        }
        if let Some((c, _, pc)) = s.cur {
            let loc = prog.funcs[c as usize].loc_at(pc.saturating_sub(1) as u32);
            prog.push_frames(c, loc, out);
        }
        for f in s.frames.iter().rev() {
            let loc = prog.funcs[f.func as usize].loc_at(f.pc.saturating_sub(1) as u32);
            prog.push_frames(f.func, loc, out);
        }
        at = s.entered_at;
        seg = s.parent;
    }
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
        Self {
            prog,
            heap,
            globals,
            ptr_globals,
            strings,
            hosts,
            regs: Vec::new(),
            gc_stress: options.gc_stress,
            closure_range: {
                let ids: Vec<u32> = closure_types.iter().flatten().map(|t| t.0).collect();
                match (ids.iter().min(), ids.iter().max()) {
                    (Some(&a), Some(&b)) => (a, b + 1),
                    _ => (0, 0),
                }
            },
            class_types,
            first_class,
            closure_types,
            _closure_type_ids: closure_type_ids,
            native,
            _dispatch: (dispatch.0, dispatch.1),
            ctx,
            trace: Box::new([0; TRACE_CAP]),
            fstack: vec![0; FSTACK_CAP].into_boxed_slice(),
            segs: vec![0; SEGS_CAP].into_boxed_slice(),
            data: HostData::new(),
            pins: SharedPins::default(),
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
        self.native.as_ref().map(|n| n.compiled()).unwrap_or(0)
    }

    /// Names of the natively compiled functions and of the interpreted
    /// ones.
    pub fn function_tiers(&self) -> (Vec<&str>, Vec<&str>) {
        let native = |i: usize| {
            self.native
                .as_ref()
                .is_some_and(|n| n.is_compiled(i as u32))
        };
        let (n, i): (Vec<_>, Vec<_>) = self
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
        self.pins.clone()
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
        for (fi, tid) in self.closure_types.iter().enumerate() {
            if let Some(tid) = tid {
                closure_names.insert(tid.0, format!("Closure({})", self.prog.funcs[fi].name));
            }
        }
        let n_classes = self.prog.classes.len() as u32;
        self.heap
            .dump_by_type()
            .into_iter()
            .map(|u| {
                let name = if let Some(s) = self.heap.builtin_type_name(u.type_id) {
                    s.to_string()
                } else if u.type_id.0 >= self.first_class
                    && u.type_id.0 - self.first_class < n_classes
                {
                    let idx = (u.type_id.0 - self.first_class) as usize;
                    self.prog.classes[idx].name.clone()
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
        let globals = &self.globals;
        let ptr_globals = &self.ptr_globals;
        let strings = &self.strings;
        let pins = self.pins.lock().expect("pins lock");
        self.heap.collect(|m| {
            for &g in ptr_globals {
                // SAFETY: marked values are live objects or below
                // `MIN_ADDRESS`.
                unsafe { m.mark(globals[g as usize]) };
            }
            for &s in strings {
                // SAFETY: marked values are live objects or below
                // `MIN_ADDRESS`.
                unsafe { m.mark(s) };
            }
            for &r in pins.slots.iter() {
                // SAFETY: marked values are live objects or below
                // `MIN_ADDRESS`.
                unsafe { m.mark(r) };
            }
        });
    }

    pub fn program(&self) -> &Program {
        &self.prog
    }

    pub fn heap(&mut self) -> &mut Heap {
        &mut self.heap
    }

    /// Runs the module's top-level code.
    pub fn run_init(&mut self) -> Result<(), RuntimeError> {
        let init = self.prog.init;
        self.call(init, &[]).map(|_| ())
    }

    /// Calls function `func` with raw arguments.
    pub fn call(&mut self, func: u32, args: &[Raw]) -> Result<Option<Raw>, RuntimeError> {
        let f = &self.prog.funcs[func as usize];
        assert_eq!(f.n_params as usize, args.len(), "argument count");
        let has_ret = f.ret.is_some();
        // The host cannot be called back from TypeScript, so no native or
        // interpreted frames are live here.
        let c = &mut self.ctx;
        c.strings = self.strings.as_ptr();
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
        let ctx: *mut VmCtx = &mut self.ctx;
        let is_native = self
            .native
            .as_ref()
            .is_some_and(|n| n.entry_tiered(func).is_some());
        let result = if is_native {
            let mut env = Env {
                prog: &self.prog,
                heap: &mut self.heap,
                ptr_globals: &self.ptr_globals,
                strings: &self.strings,
                hosts: &self.hosts,
                data: &mut self.data,
                pins: &self.pins,
                limits: &mut self.limits,
                seg: Outer {
                    regs: &[],
                    frames: &[],
                    cur: None,
                    fbase: 0,
                    entered_at: None,
                    parent: None,
                },
                class_types: &self.class_types,
                first_class: self.first_class,
                closure_types: &self.closure_types,
                closure_range: self.closure_range,
                native: &self.native,
                gc_stress: self.gc_stress,
                error: None,
                thrown: 0,
            };
            call_native(&self.native, ctx, &mut env, &mut self.globals, func, args)
                .expect("native entry")
                .map(|v| has_ret.then_some(v))
        } else {
            run(
                State {
                    prog: &self.prog,
                    heap: &mut self.heap,
                    globals: &mut self.globals,
                    ptr_globals: &self.ptr_globals,
                    strings: &self.strings,
                    hosts: &self.hosts,
                    data: &mut self.data,
                    pins: &self.pins,
                    limits: &mut self.limits,
                    regs: &mut self.regs,
                    gc_stress: self.gc_stress,
                    class_types: &self.class_types,
                    first_class: self.first_class,
                    closure_types: &self.closure_types,
                    closure_range: self.closure_range,
                    native: &self.native,
                    ctx,
                    outer: None,
                    entered_at: None,
                },
                func,
                args,
            )
        };
        result.map_err(|u| match u {
            Unwind::Error(e) => e,
            Unwind::Thrown(exc) => {
                error_of_object(self.prog.errors.as_ref().expect("error classes"), exc)
            }
        })
    }
}

/// Runs function `entry` in the interpreter.
pub(crate) fn run(st: State<'_>, entry: u32, args: &[Raw]) -> Result<Option<Raw>, Unwind> {
    let State {
        prog,
        heap,
        globals,
        ptr_globals,
        strings,
        hosts,
        data,
        pins,
        limits,
        regs,
        gc_stress,
        class_types,
        first_class,
        closure_types,
        closure_range,
        native,
        ctx,
        outer,
        entered_at,
    } = st;
    let n_classes = prog.classes.len() as u32;
    let has_native = native.is_some();
    let mut frames: Vec<Frame> = Vec::new();
    let mut cur = entry;
    let mut func = &prog.funcs[cur as usize];
    let mut code = func.code.as_slice();
    let mut base = 0usize;
    if regs.len() < func.n_regs as usize {
        regs.resize(func.n_regs as usize, 0);
    }
    regs[..args.len()].copy_from_slice(args);
    if !func.ptr_regs.is_empty() {
        clear_ptr_regs(func, regs, base);
    }
    let mut pc = 0usize;

    macro_rules! r {
        ($x:expr) => {{
            let __idx = base + $x as usize;
            debug_assert!(__idx < regs.len());
            // SAFETY: `regs.len() >= base + func.n_regs` and every bytecode
            // register index is `< func.n_regs`.
            #[allow(unused_unsafe)]
            unsafe {
                *regs.get_unchecked(__idx)
            }
        }};
    }
    macro_rules! set {
        ($d:expr, $v:expr) => {{
            let __v: Raw = $v;
            let __idx = base + $d as usize;
            debug_assert!(__idx < regs.len());
            // SAFETY: as above.
            #[allow(unused_unsafe)]
            unsafe {
                *regs.get_unchecked_mut(__idx) = __v
            };
        }};
    }
    macro_rules! i32_ {
        ($x:expr) => {
            r!($x) as u32 as i32
        };
    }
    macro_rules! i64_ {
        ($x:expr) => {
            r!($x) as i64
        };
    }
    macro_rules! f64_ {
        ($x:expr) => {
            f64::from_bits(r!($x))
        };
    }
    macro_rules! f32_ {
        ($x:expr) => {
            f32::from_bits(r!($x) as u32)
        };
    }
    macro_rules! set_i32 {
        ($d:expr, $v:expr) => {
            set!($d, ($v) as u32 as u64)
        };
    }
    macro_rules! set_i64 {
        ($d:expr, $v:expr) => {
            set!($d, ($v) as u64)
        };
    }
    macro_rules! set_f64 {
        ($d:expr, $v:expr) => {
            set!($d, ($v).to_bits())
        };
    }
    macro_rules! set_f32 {
        ($d:expr, $v:expr) => {
            set!($d, ($v).to_bits() as u64)
        };
    }
    macro_rules! set_bool {
        ($d:expr, $v:expr) => {
            set!($d, ($v) as u64)
        };
    }
    // A safepoint after an allocating instruction: every live reference is
    // in a register of a frame, a global or the constant table.
    macro_rules! safepoint {
        () => {
            if gc_stress || heap.should_collect() {
                run_safepoint(
                    prog,
                    heap,
                    globals,
                    ptr_globals,
                    strings,
                    pins,
                    limits,
                    &regs[..],
                    &frames,
                    (cur, base, pc),
                    entered_at,
                    outer,
                    native,
                    ctx,
                    gc_stress,
                );
            }
        };
    }
    // Pushes a frame for `callee_id`, copying arguments from the pool.
    macro_rules! enter {
        ($d:expr, $callee_id:expr, $args:expr) => {{
            tick!();
            let callee_id: u32 = $callee_id;
            // SAFETY: bytecode only emits valid function indices.
            let callee = unsafe { prog.funcs.get_unchecked(callee_id as usize) };
            let new_base = base + func.n_regs as usize;
            let needed = new_base + callee.n_regs as usize;
            if regs.len() < needed {
                regs.resize(needed.max(regs.len() * 2), 0);
            }
            let args_off = $args as usize;
            let n_params = callee.n_params as usize;
            let pool = &func.arg_pool;
            for i in 0..n_params {
                // SAFETY: `args_off + i < pool.len()` and `needed <= regs.len()`.
                unsafe {
                    let src = *pool.get_unchecked(args_off + i);
                    let val = *regs.get_unchecked(base + src as usize);
                    *regs.get_unchecked_mut(new_base + i) = val;
                }
            }
            if frames.len() >= MAX_CALL_DEPTH {
                fail!(RuntimeError::range("maximum call stack size exceeded"));
            }
            frames.push(Frame {
                func: cur,
                pc,
                base,
                ret_dst: $d,
            });
            cur = callee_id;
            func = callee;
            code = callee.code.as_slice();
            base = new_base;
            pc = 0;
            if !func.ptr_regs.is_empty() {
                clear_ptr_regs(func, regs, base);
            }
        }};
    }
    // Throws an error object: fills in its stack trace if empty, then
    // continues at the innermost handler, unwinding frames as needed.
    macro_rules! throw_value {
        ($exc:expr) => {{
            let exc: Raw = $exc;
            if let Some(info) = prog.errors.as_ref().filter(|i| !has_stack(i, exc)) {
                let mut names = prog.frames(
                    cur,
                    prog.funcs[cur as usize].loc_at(pc.saturating_sub(1) as u32),
                );
                names.extend(frames.iter().rev().flat_map(|f| {
                    prog.frames(
                        f.func,
                        prog.funcs[f.func as usize].loc_at(f.pc.saturating_sub(1) as u32),
                    )
                }));
                outer_names(prog, ctx, entered_at, outer, &mut names);
                fill_stack(heap, info, exc, &names);
            }
            loop {
                let at = pc.wrapping_sub(1) as u32;
                if let Some(h) = func.handlers.iter().find(|h| at >= h.start && at < h.end) {
                    regs[base + h.reg as usize] = exc;
                    pc = h.target as usize;
                    break;
                }
                match frames.pop() {
                    Some(f) => {
                        cur = f.func;
                        func = &prog.funcs[cur as usize];
                        code = func.code.as_slice();
                        pc = f.pc;
                        base = f.base;
                    }
                    None => return Err(Unwind::Thrown(exc)),
                }
            }
            continue;
        }};
    }
    // A runtime error: thrown as a TypeScript error object when the error
    // classes exist, otherwise returned to the host directly.
    macro_rules! fail {
        ($e:expr) => {{
            let mut err: RuntimeError = $e;
            match &prog.errors {
                Some(info) if !err.is_uncatchable() => {
                    let exc = make_error(heap, prog, class_types, info, &err);
                    throw_value!(exc)
                }
                _ => {
                    // Without error classes, and for interrupts (which
                    // handlers do not catch): back to the host.
                    prog.push_frames(
                        cur,
                        prog.funcs[cur as usize].loc_at(pc.saturating_sub(1) as u32), &mut err.stack);
                    for f in frames.iter().rev() {
                        prog.push_frames(
                            f.func,
                            prog.funcs[f.func as usize].loc_at(f.pc.saturating_sub(1) as u32), &mut err.stack);
                    }
                    outer_names(prog, ctx, entered_at, outer, &mut err.stack);
                    return Err(Unwind::Error(err));
                }
            }
        }};
    }
    // Uses one unit of fuel when limits are enabled; checks interrupts and
    // limits when the slice runs out.
    macro_rules! tick {
        () => {
            if limits.enabled {
                // SAFETY: `ctx` is the machine's context.
                let c = unsafe { &mut *ctx };
                c.fuel -= 1;
                if c.fuel < 0 {
                    if let Err(e) = limits.tick(c) {
                        fail!(e);
                    }
                }
            }
        };
    }
    // How many jumps back there are between two looks at whether a loop
    // should go on in native code (`round!`).
    let slice = native.as_ref().map_or(u32::MAX, |n| n.slice());
    let mut rounds = slice;
    // After a jump back: from time to time, whether the loop should go on in
    // native code.
    macro_rules! round {
        () => {
            rounds -= 1;
            if rounds == 0 {
                break;
            }
        };
    }
    macro_rules! jmp_rel {
        ($rel:expr) => {{
            let __rel: i16 = $rel;
            if __rel < 0 {
                tick!();
            }
            pc = pc.wrapping_add_signed(__rel as isize);
            if __rel < 0 {
                round!();
            }
        }};
    }
    // Calls `callee`: natively compiled functions run directly (their
    // errors are raised here), others get a new interpreter frame.
    macro_rules! invoke {
        ($d:expr, $callee:expr, $args:expr) => {{
            let d: Reg = $d;
            let callee_id: u32 = $callee;
            let args: u32 = $args;
            if !has_native {
                enter!(d, callee_id, args)
            } else {
                let n = prog.funcs[callee_id as usize].n_params as usize;
                // Compiles the callee on its first call (when lazy).
                let compiled = native.as_ref().and_then(|c| c.entry_tiered(callee_id));
                if let Some(entry) = compiled.filter(|_| n <= 16) {
                    let mut argv = [0 as Raw; 16];
                    for (i, slot) in argv.iter_mut().enumerate().take(n) {
                        *slot = regs[base + func.arg_pool[args as usize + i] as usize];
                    }
                    match invoke_native_slow(
                        prog,
                        heap,
                        globals,
                        ptr_globals,
                        strings,
                        hosts,
                        data,
                        pins,
                        limits,
                        &regs[..],
                        &frames,
                        Some((cur, base, pc)),
                        entered_at,
                        outer,
                        class_types,
                        first_class,
                        closure_types,
                        closure_range,
                        native,
                        ctx,
                        gc_stress,
                        entry,
                        &argv[..n],
                    ) {
                        Ok(v) => {
                            if d != NO_REG {
                                set!(d, v);
                            }
                        }
                        Err(Unwind::Thrown(exc)) => throw_value!(exc),
                        Err(Unwind::Error(err)) => return Err(Unwind::Error(err)),
                    }
                } else {
                    enter!(d, callee_id, args)
                }
            }
        }};
    }

    // The value of `$call`, a call of a function of `native` that may run
    // TypeScript code and leaves errors pending (with the environment such
    // functions need); a pending error is thrown.
    macro_rules! in_native {
        ($call:expr) => {{
            // SAFETY: `ctx` is the machine's context.
            let fbase = unsafe { (*ctx).fstack_top };
            let mut env = Env {
                prog,
                heap: &mut *heap,
                ptr_globals,
                strings,
                hosts,
                data: &mut *data,
                pins,
                limits: &mut *limits,
                seg: Outer {
                    regs: &regs[..],
                    frames: &frames,
                    cur: Some((cur, base, pc)),
                    fbase,
                    entered_at,
                    parent: outer,
                },
                class_types,
                first_class,
                closure_types,
                closure_range,
                native,
                gc_stress,
                error: None,
                thrown: 0,
            };
            let r = in_env(ctx, &mut env, globals, || {
                // SAFETY: the environment is set for this call.
                #[allow(unused_unsafe)]
                unsafe {
                    $call
                }
            });
            // SAFETY: as above.
            let c = unsafe { &mut *ctx };
            let code_p = std::mem::take(&mut c.pending);
            c.trace_len = 0;
            let (thrown, error) = (env.thrown, env.error.take());
            match code_p {
                0 => r,
                tsl_runtime::native::pending::THROWN => throw_value!(thrown),
                tsl_runtime::native::pending::ERROR | tsl_runtime::native::pending::INTERRUPTED => {
                    fail!(error.expect("a recorded error"))
                }
                code_p => fail!(tsl_runtime::native::pending_error(code_p)),
            }
        }};
    }

    // The object of an array or field instruction (`Op::checks_null`):
    // `undefined` / `null` fails as the null check fused into it would.
    macro_rules! obj {
        ($o:expr) => {{
            let __v = r!($o);
            if is_nullish(__v) {
                fail!(fused_null_error(
                    prog,
                    func,
                    (pc - 1) as u32,
                    __v,
                    &regs[base..]
                ));
            }
            __v
        }};
    }

    // (The inner loop ends only at a jump back: `round!`.)
    loop {
        if rounds == 0 {
            rounds = slice;
            let at = native.as_ref().and_then(|n| {
                let l = func
                    .loops
                    .binary_search_by_key(&(pc as u32), |l| l.pc)
                    .ok()?;
                let l = &func.loops[l];
                let entry =
                    n.entry_at(cur, slice, l.block, || l.live.iter().map(|v| v.0).collect())?;
                Some((entry, l))
            });
            if let Some((entry, l)) = at {
                let args: Vec<Raw> = l.live.iter().map(|v| r!(v.1)).collect();
                // The native code takes the place of the frame: what it returns
                // or throws goes to the caller.
                let done = invoke_native_slow(
                    prog,
                    heap,
                    globals,
                    ptr_globals,
                    strings,
                    hosts,
                    data,
                    pins,
                    limits,
                    &regs[..],
                    &frames,
                    None,
                    entered_at,
                    outer,
                    class_types,
                    first_class,
                    closure_types,
                    closure_range,
                    native,
                    ctx,
                    gc_stress,
                    entry,
                    &args,
                );
                let returns = func.ret.is_some();
                let done = match done {
                    Ok(v) => Ok(v),
                    Err(Unwind::Thrown(exc)) => Err(exc),
                    Err(e) => return Err(e),
                };
                let Some(f) = frames.pop() else {
                    return match done {
                        Ok(v) => Ok(returns.then_some(v)),
                        Err(exc) => Err(Unwind::Thrown(exc)),
                    };
                };
                cur = f.func;
                func = &prog.funcs[cur as usize];
                code = func.code.as_slice();
                pc = f.pc;
                base = f.base;
                match done {
                    Ok(v) if returns && f.ret_dst != NO_REG => set!(f.ret_dst, v),
                    Ok(_) => {}
                    Err(exc) => throw_value!(exc),
                }
            }
        }
        loop {
            debug_assert!(pc < code.len());
            // SAFETY: bytecode always terminates with
            // Ret/RetVoid/Throw/Unreachable and all jump targets are validated
            // at codegen time.
            let op = unsafe { *code.get_unchecked(pc) };
            pc += 1;
            match op {
                Op::ConstI32 { d, v } => set_i32!(d, v),
                Op::ConstK { d, k } => set!(d, unsafe { *prog.consts.get_unchecked(k as usize) }),
                Op::ConstStr { d, s } => set!(d, unsafe { *strings.get_unchecked(s as usize) }),
                Op::Mov { d, s } => set!(d, r!(s)),

                Op::AddI32 { d, a, b } => set_i32!(d, i32_!(a).wrapping_add(i32_!(b))),
                Op::AddI32Imm { d, a, imm } => set_i32!(d, i32_!(a).wrapping_add(imm as i32)),
                Op::SubI32 { d, a, b } => set_i32!(d, i32_!(a).wrapping_sub(i32_!(b))),
                Op::MulI32 { d, a, b } => set_i32!(d, i32_!(a).wrapping_mul(i32_!(b))),
                Op::DivI32 { d, a, b } => {
                    let y = i32_!(b);
                    if y == 0 {
                        fail!(RuntimeError::range("integer division by zero"));
                    }
                    set_i32!(d, i32_!(a).wrapping_div(y));
                }
                Op::RemI32 { d, a, b } => {
                    let y = i32_!(b);
                    if y == 0 {
                        fail!(RuntimeError::range("integer remainder by zero"));
                    }
                    set_i32!(d, i32_!(a).wrapping_rem(y));
                }
                Op::ShlI32 { d, a, b } => set_i32!(d, i32_!(a).wrapping_shl(i32_!(b) as u32)),
                Op::ShrI32 { d, a, b } => set_i32!(d, i32_!(a).wrapping_shr(i32_!(b) as u32)),
                Op::UShrI32 { d, a, b } => {
                    set_i32!(d, (i32_!(a) as u32).wrapping_shr(i32_!(b) as u32) as i32)
                }
                Op::AndI32 { d, a, b } => set_i32!(d, i32_!(a) & i32_!(b)),
                Op::OrI32 { d, a, b } => set_i32!(d, i32_!(a) | i32_!(b)),
                Op::XorI32 { d, a, b } => set_i32!(d, i32_!(a) ^ i32_!(b)),
                Op::NegI32 { d, s } => set_i32!(d, i32_!(s).wrapping_neg()),
                Op::BitNotI32 { d, s } => set_i32!(d, !i32_!(s)),

                Op::AddI64 { d, a, b } => set_i64!(d, i64_!(a).wrapping_add(i64_!(b))),
                Op::SubI64 { d, a, b } => set_i64!(d, i64_!(a).wrapping_sub(i64_!(b))),
                Op::MulI64 { d, a, b } => set_i64!(d, i64_!(a).wrapping_mul(i64_!(b))),
                Op::DivI64 { d, a, b } => {
                    let y = i64_!(b);
                    if y == 0 {
                        fail!(RuntimeError::range("integer division by zero"));
                    }
                    set_i64!(d, i64_!(a).wrapping_div(y));
                }
                Op::RemI64 { d, a, b } => {
                    let y = i64_!(b);
                    if y == 0 {
                        fail!(RuntimeError::range("integer remainder by zero"));
                    }
                    set_i64!(d, i64_!(a).wrapping_rem(y));
                }
                Op::ShlI64 { d, a, b } => set_i64!(d, i64_!(a).wrapping_shl(i64_!(b) as u32)),
                Op::ShrI64 { d, a, b } => set_i64!(d, i64_!(a).wrapping_shr(i64_!(b) as u32)),
                Op::UShrI64 { d, a, b } => {
                    set_i64!(d, (i64_!(a) as u64).wrapping_shr(i64_!(b) as u32) as i64)
                }
                Op::AndI64 { d, a, b } => set_i64!(d, i64_!(a) & i64_!(b)),
                Op::OrI64 { d, a, b } => set_i64!(d, i64_!(a) | i64_!(b)),
                Op::XorI64 { d, a, b } => set_i64!(d, i64_!(a) ^ i64_!(b)),
                Op::NegI64 { d, s } => set_i64!(d, i64_!(s).wrapping_neg()),
                Op::BitNotI64 { d, s } => set_i64!(d, !i64_!(s)),

                Op::AddF64 { d, a, b } => set_f64!(d, f64_!(a) + f64_!(b)),
                Op::Math { d, op, a, b } => set_f64!(d, tsl_mir::eval_math(op, f64_!(a), f64_!(b))),
                Op::SubF64 { d, a, b } => set_f64!(d, f64_!(a) - f64_!(b)),
                Op::MulF64 { d, a, b } => set_f64!(d, f64_!(a) * f64_!(b)),
                Op::DivF64 { d, a, b } => set_f64!(d, f64_!(a) / f64_!(b)),
                Op::RemF64 { d, a, b } => set_f64!(d, f64_!(a) % f64_!(b)),
                Op::PowF64 { d, a, b } => set_f64!(d, num::js_pow(f64_!(a), f64_!(b))),
                Op::NegF64 { d, s } => set_f64!(d, -f64_!(s)),

                Op::AddF32 { d, a, b } => set_f32!(d, f32_!(a) + f32_!(b)),
                Op::SubF32 { d, a, b } => set_f32!(d, f32_!(a) - f32_!(b)),
                Op::MulF32 { d, a, b } => set_f32!(d, f32_!(a) * f32_!(b)),
                Op::DivF32 { d, a, b } => set_f32!(d, f32_!(a) / f32_!(b)),
                Op::RemF32 { d, a, b } => set_f32!(d, f32_!(a) % f32_!(b)),
                Op::PowF32 { d, a, b } => {
                    set_f32!(d, num::js_pow(f32_!(a) as f64, f32_!(b) as f64) as f32)
                }
                Op::NegF32 { d, s } => set_f32!(d, -f32_!(s)),

                // (A boolean is true when its low bit is set: `undefined` and
                // `null` in a boolean slot are even.)
                Op::NotBool { d, s } => set_bool!(d, r!(s) & 1 == 0),

                Op::EqI32 { d, a, b } => set_bool!(d, i32_!(a) == i32_!(b)),
                Op::NeI32 { d, a, b } => set_bool!(d, i32_!(a) != i32_!(b)),
                Op::LtI32 { d, a, b } => set_bool!(d, i32_!(a) < i32_!(b)),
                Op::LeI32 { d, a, b } => set_bool!(d, i32_!(a) <= i32_!(b)),
                Op::EqI64 { d, a, b } => set_bool!(d, i64_!(a) == i64_!(b)),
                Op::NeI64 { d, a, b } => set_bool!(d, i64_!(a) != i64_!(b)),
                Op::LtI64 { d, a, b } => set_bool!(d, i64_!(a) < i64_!(b)),
                Op::LeI64 { d, a, b } => set_bool!(d, i64_!(a) <= i64_!(b)),
                Op::EqF64 { d, a, b } => set_bool!(d, num::f64_eq(f64_!(a), f64_!(b))),
                Op::NeF64 { d, a, b } => set_bool!(d, !num::f64_eq(f64_!(a), f64_!(b))),
                Op::LtF64 { d, a, b } => set_bool!(d, f64_!(a) < f64_!(b)),
                Op::LeF64 { d, a, b } => set_bool!(d, f64_!(a) <= f64_!(b)),
                Op::EqF32 { d, a, b } => set_bool!(d, f32_!(a) == f32_!(b)),
                Op::NeF32 { d, a, b } => set_bool!(d, f32_!(a) != f32_!(b)),
                Op::LtF32 { d, a, b } => set_bool!(d, f32_!(a) < f32_!(b)),
                Op::LeF32 { d, a, b } => set_bool!(d, f32_!(a) <= f32_!(b)),
                // SAFETY (string operations): string registers hold live
                // strings of `heap`.
                Op::EqStr { d, a, b } => set_bool!(d, unsafe { str_eq(r!(a), r!(b)) }),
                Op::NeStr { d, a, b } => set_bool!(d, !unsafe { str_eq(r!(a), r!(b)) }),
                Op::LtStr { d, a, b } => set_bool!(d, unsafe { str_cmp(r!(a), r!(b)) }.is_lt()),
                Op::LeStr { d, a, b } => set_bool!(d, unsafe { str_cmp(r!(a), r!(b)) }.is_le()),

                Op::Conv { op, d, s } => {
                    let v = r!(s);
                    set!(d, convert(op, v, heap));
                    if matches!(
                        op,
                        ConvOp::BoolToStr
                            | ConvOp::I32ToStr
                            | ConvOp::I64ToStr
                            | ConvOp::F32ToStr
                            | ConvOp::F64ToStr
                            | ConvOp::UnionToStr
                    ) {
                        safepoint!();
                    }
                }
                Op::StrLen { d, s } => set_i32!(d, unsafe { str_len(r!(s)) } as i32),
                Op::StrIndex { d, s, i } => match unsafe { heap.str_index(r!(s), i32_!(i) as f64) }
                {
                    Ok(c) => {
                        set!(d, c);
                        safepoint!();
                    }
                    Err(e) => fail!(e),
                },
                Op::StrCodeUnit { d, s, i } => {
                    set_f64!(d, unsafe { heap.char_code_at(r!(s), f64_!(i)) })
                }
                Op::StrCodePointStr { d, s, i } => {
                    match unsafe { heap.code_point_string(r!(s), i32_!(i)) } {
                        Ok(c) => {
                            set!(d, c);
                            safepoint!();
                        }
                        Err(e) => fail!(e),
                    }
                }
                Op::StrCharLen { d, s, i } => match unsafe { heap.code_point_len(r!(s), i32_!(i)) }
                {
                    Ok(n) => set_i32!(d, n),
                    Err(e) => fail!(e),
                },
                Op::ToIndex { d, s } => {
                    set_i32!(d, tsl_runtime::num::f64_to_index(f64_!(s)));
                }
                // SAFETY (array ops): reference registers hold live objects of
                // `heap`; the type checker guarantees they are arrays.
                Op::ArrLen { d, a } => set_i32!(d, unsafe { array_len(obj!(a)) } as i32),
                Op::ArrGet { d, a, i } => {
                    let index = i32_!(i) as i64;
                    match unsafe { array_get(obj!(a), index) } {
                        Some(v) => set!(d, v),
                        None => match unsafe { missing_elem_of(r!(a)) } {
                            Some(v) => set!(d, v),
                            None => fail!(array_index_error(r!(a), index)),
                        },
                    }
                }
                Op::ArrGetU8Fast { d, a, i } => {
                    set!(d, unsafe {
                        array_get_u8_unchecked(obj!(a), i32_!(i) as u32)
                    });
                }
                Op::ArrGetI32Fast { d, a, i } => {
                    set!(d, unsafe {
                        array_get_u32_unchecked(obj!(a), i32_!(i) as u32)
                    });
                }
                Op::ArrGetF64Fast { d, a, i } => {
                    set!(d, unsafe {
                        array_get_u64_unchecked(obj!(a), i32_!(i) as u32)
                    });
                }
                Op::ArrGetRefFast { d, a, i } => {
                    set!(d, unsafe { array_get_unchecked(obj!(a), i32_!(i) as u32) });
                }
                Op::ArrSet { a, i, v } => {
                    let index = i32_!(i) as i64;
                    let arr = obj!(a);
                    let value = r!(v);
                    if !unsafe { heap.array_set_shaded(arr, index, value) } {
                        match unsafe { heap.array_set_grow(arr, index, value) } {
                            Ok(true) => safepoint!(),
                            Ok(false) => fail!(array_index_error(arr, index)),
                            Err(e) => fail!(e),
                        }
                    }
                }
                Op::ArrSetU8Fast { a, i, v } => {
                    unsafe { array_set_u8_unchecked(obj!(a), i32_!(i) as u32, r!(v)) };
                }
                Op::ArrSetI32Fast { a, i, v } => {
                    unsafe { array_set_u32_unchecked(obj!(a), i32_!(i) as u32, r!(v)) };
                }
                Op::ArrSetF64Fast { a, i, v } => {
                    unsafe { array_set_u64_unchecked(obj!(a), i32_!(i) as u32, r!(v)) };
                }
                Op::BytesGet { d, b, o, kind } => {
                    let (op, little) = tsl_bytecode::bytes_op(kind);
                    let args = [r!(b), r!(o), little as Raw];
                    // SAFETY: the checker gives the arguments their types.
                    match unsafe { tsl_runtime::bytes::bytes_op(op, &args) } {
                        Ok(v) => set!(d, v),
                        Err(e) => fail!(e),
                    }
                }
                Op::BytesSet { b, o, v, kind } => {
                    let (op, little) = tsl_bytecode::bytes_op(kind);
                    let args = [r!(b), r!(o), r!(v), little as Raw];
                    // SAFETY: as above.
                    if let Err(e) = unsafe { tsl_runtime::bytes::bytes_op(op, &args) } {
                        fail!(e);
                    }
                }
                Op::ElemIndex { d, i, len } => {
                    match tsl_runtime::bytes::elem_index(f64::from_bits(r!(i) as u64), i32_!(len)) {
                        Ok(k) => set_i32!(d, k),
                        Err(e) => fail!(e),
                    }
                }
                Op::ElemSlot { d, i, len } => {
                    let k =
                        tsl_runtime::bytes::elem_index(f64::from_bits(r!(i) as u64), i32_!(len));
                    set_i32!(d, k.unwrap_or(-1));
                }
                Op::ArrSetRefFast { a, i, v } => {
                    unsafe { heap.array_set_unchecked_shaded(obj!(a), i32_!(i) as u32, r!(v)) };
                }
                Op::ArrPush { d, a, v } => {
                    let len = match unsafe { heap.array_push(r!(a), r!(v)) } {
                        Ok(len) => len,
                        Err(e) => fail!(e),
                    };
                    if d != NO_REG {
                        set_i32!(d, len as i32);
                    }
                    safepoint!();
                }
                // (An empty array gives `undefined`.)
                Op::ArrPop { d, a } => match unsafe { array_pop(r!(a)) } {
                    Some(v) => set!(d, v),
                    None => match unsafe { missing_elem_of(r!(a)) } {
                        Some(m) => set!(d, m),
                        None => fail!(RuntimeError::nullish()),
                    },
                },
                Op::StrIndexF64 { d, s, i } => match unsafe { heap.str_index(r!(s), f64_!(i)) } {
                    Ok(c) => {
                        set!(d, c);
                        safepoint!();
                    }
                    Err(e) => fail!(e),
                },

                Op::GlobalGet { d, g } => set!(d, unsafe { *globals.get_unchecked(g as usize) }),
                Op::GlobalSet { g, s } => {
                    let v = r!(s);
                    unsafe { *globals.get_unchecked_mut(g as usize) = v };
                }

                Op::Call {
                    d,
                    func: callee_id,
                    args,
                } => invoke!(d, callee_id as u32, args as u32),
                Op::CallVirt { d, slot, args } => {
                    let receiver = r!(unsafe { *func.arg_pool.get_unchecked(args as usize) });
                    // SAFETY: the receiver is a live object of `heap`.
                    let class = unsafe { type_id_of(receiver) } - first_class;
                    let callee = unsafe {
                        *prog
                            .classes
                            .get_unchecked(class as usize)
                            .vtable
                            .get_unchecked(slot as usize)
                    };
                    invoke!(d, callee, args as u32)
                }
                Op::New { d, class } => {
                    let c = unsafe { prog.classes.get_unchecked(class as usize) };
                    let obj = heap.alloc_object(
                        unsafe { *class_types.get_unchecked(class as usize) },
                        c.size,
                    );
                    if !c.init.is_empty() {
                        unsafe { init_fields(obj, &c.init) };
                    }
                    set!(d, obj);
                    safepoint!();
                }
                // SAFETY (field ops): reference registers hold live objects of
                // `heap`, and the compiler only emits offsets inside the
                // object's class layout.
                Op::FGet8 { d, o, off } => set!(d, unsafe { field::<u8>(obj!(o), off) } as Raw),
                Op::FGet32 { d, o, off } => set!(d, unsafe { field::<u32>(obj!(o), off) } as Raw),
                Op::FGet64 { d, o, off } => set!(d, unsafe { field::<u64>(obj!(o), off) }),
                Op::FGetRef { d, o, off } => set!(d, unsafe { read_ref_field(obj!(o), off) }),
                Op::FSet8 { o, off, v } => unsafe { set_field::<u8>(obj!(o), off, r!(v) as u8) },
                Op::FSet32 { o, off, v } => unsafe { set_field::<u32>(obj!(o), off, r!(v) as u32) },
                Op::FSet64 { o, off, v } => unsafe { set_field::<u64>(obj!(o), off, r!(v)) },
                Op::FSetRef { o, off, v } => {
                    let obj = obj!(o);
                    let val = r!(v);
                    // SAFETY: the object and the stored value are live (or
                    // `null` / `undefined`).
                    unsafe { heap.write_barrier(obj, val) };
                    unsafe { write_ref_field(obj, off, val) }
                }
                Op::BoxNew { d, is_ref } => {
                    let b = heap.alloc_box(is_ref);
                    set!(d, b);
                    safepoint!();
                }
                // SAFETY (boxes and closures): reference registers hold live
                // objects of `heap` of the kind the compiler expects.
                Op::BoxGet { d, b } => set!(d, unsafe { field::<u64>(r!(b), 8) }),
                Op::BoxSet { b, v } => unsafe { set_field::<u64>(r!(b), 8, r!(v)) },
                Op::BoxSetRef { b, v } => {
                    let obj = r!(b);
                    let val = r!(v);
                    // SAFETY: as above.
                    unsafe { heap.write_barrier(obj, val) };
                    unsafe { set_field::<u64>(obj, 8, val) }
                }
                Op::CapGet { d, env, idx } => {
                    set!(d, unsafe { field::<u64>(r!(env), 8 + 8 * idx) });
                }
                Op::CapSet { env, idx, v } => {
                    unsafe { set_field::<u64>(r!(env), 8 + 8 * idx, r!(v)) };
                }
                Op::CapSetRef { env, idx, v } => {
                    let obj = r!(env);
                    let val = r!(v);
                    // SAFETY: as above.
                    unsafe { heap.write_barrier(obj, val) };
                    unsafe { set_field::<u64>(obj, 8 + 8 * idx, val) };
                }
                Op::CallClo { d, args } => {
                    let closure = r!(unsafe { *func.arg_pool.get_unchecked(args as usize) });
                    let callee = unsafe { aux_of(closure) };
                    invoke!(d, callee, args)
                }
                Op::BoxPrim { d, s, kind } => {
                    let p = heap.alloc_prim(kind.tag(), r!(s));
                    set!(d, p);
                    safepoint!();
                }
                // SAFETY (union ops): union registers hold 0 or live objects.
                Op::UnboxPrim { d, s, kind } => {
                    set!(d, unsafe { tsl_runtime::unbox_prim(kind.tag(), r!(s)) })
                }
                Op::TypeOf { d, s, prim } => {
                    let tag = match prim {
                        Some(k) => prim_typeof(k, r!(s)),
                        None => typeof_tag(
                            prog,
                            first_class,
                            unsafe { heap.kind_of(r!(s)) },
                            closure_range,
                        ),
                    };
                    let st = heap.alloc_str(tag);
                    set!(d, st);
                    safepoint!();
                }
                Op::ValueEq { d, a, b, equal } => {
                    let eq = unsafe { value_eq(heap, r!(a), r!(b)) };
                    set_bool!(d, eq == equal);
                }
                Op::DynIndex { d, o, i } => {
                    // SAFETY: `any` registers hold 0 or live objects.
                    match unsafe { dynamic::dyn_index(heap, prog, first_class, r!(o), r!(i)) } {
                        Ok(v) => {
                            set!(d, v);
                            safepoint!();
                        }
                        Err(e) => fail!(e),
                    }
                }
                // SAFETY (dictionary ops): the type checker guarantees a live
                // dictionary and a string key.
                Op::DictGet { d, o, k } => {
                    let v = unsafe { dynamic::dict_get(heap, r!(o), r!(k)) };
                    set!(d, v);
                    safepoint!();
                }
                Op::DictSet { o, k, v } => {
                    unsafe { dynamic::dict_set(heap, r!(o), r!(k), r!(v)) };
                    safepoint!();
                }
                Op::DictDelete { d, o, k } => {
                    let key = unsafe { heap.units(r!(k)) };
                    set_bool!(d, unsafe { tsl_runtime::dict_delete(r!(o), key) });
                }
                Op::DictHas { d, o, k } => {
                    let key = unsafe { heap.units(r!(k)) };
                    set_bool!(d, unsafe { tsl_runtime::dict_get(r!(o), key) }.is_some());
                }
                Op::DictKeys { d, o } => {
                    let ks = unsafe { heap.dict_keys(r!(o)) };
                    set!(d, ks);
                    safepoint!();
                }
                Op::NullTest { d, s, test } => {
                    let v = r!(s);
                    set_bool!(
                        d,
                        match test {
                            0 => v == tsl_runtime::UNDEFINED,
                            1 => v == tsl_runtime::NULL,
                            _ => is_nullish(v),
                        }
                    )
                }
                Op::CheckNonNull { s, what, aux } => {
                    let v = r!(s);
                    if is_nullish(v) {
                        // (`aux` is a register only for the index keys.)
                        let index = if what >> 2 == tsl_runtime::null_use::KEY_NAME {
                            0
                        } else {
                            r!(aux)
                        };
                        fail!(null_use_error(prog, v, what, aux, index));
                    }
                }

                Op::Ext { idx } => match unsafe { *func.ext.get_unchecked(idx as usize) } {
                    ExtOp::Intrinsic { d, op, args, n } => {
                        let mut argv = [0 as Raw; tsl_bytecode::MAX_INTRINSIC_ARGS];
                        for (i, slot) in argv.iter_mut().enumerate().take(n as usize) {
                            *slot = r!(func.arg_pool[args as usize + i]);
                        }
                        let console = data
                            .get_mut(&std::any::TypeId::of::<tsl_runtime::Console>())
                            .and_then(|b| b.downcast_mut::<tsl_runtime::Console>());
                        let argv = &argv[..n as usize];
                        // SAFETY: the checker gives the arguments their types.
                        let result = match unsafe {
                            json::program_intrinsic(op, heap, prog, first_class, argv)
                        } {
                            Some(r) => r,
                            None => unsafe { heap.intrinsic(op, argv, console) },
                        };
                        match result {
                            Ok(v) => {
                                if d != NO_REG {
                                    set!(d, v);
                                }
                            }
                            Err(e) => fail!(e),
                        }
                        safepoint!();
                    }
                    ExtOp::ArrNew {
                        d,
                        size,
                        is_ref,
                        prim,
                        args,
                        n,
                        ty,
                    } => {
                        let arr = heap.alloc_array(ElemLayout { size, is_ref, prim }, n as u32);
                        // SAFETY: `arr` was just allocated with `n` elements.
                        unsafe {
                            tsl_runtime::set_array_type(arr, heap.array_type_id(ty));
                            for k in 0..n as usize {
                                let v = r!(func.arg_pool[args as usize + k]);
                                array_set(arr, k as i64, v);
                            }
                        }
                        set!(d, arr);
                        safepoint!();
                    }
                    ExtOp::ArrTag { a, ty } => {
                        // SAFETY: array registers hold live arrays.
                        unsafe { tsl_runtime::set_array_type(r!(a), heap.array_type_id(ty)) };
                    }
                    ExtOp::ArrStoreCheck { a, i, v, ty } => {
                        // SAFETY: array registers hold live arrays, reference
                        // registers 0 or live objects.
                        let r = unsafe {
                            dynamic::array_store_check(
                                heap,
                                prog,
                                first_class,
                                r!(a),
                                r!(i) as i32 as i64,
                                r!(v),
                                ty,
                            )
                        };
                        if let Err(e) = r {
                            fail!(e);
                        }
                    }
                    ExtOp::Call {
                        d,
                        func: callee_id,
                        args,
                    } => invoke!(d, callee_id, args),
                    ExtOp::CallVirt { d, slot, args } => {
                        let receiver = r!(func.arg_pool[args as usize]);
                        // SAFETY: the receiver is a live object of `heap`.
                        let class = unsafe { type_id_of(receiver) } - first_class;
                        let callee = prog.classes[class as usize].vtable[slot as usize];
                        invoke!(d, callee, args)
                    }
                    ExtOp::Concat { d, args, n } => {
                        let pool = &func.arg_pool[args as usize..];
                        let mut parts = [0; 16];
                        let kinds =
                            (0..4).fold(0u64, |k, i| k | (pool[n as usize + i] as u64) << (16 * i));
                        let r = if n as usize <= parts.len() {
                            for (i, p) in parts.iter_mut().enumerate().take(n as usize) {
                                *p = r!(pool[i]);
                            }
                            // SAFETY: string operands are live strings.
                            unsafe { heap.concat(&parts[..n as usize], kinds) }
                        } else {
                            let all: Vec<Raw> = (0..n as usize).map(|i| r!(pool[i])).collect();
                            // SAFETY: as above.
                            unsafe { heap.concat(&all, kinds) }
                        };
                        match r {
                            Ok(s) => {
                                set!(d, s);
                                safepoint!();
                            }
                            Err(e) => fail!(e),
                        }
                    }
                    ExtOp::IGet {
                        d,
                        o,
                        iface,
                        member,
                    } => {
                        // SAFETY: interface registers hold live objects.
                        match unsafe { iface_read(prog, heap, first_class, r!(o), iface, member) } {
                            Ok(Some(v)) => set!(d, v),
                            Ok(None) => {
                                let obj = r!(o);
                                let v = in_native!(native::iface_get_dyn(
                                    ctx,
                                    obj,
                                    iface as u32,
                                    member as u32
                                ));
                                set!(d, v);
                            }
                            Err(e) => fail!(e),
                        }
                    }
                    ExtOp::ISet {
                        o,
                        iface,
                        member,
                        v,
                    } => {
                        // SAFETY: as above.
                        let r = unsafe {
                            iface_write(prog, heap, first_class, r!(o), iface, member, r!(v))
                        };
                        match r {
                            Ok(true) => {}
                            Ok(false) => {
                                let (obj, val) = (r!(o), r!(v));
                                in_native!({
                                    native::iface_set_dyn(
                                        ctx,
                                        obj,
                                        iface as u32,
                                        member as u32,
                                        val,
                                    );
                                    0
                                });
                            }
                            Err(e) => fail!(e),
                        }
                    }
                    ExtOp::ICall {
                        d,
                        iface,
                        method,
                        args,
                    } => {
                        let receiver = r!(func.arg_pool[args as usize]);
                        let Some(t) = itable(prog, heap, receiver, first_class, iface) else {
                            let n = prog
                                .ifaces
                                .get(iface as usize)
                                .and_then(|m| m.methods.get(method as usize))
                                .map_or(1, |m| m.params.len() + 1);
                            let argv: Vec<Raw> = (0..n)
                                .map(|i| r!(func.arg_pool[args as usize + i]))
                                .collect();
                            let r = in_native!(native::call_iface_dyn(
                                ctx,
                                iface as u32,
                                method as u32,
                                &argv
                            ));
                            if d != NO_REG {
                                set!(d, r);
                            }
                            continue;
                        };
                        let callee = t.methods[method as usize];
                        invoke!(d, callee, args)
                    }
                    ExtOp::NewClo {
                        d,
                        func: f,
                        args,
                        n,
                    } => {
                        let ty = closure_types[f as usize].expect("closure function");
                        let obj = heap.alloc_object_aux(ty, 8 + 8 * n as u32, f);
                        for k in 0..n as usize {
                            let v = r!(func.arg_pool[args as usize + k]);
                            unsafe { set_field::<u64>(obj, 8 + 8 * k as u16, v) };
                        }
                        set!(d, obj);
                        safepoint!();
                    }
                    ExtOp::TypeTest { d, s, test, prim } => {
                        let ok = match prim {
                            Some(k) => prim_type_test(k, r!(s), test),
                            // SAFETY: tested registers hold 0 or live objects.
                            None => unsafe {
                                type_test(prog, heap, first_class, closure_range, r!(s), test)
                            },
                        };
                        set_bool!(d, ok);
                    }
                    ExtOp::CheckedCast { d, s, t } => {
                        // SAFETY: `any` registers hold 0 or live objects.
                        let r = unsafe {
                            dynamic::checked_cast(
                                heap,
                                prog,
                                first_class,
                                r!(s),
                                &prog.casts[t as usize],
                            )
                        };
                        match r {
                            Ok(v) => {
                                set!(d, v);
                                safepoint!();
                            }
                            Err(e) => fail!(e),
                        }
                    }
                    ExtOp::DictNew {
                        d,
                        size,
                        is_ref,
                        prim,
                        keys,
                        args,
                        n,
                    } => {
                        let keys: Vec<Raw> = prog.key_lists[keys as usize]
                            .iter()
                            .map(|k| strings[*k as usize])
                            .collect();
                        let values: Vec<Raw> = (0..n as usize)
                            .map(|i| r!(func.arg_pool[args as usize + i]))
                            .collect();
                        let layout = ElemLayout { size, is_ref, prim };
                        let dict = dynamic::dict_new(heap, layout, &keys, &values);
                        set!(d, dict);
                        safepoint!();
                    }
                    op @ (ExtOp::DynCall { d, .. } | ExtOp::DynGet { d, .. }) => {
                        if let ExtOp::DynGet { o, name, ic, .. } = op {
                            let name = &prog.strings[name as usize];
                            // SAFETY: as above.
                            let field = unsafe {
                                dynamic::dyn_get_field(heap, prog, first_class, r!(o), name, ic)
                            };
                            if let Some(v) = field {
                                set!(d, v);
                                safepoint!();
                                continue;
                            }
                        }
                        let argv: Vec<Raw> = match op {
                            ExtOp::DynCall { args, n, .. } => (0..n as usize)
                                .map(|i| r!(func.arg_pool[args as usize + i]))
                                .collect(),
                            ExtOp::DynGet { o, .. } => vec![r!(o)],
                            _ => unreachable!(),
                        };
                        // SAFETY: `ctx` is the machine's context.
                        let fbase = unsafe { (*ctx).fstack_top };
                        let mut env = Env {
                            prog,
                            heap: &mut *heap,
                            ptr_globals,
                            strings,
                            hosts,
                            data: &mut *data,
                            pins,
                            limits: &mut *limits,
                            seg: Outer {
                                regs: &regs[..],
                                frames: &frames,
                                cur: Some((cur, base, pc)),
                                fbase,
                                entered_at,
                                parent: outer,
                            },
                            class_types,
                            first_class,
                            closure_types,
                            closure_range,
                            native,
                            gc_stress,
                            error: None,
                            thrown: 0,
                        };
                        let r = in_env(ctx, &mut env, globals, || {
                            // SAFETY: the environment is set for this call.
                            unsafe {
                                match op {
                                    ExtOp::DynGet { name, ic, .. } => {
                                        let name = &prog.strings[name as usize];
                                        native::dyn_get_ic(ctx, argv[0], name, ic)
                                    }
                                    ExtOp::DynCall { name, .. } => {
                                        let name = (name != u32::MAX)
                                            .then(|| prog.strings[name as usize].as_str());
                                        native::dyn_call(ctx, name, &argv)
                                    }
                                    _ => unreachable!(),
                                }
                            }
                        });
                        // SAFETY: as above.
                        let c = unsafe { &mut *ctx };
                        let code_p = std::mem::take(&mut c.pending);
                        c.trace_len = 0;
                        let (thrown, error) = (env.thrown, env.error.take());
                        match code_p {
                            0 => set!(d, r),
                            tsl_runtime::native::pending::THROWN => throw_value!(thrown),
                            tsl_runtime::native::pending::ERROR
                            | tsl_runtime::native::pending::INTERRUPTED => {
                                fail!(error.expect("a recorded error"))
                            }
                            code_p => fail!(tsl_runtime::native::pending_error(code_p)),
                        }
                    }
                    ExtOp::InstOf { d, o, class } => {
                        set_bool!(d, instance_of(prog, r!(o), first_class, n_classes, class));
                    }
                    ExtOp::CallHost { d, host, args } => {
                        let sig = &prog.hosts[host as usize];
                        let mut argv: [Raw; 8] = [0; 8];
                        let n = sig.params.len();
                        let mut big = Vec::new();
                        let argv: &[Raw] = if n <= argv.len() {
                            for (i, slot) in argv.iter_mut().enumerate().take(n) {
                                *slot = r!(func.arg_pool[args as usize + i]);
                            }
                            &argv[..n]
                        } else {
                            big.extend((0..n).map(|i| r!(func.arg_pool[args as usize + i])));
                            &big
                        };
                        // SAFETY: `ctx` is the machine's context.
                        let fbase = unsafe { (*ctx).fstack_top };
                        let mut env = Env {
                            prog,
                            heap: &mut *heap,
                            ptr_globals,
                            strings,
                            hosts,
                            data: &mut *data,
                            pins,
                            limits: &mut *limits,
                            seg: Outer {
                                regs: &regs[..],
                                frames: &frames,
                                cur: Some((cur, base, pc)),
                                fbase,
                                entered_at,
                                parent: outer,
                            },
                            class_types,
                            first_class,
                            closure_types,
                            closure_range,
                            native,
                            gc_stress,
                            error: None,
                            thrown: 0,
                        };
                        let result = host_call(ctx, &mut env, globals, host, argv);
                        match result {
                            Ok(v) => {
                                if d != NO_REG {
                                    set!(d, v);
                                }
                            }
                            Err(e) => fail!(e),
                        }
                        safepoint!();
                    }
                },

                Op::Jmp { t } => {
                    let back = (t as usize) < pc;
                    if back {
                        tick!();
                    }
                    pc = t as usize;
                    if back {
                        round!();
                    }
                }
                Op::JmpIf { c, t } => {
                    if r!(c) & 1 != 0 {
                        let back = (t as usize) < pc;
                        if back {
                            tick!();
                        }
                        pc = t as usize;
                        if back {
                            round!();
                        }
                    }
                }
                Op::JmpIfNot { c, t } => {
                    if r!(c) & 1 == 0 {
                        let back = (t as usize) < pc;
                        if back {
                            tick!();
                        }
                        pc = t as usize;
                        if back {
                            round!();
                        }
                    }
                }
                Op::JmpLtI32 { a, b, rel } => {
                    if i32_!(a) < i32_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpLeI32 { a, b, rel } => {
                    if i32_!(a) <= i32_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpGeI32 { a, b, rel } => {
                    if i32_!(a) >= i32_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpGtI32 { a, b, rel } => {
                    if i32_!(a) > i32_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpEqI32 { a, b, rel } => {
                    if i32_!(a) == i32_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpNeI32 { a, b, rel } => {
                    if i32_!(a) != i32_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpLtF64 { a, b, rel } => {
                    if f64_!(a) < f64_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpNotLtF64 { a, b, rel } => {
                    let cond = f64_!(a) < f64_!(b);
                    if !cond {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpLeF64 { a, b, rel } => {
                    if f64_!(a) <= f64_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpNotLeF64 { a, b, rel } => {
                    let cond = f64_!(a) <= f64_!(b);
                    if !cond {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpLtI32Imm { a, imm, rel } => {
                    if i32_!(a) < imm as i32 {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpLeI32Imm { a, imm, rel } => {
                    if i32_!(a) <= imm as i32 {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpGeI32Imm { a, imm, rel } => {
                    if i32_!(a) >= imm as i32 {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpGtI32Imm { a, imm, rel } => {
                    if i32_!(a) > imm as i32 {
                        jmp_rel!(rel);
                    }
                }
                Op::IncLtJmpI32 { i, lim, rel } => {
                    let next = i32_!(i).wrapping_add(1);
                    set_i32!(i, next);
                    if next < i32_!(lim) {
                        jmp_rel!(rel);
                    }
                }
                Op::IncLeJmpI32 { i, lim, rel } => {
                    let next = i32_!(i).wrapping_add(1);
                    set_i32!(i, next);
                    if next <= i32_!(lim) {
                        jmp_rel!(rel);
                    }
                }
                Op::IncLtJmpI32Imm { i, imm, rel } => {
                    let next = i32_!(i).wrapping_add(1);
                    set_i32!(i, next);
                    if next < imm as i32 {
                        jmp_rel!(rel);
                    }
                }
                Op::IncLeJmpI32Imm { i, imm, rel } => {
                    let next = i32_!(i).wrapping_add(1);
                    set_i32!(i, next);
                    if next <= imm as i32 {
                        jmp_rel!(rel);
                    }
                }
                Op::Ret { s } => {
                    let v = r!(s);
                    match frames.pop() {
                        None => return Ok(Some(v)),
                        Some(f) => {
                            cur = f.func;
                            func = unsafe { prog.funcs.get_unchecked(cur as usize) };
                            code = func.code.as_slice();
                            pc = f.pc;
                            base = f.base;
                            if f.ret_dst != NO_REG {
                                set!(f.ret_dst, v);
                            }
                        }
                    }
                }
                Op::RetVoid => match frames.pop() {
                    None => return Ok(None),
                    Some(f) => {
                        cur = f.func;
                        func = unsafe { prog.funcs.get_unchecked(cur as usize) };
                        code = func.code.as_slice();
                        pc = f.pc;
                        base = f.base;
                    }
                },
                Op::Throw { s } => throw_value!(r!(s)),
                Op::Unreachable => fail!(RuntimeError::new(
                    ErrorKind::InternalError,
                    "reached unreachable code"
                )),
            }
        }
    }
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn run_safepoint(
    prog: &Program,
    heap: &mut Heap,
    globals: &[Raw],
    ptr_globals: &[u32],
    strings: &[Raw],
    pins: &std::sync::Mutex<Pins>,
    limits: &mut Limits,
    regs: &[Raw],
    frames: &[Frame],
    cur: (u32, usize, usize),
    entered_at: Option<u32>,
    outer: Option<&Outer<'_>>,
    native: &Option<NativeCode>,
    ctx: *mut VmCtx,
    gc_stress: bool,
) {
    let seg = Outer {
        regs,
        frames,
        cur: Some(cur),
        fbase: 0,
        entered_at,
        parent: outer,
    };
    // SAFETY: `ctx` is the machine's context; native frames below this run
    // are suspended in calls.
    let native_refs = unsafe { native::native_roots(ctx, native.as_ref()) };
    let pins = pins.lock().expect("pins");
    collect(
        prog,
        heap,
        globals,
        ptr_globals,
        strings,
        &seg,
        &[&native_refs, &pins.slots],
        gc_stress,
    );
    // SAFETY: `ctx` is the machine's context.
    limits.after_gc(heap, unsafe { &mut *ctx });
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn invoke_native_slow(
    prog: &Program,
    heap: &mut Heap,
    globals: &mut [Raw],
    ptr_globals: &[u32],
    strings: &[Raw],
    hosts: &[HostFn],
    data: &mut HostData,
    pins: &std::sync::Arc<std::sync::Mutex<Pins>>,
    limits: &mut Limits,
    regs: &[Raw],
    frames: &[Frame],
    // (`None`: `callee` takes the place of the current frame.)
    cur_frame: Option<(u32, usize, usize)>,
    entered_at: Option<u32>,
    outer: Option<&Outer<'_>>,
    class_types: &[tsl_runtime::GcTypeId],
    first_class: u32,
    closure_types: &[Option<tsl_runtime::GcTypeId>],
    closure_range: (u32, u32),
    native: &Option<NativeCode>,
    ctx: *mut VmCtx,
    gc_stress: bool,
    callee: tsl_runtime::native::NativeFn,
    args: &[Raw],
) -> Result<Raw, Unwind> {
    // SAFETY: `ctx` is the machine's context.
    let fbase = unsafe { (*ctx).fstack_top };
    let mut env = Env {
        prog,
        heap,
        ptr_globals,
        strings,
        hosts,
        data,
        pins,
        limits,
        seg: Outer {
            regs,
            frames,
            cur: cur_frame,
            fbase,
            entered_at,
            parent: outer,
        },
        class_types,
        first_class,
        closure_types,
        closure_range,
        native,
        gc_stress,
        error: None,
        thrown: 0,
    };
    match call_entry(callee, ctx, &mut env, globals, args) {
        Ok(v) => Ok(v),
        Err(Unwind::Thrown(exc)) => Err(Unwind::Thrown(exc)),
        Err(Unwind::Error(err)) => {
            // The frames of the stack trace below the native ones.
            let below = |names: &mut Vec<String>| {
                let callers = frames.iter().rev().map(|f| (f.func, f.pc));
                for (f, pc) in cur_frame
                    .map(|(f, _, pc)| (f, pc))
                    .into_iter()
                    .chain(callers)
                {
                    let loc = prog.funcs[f as usize].loc_at(pc.saturating_sub(1) as u32);
                    prog.push_frames(f, loc, names);
                }
                outer_names(prog, ctx, entered_at, outer, names);
            };
            let Some(info) = prog.errors.as_ref().filter(|_| !err.is_uncatchable()) else {
                let mut err = err;
                below(&mut err.stack);
                return Err(Unwind::Error(err));
            };
            let exc = make_error(heap, prog, class_types, info, &err);
            let mut names: Vec<String> = err.stack;
            below(&mut names);
            fill_stack(heap, info, exc, &names);
            Err(Unwind::Thrown(exc))
        }
    }
}

/// Calls host function `host` from the interpreter: the host function may
/// call back into TypeScript through the environment.
fn host_call(
    ctx: *mut VmCtx,
    env: &mut Env<'_>,
    globals: &mut [Raw],
    host: u32,
    args: &[Raw],
) -> Result<Raw, RuntimeError> {
    // SAFETY: the context is set up for this call.
    in_env(ctx, env, globals, || unsafe {
        native::call_host_raw(ctx, host, args)
    })
}

/// Runs `f` with `ctx` set up for code that may call back into
/// TypeScript (host functions, dynamic calls).
fn in_env<R>(ctx: *mut VmCtx, env: &mut Env<'_>, globals: &mut [Raw], f: impl FnOnce() -> R) -> R {
    // SAFETY: `ctx` is the machine's context.
    let c = unsafe { &mut *ctx };
    let saved = (c.env, c.globals, c.stack_limit);
    c.env = env.as_ptr();
    c.globals = globals.as_mut_ptr();
    if saved.0.is_null() {
        c.stack_limit = native_stack_limit();
    }
    let r = f();
    // SAFETY: as above.
    let c = unsafe { &mut *ctx };
    (c.env, c.globals, c.stack_limit) = saved;
    r
}

/// Calls a host function; a panic becomes a host error.
pub(crate) fn call_host_fn(
    f: &HostFn,
    cx: &mut HostCx<'_>,
    args: &[Raw],
    name: &str,
) -> Result<Raw, RuntimeError> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(cx, args))) {
        Ok(r) => r,
        Err(panic) => {
            let message = panic
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_string());
            Err(RuntimeError::host(format!(
                "host function `{name}` panicked: {message}"
            )))
        }
    }
}

const _: () = assert!(tsl_mir::UNDEFINED_F64_BITS == tsl_runtime::UNDEFINED_F64);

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

/// Creates a TypeScript error object for a runtime error.
fn make_error(
    heap: &mut Heap,
    prog: &Program,
    class_types: &[tsl_runtime::GcTypeId],
    info: &tsl_bytecode::ErrorInfo,
    err: &RuntimeError,
) -> Raw {
    let class = match err.kind {
        ErrorKind::RangeError => info.range_error,
        ErrorKind::TypeError => info.type_error,
        ErrorKind::SyntaxError => info.syntax_error,
        _ => info.error,
    };
    // Subclasses of `Error` keep its fields at the same offsets.
    let size = prog.classes[class as usize].size;
    let obj = heap.alloc_object(class_types[class as usize], size);
    let name = heap.alloc_str(&err.name);
    let message = heap.alloc_str(&err.message);
    let empty = heap.alloc_str("");
    // SAFETY: the object has the `Error` fields at these offsets.
    unsafe {
        write_ref_field(obj, info.name_offset as u16, name);
        write_ref_field(obj, info.message_offset as u16, message);
        write_ref_field(obj, info.stack_offset as u16, empty);
    }
    obj
}

/// Whether the `stack` of an error object is set (it is set when the
/// object is first thrown).
fn has_stack(info: &tsl_bytecode::ErrorInfo, exc: Raw) -> bool {
    // SAFETY: thrown values are live error objects.
    unsafe {
        let stack = read_ref_field(exc, info.stack_offset as u16);
        stack != 0 && str_len(stack) != 0
    }
}

/// Sets `stack` of an error object to "Name: message" and the call stack,
/// unless it is already set.
fn fill_stack(heap: &mut Heap, info: &tsl_bytecode::ErrorInfo, exc: Raw, names: &[String]) {
    // SAFETY: thrown values are live error objects.
    unsafe {
        let stack = read_ref_field(exc, info.stack_offset as u16);
        if stack != 0 && str_len(stack) != 0 {
            return;
        }
        let mut text = StrBuilder::new();
        push_all_units(read_ref_field(exc, info.name_offset as u16), &mut text);
        text.push_str(": ");
        push_all_units(read_ref_field(exc, info.message_offset as u16), &mut text);
        for n in names {
            text.push_str("\n    at ");
            text.push_str(n);
        }
        let s = heap.alloc_built(&text);
        heap.write_barrier(exc, s);
        write_ref_field(exc, info.stack_offset as u16, s);
    }
}

/// Converts an uncaught error object to a [`RuntimeError`].
fn error_of_object(info: &tsl_bytecode::ErrorInfo, exc: Raw) -> RuntimeError {
    // SAFETY: thrown values are live error objects.
    let (name, message, stack) = unsafe {
        (
            str_ref(read_ref_field(exc, info.name_offset as u16)).to_string(),
            str_ref(read_ref_field(exc, info.message_offset as u16)).to_string(),
            str_ref(read_ref_field(exc, info.stack_offset as u16)).to_string(),
        )
    };
    let kind = match name.as_str() {
        "RangeError" => ErrorKind::RangeError,
        "TypeError" => ErrorKind::TypeError,
        "HostError" => ErrorKind::HostError,
        "InternalError" => ErrorKind::InternalError,
        _ => ErrorKind::Error,
    };
    RuntimeError {
        kind,
        name,
        message,
        stack: stack
            .lines()
            .filter_map(|l| l.strip_prefix("    at "))
            .map(str::to_string)
            .collect(),
    }
}

/// JavaScript's `typeof` of a value of `kind`; closures have GC type ids in
/// `closures`.
/// `typeof` of a primitive of kind `k` (raw `raw`).
#[inline(never)]
pub(crate) fn prim_typeof(k: PrimKind, raw: u64) -> &'static str {
    match tsl_runtime::prim_missing(k.tag(), raw) {
        Some(tsl_runtime::UNDEFINED) => "undefined",
        Some(_) => "object",
        None if k == PrimKind::Bool => "boolean",
        None => "number",
    }
}

/// A type test on a primitive of kind `k` (raw `raw`).
#[inline(never)]
pub(crate) fn prim_type_test(k: PrimKind, raw: u64, test: TypeTest) -> bool {
    match (tsl_runtime::prim_missing(k.tag(), raw), test) {
        (None, test) => test.on_prim(k),
        (Some(m), TypeTest::Undefined) => m == tsl_runtime::UNDEFINED,
        (Some(m), TypeTest::Null) => m == tsl_runtime::NULL,
        (Some(_), TypeTest::Nullish) => true,
        (Some(_), _) => false,
    }
}

fn typeof_tag(
    prog: &Program,
    first_class: u32,
    kind: ValueKind,
    closures: (u32, u32),
) -> &'static str {
    match kind {
        ValueKind::Undefined => "undefined",
        ValueKind::Str => "string",
        ValueKind::Prim(BOOL_TAG) => "boolean",
        ValueKind::Prim(_) => "number",
        ValueKind::Object(t) if is_closure_type(closures, t) => "function",
        ValueKind::Object(t) if t >= first_class => {
            match prog.classes.get((t - first_class) as usize).map(|c| c.kind) {
                Some(ClassKind::ClassValue) => "function",
                // The prelude's classes for the `bigint` and `symbol`
                // primitives.
                Some(ClassKind::BigInt) => "bigint",
                Some(ClassKind::Symbol) => "symbol",
                // A function with properties (its function is `#call`).
                _ if prog.classes[(t - first_class) as usize]
                    .fields
                    .iter()
                    .any(|f| f.0 == "#call") =>
                {
                    "function"
                }
                _ => "object",
            }
        }
        ValueKind::Null | ValueKind::Array | ValueKind::Object(_) => "object",
    }
}

/// Whether `obj` (possibly null, possibly not a class instance) is an
/// instance of `class` or a subclass.
fn instance_of(prog: &Program, obj: Raw, first_class: u32, n_classes: u32, class: u32) -> bool {
    if is_nullish(obj) {
        return false;
    }
    // SAFETY: reference registers hold live objects.
    let t = unsafe { type_id_of(obj) };
    if t < first_class || t >= first_class + n_classes {
        return false;
    }
    let target_name = &prog.classes[class as usize].name;
    let target_is_generic_base = !target_name.contains('<');
    let mut c = Some(t - first_class);
    while let Some(k) = c {
        if k == class {
            return true;
        }
        if target_is_generic_base {
            let kname = &prog.classes[k as usize].name;
            if let Some((base, _)) = kname.split_once('<') {
                if base == target_name {
                    return true;
                }
            }
        }
        c = prog.classes[k as usize].parent;
    }
    false
}

/// `===` on union values.
///
/// # Safety
///
/// Both values must be 0 or live objects of `heap`.
unsafe fn value_eq(heap: &Heap, a: Raw, b: Raw) -> bool {
    if a == b {
        return true;
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        match (heap.kind_of(a), heap.kind_of(b)) {
            (ValueKind::Str, ValueKind::Str) => str_eq(a, b),
            (ValueKind::Prim(x), ValueKind::Prim(y)) if x == y => {
                let (va, vb) = (field::<u64>(a, 8), field::<u64>(b, 8));
                match x {
                    F64_TAG => f64::from_bits(va) == f64::from_bits(vb),
                    F32_TAG => f32::from_bits(va as u32) == f32::from_bits(vb as u32),
                    _ => va == vb,
                }
            }
            // Numbers of different kinds (from `any`) compare by value.
            (ValueKind::Prim(x), ValueKind::Prim(y)) if x != BOOL_TAG && y != BOOL_TAG => {
                dynamic::to_f64(x, field::<u64>(a, 8)) == dynamic::to_f64(y, field::<u64>(b, 8))
            }
            _ => false,
        }
    }
}

/// `String(x)` of a union value: a string as it is, other values
/// formatted by [`union_to_string`].
///
/// # Safety
///
/// `v` must be 0 or a live object of `heap`.
unsafe fn union_to_str(heap: &mut Heap, v: Raw) -> Raw {
    // SAFETY: guaranteed by the caller.
    unsafe {
        if heap.kind_of(v) == ValueKind::Str {
            return v;
        }
        let text = union_to_string(heap, v);
        heap.alloc_str(text)
    }
}

/// Formats a union value like JavaScript's `String(x)` (as Rust text).
///
/// # Safety
///
/// `v` must be 0 or a live object of `heap`.
unsafe fn union_to_string(heap: &Heap, v: Raw) -> String {
    // SAFETY: guaranteed by the caller.
    unsafe {
        match heap.kind_of(v) {
            ValueKind::Undefined => "undefined".to_string(),
            ValueKind::Null => "null".to_string(),
            ValueKind::Str => str_ref(v).to_string(),
            ValueKind::Prim(k) => {
                let x = field::<u64>(v, 8);
                match k {
                    0 => num::f64_to_string(f64::from_bits(x)),
                    1 => num::f32_to_string(f32::from_bits(x as u32)),
                    2 | 4 => (x as u32 as i32).to_string(),
                    3 => (x as i64).to_string(),
                    _ => (x != 0).to_string(),
                }
            }
            ValueKind::Array => {
                let mut seen = Vec::new();
                array_to_string(heap, v, &mut seen)
            }
            ValueKind::Object(_) => "[object Object]".to_string(),
        }
    }
}

/// `String(array)`: the elements joined with `,` (`null` / `undefined` and
/// an array already being converted are empty), as `Array.prototype.join`.
///
/// # Safety
///
/// `v` must be a live array of `heap`.
pub(crate) unsafe fn array_to_string(heap: &Heap, v: Raw, seen: &mut Vec<Raw>) -> String {
    // SAFETY: guaranteed by the caller; elements of reference arrays are 0
    // or live objects.
    unsafe {
        if seen.contains(&v) {
            return String::new();
        }
        seen.push(v);
        let p = tsl_runtime::array_prim(v);
        let mut out = String::new();
        for i in 0..array_len(v) as i64 {
            if i > 0 {
                out.push(',');
            }
            let x = array_get(v, i).unwrap_or(0);
            if p != tsl_runtime::PRIM_REF && tsl_runtime::prim_missing(p, x).is_some() {
                // (`undefined` and `null` join as nothing.)
                continue;
            }
            match p {
                tsl_runtime::PRIM_REF => match heap.kind_of(x) {
                    ValueKind::Undefined | ValueKind::Null => {}
                    ValueKind::Array => out.push_str(&array_to_string(heap, x, seen)),
                    _ => out.push_str(&union_to_string(heap, x)),
                },
                0 => out.push_str(&num::f64_to_string(f64::from_bits(x))),
                1 => out.push_str(&num::f32_to_string(f32::from_bits(x as u32))),
                2 => out.push_str(&(x as u32 as i32).to_string()),
                3 => out.push_str(&(x as i64).to_string()),
                4 => out.push_str(&(x as u8).to_string()),
                _ => out.push_str(tsl_runtime::bool_text(x)),
            }
        }
        seen.pop();
        out
    }
}

/// Truthiness of a union value.
///
/// # Safety
///
/// `v` must be 0 or a live object of `heap`.
unsafe fn union_truthy(heap: &Heap, v: Raw) -> bool {
    // SAFETY: guaranteed by the caller.
    unsafe {
        match heap.kind_of(v) {
            ValueKind::Undefined | ValueKind::Null => false,
            ValueKind::Str => str_len(v) != 0,
            ValueKind::Prim(k) => {
                let x = field::<u64>(v, 8);
                match k {
                    0 => {
                        let f = f64::from_bits(x);
                        f != 0.0 && !f.is_nan()
                    }
                    1 => {
                        let f = f32::from_bits(x as u32);
                        f != 0.0 && !f.is_nan()
                    }
                    _ => x != 0,
                }
            }
            _ => true,
        }
    }
}

/// The itable of the object's class (or built-in type: strings and arrays)
/// for interface `iface`.
fn itable<'p>(
    prog: &'p Program,
    heap: &Heap,
    obj: Raw,
    first_class: u32,
    iface: u16,
) -> Option<&'p tsl_bytecode::ITable> {
    // SAFETY: interface registers hold live objects.
    let tid = unsafe { type_id_of(obj) };
    let n_classes = prog.classes.len() as u32;
    let array_type = heap.array_type_index(tid);
    let row = match tid.checked_sub(first_class) {
        Some(class) if class < n_classes => class,
        _ if array_type.is_some() => n_classes + tsl_mir::BUILTIN_ROWS + array_type.unwrap_or(0),
        Some(_) => return None,
        None if tsl_runtime::string::is_str_type(tid) => n_classes + tsl_mir::STR_ROW,
        // SAFETY: as above.
        None if tid == tsl_runtime::ARRAY_TY => {
            n_classes + tsl_mir::array_row(unsafe { tsl_runtime::array_prim(obj) })
        }
        None => return None,
    };
    let lookup = |row: u32| prog.itable_index.get(row, iface as u32);
    // An array without a row of its own type (used as another array type
    // the checker did not see, e.g. through `any`): the row of its element
    // representation, if all such arrays implement the interface alike.
    let i = lookup(row).or_else(|| {
        array_type?;
        // SAFETY: as above.
        lookup(n_classes + tsl_mir::array_row(unsafe { tsl_runtime::array_prim(obj) }))
    })?;
    prog.itables.get(i as usize)
}

/// Tags of boxed primitives (see [`PrimKind::tag`]), for patterns.
pub(crate) const F64_TAG: u8 = PrimKind::F64.tag();
pub(crate) const F32_TAG: u8 = PrimKind::F32.tag();
pub(crate) const BOOL_TAG: u8 = PrimKind::Bool.tag();

/// Whether GC type id `t` is a closure's (closures have the type ids in
/// `closures`, a half-open range).
fn is_closure_type(closures: (u32, u32), t: u32) -> bool {
    t >= closures.0 && t < closures.1
}

/// Reads member `member` of interface `iface` from `obj` (the interpreter's
/// and native code's interface field read); `None` when the object's class
/// has no itable for it (see `native::iface_get_dyn`).
///
/// # Safety
///
/// `obj` must be a live object of `heap`.
unsafe fn iface_read(
    prog: &Program,
    heap: &Heap,
    first_class: u32,
    obj: Raw,
    iface: u16,
    member: u16,
) -> Result<Option<Raw>, RuntimeError> {
    // (No itable: an object an `as` gave the type, read by name.)
    let Some(t) = itable(prog, heap, obj, first_class, iface) else {
        return Ok(None);
    };
    let (off, size, is_ref) = t.fields[member as usize];
    if size == 0 {
        return Ok(None);
    }
    // SAFETY: the itable gives a field of the object's class.
    let v = unsafe {
        if is_ref {
            read_ref_field(obj, off)
        } else {
            match size {
                1 => field::<u8>(obj, off) as Raw,
                4 => field::<u32>(obj, off) as Raw,
                _ => field::<u64>(obj, off),
            }
        }
    };
    Ok(Some(v))
}

/// Writes `v` to member `member` of interface `iface` of `obj`; `false`
/// when the object's class has no itable for it (see
/// `native::iface_set_dyn`).
///
/// # Safety
///
/// `obj` must be a live object of `heap`, and `v` a value of the member's
/// type.
unsafe fn iface_write(
    prog: &Program,
    heap: &mut Heap,
    first_class: u32,
    obj: Raw,
    iface: u16,
    member: u16,
    v: Raw,
) -> Result<bool, RuntimeError> {
    let Some(t) = itable(prog, heap, obj, first_class, iface) else {
        return Ok(false);
    };
    let (off, size, is_ref) = t.fields[member as usize];
    if size == 0 {
        return Ok(false);
    }
    // SAFETY: as above.
    unsafe {
        if is_ref {
            heap.write_barrier(obj, v);
            write_ref_field(obj, off, v);
        } else {
            match size {
                1 => set_field::<u8>(obj, off, v as u8),
                4 => set_field::<u32>(obj, off, v as u32),
                _ => set_field::<u64>(obj, off, v),
            }
        }
    }
    Ok(true)
}

/// Whether `v` passes `test`; closures have GC type ids in `closures`.
///
/// # Safety
///
/// `v` must be 0 or a live object of `heap`.
unsafe fn type_test(
    prog: &Program,
    heap: &Heap,
    first_class: u32,
    closures: (u32, u32),
    v: Raw,
    test: TypeTest,
) -> bool {
    // SAFETY: guaranteed by the caller.
    let kind = unsafe { heap.kind_of(v) };
    let is_closure = |t: u32| is_closure_type(closures, t);
    let is_object = matches!(kind, ValueKind::Object(t) if !is_closure(t));
    match test {
        TypeTest::Null => kind == ValueKind::Null,
        TypeTest::Undefined => kind == ValueKind::Undefined,
        TypeTest::Nullish => is_nullish(v),
        TypeTest::Prim(p) => kind == ValueKind::Prim(p.tag()),
        TypeTest::Number => matches!(kind, ValueKind::Prim(t) if t != BOOL_TAG),
        TypeTest::Str => kind == ValueKind::Str,
        TypeTest::Array => kind == ValueKind::Array,
        // SAFETY: an array of the heap.
        TypeTest::RefArray => {
            kind == ValueKind::Array
                && unsafe { tsl_runtime::array_prim(v) } == tsl_runtime::PRIM_REF
        }
        TypeTest::Function => matches!(kind, ValueKind::Object(t) if is_closure(t)),
        TypeTest::TypeOf(t) => typeof_tag(prog, first_class, kind, closures) == t.name(),
        TypeTest::FnType(i) => {
            // SAFETY: a closure's word names its function.
            matches!(kind, ValueKind::Object(t) if is_closure(t))
                && prog.funcs[unsafe { aux_of(v) } as usize]
                    .dyn_sig
                    .types
                    .contains(&i)
        }
        TypeTest::Class(c) => instance_of(prog, v, first_class, prog.classes.len() as u32, c),
        TypeTest::Object => is_object,
        TypeTest::Iface(i) => {
            (is_object || matches!(kind, ValueKind::Str | ValueKind::Array))
                && itable(prog, heap, v, first_class, i as u16).is_some()
        }
    }
}

/// Method tables for native code: `(vtables, itables, vt_stride)` (see
/// [`VmCtx::vtables`] and [`VmCtx::itables`]). Never empty, so that clamped
/// lookups stay in bounds. Only the rows of classes: native code dispatches
/// on strings and arrays through the runtime.
fn dispatch_tables(prog: &Program) -> (Box<[u32]>, Box<[u32]>, u32) {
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

fn no_itable() -> RuntimeError {
    RuntimeError::new(
        ErrorKind::InternalError,
        "object does not implement the interface",
    )
}

/// # Safety
///
/// `obj` must be a live object with a `T` at byte offset `off`.
unsafe fn field<T: Copy>(obj: Raw, off: u16) -> T {
    // SAFETY: guaranteed by the caller; fields are naturally aligned.
    unsafe { *((obj as *const u8).add(off as usize) as *const T) }
}

/// # Safety
///
/// As for [`field`].
unsafe fn set_field<T: Copy>(obj: Raw, off: u16, v: T) {
    // SAFETY: guaranteed by the caller.
    unsafe { *((obj as *mut u8).add(off as usize) as *mut T) = v }
}

/// Zeroes the reference registers of a new frame (except parameters) so
/// that the collector never sees stale values left by earlier frames.
fn clear_ptr_regs(func: &tsl_bytecode::Function, regs: &mut [Raw], base: usize) {
    for &r in &func.ptr_regs {
        if r as u32 >= func.n_params {
            regs[base + r as usize] = 0;
        }
    }
}

/// Collects garbage. The roots are the constants, the globals, the
/// interpreter segments (`seg` and the ones below it) and `extra`.
/// With `full`, collects completely (`gc_stress`); otherwise does a step
/// of incremental collection.
#[allow(clippy::too_many_arguments)]
fn collect(
    prog: &Program,
    heap: &mut Heap,
    globals: &[Raw],
    ptr_globals: &[u32],
    strings: &[Raw],
    seg: &Outer<'_>,
    extra: &[&[Raw]],
    full: bool,
) {
    let roots = |m: &mut tsl_runtime::Marker<'_>| {
        for &s in strings {
            // SAFETY: marked values are live objects or below `MIN_ADDRESS`.
            unsafe { m.mark(s) };
        }
        for &g in ptr_globals {
            // SAFETY: marked values are live objects or below `MIN_ADDRESS`.
            unsafe { m.mark(globals[g as usize]) };
        }
        let mut next = Some(seg);
        while let Some(s) = next {
            let mut frame = |func: u32, base: usize| {
                for &r in &prog.funcs[func as usize].ptr_regs {
                    // SAFETY: marked values are live objects or below
                    // `MIN_ADDRESS`.
                    unsafe { m.mark(s.regs[base + r as usize]) };
                }
            };
            for f in s.frames {
                frame(f.func, f.base);
            }
            if let Some((cur, base, _)) = s.cur {
                frame(cur, base);
            }
            next = s.parent;
        }
        for roots in extra {
            for &r in *roots {
                // SAFETY: marked values are live objects or below
                // `MIN_ADDRESS`.
                unsafe { m.mark(r) };
            }
        }
    };
    if full {
        heap.collect(roots)
    } else {
        heap.step(roots)
    }
}

/// The error of an array or field instruction at `pc` whose object is
/// `undefined` / `null` `v` (a null check fused into it, see `obj!`);
/// `regs` are the frame's registers.
#[cold]
#[inline(never)]
fn fused_null_error(
    prog: &Program,
    func: &tsl_bytecode::Function,
    pc: u32,
    v: Raw,
    regs: &[Raw],
) -> RuntimeError {
    let i = func.null_sites.partition_point(|s| s.0 < pc);
    let (_, what, aux) = func.null_sites.get(i).copied().unwrap_or((pc, 0, 0));
    let index = if what >> 2 == tsl_runtime::null_use::KEY_NAME {
        0
    } else {
        regs[aux as usize]
    };
    null_use_error(prog, v, what, aux, index)
}

/// The error of a read or call of `undefined` / `null` value `v`
/// (`tsl_bytecode::Op::CheckNonNull`; `index` is the value of register
/// `aux` for the index keys).
#[cold]
#[inline(never)]
fn null_use_error(prog: &Program, v: Raw, what: u8, aux: u32, index: Raw) -> RuntimeError {
    use tsl_runtime::null_use as null_key;
    let key = match what >> 2 {
        null_key::KEY_NAME => Some(prog.strings[aux as usize].clone()),
        null_key::KEY_INDEX_I32 => Some((index as i32).to_string()),
        null_key::KEY_INDEX_F64 => Some(num::f64_to_string(f64::from_bits(index))),
        _ => None,
    };
    RuntimeError::null_use(v, what & 3, key.as_deref())
}

/// The missing element of array `arr` (a read past its end), if its
/// elements can hold one.
///
/// # Safety
///
/// `arr` must be a live array.
#[cold]
#[inline(never)]
unsafe fn missing_elem_of(arr: Raw) -> Option<Raw> {
    // SAFETY: guaranteed by the caller.
    tsl_runtime::missing_elem(unsafe { tsl_runtime::layout_of(arr) }.prim)
}

#[cold]
fn array_index_error(arr: Raw, index: i64) -> RuntimeError {
    // SAFETY: reference registers hold live arrays.
    let len = unsafe { array_len(arr) };
    RuntimeError::range(format!(
        "index {index} is out of range for an array of length {len}"
    ))
}

fn convert(op: ConvOp, v: Raw, heap: &mut Heap) -> Raw {
    let i32_ = |v: Raw| v as u32 as i32;
    let f64_ = f64::from_bits;
    let f32_ = |v: Raw| f32::from_bits(v as u32);
    let from_i32 = |x: i32| x as u32 as u64;
    let from_f32 = |x: f32| x.to_bits() as u64;
    match op {
        ConvOp::I32ToI64 => i32_(v) as i64 as u64,
        ConvOp::I32ToF32 => from_f32(i32_(v) as f32),
        ConvOp::I32ToF64 => (i32_(v) as f64).to_bits(),
        ConvOp::I64ToI32 => from_i32(v as i64 as i32),
        ConvOp::I64ToF32 => from_f32(v as i64 as f32),
        ConvOp::I64ToF64 => (v as i64 as f64).to_bits(),
        ConvOp::F32ToF64 => (f32_(v) as f64).to_bits(),
        ConvOp::F64ToF32 => from_f32(f64_(v) as f32),
        ConvOp::F64ToI32 => from_i32(num::f64_to_i32(f64_(v))),
        ConvOp::F64ToI64 => num::f64_to_i64(f64_(v)) as u64,
        ConvOp::F32ToI32 => from_i32(num::f64_to_i32(f32_(v) as f64)),
        ConvOp::F32ToI64 => num::f64_to_i64(f32_(v) as f64) as u64,
        ConvOp::U32ToF64 => (v as u32 as f64).to_bits(),
        ConvOp::WrapU8 => v & 0xff,
        ConvOp::BoolToI32 => v,
        ConvOp::RefToBool => !is_nullish(v) as u64,
        ConvOp::NullSafeAddr => tsl_runtime::null_safe_addr(v),
        // SAFETY: union registers hold 0 or live objects of `heap`.
        ConvOp::UnionToStr => unsafe { union_to_str(heap, v) },
        // SAFETY: union registers hold 0 or live objects of `heap`.
        ConvOp::UnionToBool => (unsafe { union_truthy(heap, v) }) as u64,
        ConvOp::I32ToBool => (i32_(v) != 0) as u64,
        ConvOp::I64ToBool => (v != 0) as u64,
        ConvOp::F32ToBool => {
            let x = f32_(v);
            (x != 0.0 && !x.is_nan()) as u64
        }
        ConvOp::F64ToBool => {
            let x = f64_(v);
            (x != 0.0 && !x.is_nan()) as u64
        }
        // SAFETY: string registers hold references from `heap`.
        ConvOp::StrToBool => (unsafe { tsl_runtime::string::str_truthy(v) }) as u64,
        ConvOp::BoolToStr => heap.prim_string(PrimKind::Bool.tag() as u64 + 1, v),
        ConvOp::I32ToStr => heap.prim_string(PrimKind::I32.tag() as u64 + 1, v),
        ConvOp::I64ToStr => heap.prim_string(PrimKind::I64.tag() as u64 + 1, v),
        ConvOp::F32ToStr => heap.prim_string(PrimKind::F32.tag() as u64 + 1, v),
        ConvOp::F64ToStr => heap.prim_string(PrimKind::F64.tag() as u64 + 1, v),
        // SAFETY: string registers hold references from `heap`.
        ConvOp::StrToF64 => unsafe { tsl_runtime::string::str_number(v) }.to_bits(),
    }
}
