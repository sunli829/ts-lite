//! Conversions between Rust values and raw VM values.

use tsl_runtime::{array_get, array_len, array_set, str_ref, ElemLayout, Heap, Raw};

use crate::Type;

/// A Rust type that maps to a TypeScript value type (design doc 6.3).
/// Values are copied in both directions.
pub trait TsValue: Sized {
    /// The kind of boxed primitive (for primitive types, which are boxed
    /// inside unions such as `T | null`).
    const PRIM: Option<u8> = None;
    /// Size of an array element of this type in bytes.
    const ELEM_SIZE: u8 = tsl_runtime::REF_SIZE;

    /// The TypeScript type.
    fn ts_type() -> Type;
    /// Converts to a raw VM value, allocating on `heap` if needed.
    fn to_raw(self, heap: &mut Heap) -> Raw;
    /// Converts a raw VM value of [`TsValue::ts_type`] (from a live heap).
    fn from_raw(raw: Raw) -> Self;
}

/// `T | null`.
impl<T: TsValue> TsValue for Option<T> {
    fn ts_type() -> Type {
        Type::union([T::ts_type(), Type::Null])
    }

    fn to_raw(self, heap: &mut Heap) -> Raw {
        match self {
            None => tsl_runtime::NULL,
            Some(v) => {
                let raw = v.to_raw(heap);
                match T::PRIM {
                    Some(kind) => heap.alloc_prim(kind, raw),
                    None => raw,
                }
            }
        }
    }

    fn from_raw(raw: Raw) -> Self {
        if tsl_runtime::is_nullish(raw) {
            return None;
        }
        Some(T::from_raw(match T::PRIM {
            // SAFETY: a non-null union value of a primitive member is a
            // live boxed primitive, whose value follows the header.
            Some(_) => unsafe { *((raw as *const u8).add(8) as *const u64) },
            None => raw,
        }))
    }
}

/// `T[]` (copied).
impl<T: TsValue> TsValue for Vec<T> {
    fn ts_type() -> Type {
        Type::array(T::ts_type())
    }

    fn to_raw(self, heap: &mut Heap) -> Raw {
        let layout = ElemLayout {
            size: T::ELEM_SIZE,
            is_ref: T::PRIM.is_none(),
            prim: T::PRIM.unwrap_or(tsl_runtime::PRIM_REF),
        };
        let arr = heap.alloc_array(layout, self.len() as u32);
        for (i, v) in self.into_iter().enumerate() {
            let raw = v.to_raw(heap);
            // SAFETY: `arr` was just allocated with this many elements.
            unsafe { array_set(arr, i as i64, raw) };
        }
        arr
    }

    fn from_raw(raw: Raw) -> Self {
        // SAFETY: array values are live arrays.
        let n = unsafe { array_len(raw) };
        (0..n)
            .map(|i| T::from_raw(unsafe { array_get(raw, i as i64) }.expect("index in bounds")))
            .collect()
    }
}

impl TsValue for f64 {
    const PRIM: Option<u8> = Some(0);
    const ELEM_SIZE: u8 = 8;

    fn ts_type() -> Type {
        Type::F64
    }

    fn to_raw(self, _: &mut Heap) -> Raw {
        self.to_bits()
    }

    fn from_raw(raw: Raw) -> Self {
        f64::from_bits(raw)
    }
}

/// TypeScript `number`, rounded to `f32` when read.
impl TsValue for f32 {
    const PRIM: Option<u8> = Some(0);
    const ELEM_SIZE: u8 = 8;

    fn ts_type() -> Type {
        Type::F64
    }

    fn to_raw(self, _: &mut Heap) -> Raw {
        (self as f64).to_bits()
    }

    fn from_raw(raw: Raw) -> Self {
        f64::from_bits(raw) as f32
    }
}

/// TypeScript `number`, converted at the boundary (`ToInt32`-style
/// truncation and wrapping for integers).
impl TsValue for i32 {
    const PRIM: Option<u8> = Some(0);
    const ELEM_SIZE: u8 = 8;

    fn ts_type() -> Type {
        Type::F64
    }

    fn to_raw(self, _: &mut Heap) -> Raw {
        (self as f64).to_bits()
    }

    fn from_raw(raw: Raw) -> Self {
        tsl_runtime::num::f64_to_i32(f64::from_bits(raw))
    }
}

/// TypeScript `number`, converted at the boundary (`ToInt32`-style
/// truncation and wrapping for integers).
impl TsValue for i64 {
    const PRIM: Option<u8> = Some(0);
    const ELEM_SIZE: u8 = 8;

    fn ts_type() -> Type {
        Type::F64
    }

    fn to_raw(self, _: &mut Heap) -> Raw {
        (self as f64).to_bits()
    }

    fn from_raw(raw: Raw) -> Self {
        tsl_runtime::num::f64_to_i64(f64::from_bits(raw))
    }
}

/// A byte: `u8` stays a compact byte type so that byte arrays (`Vec<u8>`,
/// `&[u8]`) keep their layout; TypeScript code passes numbers to it.
impl TsValue for u8 {
    const PRIM: Option<u8> = Some(4);
    const ELEM_SIZE: u8 = 1;

    fn ts_type() -> Type {
        Type::U8
    }

    fn to_raw(self, _: &mut Heap) -> Raw {
        self as Raw
    }

    fn from_raw(raw: Raw) -> Self {
        raw as u8
    }
}

impl TsValue for bool {
    const PRIM: Option<u8> = Some(5);
    const ELEM_SIZE: u8 = 1;

    fn ts_type() -> Type {
        Type::Bool
    }

    fn to_raw(self, _: &mut Heap) -> Raw {
        self as Raw
    }

    fn from_raw(raw: Raw) -> Self {
        raw != 0
    }
}

impl TsValue for String {
    fn ts_type() -> Type {
        Type::Str
    }

    fn to_raw(self, heap: &mut Heap) -> Raw {
        heap.alloc_str(self)
    }

    fn from_raw(raw: Raw) -> Self {
        // SAFETY: string results come from the VM's heap, which is alive
        // while the result is converted.
        unsafe { str_ref(raw) }.to_string()
    }
}

/// A parameter of type `any` of a host function: the value as it is, not
/// copied. [`AnyValue::read`] looks into it during the call.
///
/// ```
/// use ts_lite::{AnyValue, HostCx, HostModule, ValueView, Vm};
///
/// let mut vm = Vm::new();
/// vm.register_module(HostModule::new("host:props").func(
///     "keys",
///     |cx: &mut HostCx, v: AnyValue| -> String {
///         let mut out = Vec::new();
///         v.read(cx).each_field(|k, v| {
///             if v.view() != ValueView::Undefined {
///                 out.push(k.to_owned());
///             }
///         });
///         out.join(" ")
///     },
/// ))
/// .unwrap();
/// vm.load(
///     "keys.ts",
///     r#"
/// import { keys } from "host:props";
/// export function run(): string { return keys({ a: 1, b: "x", c: undefined }); }
/// "#,
/// )
/// .unwrap();
/// let run = vm.get_func::<(), String>("run").unwrap();
/// assert_eq!(run.call(&mut vm, ()).unwrap(), "a b");
/// ```
#[derive(Clone, Copy)]
pub struct AnyValue(Raw, std::marker::PhantomData<*const ()>);

impl AnyValue {
    pub fn read<'a>(&self, cx: &'a mut crate::HostCx<'_>) -> tsl_interp::ValueRef<'a> {
        cx.value(self.0)
    }
}

impl TsValue for AnyValue {
    fn ts_type() -> Type {
        Type::Any
    }

    fn to_raw(self, _: &mut Heap) -> Raw {
        self.0
    }

    fn from_raw(raw: Raw) -> Self {
        Self(raw, std::marker::PhantomData)
    }
}

/// Argument tuples accepted by [`crate::TypedFunc::call`].
pub trait Args {
    fn types() -> Vec<Type>;
    fn to_raws(self, heap: &mut Heap) -> Vec<Raw>;
}

impl Args for () {
    fn types() -> Vec<Type> {
        Vec::new()
    }

    fn to_raws(self, _: &mut Heap) -> Vec<Raw> {
        Vec::new()
    }
}

macro_rules! tuple_args {
    ($($name:ident),+) => {
        impl<$($name: TsValue),+> Args for ($($name,)+) {
            fn types() -> Vec<Type> {
                vec![$($name::ts_type()),+]
            }

            #[allow(non_snake_case)]
            fn to_raws(self, heap: &mut Heap) -> Vec<Raw> {
                let ($($name,)+) = self;
                vec![$($name.to_raw(heap)),+]
            }
        }
    };
}

tuple_args!(A);
tuple_args!(A, B);
tuple_args!(A, B, C);
tuple_args!(A, B, C, D);
tuple_args!(A, B, C, D, E);
tuple_args!(A, B, C, D, E, F);

/// Return types accepted by [`crate::TypedFunc`].
pub trait Ret: Sized {
    fn ts_type() -> Type;
    fn from_raw(raw: Option<Raw>) -> Self;
}

impl Ret for () {
    fn ts_type() -> Type {
        Type::Void
    }

    fn from_raw(_: Option<Raw>) -> Self {}
}

impl<T: TsValue> Ret for T {
    fn ts_type() -> Type {
        T::ts_type()
    }

    fn from_raw(raw: Option<Raw>) -> Self {
        T::from_raw(raw.expect("non-void function returned a value"))
    }
}

/// Runtime helpers used by `#[derive(TsValue)]` generated code.
#[doc(hidden)]
pub mod __derive {
    pub use tsl_runtime::Heap;
    use tsl_runtime::{dict_get, ElemLayout, Raw, Units, PRIM_REF, REF_SIZE, UNDEFINED};

    use super::TsValue;
    use crate::Type;

    /// TypeScript type of a derived struct (`Record<string, unknown>`).
    pub fn struct_ts_type() -> Type {
        Type::dict(Type::Unknown)
    }

    /// Converts a `TsValue` into a boxed `unknown` raw value suitable for
    /// storing in a `Record<string, unknown>` dictionary.
    pub fn to_any_raw<T: TsValue>(value: T, heap: &mut Heap) -> Raw {
        let raw = value.to_raw(heap);
        match T::PRIM {
            Some(kind) => heap.alloc_prim(kind, raw),
            None => raw,
        }
    }

    /// Converts a boxed `unknown` raw value (or `UNDEFINED` when absent) back
    /// into `T`.
    pub fn from_any_raw<T: TsValue>(raw: Raw) -> T {
        match T::PRIM {
            Some(_) => {
                if tsl_runtime::is_nullish(raw) {
                    T::from_raw(0)
                } else {
                    // SAFETY: boxed primitive holds its raw payload at offset
                    // 8.
                    let payload = unsafe { *((raw as *const u8).add(8) as *const u64) };
                    T::from_raw(payload)
                }
            }
            None => T::from_raw(raw),
        }
    }

    /// Allocates a `Record<string, unknown>` dictionary populated with
    /// `entries`.
    pub fn alloc_struct_dict(heap: &mut Heap, entries: &[(&str, Raw)]) -> Raw {
        let layout = ElemLayout {
            size: REF_SIZE,
            is_ref: true,
            prim: PRIM_REF,
        };
        let d = heap.alloc_dict(layout);
        for &(name, val) in entries {
            let k = heap.alloc_str(name);
            // SAFETY: `d` is a freshly allocated dictionary, `k` a live string,
            // and `val` a valid `unknown` raw value.
            unsafe { heap.dict_set(d, k, val) };
        }
        d
    }

    /// Reads field `name` from a `Record<string, unknown>` dictionary
    /// (`UNDEFINED` if missing or if `dict` is nullish).
    pub fn read_struct_field(dict: Raw, name: &str) -> Raw {
        if tsl_runtime::is_nullish(dict) {
            return UNDEFINED;
        }
        if name.is_ascii() {
            // SAFETY: `dict` is a live dictionary passed from the VM.
            unsafe { dict_get(dict, Units::One(name.as_bytes())) }.unwrap_or(UNDEFINED)
        } else {
            let utf16: Vec<u16> = name.encode_utf16().collect();
            // SAFETY: `dict` is a live dictionary passed from the VM.
            unsafe { dict_get(dict, Units::Two(&utf16)) }.unwrap_or(UNDEFINED)
        }
    }
}
