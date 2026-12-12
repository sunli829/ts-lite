//! SDK for ts-lite native modules: Rust code built as a `cdylib` and loaded
//! by a VM at run time (`Vm::load_native`, design doc 6.8). It depends only
//! on the stable ABI (`tsl-abi`), not on the VM.
//!
//! ```ignore
//! use tsl_native::ts_module;
//!
//! #[ts_module(name = "native:text", crate = "tsl_native")]
//! mod text {
//!     #[ts_fn]
//!     pub fn shout(s: &str) -> String {
//!         s.to_uppercase()
//!     }
//! }
//!
//! tsl_native::export!(text::module());
//! ```
//!
//! The API mirrors the static one of `ts_lite` (`HostModule`, `HostCx`,
//! `TsValue`, `HostError`, `TsFunc`); values are converted through the
//! VM's function table instead of touching VM memory.

pub use tsl_abi as abi;
use tsl_abi::{error_kind, TslCx, TslError, TslHostApi, TslRaw, TslStr};
pub use tsl_macros::{ts_fn, ts_module};

/// A raw VM value.
pub type Raw = TslRaw;

/// The VM's side of a host function call.
pub struct HostCx<'a> {
    api: &'a TslHostApi,
    cx: *mut TslCx,
}

impl HostCx<'_> {
    /// The text of a string value.
    pub fn str(&mut self, raw: Raw) -> &str {
        // SAFETY: the VM returns valid UTF-8 that lives during the call.
        unsafe { (self.api.str_get)(self.cx, raw).as_str() }
    }

    /// A new string value.
    pub fn alloc_str(&mut self, text: &str) -> Raw {
        // SAFETY: `text` is valid during the call.
        unsafe { (self.api.str_new)(self.cx, TslStr::new(text)) }
    }

    /// Calls a TypeScript function value.
    pub fn call(&mut self, func: Raw, args: &[Raw]) -> Result<Raw, HostError> {
        let mut ret = 0;
        let mut error = TslError {
            kind: 0,
            message: TslStr::EMPTY,
            free: None,
        };
        // SAFETY: the arguments are valid VM values of this call.
        let status = unsafe {
            (self.api.call)(
                self.cx,
                func,
                args.as_ptr(),
                args.len() as u32,
                &mut ret,
                &mut error,
            )
        };
        if status == tsl_abi::TSL_OK {
            return Ok(ret);
        }
        // SAFETY: the VM filled in the error.
        let message = unsafe { error.message.as_str() }.to_string();
        if let Some(free) = error.free {
            // SAFETY: freed once, by the allocating side's function.
            unsafe { free(error.message) };
        }
        Err(HostError {
            kind: error.kind,
            message,
        })
    }
}

/// An error returned to TypeScript (thrown there as an `Error`,
/// `TypeError` or `RangeError`).
#[derive(Debug, Clone)]
pub struct HostError {
    kind: u32,
    message: String,
}

impl HostError {
    pub fn msg(message: impl std::fmt::Display) -> Self {
        Self {
            kind: error_kind::ERROR,
            message: message.to_string(),
        }
    }

    pub fn type_error(message: impl Into<String>) -> Self {
        Self {
            kind: error_kind::TYPE_ERROR,
            message: message.into(),
        }
    }

    pub fn range_error(message: impl Into<String>) -> Self {
        Self {
            kind: error_kind::RANGE_ERROR,
            message: message.into(),
        }
    }
}

impl<E: std::error::Error> From<E> for HostError {
    fn from(e: E) -> Self {
        Self::msg(e)
    }
}

/// A Rust type that maps to a TypeScript value type; values are copied.
pub trait TsValue: Sized {
    /// The kind of boxed primitive (primitives are boxed inside unions).
    const PRIM: Option<u32> = None;
    /// Size of an array element of this type in bytes.
    const ELEM_SIZE: u32 = 8;

    /// The TypeScript type, in declaration syntax.
    fn ts_type() -> String;
    fn to_raw(self, cx: &mut HostCx<'_>) -> Raw;
    fn from_raw(cx: &mut HostCx<'_>, raw: Raw) -> Self;
}

macro_rules! prim {
    ($t:ty, $name:literal, $kind:literal, $size:literal, |$v:ident| $to:expr, |$r:ident| $from:expr) => {
        impl TsValue for $t {
            const PRIM: Option<u32> = Some($kind);
            const ELEM_SIZE: u32 = $size;

            fn ts_type() -> String {
                $name.to_string()
            }

            fn to_raw(self, _: &mut HostCx<'_>) -> Raw {
                let $v = self;
                $to
            }

            fn from_raw(_: &mut HostCx<'_>, $r: Raw) -> Self {
                $from
            }
        }
    };
}

prim!(f64, "number", 0, 8, |v| v.to_bits(), |r| f64::from_bits(r));
prim!(
    f32,
    "f32",
    1,
    4,
    |v| v.to_bits() as Raw,
    |r| f32::from_bits(r as u32)
);
prim!(i32, "i32", 2, 4, |v| v as u32 as Raw, |r| r as u32 as i32);
prim!(i64, "i64", 3, 8, |v| v as Raw, |r| r as i64);
prim!(u8, "u8", 4, 1, |v| v as Raw, |r| r as u8);
prim!(bool, "boolean", 5, 1, |v| v as Raw, |r| r != 0);

impl TsValue for String {
    fn ts_type() -> String {
        "string".to_string()
    }

    fn to_raw(self, cx: &mut HostCx<'_>) -> Raw {
        cx.alloc_str(&self)
    }

    fn from_raw(cx: &mut HostCx<'_>, raw: Raw) -> Self {
        cx.str(raw).to_string()
    }
}

/// `T | null`.
impl<T: TsValue> TsValue for Option<T> {
    fn ts_type() -> String {
        format!("{} | null", T::ts_type())
    }

    fn to_raw(self, cx: &mut HostCx<'_>) -> Raw {
        match self {
            None => tsl_abi::TSL_NULL,
            Some(v) => {
                let raw = v.to_raw(cx);
                match T::PRIM {
                    // SAFETY: a primitive value of the right kind.
                    Some(kind) => unsafe { (cx.api.box_prim)(cx.cx, kind, raw) },
                    None => raw,
                }
            }
        }
    }

    fn from_raw(cx: &mut HostCx<'_>, raw: Raw) -> Self {
        // `null` or `undefined`.
        if raw <= tsl_abi::TSL_NULL {
            return None;
        }
        let raw = match T::PRIM {
            // SAFETY: a boxed primitive.
            Some(_) => unsafe { (cx.api.unbox_prim)(cx.cx, raw) },
            None => raw,
        };
        Some(T::from_raw(cx, raw))
    }
}

/// `T[]` (copied).
impl<T: TsValue> TsValue for Vec<T> {
    fn ts_type() -> String {
        let t = T::ts_type();
        if t.contains(' ') {
            format!("({t})[]")
        } else {
            format!("{t}[]")
        }
    }

    fn to_raw(self, cx: &mut HostCx<'_>) -> Raw {
        let is_ref = T::PRIM.is_none() as u32;
        // SAFETY: a new array of this element layout.
        let prim = T::PRIM.unwrap_or(255);
        let arr =
            unsafe { (cx.api.array_new)(cx.cx, T::ELEM_SIZE, is_ref, prim, self.len() as u32) };
        for (i, v) in self.into_iter().enumerate() {
            let raw = v.to_raw(cx);
            // SAFETY: `i` is in bounds.
            unsafe { (cx.api.array_set)(cx.cx, arr, i as u32, raw) };
        }
        arr
    }

    fn from_raw(cx: &mut HostCx<'_>, raw: Raw) -> Self {
        // SAFETY: `raw` is an array value.
        let n = unsafe { (cx.api.array_len)(cx.cx, raw) };
        (0..n)
            .map(|i| {
                // SAFETY: `i` is in bounds.
                let v = unsafe { (cx.api.array_get)(cx.cx, raw, i) };
                T::from_raw(cx, v)
            })
            .collect()
    }
}

/// A TypeScript function value received by a host function; callable
/// during that call.
pub struct TsFunc<A, R> {
    raw: Raw,
    _t: std::marker::PhantomData<fn(A) -> R>,
}

/// Argument tuples of [`TsFunc`].
pub trait Args {
    fn types() -> Vec<String>;
    fn to_raws(self, cx: &mut HostCx<'_>) -> Vec<Raw>;
}

/// Results of [`TsFunc`] (values or `()`).
pub trait Ret: Sized {
    fn ts_type() -> String;
    fn from_raw(cx: &mut HostCx<'_>, raw: Raw) -> Self;
}

impl Ret for () {
    fn ts_type() -> String {
        "void".to_string()
    }

    fn from_raw(_: &mut HostCx<'_>, _: Raw) -> Self {}
}

impl<T: TsValue> Ret for T {
    fn ts_type() -> String {
        T::ts_type()
    }

    fn from_raw(cx: &mut HostCx<'_>, raw: Raw) -> Self {
        T::from_raw(cx, raw)
    }
}

macro_rules! args {
    ($($a:ident),*) => {
        impl<$($a: TsValue),*> Args for ($($a,)*) {
            fn types() -> Vec<String> {
                vec![$($a::ts_type()),*]
            }

            #[allow(non_snake_case, unused_variables)]
            fn to_raws(self, cx: &mut HostCx<'_>) -> Vec<Raw> {
                let ($($a,)*) = self;
                vec![$($a.to_raw(cx)),*]
            }
        }
    };
}

args!();
args!(A);
args!(A, B);
args!(A, B, C);
args!(A, B, C, D);

impl<A: Args, R: Ret> TsFunc<A, R> {
    /// Calls the function; an error thrown by it is returned.
    pub fn call(&self, cx: &mut HostCx<'_>, args: A) -> Result<R, HostError> {
        let raws = args.to_raws(cx);
        let r = cx.call(self.raw, &raws)?;
        Ok(R::from_raw(cx, r))
    }
}

impl<A: Args, R: Ret> TsValue for TsFunc<A, R> {
    fn ts_type() -> String {
        let params: Vec<String> = A::types()
            .iter()
            .enumerate()
            .map(|(i, t)| format!("a{i}: {t}"))
            .collect();
        format!("({}) => {}", params.join(", "), R::ts_type())
    }

    fn to_raw(self, _: &mut HostCx<'_>) -> Raw {
        self.raw
    }

    fn from_raw(_: &mut HostCx<'_>, raw: Raw) -> Self {
        Self {
            raw,
            _t: std::marker::PhantomData,
        }
    }
}

/// Results of host functions: values, `()` and `Result`s of them.
pub trait HostResult {
    fn ts_type() -> String;
    fn into_result(self, cx: &mut HostCx<'_>) -> Result<Raw, HostError>;
}

impl<T: TsValue> HostResult for T {
    fn ts_type() -> String {
        T::ts_type()
    }

    fn into_result(self, cx: &mut HostCx<'_>) -> Result<Raw, HostError> {
        Ok(self.to_raw(cx))
    }
}

impl HostResult for () {
    fn ts_type() -> String {
        "void".to_string()
    }

    fn into_result(self, _: &mut HostCx<'_>) -> Result<Raw, HostError> {
        Ok(0)
    }
}

impl<T: HostResult, E: Into<HostError>> HostResult for Result<T, E> {
    fn ts_type() -> String {
        T::ts_type()
    }

    fn into_result(self, cx: &mut HostCx<'_>) -> Result<Raw, HostError> {
        match self {
            Ok(v) => v.into_result(cx),
            Err(e) => Err(e.into()),
        }
    }
}

/// Element types of arrays that can be borrowed as `&[T]` / `&mut [T]`.
pub trait ArrayElem: TsValue + Copy {}

impl ArrayElem for u8 {}
impl ArrayElem for i32 {}
impl ArrayElem for i64 {}
impl ArrayElem for f32 {}
impl ArrayElem for f64 {}
impl ArrayElem for bool {}

type RawFn = Box<dyn Fn(&mut HostCx<'_>, &[Raw]) -> Result<Raw, HostError>>;

struct FnDef {
    name: String,
    params: Vec<String>,
    ret: String,
    param_names: Vec<String>,
    doc: String,
    f: RawFn,
}

/// A native module: functions that TypeScript code imports.
pub struct HostModule {
    name: String,
    funcs: Vec<FnDef>,
}

impl HostModule {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            funcs: Vec::new(),
        }
    }

    /// Adds a function working on raw values (used by the macros).
    pub fn raw_func(
        mut self,
        name: &str,
        params: &[String],
        ret: String,
        f: impl Fn(&mut HostCx<'_>, &[Raw]) -> Result<Raw, HostError> + 'static,
    ) -> Self {
        self.funcs.push(FnDef {
            name: name.to_string(),
            params: params.to_vec(),
            ret,
            param_names: Vec::new(),
            doc: String::new(),
            f: Box::new(f),
        });
        self
    }

    pub fn with_param_names(mut self, names: &[&str]) -> Self {
        if let Some(f) = self.funcs.last_mut() {
            f.param_names = names.iter().map(|n| n.to_string()).collect();
        }
        self
    }

    pub fn with_doc(mut self, doc: &str) -> Self {
        if let Some(f) = self.funcs.last_mut() {
            f.doc = doc.to_string();
        }
        self
    }
}

/// Leaks `s` (descriptors live as long as the process).
fn leak_str(s: String) -> TslStr {
    TslStr::new(Box::leak(s.into_boxed_str()))
}

unsafe extern "C" fn free_message(message: TslStr) {
    if !message.ptr.is_null() {
        // SAFETY: allocated by `leak_message` with this length.
        unsafe {
            drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
                message.ptr as *mut u8,
                message.len,
            )));
        }
    }
}

/// One exported function behind `TslFnDesc::data`.
struct Callable {
    f: RawFn,
    n_params: usize,
}

unsafe extern "C" fn call_fn(
    data: *mut std::ffi::c_void,
    api: *const TslHostApi,
    cx: *mut TslCx,
    args: *const TslRaw,
    ret: *mut TslRaw,
    error: *mut TslError,
) -> i32 {
    // SAFETY: `data` is a `Callable` of this module; the VM passes valid
    // pointers for the call.
    unsafe {
        let callable = &*(data as *const Callable);
        let args = std::slice::from_raw_parts(args, callable.n_params);
        let mut host_cx = HostCx { api: &*api, cx };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (callable.f)(&mut host_cx, args)
        }));
        let err = match result {
            Ok(Ok(v)) => {
                *ret = v;
                return tsl_abi::TSL_OK;
            }
            Ok(Err(e)) => e,
            Err(panic) => HostError::msg(format!(
                "native function panicked: {}",
                panic
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_default()
            )),
        };
        let message = err.message.into_bytes().into_boxed_slice();
        let len = message.len();
        let ptr = Box::into_raw(message) as *const u8;
        *error = TslError {
            kind: err.kind,
            message: TslStr { ptr, len },
            free: Some(free_message),
        };
        tsl_abi::TSL_ERROR
    }
}

#[doc(hidden)]
pub mod __private {
    //! Used by the macros and `export!`.

    use super::*;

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

    /// Builds the module description for the VM (see `export!`).
    ///
    /// # Safety
    ///
    /// `api` must be null or the VM's function table.
    pub unsafe fn export(
        api: *const TslHostApi,
        module: impl FnOnce() -> HostModule,
    ) -> *const tsl_abi::TslModuleDesc {
        // SAFETY: the VM passes its function table.
        if api.is_null() || unsafe { (*api).abi_version } != tsl_abi::ABI_VERSION {
            return std::ptr::null();
        }
        let module = module();
        let funcs: Vec<tsl_abi::TslFnDesc> = module
            .funcs
            .into_iter()
            .map(|f| {
                let n_params = f.params.len();
                let params: Vec<TslStr> = f.params.into_iter().map(leak_str).collect();
                let names: Vec<TslStr> = f.param_names.into_iter().map(leak_str).collect();
                let callable = Box::new(Callable { f: f.f, n_params });
                tsl_abi::TslFnDesc {
                    size: std::mem::size_of::<tsl_abi::TslFnDesc>() as u32,
                    name: leak_str(f.name),
                    params: Box::leak(params.into_boxed_slice()).as_ptr(),
                    n_params: n_params as u32,
                    ret: leak_str(f.ret),
                    param_names: if names.len() == n_params {
                        Box::leak(names.into_boxed_slice()).as_ptr()
                    } else {
                        std::ptr::null()
                    },
                    doc: leak_str(f.doc),
                    data: Box::into_raw(callable) as *mut std::ffi::c_void,
                    call: call_fn,
                }
            })
            .collect();
        let n_funcs = funcs.len() as u32;
        let desc = Box::new(tsl_abi::TslModuleDesc {
            size: std::mem::size_of::<tsl_abi::TslModuleDesc>() as u32,
            abi_version: tsl_abi::ABI_VERSION,
            name: leak_str(module.name),
            funcs: Box::leak(funcs.into_boxed_slice()).as_ptr(),
            n_funcs,
        });
        Box::leak(desc)
    }
}

/// Exports a module from a `cdylib`: `tsl_native::export!(text::module());`
#[macro_export]
macro_rules! export {
    ($module:expr) => {
        /// The entry point the VM looks for.
        ///
        /// # Safety
        ///
        /// Called by the VM with its function table.
        #[no_mangle]
        pub unsafe extern "C" fn tsl_native_module_v1(
            api: *const $crate::abi::TslHostApi,
        ) -> *const $crate::abi::TslModuleDesc {
            // SAFETY: the VM passes its function table.
            unsafe { $crate::__private::export(api, || $module) }
        }
    };
}
