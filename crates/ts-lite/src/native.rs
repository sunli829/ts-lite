//! Loading dynamically linked native modules (design doc 6.8).

use tsl_abi::{error_kind, TslCx, TslError, TslHostApi, TslModuleDesc, TslRaw, TslStr};
use tsl_runtime::{array_get, array_len, array_set, ElemLayout, ErrorKind, RuntimeError};

use crate::{Error, HostCx, HostModule, Result, Vm};

/// The VM's function table for native modules.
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
};

/// The host call behind a `TslCx`.
///
/// # Safety
///
/// `cx` must be the `HostCx` passed to the native function being run.
unsafe fn host_cx<'a>(cx: *mut TslCx) -> &'a mut HostCx<'a> {
    // SAFETY: guaranteed by the caller.
    unsafe { &mut *(cx as *mut HostCx<'a>) }
}

// SAFETY (all functions): native modules pass the context of the running
// call and values of the types the declarations promise.

unsafe extern "C" fn str_get(cx: *mut TslCx, s: TslRaw) -> TslStr {
    unsafe { TslStr::new(&*host_cx(cx).str_for_call(s)) }
}

unsafe extern "C" fn str_new(cx: *mut TslCx, text: TslStr) -> TslRaw {
    unsafe { host_cx(cx).heap().alloc_str(text.as_str()) }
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
        size: size as u8,
        is_ref: is_ref != 0,
        prim: prim as u8,
    };
    unsafe { host_cx(cx).heap().alloc_array(layout, len) }
}

unsafe extern "C" fn api_array_set(_: *mut TslCx, a: TslRaw, i: u32, v: TslRaw) {
    unsafe { array_set(a, i as i64, v) };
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
    unsafe { host_cx(cx).heap().alloc_prim(kind as u8, v) }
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
        match host_cx(cx).call(func, args) {
            Ok(r) => {
                *ret = r;
                tsl_abi::TSL_OK
            }
            Err(e) => {
                let kind = match e.kind {
                    ErrorKind::TypeError => error_kind::TYPE_ERROR,
                    ErrorKind::RangeError => error_kind::RANGE_ERROR,
                    _ => error_kind::ERROR,
                };
                let message = e.message.into_bytes().into_boxed_slice();
                let len = message.len();
                *error = TslError {
                    kind,
                    message: TslStr {
                        ptr: Box::into_raw(message) as *const u8,
                        len,
                    },
                    free: Some(free_message),
                };
                tsl_abi::TSL_ERROR
            }
        }
    }
}

impl Vm {
    /// Loads a native module (a `cdylib` built with `tsl-native`) and
    /// registers it like [`Vm::register_module`]; returns its name. Loading
    /// runs the library's code: only load trusted files. The library stays
    /// loaded until the process exits.
    pub fn load_native(&mut self, path: impl AsRef<std::path::Path>) -> Result<String> {
        let path = path.as_ref();
        let fail = |what: String| Error::Native(format!("`{}`: {what}", path.display()));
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
                .map_err(|e| fail(format!("not a ts-lite native module ({e})")))?
        };
        // SAFETY: the entry point takes the function table.
        let desc = unsafe { entry(&HOST_API) };
        if desc.is_null() {
            return Err(fail("the module was built for another ABI version".into()));
        }
        // SAFETY: a module description that lives until the process exits.
        let desc: &'static TslModuleDesc = unsafe { &*desc };
        if desc.abi_version != tsl_abi::ABI_VERSION
            || (desc.size as usize) < std::mem::size_of::<TslModuleDesc>()
        {
            return Err(fail(format!(
                "ABI version {} is not supported (expected {})",
                desc.abi_version,
                tsl_abi::ABI_VERSION
            )));
        }
        // SAFETY: as above.
        let (name, funcs) = unsafe {
            (
                desc.name.as_str(),
                std::slice::from_raw_parts(desc.funcs, desc.n_funcs as usize),
            )
        };
        // The signatures are declarations: check them with the
        // declaration-file parser.
        let mut text = format!("declare module {name:?} {{\n");
        for f in funcs {
            // SAFETY: descriptions hold valid strings.
            let (fname, params, ret) = unsafe {
                (
                    f.name.as_str(),
                    std::slice::from_raw_parts(f.params, f.n_params as usize),
                    f.ret.as_str(),
                )
            };
            let params: Vec<String> = params
                .iter()
                .enumerate()
                .map(|(i, t)| format!("a{i}: {}", unsafe { t.as_str() }))
                .collect();
            text += &format!("  export function {fname}({}): {ret};\n", params.join(", "));
        }
        text += "}\n";
        let mut sources = crate::SourceMap::new();
        let file = sources.add(path.display().to_string(), text);
        let (sigs, diags) = tsl_driver::host_declarations(&sources, file);
        if diags.has_errors() || sigs.len() != funcs.len() {
            return Err(fail(format!(
                "invalid signatures:\n{}",
                sources.render_all(&diags)
            )));
        }
        let mut module = HostModule::new(name);
        for (f, sig) in funcs.iter().zip(sigs) {
            let data = f.data;
            let call = f.call;
            let n = f.n_params as usize;
            let run = move |cx: &mut HostCx<'_>, args: &[TslRaw]| {
                debug_assert_eq!(args.len(), n);
                let mut ret = 0;
                let mut error = TslError {
                    kind: 0,
                    message: TslStr::EMPTY,
                    free: None,
                };
                // SAFETY: the function was described by the module; the
                // arguments match its declared parameters.
                let status = unsafe {
                    call(
                        data,
                        &HOST_API,
                        cx as *mut HostCx<'_> as *mut TslCx,
                        args.as_ptr(),
                        &mut ret,
                        &mut error,
                    )
                };
                if status == tsl_abi::TSL_OK {
                    return Ok(ret);
                }
                // SAFETY: the module filled in the error.
                let message = unsafe { error.message.as_str() }.to_string();
                if let Some(free) = error.free {
                    // SAFETY: freed once by the module's own function.
                    unsafe { free(error.message) };
                }
                Err(match error.kind {
                    error_kind::TYPE_ERROR => RuntimeError::new(ErrorKind::TypeError, message),
                    error_kind::RANGE_ERROR => RuntimeError::range(message),
                    _ => RuntimeError::host(message),
                })
            };
            module = module.raw_func(&sig.name, &sig.params, sig.ret, run);
            // SAFETY: descriptions hold valid strings.
            unsafe {
                if !f.param_names.is_null() {
                    let names = std::slice::from_raw_parts(f.param_names, n);
                    let names: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
                    module = module.with_param_names(&names);
                }
                let doc = f.doc.as_str();
                if !doc.is_empty() {
                    module = module.with_doc(doc);
                }
            }
        }
        self.register_module(module)?;
        // Never unloaded (design doc 6.8).
        std::mem::forget(lib);
        Ok(name.to_string())
    }
}
