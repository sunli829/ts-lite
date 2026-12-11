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

impl TsValue for f32 {
    const PRIM: Option<u8> = Some(1);
    const ELEM_SIZE: u8 = 4;

    fn ts_type() -> Type {
        Type::F32
    }

    fn to_raw(self, _: &mut Heap) -> Raw {
        self.to_bits() as Raw
    }

    fn from_raw(raw: Raw) -> Self {
        f32::from_bits(raw as u32)
    }
}

impl TsValue for i32 {
    const PRIM: Option<u8> = Some(2);
    const ELEM_SIZE: u8 = 4;

    fn ts_type() -> Type {
        Type::I32
    }

    fn to_raw(self, _: &mut Heap) -> Raw {
        self as u32 as Raw
    }

    fn from_raw(raw: Raw) -> Self {
        raw as u32 as i32
    }
}

impl TsValue for i64 {
    const PRIM: Option<u8> = Some(3);
    const ELEM_SIZE: u8 = 8;

    fn ts_type() -> Type {
        Type::I64
    }

    fn to_raw(self, _: &mut Heap) -> Raw {
        self as Raw
    }

    fn from_raw(raw: Raw) -> Self {
        raw as i64
    }
}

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
