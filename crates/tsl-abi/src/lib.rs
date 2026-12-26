//! The stable C ABI between ts-lite and native extensions (static or
//! dynamically linked, design doc 6.8).
//!
//! An extension exposes an [`EntryFn`] (statically via a Rust function pointer
//! passed to `Vm::register_extension`, or dynamically via a `cdylib` exporting
//! [`ENTRY_SYMBOL`] loaded with `Vm::load_native`). The VM calls it once with
//! its function table ([`TslHostApi`]) and receives the extension's description
//! ([`TslExtensionDesc`]), which may bundle zero or more Rust host modules
//! ([`TslModuleDesc`]) and zero or more embedded TypeScript wrapper modules
//! ([`TslTsModuleDesc`]).
//!
//! Everything that crosses the boundary is `#[repr(C)]`, starts with its
//! `size` (so that fields can be appended later) and uses only C types.
//! Values are raw 64-bit VM values ([`TslRaw`]); the extension never reads VM
//! memory itself, only through the function table. Memory is freed by the
//! side that allocated it.

#![no_std]

use core::ffi::c_void;

/// Version of this ABI; the VM refuses extensions built for another version.
pub const ABI_VERSION: u32 = 1;

/// The symbol a dynamically linked extension exports.
pub const ENTRY_SYMBOL: &str = "tsl_native_module_v1";

/// The extension's entry point: returns its description, which must stay
/// valid as long as the process runs.
pub type EntryFn = unsafe extern "C" fn(api: *const TslHostApi) -> *const TslExtensionDesc;

/// A raw VM value: a number, a boolean, or an opaque reference.
pub type TslRaw = u64;

/// `undefined` as a reference value.
pub const TSL_UNDEFINED: TslRaw = 0;

/// `null` as a reference value.
pub const TSL_NULL: TslRaw = 8;

/// UTF-8 text borrowed for the duration of a call (or longer, as stated).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TslStr {
    pub ptr: *const u8,
    pub len: usize,
}

impl TslStr {
    pub const EMPTY: TslStr = TslStr {
        ptr: core::ptr::null(),
        len: 0,
    };

    pub fn new(s: &str) -> Self {
        Self {
            ptr: s.as_ptr(),
            len: s.len(),
        }
    }

    /// # Safety
    ///
    /// `self` must describe valid UTF-8 that outlives `'a`.
    pub unsafe fn as_str<'a>(self) -> &'a str {
        if self.len == 0 {
            return "";
        }
        // SAFETY: guaranteed by the caller.
        unsafe { core::str::from_utf8_unchecked(core::slice::from_raw_parts(self.ptr, self.len)) }
    }
}

/// The VM's side of one host function call (opaque to extensions).
#[repr(C)]
pub struct TslCx {
    _private: [u8; 0],
}

/// Status of a native function call.
pub const TSL_OK: i32 = 0;
/// The call failed; the error is in the [`TslError`].
pub const TSL_ERROR: i32 = 1;

/// Poll result of [`TslAsyncTask::poll`]: task is not ready yet.
pub const TSL_POLL_PENDING: i32 = 0;
/// Poll result of [`TslAsyncTask::poll`]: task finished; call `finish`.
pub const TSL_POLL_READY: i32 = 1;

/// Kinds of errors returned by native functions.
pub mod error_kind {
    pub const ERROR: u32 = 0;
    pub const TYPE_ERROR: u32 = 1;
    pub const RANGE_ERROR: u32 = 2;
    /// Ends the program (`process.exit`); the message is the exit code in
    /// decimal. TypeScript code cannot catch it.
    pub const EXIT: u32 = 3;
}

/// Bit flags on [`TslFnDesc::flags`].
pub mod fn_flags {
    /// Function is asynchronous: TypeScript sees `Promise<R>` and the VM
    /// appends `(fulfill, reject)` callbacks to the call arguments; the
    /// function starts an async task via [`super::TslHostApi::start_async`].
    pub const ASYNC: u32 = 1 << 0;
}

/// Bit flags on [`TslModuleDesc::flags`].
pub mod module_flags {
    /// Module is private to the extension that defines it: only embedded
    /// TypeScript modules belonging to the same [`super::TslExtensionDesc`]
    /// may `import` it, and it is omitted from public host declarations.
    pub const PRIVATE: u32 = 1 << 0;
}

/// An error returned by a native function, or by a TypeScript function it
/// called. `message` was allocated by the side that filled it in, which
/// also provides `free`.
#[repr(C)]
pub struct TslError {
    pub kind: u32,
    pub message: TslStr,
    pub free: Option<unsafe extern "C" fn(message: TslStr)>,
}

/// An opaque VM waker passed into [`TslAsyncTask::poll`].
///
/// The waker passed to `poll` is borrowed for the duration of `poll`; calling
/// `clone_fn` returns an owned [`TslWaker`] that may be sent across threads
/// and must eventually be consumed by `wake_fn` or `drop_fn`.
#[repr(C)]
pub struct TslWaker {
    pub data: *mut c_void,
    pub clone_fn: unsafe extern "C" fn(data: *mut c_void) -> TslWaker,
    pub wake_fn: unsafe extern "C" fn(data: *mut c_void),
    pub wake_by_ref_fn: unsafe extern "C" fn(data: *mut c_void),
    pub drop_fn: unsafe extern "C" fn(data: *mut c_void),
}

/// An async host task started by an `async #[ts_fn]`.
#[repr(C)]
pub struct TslAsyncTask {
    pub state: *mut c_void,
    /// Polls the task once. Returns [`TSL_POLL_PENDING`] or [`TSL_POLL_READY`].
    /// Must not touch the VM heap or unwind.
    pub poll: unsafe extern "C" fn(state: *mut c_void, waker: *const TslWaker) -> i32,
    /// Converts the finished result into a VM value (or [`TslError`]) on the
    /// VM thread and frees `state`. Returns [`TSL_OK`] or [`TSL_ERROR`].
    /// Must not unwind.
    pub finish: unsafe extern "C" fn(
        state: *mut c_void,
        api: *const TslHostApi,
        cx: *mut TslCx,
        ret: *mut TslRaw,
        error: *mut TslError,
    ) -> i32,
    /// Frees `state` if the task is dropped before `finish` runs (e.g. when
    /// the VM is dropped while tasks are still pending).
    pub drop_fn: unsafe extern "C" fn(state: *mut c_void),
}

/// The functions the VM provides to native extensions.
#[repr(C)]
pub struct TslHostApi {
    pub size: u32,
    pub abi_version: u32,
    /// The text of a string value (valid during the call).
    pub str_get: unsafe extern "C" fn(cx: *mut TslCx, s: TslRaw) -> TslStr,
    /// A new string value with a copy of `text`.
    pub str_new: unsafe extern "C" fn(cx: *mut TslCx, text: TslStr) -> TslRaw,
    pub array_len: unsafe extern "C" fn(cx: *mut TslCx, array: TslRaw) -> u32,
    pub array_get: unsafe extern "C" fn(cx: *mut TslCx, array: TslRaw, index: u32) -> TslRaw,
    /// A new array of `len` zero elements of `elem_size` bytes (1, 4 or 8;
    /// `is_ref` for references; `prim` is the primitive kind as for
    /// `box_prim`, or 255 for references). When `is_ref != 0`, the VM uses its
    /// own reference slot size (8 bytes).
    pub array_new: unsafe extern "C" fn(
        cx: *mut TslCx,
        elem_size: u32,
        is_ref: u32,
        prim: u32,
        len: u32,
    ) -> TslRaw,
    pub array_set: unsafe extern "C" fn(cx: *mut TslCx, array: TslRaw, index: u32, v: TslRaw),
    /// The array's elements, stored contiguously (valid during the call).
    pub array_data: unsafe extern "C" fn(cx: *mut TslCx, array: TslRaw) -> *mut u8,
    /// Boxes a primitive (kind in the order f64, f32, i32, i64, u8,
    /// boolean) for a union such as `number | null`.
    pub box_prim: unsafe extern "C" fn(cx: *mut TslCx, kind: u32, v: TslRaw) -> TslRaw,
    /// The value of a boxed primitive.
    pub unbox_prim: unsafe extern "C" fn(cx: *mut TslCx, v: TslRaw) -> TslRaw,
    /// Calls a TypeScript function value with `n` arguments; on failure
    /// fills `error` (to be freed with its `free`).
    pub call: unsafe extern "C" fn(
        cx: *mut TslCx,
        func: TslRaw,
        args: *const TslRaw,
        n: u32,
        ret: *mut TslRaw,
        error: *mut TslError,
    ) -> i32,
    /// Schedules an async host task whose completion settles `(fulfill,
    /// reject)`. Returns [`TSL_OK`] on success or [`TSL_ERROR`] if async is not
    /// set up (in which case `task.drop_fn` is called by the VM).
    pub start_async: unsafe extern "C" fn(
        cx: *mut TslCx,
        task: TslAsyncTask,
        fulfill: TslRaw,
        reject: TslRaw,
    ) -> i32,
    /// Retrieves per-VM extension state previously stored under `key` (null if
    /// absent).
    pub vm_data_get: unsafe extern "C" fn(cx: *mut TslCx, key: TslStr) -> *mut c_void,
    /// Stores per-VM extension state under `key`, replacing (and dropping via
    /// its `drop_fn`) any previous value.
    pub vm_data_set: unsafe extern "C" fn(
        cx: *mut TslCx,
        key: TslStr,
        ptr: *mut c_void,
        drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    ),
    /// Number of VM CLI/script arguments (`Vm::set_args`).
    pub vm_args_len: unsafe extern "C" fn(cx: *mut TslCx) -> u32,
    /// Argument `index` of the VM's argument list (valid during the call).
    pub vm_args_get: unsafe extern "C" fn(cx: *mut TslCx, index: u32) -> TslStr,
    /// Runs `work(data)` on the VM's managed blocking thread pool.
    pub spawn_blocking:
        unsafe extern "C" fn(work: unsafe extern "C" fn(data: *mut c_void), data: *mut c_void),
    /// Invokes `on_done(data)` after `ms` milliseconds on the VM's timer.
    pub sleep_ms: unsafe extern "C" fn(
        ms: u64,
        on_done: unsafe extern "C" fn(data: *mut c_void),
        data: *mut c_void,
    ),
    /// Allocates a GC-managed host object owning `ptr`, calling `drop_fn(ptr)`
    /// when the object is collected or the VM is dropped.
    pub host_obj_new: unsafe extern "C" fn(
        cx: *mut TslCx,
        ptr: *mut c_void,
        drop_fn: unsafe extern "C" fn(*mut c_void),
    ) -> TslRaw,
    /// Returns the opaque Rust pointer owned by a host object created via
    /// [`TslHostApi::host_obj_new`].
    pub host_obj_ptr: unsafe extern "C" fn(cx: *mut TslCx, obj: TslRaw) -> *mut c_void,
}

/// A function exported by a native host module.
#[repr(C)]
pub struct TslFnDesc {
    pub size: u32,
    /// Bitmask of [`fn_flags`].
    pub flags: u32,
    pub name: TslStr,
    /// Parameter and result types in TypeScript declaration syntax
    /// (`number`, `string[]`, `i32 | null`, ...).
    pub params: *const TslStr,
    pub n_params: u32,
    /// Return type (for async functions, the awaited inner type `R` of
    /// `Promise<R>`).
    pub ret: TslStr,
    /// Parameter names (`n_params` of them) and documentation, for
    /// declarations; may be empty.
    pub param_names: *const TslStr,
    pub doc: TslStr,
    /// Passed back to `call`.
    pub data: *mut c_void,
    /// Runs the function: reads `n_params` arguments (plus `fulfill`, `reject`
    /// when `flags & fn_flags::ASYNC != 0`), writes the result to `ret` and
    /// returns [`TSL_OK`], or fills `error` and returns [`TSL_ERROR`].
    /// Must not unwind.
    pub call: unsafe extern "C" fn(
        data: *mut c_void,
        api: *const TslHostApi,
        cx: *mut TslCx,
        args: *const TslRaw,
        ret: *mut TslRaw,
        error: *mut TslError,
    ) -> i32,
}

/// A host class exported by a native host module.
#[repr(C)]
pub struct TslClassDesc {
    pub size: u32,
    /// Class name in TypeScript, e.g. `Account`.
    pub name: TslStr,
    /// Optional constructor (`null` if TypeScript cannot call `new Name(...)`).
    pub ctor: *const TslFnDesc,
    /// Instance methods (`n_methods` entries); each method's `call` receives
    /// `this` as `args[0]` followed by its `n_params` arguments.
    pub methods: *const TslFnDesc,
    pub n_methods: u32,
}

/// A native host module's description (one `host:*` / `native:*` namespace).
#[repr(C)]
pub struct TslModuleDesc {
    pub size: u32,
    /// Bitmask of [`module_flags`].
    pub flags: u32,
    /// The module name used in `import`, e.g. `native:path` or `host:math`.
    pub name: TslStr,
    pub funcs: *const TslFnDesc,
    pub n_funcs: u32,
    pub classes: *const TslClassDesc,
    pub n_classes: u32,
}

/// A virtual TypeScript module bundled with an extension.
#[repr(C)]
pub struct TslTsModuleDesc {
    pub size: u32,
    /// The module name used in `import`, e.g. `ext:image` or `fs`.
    pub name: TslStr,
    /// The UTF-8 TypeScript source code.
    pub source: TslStr,
}

/// Top-level descriptor returned by an extension's [`EntryFn`].
///
/// An extension can bundle any number of Rust host modules and virtual
/// TypeScript wrapper modules, and declare required module names validated
/// before running scripts.
#[repr(C)]
pub struct TslExtensionDesc {
    pub size: u32,
    pub abi_version: u32,
    /// Extension name (returned by `Vm::register_extension` /
    /// `Vm::load_native`).
    pub name: TslStr,
    pub modules: *const TslModuleDesc,
    pub n_modules: u32,
    pub ts_modules: *const TslTsModuleDesc,
    pub n_ts_modules: u32,
    /// Required host or virtual TS module names (e.g. `"buffer"`).
    pub requires: *const TslStr,
    pub n_requires: u32,
}
