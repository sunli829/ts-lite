//! Used by the macros, `define_extension!`, `export_extension!`, and
//! `export!`.

use std::{future::Future, sync::atomic::Ordering};

use tsl_abi::{TslExtensionDesc, TslHostApi, TSL_OK};

use crate::{
    desc::extension_desc, task::async_task, work::HOST_API_PTR, ArrayElem, Extension, HostCx,
    HostError, HostResult, Raw, TsValue,
};

pub fn ty<T: TsValue>() -> String {
    T::ts_type()
}

pub fn str_ty() -> String {
    "string".to_string()
}

pub fn slice_ty<T: ArrayElem>() -> String {
    format!("{}[]", T::ts_type())
}

pub fn ret_ty<R: HostResult>() -> String {
    R::ts_type()
}

pub fn arg<T: TsValue>(cx: &mut HostCx<'_>, raw: Raw) -> T {
    T::from_raw(cx, raw)
}

/// # Safety
///
/// `raw` must be a string argument; the result must not outlive the
/// call.
pub unsafe fn str_arg<'a>(cx: &mut HostCx<'_>, raw: Raw) -> &'a str {
    // SAFETY: guaranteed by the caller.
    unsafe { (cx.api.str_get)(cx.cx, raw).as_str() }
}

/// # Safety
///
/// `raw` must be an array argument of type `T[]`; the result must not
/// outlive the call.
pub unsafe fn slice_arg_ref<'a, T: ArrayElem>(cx: &mut HostCx<'_>, raw: Raw) -> &'a [T] {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let len = (cx.api.array_len)(cx.cx, raw) as usize;
        if len == 0 {
            return &[];
        }
        let data = (cx.api.array_data)(cx.cx, raw);
        std::slice::from_raw_parts(data as *const T, len)
    }
}

/// # Safety
///
/// `raw` must be an array argument of type `T[]`; the result must not
/// outlive the call nor alias another borrow.
pub unsafe fn slice_arg<'a, T: ArrayElem>(cx: &mut HostCx<'_>, raw: Raw) -> &'a mut [T] {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let len = (cx.api.array_len)(cx.cx, raw) as usize;
        if len == 0 {
            return &mut [];
        }
        let data = (cx.api.array_data)(cx.cx, raw);
        std::slice::from_raw_parts_mut(data as *mut T, len)
    }
}

pub fn ret<R: HostResult>(cx: &mut HostCx<'_>, r: R) -> Result<Raw, HostError> {
    r.into_result(cx)
}

pub fn start_async<Fut, R>(
    cx: &mut HostCx<'_>,
    fut: Fut,
    fulfill: Raw,
    reject: Raw,
) -> Result<Raw, HostError>
where
    Fut: Future<Output = R> + 'static,
    R: HostResult + 'static,
{
    let task = async_task(fut, cx.poll_guard);
    // SAFETY: `cx.cx` is valid during this call; VM takes ownership of
    // `task`.
    let status = unsafe { (cx.api.start_async)(cx.cx, task, fulfill, reject) };
    if status == TSL_OK {
        Ok(0)
    } else {
        Err(HostError::msg("async host functions are not set up"))
    }
}

/// Checks ABI compatibility and returns the cached extension descriptor.
///
/// # Safety
///
/// `api` must be null or a valid [`TslHostApi`] from the VM.
pub unsafe fn export_extension_cached(
    cache: &std::sync::OnceLock<usize>,
    api: *const TslHostApi,
    build: impl FnOnce() -> Extension,
) -> *const TslExtensionDesc {
    // SAFETY: the VM passes its function table.
    if api.is_null() || unsafe { (*api).abi_version } != tsl_abi::ABI_VERSION {
        return std::ptr::null();
    }
    HOST_API_PTR.store(api as usize, Ordering::Release);
    *cache.get_or_init(|| extension_desc(build()) as *const _ as usize) as *const TslExtensionDesc
}
