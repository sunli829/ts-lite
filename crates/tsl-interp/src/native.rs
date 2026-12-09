//! Runtime helpers called by natively compiled code.
//!
//! While native code runs, [`VmCtx::env`] points to an [`Env`] built by the
//! interpreter from its own state. Helpers allocate on the heap, collect
//! garbage (roots: the interpreter's frames, the native shadow stack, the
//! globals and constants) and record errors for the interpreter to raise.

use std::ffi::c_void;

use tsl_bytecode::Program;
use tsl_runtime::{
    array_len, array_pop, array_set,
    native::{fail as fail_code, pending, type_test as tt, Helper, HelperTable, VmCtx},
    num, str_ref, ElemLayout, ErrorKind, GcTypeId, Heap, Raw, RuntimeError, ValueKind,
};

use crate::{
    array_index_error, char_at, collect, field, index_error, instance_of, itable, no_itable,
    set_field, union_to_string, union_truthy, value_eq, Frame, HostCx, HostFn,
};

/// The interpreter state reachable from native code.
pub(crate) struct Env<'a> {
    pub prog: &'a Program,
    pub heap: &'a mut Heap,
    pub ptr_globals: &'a [u32],
    pub strings: &'a [Raw],
    pub hosts: &'a mut [HostFn],
    /// Registers and frames of the interpreter below the native code.
    pub regs: &'a [Raw],
    pub frames: &'a [Frame],
    /// The interpreter's current frame (function, register base).
    pub cur: Option<(u32, usize)>,
    pub class_types: &'a [GcTypeId],
    pub first_class: u32,
    pub closure_range: (u32, u32),
    pub gc_stress: bool,
    /// The error recorded with [`pending::ERROR`].
    pub error: Option<RuntimeError>,
}

impl Env<'_> {
    pub fn as_ptr(&mut self) -> *mut c_void {
        self as *mut Self as *mut c_void
    }
}

/// # Safety
///
/// `ctx` must be the context of running native code, with `env` set.
unsafe fn env<'a>(ctx: *mut VmCtx) -> &'a mut Env<'a> {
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
        env(ctx).error = Some(err);
        (*ctx).pending = pending::ERROR;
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
            let roots = std::slice::from_raw_parts(c.roots, c.roots_top as usize);
            collect(
                e.prog,
                e.heap,
                globals,
                e.ptr_globals,
                e.strings,
                e.regs,
                e.frames,
                e.cur,
                &[roots, &[fresh]],
            );
        }
    }
    fresh
}

// SAFETY (all helpers): native code passes its own context, and references
// that are live objects of the heap of the right kind (the type checker
// guarantees the kinds); the context's `env` is set by the interpreter for
// the duration of the native call.

unsafe extern "C" fn concat(ctx: *mut VmCtx, parts: *const u64, n: u32) -> u64 {
    unsafe {
        let parts = std::slice::from_raw_parts(parts, n as usize);
        let mut text = String::new();
        for &p in parts {
            text.push_str(str_ref(p));
        }
        let s = env(ctx).heap.alloc_str(text);
        safepoint(ctx, s)
    }
}

unsafe extern "C" fn prim_to_str(ctx: *mut VmCtx, kind: u32, v: u64) -> u64 {
    unsafe {
        let text = match kind {
            0 => num::f64_to_string(f64::from_bits(v)),
            1 => num::f32_to_string(f32::from_bits(v as u32)),
            2 | 4 => (v as u32 as i32).to_string(),
            3 => (v as i64).to_string(),
            _ => (if v != 0 { "true" } else { "false" }).to_string(),
        };
        let s = env(ctx).heap.alloc_str(text);
        safepoint(ctx, s)
    }
}

unsafe extern "C" fn union_to_str(ctx: *mut VmCtx, v: u64) -> u64 {
    unsafe {
        let e = env(ctx);
        let text = union_to_string(e.heap, v);
        let s = e.heap.alloc_str(text);
        safepoint(ctx, s)
    }
}

unsafe extern "C" fn union_truthy_h(ctx: *mut VmCtx, v: u64) -> u32 {
    unsafe { union_truthy(env(ctx).heap, v) as u32 }
}

unsafe extern "C" fn str_to_f64(s: u64) -> f64 {
    num::str_to_f64(unsafe { str_ref(s) })
}

unsafe extern "C" fn str_cmp(a: u64, b: u64) -> i32 {
    unsafe { str_ref(a).cmp(str_ref(b)) as i32 }
}

unsafe extern "C" fn str_char_at(ctx: *mut VmCtx, s: u64, i: i32) -> u64 {
    unsafe {
        match char_at(s, i) {
            Some(c) => {
                let mut buf = [0u8; 4];
                let r = env(ctx).heap.alloc_str(c.encode_utf8(&mut buf));
                safepoint(ctx, r)
            }
            None => {
                raise(ctx, index_error(s, i as f64));
                0
            }
        }
    }
}

unsafe extern "C" fn str_char_len(ctx: *mut VmCtx, s: u64, i: i32) -> i32 {
    match char_at(s, i) {
        Some(c) => c.len_utf8() as i32,
        None => {
            unsafe { raise(ctx, index_error(s, i as f64)) };
            0
        }
    }
}

unsafe extern "C" fn str_byte(ctx: *mut VmCtx, s: u64, x: f64) -> i32 {
    let index = if x.fract() == 0.0 && x.abs() < 9e15 {
        x as i64
    } else {
        -1
    };
    match crate::byte_at(s, index) {
        Some(b) => b as i32,
        None => {
            unsafe { raise(ctx, index_error(s, x)) };
            0
        }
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
    items: *const u64,
    n: u32,
) -> u64 {
    unsafe {
        let layout = ElemLayout {
            size: size as u8,
            is_ref: is_ref != 0,
        };
        let arr = env(ctx).heap.alloc_array(layout, n);
        for (k, &v) in std::slice::from_raw_parts(items, n as usize)
            .iter()
            .enumerate()
        {
            array_set(arr, k as i64, v);
        }
        safepoint(ctx, arr)
    }
}

unsafe extern "C" fn array_index_fail(ctx: *mut VmCtx, arr: u64, index: i64) {
    unsafe { raise(ctx, array_index_error(arr, index)) }
}

unsafe extern "C" fn array_set_slow(ctx: *mut VmCtx, arr: u64, index: i64, v: u64) {
    unsafe {
        if array_set(arr, index, v) {
            return;
        }
        if index == array_len(arr) as i64 {
            env(ctx).heap.array_push(arr, v);
            safepoint(ctx, 0);
        } else {
            raise(ctx, array_index_error(arr, index));
        }
    }
}

unsafe extern "C" fn array_push(ctx: *mut VmCtx, arr: u64, v: u64) -> u32 {
    unsafe {
        let len = env(ctx).heap.array_push(arr, v);
        safepoint(ctx, 0);
        len
    }
}

unsafe extern "C" fn array_pop_h(ctx: *mut VmCtx, arr: u64) -> u64 {
    unsafe {
        match array_pop(arr) {
            Some(v) => v,
            None => {
                raise(ctx, RuntimeError::range("pop() on an empty array"));
                0
            }
        }
    }
}

unsafe extern "C" fn new_object(ctx: *mut VmCtx, class: u32) -> u64 {
    unsafe {
        let e = env(ctx);
        let size = e.prog.classes[class as usize].size;
        let obj = e.heap.alloc_object(e.class_types[class as usize], size);
        safepoint(ctx, obj)
    }
}

unsafe extern "C" fn fail(ctx: *mut VmCtx, what: u32) {
    let message = match what {
        fail_code::UNINIT_FIELD => "a field was read before it was initialized",
        fail_code::NULL => "a null value was used where a non-null value is required",
        _ => "internal error",
    };
    unsafe { raise(ctx, RuntimeError::new(ErrorKind::TypeError, message)) }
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
        let Some(t) = itable(e.prog, obj, e.first_class, iface as u16) else {
            raise(ctx, no_itable());
            return 0;
        };
        let (off, size, is_ref) = t.fields[member as usize];
        let v = match size {
            1 => field::<u8>(obj, off) as Raw,
            4 => field::<u32>(obj, off) as Raw,
            _ => field::<u64>(obj, off),
        };
        if is_ref && v == 0 {
            fail(ctx, fail_code::UNINIT_FIELD);
        }
        v
    }
}

unsafe extern "C" fn iface_set(ctx: *mut VmCtx, obj: u64, iface: u32, member: u32, v: u64) {
    unsafe {
        let e = env(ctx);
        let Some(t) = itable(e.prog, obj, e.first_class, iface as u16) else {
            raise(ctx, no_itable());
            return;
        };
        let (off, size, _) = t.fields[member as usize];
        match size {
            1 => set_field::<u8>(obj, off, v as u8),
            4 => set_field::<u32>(obj, off, v as u32),
            _ => set_field::<u64>(obj, off, v),
        }
    }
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

unsafe extern "C" fn type_test(ctx: *mut VmCtx, v: u64, test: u32, arg: u32) -> u32 {
    unsafe {
        let e = env(ctx);
        let kind = e.heap.kind_of(v);
        let (lo, hi) = e.closure_range;
        let is_closure = |t: u32| t >= lo && t < hi;
        let ok = match test {
            tt::NULL => kind == ValueKind::Null,
            tt::PRIM => kind == ValueKind::Prim(arg as u8),
            tt::STR => kind == ValueKind::Str,
            tt::ARRAY => kind == ValueKind::Array,
            tt::FUNCTION => matches!(kind, ValueKind::Object(t) if is_closure(t)),
            tt::CLASS => instance_of(e.prog, v, e.first_class, e.prog.classes.len() as u32, arg),
            _ => matches!(kind, ValueKind::Object(t) if !is_closure(t)),
        };
        ok as u32
    }
}

unsafe extern "C" fn type_of(ctx: *mut VmCtx, v: u64) -> u64 {
    unsafe {
        let e = env(ctx);
        let (lo, hi) = e.closure_range;
        let tag = match e.heap.kind_of(v) {
            ValueKind::Str => "string",
            ValueKind::Prim(5) => "boolean",
            ValueKind::Prim(_) => "number",
            ValueKind::Object(t) if t >= lo && t < hi => "function",
            _ => "object",
        };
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
        let returns_ref = e.prog.hosts[host as usize].ret.is_some_and(|t| t.is_ref());
        let mut cx = HostCx { heap: &mut *e.heap };
        match (e.hosts[host as usize])(&mut cx, argv) {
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

/// Addresses of all runtime helpers, for the JIT.
pub fn helper_table() -> HelperTable {
    HelperTable(
        Helper::ALL
            .iter()
            .map(|h| match h {
                Helper::Concat => concat as *const u8,
                Helper::PrimToStr => prim_to_str as *const u8,
                Helper::UnionToStr => union_to_str as *const u8,
                Helper::UnionTruthy => union_truthy_h as *const u8,
                Helper::StrToF64 => str_to_f64 as *const u8,
                Helper::StrCmp => str_cmp as *const u8,
                Helper::StrCharAt => str_char_at as *const u8,
                Helper::StrCharLen => str_char_len as *const u8,
                Helper::StrByte => str_byte as *const u8,
                Helper::IndexFail => index_fail as *const u8,
                Helper::ArrayNew => array_new as *const u8,
                Helper::ArrayIndexFail => array_index_fail as *const u8,
                Helper::ArraySetSlow => array_set_slow as *const u8,
                Helper::ArrayPush => array_push as *const u8,
                Helper::ArrayPop => array_pop_h as *const u8,
                Helper::NewObject => new_object as *const u8,
                Helper::Fail => fail as *const u8,
                Helper::InstanceOf => instance_of_h as *const u8,
                Helper::IfaceGet => iface_get as *const u8,
                Helper::IfaceSet => iface_set as *const u8,
                Helper::BoxNew => box_new as *const u8,
                Helper::BoxPrim => box_prim as *const u8,
                Helper::TypeTest => type_test as *const u8,
                Helper::TypeOf => type_of as *const u8,
                Helper::ValueEq => value_eq_h as *const u8,
                Helper::CallHost => call_host as *const u8,
            })
            .collect(),
    )
}
