//! Helpers for calls, of the program and of the host.

use tsl_bytecode::Program;
use tsl_runtime::{
    aux_of, is_nullish,
    native::{pending, VmCtx},
    type_id_of, Raw, RuntimeError,
};

use super::{dynamic::call_iface_dyn, env, frames::push_native_frames, raise, safepoint};
use crate::{
    enter::{native_stack_limit, State, Unwind, MAX_REENTRIES, RED_ZONE, RUN_FRAME, STACK_SEGMENT},
    fields::{itable, set_field},
    host::call_host_fn,
    run::run,
    HostCx, HostFn,
};

pub(super) unsafe extern "C" fn call_host(
    ctx: *mut VmCtx,
    host: u32,
    args: *const u64,
    n: u32,
) -> u64 {
    unsafe {
        let e = env(ctx);
        let argv = std::slice::from_raw_parts(args, n as usize);
        let sig = &e.vm.prog.hosts[host as usize];
        let returns_ref = sig.ret.is_some_and(|t| t.is_ref());
        // The host may call back into TypeScript (and collect garbage)
        // while it holds its reference arguments: the caller's frame need
        // not keep them, so they are pinned for the call.
        let pinned: Vec<u32> = {
            let mut pins = e.vm.pins.lock().expect("pins");
            sig.params
                .iter()
                .zip(argv)
                .filter(|(t, v)| t.is_ref() && !is_nullish(**v))
                .map(|(_, v)| pins.pin(*v))
                .collect()
        };
        let result = call_host_raw(ctx, host, argv);
        if !pinned.is_empty() {
            let mut pins = env(ctx).vm.pins.lock().expect("pins");
            for slot in pinned {
                pins.unpin(slot);
            }
        }
        match result {
            Ok(v) => {
                safepoint(ctx, if returns_ref { v } else { 0 });
                v
            }
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}

/// Calls host function `host`.
///
/// # Safety
///
/// As for [`env`].
pub(crate) unsafe fn call_host_raw(
    ctx: *mut VmCtx,
    host: u32,
    args: &[u64],
) -> Result<Raw, RuntimeError> {
    unsafe {
        let e = env(ctx);
        let prog: &Program = &e.vm.prog;
        let hosts: &[HostFn] = &e.vm.hosts;
        let mut cx = HostCx::new(ctx);
        call_host_fn(
            &hosts[host as usize],
            &mut cx,
            args,
            &prog.hosts[host as usize].name,
        )
    }
}

/// Calls function `callee`: natively compiled functions directly, others
/// in a new run of the interpreter.
///
/// # Safety
///
/// As for [`env`]; `args` holds the function's parameters.
pub(crate) unsafe fn call_func(ctx: *mut VmCtx, callee: u32, args: &[u64]) -> u64 {
    unsafe {
        let e = env(ctx);
        // Tiered: a function without loops runs interpreted for its first
        // calls.
        let entry = e.vm.native.as_ref().and_then(|n| n.entry_tiered(callee));
        if let Some(entry) = entry {
            if !enter_segment(ctx) {
                raise(ctx, RuntimeError::range("maximum call stack size exceeded"));
                return 0;
            }
            let r = entry(ctx, args.as_ptr());
            leave_segment(ctx);
            return r;
        }
        let c = &mut *ctx;
        if c.reentries >= MAX_REENTRIES {
            raise(ctx, RuntimeError::range("maximum call stack size exceeded"));
            return 0;
        }
        // The native frames below the run go on the frame stack for its
        // stack traces; inside the run, no native code is innermost.
        let fbase = push_native_frames(ctx);
        if !enter_interpreter(ctx) {
            (*ctx).fstack_top = fbase;
            raise(ctx, RuntimeError::range("maximum call stack size exceeded"));
            return 0;
        }
        let e = env(ctx);
        let c = &mut *ctx;
        let globals = std::slice::from_raw_parts_mut(c.globals, e.vm.prog.globals.len());
        let entered_at = c.fstack_top;
        let mut regs = Vec::new();
        let state = State {
            vm: e.vm,
            heap: &mut *e.heap,
            globals,
            data: &mut *e.data,
            limits: &mut *e.limits,
            regs: &mut regs,
            ctx,
            outer: Some(&e.seg),
            entered_at: Some(entered_at),
        };
        // Each nested run uses the machine stack; continue on a new stack
        // segment when little is left, and let native code called from the
        // run use the segment it runs on.
        let result = stacker::maybe_grow(RED_ZONE * 2 + RUN_FRAME, STACK_SEGMENT, || {
            let c = &mut *ctx;
            let saved_limit = c.stack_limit;
            c.stack_limit = native_stack_limit();
            c.reentries += 1;
            let r = run(state, callee, args);
            let c = &mut *ctx;
            c.reentries -= 1;
            c.stack_limit = saved_limit;
            r
        });
        leave_interpreter(ctx);
        (*ctx).fstack_top = fbase;
        match result {
            Ok(v) => v.unwrap_or(0),
            Err(Unwind::Thrown(exc)) => {
                env(ctx).thrown = exc;
                (*ctx).pending = pending::THROWN;
                0
            }
            Err(Unwind::Error(err)) => {
                raise(ctx, err);
                0
            }
        }
    }
}

pub(super) unsafe extern "C" fn call(ctx: *mut VmCtx, func: u32, args: *const u64, n: u32) -> u64 {
    unsafe { call_func(ctx, func, std::slice::from_raw_parts(args, n as usize)) }
}

pub(super) unsafe extern "C" fn call_virtual(
    ctx: *mut VmCtx,
    slot: u32,
    args: *const u64,
    n: u32,
) -> u64 {
    unsafe {
        let e = env(ctx);
        let args = std::slice::from_raw_parts(args, n as usize);
        let class = type_id_of(args[0]) - e.vm.first_class;
        let callee = e.vm.prog.classes[class as usize].vtable[slot as usize];
        call_func(ctx, callee, args)
    }
}

pub(super) unsafe extern "C" fn call_iface(
    ctx: *mut VmCtx,
    iface: u32,
    method: u32,
    args: *const u64,
    n: u32,
) -> u64 {
    unsafe {
        let e = env(ctx);
        let args = std::slice::from_raw_parts(args, n as usize);
        let Some(t) = itable(&e.vm.prog, e.heap, args[0], e.vm.first_class, iface as u16) else {
            return call_iface_dyn(ctx, iface, method, args);
        };
        let callee = t.methods[method as usize];
        call_func(ctx, callee, args)
    }
}

pub(super) unsafe extern "C" fn call_closure(ctx: *mut VmCtx, args: *const u64, n: u32) -> u64 {
    unsafe {
        let args = std::slice::from_raw_parts(args, n as usize);
        call_func(ctx, aux_of(args[0]), args)
    }
}

pub(super) unsafe extern "C" fn new_closure(
    ctx: *mut VmCtx,
    func: u32,
    caps: *const u64,
    n: u32,
) -> u64 {
    unsafe {
        let e = env(ctx);
        let ty = e.vm.closure_types[func as usize].expect("closure function");
        let obj = e.heap.alloc_object_aux(ty, 8 + 8 * n, func);
        for (k, &v) in std::slice::from_raw_parts(caps, n as usize)
            .iter()
            .enumerate()
        {
            set_field::<u64>(obj, 8 + 8 * k as u16, v);
        }
        safepoint(ctx, obj)
    }
}

/// Before the runtime calls native code: saves the innermost native
/// segment (if any) on the segment stack. False when it is full.
///
/// # Safety
///
/// `ctx` must be the machine's context.
pub(crate) unsafe fn enter_segment(ctx: *mut VmCtx) -> bool {
    unsafe {
        let c = &mut *ctx;
        if c.segs_top >= c.segs_cap {
            return false;
        }
        *c.segs.add(c.segs_top as usize) = std::mem::take(&mut c.exit_fp);
        c.segs_top += 1;
        true
    }
}

/// After the native code called by [`enter_segment`] returned.
///
/// # Safety
///
/// As for [`enter_segment`].
pub(crate) unsafe fn leave_segment(ctx: *mut VmCtx) {
    unsafe {
        let c = &mut *ctx;
        c.segs_top -= 1;
        c.exit_fp = *c.segs.add(c.segs_top as usize);
    }
}

/// Before native code runs the interpreter: saves the innermost native
/// segment followed by a boundary (its frames are on the frame stack for
/// the run). False when the segment stack is full.
///
/// # Safety
///
/// As for [`enter_segment`].
unsafe fn enter_interpreter(ctx: *mut VmCtx) -> bool {
    unsafe {
        let c = &mut *ctx;
        if c.segs_top + 2 > c.segs_cap {
            return false;
        }
        *c.segs.add(c.segs_top as usize) = std::mem::take(&mut c.exit_fp);
        *c.segs.add(c.segs_top as usize + 1) = 0;
        c.segs_top += 2;
        true
    }
}

/// Undoes [`enter_interpreter`].
///
/// # Safety
///
/// As for [`enter_segment`].
unsafe fn leave_interpreter(ctx: *mut VmCtx) {
    unsafe {
        let c = &mut *ctx;
        c.segs_top -= 2;
        c.exit_fp = *c.segs.add(c.segs_top as usize);
    }
}
