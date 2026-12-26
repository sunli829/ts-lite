//! SDK for ts-lite native extensions (static `rlib` or dynamic `cdylib`,
//! design doc 6.8). It depends only on the stable ABI (`tsl-abi`), not on the
//! VM (`ts-lite`).
//!
//! An extension bundles zero or more Rust host modules (`#[ts_module]`) and
//! zero or more embedded TypeScript wrapper modules (`include_str!`), and can
//! be linked either statically (`Vm::register_extension(my_ext::entry)`) or
//! dynamically (`Vm::load_native("my_ext.dll")`).
//!
//! ```ignore
//! use tsl_native::{ts_module, Extension};
//!
//! #[ts_module(name = "host:text")]
//! mod text {
//!     #[ts_fn]
//!     pub fn shout(s: &str) -> String {
//!         s.to_uppercase()
//!     }
//! }
//!
//! pub fn extension() -> Extension {
//!     Extension::new("ext:text")
//!         .host_module(text::module())
//!         .ts_module("ext:text", include_str!("../ts/text.ts"))
//! }
//!
//! tsl_native::export_extension!(extension());
//! ```
//!
//! The API mirrors `ts_lite` (`HostModule`, `HostCx`, `TsValue`, `HostError`,
//! `TsFunc`, `async #[ts_fn]`); values are converted through the VM's function
//! table instead of touching VM memory.

use std::{
    any::TypeId,
    cell::Cell,
    collections::HashMap,
    ffi::c_void,
    future::Future,
    mem::ManuallyDrop,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex, OnceLock, RwLock,
    },
    task::{Context, Poll, RawWaker, RawWakerVTable, Waker},
};

pub use tsl_abi as abi;
use tsl_abi::{
    error_kind, fn_flags, module_flags, TslAsyncTask, TslClassDesc, TslCx, TslError,
    TslExtensionDesc, TslFnDesc, TslHostApi, TslModuleDesc, TslRaw, TslStr, TslTsModuleDesc,
    TslWaker, TSL_OK, TSL_POLL_PENDING, TSL_POLL_READY,
};
pub use tsl_macros::{native_module as ts_module, ts_class, ts_constructor, ts_fn};

/// A raw VM value.
pub type Raw = TslRaw;

/// An optional wrapper executed around `Future::poll` for async host functions
/// (for example entering a Tokio runtime handle).
pub type PollGuard = fn(&mut dyn FnMut());

/// The VM's side of a host function call.
pub struct HostCx<'a> {
    api: &'a TslHostApi,
    cx: *mut TslCx,
    poll_guard: Option<PollGuard>,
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

type RawFn = Box<dyn Fn(&mut HostCx<'_>, &[Raw]) -> Result<Raw, HostError>>;

struct FnDef {
    name: String,
    params: Vec<String>,
    ret: String,
    param_names: Vec<String>,
    doc: String,
    is_async: bool,
    f: RawFn,
}

/// Process-local registry mapping Rust host class `TypeId`s to their TypeScript
/// class names (populated by [`HostClass::new`]).
fn class_names() -> &'static RwLock<HashMap<TypeId, String>> {
    static NAMES: OnceLock<RwLock<HashMap<TypeId, String>>> = OnceLock::new();
    NAMES.get_or_init(Default::default)
}

fn class_name<T: 'static>() -> String {
    match class_names()
        .read()
        .expect("native host class table")
        .get(&TypeId::of::<T>())
    {
        Some(name) => name.clone(),
        None => panic!(
            "`{}` is not registered as a host class (call `HostClass::<T>::new` first)",
            std::any::type_name::<T>()
        ),
    }
}

unsafe extern "C" fn drop_host_box<T>(ptr: *mut c_void) {
    if !ptr.is_null() {
        // SAFETY: allocated with `Box::into_raw(Box::new(value))` in
        // `HostClass::constructor`.
        unsafe { drop(Box::from_raw(ptr as *mut T)) };
    }
}

struct ClassDef {
    name: String,
    ctor: Option<FnDef>,
    methods: Vec<FnDef>,
}

/// A Rust type exposed by a native extension as a TypeScript class of opaque
/// GC-managed objects. Objects own their Rust value, which is dropped via the
/// extension's allocator when collected by the VM or when the VM is dropped.
pub struct HostClass<T> {
    def: ClassDef,
    last_ctor: bool,
    _t: std::marker::PhantomData<fn() -> T>,
}

impl<T: 'static> HostClass<T> {
    /// Defines a host class named `name`.
    pub fn new(name: &str) -> Self {
        class_names()
            .write()
            .expect("native host class table")
            .entry(TypeId::of::<T>())
            .or_insert_with(|| name.to_string());
        Self {
            def: ClassDef {
                name: name.to_string(),
                ctor: None,
                methods: Vec::new(),
            },
            last_ctor: false,
            _t: std::marker::PhantomData,
        }
    }

    /// Lets TypeScript construct instances with `new Name(args)`.
    pub fn constructor<M>(mut self, f: impl IntoHostCtor<T, M>) -> Self {
        let ret = self.def.name.clone();
        self.last_ctor = true;
        self.def.ctor = Some(FnDef {
            name: "constructor".to_string(),
            params: f.params(),
            ret,
            param_names: Vec::new(),
            doc: String::new(),
            is_async: false,
            f: f.into_raw_fn(),
        });
        self
    }

    /// Adds an instance method; the closure receives `&mut T` as its first
    /// parameter.
    pub fn method<M>(mut self, name: &str, f: impl IntoHostMethod<T, M>) -> Self {
        self.last_ctor = false;
        self.def.methods.push(FnDef {
            name: name.to_string(),
            params: f.params(),
            ret: f.ret(),
            param_names: Vec::new(),
            doc: String::new(),
            is_async: false,
            f: f.into_raw_fn(),
        });
        self
    }

    /// Names the parameters of the last added constructor or method (for
    /// `.d.ts`).
    pub fn with_param_names(mut self, names: &[&str]) -> Self {
        if let Some(f) = self.last() {
            f.param_names = names.iter().map(|n| n.to_string()).collect();
        }
        self
    }

    /// Documents the last added constructor or method.
    pub fn with_doc(mut self, doc: &str) -> Self {
        if let Some(f) = self.last() {
            f.doc = doc.to_string();
        }
        self
    }

    fn last(&mut self) -> Option<&mut FnDef> {
        if self.last_ctor {
            self.def.ctor.as_mut()
        } else {
            self.def.methods.last_mut()
        }
    }
}

/// A host object passed to or returned by a native extension function or
/// method. Valid for the duration of the host call.
pub struct HostRef<T: 'static> {
    raw: Raw,
    ptr: *mut T,
}

impl<T: 'static> std::ops::Deref for HostRef<T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: the VM keeps the host object live during the host call.
        unsafe { &*self.ptr }
    }
}

impl<T: 'static> std::ops::DerefMut for HostRef<T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: the VM keeps the host object live during the host call.
        unsafe { &mut *self.ptr }
    }
}

impl<T: 'static> TsValue for HostRef<T> {
    fn ts_type() -> String {
        class_name::<T>()
    }

    fn to_raw(self, _: &mut HostCx<'_>) -> Raw {
        self.raw
    }

    fn from_raw(cx: &mut HostCx<'_>, raw: Raw) -> Self {
        // SAFETY: `raw` is a live host object of class `T` created via
        // `host_obj_new`.
        let ptr = unsafe { (cx.api.host_obj_ptr)(cx.cx, raw) } as *mut T;
        assert!(
            !ptr.is_null(),
            "null host object pointer for `{}`",
            std::any::type_name::<T>()
        );
        Self { raw, ptr }
    }
}

/// Results of host class constructors: the value or a `Result` of it.
pub trait CtorResult<T> {
    fn into_value(self) -> Result<T, HostError>;
}

impl<T> CtorResult<T> for T {
    fn into_value(self) -> Result<T, HostError> {
        Ok(self)
    }
}

impl<T, E: Into<HostError>> CtorResult<T> for Result<T, E> {
    fn into_value(self) -> Result<T, HostError> {
        self.map_err(Into::into)
    }
}

/// Closures usable as native host class constructors.
pub trait IntoHostCtor<T, M> {
    fn params(&self) -> Vec<String>;
    fn into_raw_fn(self) -> RawFn;
}

/// Closures usable as native host class methods (`&mut T` first).
pub trait IntoHostMethod<T, M> {
    fn params(&self) -> Vec<String>;
    fn ret(&self) -> String;
    fn into_raw_fn(self) -> RawFn;
}

macro_rules! into_host_members {
    ($($a:ident),*) => {
        impl<T: 'static, F, R, $($a,)*> IntoHostCtor<T, fn($($a,)*) -> R> for F
        where
            F: Fn($($a),*) -> R + 'static,
            R: CtorResult<T>,
            $($a: TsValue,)*
        {
            fn params(&self) -> Vec<String> {
                vec![$($a::ts_type()),*]
            }

            #[allow(non_snake_case, unused_mut, unused_variables, unused_assignments)]
            fn into_raw_fn(self) -> RawFn {
                Box::new(move |cx: &mut HostCx<'_>, args: &[Raw]| {
                    let mut i = 0;
                    $(let $a = $a::from_raw(cx, args[i]); i += 1;)*
                    let value = (self)($($a),*).into_value()?;
                    let ptr = Box::into_raw(Box::new(value)) as *mut c_void;
                    // SAFETY: `cx.cx` is valid during this call; VM invokes `drop_host_box::<T>` on collection.
                    Ok(unsafe { (cx.api.host_obj_new)(cx.cx, ptr, drop_host_box::<T>) })
                })
            }
        }

        impl<T: 'static, F, R, $($a,)*> IntoHostMethod<T, fn(&mut T, $($a,)*) -> R> for F
        where
            F: for<'t> Fn(&'t mut T, $($a),*) -> R + 'static,
            R: HostResult,
            $($a: TsValue,)*
        {
            fn params(&self) -> Vec<String> {
                vec![$($a::ts_type()),*]
            }

            fn ret(&self) -> String {
                R::ts_type()
            }

            #[allow(non_snake_case, unused_mut, unused_variables, unused_assignments)]
            fn into_raw_fn(self) -> RawFn {
                Box::new(move |cx: &mut HostCx<'_>, args: &[Raw]| {
                    let mut this = <HostRef<T> as TsValue>::from_raw(cx, args[0]);
                    let mut i = 1;
                    $(let $a = $a::from_raw(cx, args[i]); i += 1;)*
                    let r = (self)(&mut *this, $($a),*);
                    r.into_result(cx)
                })
            }
        }
    };
}

into_host_members!();
into_host_members!(A);
into_host_members!(A, B);
into_host_members!(A, B, C);
into_host_members!(A, B, C, D);
into_host_members!(A, B, C, D, E);
into_host_members!(A, B, C, D, E, G);

/// A native host module: functions and host classes that TypeScript code
/// imports.
pub struct HostModule {
    name: String,
    funcs: Vec<FnDef>,
    classes: Vec<ClassDef>,
    poll_guard: Option<PollGuard>,
}

impl HostModule {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            funcs: Vec::new(),
            classes: Vec::new(),
            poll_guard: None,
        }
    }

    /// Adds a host class exported by this module.
    pub fn class<T: 'static>(mut self, class: HostClass<T>) -> Self {
        self.classes.push(class.def);
        self
    }

    /// The module's import name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Sets a poll guard wrapped around `Future::poll` for all `async #[ts_fn]`
    /// functions in this module (for example entering a Tokio runtime handle).
    pub fn with_poll_guard(mut self, guard: PollGuard) -> Self {
        self.poll_guard = Some(guard);
        self
    }

    /// Adds a synchronous function working on raw values (used by the macros).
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
            is_async: false,
            f: Box::new(f),
        });
        self
    }

    /// Adds an asynchronous function working on raw values (used by the
    /// macros).
    pub fn raw_async_func(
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
            is_async: true,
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

/// A ts-lite extension bundling zero or more Rust [`HostModule`]s, zero or
/// more embedded TypeScript wrapper modules, and optional required module
/// names.
///
/// Extensions can be composed with [`Extension::with`], linked statically via
/// [`define_extension!`] + `Vm::register_extension`, or compiled as a `cdylib`
/// via [`export_extension!`] + `Vm::load_native` / `Vm::load_native_dir`.
pub struct Extension {
    name: String,
    /// `(module, is_private)` — private by default so only this extension's
    /// embedded TypeScript modules can import it.
    modules: Vec<(HostModule, bool)>,
    ts_modules: Vec<(String, String)>,
    requires: Vec<String>,
}

impl Extension {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            modules: Vec::new(),
            ts_modules: Vec::new(),
            requires: Vec::new(),
        }
    }

    /// Adds a **private** Rust host module (default): only TypeScript modules
    /// bundled in this same extension may `import` it. Ignored if a host module
    /// with the same name is already present.
    pub fn host_module(mut self, module: HostModule) -> Self {
        if !self.modules.iter().any(|(m, _)| m.name == module.name) {
            self.modules.push((module, true));
        }
        self
    }

    /// Adds a **public** Rust host module that user TypeScript code may import
    /// directly without going through a TypeScript wrapper module.
    pub fn public_host_module(mut self, module: HostModule) -> Self {
        if !self.modules.iter().any(|(m, _)| m.name == module.name) {
            self.modules.push((module, false));
        }
        self
    }

    /// Adds an embedded TypeScript virtual module (ignored if one with the
    /// same name is already present).
    pub fn ts_module(mut self, name: impl Into<String>, source: impl Into<String>) -> Self {
        let name = name.into();
        if !self.ts_modules.iter().any(|(n, _)| *n == name) {
            self.ts_modules.push((name, source.into()));
        }
        self
    }

    /// Adds multiple embedded TypeScript virtual modules.
    pub fn ts_modules<const N: usize>(mut self, mods: [(&str, &str); N]) -> Self {
        for (name, source) in mods {
            self = self.ts_module(name, source);
        }
        self
    }

    /// Declares a host or virtual TS module name that must be registered on
    /// the VM before scripts run (e.g. `"buffer"`).
    pub fn requires(mut self, module_name: impl Into<String>) -> Self {
        let name = module_name.into();
        if !self.requires.contains(&name) {
            self.requires.push(name);
        }
        self
    }

    /// Declares multiple required host or virtual TS module names.
    pub fn requires_all<const N: usize>(mut self, names: [&str; N]) -> Self {
        for name in names {
            self = self.requires(name);
        }
        self
    }

    /// Includes all host modules, embedded TypeScript modules, and requirements
    /// from another extension, deduplicating by name.
    pub fn with(mut self, other: Extension) -> Self {
        for (m, is_private) in other.modules {
            if is_private {
                self = self.host_module(m);
            } else {
                self = self.public_host_module(m);
            }
        }
        for (name, source) in other.ts_modules {
            self = self.ts_module(name, source);
        }
        for req in other.requires {
            self = self.requires(req);
        }
        self
    }
}

static HOST_API_PTR: AtomicUsize = AtomicUsize::new(0);

fn host_api() -> Option<&'static TslHostApi> {
    let ptr = HOST_API_PTR.load(Ordering::Acquire) as *const TslHostApi;
    if ptr.is_null() {
        None
    } else {
        // SAFETY: stored from the VM's static `TslHostApi` table at entry time.
        Some(unsafe { &*ptr })
    }
}

/// Runs a blocking closure on the host VM's managed blocking thread pool
/// (Tokio `spawn_blocking`) and resolves as a `Future`, without requiring the
/// extension to bundle its own thread pool or Tokio runtime.
pub fn spawn_blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = T> {
    struct State<T> {
        result: Option<Result<T, Box<dyn std::any::Any + Send>>>,
        waker: Option<Waker>,
    }

    struct Work<F, T> {
        f: F,
        state: Arc<Mutex<State<T>>>,
    }

    unsafe extern "C" fn run_work<F, T>(ptr: *mut c_void)
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        // SAFETY: allocated with `Box::into_raw` below.
        let work = unsafe { Box::from_raw(ptr as *mut Work<F, T>) };
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work.f));
        let waker = {
            let mut g = work.state.lock().expect("spawn_blocking mutex poisoned");
            g.result = Some(res);
            g.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }

    struct BlockingFuture<F, T> {
        f: Option<F>,
        state: Arc<Mutex<State<T>>>,
    }

    impl<F, T> Unpin for BlockingFuture<F, T> {}

    impl<F, T> Future for BlockingFuture<F, T>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        type Output = T;

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            if let Some(f) = self.f.take() {
                let mut g = self.state.lock().expect("spawn_blocking mutex poisoned");
                g.waker = Some(cx.waker().clone());
                drop(g);
                let raw = Box::into_raw(Box::new(Work {
                    f,
                    state: Arc::clone(&self.state),
                })) as *mut c_void;
                if let Some(api) = host_api() {
                    // SAFETY: `run_work::<F, T>` owns and frees `raw`.
                    unsafe { (api.spawn_blocking)(run_work::<F, T>, raw) };
                } else {
                    let addr = raw as usize;
                    std::thread::spawn(move || unsafe { run_work::<F, T>(addr as *mut c_void) });
                }
                return Poll::Pending;
            }
            let mut g = self.state.lock().expect("spawn_blocking mutex poisoned");
            if let Some(res) = g.result.take() {
                match res {
                    Ok(v) => Poll::Ready(v),
                    Err(panic) => std::panic::resume_unwind(panic),
                }
            } else {
                g.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }

    BlockingFuture {
        f: Some(f),
        state: Arc::new(Mutex::new(State {
            result: None,
            waker: None,
        })),
    }
}

/// Sleeps asynchronously for `ms` milliseconds using the host VM's timer
/// (Tokio timer wheel), without requiring the extension to bundle Tokio.
pub fn sleep_ms(ms: u64) -> impl Future<Output = ()> {
    struct State {
        done: bool,
        waker: Option<Waker>,
    }

    unsafe extern "C" fn on_timer(ptr: *mut c_void) {
        // SAFETY: created via `Arc::into_raw` below.
        let state = unsafe { Arc::from_raw(ptr as *const Mutex<State>) };
        let waker = {
            let mut g = state.lock().expect("sleep_ms mutex poisoned");
            g.done = true;
            g.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }

    struct SleepFuture {
        ms: u64,
        started: bool,
        state: Arc<Mutex<State>>,
    }

    impl Future for SleepFuture {
        type Output = ();

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            if !self.started {
                self.started = true;
                let mut g = self.state.lock().expect("sleep_ms mutex poisoned");
                g.waker = Some(cx.waker().clone());
                drop(g);
                let raw = Arc::into_raw(Arc::clone(&self.state)) as *mut c_void;
                if let Some(api) = host_api() {
                    // SAFETY: `on_timer` consumes one `Arc` refcount from
                    // `raw`.
                    unsafe { (api.sleep_ms)(self.ms, on_timer, raw) };
                } else {
                    let ms = self.ms;
                    let addr = raw as usize;
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(ms));
                        unsafe { on_timer(addr as *mut c_void) };
                    });
                }
                return Poll::Pending;
            }
            let mut g = self.state.lock().expect("sleep_ms mutex poisoned");
            if g.done {
                Poll::Ready(())
            } else {
                g.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }

    SleepFuture {
        ms,
        started: false,
        state: Arc::new(Mutex::new(State {
            done: false,
            waker: None,
        })),
    }
}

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

fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    format!(
        "native function panicked: {}",
        panic
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_default()
    )
}

unsafe fn write_error(error: *mut TslError, err: HostError) {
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

// ---------------------------------------------------------------------------
// Async task bridge (TslWaker <-> std::task::Waker, TslAsyncTask <-> Future)
// ---------------------------------------------------------------------------

/// `RawWakerVTable` for a borrowed `*const TslWaker` (stack-allocated by the VM
/// for the duration of `poll`).
static BORROWED_WAKER_VTABLE: RawWakerVTable = RawWakerVTable::new(
    waker_clone_borrowed,
    waker_wake_borrowed,
    waker_wake_by_ref,
    waker_drop_borrowed,
);

/// `RawWakerVTable` for an owned `Box<TslWaker>` created by cloning a VM waker.
static OWNED_WAKER_VTABLE: RawWakerVTable = RawWakerVTable::new(
    waker_clone_owned,
    waker_wake_owned,
    waker_wake_by_ref,
    waker_drop_owned,
);

unsafe fn waker_clone_borrowed(ptr: *const ()) -> RawWaker {
    // SAFETY: `ptr` is a valid `*const TslWaker`.
    unsafe {
        let w = &*(ptr as *const TslWaker);
        let cloned = (w.clone_fn)(w.data);
        RawWaker::new(
            Box::into_raw(Box::new(cloned)) as *const (),
            &OWNED_WAKER_VTABLE,
        )
    }
}

unsafe fn waker_clone_owned(ptr: *const ()) -> RawWaker {
    // SAFETY: `ptr` is a valid `*const TslWaker` inside an owned
    // `Box<TslWaker>`.
    unsafe { waker_clone_borrowed(ptr) }
}

unsafe fn waker_wake_borrowed(ptr: *const ()) {
    // SAFETY: borrowed waker is woken by ref, never dropped.
    unsafe {
        let w = &*(ptr as *const TslWaker);
        (w.wake_by_ref_fn)(w.data);
    }
}

unsafe fn waker_wake_owned(ptr: *const ()) {
    // SAFETY: `ptr` was allocated with `Box::into_raw(Box::new(TslWaker))`.
    unsafe {
        let w = Box::from_raw(ptr as *mut TslWaker);
        (w.wake_fn)(w.data);
    }
}

unsafe fn waker_wake_by_ref(ptr: *const ()) {
    // SAFETY: `ptr` is a valid `*const TslWaker`.
    unsafe {
        let w = &*(ptr as *const TslWaker);
        (w.wake_by_ref_fn)(w.data);
    }
}

unsafe fn waker_drop_borrowed(_: *const ()) {}

unsafe fn waker_drop_owned(ptr: *const ()) {
    // SAFETY: `ptr` was allocated with `Box::into_raw(Box::new(TslWaker))`.
    unsafe {
        let w = Box::from_raw(ptr as *mut TslWaker);
        (w.drop_fn)(w.data);
    }
}

struct NativeTask<Fut, R> {
    fut: Option<Pin<Box<Fut>>>,
    out: Option<Result<R, String>>,
    poll_guard: Option<PollGuard>,
}

unsafe extern "C" fn poll_task<Fut, R>(state: *mut c_void, tsl_waker: *const TslWaker) -> i32
where
    Fut: Future<Output = R> + 'static,
    R: HostResult + 'static,
{
    // SAFETY: `state` is a live `NativeTask<Fut, R>` and `tsl_waker` is valid
    // for the duration of this call.
    unsafe {
        let task = &mut *(state as *mut NativeTask<Fut, R>);
        if task.out.is_some() {
            return TSL_POLL_READY;
        }
        let raw = RawWaker::new(tsl_waker as *const (), &BORROWED_WAKER_VTABLE);
        let waker = ManuallyDrop::new(Waker::from_raw(raw));
        let mut cx = Context::from_waker(&waker);
        let guard = task.poll_guard;
        let fut = task.fut.as_mut().expect("polled after completion");
        let ready = Cell::new(false);
        let mut out_slot: Option<Result<R, String>> = None;
        let mut do_poll = || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                fut.as_mut().poll(&mut cx)
            }));
            match res {
                Ok(Poll::Pending) => {}
                Ok(Poll::Ready(val)) => {
                    out_slot = Some(Ok(val));
                    ready.set(true);
                }
                Err(panic) => {
                    out_slot = Some(Err(panic_message(panic)));
                    ready.set(true);
                }
            }
        };
        if let Some(g) = guard {
            g(&mut do_poll);
        } else {
            do_poll();
        }
        if ready.get() {
            task.fut = None;
            task.out = out_slot;
            TSL_POLL_READY
        } else {
            TSL_POLL_PENDING
        }
    }
}

unsafe extern "C" fn finish_task<Fut, R>(
    state: *mut c_void,
    api: *const TslHostApi,
    cx: *mut TslCx,
    ret: *mut TslRaw,
    error: *mut TslError,
) -> i32
where
    Fut: Future<Output = R> + 'static,
    R: HostResult + 'static,
{
    // SAFETY: `state` is consumed once by `finish_task`;
    // `api`/`cx`/`ret`/`error` are valid pointers from the VM.
    unsafe {
        let task = Box::from_raw(state as *mut NativeTask<Fut, R>);
        let mut host_cx = HostCx {
            api: &*api,
            cx,
            poll_guard: task.poll_guard,
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match task.out {
            Some(Ok(val)) => val.into_result(&mut host_cx),
            Some(Err(msg)) => Err(HostError::msg(msg)),
            None => Err(HostError::msg("async native task finished without output")),
        }));
        match result {
            Ok(Ok(v)) => {
                *ret = v;
                TSL_OK
            }
            Ok(Err(e)) => {
                write_error(error, e);
                tsl_abi::TSL_ERROR
            }
            Err(panic) => {
                write_error(error, HostError::msg(panic_message(panic)));
                tsl_abi::TSL_ERROR
            }
        }
    }
}

unsafe extern "C" fn drop_task<Fut, R>(state: *mut c_void) {
    if !state.is_null() {
        // SAFETY: allocated with `Box::into_raw` in `start_async`.
        unsafe { drop(Box::from_raw(state as *mut NativeTask<Fut, R>)) };
    }
}

/// One exported function behind `TslFnDesc::data`.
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

#[doc(hidden)]
pub mod __private {
    //! Used by the macros, `define_extension!`, `export_extension!`, and
    //! `export!`.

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
        let state = Box::into_raw(Box::new(NativeTask::<Fut, R> {
            fut: Some(Box::pin(fut)),
            out: None,
            poll_guard: cx.poll_guard,
        })) as *mut c_void;
        let task = TslAsyncTask {
            state,
            poll: poll_task::<Fut, R>,
            finish: finish_task::<Fut, R>,
            drop_fn: drop_task::<Fut, R>,
        };
        // SAFETY: `cx.cx` is valid during this call; VM takes ownership of
        // `task`.
        let status = unsafe { (cx.api.start_async)(cx.cx, task, fulfill, reject) };
        if status == TSL_OK {
            Ok(0)
        } else {
            Err(HostError::msg("async host functions are not set up"))
        }
    }

    fn leak_fn_desc(f: FnDef, extra_args: usize, poll_guard: Option<PollGuard>) -> TslFnDesc {
        let n_params = f.params.len();
        let n_args = extra_args + if f.is_async { n_params + 2 } else { n_params };
        let flags = if f.is_async { fn_flags::ASYNC } else { 0 };
        let params: Vec<TslStr> = f.params.into_iter().map(leak_str).collect();
        let names: Vec<TslStr> = f.param_names.into_iter().map(leak_str).collect();
        let callable = Box::new(Callable {
            f: f.f,
            n_args,
            poll_guard,
        });
        TslFnDesc {
            size: std::mem::size_of::<TslFnDesc>() as u32,
            flags,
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
            data: Box::into_raw(callable) as *mut c_void,
            call: call_fn,
        }
    }

    /// Builds (and leaks once per process) the [`TslExtensionDesc`] for `ext`.
    pub fn build_extension_desc(ext: Extension) -> *const TslExtensionDesc {
        let modules: Vec<TslModuleDesc> = ext
            .modules
            .into_iter()
            .map(|(module, is_private)| {
                let poll_guard = module.poll_guard;
                let mod_flags = if is_private { module_flags::PRIVATE } else { 0 };
                let funcs: Vec<TslFnDesc> = module
                    .funcs
                    .into_iter()
                    .map(|f| leak_fn_desc(f, 0, poll_guard))
                    .collect();
                let n_funcs = funcs.len() as u32;
                let classes: Vec<TslClassDesc> = module
                    .classes
                    .into_iter()
                    .map(|c| {
                        let ctor = match c.ctor {
                            Some(ctor_def) => {
                                Box::leak(Box::new(leak_fn_desc(ctor_def, 0, poll_guard)))
                                    as *const TslFnDesc
                            }
                            None => std::ptr::null(),
                        };
                        let methods: Vec<TslFnDesc> = c
                            .methods
                            .into_iter()
                            .map(|m| leak_fn_desc(m, 1, poll_guard))
                            .collect();
                        let n_methods = methods.len() as u32;
                        TslClassDesc {
                            size: std::mem::size_of::<TslClassDesc>() as u32,
                            name: leak_str(c.name),
                            ctor,
                            methods: Box::leak(methods.into_boxed_slice()).as_ptr(),
                            n_methods,
                        }
                    })
                    .collect();
                let n_classes = classes.len() as u32;
                TslModuleDesc {
                    size: std::mem::size_of::<TslModuleDesc>() as u32,
                    flags: mod_flags,
                    name: leak_str(module.name),
                    funcs: Box::leak(funcs.into_boxed_slice()).as_ptr(),
                    n_funcs,
                    classes: Box::leak(classes.into_boxed_slice()).as_ptr(),
                    n_classes,
                }
            })
            .collect();
        let n_modules = modules.len() as u32;

        let ts_modules: Vec<TslTsModuleDesc> = ext
            .ts_modules
            .into_iter()
            .map(|(name, source)| TslTsModuleDesc {
                size: std::mem::size_of::<TslTsModuleDesc>() as u32,
                name: leak_str(name),
                source: leak_str(source),
            })
            .collect();
        let n_ts_modules = ts_modules.len() as u32;

        let requires: Vec<TslStr> = ext.requires.into_iter().map(leak_str).collect();
        let n_requires = requires.len() as u32;

        let desc = Box::new(TslExtensionDesc {
            size: std::mem::size_of::<TslExtensionDesc>() as u32,
            abi_version: tsl_abi::ABI_VERSION,
            name: leak_str(ext.name),
            modules: Box::leak(modules.into_boxed_slice()).as_ptr(),
            n_modules,
            ts_modules: Box::leak(ts_modules.into_boxed_slice()).as_ptr(),
            n_ts_modules,
            requires: Box::leak(requires.into_boxed_slice()).as_ptr(),
            n_requires,
        });
        Box::leak(desc)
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
        *cache.get_or_init(|| build_extension_desc(build()) as usize) as *const TslExtensionDesc
    }
}

/// Defines a statically linkable extension entry point `pub unsafe extern "C"
/// fn entry(...)` without exporting a `#[no_mangle]` C symbol (safe to
/// statically link alongside any number of other extensions).
///
/// Register on a VM with `vm.register_extension(my_crate::entry)?;`.
#[macro_export]
macro_rules! define_extension {
    ($ext:expr) => {
        /// Static extension entry point for `Vm::register_extension`.
        ///
        /// # Safety
        ///
        /// Called by the VM with its function table.
        pub unsafe extern "C" fn entry(
            api: *const $crate::abi::TslHostApi,
        ) -> *const $crate::abi::TslExtensionDesc {
            static DESC: ::std::sync::OnceLock<usize> = ::std::sync::OnceLock::new();
            // SAFETY: the VM passes its function table.
            unsafe { $crate::__private::export_extension_cached(&DESC, api, || $ext) }
        }
    };
}

/// Defines BOTH the static entry point `pub unsafe extern "C" fn entry(...)`
/// (`Vm::register_extension`) AND the `#[no_mangle]` `cdylib` symbol
/// `tsl_native_module_v1` (`Vm::load_native`).
#[macro_export]
macro_rules! export_extension {
    ($ext:expr) => {
        $crate::define_extension!($ext);

        /// Dynamic extension entry point for `Vm::load_native`.
        ///
        /// # Safety
        ///
        /// Called by the VM with its function table.
        #[no_mangle]
        pub unsafe extern "C" fn tsl_native_module_v1(
            api: *const $crate::abi::TslHostApi,
        ) -> *const $crate::abi::TslExtensionDesc {
            // SAFETY: delegates to the same cached entry point.
            unsafe { entry(api) }
        }
    };
}

/// Shorthand for exporting a single public [`HostModule`] as both a static and
/// dynamic extension: `tsl_native::export!(text::module());`.
#[macro_export]
macro_rules! export {
    ($module:expr) => {
        $crate::export_extension!({
            let m: $crate::HostModule = $module;
            let name = m.name().to_string();
            $crate::Extension::new(name).public_host_module(m)
        });
    };
}
