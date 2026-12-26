//! Conversions between Rust values and those of the VM.

use std::ffi::c_void;

use tsl_abi::{error_kind, TslCx, TslError, TslHostApi, TslStr, TSL_OK};

use super::{PollGuard, Raw};

/// The VM's side of a host function call.
pub struct HostCx<'a> {
    pub(super) api: &'a TslHostApi,
    pub(super) cx: *mut TslCx,
    pub(super) poll_guard: Option<PollGuard>,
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
        if status == TSL_OK {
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

    /// Returns the VM's command-line / script argument list (`Vm::set_args`).
    pub fn vm_args(&self) -> Vec<String> {
        // SAFETY: `self.cx` is valid during this call.
        unsafe {
            let n = (self.api.vm_args_len)(self.cx);
            (0..n)
                .map(|i| (self.api.vm_args_get)(self.cx, i).as_str().to_string())
                .collect()
        }
    }

    /// Retrieves per-VM extension state previously stored under `key`.
    ///
    /// # Safety
    ///
    /// The caller must ensure `key` is only ever stored with values of type
    /// `T`.
    pub unsafe fn data_raw<T: 'static>(&self, key: &str) -> Option<&T> {
        // SAFETY: caller guarantees type consistency for `key`.
        unsafe {
            let ptr = (self.api.vm_data_get)(self.cx, TslStr::new(key));
            if ptr.is_null() {
                None
            } else {
                Some(&*(ptr as *const T))
            }
        }
    }

    /// Stores per-VM extension state under `key`, replacing (and dropping) any
    /// previous value stored under the same `key`.
    pub fn set_data<T: 'static>(&mut self, key: &str, value: T) {
        unsafe extern "C" fn drop_box<T>(ptr: *mut c_void) {
            if !ptr.is_null() {
                // SAFETY: allocated with `Box::into_raw` below.
                unsafe { drop(Box::from_raw(ptr as *mut T)) };
            }
        }
        let ptr = Box::into_raw(Box::new(value)) as *mut c_void;
        // SAFETY: `self.cx` is valid during this call; `drop_box::<T>` frees
        // `ptr`.
        unsafe { (self.api.vm_data_set)(self.cx, TslStr::new(key), ptr, Some(drop_box::<T>)) };
    }

    /// Retrieves per-VM state stored under `key`, initializing it with `init`
    /// if absent.
    ///
    /// # Safety
    ///
    /// `key` must only ever be used with type `T` within the VM.
    pub unsafe fn get_or_init_data<T: 'static>(
        &mut self,
        key: &str,
        init: impl FnOnce(&Self) -> T,
    ) -> &T {
        // SAFETY: caller guarantees type consistency for `key`.
        unsafe {
            let ptr = (self.api.vm_data_get)(self.cx, TslStr::new(key));
            if !ptr.is_null() {
                return &*(ptr as *const T);
            }
            let val = init(self);
            self.set_data(key, val);
            let ptr = (self.api.vm_data_get)(self.cx, TslStr::new(key));
            &*(ptr as *const T)
        }
    }
}

/// An error returned to TypeScript (thrown there as an `Error`,
/// `TypeError` or `RangeError`).
#[derive(Debug, Clone)]
pub struct HostError {
    pub(super) kind: u32,
    pub(super) message: String,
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

    /// Ends the program with exit code `code` (`process.exit`; cannot be
    /// caught by TypeScript code).
    pub fn exit(code: i32) -> Self {
        Self {
            kind: error_kind::EXIT,
            message: code.to_string(),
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

/// `ToInt32`: truncates toward zero and wraps modulo 2^32; NaN and
/// infinities give 0.
fn to_int32(v: f64) -> i32 {
    if !v.is_finite() {
        return 0;
    }
    let t = v.trunc();
    if t >= i32::MIN as f64 && t <= i32::MAX as f64 {
        return t as i32;
    }
    t.rem_euclid(4_294_967_296.0) as u32 as i32
}

/// Truncates toward zero and wraps modulo 2^64; NaN and infinities give 0.
fn to_int64(v: f64) -> i64 {
    if !v.is_finite() {
        return 0;
    }
    let t = v.trunc();
    if (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&t) {
        return t as i64;
    }
    t.rem_euclid(18_446_744_073_709_551_616.0) as u64 as i64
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

// Rust numeric types other than `u8` cross as TypeScript `number`.
prim!(
    f32,
    "number",
    0,
    8,
    |v| (v as f64).to_bits(),
    |r| f64::from_bits(r) as f32
);

prim!(i32, "number", 0, 8, |v| (v as f64).to_bits(), |r| to_int32(
    f64::from_bits(r)
));

prim!(i64, "number", 0, 8, |v| (v as f64).to_bits(), |r| to_int64(
    f64::from_bits(r)
));

// `u8` stays a byte so that byte arrays keep their compact layout.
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

impl ArrayElem for f64 {}

impl ArrayElem for bool {}
