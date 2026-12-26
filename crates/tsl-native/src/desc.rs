//! The C descriptors of an extension, and the calls through them.

use std::ffi::c_void;

use tsl_abi::{
    fn_flags, module_flags, TslClassDesc, TslCx, TslError, TslExtensionDesc, TslFnDesc, TslHostApi,
    TslModuleDesc, TslRaw, TslStr, TslTsModuleDesc, TSL_OK,
};

use super::{
    class::ClassDef,
    module::{Extension, FnDef, HostModule, RawFn},
    values::{HostCx, HostError},
    PollGuard,
};

/// Leaks `s` (descriptors live as long as the process).
fn leak_str(s: String) -> TslStr {
    TslStr::new(Box::leak(s.into_boxed_str()))
}

unsafe extern "C" fn free_message(message: TslStr) {
    if !message.ptr.is_null() {
        // SAFETY: allocated by `write_error` with this length.
        unsafe {
            drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
                message.ptr as *mut u8,
                message.len,
            )));
        }
    }
}

pub(super) fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    format!(
        "native function panicked: {}",
        panic
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_default()
    )
}

pub(super) unsafe fn write_error(error: *mut TslError, err: HostError) {
    let message = err.message.into_bytes().into_boxed_slice();
    let len = message.len();
    let ptr = Box::into_raw(message) as *const u8;
    // SAFETY: `error` is a valid out-pointer from the VM.
    unsafe {
        *error = TslError {
            kind: err.kind,
            message: TslStr { ptr, len },
            free: Some(free_message),
        };
    }
}

/// One exported function behind `TslFnDesc::data`.
/// `items` as the pointer and length a descriptor holds, never freed.
fn leak<T>(items: Vec<T>) -> (*const T, u32) {
    let items = Box::leak(items.into_boxed_slice());
    (items.as_ptr(), items.len() as u32)
}

/// The descriptor of `f`, called with `receiver` arguments before its own.
fn fn_desc(f: FnDef, receiver: usize, poll_guard: Option<PollGuard>) -> TslFnDesc {
    // (An async function also gets `fulfill` and `reject`.)
    let n_args = receiver + f.params.len() + if f.is_async { 2 } else { 0 };
    let has_names = f.param_names.len() == f.params.len();
    let (params, n_params) = leak(f.params.into_iter().map(leak_str).collect());
    let param_names = if has_names {
        leak(f.param_names.into_iter().map(leak_str).collect()).0
    } else {
        std::ptr::null()
    };
    let callable = Box::new(Callable {
        f: f.f,
        n_args,
        poll_guard,
    });
    TslFnDesc {
        size: std::mem::size_of::<TslFnDesc>() as u32,
        flags: if f.is_async { fn_flags::ASYNC } else { 0 },
        name: leak_str(f.name),
        params,
        n_params,
        ret: leak_str(f.ret),
        param_names,
        doc: leak_str(f.doc),
        data: Box::into_raw(callable) as *mut c_void,
        call: call_fn,
    }
}

fn class_desc(c: ClassDef, poll_guard: Option<PollGuard>) -> TslClassDesc {
    let methods = c.methods.into_iter().map(|m| fn_desc(m, 1, poll_guard));
    let (methods, n_methods) = leak(methods.collect());
    TslClassDesc {
        size: std::mem::size_of::<TslClassDesc>() as u32,
        name: leak_str(c.name),
        ctor: match c.ctor {
            Some(ctor) => Box::leak(Box::new(fn_desc(ctor, 0, poll_guard))),
            None => std::ptr::null(),
        },
        methods,
        n_methods,
    }
}

fn module_desc(module: HostModule, is_private: bool) -> TslModuleDesc {
    let poll_guard = module.poll_guard;
    let funcs = module.funcs.into_iter().map(|f| fn_desc(f, 0, poll_guard));
    let (funcs, n_funcs) = leak(funcs.collect());
    let classes = module
        .classes
        .into_iter()
        .map(|c| class_desc(c, poll_guard));
    let (classes, n_classes) = leak(classes.collect());
    TslModuleDesc {
        size: std::mem::size_of::<TslModuleDesc>() as u32,
        flags: if is_private { module_flags::PRIVATE } else { 0 },
        name: leak_str(module.name),
        funcs,
        n_funcs,
        classes,
        n_classes,
    }
}

/// The descriptor of `ext`, never freed (it is made once per process).
pub(super) fn extension_desc(ext: Extension) -> &'static TslExtensionDesc {
    let modules = ext.modules.into_iter();
    let (modules, n_modules) = leak(
        modules
            .map(|(m, private)| module_desc(m, private))
            .collect(),
    );
    let ts_modules = ext
        .ts_modules
        .into_iter()
        .map(|(name, source)| TslTsModuleDesc {
            size: std::mem::size_of::<TslTsModuleDesc>() as u32,
            name: leak_str(name),
            source: leak_str(source),
        });
    let (ts_modules, n_ts_modules) = leak(ts_modules.collect());
    let (requires, n_requires) = leak(ext.requires.into_iter().map(leak_str).collect());
    Box::leak(Box::new(TslExtensionDesc {
        size: std::mem::size_of::<TslExtensionDesc>() as u32,
        abi_version: tsl_abi::ABI_VERSION,
        name: leak_str(ext.name),
        modules,
        n_modules,
        ts_modules,
        n_ts_modules,
        requires,
        n_requires,
    }))
}

struct Callable {
    f: RawFn,
    n_args: usize,
    poll_guard: Option<PollGuard>,
}

unsafe extern "C" fn call_fn(
    data: *mut c_void,
    api: *const TslHostApi,
    cx: *mut TslCx,
    args: *const TslRaw,
    ret: *mut TslRaw,
    error: *mut TslError,
) -> i32 {
    // SAFETY: `data` is a `Callable` of this extension; the VM passes valid
    // pointers for the call.
    unsafe {
        let callable = &*(data as *const Callable);
        let args = std::slice::from_raw_parts(args, callable.n_args);
        let mut host_cx = HostCx {
            api: &*api,
            cx,
            poll_guard: callable.poll_guard,
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (callable.f)(&mut host_cx, args)
        }));
        let err = match result {
            Ok(Ok(v)) => {
                *ret = v;
                return TSL_OK;
            }
            Ok(Err(e)) => e,
            Err(panic) => HostError::msg(panic_message(panic)),
        };
        write_error(error, err);
        tsl_abi::TSL_ERROR
    }
}
