//! Host modules: Rust functions that TypeScript code imports (design doc
//! 6.2).
//!
//! ```
//! use ts_lite::{HostCx, HostError, HostModule, Vm};
//!
//! let mut vm = Vm::new();
//! vm.register_module(
//!     HostModule::new("host:math")
//!         .func("clamp", |x: f64, lo: f64, hi: f64| x.max(lo).min(hi))
//!         .func("parse", |s: String| -> Result<i32, HostError> {
//!             s.parse().map_err(HostError::from)
//!         })
//!         .func("greeting", |cx: &mut HostCx, name: String| {
//!             let prefix = cx.data::<String>().cloned().unwrap_or_default();
//!             prefix + &name
//!         }),
//! )
//! .unwrap();
//! vm.load(
//!     "main.ts",
//!     r#"
//! import { clamp, parse as toInt } from "host:math";
//! export function f(): number { return clamp(toInt("15"), 0, 10); }
//! "#,
//! )
//! .unwrap();
//! let f = vm.get_func::<(), f64>("f").unwrap();
//! assert_eq!(f.call(&mut vm, ()).unwrap(), 10.0);
//! ```

use tsl_runtime::{Heap, Raw, RuntimeError};

use crate::{HostCx, HostFn, TsValue, Type};

/// A module of host functions, imported by TypeScript code as
/// `import { name } from "module-name"`.
pub struct HostModule {
    pub(crate) name: String,
    pub(crate) funcs: Vec<HostFnDef>,
    pub(crate) classes: Vec<crate::class::HostClassDef>,
    /// When `Some`, this module is private and may only be imported by the
    /// listed virtual TypeScript module names.
    pub(crate) allowed_importers: Option<Vec<String>>,
}

pub(crate) struct HostFnDef {
    pub name: String,
    pub params: Vec<Type>,
    pub ret: Type,
    pub f: HostFn,
    /// Parameter names and documentation, for declarations.
    pub param_names: Vec<String>,
    pub doc: Option<String>,
    /// Returns a future; TypeScript sees a `Promise` (see `asyncs`).
    pub is_async: bool,
}

impl HostModule {
    /// An empty module. By convention host module names start with
    /// `host:`.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            funcs: Vec::new(),
            classes: Vec::new(),
            allowed_importers: None,
        }
    }

    /// Restricts this host module so that only the specified virtual TypeScript
    /// modules may `import` it, and omits it from public host declarations.
    pub fn private_to<I, S>(mut self, importers: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allowed_importers = Some(importers.into_iter().map(Into::into).collect());
        self
    }

    /// Adds a function exported as `name`. Parameters and the result are
    /// Rust types that map to TypeScript types ([`TsValue`], plus `()` and
    /// `Result` results); the closure may take `&mut HostCx` first.
    pub fn func<M>(mut self, name: &str, f: impl IntoHostFn<M>) -> Self {
        self.funcs.push(HostFnDef {
            name: name.to_string(),
            params: f.params(),
            ret: f.ret(),
            f: f.into_host_fn(),
            param_names: Vec::new(),
            doc: None,
            is_async: false,
        });
        self
    }

    /// Adds an async function exported as `name`: the closure returns a
    /// future, and TypeScript sees a function returning `Promise<R>`. The
    /// promise is settled when the VM is driven with
    /// [`crate::Vm::run_until_idle`] (or [`crate::Vm::poll_pending`] /
    /// [`crate::Vm::block_on_idle`]); an `Err` result rejects it.
    ///
    /// ```
    /// use ts_lite::{HostError, HostModule, Vm};
    ///
    /// let mut vm = Vm::new();
    /// vm.register_module(
    ///     HostModule::new("host:net").async_func("fetchLength", |url: String| async move {
    ///         Ok::<i32, HostError>(url.len() as i32)
    ///     }),
    /// )
    /// .unwrap();
    /// vm.load(
    ///     "net.ts",
    ///     r#"
    /// import { fetchLength } from "host:net";
    /// let total: number = 0;
    /// async function run(): Promise<void> {
    ///   total = await fetchLength("https://example.com");
    /// }
    /// run();
    /// export function result(): number { return total; }
    /// "#,
    /// )
    /// .unwrap();
    /// vm.block_on_idle().unwrap();
    /// let result = vm.get_func::<(), i32>("result").unwrap();
    /// assert_eq!(result.call(&mut vm, ()).unwrap(), 19);
    /// ```
    pub fn async_func<M>(mut self, name: &str, f: impl crate::IntoAsyncHostFn<M>) -> Self {
        self.funcs.push(HostFnDef {
            name: name.to_string(),
            params: f.params(),
            ret: f.ret(),
            f: f.into_host_fn(),
            param_names: Vec::new(),
            doc: None,
            is_async: true,
        });
        self
    }

    /// Adds a function that works on raw values.
    pub fn raw_func(
        mut self,
        name: &str,
        params: &[Type],
        ret: Type,
        f: impl Fn(&mut HostCx<'_>, &[Raw]) -> Result<Raw, RuntimeError> + 'static,
    ) -> Self {
        self.funcs.push(HostFnDef {
            name: name.to_string(),
            params: params.to_vec(),
            ret,
            f: Box::new(f),
            param_names: Vec::new(),
            doc: None,
            is_async: false,
        });
        self
    }

    /// Adds an async function that works on raw values.
    pub fn raw_async_func(
        mut self,
        name: &str,
        params: &[Type],
        ret: Type,
        f: impl Fn(&mut HostCx<'_>, &[Raw]) -> Result<Raw, RuntimeError> + 'static,
    ) -> Self {
        self.funcs.push(HostFnDef {
            name: name.to_string(),
            params: params.to_vec(),
            ret,
            f: Box::new(f),
            param_names: Vec::new(),
            doc: None,
            is_async: true,
        });
        self
    }

    /// Names the parameters of the last added function (for
    /// declarations).
    pub fn with_param_names(mut self, names: &[&str]) -> Self {
        if let Some(f) = self.funcs.last_mut() {
            f.param_names = names.iter().map(|n| n.to_string()).collect();
        }
        self
    }

    /// Documents the last added function (for declarations).
    pub fn with_doc(mut self, doc: &str) -> Self {
        if let Some(f) = self.funcs.last_mut() {
            f.doc = Some(doc.to_string());
        }
        self
    }

    /// The module name.
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// An error returned by a host function. TypeScript code receives it as a
/// thrown `Error` (or `TypeError` / `RangeError`).
#[derive(Debug, Clone)]
pub struct HostError(pub(crate) RuntimeError);

impl HostError {
    /// An `Error` with `message`.
    pub fn msg(message: impl std::fmt::Display) -> Self {
        Self(RuntimeError::host(message.to_string()))
    }

    /// A `TypeError` with `message`.
    pub fn type_error(message: impl Into<String>) -> Self {
        Self(RuntimeError::new(
            tsl_runtime::ErrorKind::TypeError,
            message,
        ))
    }

    /// A `RangeError` with `message`.
    pub fn range_error(message: impl Into<String>) -> Self {
        Self(RuntimeError::range(message))
    }

    /// Ends the program with exit code `code` (`process.exit`; cannot be
    /// caught by TypeScript code).
    pub fn exit(code: i32) -> Self {
        Self(RuntimeError::exit(code))
    }
}

/// Any error converts to an `Error` with its message; a [`RuntimeError`]
/// keeps its kind.
impl<E: std::error::Error + 'static> From<E> for HostError {
    fn from(e: E) -> Self {
        match (&e as &dyn std::any::Any).downcast_ref::<RuntimeError>() {
            Some(r) => Self(r.clone()),
            None => Self::msg(e),
        }
    }
}

/// Results of host functions: values, `()` and `Result`s of them.
pub trait HostResult {
    fn ts_type() -> Type;
    fn into_result(self, heap: &mut Heap) -> Result<Raw, RuntimeError>;
}

impl<T: TsValue> HostResult for T {
    fn ts_type() -> Type {
        T::ts_type()
    }

    fn into_result(self, heap: &mut Heap) -> Result<Raw, RuntimeError> {
        Ok(self.to_raw(heap))
    }
}

impl HostResult for () {
    fn ts_type() -> Type {
        Type::Void
    }

    fn into_result(self, _: &mut Heap) -> Result<Raw, RuntimeError> {
        Ok(0)
    }
}

impl<T: HostResult, E: Into<HostError>> HostResult for Result<T, E> {
    fn ts_type() -> Type {
        T::ts_type()
    }

    fn into_result(self, heap: &mut Heap) -> Result<Raw, RuntimeError> {
        match self {
            Ok(v) => v.into_result(heap),
            Err(e) => Err(e.into().0),
        }
    }
}

/// Rust closures usable as host functions. `M` distinguishes the
/// signatures; it is inferred.
pub trait IntoHostFn<M> {
    fn params(&self) -> Vec<Type>;
    fn ret(&self) -> Type;
    fn into_host_fn(self) -> HostFn;
}

macro_rules! into_host_fn {
    ($($a:ident),*) => {
        impl<F, R, $($a,)*> IntoHostFn<fn($($a,)*) -> R> for F
        where
            F: Fn($($a),*) -> R + 'static,
            R: HostResult,
            $($a: TsValue,)*
        {
            fn params(&self) -> Vec<Type> {
                vec![$($a::ts_type()),*]
            }

            fn ret(&self) -> Type {
                R::ts_type()
            }

            #[allow(non_snake_case, unused_mut, unused_variables, unused_assignments)]
            fn into_host_fn(mut self) -> HostFn {
                Box::new(move |cx: &mut HostCx<'_>, args: &[Raw]| {
                    let mut i = 0;
                    $(let $a = $a::from_raw(args[i]); i += 1;)*
                    let r = (self)($($a),*);
                    r.into_result(cx.heap())
                })
            }
        }

        impl<F, R, $($a,)*> IntoHostFn<fn(&mut HostCx, $($a,)*) -> R> for F
        where
            F: for<'a, 'b> Fn(&'a mut HostCx<'b>, $($a),*) -> R + 'static,
            R: HostResult,
            $($a: TsValue,)*
        {
            fn params(&self) -> Vec<Type> {
                vec![$($a::ts_type()),*]
            }

            fn ret(&self) -> Type {
                R::ts_type()
            }

            #[allow(non_snake_case, unused_mut, unused_variables, unused_assignments)]
            fn into_host_fn(mut self) -> HostFn {
                Box::new(move |cx: &mut HostCx<'_>, args: &[Raw]| {
                    let mut i = 0;
                    $(let $a = $a::from_raw(args[i]); i += 1;)*
                    let r = (self)(cx, $($a),*);
                    r.into_result(cx.heap())
                })
            }
        }
    };
}

into_host_fn!();
into_host_fn!(A);
into_host_fn!(A, B);
into_host_fn!(A, B, C);
into_host_fn!(A, B, C, D);
into_host_fn!(A, B, C, D, E);
into_host_fn!(A, B, C, D, E, G);
into_host_fn!(A, B, C, D, E, G, H);
into_host_fn!(A, B, C, D, E, G, H, I);
