//! Conversions between Rust values and raw VM values.

use tsl_runtime::{str_ref, Heap, Raw};

use crate::Type;

/// A Rust type that maps to a TypeScript value type.
pub trait TsValue: Sized {
    const TYPE: Type;
    fn to_raw(self, heap: &mut Heap) -> Raw;
    fn from_raw(raw: Raw) -> Self;
}

impl TsValue for f64 {
    const TYPE: Type = Type::F64;

    fn to_raw(self, _: &mut Heap) -> Raw {
        self.to_bits()
    }

    fn from_raw(raw: Raw) -> Self {
        f64::from_bits(raw)
    }
}

impl TsValue for f32 {
    const TYPE: Type = Type::F32;

    fn to_raw(self, _: &mut Heap) -> Raw {
        self.to_bits() as Raw
    }

    fn from_raw(raw: Raw) -> Self {
        f32::from_bits(raw as u32)
    }
}

impl TsValue for i32 {
    const TYPE: Type = Type::I32;

    fn to_raw(self, _: &mut Heap) -> Raw {
        self as u32 as Raw
    }

    fn from_raw(raw: Raw) -> Self {
        raw as u32 as i32
    }
}

impl TsValue for i64 {
    const TYPE: Type = Type::I64;

    fn to_raw(self, _: &mut Heap) -> Raw {
        self as Raw
    }

    fn from_raw(raw: Raw) -> Self {
        raw as i64
    }
}

impl TsValue for u8 {
    const TYPE: Type = Type::U8;

    fn to_raw(self, _: &mut Heap) -> Raw {
        self as Raw
    }

    fn from_raw(raw: Raw) -> Self {
        raw as u8
    }
}

impl TsValue for bool {
    const TYPE: Type = Type::Bool;

    fn to_raw(self, _: &mut Heap) -> Raw {
        self as Raw
    }

    fn from_raw(raw: Raw) -> Self {
        raw != 0
    }
}

impl TsValue for String {
    const TYPE: Type = Type::Str;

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
                vec![$($name::TYPE),+]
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
    const TYPE: Type;
    fn from_raw(raw: Option<Raw>) -> Self;
}

impl Ret for () {
    const TYPE: Type = Type::Void;

    fn from_raw(_: Option<Raw>) -> Self {}
}

impl<T: TsValue> Ret for T {
    const TYPE: Type = T::TYPE;

    fn from_raw(raw: Option<Raw>) -> Self {
        T::from_raw(raw.expect("non-void function returned a value"))
    }
}
