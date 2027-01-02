//! Runtime helpers called by natively compiled code.
//!
//! While native code runs, [`VmCtx::env`] points to an [`Env`] built by the
//! interpreter from its own state. Helpers allocate on the heap, collect
//! garbage (roots: the interpreter's frames, the native shadow stack, the
//! globals and constants) and record errors for the interpreter to raise.

pub(crate) mod calls;
pub(crate) mod dynamic;
pub(crate) mod frames;
pub(crate) mod values;

use std::ffi::c_void;

use calls::{call, call_closure, call_host, call_iface, call_virtual, new_closure};
use dynamic::{dyn_call_h, dyn_get, dyn_index};
use frames::{catch, native_roots, throw};
use values::{
    array_index_fail, array_new, array_pop_h, array_push, array_set_slow, array_store_check,
    array_tag, box_new, box_prim, checked_cast, concat, dict_delete_h, dict_get_h, dict_has,
    dict_keys, dict_new, dict_set_h, hash_str_h, iface_get, iface_set, instance_of_h, intrinsic,
    math, new_object, null_fail, own_are, own_written, parse_int_h, prim_to_str,
    regex_exec_parts_h, shade, str_char_len, str_cmp_h, str_code_point_str, str_code_unit,
    str_index, str_to_f64, type_of, type_test, typeof_prim, union_to_str_h, union_truthy_h,
    value_eq_h,
};

use crate::{
    interp::{
        enter::{collect, Collect, Loaded, Outer, Unwind},
        HostData,
    },
    runtime::{
        native::{pending, pending_error, Helper, HelperTable, VmCtx},
        Heap, Raw, RuntimeError,
    },
};

/// The interpreter state reachable from native code.
pub(crate) struct Env<'a> {
    pub vm: &'a Loaded,
    pub heap: &'a mut Heap,
    pub data: &'a mut HostData,
    pub limits: &'a mut crate::interp::Limits,
    /// The interpreter frames below the native code.
    pub seg: Outer<'a>,
    /// The error recorded with [`pending::ERROR`].
    error: Option<RuntimeError>,
    /// The error object recorded with [`pending::THROWN`].
    thrown: Raw,
}

impl<'a> Env<'a> {
    pub fn new(
        vm: &'a Loaded,
        heap: &'a mut Heap,
        data: &'a mut HostData,
        limits: &'a mut crate::interp::Limits,
        seg: Outer<'a>,
    ) -> Self {
        Self {
            vm,
            heap,
            data,
            limits,
            seg,
            error: None,
            thrown: 0,
        }
    }

    pub fn as_ptr(&mut self) -> *mut c_void {
        self as *mut Self as *mut c_void
    }

    /// Takes the error that native code or a helper left pending in the
    /// machine's context `ctx`, if any. (`VmCtx::trace` still has the native
    /// frames that returned because of it.)
    pub fn take_pending(&mut self, ctx: &mut VmCtx) -> Option<Unwind> {
        match std::mem::take(&mut ctx.pending) {
            pending::NONE => None,
            pending::THROWN => Some(Unwind::Thrown(self.thrown)),
            pending::ERROR | pending::INTERRUPTED => {
                Some(Unwind::Error(self.error.take().expect("a recorded error")))
            }
            code => Some(Unwind::Error(pending_error(code))),
        }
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
    // SAFETY: guaranteed by the caller.
    unsafe {
        let e = env(ctx);
        if e.vm.gc_stress || e.heap.should_collect() {
            collect_now(ctx, fresh);
        }
    }
    fresh
}

/// Collects garbage for [`safepoint`]. (On its own: most safepoints do not.)
///
/// # Safety
///
/// As for [`env`].
#[cold]
#[inline(never)]
unsafe fn collect_now(ctx: *mut VmCtx, fresh: Raw) {
    // SAFETY: guaranteed by the caller; native code is paused in this
    // helper, so the globals and the shadow stack are not being written.
    unsafe {
        let e = env(ctx);
        let c = &*ctx;
        let globals = std::slice::from_raw_parts(c.globals, e.vm.prog.globals.len());
        let roots = native_roots(ctx, e.vm.native.as_ref());
        let pins = e.vm.pins.lock().expect("pins");
        loop {
            let fresh = [fresh, e.heap.unlisted()];
            collect(
                e.vm,
                e.heap,
                globals,
                &e.seg,
                &[&roots, &fresh, pins.slots()],
                Collect::at_safepoint(e.vm),
            );
            e.limits.after_gc(e.heap, &mut *ctx);
            if !e.heap.list_names() {
                break;
            }
        }
    }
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

unsafe extern "C" fn tick(ctx: *mut VmCtx) {
    unsafe {
        if let Err(err) = env(ctx).limits.tick(&mut *ctx) {
            raise(ctx, err);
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
                Helper::ArrayNew => array_new as *const u8,
                Helper::ArrayTag => array_tag as *const u8,
                Helper::OwnWritten => own_written as *const u8,
                Helper::OwnAre => own_are as *const u8,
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
