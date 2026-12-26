//! Rust types as TypeScript classes ([`HostClass`]).

use std::{
    any::TypeId,
    collections::HashMap,
    ffi::c_void,
    sync::{OnceLock, RwLock},
};

use super::{
    module::{FnDef, RawFn},
    values::{HostCx, HostError, HostResult, TsValue},
    Raw,
};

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

pub(super) struct ClassDef {
    pub(super) name: String,
    pub(super) ctor: Option<FnDef>,
    pub(super) methods: Vec<FnDef>,
}

/// A Rust type exposed by a native extension as a TypeScript class of opaque
/// GC-managed objects. Objects own their Rust value, which is dropped via the
/// extension's allocator when collected by the VM or when the VM is dropped.
pub struct HostClass<T> {
    pub(super) def: ClassDef,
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
        self.def.ctor = Some(FnDef::new("constructor", f.params(), ret, f.into_raw_fn()));
        self
    }

    /// Adds an instance method; the closure receives `&mut T` as its first
    /// parameter.
    pub fn method<M>(mut self, name: &str, f: impl IntoHostMethod<T, M>) -> Self {
        self.last_ctor = false;
        let method = FnDef::new(name, f.params(), f.ret(), f.into_raw_fn());
        self.def.methods.push(method);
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
