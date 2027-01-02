//! Between the interpreter, native code and the host.

use std::{cell::RefCell, sync::Arc};

use native::Env;

use super::{
    errors::{fill_stack, make_error, Stacks, Trace},
    host::{HostData, HostFn, SharedPins},
    limits::Limits,
    native,
    run::Frame,
};
use crate::{
    bytecode::Program,
    runtime::{
        native::{pending, NativeCode, NativeFn, VmCtx},
        Heap, Raw, RuntimeError,
    },
};

/// Maximum number of nested TypeScript calls.
pub const MAX_CALL_DEPTH: usize = 100_000;

/// How a run ends abnormally.
pub(crate) enum Unwind {
    /// A runtime error (when the program has no error classes).
    Error(RuntimeError),
    /// An uncaught TypeScript error object.
    Thrown(Raw),
}

/// A program, and what the machine made for it: does not change while it
/// runs.
pub(crate) struct Loaded {
    pub prog: Arc<Program>,
    /// Indices of globals that hold references.
    pub ptr_globals: Vec<u32>,
    /// The program's string constants (permanent GC roots).
    pub strings: Vec<Raw>,
    pub hosts: Vec<HostFn>,
    pub pins: SharedPins,
    /// GC type of each class.
    /// GC type id of the first class; class `i` has id `first_class + i`.
    pub first_class: u32,
    /// GC type of each closure function's closure objects.
    pub closure_types: crate::mem::Zeroed<u32>,
    /// GC type ids of closures: `first_closure..end_closure`.
    pub closure_range: (u32, u32),
    /// Natively compiled functions, if any.
    pub native: Option<NativeCode>,
    pub gc_stress: bool,
    /// Of the errors made so far.
    pub stacks: Stacks,
    /// What runs that ended worked with, for those to come.
    pub spare: RefCell<Vec<Stack>>,
}

/// The registers and suspended frames of a run of the interpreter.
#[derive(Default)]
pub(crate) struct Stack {
    pub regs: Vec<Raw>,
    pub frames: Vec<Frame>,
}

impl Loaded {
    /// A stack for a run: that of one before, if there is one, as starting
    /// one from a callback is too frequent to allocate each time.
    pub fn take_stack(&self) -> Stack {
        self.spare.borrow_mut().pop().unwrap_or_default()
    }

    /// Keeps `stack` for another run, unless it became large or there are
    /// enough.
    pub fn keep_stack(&self, mut stack: Stack) {
        const MOST: usize = 16;
        const LARGE: usize = 1024;
        let mut spare = self.spare.borrow_mut();
        if spare.len() < MOST && stack.regs.capacity() <= LARGE && stack.frames.capacity() <= LARGE
        {
            // (One that ends with an error leaves them.)
            stack.frames.clear();
            spare.push(stack);
        }
    }
}

/// The interpreter frames of one run (a segment of the call stack) and the
/// segments below it, which are suspended in native code.
#[derive(Default)]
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
    pub vm: &'a Loaded,
    pub heap: &'a mut Heap,
    pub globals: &'a mut [Raw],
    pub data: &'a mut HostData,
    pub limits: &'a mut Limits,
    pub stack: &'a mut Stack,
    pub ctx: *mut VmCtx,
    /// The segments below this run, when native code called it.
    pub outer: Option<&'a Outer<'a>>,
    pub entered_at: Option<u32>,
}

pub(crate) const TRACE_CAP: usize = 64;

/// Entries of the native frame stack.
pub(crate) const FSTACK_CAP: usize = 1 << 16;

/// Capacity of the native segment stack (`VmCtx::segs`).
pub(crate) const SEGS_CAP: usize = 1 << 16;

/// How much native stack compiled code may use below the point where it
/// is entered, when the size of the stack is unknown.
pub(crate) const NATIVE_STACK_BUDGET: usize = 512 << 10;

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

/// Calls the native code `entry`. The stack of a returned error lists the
/// native frames (innermost first).
pub(crate) fn call_entry(
    entry: NativeFn,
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
        if native::calls::enter_segment(ctx) {
            let r = entry(ctx, args.as_ptr());
            native::calls::leave_segment(ctx);
            r
        } else {
            (*ctx).pending = pending::STACK_OVERFLOW;
            0
        }
    };
    // SAFETY: as above.
    let c = unsafe { &mut *ctx };
    let result = match env.take_pending(c) {
        None => Ok(r),
        Some(Unwind::Error(mut err)) => {
            // SAFETY: native frames recorded `trace_len` entries.
            let trace = unsafe { std::slice::from_raw_parts(c.trace, c.trace_len as usize) };
            err.stack = trace
                .iter()
                .flat_map(|&entry| {
                    let (f, loc) = crate::runtime::native::unpack_frame(entry);
                    env.vm
                        .prog
                        .frames(f, crate::bytecode::SourceLoc::from_bits(loc))
                })
                .collect();
            Err(Unwind::Error(err))
        }
        Some(thrown) => Err(thrown),
    };
    (c.env, c.globals, c.stack_limit, c.trace_len) = saved;
    result
}

/// Appends the frames below a run (innermost first): native frames recorded
/// on the frame stack and the interpreter segments.
pub(crate) fn outer_frames(
    prog: &Program,
    ctx: *const VmCtx,
    entered_at: Option<u32>,
    outer: Option<&Outer<'_>>,
    out: &mut Trace,
) {
    let (mut at, mut seg) = (entered_at, outer);
    while let (Some(end), Some(s)) = (at, seg) {
        // SAFETY: the frame stack holds `end` valid entries.
        let fstack = unsafe { std::slice::from_raw_parts((*ctx).fstack, end as usize) };
        for &entry in fstack[s.fbase as usize..].iter().rev() {
            let (f, loc) = crate::runtime::native::unpack_frame(entry);
            out.push((f, crate::bytecode::SourceLoc::from_bits(loc)));
        }
        if let Some((c, _, pc)) = s.cur {
            let loc = prog.infos[c as usize].loc_at(pc.saturating_sub(1) as u32);
            out.push((c, loc));
        }
        for f in s.frames.iter().rev() {
            let loc = prog.infos[f.func as usize].loc_at(f.pc.saturating_sub(1) as u32);
            out.push((f.func, loc));
        }
        at = s.entered_at;
        seg = s.parent;
    }
}

/// Collects garbage at a safepoint of the interpreter, whose frames are
/// `seg`.
#[cold]
#[inline(never)]
pub(crate) fn run_safepoint(
    vm: &Loaded,
    heap: &mut Heap,
    globals: &[Raw],
    limits: &mut Limits,
    seg: &Outer<'_>,
    ctx: *mut VmCtx,
) {
    // SAFETY: `ctx` is the machine's context; native frames below this run
    // are suspended in calls.
    let native_refs = unsafe { native::frames::native_roots(ctx, vm.native.as_ref()) };
    let pins = vm.pins.lock().expect("pins");
    loop {
        let unlisted = [heap.unlisted()];
        let extra: [&[Raw]; 3] = [&native_refs, pins.slots(), &unlisted];
        collect(vm, heap, globals, seg, &extra, Collect::at_safepoint(vm));
        // SAFETY: `ctx` is the machine's context.
        limits.after_gc(heap, unsafe { &mut *ctx });
        if !heap.list_names() {
            break;
        }
    }
}

/// Calls the native code `callee` from the interpreter, whose frames are
/// `seg` (with no current one when `callee` takes its place). An error is
/// thrown as an error object, unless the program cannot catch it.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn invoke_native(
    vm: &Loaded,
    heap: &mut Heap,
    globals: &mut [Raw],
    data: &mut HostData,
    limits: &mut Limits,
    seg: Outer<'_>,
    ctx: *mut VmCtx,
    callee: NativeFn,
    args: &[Raw],
) -> Result<Raw, Unwind> {
    let mut env = Env::new(vm, heap, data, limits, seg);
    let mut err = match call_entry(callee, ctx, &mut env, globals, args) {
        Err(Unwind::Error(err)) => err,
        done => return done,
    };
    // The frames of the stack trace below the native ones.
    let (prog, seg) = (&vm.prog, &env.seg);
    let mut trace = Trace::new();
    let callers = seg.frames.iter().rev().map(|f| (f.func, f.pc));
    for (f, pc) in seg.cur.map(|(f, _, pc)| (f, pc)).into_iter().chain(callers) {
        let loc = prog.infos[f as usize].loc_at(pc.saturating_sub(1) as u32);
        trace.push((f, loc));
    }
    outer_frames(prog, ctx, seg.entered_at, seg.parent, &mut trace);
    for (f, loc) in trace {
        prog.push_frames(f, loc, &mut err.stack);
    }
    let Some(info) = prog.errors.as_ref().filter(|_| !err.is_uncatchable()) else {
        return Err(Unwind::Error(err));
    };
    let exc = make_error(env.heap, prog, vm.first_class, info, &err);
    let frames: String = (err.stack.iter()).flat_map(|f| ["\n    at ", f]).collect();
    fill_stack(env.heap, prog, vm.first_class, exc, &frames);
    Err(Unwind::Thrown(exc))
}

/// Calls host function `host` from the interpreter: the host function may
/// call back into TypeScript through the environment.
pub(crate) fn host_call(
    ctx: *mut VmCtx,
    env: &mut Env<'_>,
    globals: &mut [Raw],
    host: u32,
    args: &[Raw],
) -> Result<Raw, RuntimeError> {
    // SAFETY: the context is set up for this call.
    in_env(ctx, env, globals, || unsafe {
        native::calls::call_host_raw(ctx, host, args)
    })
}

/// Runs `f` with `ctx` set up for code that may call back into
/// TypeScript (host functions, dynamic calls).
pub(crate) fn in_env<R>(
    ctx: *mut VmCtx,
    env: &mut Env<'_>,
    globals: &mut [Raw],
    f: impl FnOnce() -> R,
) -> R {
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

/// How much [`collect`] does.
pub(crate) enum Collect {
    /// A complete collection.
    All,
    /// A step of incremental collection, at a safepoint.
    Step,
    /// A step of the collection that will be due soon, while nothing runs.
    Idle,
}

impl Collect {
    /// What a safepoint does.
    pub(crate) fn at_safepoint(vm: &Loaded) -> Collect {
        match vm.gc_stress {
            true => Collect::All,
            false => Collect::Step,
        }
    }
}

/// Collects garbage. The roots are the constants, the globals, the
/// interpreter segments (`seg` and the ones below it) and `extra`.
/// Returns whether there was anything to do ([`Collect::Idle`]).
pub(crate) fn collect(
    vm: &Loaded,
    heap: &mut Heap,
    globals: &[Raw],
    seg: &Outer<'_>,
    extra: &[&[Raw]],
    how: Collect,
) -> bool {
    let roots = |m: &mut crate::runtime::Marker<'_>| {
        for &s in &vm.strings {
            // SAFETY: marked values are live objects or below `MIN_ADDRESS`.
            unsafe { m.mark(s) };
        }
        for &g in &vm.ptr_globals {
            // SAFETY: marked values are live objects or below `MIN_ADDRESS`.
            unsafe { m.mark(globals[g as usize]) };
        }
        let mut next = Some(seg);
        while let Some(s) = next {
            let mut frame = |func: u32, base: usize| {
                for &r in &vm.prog.funcs[func as usize].ptr_regs {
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
    match how {
        Collect::All => heap.collect(roots),
        Collect::Step => heap.step(roots),
        Collect::Idle => return heap.idle_step(roots),
    }
    true
}
