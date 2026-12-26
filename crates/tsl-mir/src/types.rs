//! Types of values, as variables hold them and as run-time checks name them.

use tsl_hir::TypeOfTag;

/// Machine-level type of a [`Var`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum MTy {
    /// `boolean`: 0 / 1, or 2 / 4 for `undefined` / `null`
    /// (`tsl_runtime::UNDEFINED_BOOL`); true when the low bit is set.
    Bool,
    /// `i32`, and `u8` (kept in range by explicit wrapping).
    I32,
    I64,
    F32,
    /// `number`, with `undefined` and `null` as two signaling NaNs
    /// (`tsl_runtime::UNDEFINED_F64`).
    F64,
    /// A reference to a runtime string.
    Str,
    /// A reference to another heap object (arrays, ...).
    Ref,
}

impl MTy {
    /// Whether values of this type are heap references (GC roots).
    pub fn is_ref(self) -> bool {
        matches!(self, MTy::Str | MTy::Ref)
    }

    /// The primitive kind whose values this type holds (`I32` for `u8`
    /// too); `None` for references.
    pub fn prim(self) -> Option<PrimKind> {
        match self {
            MTy::Bool => Some(PrimKind::Bool),
            MTy::I32 => Some(PrimKind::I32),
            MTy::I64 => Some(PrimKind::I64),
            MTy::F32 => Some(PrimKind::F32),
            MTy::F64 => Some(PrimKind::F64),
            MTy::Str | MTy::Ref => None,
        }
    }
}

/// Element representation of an array.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ElemKind {
    U8,
    Bool,
    I32,
    F32,
    I64,
    F64,
    /// A heap reference (strings, arrays, ...) that must not be null.
    Ref,
    /// A heap reference that may be null (nullable and union types).
    NullableRef,
}

impl ElemKind {
    /// Size of one element in bytes.
    pub fn size(self) -> u8 {
        match self {
            ElemKind::U8 | ElemKind::Bool => 1,
            ElemKind::I32 | ElemKind::F32 => 4,
            ElemKind::I64 | ElemKind::F64 | ElemKind::Ref | ElemKind::NullableRef => 8,
        }
    }

    pub fn is_ref(self) -> bool {
        matches!(self, ElemKind::Ref | ElemKind::NullableRef)
    }

    /// Whether an element can be `undefined`, which is what reading one out
    /// of range gives; for the other kinds that throws a `RangeError`.
    pub fn holds_undefined(self) -> bool {
        matches!(
            self,
            ElemKind::F64 | ElemKind::Bool | ElemKind::Ref | ElemKind::NullableRef
        )
    }

    /// The kind of the primitives kept so; `None` for references.
    pub fn prim(self) -> Option<PrimKind> {
        Some(match self {
            ElemKind::F64 => PrimKind::F64,
            ElemKind::F32 => PrimKind::F32,
            ElemKind::I32 => PrimKind::I32,
            ElemKind::I64 => PrimKind::I64,
            ElemKind::U8 => PrimKind::U8,
            ElemKind::Bool => PrimKind::Bool,
            ElemKind::Ref | ElemKind::NullableRef => return None,
        })
    }

    /// The runtime element tag (primitive kind, or 255 for references).
    pub fn prim_tag(self) -> u8 {
        match self {
            ElemKind::F64 => 0,
            ElemKind::F32 => 1,
            ElemKind::I32 => 2,
            ElemKind::I64 => 3,
            ElemKind::U8 => 4,
            ElemKind::Bool => 5,
            ElemKind::Ref | ElemKind::NullableRef => 255,
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct Var(pub u32);

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct BlockId(pub u32);

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct FuncId(pub u32);

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct StrId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Const {
    Bool(bool),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    Str(StrId),
    Null,
    Undefined,
}

/// The kind of a boxed primitive value in a union.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum PrimKind {
    F64,
    F32,
    I32,
    I64,
    U8,
    Bool,
}

impl PrimKind {
    /// Every kind, indexed by its [`tag`](Self::tag).
    pub const ALL: [PrimKind; 6] = [
        PrimKind::F64,
        PrimKind::F32,
        PrimKind::I32,
        PrimKind::I64,
        PrimKind::U8,
        PrimKind::Bool,
    ];

    /// The machine type of a primitive of this kind.
    pub fn mty(self) -> MTy {
        match self {
            PrimKind::F64 => MTy::F64,
            PrimKind::F32 => MTy::F32,
            PrimKind::I32 | PrimKind::U8 => MTy::I32,
            PrimKind::I64 => MTy::I64,
            PrimKind::Bool => MTy::Bool,
        }
    }

    /// Whether the representation also holds `undefined` and `null`
    /// (`number` and `boolean`; then a box of it may be either).
    pub fn holds_missing(self) -> bool {
        matches!(self, PrimKind::F64 | PrimKind::Bool)
    }

    /// The runtime tag of a boxed primitive of this kind (and of an array
    /// of such elements).
    pub const fn tag(self) -> u8 {
        match self {
            PrimKind::F64 => 0,
            PrimKind::F32 => 1,
            PrimKind::I32 => 2,
            PrimKind::I64 => 3,
            PrimKind::U8 => 4,
            PrimKind::Bool => 5,
        }
    }
}

/// How an `any` value is passed to a parameter (or stored in a field)
/// through a dynamic call (or write).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum DynParam {
    /// The parameter is `any`: passed as it is.
    Any,
    /// Converted with `Program::casts[i]`.
    Cast(u32),
    /// Not possible through `any` (yet).
    Unsupported,
}

/// How the result of a dynamic call becomes `any`.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum DynRet {
    Void,
    /// Boxed.
    Prim(PrimKind),
    /// A reference, as it is.
    Ref,
}

/// The `name` of an `Inst::DynCall` whose method name is its first
/// argument, a string known only at run time (`reflect.callMethod`).
pub const DYN_METHOD_NAME: &str = "#method";

/// The name of a `DynCall` reading property `args[1]` of `args[0]` as
/// JavaScript does (an accessor property calls its getter; design doc
/// 11.17).
pub const DYN_GET_NAME: &str = "#get";

/// The name of a `DynCall` assigning `args[2]` to property `args[1]` of
/// `args[0]` (`o[key] = value` on `any` values); gives `args[2]`.
pub const DYN_SET_NAME: &str = "#set";

/// A function's signature for calls through `any`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DynSig {
    /// All parameters (for closures and methods, `params[0]` is the
    /// closure object or `this`).
    pub params: Vec<DynParam>,
    pub ret: DynRet,
    /// The last parameter is a rest parameter (an array of the arguments
    /// from its position on; set for closures).
    #[serde(default)]
    pub rest: bool,
    /// The types of the closures made of the function (see
    /// [`TypeTest::FnType`]).
    #[serde(default)]
    pub types: Vec<u32>,
}

/// A static type described for the runtime library (`Program::types`,
/// see `hir::TypeDesc`): what reflection-driven functions such as
/// `JSON.parse<T>` read. Children are indices into `Program::types`, so
/// recursive types need no special form.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum TypeDesc {
    Unknown,
    Prim(PrimKind),
    Str,
    /// A string, one of these (string literal types).
    StrIn(Vec<String>),
    OrNullish {
        inner: u32,
        null: bool,
        undefined: bool,
    },
    /// An array whose elements have representation `kind`.
    Array {
        elem: u32,
        kind: ElemKind,
    },
    /// A dictionary whose values have representation `kind`.
    Dict {
        value: u32,
        kind: ElemKind,
    },
    /// A union value of one of the members (none nullish).
    Union(Vec<u32>),
    /// An object of class `class`; properties by field name.
    Object {
        class: u32,
        fields: Vec<(String, u32)>,
    },
    /// A type with no description yet: its name, and why.
    Other {
        name: String,
        why: String,
    },
}

impl TypeDesc {
    /// Whether values are references (not raw primitives).
    pub fn is_ref(&self) -> bool {
        !matches!(self, TypeDesc::Prim(_))
    }
}

/// The target of a checked conversion from `any`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum CastTarget {
    /// A primitive (numbers convert between numeric types).
    Prim(PrimKind),
    Str,
    Null,
    Undefined,
    /// An instance of the class or a subclass.
    Class(u32),
    /// The inner target, or `null` / `undefined` where allowed (the
    /// result is a union value).
    OrNullish {
        inner: Box<CastTarget>,
        null: bool,
        undefined: bool,
    },
    /// An array whose elements have the target (`None`: `any`); the array
    /// is not converted, so primitive elements must match exactly.
    Array(Option<Box<CastTarget>>),
    /// A dictionary (`Record<string, T>`) whose values have the target
    /// (`None`: `any`), not converted either.
    Dict(Option<Box<CastTarget>>),
    /// An object whose class implements interface (or object type) `0`
    /// (an index into the program's interfaces), named `1`.
    Iface(u32, String),
    /// A string with one of these values (a string literal type).
    StrIn(Vec<String>),
    /// A value of one of the targets (none of them `OrNullish`); the
    /// result is a union value (primitives boxed).
    Union(Vec<CastTarget>),
    /// A tuple stored as an object of class `class` (fields `0` ..
    /// `n-1`, see `Ty::tuple_array`): an instance of it, or an array whose
    /// elements convert to `elems` (`None`: `any`), into a new instance.
    Tuple {
        class: u32,
        elems: Vec<Option<CastTarget>>,
    },
    /// The program's cast target `0` (an array or dictionary target, of
    /// a recursive type's elements: `type R = (T | R)[]`).
    Rec(u32),
    /// A closure called as function type `name` is: its function takes
    /// parameters of these machine types (after the closure object) and
    /// returns `ret` (`None`: any result, ignored, for `void`).
    Func {
        params: Vec<MTy>,
        ret: Option<MTy>,
        name: String,
    },
}

/// A runtime type test on a union value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum TypeTest {
    Null,
    Undefined,
    /// `null` or `undefined`.
    Nullish,
    Prim(PrimKind),
    /// A number of any kind (`typeof` is "number").
    Number,
    Str,
    Array,
    /// See `tsl_hir::TypeTest::RefArray`.
    RefArray,
    Function,
    /// See `tsl_hir::TypeTest::TypeOf`.
    TypeOf(TypeOfTag),
    /// A closure made with function type `.0` (see
    /// `tsl_hir::TypeTest::FnType`), one of [`DynSig::types`].
    FnType(u32),
    Class(u32),
    Object,
    /// Has an itable for interface `.0` (see `tsl_hir::TypeTest::Iface`).
    Iface(u32),
}

impl TypeTest {
    /// The result of the test on a primitive of kind `kind` that is
    /// present (not `undefined` / `null`), boxed or not.
    pub fn on_prim(self, kind: PrimKind) -> bool {
        match self {
            TypeTest::Prim(k) => k == kind,
            TypeTest::Number => kind != PrimKind::Bool,
            TypeTest::Null
            | TypeTest::Undefined
            | TypeTest::Nullish
            | TypeTest::Str
            | TypeTest::Array
            | TypeTest::RefArray
            | TypeTest::Function
            | TypeTest::FnType(_)
            | TypeTest::TypeOf(_)
            | TypeTest::Class(_)
            | TypeTest::Object
            | TypeTest::Iface(_) => false,
        }
    }
}
