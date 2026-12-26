//! Runtime helpers called by natively compiled code.
//!
//! While native code runs, [`VmCtx::env`] points to an [`Env`] built by the
//! interpreter from its own state. Helpers allocate on the heap, collect
//! garbage (roots: the interpreter's frames, the native shadow stack, the
//! globals and constants) and record errors for the interpreter to raise.

use std::ffi::c_void;

use tsl_bytecode::{PrimKind, Program, TypeTest};
use tsl_runtime::{
    array_pop, array_set, aux_of, is_nullish,
    native::{pending, type_test as tt, Helper, HelperTable, NativeCode, VmCtx},
    num, str_cmp, type_id_of, ElemLayout, ErrorKind, GcTypeId, Heap, Raw, RuntimeError, ValueKind,
};

use crate::{
    array_index_error, call_host_fn, collect, fill_stack, has_stack, instance_of, is_closure_type,
    itable, make_error, native_stack_limit, no_itable, outer_names, run, set_field, union_to_str,
    union_truthy, value_eq, HostCx, HostData, HostFn, Outer, State, Unwind, MAX_REENTRIES,
    RED_ZONE, RUN_FRAME, STACK_SEGMENT,
};

/// The interpreter state reachable from native code.
pub(crate) struct Env<'a> {
    pub prog: &'a Program,
    pub heap: &'a mut Heap,
    pub ptr_globals: &'a [u32],
    pub strings: &'a [Raw],
    pub hosts: &'a [HostFn],
    pub data: &'a mut HostData,
    pub pins: &'a crate::SharedPins,
    pub limits: &'a mut crate::Limits,
    /// The interpreter frames below the native code.
    pub seg: Outer<'a>,
    pub class_types: &'a [GcTypeId],
    pub first_class: u32,
    pub closure_types: &'a [Option<GcTypeId>],
    pub closure_range: (u32, u32),
    pub native: &'a Option<NativeCode>,
    pub gc_stress: bool,
    /// The error recorded with [`pending::ERROR`].
    pub error: Option<RuntimeError>,
    /// The error object recorded with [`pending::THROWN`].
    pub thrown: Raw,
}

impl Env<'_> {
    pub fn as_ptr(&mut self) -> *mut c_void {
        self as *mut Self as *mut c_void
    }
}

/// The interpreter state of running native code.
///
/// # Safety
///
/// `ctx` must be the context of running native code, with `env` set. Each
/// call makes a new exclusive reference: one obtained earlier must not be
/// used after another call (directly or through a helper taking `ctx`, such
/// as [`raise`] or [`safepoint`]); take a fresh one instead.
pub(crate) unsafe fn env<'a>(ctx: *mut VmCtx) -> &'a mut Env<'a> {
    // SAFETY: guaranteed by the caller.
    unsafe { &mut *((*ctx).env as *mut Env<'a>) }
}

/// Records `err` as the pending error.
///
/// # Safety
///
/// As for [`env`].
unsafe fn raise(ctx: *mut VmCtx, err: RuntimeError) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        (*ctx).pending = if err.is_uncatchable() {
            pending::INTERRUPTED
        } else {
            pending::ERROR
        };
        env(ctx).error = Some(err);
    }
}

/// Collects garbage if needed. `fresh` is a new object that is not yet
/// stored anywhere (or 0).
///
/// # Safety
///
/// As for [`env`].
unsafe fn safepoint(ctx: *mut VmCtx, fresh: Raw) -> Raw {
    // SAFETY: guaranteed by the caller; native code is paused in this
    // helper, so the globals and the shadow stack are not being written.
    unsafe {
        let e = env(ctx);
        if e.gc_stress || e.heap.should_collect() {
            let c = &*ctx;
            let globals = std::slice::from_raw_parts(c.globals, e.prog.globals.len());
            let roots = native_roots(ctx, e.native.as_ref());
            let pins = e.pins.lock().expect("pins");
            collect(
                e.prog,
                e.heap,
                globals,
                e.ptr_globals,
                e.strings,
                &e.seg,
                &[&roots, &[fresh], pins.slots()],
                e.gc_stress,
            );
            drop(pins);
            e.limits.after_gc(e.heap, &mut *ctx);
        }
    }
    fresh
}

/// The value of a helper that may fail: after a safepoint, or 0 with the
/// error recorded.
///
/// # Safety
///
/// As for [`env`].
unsafe fn checked(ctx: *mut VmCtx, r: Result<Raw, RuntimeError>) -> Raw {
    // SAFETY: guaranteed by the caller.
    unsafe {
        match r {
            Ok(v) => safepoint(ctx, v),
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}

// SAFETY (all helpers): native code passes its own context, and references
// that are live objects of the heap of the right kind (the type checker
// guarantees the kinds); the context's `env` is set by the interpreter for
// the duration of the native call.

unsafe extern "C" fn concat(ctx: *mut VmCtx, parts: *const u64, n: u32, kinds: u64) -> u64 {
    unsafe {
        let parts = std::slice::from_raw_parts(parts, n as usize);
        let r = env(ctx).heap.concat(parts, kinds);
        checked(ctx, r)
    }
}

unsafe extern "C" fn prim_to_str(ctx: *mut VmCtx, kind: u32, v: u64) -> u64 {
    unsafe {
        // `kind` is a primitive tag; `Heap::prim_string` takes it plus 1.
        let s = env(ctx).heap.prim_string(kind as u64 + 1, v);
        safepoint(ctx, s)
    }
}

unsafe extern "C" fn union_to_str_h(ctx: *mut VmCtx, v: u64) -> u64 {
    unsafe {
        let s = union_to_str(env(ctx).heap, v);
        safepoint(ctx, s)
    }
}

unsafe extern "C" fn union_truthy_h(ctx: *mut VmCtx, v: u64) -> u32 {
    unsafe { union_truthy(env(ctx).heap, v) as u32 }
}

unsafe extern "C" fn str_to_f64(s: u64) -> f64 {
    unsafe { tsl_runtime::string::str_number(s) }
}

unsafe extern "C" fn str_cmp_h(a: u64, b: u64) -> i32 {
    unsafe { str_cmp(a, b) as i32 }
}

unsafe extern "C" fn hash_str_h(s: u64) -> u32 {
    unsafe { tsl_runtime::string::hash_str(s) }
}

unsafe extern "C" fn parse_int_h(s: u64, radix: f64) -> f64 {
    unsafe { tsl_runtime::parse_int_raw(s, radix) }
}

unsafe extern "C" fn regex_exec_parts_h(
    ctx: *mut VmCtx,
    handle: f64,
    text: u64,
    start: f64,
    sticky: u32,
    out_span: u64,
) -> u64 {
    unsafe {
        let r = env(ctx)
            .heap
            .regex_exec_parts(handle, text, start, sticky != 0, out_span);
        checked(ctx, r)
    }
}

unsafe extern "C" fn str_code_unit(ctx: *mut VmCtx, s: u64, i: f64) -> f64 {
    unsafe { env(ctx).heap.char_code_at(s, i) }
}

unsafe extern "C" fn str_code_point_str(ctx: *mut VmCtx, s: u64, i: i32) -> u64 {
    unsafe {
        let r = env(ctx).heap.code_point_string(s, i);
        checked(ctx, r)
    }
}

unsafe extern "C" fn str_char_len(ctx: *mut VmCtx, s: u64, i: i32) -> i32 {
    unsafe {
        match env(ctx).heap.code_point_len(s, i) {
            Ok(n) => n,
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}

unsafe extern "C" fn str_index(ctx: *mut VmCtx, s: u64, x: f64) -> u64 {
    unsafe {
        let r = env(ctx).heap.str_index(s, x);
        checked(ctx, r)
    }
}

unsafe extern "C" fn index_fail(ctx: *mut VmCtx, x: f64) {
    unsafe {
        raise(
            ctx,
            RuntimeError::range(format!(
                "index {} is not a valid integer index",
                num::f64_to_string(x)
            )),
        )
    }
}

unsafe extern "C" fn array_new(
    ctx: *mut VmCtx,
    size: u32,
    is_ref: u32,
    prim: u32,
    items: *const u64,
    n: u32,
    ty: u32,
) -> u64 {
    unsafe {
        let layout = ElemLayout {
            size: size as u8,
            is_ref: is_ref != 0,
            prim: prim as u8,
        };
        let heap = &mut env(ctx).heap;
        let arr = heap.alloc_array(layout, n);
        tsl_runtime::set_array_type(arr, heap.array_type_id(ty));
        for (k, &v) in std::slice::from_raw_parts(items, n as usize)
            .iter()
            .enumerate()
        {
            array_set(arr, k as i64, v);
        }
        safepoint(ctx, arr)
    }
}

unsafe extern "C" fn array_tag(ctx: *mut VmCtx, arr: u64, ty: u32) {
    unsafe {
        let heap = &env(ctx).heap;
        tsl_runtime::set_array_type(arr, heap.array_type_id(ty));
    }
}

unsafe extern "C" fn array_store_check(ctx: *mut VmCtx, arr: u64, index: i32, v: u64, ty: u32) {
    unsafe {
        let e = env(ctx);
        if let Err(err) = crate::dynamic::array_store_check(
            e.heap,
            e.prog,
            e.first_class,
            arr,
            index as i64,
            v,
            ty,
        ) {
            raise(ctx, err);
        }
    }
}

unsafe extern "C" fn array_index_fail(ctx: *mut VmCtx, arr: u64, index: i64) {
    unsafe { raise(ctx, array_index_error(arr, index)) }
}

unsafe extern "C" fn array_set_slow(ctx: *mut VmCtx, arr: u64, index: i64, v: u64) {
    unsafe {
        if env(ctx).heap.array_set_shaded(arr, index, v) {
            return;
        }
        match env(ctx).heap.array_set_grow(arr, index, v) {
            Ok(true) => {
                safepoint(ctx, 0);
            }
            Ok(false) => raise(ctx, array_index_error(arr, index)),
            Err(e) => raise(ctx, e),
        }
    }
}

unsafe extern "C" fn array_push(ctx: *mut VmCtx, arr: u64, v: u64) -> u32 {
    unsafe {
        let len = match env(ctx).heap.array_push(arr, v) {
            Ok(len) => len,
            Err(e) => {
                raise(ctx, e);
                return 0;
            }
        };
        safepoint(ctx, 0);
        len
    }
}

unsafe extern "C" fn array_pop_h(ctx: *mut VmCtx, arr: u64) -> u64 {
    unsafe {
        match array_pop(arr) {
            Some(v) => v,
            // (An empty array gives `undefined`.)
            None => match tsl_runtime::missing_elem(tsl_runtime::layout_of(arr).prim) {
                Some(m) => m,
                None => {
                    raise(ctx, RuntimeError::nullish());
                    0
                }
            },
        }
    }
}

unsafe extern "C" fn new_object(ctx: *mut VmCtx, class: u32) -> u64 {
    unsafe {
        let e = env(ctx);
        let c = &e.prog.classes[class as usize];
        let obj = e.heap.alloc_object(e.class_types[class as usize], c.size);
        crate::init_fields(obj, &c.init);
        safepoint(ctx, obj)
    }
}

unsafe extern "C" fn null_fail(ctx: *mut VmCtx, value: u64, what: u32, name: u32, index: f64) {
    use tsl_runtime::null_use as null_key;
    unsafe {
        let key = match (what >> 2) as u8 {
            null_key::KEY_NAME => Some(env(ctx).prog.strings[name as usize].clone()),
            null_key::KEY_INDEX_I32 | null_key::KEY_INDEX_F64 => {
                Some(tsl_runtime::num::f64_to_string(index))
            }
            _ => None,
        };
        raise(
            ctx,
            RuntimeError::null_use(value, (what & 3) as u8, key.as_deref()),
        )
    }
}

unsafe extern "C" fn instance_of_h(ctx: *mut VmCtx, obj: u64, class: u32) -> u32 {
    unsafe {
        let e = env(ctx);
        instance_of(
            e.prog,
            obj,
            e.first_class,
            e.prog.classes.len() as u32,
            class,
        ) as u32
    }
}

unsafe extern "C" fn iface_get(ctx: *mut VmCtx, obj: u64, iface: u32, member: u32) -> u64 {
    unsafe {
        let e = env(ctx);
        match crate::iface_read(
            e.prog,
            e.heap,
            e.first_class,
            obj,
            iface as u16,
            member as u16,
        ) {
            Ok(Some(v)) => v,
            Ok(None) => iface_get_dyn(ctx, obj, iface, member),
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}

unsafe extern "C" fn iface_set(ctx: *mut VmCtx, obj: u64, iface: u32, member: u32, v: u64) {
    unsafe {
        let e = env(ctx);
        let r = crate::iface_write(
            e.prog,
            e.heap,
            e.first_class,
            obj,
            iface as u16,
            member as u16,
            v,
        );
        match r {
            Ok(true) => {}
            Ok(false) => iface_set_dyn(ctx, obj, iface, member, v),
            Err(err) => raise(ctx, err),
        }
    }
}

unsafe extern "C" fn intrinsic(ctx: *mut VmCtx, op: u32, args: *const u64, n: u32) -> u64 {
    unsafe {
        let e = env(ctx);
        let args = std::slice::from_raw_parts(args, n as usize);
        let console = e
            .data
            .get_mut(&std::any::TypeId::of::<tsl_runtime::Console>())
            .and_then(|b| b.downcast_mut::<tsl_runtime::Console>());
        let op = tsl_runtime::Intrinsic::ALL[op as usize];
        let result = match crate::json::program_intrinsic(op, e.heap, e.prog, e.first_class, args) {
            Some(r) => r,
            None => e.heap.intrinsic(op, args, console),
        };
        match result {
            // Only a reference result is a root at the safepoint.
            Ok(v) if crate::json::returns_ref(op, e.prog, args) => safepoint(ctx, v),
            Ok(v) => {
                safepoint(ctx, 0);
                v
            }
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}

unsafe extern "C" fn math(op: u32, a: f64, b: f64) -> f64 {
    tsl_mir::eval_math(tsl_mir::MathOp::ALL[op as usize], a, b)
}

/// The write barrier of generated code.
unsafe extern "C" fn shade(ctx: *mut VmCtx, v: u64) {
    // SAFETY: `ctx` is the running machine's context.
    unsafe { env(ctx).heap.shade(v) }
}

unsafe extern "C" fn box_new(ctx: *mut VmCtx, is_ref: u32) -> u64 {
    unsafe {
        let b = env(ctx).heap.alloc_box(is_ref != 0);
        safepoint(ctx, b)
    }
}

unsafe extern "C" fn box_prim(ctx: *mut VmCtx, kind: u32, v: u64) -> u64 {
    unsafe {
        let b = env(ctx).heap.alloc_prim(kind as u8, v);
        safepoint(ctx, b)
    }
}

unsafe extern "C" fn typeof_prim(ctx: *mut VmCtx, kind: u32, v: u64) -> u64 {
    unsafe {
        let tag = crate::prim_typeof(PrimKind::ALL[kind as usize], v);
        let s = env(ctx).heap.alloc_str(tag);
        safepoint(ctx, s)
    }
}

unsafe extern "C" fn type_test(ctx: *mut VmCtx, v: u64, test: u32, arg: u32) -> u32 {
    let test = match test {
        tt::PRIM => TypeTest::Prim(PrimKind::ALL[arg as usize]),
        tt::NUMBER => TypeTest::Number,
        tt::STR => TypeTest::Str,
        tt::ARRAY => TypeTest::Array,
        tt::REF_ARRAY => TypeTest::RefArray,
        tt::FUNCTION => TypeTest::Function,
        tt::FN_TYPE => TypeTest::FnType(arg),
        tt::TYPE_OF => TypeTest::TypeOf(tsl_mir::TypeOfTag::ALL[arg as usize]),
        tt::CLASS => TypeTest::Class(arg),
        tt::IFACE => TypeTest::Iface(arg),
        _ => TypeTest::Object,
    };
    unsafe {
        let e = env(ctx);
        crate::type_test(e.prog, e.heap, e.first_class, e.closure_range, v, test) as u32
    }
}

unsafe extern "C" fn type_of(ctx: *mut VmCtx, v: u64) -> u64 {
    unsafe {
        let e = env(ctx);
        let tag = crate::typeof_tag(e.prog, e.first_class, e.heap.kind_of(v), e.closure_range);
        let s = e.heap.alloc_str(tag);
        safepoint(ctx, s)
    }
}

unsafe extern "C" fn value_eq_h(ctx: *mut VmCtx, a: u64, b: u64) -> u32 {
    unsafe { value_eq(env(ctx).heap, a, b) as u32 }
}

unsafe extern "C" fn call_host(ctx: *mut VmCtx, host: u32, args: *const u64, n: u32) -> u64 {
    unsafe {
        let e = env(ctx);
        let argv = std::slice::from_raw_parts(args, n as usize);
        let sig = &e.prog.hosts[host as usize];
        let returns_ref = sig.ret.is_some_and(|t| t.is_ref());
        // The host may call back into TypeScript (and collect garbage)
        // while it holds its reference arguments: the caller's frame need
        // not keep them, so they are pinned for the call.
        let pinned: Vec<u32> = {
            let mut pins = e.pins.lock().expect("pins");
            sig.params
                .iter()
                .zip(argv)
                .filter(|(t, v)| t.is_ref() && !is_nullish(**v))
                .map(|(_, v)| pins.pin(*v))
                .collect()
        };
        let result = call_host_raw(ctx, host, argv);
        if !pinned.is_empty() {
            let mut pins = env(ctx).pins.lock().expect("pins");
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
        let prog: &Program = e.prog;
        let hosts: &[HostFn] = e.hosts;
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
        let entry = e.native.as_ref().and_then(|n| n.entry_tiered(callee));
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
        let globals = std::slice::from_raw_parts_mut(c.globals, e.prog.globals.len());
        let entered_at = c.fstack_top;
        let mut regs = Vec::new();
        let state = State {
            prog: e.prog,
            heap: &mut *e.heap,
            globals,
            ptr_globals: e.ptr_globals,
            strings: e.strings,
            hosts: e.hosts,
            data: &mut *e.data,
            pins: e.pins,
            limits: &mut *e.limits,
            regs: &mut regs,
            gc_stress: e.gc_stress,
            class_types: e.class_types,
            first_class: e.first_class,
            closure_types: e.closure_types,
            closure_range: e.closure_range,
            native: e.native,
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

unsafe extern "C" fn call(ctx: *mut VmCtx, func: u32, args: *const u64, n: u32) -> u64 {
    unsafe { call_func(ctx, func, std::slice::from_raw_parts(args, n as usize)) }
}

unsafe extern "C" fn call_virtual(ctx: *mut VmCtx, slot: u32, args: *const u64, n: u32) -> u64 {
    unsafe {
        let e = env(ctx);
        let args = std::slice::from_raw_parts(args, n as usize);
        let class = type_id_of(args[0]) - e.first_class;
        let callee = e.prog.classes[class as usize].vtable[slot as usize];
        call_func(ctx, callee, args)
    }
}

unsafe extern "C" fn call_iface(
    ctx: *mut VmCtx,
    iface: u32,
    method: u32,
    args: *const u64,
    n: u32,
) -> u64 {
    unsafe {
        let e = env(ctx);
        let args = std::slice::from_raw_parts(args, n as usize);
        let Some(t) = itable(e.prog, e.heap, args[0], e.first_class, iface as u16) else {
            return call_iface_dyn(ctx, iface, method, args);
        };
        let callee = t.methods[method as usize];
        call_func(ctx, callee, args)
    }
}

unsafe extern "C" fn call_closure(ctx: *mut VmCtx, args: *const u64, n: u32) -> u64 {
    unsafe {
        let args = std::slice::from_raw_parts(args, n as usize);
        call_func(ctx, aux_of(args[0]), args)
    }
}

unsafe extern "C" fn new_closure(ctx: *mut VmCtx, func: u32, caps: *const u64, n: u32) -> u64 {
    unsafe {
        let e = env(ctx);
        let ty = e.closure_types[func as usize].expect("closure function");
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

/// Formatted frames (`func (file:line)`) from the innermost native frame on
/// the frame stack down to the bottom of the call stack. When `top_loc != 0`,
/// it overrides the source location of the innermost walked native frame (used
/// by `tsl_catch` landing pads).
///
/// # Safety
///
/// As for [`env`].
unsafe fn chain_names(ctx: *mut VmCtx, top_loc: u32, out: &mut Vec<String>) {
    unsafe {
        let fbase = push_native_frames_with_loc(ctx, top_loc);
        let e = env(ctx);
        let prog: &Program = &*(e.prog as *const Program);
        outer_names(prog, ctx, Some((*ctx).fstack_top), Some(&e.seg), out);
        (*ctx).fstack_top = fbase;
    }
}

/// Pushes the `(func, loc)` entries of the innermost native frames onto the
/// frame stack, outermost first: the frames of the native segment suspended in
/// the current helper call and of the native segments directly below it
/// (down to the interpreter or the host). Returns the old frame stack top,
/// to be restored afterwards.
///
/// # Safety
///
/// As for [`env`].
pub(crate) unsafe fn push_native_frames(ctx: *mut VmCtx) -> u32 {
    unsafe { push_native_frames_with_loc(ctx, 0) }
}

unsafe fn push_native_frames_with_loc(ctx: *mut VmCtx, top_loc: u32) -> u32 {
    unsafe {
        let c = &mut *ctx;
        let top = c.fstack_top;
        if let Some(native) = env(ctx).native.as_ref() {
            let c = &*ctx;
            let mut frames = Vec::new();
            let mut exit = c.exit_fp;
            let mut k = c.segs_top as usize;
            let mut is_top = true;
            loop {
                native.walk_frames(exit, |frame| {
                    let loc = if is_top && top_loc != 0 {
                        top_loc
                    } else {
                        native.loc_at(&frame)
                    };
                    is_top = false;
                    frames.push(tsl_runtime::native::pack_frame(frame.func, loc));
                });
                if k == 0 {
                    break;
                }
                k -= 1;
                exit = *c.segs.add(k);
                if exit == 0 {
                    break;
                }
            }
            let c = &mut *ctx;
            for entry in frames.into_iter().rev() {
                if c.fstack_top < c.fstack_cap {
                    *c.fstack.add(c.fstack_top as usize) = entry;
                    c.fstack_top += 1;
                }
            }
        }
        top
    }
}

/// The references held by suspended native frames: those of the native
/// segment suspended in the current helper call and of every native
/// segment on the segment stack.
///
/// # Safety
///
/// `ctx` must be the machine's context, with the native frames suspended
/// in calls (the runtime is running).
pub(crate) unsafe fn native_roots(ctx: *const VmCtx, native: Option<&NativeCode>) -> Vec<u64> {
    let mut roots = Vec::new();
    let Some(native) = native else { return roots };
    // SAFETY: guaranteed by the caller.
    unsafe {
        let c = &*ctx;
        let segs = std::slice::from_raw_parts(c.segs, c.segs_top as usize);
        for &exit in std::iter::once(&c.exit_fp).chain(segs) {
            native.walk_frames(exit, |frame| {
                native.frame_roots(&frame, |r| roots.push(r));
            });
        }
    }
    roots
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

unsafe extern "C" fn checked_cast(ctx: *mut VmCtx, v: u64, t: u32) -> u64 {
    unsafe {
        let e = env(ctx);
        let target = &e.prog.casts[t as usize];
        match crate::dynamic::checked_cast(e.heap, e.prog, e.first_class, v, target) {
            Ok(r) => {
                let is_ref = !matches!(target, tsl_mir::CastTarget::Prim(_));
                safepoint(ctx, if is_ref { r } else { 0 });
                r
            }
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}

unsafe extern "C" fn dyn_get(ctx: *mut VmCtx, obj: u64, name: u32, ic: u32) -> u64 {
    unsafe {
        let e = env(ctx);
        let name = &e.prog.strings[name as usize];
        let r = dyn_get_ic(ctx, obj, name, ic);
        if (*ctx).pending != 0 {
            return 0;
        }
        safepoint(ctx, r)
    }
}

/// Property `name` of `obj` as JavaScript reads it, through cache `ic`.
/// Errors are left pending.
///
/// # Safety
///
/// As for [`dyn_call`].
pub(crate) unsafe fn dyn_get_ic(ctx: *mut VmCtx, obj: u64, name: &str, ic: u32) -> u64 {
    unsafe {
        let e = env(ctx);
        match crate::dynamic::dyn_get_field(e.heap, e.prog, e.first_class, obj, name, ic) {
            Some(v) => v,
            None => dyn_prop_named(ctx, obj, name),
        }
    }
}

/// Calls `args[0]` (an `any` value), or its method `name`, with the other
/// arguments converted to the parameter types; returns the result as
/// `any`. Errors are left pending.
///
/// # Safety
///
/// As for [`env`]; the arguments are `any` values.
pub(crate) unsafe fn dyn_call(ctx: *mut VmCtx, name: Option<&str>, args: &[u64]) -> u64 {
    unsafe {
        // `reflect.callMethod(o, name, ...)`: the method name is the
        // second argument, a string (`tsl_mir::DYN_METHOD_NAME`).
        if name == Some(tsl_mir::DYN_METHOD_NAME) {
            if args.len() < 2 || env(ctx).heap.kind_of(args[1]) != ValueKind::Str {
                raise(
                    ctx,
                    RuntimeError::new(ErrorKind::TypeError, "a method name must be a string"),
                );
                return 0;
            }
            let method = tsl_runtime::str_ref(args[1]).into_owned();
            let mut rest = Vec::with_capacity(args.len() - 1);
            rest.push(args[0]);
            rest.extend_from_slice(&args[2..]);
            return dyn_call(ctx, Some(&method), &rest);
        }
        if name == Some(tsl_mir::DYN_GET_NAME) && args.len() == 2 {
            return dyn_prop(ctx, args[0], args[1]);
        }
        if name == Some(tsl_mir::DYN_SET_NAME) && args.len() == 3 {
            return dyn_assign(ctx, args[0], args[1], args[2]);
        }
        let e = env(ctx);
        let prog: &Program = e.prog;
        let callee = args[0];
        let kind = e.heap.kind_of(callee);
        let type_error = |ctx, m: String| {
            raise(ctx, RuntimeError::new(ErrorKind::TypeError, m));
            0
        };
        // A function-valued property of the value's dynamic area (design
        // doc 11.17), when its class has no such member.
        let mut callee = callee;
        let mut kind = kind;
        // (Most calls: a method the class has.)
        let own_method = name.and_then(|n| {
            let class = (type_id_of_object(kind)?).checked_sub(e.first_class)?;
            let class = prog.classes.get(class as usize)?;
            let (_, slot) = class.methods.iter().find(|m| m.0 == n)?;
            Some(class.vtable[*slot as usize])
        });
        if let (Some(n), ValueKind::Object(_) | ValueKind::Array, None) = (name, kind, own_method) {
            if !e.heap.is_dyn(callee) && !class_has_member(prog, e.first_class, kind, n) {
                if let Some(f) = crate::dynamic::ext_data(e.heap, callee, n) {
                    if matches!(e.heap.kind_of(f), ValueKind::Object(t) if is_closure_type(e.closure_range, t))
                    {
                        callee = f;
                        kind = e.heap.kind_of(f);
                    }
                }
            }
        }
        // A method of a dynamic object is a function-valued property.
        if let (Some(n), ValueKind::Object(_)) = (name, kind) {
            if e.heap.is_dyn(callee) {
                match crate::dynamic::dyn_get(e.heap, prog, e.first_class, callee, n, u32::MAX) {
                    Ok(f) => {
                        callee = f;
                        kind = e.heap.kind_of(f);
                    }
                    Err(err) => {
                        raise(ctx, err);
                        return 0;
                    }
                }
                if !matches!(kind, ValueKind::Object(t) if is_closure_type(e.closure_range, t)) {
                    return type_error(ctx, format!("`{n}` is not a function"));
                }
            }
        }
        // A function with properties (an object whose function is its
        // `#call` field): its function.
        if let (None, ValueKind::Object(t)) = (name, kind) {
            if t >= e.first_class && t - e.first_class < prog.classes.len() as u32 {
                let class = &prog.classes[(t - e.first_class) as usize];
                if let Some((_, off, _, _)) = class.fields.iter().find(|f| f.0 == "#call") {
                    callee = tsl_runtime::read_ref_field(callee, *off as u16);
                    kind = e.heap.kind_of(callee);
                }
            }
        }
        let orig_name = name;
        let name = if callee != args[0] { None } else { name };
        let func = match (name, kind) {
            _ if own_method.is_some() => own_method.expect("a method"),
            (Some(n), ValueKind::Object(t))
                if t >= e.first_class && t - e.first_class < prog.classes.len() as u32 =>
            {
                let class = &prog.classes[(t - e.first_class) as usize];
                match class.methods.iter().find(|m| m.0 == n) {
                    Some((_, slot)) => class.vtable[*slot as usize],
                    None => {
                        // Also check closure-valued fields (e.g. object literal
                        // methods `n#fn` or function fields `n`).
                        let is_field = |f: &str| {
                            f.strip_prefix(n)
                                .is_some_and(|r| r.is_empty() || r == "#fn")
                        };
                        let field_val = class
                            .fields
                            .iter()
                            .find(|(fname, _, elem, _)| elem.is_ref() && is_field(fname))
                            .map(|(_, off, _, _)| tsl_runtime::read_ref_field(callee, *off as u16));
                        if let Some(fv) = field_val {
                            if let ValueKind::Object(ct) = e.heap.kind_of(fv) {
                                if is_closure_type(e.closure_range, ct) {
                                    callee = fv;
                                    aux_of(fv)
                                } else {
                                    return type_error(ctx, format!("`{n}` is not a function"));
                                }
                            } else {
                                return type_error(ctx, format!("`{n}` is not a function"));
                            }
                        } else {
                            // Any other property (an accessor, say): read,
                            // then called, as in JavaScript.
                            // A getter may collect garbage: the arguments
                            // are pinned across it.
                            let pinned: Vec<Option<u32>> = {
                                let mut pins = e.pins.lock().expect("pins");
                                args[1..]
                                    .iter()
                                    .map(|v| (!is_nullish(*v)).then(|| pins.pin(*v)))
                                    .collect()
                            };
                            let fv = dyn_prop_named(ctx, callee, n);
                            let rest: Vec<u64> = {
                                let mut pins = env(ctx).pins.lock().expect("pins");
                                pinned
                                    .iter()
                                    .zip(&args[1..])
                                    .map(|(slot, v)| match slot {
                                        Some(s) => {
                                            let now = pins.get(*s);
                                            pins.unpin(*s);
                                            now
                                        }
                                        None => *v,
                                    })
                                    .collect()
                            };
                            if (*ctx).pending != pending::NONE {
                                return 0;
                            }
                            let e = env(ctx);
                            match e.heap.kind_of(fv) {
                                ValueKind::Object(ct) if is_closure_type(e.closure_range, ct) => {
                                    let mut call = Vec::with_capacity(args.len());
                                    call.push(fv);
                                    call.extend(rest);
                                    return dyn_call(ctx, None, &call);
                                }
                                _ if fv == tsl_runtime::UNDEFINED => {
                                    return type_error(
                                        ctx,
                                        format!("`{n}` is not a method of class `{}`", class.name),
                                    )
                                }
                                _ => return type_error(ctx, format!("`{n}` is not a function")),
                            }
                        }
                    }
                }
            }
            (Some(n), k @ (ValueKind::Null | ValueKind::Undefined)) => {
                return type_error(
                    ctx,
                    format!(
                        "Cannot read properties of {} (reading '{n}')",
                        crate::dynamic::describe(k)
                    ),
                )
            }
            (Some(n), k) => {
                return type_error(
                    ctx,
                    format!("`{n}` is not a method of {}", crate::dynamic::describe(k)),
                )
            }
            (None, ValueKind::Object(t)) if is_closure_type(e.closure_range, t) => aux_of(callee),
            (None, k) => {
                return type_error(
                    ctx,
                    format!("{} is not a function", crate::dynamic::describe(k)),
                )
            }
        };
        let sig = &prog.funcs[func as usize].dyn_sig;
        let call_args = if orig_name == Some("toJSON") && sig.params.len() == 1 && args.len() == 2 {
            &args[..1]
        } else {
            args
        };
        // As in JavaScript: extra arguments are dropped, missing ones are
        // `undefined` (which any value may be at run time); a rest
        // parameter gets those from its position on, as an `any[]` (then
        // converted as the parameter is).
        let n = sig.params.len();
        let mut few = [tsl_runtime::UNDEFINED; 8];
        let mut many = Vec::new();
        let all = match few.get_mut(..n) {
            Some(all) => all,
            None => {
                many.resize(n, tsl_runtime::UNDEFINED);
                &mut many[..]
            }
        };
        let given = call_args.len().min(n);
        all[..given].copy_from_slice(&call_args[..given]);
        if sig.rest && n > 0 {
            let extra = call_args.get(n - 1..).unwrap_or(&[]);
            let e = env(ctx);
            let arr = e
                .heap
                .alloc_array(crate::dynamic::any_elem_layout(), extra.len() as u32);
            for (i, &v) in extra.iter().enumerate() {
                // SAFETY: `arr` was just allocated with this length.
                tsl_runtime::array_set(arr, i as i64, v);
            }
            all[n - 1] = arr;
        }
        if let Some(this) = all.first_mut() {
            *this = callee;
        }
        for (a, p) in all.iter_mut().zip(&sig.params).skip(1) {
            match p {
                tsl_mir::DynParam::Any => {}
                tsl_mir::DynParam::Cast(i) => {
                    let e = env(ctx);
                    match crate::dynamic::checked_cast(
                        e.heap,
                        prog,
                        e.first_class,
                        *a,
                        &prog.casts[*i as usize],
                    ) {
                        Ok(v) => *a = v,
                        Err(err) => {
                            raise(ctx, err);
                            return 0;
                        }
                    }
                }
                tsl_mir::DynParam::Unsupported => {
                    return type_error(
                        ctx,
                        format!(
                            "`{}` cannot be called by reflection (parameter type)",
                            prog.funcs[func as usize].name
                        ),
                    )
                }
            }
        }
        let r = call_func(ctx, func, all);
        if (*ctx).pending != 0 {
            return 0;
        }
        let boxed = match sig.ret {
            tsl_mir::DynRet::Void => 0,
            tsl_mir::DynRet::Prim(k) => env(ctx).heap.alloc_prim(k.tag(), r),
            tsl_mir::DynRet::Ref => r,
        };
        safepoint(ctx, boxed)
    }
}

/// The type id of an object that is not a string or an array.
fn type_id_of_object(kind: ValueKind) -> Option<u32> {
    match kind {
        ValueKind::Object(t) => Some(t),
        _ => None,
    }
}

/// Whether the class of a value of `kind` has a method or field `n`.
fn class_has_member(prog: &Program, first_class: u32, kind: ValueKind, n: &str) -> bool {
    let ValueKind::Object(t) = kind else {
        return false;
    };
    if t < first_class || t - first_class >= prog.classes.len() as u32 {
        return false;
    }
    let class = &prog.classes[(t - first_class) as usize];
    class.methods.iter().any(|m| m.0 == n)
        || class.fields.iter().any(|f| {
            f.0.strip_prefix(n)
                .is_some_and(|r| r.is_empty() || r == "#fn")
        })
}

/// `obj[key]` on `any` values as JavaScript reads it (design doc 11.17):
/// array elements, fields, getters of classes, properties of dynamic
/// objects and of dynamic areas (an accessor calls its getter). Errors
/// are left pending.
///
/// # Safety
///
/// As for [`dyn_call`].
unsafe fn dyn_prop(ctx: *mut VmCtx, obj: u64, key: u64) -> u64 {
    unsafe {
        let e = env(ctx);
        let prog: &Program = e.prog;
        if e.heap.kind_of(key) != ValueKind::Str {
            return match crate::dynamic::dyn_index(e.heap, prog, e.first_class, obj, key) {
                Ok(v) => v,
                Err(err) => {
                    raise(ctx, err);
                    0
                }
            };
        }
        let name = tsl_runtime::str_ref(key);
        let field =
            crate::dynamic::dyn_get_field(e.heap, prog, e.first_class, obj, &name, u32::MAX);
        if let Some(v) = field {
            return v;
        }
        let name = name.into_owned();
        // An array index written as a string (`for (const k in xs) xs[k]`).
        if e.heap.kind_of(obj) == ValueKind::Array {
            if let Ok(i) = name.parse::<u32>() {
                if i.to_string() == name {
                    let index = e
                        .heap
                        .alloc_prim(tsl_runtime::PRIM_F64, f64::from(i).to_bits());
                    return match crate::dynamic::dyn_index(e.heap, prog, e.first_class, obj, index)
                    {
                        Ok(v) => v,
                        Err(err) => {
                            raise(ctx, err);
                            0
                        }
                    };
                }
            }
        }
        dyn_prop_named(ctx, obj, &name)
    }
}

/// Property `name` of `obj` as JavaScript reads it (see [`dyn_prop`]).
///
/// # Safety
///
/// As for [`dyn_call`].
unsafe fn dyn_prop_named(ctx: *mut VmCtx, obj: u64, name: &str) -> u64 {
    unsafe {
        let e = env(ctx);
        let prog: &Program = e.prog;
        let kind = e.heap.kind_of(obj);
        if let ValueKind::Object(t) = kind {
            if !e.heap.is_dyn(obj)
                && t >= e.first_class
                && t - e.first_class < prog.classes.len() as u32
            {
                let class = &prog.classes[(t - e.first_class) as usize];
                if !class.fields.iter().any(|f| f.0 == name) {
                    let getter = |m: &&(String, u32)| m.0.strip_prefix("get#") == Some(name);
                    if let Some(m) = class.methods.iter().find(getter) {
                        return dyn_call(ctx, Some(&m.0), &[obj]);
                    }
                }
            }
        }
        let area = if !is_nullish(obj) && e.heap.is_dyn(obj) {
            Some(obj)
        } else if matches!(kind, ValueKind::Object(_) | ValueKind::Array)
            && !class_has_member(prog, e.first_class, kind, name)
        {
            e.heap.ext_area(obj)
        } else {
            None
        };
        if let Some(d) = area {
            if let Some(tsl_runtime::DynProp::Accessor { get, .. }) =
                e.heap.shapes().prop(tsl_runtime::dyn_shape(d), name)
            {
                return match get {
                    Some(g) => {
                        let f = tsl_runtime::array_get(tsl_runtime::dyn_slots(d), g as i64)
                            .unwrap_or(0);
                        if is_nullish(f) {
                            0
                        } else {
                            dyn_call(ctx, None, &[f])
                        }
                    }
                    None => 0,
                };
            }
        }
        let e = env(ctx);
        match crate::dynamic::dyn_get(e.heap, prog, e.first_class, obj, name, u32::MAX) {
            Ok(v) => v,
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}

/// `obj[key] = value` on `any` values (see `dynamic::dyn_set`); gives
/// `value`. Errors are left pending.
///
/// # Safety
///
/// As for [`dyn_call`].
unsafe fn dyn_assign(ctx: *mut VmCtx, obj: u64, key: u64, value: u64) -> u64 {
    unsafe {
        let e = env(ctx);
        if e.heap.kind_of(key) != ValueKind::Str {
            raise(
                ctx,
                RuntimeError::new(
                    ErrorKind::TypeError,
                    "elements cannot be set through `any` (yet)",
                ),
            );
            return 0;
        }
        let name = tsl_runtime::str_ref(key).into_owned();
        dyn_assign_named(ctx, obj, &name, value)
    }
}

/// `obj[name] = value` (see [`dyn_assign`]); gives `value`.
///
/// # Safety
///
/// As for [`dyn_call`].
unsafe fn dyn_assign_named(ctx: *mut VmCtx, obj: u64, name: &str, value: u64) -> u64 {
    unsafe {
        let e = env(ctx);
        let prog: &Program = e.prog;
        match crate::dynamic::dyn_set(e.heap, prog, e.first_class, obj, name, value) {
            Ok(crate::dynamic::SetOutcome::Done) => value,
            Ok(crate::dynamic::SetOutcome::Setter(f)) => {
                dyn_call(ctx, None, &[f, value]);
                value
            }
            Ok(crate::dynamic::SetOutcome::Method(m)) => {
                dyn_call(ctx, Some(&m), &[obj, value]);
                value
            }
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}

/// `v` (an `any` value) converted as `p` says. Errors are left pending.
///
/// # Safety
///
/// As for [`dyn_call`].
unsafe fn from_any(ctx: *mut VmCtx, v: u64, p: &tsl_mir::DynParam, what: &str) -> u64 {
    unsafe {
        let e = env(ctx);
        let prog: &Program = e.prog;
        match p {
            tsl_mir::DynParam::Any => v,
            tsl_mir::DynParam::Cast(i) => {
                match crate::dynamic::checked_cast(
                    e.heap,
                    prog,
                    e.first_class,
                    v,
                    &prog.casts[*i as usize],
                ) {
                    Ok(v) => v,
                    Err(err) => {
                        raise(ctx, err);
                        0
                    }
                }
            }
            // (A property absent from the object reads as `undefined`.)
            tsl_mir::DynParam::Unsupported
                if v == tsl_runtime::UNDEFINED || v == tsl_runtime::NULL =>
            {
                v
            }
            tsl_mir::DynParam::Unsupported => {
                raise(
                    ctx,
                    RuntimeError::new(
                        ErrorKind::TypeError,
                        format!("`{what}` cannot be read by name (its type)"),
                    ),
                );
                0
            }
        }
    }
}

/// `v` (a value of the representation `r` describes) as `any`.
fn to_any(heap: &mut tsl_runtime::Heap, r: tsl_mir::DynRet, v: u64) -> u64 {
    match r {
        tsl_mir::DynRet::Void => 0,
        tsl_mir::DynRet::Prim(k) => heap.alloc_prim(k.tag(), v),
        tsl_mir::DynRet::Ref => v,
    }
}

/// Reads field `member` of interface `iface` from `obj`, whose class has
/// no itable for it (design doc 11.17): the property of that name (a
/// field, an accessor or a property of the object's dynamic area), checked
/// to be of the field's type. Errors are left pending.
///
/// # Safety
///
/// As for [`dyn_call`]; `obj` is a live object.
pub(crate) unsafe fn iface_get_dyn(ctx: *mut VmCtx, obj: u64, iface: u32, member: u32) -> u64 {
    unsafe {
        let prog: &Program = env(ctx).prog;
        let Some(f) = prog
            .ifaces
            .get(iface as usize)
            .and_then(|m| m.fields.get(member as usize))
        else {
            raise(ctx, no_itable());
            return 0;
        };
        let v = dyn_prop_named(ctx, obj, &f.name);
        if (*ctx).pending != 0 {
            return 0;
        }
        if let Some(classes) = &f.classes {
            return fn_read(ctx, obj, v, classes, f.adapter, &f.name);
        }
        let r = from_any(ctx, v, &f.cast, &f.name);
        keep_converted(ctx, obj, &f.name, &f.cast, v, r);
        r
    }
}

/// After property `name` of `obj` (value `v`) was read by name as `r`
/// through `cast`: when the conversion made a new object (a dictionary
/// or array of another representation, from a dynamic object as from
/// `JSON.parse`), it replaces the property's value, so that later reads
/// see the same object (and writes to it are kept).
///
/// # Safety
///
/// As for [`iface_get_dyn`].
unsafe fn keep_converted(
    ctx: *mut VmCtx,
    obj: u64,
    name: &str,
    cast: &tsl_mir::DynParam,
    v: u64,
    r: u64,
) {
    unsafe {
        if r == v || (*ctx).pending != 0 || tsl_runtime::is_nullish(r) {
            return;
        }
        let e = env(ctx);
        let prog: &Program = e.prog;
        let tsl_mir::DynParam::Cast(i) = cast else {
            return;
        };
        let mut t = &prog.casts[*i as usize];
        while let tsl_mir::CastTarget::Rec(j) = t {
            t = &prog.casts[*j as usize];
        }
        if matches!(t, tsl_mir::CastTarget::Prim(_)) || !e.heap.is_dyn(obj) {
            return;
        }
        let shape = tsl_runtime::dyn_shape(obj);
        if matches!(
            e.heap.shapes().prop(shape, name),
            Some(tsl_runtime::DynProp::Data(_))
        ) {
            dyn_assign_named(ctx, obj, name, r);
        }
    }
}

/// Value `v` of property `name` of `obj`, read by name for a function
/// type (which cannot be checked): as it is from objects of `classes`,
/// whose fields of that name hold such values; otherwise `undefined` or
/// `null`, or what `adapter` makes of it (a function of the type calling
/// `v` with its arguments and result converted; for an open interface).
/// Errors are left pending.
///
/// # Safety
///
/// As for [`iface_get_dyn`].
unsafe fn fn_read(
    ctx: *mut VmCtx,
    obj: u64,
    v: u64,
    classes: &[u32],
    adapter: Option<u32>,
    name: &str,
) -> u64 {
    unsafe {
        let class = type_id_of(obj).wrapping_sub(env(ctx).first_class);
        if classes.contains(&class) || v == tsl_runtime::UNDEFINED || v == tsl_runtime::NULL {
            return v;
        }
        if let Some(f) = adapter {
            return call_func(ctx, f, &[v]);
        }
        raise(
            ctx,
            RuntimeError::new(
                ErrorKind::TypeError,
                format!("`{name}` cannot be read by name: its function type cannot be checked"),
            ),
        );
        0
    }
}

/// Writes `v` (a value of the field's type) to field `member` of
/// interface `iface` of `obj`, whose class has no itable for it: to the
/// property of that name. Errors are left pending.
///
/// # Safety
///
/// As for [`iface_get_dyn`].
pub(crate) unsafe fn iface_set_dyn(ctx: *mut VmCtx, obj: u64, iface: u32, member: u32, v: u64) {
    unsafe {
        let e = env(ctx);
        let prog: &Program = e.prog;
        let Some(f) = prog
            .ifaces
            .get(iface as usize)
            .and_then(|m| m.fields.get(member as usize))
        else {
            raise(ctx, no_itable());
            return;
        };
        let v = to_any(e.heap, f.boxed, v);
        dyn_assign_named(ctx, obj, &f.name, v);
    }
}

/// Calls method `method` of interface `iface` on `args[0]`, whose class
/// has no itable for it: the method or function-valued property of that
/// name (`get#x` / `set#x` read and write property `x`), the arguments as
/// `any` and the result checked to be of the return type. Errors are left
/// pending.
///
/// # Safety
///
/// As for [`iface_get_dyn`]; `args` are values of the parameter types.
pub(crate) unsafe fn call_iface_dyn(ctx: *mut VmCtx, iface: u32, method: u32, args: &[u64]) -> u64 {
    unsafe {
        let e = env(ctx);
        let prog: &Program = e.prog;
        let Some(m) = prog
            .ifaces
            .get(iface as usize)
            .and_then(|i| i.methods.get(method as usize))
        else {
            raise(ctx, no_itable());
            return 0;
        };
        let convert = |ctx: *mut VmCtx, r: u64, what: &str| match &m.ret {
            _ if (*ctx).pending != 0 => 0,
            Some(p) => from_any(ctx, r, p, what),
            None => 0,
        };
        if let Some(prop) = m.name.strip_prefix("get#") {
            let v = dyn_prop_named(ctx, args[0], prop);
            if let (Some(classes), 0) = (&m.classes, (*ctx).pending) {
                return fn_read(ctx, args[0], v, classes, m.adapter, prop);
            }
            let r = convert(ctx, v, prop);
            if let Some(p) = &m.ret {
                keep_converted(ctx, args[0], prop, p, v, r);
            }
            return r;
        }
        let mut all = Vec::with_capacity(args.len());
        all.push(args[0]);
        for (a, &p) in args[1..].iter().zip(&m.params) {
            all.push(to_any(e.heap, p, *a));
        }
        if let Some(prop) = m.name.strip_prefix("set#") {
            if let Some(&v) = all.get(1) {
                dyn_assign_named(ctx, args[0], prop, v);
            }
            return 0;
        }
        // (The callee gets the arguments of a rest parameter one by one, and
        // makes an array of its own type of them.)
        if let Some(rest) = m.rest.then(|| all.pop()).flatten() {
            let tag = tsl_runtime::array_prim(rest);
            for i in 0..tsl_runtime::array_len(rest) as i64 {
                let v = tsl_runtime::array_get(rest, i).unwrap_or(0);
                all.push(if tag == tsl_runtime::PRIM_REF {
                    v
                } else {
                    e.heap.alloc_prim(tag, v)
                });
            }
        }
        let r = dyn_call(ctx, Some(&m.name), &all);
        convert(ctx, r, &m.name)
    }
}

unsafe extern "C" fn dyn_call_h(ctx: *mut VmCtx, name: u32, args: *const u64, n: u32) -> u64 {
    unsafe {
        let args = std::slice::from_raw_parts(args, n as usize);
        let prog: &Program = env(ctx).prog;
        let name = (name != u32::MAX).then(|| prog.strings[name as usize].as_str());
        dyn_call(ctx, name, args)
    }
}

unsafe extern "C" fn dict_new(
    ctx: *mut VmCtx,
    size: u32,
    is_ref: u32,
    prim: u32,
    keys: u32,
    values: *const u64,
    n: u32,
) -> u64 {
    unsafe {
        let e = env(ctx);
        let layout = ElemLayout {
            size: size as u8,
            is_ref: is_ref != 0,
            prim: prim as u8,
        };
        let keys: Vec<u64> = e.prog.key_lists[keys as usize]
            .iter()
            .map(|k| e.strings[*k as usize])
            .collect();
        let values = std::slice::from_raw_parts(values, n as usize);
        let d = crate::dynamic::dict_new(e.heap, layout, &keys, values);
        safepoint(ctx, d)
    }
}

unsafe extern "C" fn dict_get_h(ctx: *mut VmCtx, d: u64, key: u64) -> u64 {
    unsafe {
        let r = crate::dynamic::dict_get(env(ctx).heap, d, key);
        safepoint(ctx, r)
    }
}

unsafe extern "C" fn dict_set_h(ctx: *mut VmCtx, d: u64, key: u64, v: u64) {
    unsafe {
        crate::dynamic::dict_set(env(ctx).heap, d, key, v);
        safepoint(ctx, 0);
    }
}

unsafe extern "C" fn dict_delete_h(ctx: *mut VmCtx, d: u64, key: u64) -> u32 {
    unsafe { tsl_runtime::dict_delete(d, env(ctx).heap.units(key)) as u32 }
}

unsafe extern "C" fn dict_has(ctx: *mut VmCtx, d: u64, key: u64) -> u32 {
    unsafe { tsl_runtime::dict_get(d, env(ctx).heap.units(key)).is_some() as u32 }
}

unsafe extern "C" fn dict_keys(ctx: *mut VmCtx, d: u64) -> u64 {
    unsafe {
        let r = env(ctx).heap.dict_keys(d);
        safepoint(ctx, r)
    }
}

unsafe extern "C" fn dyn_index(ctx: *mut VmCtx, obj: u64, i: u64) -> u64 {
    unsafe {
        let e = env(ctx);
        match crate::dynamic::dyn_index(e.heap, e.prog, e.first_class, obj, i) {
            Ok(r) => safepoint(ctx, r),
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}

unsafe extern "C" fn tick(ctx: *mut VmCtx) {
    unsafe {
        if let Err(err) = env(ctx).limits.tick(&mut *ctx) {
            raise(ctx, err);
        }
    }
}

unsafe extern "C" fn catch(ctx: *mut VmCtx, loc: u32) -> u64 {
    unsafe {
        let code = std::mem::take(&mut (*ctx).pending);
        let e = env(ctx);
        if code == pending::THROWN {
            (*ctx).trace_len = 0;
            return e.thrown;
        }
        let err = if code == pending::ERROR {
            e.error.take().expect("a recorded error")
        } else {
            tsl_runtime::native::pending_error(code)
        };
        let prog = e.prog;
        let info = prog.errors.as_ref().expect("error classes");
        let obj = make_error(e.heap, prog, e.class_types, info, &err);
        // The frames that returned because of the error, then the rest of
        // the call stack.
        let trace = std::slice::from_raw_parts((*ctx).trace, (*ctx).trace_len as usize);
        let mut names: Vec<String> = trace
            .iter()
            .flat_map(|&entry| {
                let (f, packed_loc) = tsl_runtime::native::unpack_frame(entry);
                prog.frames(f, tsl_bytecode::SourceLoc::unpack(packed_loc))
            })
            .collect();
        chain_names(ctx, loc, &mut names);
        fill_stack(env(ctx).heap, info, obj, &names);
        (*ctx).trace_len = 0;
        safepoint(ctx, obj)
    }
}

unsafe extern "C" fn throw(ctx: *mut VmCtx, obj: u64) {
    unsafe {
        let prog = env(ctx).prog;
        let info = prog.errors.as_ref().expect("error classes");
        if !has_stack(info, obj) {
            let mut names = Vec::new();
            chain_names(ctx, 0, &mut names);
            fill_stack(env(ctx).heap, info, obj, &names);
            safepoint(ctx, obj);
        }
        env(ctx).thrown = obj;
        let c = &mut *ctx;
        c.trace_len = 0;
        c.pending = pending::THROWN;
    }
}

/// Addresses of all runtime helpers, for the JIT.
pub fn helper_table() -> HelperTable {
    HelperTable(
        Helper::ALL
            .iter()
            .map(|h| match h {
                Helper::Concat => concat as *const u8,
                Helper::PrimToStr => prim_to_str as *const u8,
                Helper::UnionToStr => union_to_str_h as *const u8,
                Helper::UnionTruthy => union_truthy_h as *const u8,
                Helper::StrToF64 => str_to_f64 as *const u8,
                Helper::StrCmp => str_cmp_h as *const u8,
                Helper::HashStr => hash_str_h as *const u8,
                Helper::ParseInt => parse_int_h as *const u8,
                Helper::RegexExecParts => regex_exec_parts_h as *const u8,
                Helper::StrCodeUnit => str_code_unit as *const u8,
                Helper::StrCodePointStr => str_code_point_str as *const u8,
                Helper::StrCharLen => str_char_len as *const u8,
                Helper::StrIndex => str_index as *const u8,
                Helper::IndexFail => index_fail as *const u8,
                Helper::ArrayNew => array_new as *const u8,
                Helper::ArrayTag => array_tag as *const u8,
                Helper::ArrayStoreCheck => array_store_check as *const u8,
                Helper::ArrayIndexFail => array_index_fail as *const u8,
                Helper::ArraySetSlow => array_set_slow as *const u8,
                Helper::ArrayPush => array_push as *const u8,
                Helper::ArrayPop => array_pop_h as *const u8,
                Helper::NewObject => new_object as *const u8,
                Helper::NullFail => null_fail as *const u8,
                Helper::InstanceOf => instance_of_h as *const u8,
                Helper::IfaceGet => iface_get as *const u8,
                Helper::IfaceSet => iface_set as *const u8,
                Helper::Shade => shade as *const u8,
                Helper::Math => math as *const u8,
                Helper::Intrinsic => intrinsic as *const u8,
                Helper::BoxNew => box_new as *const u8,
                Helper::BoxPrim => box_prim as *const u8,
                Helper::TypeOfPrim => typeof_prim as *const u8,
                Helper::TypeTest => type_test as *const u8,
                Helper::TypeOf => type_of as *const u8,
                Helper::ValueEq => value_eq_h as *const u8,
                Helper::CallHost => call_host as *const u8,
                Helper::Call => call as *const u8,
                Helper::CallVirtual => call_virtual as *const u8,
                Helper::CallIface => call_iface as *const u8,
                Helper::CallClosure => call_closure as *const u8,
                Helper::NewClosure => new_closure as *const u8,
                Helper::Catch => catch as *const u8,
                Helper::Throw => throw as *const u8,
                Helper::Tick => tick as *const u8,
                Helper::CheckedCast => checked_cast as *const u8,
                Helper::DynGet => dyn_get as *const u8,
                Helper::DynCall => dyn_call_h as *const u8,
                Helper::DictNew => dict_new as *const u8,
                Helper::DictGet => dict_get_h as *const u8,
                Helper::DictSet => dict_set_h as *const u8,
                Helper::DictDelete => dict_delete_h as *const u8,
                Helper::DictHas => dict_has as *const u8,
                Helper::DictKeys => dict_keys as *const u8,
                Helper::DynIndex => dyn_index as *const u8,
            })
            .collect(),
    )
}
