//! The functions extensions call back into the VM with ([`HOST_API`]).

use std::{collections::HashMap, ffi::c_void};

use tsl_abi::{error_kind, TslCx, TslError, TslHostApi, TslRaw, TslStr, TSL_ERROR, TSL_OK};
use tsl_runtime::{array_get, array_len, ElemLayout, ErrorKind, Heap, RuntimeError};

use super::task::api_start_async;
use crate::HostCx;

/// Per-VM CLI / script argument list stored in `Vm::data`.
#[derive(Default)]
pub(crate) struct VmArgs(pub Vec<String>);

struct NativeSlot {
    ptr: *mut c_void,
    drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
}

impl Drop for NativeSlot {
    fn drop(&mut self) {
        if let Some(drop_fn) = self.drop_fn {
            // SAFETY: registered with `vm_data_set` for this `ptr`.
            unsafe { drop_fn(self.ptr) };
        }
    }
}

/// Per-VM key-value store for opaque extension state (keyed by string rather
/// than `TypeId` so it works safely across `cdylib` boundaries).
#[derive(Default)]
pub(crate) struct NativeData(HashMap<String, NativeSlot>);

/// Concrete backing context behind `*mut TslCx`.
pub(super) enum AbiCx<'a, 'b> {
    /// Normal host call (sync call or `start_async`): full `HostCx` available.
    Host(&'a mut HostCx<'b>),
    /// Async `finish` phase on the VM thread: heap allocation only.
    Finish(&'a mut Heap),
}

impl<'b> AbiCx<'_, 'b> {
    fn heap(&mut self) -> &mut Heap {
        match self {
            AbiCx::Host(cx) => cx.heap(),
            AbiCx::Finish(heap) => heap,
        }
    }

    pub(super) fn host(&mut self) -> &mut HostCx<'b> {
        match self {
            AbiCx::Host(cx) => cx,
            AbiCx::Finish(_) => panic!("host-only API called during async finish"),
        }
    }
}

/// The VM's function table for native extensions.
pub(super) static HOST_API: TslHostApi = TslHostApi {
    size: std::mem::size_of::<TslHostApi>() as u32,
    abi_version: tsl_abi::ABI_VERSION,
    str_get,
    str_new,
    array_len: api_array_len,
    array_get: api_array_get,
    array_new,
    array_set: api_array_set,
    array_data,
    box_prim,
    unbox_prim,
    call,
    start_async: api_start_async,
    vm_data_get: api_vm_data_get,
    vm_data_set: api_vm_data_set,
    vm_args_len: api_vm_args_len,
    vm_args_get: api_vm_args_get,
    spawn_blocking: api_spawn_blocking,
    sleep_ms: api_sleep_ms,
    host_obj_new: api_host_obj_new,
    host_obj_ptr: api_host_obj_ptr,
};

/// # Safety
///
/// `cx` must point to a live `AbiCx` created by this module.
pub(super) unsafe fn abi_cx<'a>(cx: *mut TslCx) -> &'a mut AbiCx<'a, 'a> {
    // SAFETY: guaranteed by the caller.
    unsafe { &mut *(cx as *mut AbiCx<'a, 'a>) }
}

// SAFETY (all functions): extensions pass the context of the running call and
// values of the types the declarations promise.

unsafe extern "C" fn str_get(cx: *mut TslCx, s: TslRaw) -> TslStr {
    unsafe { TslStr::new(&*abi_cx(cx).host().str_for_call(s)) }
}

unsafe extern "C" fn str_new(cx: *mut TslCx, text: TslStr) -> TslRaw {
    unsafe { abi_cx(cx).heap().alloc_str(text.as_str()) }
}

unsafe extern "C" fn api_array_len(_: *mut TslCx, a: TslRaw) -> u32 {
    unsafe { array_len(a) }
}

unsafe extern "C" fn api_array_get(_: *mut TslCx, a: TslRaw, i: u32) -> TslRaw {
    unsafe { array_get(a, i as i64) }.unwrap_or(0)
}

unsafe extern "C" fn array_new(
    cx: *mut TslCx,
    size: u32,
    is_ref: u32,
    prim: u32,
    len: u32,
) -> TslRaw {
    let layout = ElemLayout {
        size: if is_ref != 0 {
            tsl_runtime::REF_SIZE
        } else {
            size as u8
        },
        is_ref: is_ref != 0,
        prim: prim as u8,
    };
    unsafe { abi_cx(cx).heap().alloc_array(layout, len) }
}

unsafe extern "C" fn api_array_set(cx: *mut TslCx, a: TslRaw, i: u32, v: TslRaw) {
    unsafe { abi_cx(cx).heap().array_set_shaded(a, i as i64, v) };
}

unsafe extern "C" fn array_data(_: *mut TslCx, a: TslRaw) -> *mut u8 {
    unsafe {
        if array_len(a) == 0 {
            return std::ptr::null_mut();
        }
        let buffer = *((a as *const u8).add(8) as *const *mut u8);
        buffer.add(8)
    }
}

unsafe extern "C" fn box_prim(cx: *mut TslCx, kind: u32, v: TslRaw) -> TslRaw {
    unsafe { abi_cx(cx).heap().alloc_prim(kind as u8, v) }
}

unsafe extern "C" fn unbox_prim(_: *mut TslCx, v: TslRaw) -> TslRaw {
    unsafe { *((v as *const u8).add(8) as *const u64) }
}

unsafe extern "C" fn free_message(message: TslStr) {
    if !message.ptr.is_null() {
        unsafe {
            drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
                message.ptr as *mut u8,
                message.len,
            )))
        };
    }
}

pub(super) unsafe fn take_error(error: TslError) -> RuntimeError {
    // SAFETY: the extension filled in `error.message` and `error.free`.
    let message = unsafe { error.message.as_str() }.to_string();
    if let Some(free) = error.free {
        // SAFETY: freed once by the extension's own allocator.
        unsafe { free(error.message) };
    }
    match error.kind {
        error_kind::TYPE_ERROR => RuntimeError::new(ErrorKind::TypeError, message),
        error_kind::RANGE_ERROR => RuntimeError::range(message),
        error_kind::EXIT => RuntimeError::exit(message.parse().unwrap_or(1)),
        _ => RuntimeError::host(message),
    }
}

unsafe extern "C" fn call(
    cx: *mut TslCx,
    func: TslRaw,
    args: *const TslRaw,
    n: u32,
    ret: *mut TslRaw,
    error: *mut TslError,
) -> i32 {
    unsafe {
        let args = std::slice::from_raw_parts(args, n as usize);
        match abi_cx(cx).host().call(func, args) {
            Ok(r) => {
                *ret = r;
                TSL_OK
            }
            Err(e) => {
                let (kind, message) = match e.kind {
                    ErrorKind::TypeError => (error_kind::TYPE_ERROR, e.message),
                    ErrorKind::RangeError => (error_kind::RANGE_ERROR, e.message),
                    ErrorKind::Exit(code) => (error_kind::EXIT, code.to_string()),
                    _ => (error_kind::ERROR, e.message),
                };
                let message = message.into_bytes().into_boxed_slice();
                let len = message.len();
                *error = TslError {
                    kind,
                    message: TslStr {
                        ptr: Box::into_raw(message) as *const u8,
                        len,
                    },
                    free: Some(free_message),
                };
                TSL_ERROR
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Per-VM extension data & CLI arguments
// ---------------------------------------------------------------------------

unsafe extern "C" fn api_vm_data_get(cx: *mut TslCx, key: TslStr) -> *mut c_void {
    unsafe {
        let key = key.as_str();
        abi_cx(cx)
            .host()
            .data::<NativeData>()
            .and_then(|d| d.0.get(key))
            .map(|s| s.ptr)
            .unwrap_or(std::ptr::null_mut())
    }
}

unsafe extern "C" fn api_vm_data_set(
    cx: *mut TslCx,
    key: TslStr,
    ptr: *mut c_void,
    drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
) {
    unsafe {
        let key = key.as_str().to_string();
        if let Some(d) = abi_cx(cx).host().data::<NativeData>() {
            d.0.insert(key, NativeSlot { ptr, drop_fn });
        } else if let Some(drop_fn) = drop_fn {
            drop_fn(ptr);
        }
    }
}

unsafe extern "C" fn api_vm_args_len(cx: *mut TslCx) -> u32 {
    unsafe {
        abi_cx(cx)
            .host()
            .data::<VmArgs>()
            .map(|a| a.0.len() as u32)
            .unwrap_or(0)
    }
}

unsafe extern "C" fn api_vm_args_get(cx: *mut TslCx, index: u32) -> TslStr {
    unsafe {
        abi_cx(cx)
            .host()
            .data::<VmArgs>()
            .and_then(|a| a.0.get(index as usize))
            .map(|s| TslStr::new(s))
            .unwrap_or(TslStr::EMPTY)
    }
}

struct SendPtr(*mut c_void);

// SAFETY: the caller transfers ownership of `data` across threads for the
// callback.
unsafe impl Send for SendPtr {}

unsafe extern "C" fn api_spawn_blocking(
    work: unsafe extern "C" fn(data: *mut c_void),
    data: *mut c_void,
) {
    let ptr = SendPtr(data);
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(move || {
            let ptr = ptr;
            // SAFETY: extension provided a Send work callback and its data.
            unsafe { work(ptr.0) };
        });
    } else {
        std::thread::spawn(move || {
            let ptr = ptr;
            // SAFETY: as above.
            unsafe { work(ptr.0) };
        });
    }
}

unsafe extern "C" fn api_sleep_ms(
    ms: u64,
    on_done: unsafe extern "C" fn(data: *mut c_void),
    data: *mut c_void,
) {
    let ptr = SendPtr(data);
    let dur = std::time::Duration::from_millis(ms);
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            let ptr = ptr;
            tokio::time::sleep(dur).await;
            // SAFETY: extension provided a Send timer callback and its data.
            unsafe { on_done(ptr.0) };
        });
    } else {
        std::thread::spawn(move || {
            let ptr = ptr;
            std::thread::sleep(dur);
            // SAFETY: as above.
            unsafe { on_done(ptr.0) };
        });
    }
}

struct NativeHostObj {
    ptr: *mut c_void,
    drop_fn: unsafe extern "C" fn(*mut c_void),
}

impl Drop for NativeHostObj {
    fn drop(&mut self) {
        // SAFETY: `drop_fn` was supplied by the extension that allocated `ptr`.
        unsafe { (self.drop_fn)(self.ptr) };
    }
}

unsafe extern "C" fn api_host_obj_new(
    cx: *mut TslCx,
    ptr: *mut c_void,
    drop_fn: unsafe extern "C" fn(*mut c_void),
) -> TslRaw {
    // SAFETY: `cx` is a valid `AbiCx`; `NativeHostObj::drop` frees `ptr` via
    // `drop_fn`.
    unsafe {
        abi_cx(cx)
            .heap()
            .alloc_host(0, Box::new(NativeHostObj { ptr, drop_fn }))
    }
}

unsafe extern "C" fn api_host_obj_ptr(_: *mut TslCx, obj: TslRaw) -> *mut c_void {
    // SAFETY: `obj` is a live host object allocated via `api_host_obj_new`.
    unsafe {
        tsl_runtime::host_value(obj)
            .downcast_mut::<NativeHostObj>()
            .map(|o| o.ptr)
            .unwrap_or(std::ptr::null_mut())
    }
}
