//! Host classes: Rust types exposed to TypeScript as classes of opaque
//! objects (design doc 6.4).

use tsl_runtime::{Heap, Raw, RuntimeError};

use crate::{
    host::{HostFnDef, HostModule},
    HostCx, HostError, HostFn, HostResult, TsValue, Type,
};

/// The TypeScript class type of each Rust type registered as a host class
/// (process-wide, like the type interner).
fn class_types() -> &'static std::sync::RwLock<std::collections::HashMap<std::any::TypeId, Type>> {
    static TYPES: std::sync::OnceLock<
        std::sync::RwLock<std::collections::HashMap<std::any::TypeId, Type>>,
    > = std::sync::OnceLock::new();
    TYPES.get_or_init(Default::default)
}

/// The class type of host class `T`.
///
/// # Panics
///
/// If `T` was never registered with [`HostClass::new`].
fn class_ty<T: 'static>() -> Type {
    match class_types()
        .read()
        .expect("host class table")
        .get(&std::any::TypeId::of::<T>())
    {
        Some(t) => *t,
        None => panic!(
            "`{}` is not registered as a host class",
            std::any::type_name::<T>()
        ),
    }
}

/// A Rust type exposed to TypeScript as a class of opaque objects. Objects
/// own their Rust value, which is dropped when the object is collected or
/// the VM is dropped.
///
/// ```
/// use ts_lite::{HostClass, HostModule, Vm};
///
/// struct Counter(i32);
///
/// let mut vm = Vm::new();
/// vm.register_module(
///     HostModule::new("host:count").class(
///         HostClass::<Counter>::new("Counter")
///             .constructor(|start: i32| Counter(start))
///             .method("next", |c: &mut Counter| {
///                 c.0 += 1;
///                 c.0
///             }),
///     ),
/// )
/// .unwrap();
/// vm.load(
///     "count.ts",
///     r#"
/// import { Counter } from "host:count";
/// export function run(): number { const c = new Counter(10); c.next(); return c.next(); }
/// "#,
/// )
/// .unwrap();
/// let run = vm.get_func::<(), i32>("run").unwrap();
/// assert_eq!(run.call(&mut vm, ()).unwrap(), 12);
/// ```
pub struct HostClass<T> {
    def: HostClassDef,
    /// Whether the constructor was added last.
    last_ctor: bool,
    _t: std::marker::PhantomData<fn() -> T>,
}

pub(crate) struct HostClassDef {
    pub name: String,
    pub ty: Type,
    pub ctor: Option<HostFnDef>,
    pub methods: Vec<HostFnDef>,
}

impl<T: 'static> HostClass<T> {
    /// A class named `name` (the first name given for `T` is used).
    pub fn new(name: &str) -> Self {
        let ty = *class_types()
            .write()
            .expect("host class table")
            .entry(std::any::TypeId::of::<T>())
            .or_insert_with(|| Type::new_class(name));
        Self {
            def: HostClassDef {
                name: name.to_string(),
                ty,
                ctor: None,
                methods: Vec::new(),
            },
            last_ctor: false,
            _t: std::marker::PhantomData,
        }
    }

    /// Lets TypeScript create objects with `new Name(args)`. The closure
    /// returns the Rust value (or a `Result` of it).
    pub fn constructor<M>(mut self, f: impl IntoHostCtor<T, M>) -> Self {
        let ty = self.def.ty;
        self.last_ctor = true;
        self.def.ctor = Some(HostFnDef {
            name: "constructor".to_string(),
            params: f.params(),
            ret: ty,
            f: f.into_host_fn(),
            param_names: Vec::new(),
            doc: None,
            is_async: false,
        });
        self
    }

    /// Names the parameters of the last added constructor or method (for
    /// declarations).
    pub fn with_param_names(mut self, names: &[&str]) -> Self {
        if let Some(f) = self.last() {
            f.param_names = names.iter().map(|n| n.to_string()).collect();
        }
        self
    }

    /// Documents the last added constructor or method.
    pub fn with_doc(mut self, doc: &str) -> Self {
        if let Some(f) = self.last() {
            f.doc = Some(doc.to_string());
        }
        self
    }

    fn last(&mut self) -> Option<&mut HostFnDef> {
        if self.last_ctor {
            self.def.ctor.as_mut()
        } else {
            self.def.methods.last_mut()
        }
    }

    /// Adds a method; the closure receives the object's value first.
    pub fn method<M>(mut self, name: &str, f: impl IntoHostMethod<T, M>) -> Self {
        let mut params = vec![self.def.ty];
        params.extend(f.params());
        self.last_ctor = false;
        self.def.methods.push(HostFnDef {
            name: name.to_string(),
            params,
            ret: f.ret(),
            f: f.into_host_fn(),
            param_names: Vec::new(),
            doc: None,
            is_async: false,
        });
        self
    }
}

impl HostModule {
    /// Adds a host class.
    pub fn class<T: 'static>(mut self, class: HostClass<T>) -> Self {
        self.classes.push(class.def);
        self
    }

    pub(crate) fn raw_class(mut self, class: HostClassDef) -> Self {
        self.classes.push(class);
        self
    }
}

/// A host object passed to or returned by a host function. It gives access
/// to the object's Rust value during the call and must not be kept after
/// the call returns (the object may be collected).
pub struct HostRef<T: 'static> {
    raw: Raw,
    _t: std::marker::PhantomData<*mut T>,
}

impl<T: 'static> HostRef<T> {
    pub(crate) fn raw_value(&self) -> Raw {
        self.raw
    }

    #[allow(clippy::mut_from_ref)]
    fn value(&self) -> &mut T {
        // SAFETY: the value is a live host object of class `T` (checked by
        // the type checker) during the host call.
        unsafe { tsl_runtime::host_value(self.raw) }
            .downcast_mut()
            .expect("a host object of this class")
    }
}

impl<T: 'static> std::ops::Deref for HostRef<T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value()
    }
}

impl<T: 'static> std::ops::DerefMut for HostRef<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.value()
    }
}

impl<T: 'static> TsValue for HostRef<T> {
    fn ts_type() -> Type {
        class_ty::<T>()
    }

    fn to_raw(self, _: &mut Heap) -> Raw {
        self.raw
    }

    fn from_raw(raw: Raw) -> Self {
        Self {
            raw,
            _t: std::marker::PhantomData,
        }
    }
}

/// Results of host class constructors: the value or a `Result` of it.
pub trait CtorResult<T> {
    fn into_value(self) -> Result<T, RuntimeError>;
}

impl<T> CtorResult<T> for T {
    fn into_value(self) -> Result<T, RuntimeError> {
        Ok(self)
    }
}

impl<T, E: Into<HostError>> CtorResult<T> for Result<T, E> {
    fn into_value(self) -> Result<T, RuntimeError> {
        self.map_err(|e| e.into().0)
    }
}

/// Closures usable as host class constructors.
pub trait IntoHostCtor<T, M> {
    fn params(&self) -> Vec<Type>;
    fn into_host_fn(self) -> HostFn;
}

/// Closures usable as host class methods (the object's value first).
pub trait IntoHostMethod<T, M> {
    fn params(&self) -> Vec<Type>;
    fn ret(&self) -> Type;
    fn into_host_fn(self) -> HostFn;
}

macro_rules! into_host_members {
    ($($a:ident),*) => {
        impl<T: 'static, F, R, $($a,)*> IntoHostCtor<T, fn($($a,)*) -> R> for F
        where
            F: Fn($($a),*) -> R + 'static,
            R: CtorResult<T>,
            $($a: TsValue,)*
        {
            fn params(&self) -> Vec<Type> {
                vec![$($a::ts_type()),*]
            }

            #[allow(non_snake_case, unused_mut, unused_variables, unused_assignments)]
            fn into_host_fn(mut self) -> HostFn {
                Box::new(move |cx: &mut HostCx<'_>, args: &[Raw]| {
                    let mut i = 0;
                    $(let $a = $a::from_raw(args[i]); i += 1;)*
                    let value = (self)($($a),*).into_value()?;
                    Ok(cx.heap().alloc_host(0, Box::new(value)))
                })
            }
        }

        impl<T: 'static, F, R, $($a,)*> IntoHostMethod<T, fn(&mut T, $($a,)*) -> R> for F
        where
            F: for<'t> Fn(&'t mut T, $($a),*) -> R + 'static,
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
                    let mut this = HostRef::<T>::from_raw(args[0]);
                    let mut i = 1;
                    $(let $a = $a::from_raw(args[i]); i += 1;)*
                    let r = (self)(&mut *this, $($a),*);
                    r.into_result(cx.heap())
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
