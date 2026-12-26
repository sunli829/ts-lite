//! Loading static and dynamically linked native extensions (`tsl-abi`,
//! design doc 6.8).

use std::{
    collections::HashMap,
    ffi::c_void,
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};

use tsl_abi::{
    error_kind, fn_flags, module_flags, TslAsyncTask, TslCx, TslError, TslExtensionDesc, TslFnDesc,
    TslHostApi, TslRaw, TslStr, TslWaker, TSL_ERROR, TSL_OK, TSL_POLL_READY,
};
use tsl_runtime::{array_get, array_len, ElemLayout, ErrorKind, Heap, RuntimeError};

use crate::{
    asyncs, class::HostClassDef, host::HostFnDef, Error, HostCx, HostFn, HostModule, Result, Vm,
};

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
enum AbiCx<'a, 'b> {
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

    fn host(&mut self) -> &mut HostCx<'b> {
        match self {
            AbiCx::Host(cx) => cx,
            AbiCx::Finish(_) => panic!("host-only API called during async finish"),
        }
    }
}

/// The VM's function table for native extensions.
static HOST_API: TslHostApi = TslHostApi {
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
unsafe fn abi_cx<'a>(cx: *mut TslCx) -> &'a mut AbiCx<'a, 'a> {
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

unsafe fn take_error(error: TslError) -> RuntimeError {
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
// Async task bridge (std::task::Waker -> TslWaker, TslAsyncTask -> Future)
// ---------------------------------------------------------------------------

unsafe extern "C" fn waker_clone(data: *mut c_void) -> TslWaker {
    // SAFETY: `data` points to a valid `std::task::Waker` (borrowed or owned).
    let cloned = unsafe { (*(data as *const Waker)).clone() };
    TslWaker {
        data: Box::into_raw(Box::new(cloned)) as *mut c_void,
        clone_fn: waker_clone,
        wake_fn: waker_wake_owned,
        wake_by_ref_fn: waker_wake_by_ref,
        drop_fn: waker_drop_owned,
    }
}

unsafe extern "C" fn waker_wake_owned(data: *mut c_void) {
    // SAFETY: `data` was allocated by `waker_clone`.
    let waker = unsafe { Box::from_raw(data as *mut Waker) };
    waker.wake();
}

unsafe extern "C" fn waker_wake_by_ref(data: *mut c_void) {
    // SAFETY: `data` points to a valid `Waker`.
    let waker = unsafe { &*(data as *const Waker) };
    waker.wake_by_ref();
}

unsafe extern "C" fn waker_drop_owned(data: *mut c_void) {
    // SAFETY: `data` was allocated by `waker_clone`.
    unsafe { drop(Box::from_raw(data as *mut Waker)) };
}

unsafe extern "C" fn waker_noop(_: *mut c_void) {}

struct AbiFuture(Option<TslAsyncTask>);

impl Drop for AbiFuture {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            // SAFETY: task was not consumed by `finish`; drop its state now.
            unsafe { (task.drop_fn)(task.state) };
        }
    }
}

impl Future for AbiFuture {
    type Output = asyncs::Finish;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Some(task) = self.0.as_ref() else {
            panic!("AbiFuture polled after completion");
        };
        let borrowed_waker = TslWaker {
            data: cx.waker() as *const Waker as *mut c_void,
            clone_fn: waker_clone,
            wake_fn: waker_wake_by_ref,
            wake_by_ref_fn: waker_wake_by_ref,
            drop_fn: waker_noop,
        };
        // SAFETY: `task.state` is live and `borrowed_waker` is valid for this
        // call.
        let status = unsafe { (task.poll)(task.state, &borrowed_waker) };
        if status == TSL_POLL_READY {
            let task = self.0.take().expect("task present");
            let finish: asyncs::Finish = Box::new(move |heap: &mut Heap| {
                let mut ret = 0;
                let mut error = TslError {
                    kind: 0,
                    message: TslStr::EMPTY,
                    free: None,
                };
                let mut abi_cx = AbiCx::Finish(heap);
                // SAFETY: `finish` consumes `task.state` once on the VM thread.
                let status = unsafe {
                    (task.finish)(
                        task.state,
                        &HOST_API,
                        &mut abi_cx as *mut AbiCx<'_, '_> as *mut TslCx,
                        &mut ret,
                        &mut error,
                    )
                };
                if status == TSL_OK {
                    Ok(ret)
                } else {
                    Err(unsafe { take_error(error) })
                }
            });
            Poll::Ready(finish)
        } else {
            Poll::Pending
        }
    }
}

unsafe extern "C" fn api_start_async(
    cx: *mut TslCx,
    task: TslAsyncTask,
    fulfill: TslRaw,
    reject: TslRaw,
) -> i32 {
    let future = Box::pin(AbiFuture(Some(task)));
    // SAFETY: `cx` is a valid `AbiCx::Host`.
    match unsafe { asyncs::start_boxed(abi_cx(cx).host(), future, fulfill, reject) } {
        Ok(_) => TSL_OK,
        Err(_) => TSL_ERROR,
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

/// Wraps a `TslFnDesc` as a VM [`HostFn`] closure expecting `expected_args`
/// raw arguments.
fn wrap_abi_fn(f: &TslFnDesc, expected_args: usize) -> HostFn {
    let data = f.data;
    let call = f.call;
    Box::new(move |cx: &mut HostCx<'_>, args: &[TslRaw]| {
        debug_assert_eq!(args.len(), expected_args);
        let mut ret = 0;
        let mut error = TslError {
            kind: 0,
            message: TslStr::EMPTY,
            free: None,
        };
        let mut abi_cx = AbiCx::Host(cx);
        // SAFETY: the function was described by the extension; the arguments
        // match its declared parameters.
        let status = unsafe {
            call(
                data,
                &HOST_API,
                &mut abi_cx as *mut AbiCx<'_, '_> as *mut TslCx,
                args.as_ptr(),
                &mut ret,
                &mut error,
            )
        };
        if status == TSL_OK {
            return Ok(ret);
        }
        Err(unsafe { take_error(error) })
    })
}

unsafe fn fn_param_names_and_doc(f: &TslFnDesc) -> (Vec<String>, Option<String>) {
    unsafe {
        let n_params = f.n_params as usize;
        let param_names = if !f.param_names.is_null() && n_params > 0 {
            std::slice::from_raw_parts(f.param_names, n_params)
                .iter()
                .map(|s| s.as_str().to_string())
                .collect()
        } else {
            Vec::new()
        };
        let doc = f.doc.as_str();
        let doc = (!doc.is_empty()).then(|| doc.to_string());
        (param_names, doc)
    }
}

unsafe fn format_abi_params(f: &TslFnDesc) -> String {
    unsafe {
        let params = if f.n_params == 0 || f.params.is_null() {
            &[][..]
        } else {
            std::slice::from_raw_parts(f.params, f.n_params as usize)
        };
        params
            .iter()
            .enumerate()
            .map(|(i, t)| format!("a{i}: {}", t.as_str()))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

// ---------------------------------------------------------------------------
// Extension registration (static & dynamic)
// ---------------------------------------------------------------------------

impl Vm {
    /// Registers a statically linked extension (`tsl-native` / `tsl-abi`) and
    /// returns its name. Must be called before [`Vm::load`].
    ///
    /// Already-registered host modules and virtual TypeScript modules are
    /// skipped so composable extensions with shared dependencies can be
    /// registered in any order.
    pub fn register_extension(&mut self, entry: tsl_abi::EntryFn) -> Result<String> {
        if self.is_loaded() {
            return Err(Error::State(
                "native extensions must be registered before loading a module".into(),
            ));
        }
        // SAFETY: `entry` follows the `tsl-abi` contract.
        let desc = unsafe { entry(&HOST_API) };
        self.register_extension_ptr("<static extension>", desc)
    }

    /// Loads a dynamically linked extension (a `cdylib` built with
    /// `tsl-native`) and registers its host modules and embedded TypeScript
    /// modules; returns its name. Loading runs the library's code: only load
    /// trusted files. The library stays loaded until the process exits.
    #[cfg(feature = "native-dylib")]
    pub fn load_native(&mut self, path: impl AsRef<std::path::Path>) -> Result<String> {
        let path = path.as_ref();
        let origin = path.display().to_string();
        let fail = |what: String| Error::Native(format!("`{origin}`: {what}"));
        if self.is_loaded() {
            return Err(Error::State(
                "native modules must be loaded before loading a module".into(),
            ));
        }
        // SAFETY: loading a library runs its initializers; the caller trusts
        // the file.
        let lib = unsafe { libloading::Library::new(path) }.map_err(|e| fail(e.to_string()))?;
        // SAFETY: the symbol has the ABI's entry type.
        let entry: tsl_abi::EntryFn = unsafe {
            *lib.get::<tsl_abi::EntryFn>(b"tsl_native_module_v1\0")
                .map_err(|e| fail(format!("not a ts-lite native extension ({e})")))?
        };
        // SAFETY: the entry point takes the function table.
        let desc = unsafe { entry(&HOST_API) };
        let name = self.register_extension_ptr(&origin, desc)?;
        // Never unloaded (design doc 6.8).
        std::mem::forget(lib);
        Ok(name)
    }

    /// Scans `dir` for dynamic native extensions matching the platform shared
    /// library suffix (`.dll` / `.so` / `.dylib`) in lexicographical order and
    /// loads all ts-lite extensions found.
    ///
    /// Shared libraries in `dir` that do not export `tsl_native_module_v1`
    /// (e.g. unrelated C dependency libraries) are skipped cleanly. Required
    /// modules declared via `Extension::requires` are validated after the whole
    /// directory has been loaded, so load order within `dir` does not matter.
    #[cfg(feature = "native-dylib")]
    pub fn load_native_dir(&mut self, dir: impl AsRef<std::path::Path>) -> Result<Vec<String>> {
        let dir = dir.as_ref();
        if self.is_loaded() {
            return Err(Error::State(
                "native modules must be loaded before loading a module".into(),
            ));
        }
        let entries = std::fs::read_dir(dir).map_err(|e| {
            Error::Native(format!(
                "cannot read extension directory `{}`: {e}",
                dir.display()
            ))
        })?;
        let mut paths = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| {
                Error::Native(format!(
                    "cannot read entry in extension directory `{}`: {e}",
                    dir.display()
                ))
            })?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if fname.ends_with(std::env::consts::DLL_SUFFIX) {
                paths.push(path);
            }
        }
        paths.sort();

        let mut loaded = Vec::new();
        for path in paths {
            let origin = path.display().to_string();
            // SAFETY: loading a library runs its initializers; the caller
            // explicitly opted into trusting this directory.
            let lib = unsafe { libloading::Library::new(&path) }
                .map_err(|e| Error::Native(format!("`{origin}`: {e}")))?;
            // SAFETY: probing for the ts-lite entry symbol. Unrelated DLLs
            // (such as C dependencies) are skipped cleanly.
            let entry: tsl_abi::EntryFn =
                match unsafe { lib.get::<tsl_abi::EntryFn>(b"tsl_native_module_v1\0") } {
                    Ok(sym) => *sym,
                    Err(_) => continue,
                };
            // SAFETY: the entry point takes the VM's function table.
            let desc = unsafe { entry(&HOST_API) };
            let name = self.register_extension_ptr(&origin, desc)?;
            std::mem::forget(lib);
            loaded.push(name);
        }
        self.validate_extension_requires()?;
        Ok(loaded)
    }

    /// Verifies that every module declared in `Extension::requires` is
    /// registered on this VM.
    pub(crate) fn validate_extension_requires(&self) -> Result<()> {
        for (ext, req) in &self.ext_requires {
            if !self.has_module(req) && !self.has_ts_module(req) {
                return Err(Error::Native(format!(
                    "extension `{ext}` requires module `{req}`, which is not registered"
                )));
            }
        }
        Ok(())
    }

    fn register_extension_ptr(
        &mut self,
        origin: &str,
        desc: *const TslExtensionDesc,
    ) -> Result<String> {
        let fail = |what: String| Error::Native(format!("`{origin}`: {what}"));
        if desc.is_null() {
            return Err(fail(
                "the extension was built for another ABI version".into(),
            ));
        }
        // SAFETY: an extension description that lives until the process exits.
        let desc: &'static TslExtensionDesc = unsafe { &*desc };
        if desc.abi_version != tsl_abi::ABI_VERSION
            || (desc.size as usize) < std::mem::size_of::<TslExtensionDesc>()
        {
            return Err(fail(format!(
                "ABI version {} is not supported (expected {})",
                desc.abi_version,
                tsl_abi::ABI_VERSION
            )));
        }

        // SAFETY: descriptor slices live until process exit.
        let (ext_name, modules, ts_modules, requires) = unsafe {
            (
                desc.name.as_str(),
                if desc.n_modules == 0 {
                    &[][..]
                } else {
                    std::slice::from_raw_parts(desc.modules, desc.n_modules as usize)
                },
                if desc.n_ts_modules == 0 {
                    &[][..]
                } else {
                    std::slice::from_raw_parts(desc.ts_modules, desc.n_ts_modules as usize)
                },
                if desc.n_requires == 0 || desc.requires.is_null() {
                    &[][..]
                } else {
                    std::slice::from_raw_parts(desc.requires, desc.n_requires as usize)
                },
            )
        };

        let ts_names: Vec<String> = ts_modules
            .iter()
            .map(|ts_desc| unsafe { ts_desc.name.as_str() }.to_string())
            .collect();

        for mod_desc in modules {
            // SAFETY: module descriptor holds valid UTF-8 and function/class
            // tables.
            let (mod_name, funcs, classes) = unsafe {
                (
                    mod_desc.name.as_str(),
                    if mod_desc.n_funcs == 0 || mod_desc.funcs.is_null() {
                        &[][..]
                    } else {
                        std::slice::from_raw_parts(mod_desc.funcs, mod_desc.n_funcs as usize)
                    },
                    if mod_desc.n_classes == 0 || mod_desc.classes.is_null() {
                        &[][..]
                    } else {
                        std::slice::from_raw_parts(mod_desc.classes, mod_desc.n_classes as usize)
                    },
                )
            };
            if self.has_module(mod_name) {
                continue;
            }
            // Validate all class and function signatures using the
            // declaration-file parser.
            let mut text = format!("declare module {mod_name:?} {{\n");
            let mut expected_sigs = funcs.len();
            for c in classes {
                expected_sigs += 1;
                // SAFETY: descriptions hold valid strings and slices.
                let (cname, ctor, methods) = unsafe {
                    (
                        c.name.as_str(),
                        (!c.ctor.is_null()).then(|| &*c.ctor),
                        if c.n_methods == 0 || c.methods.is_null() {
                            &[][..]
                        } else {
                            std::slice::from_raw_parts(c.methods, c.n_methods as usize)
                        },
                    )
                };
                text += &format!("  export class {cname} {{\n");
                if let Some(ctor) = ctor {
                    expected_sigs += 1;
                    let params = unsafe { format_abi_params(ctor) };
                    text += &format!("    constructor({params});\n");
                }
                for m in methods {
                    expected_sigs += 1;
                    let (mname, params, ret) =
                        unsafe { (m.name.as_str(), format_abi_params(m), m.ret.as_str()) };
                    text += &format!("    {mname}({params}): {ret};\n");
                }
                text += "  }\n";
            }
            for f in funcs {
                // SAFETY: descriptions hold valid strings.
                let (fname, params, ret) =
                    unsafe { (f.name.as_str(), format_abi_params(f), f.ret.as_str()) };
                text += &format!("  export function {fname}({params}): {ret};\n");
            }
            text += "}\n";
            let mut sources = crate::SourceMap::new();
            let file = sources.add(origin.to_string(), text);
            let (sigs, diags) = tsl_driver::host_declarations(&sources, file);
            if diags.has_errors() || sigs.len() != expected_sigs {
                return Err(fail(format!(
                    "invalid signatures in `{mod_name}`:\n{}",
                    sources.render_all(&diags)
                )));
            }
            let mut module = HostModule::new(mod_name);
            if (mod_desc.flags & module_flags::PRIVATE) != 0 {
                module = module.private_to(ts_names.iter().cloned());
            }
            let mut sig_iter = sigs.into_iter();
            for c in classes {
                let class_sig = sig_iter.next().expect("class sig");
                let (ctor_desc, methods_desc) = unsafe {
                    (
                        (!c.ctor.is_null()).then(|| &*c.ctor),
                        if c.n_methods == 0 || c.methods.is_null() {
                            &[][..]
                        } else {
                            std::slice::from_raw_parts(c.methods, c.n_methods as usize)
                        },
                    )
                };
                let ctor = ctor_desc.map(|cd| {
                    let sig = sig_iter.next().expect("ctor sig");
                    let (param_names, doc) = unsafe { fn_param_names_and_doc(cd) };
                    HostFnDef {
                        name: "constructor".to_string(),
                        params: sig.params,
                        ret: sig.ret,
                        f: wrap_abi_fn(cd, cd.n_params as usize),
                        param_names,
                        doc,
                        is_async: false,
                    }
                });
                let mut methods = Vec::with_capacity(methods_desc.len());
                for m in methods_desc {
                    let sig = sig_iter.next().expect("method sig");
                    let (param_names, doc) = unsafe { fn_param_names_and_doc(m) };
                    methods.push(HostFnDef {
                        name: sig.name,
                        params: sig.params,
                        ret: sig.ret,
                        f: wrap_abi_fn(m, m.n_params as usize + 1),
                        param_names,
                        doc,
                        is_async: false,
                    });
                }
                module = module.raw_class(HostClassDef {
                    name: class_sig.name,
                    ty: class_sig.ret,
                    ctor,
                    methods,
                });
            }
            for f in funcs {
                let sig = sig_iter.next().expect("fn sig");
                let is_async = (f.flags & fn_flags::ASYNC) != 0;
                let n_params = f.n_params as usize;
                let expected_args = if is_async { n_params + 2 } else { n_params };
                let run = wrap_abi_fn(f, expected_args);
                if is_async {
                    module = module.raw_async_func(&sig.name, &sig.params, sig.ret, run);
                } else {
                    module = module.raw_func(&sig.name, &sig.params, sig.ret, run);
                }
                let (param_names, doc) = unsafe { fn_param_names_and_doc(f) };
                if !param_names.is_empty() {
                    let refs: Vec<&str> = param_names.iter().map(String::as_str).collect();
                    module = module.with_param_names(&refs);
                }
                if let Some(doc) = doc {
                    module = module.with_doc(&doc);
                }
            }
            self.register_module(module)?;
        }

        for ts_desc in ts_modules {
            // SAFETY: TS module descriptor holds valid UTF-8.
            let (ts_name, ts_source) = unsafe { (ts_desc.name.as_str(), ts_desc.source.as_str()) };
            if !self.has_ts_module(ts_name) {
                self.register_ts_module(ts_name, ts_source)?;
            }
        }

        for req in requires {
            // SAFETY: required module name is valid UTF-8.
            let req = unsafe { req.as_str() };
            if !req.is_empty() {
                self.ext_requires
                    .push((ext_name.to_string(), req.to_string()));
            }
        }

        Ok(ext_name.to_string())
    }
}
