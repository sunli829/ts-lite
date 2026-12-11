//! The stable C ABI between ts-lite and dynamically linked native modules
//! (design doc 6.8).
//!
//! A native module is a `cdylib` exporting [`ENTRY_SYMBOL`] with the type
//! [`EntryFn`]. The VM calls it once with its function table
//! ([`TslHostApi`]) and gets the module's description ([`TslModuleDesc`]).
//! Everything that crosses the boundary is `#[repr(C)]`, starts with its
//! `size` (so that fields can be appended later) and uses only C types.
//! Values are raw 64-bit VM values ([`TslRaw`]); the module never reads VM
//! memory itself, only through the function table. Memory is freed by the
//! side that allocated it.

#![no_std]

use core::ffi::c_void;

/// Version of this ABI; the VM refuses modules built for another version.
pub const ABI_VERSION: u32 = 1;

/// The symbol a native module exports.
pub const ENTRY_SYMBOL: &str = "tsl_native_module_v1";

/// The module's entry point: returns its description, which must stay
/// valid as long as the process runs.
pub type EntryFn = unsafe extern "C" fn(api: *const TslHostApi) -> *const TslModuleDesc;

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

/// The VM's side of one host function call (opaque to modules).
#[repr(C)]
pub struct TslCx {
    _private: [u8; 0],
}

/// Status of a native function call.
pub const TSL_OK: i32 = 0;
/// The call failed; the error is in the [`TslError`].
pub const TSL_ERROR: i32 = 1;

/// Kinds of errors returned by native functions.
pub mod error_kind {
    pub const ERROR: u32 = 0;
    pub const TYPE_ERROR: u32 = 1;
    pub const RANGE_ERROR: u32 = 2;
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

/// The functions the VM provides to native modules.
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
    /// `box_prim`, or 255 for references).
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
}

/// A function exported by a native module.
#[repr(C)]
pub struct TslFnDesc {
    pub size: u32,
    pub name: TslStr,
    /// Parameter and result types in TypeScript declaration syntax
    /// (`number`, `string[]`, `i32 | null`, ...).
    pub params: *const TslStr,
    pub n_params: u32,
    pub ret: TslStr,
    /// Parameter names (`n_params` of them) and documentation, for
    /// declarations; may be empty.
    pub param_names: *const TslStr,
    pub doc: TslStr,
    /// Passed back to `call`.
    pub data: *mut c_void,
    /// Runs the function: reads `n_params` arguments, writes the result to
    /// `ret` and returns [`TSL_OK`], or fills `error` and returns
    /// [`TSL_ERROR`]. Must not unwind.
    pub call: unsafe extern "C" fn(
        data: *mut c_void,
        api: *const TslHostApi,
        cx: *mut TslCx,
        args: *const TslRaw,
        ret: *mut TslRaw,
        error: *mut TslError,
    ) -> i32,
}

/// A native module's description.
#[repr(C)]
pub struct TslModuleDesc {
    pub size: u32,
    pub abi_version: u32,
    /// The module name used in `import`, e.g. `native:image`.
    pub name: TslStr,
    pub funcs: *const TslFnDesc,
    pub n_funcs: u32,
}
