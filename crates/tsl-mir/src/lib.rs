//! Mid-level IR.
//!
//! A control-flow graph of basic blocks over typed virtual registers
//! ([`Var`]). Variables may be assigned more than once (it is not SSA);
//! the JIT builds SSA with `cranelift-frontend`, and the passes treat a
//! variable assigned once (`cfg::def_counts`) as having a single value.

mod bce;
pub mod census;
mod cfg;
pub mod codec;
mod copyprop;
mod devirt;
pub mod effects;
mod escape;
mod flow;
mod fold;
mod inline;
mod int_arith;
mod int_range;
mod licm;
pub mod live;
mod localize;
mod lower;
mod nullcheck;
pub mod osr;
mod packed;
pub mod par;
mod param_version;
mod reach;

pub use bce::{eliminate_bounds_checks, eliminate_bounds_checks_dataflow};
pub use cfg::{merge_blocks, simplify_branches};
pub use copyprop::propagate_copies;
pub use devirt::devirtualize_interfaces;
pub use escape::scalar_replace_aggregates;
pub use flow::resolve_flows;
pub use fold::fold_constants;
pub use inline::inline_small_functions;
pub use int_arith::integer_arithmetic;
pub use int_range::{narrow_int_loops, version_int_loops};
pub use licm::hoist_loop_invariants;
pub use localize::localize_dynamic_values;
pub use lower::{lower_program, lower_program_with_sources};
pub use nullcheck::{derefs, insert_null_checks, plain_bools};
pub use packed::{parts, FuncInfo, Packed, PackedFuncs};
pub use param_version::{version_int_params, IntVersion};
pub use reach::drop_unreachable_functions;
pub use tsl_hir::{eval_math, ClassKind, Intrinsic, MathOp, TypeOfTag, TypedArrayKind};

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

/// What a [`Inst::CheckNonNull`] guards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum NullOp {
    /// Any other use ("Cannot read properties of undefined").
    Use,
    /// Reading the property named by the key (also before calling a method).
    Read,
    /// Writing the property named by the key.
    Write,
    /// Calling the function value whose source text is the key.
    Call,
}

/// The property a [`Inst::CheckNonNull`] names in its message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum NullKey {
    None,
    Name(StrId),
    /// An element index (an `I32` or `F64` variable).
    Index(Var),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
}

/// Binary operations; the operand type is given by the instruction.
/// `Div` / `Rem` on integers fail with a `RangeError` when dividing by zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Shl,
    Shr,
    UShr,
    And,
    Or,
    Xor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// The size of the stand-in object of [`ConvOp::NullSafeAddr`]: fields
/// read through it end within it.
pub const NULL_SAFE_BYTES: u32 = 1024;

/// Value conversions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ConvOp {
    I32ToI64,
    I32ToF32,
    I32ToF64,
    I64ToI32,
    I64ToF32,
    I64ToF64,
    F32ToF64,
    F64ToF32,
    /// Truncates toward zero and wraps modulo 2^32 (NaN and infinities
    /// become 0), like JavaScript's `ToInt32`.
    F64ToI32,
    /// Truncates toward zero and wraps modulo 2^64 (NaN and infinities
    /// become 0).
    F64ToI64,
    F32ToI32,
    F32ToI64,
    /// A reference is truthy when it is not null.
    RefToBool,
    /// The address of an object (an `i64`, not a reference the collector
    /// sees), or for `undefined` / `null` that of a zeroed stand-in object
    /// of [`NULL_SAFE_BYTES`] bytes: the object of field reads moved out of
    /// a loop ahead of their null check ([`crate::hoist_loop_invariants`]).
    NullSafeAddr,
    /// Truthiness of a union value (by its runtime type).
    UnionToBool,
    /// Formats a union value (`null` for null).
    UnionToStr,
    /// Interprets the bits of an `i32` as unsigned (for `>>>` on numbers).
    U32ToF64,
    /// Keeps the low 8 bits (for `u8`).
    WrapU8,
    BoolToI32,
    /// Truthiness.
    I32ToBool,
    I64ToBool,
    F32ToBool,
    F64ToBool,
    StrToBool,
    /// Formatting to a string.
    BoolToStr,
    I32ToStr,
    I64ToStr,
    F32ToStr,
    F64ToStr,
    /// `Number(string)` semantics.
    StrToF64,
}

/// The row width of a flat dispatch table whose rows have the lengths
/// `lens` (vtables of classes, methods of itables): the longest, at least 1.
/// Native code indexes the tables the interpreter lays out with it.
pub fn table_stride(lens: impl Iterator<Item = usize>) -> u32 {
    lens.max().unwrap_or(0).max(1) as u32
}

/// The most operands of a [`Inst::Concat`] that formats numbers itself.
pub const MAX_MIXED_CONCAT: usize = 16;

/// The kinds of [`Inst::Concat`] operands, 4 bits each (operand `i` at bit
/// `4 * i`): 0 for a string, else the [`PrimKind::tag`] of the primitive
/// plus 1 (as `Heap::prim_string` takes). All strings give 0.
pub fn concat_kinds(types: impl Iterator<Item = MTy>) -> u64 {
    let mut kinds = 0;
    for (i, t) in types.enumerate() {
        let prim = match t {
            // A reference operand is a string (e.g. a narrowed union).
            MTy::Str | MTy::Ref => None,
            MTy::I32 => Some(PrimKind::I32),
            MTy::I64 => Some(PrimKind::I64),
            MTy::F64 => Some(PrimKind::F64),
            MTy::F32 => Some(PrimKind::F32),
            MTy::Bool => Some(PrimKind::Bool),
        };
        let k = prim.map_or(0, |p| p.tag() as u64 + 1);
        if k != 0 {
            assert!(i < MAX_MIXED_CONCAT, "too many Concat operands");
            kinds |= k << (4 * i);
        }
    }
    kinds
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Inst {
    Const {
        dst: Var,
        value: Const,
    },
    Copy {
        dst: Var,
        src: Var,
    },
    Unary {
        dst: Var,
        op: UnOp,
        ty: MTy,
        src: Var,
    },
    /// A standard library function of the runtime (raw arguments); may
    /// allocate and fail.
    Intrinsic {
        dst: Option<Var>,
        op: Intrinsic,
        args: Vec<Var>,
    },
    /// `dst = Math.op(a, b)` on `f64` (`b` is `a` for functions of one
    /// operand).
    Math {
        dst: Var,
        op: MathOp,
        a: Var,
        b: Var,
    },
    Binary {
        dst: Var,
        op: BinOp,
        ty: MTy,
        lhs: Var,
        rhs: Var,
    },
    Compare {
        dst: Var,
        op: CmpOp,
        ty: MTy,
        lhs: Var,
        rhs: Var,
    },
    Convert {
        dst: Var,
        op: ConvOp,
        src: Var,
    },
    /// Concatenates the operands: strings, and numbers and booleans
    /// formatted as by [`ConvOp::I32ToStr`] etc. (at most
    /// [`MAX_MIXED_CONCAT`] operands when any is not a string).
    Concat {
        dst: Var,
        parts: Vec<Var>,
    },
    GlobalGet {
        dst: Var,
        global: u32,
    },
    GlobalSet {
        global: u32,
        src: Var,
    },
    Call {
        dst: Option<Var>,
        func: FuncId,
        args: Vec<Var>,
    },
    CallHost {
        dst: Option<Var>,
        host: u32,
        args: Vec<Var>,
    },
    /// Length of a string in UTF-16 code units.
    StrLen {
        dst: Var,
        string: Var,
    },
    /// `s[index]` (an `I32` or `F64` index): the code unit at `index`, as
    /// a string.
    StrIndex {
        dst: Var,
        string: Var,
        index: Var,
    },
    /// `s.charCodeAt(index)` (an `F64` index; result `F64`): the code
    /// unit, NaN out of range.
    StrCodeUnit {
        dst: Var,
        string: Var,
        index: Var,
    },
    /// The code point at unit `index` of a string, as a string.
    StrCodePointStr {
        dst: Var,
        string: Var,
        index: Var,
    },
    /// Length in units (1 or 2) of the code point at unit `index`.
    StrCharLen {
        dst: Var,
        string: Var,
        index: Var,
    },
    /// Converts a `number` index to `i32`: -1 (out of bounds) unless it is
    /// an integer in the `i32` range.
    ToIndex {
        dst: Var,
        src: Var,
    },
    /// A new array of type `ty` (an index into [`Program::array_types`])
    /// holding `items`.
    ArrayNew {
        dst: Var,
        elem: ElemKind,
        items: Vec<Var>,
        ty: u32,
    },
    /// Gives `array`, made by the runtime or the host, its type `ty` (an
    /// index into [`Program::array_types`]) unless it has one: arrays know
    /// their exact type (for interface calls), as objects know their class.
    /// Nothing for `undefined` / `null`.
    ArrayTag {
        array: Var,
        ty: u32,
    },
    /// Before `value` is written at `index` of `array` (`index` its length
    /// for an append) through a site of array type `ty`: when the array
    /// has another type (a `Dog[]` used as an `Animal[]`), `value` must be
    /// a value of its element type (of its element at `index` for a tuple),
    /// otherwise a `TypeError`.
    ArrayStoreCheck {
        array: Var,
        index: Var,
        value: Var,
        ty: u32,
    },
    ArrayLen {
        dst: Var,
        array: Var,
    },
    /// Out of bounds is a `RangeError` (when `checked` is true).
    ArrayGet {
        dst: Var,
        array: Var,
        index: Var,
        elem: ElemKind,
        checked: bool,
    },
    /// Writing at `index == length` appends; beyond is a `RangeError` (when
    /// `checked` is true; when false, `0 <= index < length` is proven).
    /// `ty` is the array type of the site (what the program's types give
    /// `array`), for [`resolve_flows`].
    ArraySet {
        array: Var,
        index: Var,
        value: Var,
        elem: ElemKind,
        checked: bool,
        ty: u32,
    },
    /// Appends; `dst` receives the new length. `ty` as in
    /// [`Inst::ArraySet`].
    ArrayPush {
        dst: Option<Var>,
        array: Var,
        value: Var,
        elem: ElemKind,
        ty: u32,
    },
    /// Removes the last element; an empty array is a `TypeError`.
    ArrayPop {
        dst: Var,
        array: Var,
        elem: ElemKind,
    },
    /// Allocates a zeroed object of class `class`.
    NewObject {
        dst: Var,
        class: u32,
    },
    /// Reads the field at byte `offset`. Reading a reference field that is
    /// still zero (before initialization) is a `TypeError`.
    ///
    /// `class` is the class the program's types give the object (or one with
    /// the same field there), [`NO_CLASS`] when it is not known: for
    /// [`resolve_flows`].
    FieldGet {
        dst: Var,
        object: Var,
        offset: u32,
        elem: ElemKind,
        class: u32,
    },
    /// Writes a field; `class` as in [`Inst::FieldGet`].
    FieldSet {
        object: Var,
        offset: u32,
        value: Var,
        elem: ElemKind,
        class: u32,
    },
    /// Calls virtual-method `slot` of the class of `args[0]`.
    CallVirtual {
        dst: Option<Var>,
        slot: u32,
        args: Vec<Var>,
    },
    /// Whether `object` is an instance of `class` or a subclass.
    InstanceOf {
        dst: Var,
        object: Var,
        class: u32,
    },
    /// Reads field `member` of interface `iface` through the itable of the
    /// object's class.
    /// `open`: the interface is open (`IfaceMeta::open`), so the read may
    /// run a getter of an object without the itable.
    IfaceGet {
        dst: Var,
        object: Var,
        iface: u32,
        member: u32,
        open: bool,
    },
    IfaceSet {
        object: Var,
        iface: u32,
        member: u32,
        value: Var,
        open: bool,
    },
    /// Calls method `method` of interface `iface` on `args[0]`.
    CallIface {
        dst: Option<Var>,
        iface: u32,
        method: u32,
        args: Vec<Var>,
    },
    /// A new box (a one-slot heap cell for a captured mutable variable).
    BoxNew {
        dst: Var,
        is_ref: bool,
    },
    BoxGet {
        dst: Var,
        boxed: Var,
    },
    BoxSet {
        boxed: Var,
        value: Var,
    },
    /// Captured value `index` of closure object `env`.
    CaptureGet {
        dst: Var,
        env: Var,
        index: u32,
    },
    /// Stores `value` into mutable capture slot `index` of closure object
    /// `env`.
    CaptureSet {
        env: Var,
        index: u32,
        value: Var,
    },
    /// A closure of `func` holding `captures`.
    NewClosure {
        dst: Var,
        func: FuncId,
        captures: Vec<Var>,
    },
    /// Calls the function of closure `args[0]`, passing the closure as the
    /// first argument.
    CallClosure {
        dst: Option<Var>,
        args: Vec<Var>,
    },
    /// Boxes a primitive value for a union.
    BoxPrim {
        dst: Var,
        kind: PrimKind,
        src: Var,
    },
    /// Reads the value of a boxed primitive of `dst`'s type; `undefined`
    /// / `null` give those values in its representation.
    UnboxPrim {
        dst: Var,
        src: Var,
    },
    /// A type test on a union value, or on a primitive (which may be
    /// `undefined` / `null` in its representation).
    TypeTest {
        dst: Var,
        src: Var,
        test: TypeTest,
    },
    /// `typeof` of a union value or of a primitive (as for `TypeTest`).
    TypeOf {
        dst: Var,
        src: Var,
    },
    /// Value equality of two union values.
    ValueEq {
        dst: Var,
        lhs: Var,
        rhs: Var,
        equal: bool,
    },
    /// Fails with a `TypeError` when `src` is `null` or `undefined`; the
    /// message says what the value was used for, as JavaScript's do.
    CheckNonNull {
        src: Var,
        op: NullOp,
        key: NullKey,
    },
    /// Converts an `any` value to `Program::casts[target]`; fails with a
    /// `TypeError`.
    CheckedCast {
        dst: Var,
        src: Var,
        target: u32,
    },
    /// Property `name` of an `any` value, as `any`; `ic` is the site's
    /// inline cache.
    DynGet {
        dst: Var,
        object: Var,
        name: StrId,
        ic: u32,
    },
    /// A dictionary with values of `elem` and entries
    /// `key_lists[keys]` -> `values`.
    DictNew {
        dst: Var,
        elem: ElemKind,
        keys: u32,
        values: Vec<Var>,
    },
    /// `dict[key]` as a union value (`null` when missing).
    DictGet {
        dst: Var,
        dict: Var,
        key: Var,
    },
    DictSet {
        dict: Var,
        key: Var,
        value: Var,
    },
    /// Removes `key` (a boolean).
    DictDelete {
        dst: Var,
        dict: Var,
        key: Var,
    },
    /// `key in dict`
    DictHas {
        dst: Var,
        dict: Var,
        key: Var,
    },
    /// The keys as a `string[]`.
    DictKeys {
        dst: Var,
        dict: Var,
    },
    /// Calls `callee` (an `any` value), or its method `name`; `any`
    /// arguments and result.
    DynCall {
        dst: Var,
        callee: Var,
        name: Option<StrId>,
        args: Vec<Var>,
    },
    /// `object[index]` on `any` values.
    DynIndex {
        dst: Var,
        object: Var,
        index: Var,
    },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Terminator {
    Jump(BlockId),
    Branch {
        cond: Var,
        then: BlockId,
        else_: BlockId,
    },
    Return(Option<Var>),
    /// Throws the error object in the variable.
    Throw(Var),
    /// Control cannot reach this point.
    Unreachable,
}

/// Source file index (into [`Program::source_files`]) and 1-based line number.
/// `line == 0` means no source location is available. File
/// [`SourceLoc::INLINED`] marks the location of an inlined instruction: the
/// line is then 1 + an index into [`Program::inline_locs`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct SourceLoc {
    pub file: u32,
    pub line: u32,
}

impl SourceLoc {
    pub const NONE: Self = Self { file: 0, line: 0 };
    /// The file of inlined locations (the largest whose packed locations
    /// fit in 31 bits, the most Cranelift keeps of a source location).
    pub const INLINED: u32 = 2047;

    /// The location of entry `index` of [`Program::inline_locs`] (`NONE`
    /// when out of range).
    pub fn inlined(index: usize) -> Self {
        if index + 1 >= 1 << 20 {
            return Self::NONE;
        }
        Self {
            file: Self::INLINED,
            line: index as u32 + 1,
        }
    }

    /// The index into [`Program::inline_locs`] of an inlined location.
    pub fn inlined_index(self) -> Option<usize> {
        (self.file == Self::INLINED && self.line != 0).then(|| self.line as usize - 1)
    }

    pub fn is_valid(self) -> bool {
        self.line != 0
    }

    /// Packs `(file, line)` into a single `u32` (`file <= 2047`, `line <
    /// 2^20`), returning `0` when invalid or out of range.
    pub fn pack(self) -> u32 {
        if self.line == 0 || self.file > Self::INLINED || self.line >= (1 << 20) {
            return 0;
        }
        (self.file << 20) | self.line
    }

    /// Unpacks a value produced by [`Self::pack`].
    pub fn unpack(bits: u32) -> Self {
        let line = bits & ((1 << 20) - 1);
        if line == 0 {
            Self::NONE
        } else {
            Self {
                file: bits >> 20,
                line,
            }
        }
    }
}

/// Where an inlined instruction comes from: it runs as part of `func` at
/// `loc`, a body inlined at `call` (a location of the function it was
/// inlined into). Either location may itself be inlined, so an error raised
/// there shows the frames the calls would have had ([`expand_frames`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct InlineLoc {
    pub func: FuncId,
    pub loc: SourceLoc,
    pub call: SourceLoc,
}

/// Calls `frame(func, loc)` for each frame, innermost first, that location
/// `loc` of function `func` stands for: one, or one per inlined call.
pub fn expand_frames(
    inline_locs: &[InlineLoc],
    func: u32,
    loc: SourceLoc,
    frame: &mut impl FnMut(u32, SourceLoc),
) {
    match loc.inlined_index().and_then(|i| inline_locs.get(i)) {
        Some(e) => {
            expand_frames(inline_locs, e.func.0, e.loc, frame);
            expand_frames(inline_locs, func, e.call, frame);
        }
        None => frame(func, loc),
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Block {
    pub insts: Vec<Inst>,
    /// Source locations parallel to `insts` (may be empty if omitted).
    #[serde(default)]
    pub locs: Vec<SourceLoc>,
    pub term: Terminator,
    /// Source location of `term`.
    #[serde(default)]
    pub term_loc: SourceLoc,
    /// Where an exception raised in this block goes: the handler block
    /// and the variable that receives the error object.
    pub handler: Option<(BlockId, Var)>,
}

impl Block {
    pub fn loc_at(&self, i: usize) -> SourceLoc {
        self.locs.get(i).copied().unwrap_or(SourceLoc::NONE)
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Function {
    pub name: String,
    /// The first `params.len()` variables are the parameters.
    pub params: Vec<Var>,
    pub ret: Option<MTy>,
    pub vars: Vec<MTy>,
    /// `blocks[0]` is the entry block.
    pub blocks: Vec<Block>,
    /// For closures: whether each captured slot holds a reference.
    pub captures: Option<Vec<bool>>,
    /// The signature for calls through `any`.
    pub dyn_sig: DynSig,
    /// Declaration source location (fallback for frames without per-instruction
    /// loc).
    #[serde(default)]
    pub source: SourceLoc,
    /// Which variables never hold `null` / `undefined` wherever they are
    /// read (every assignment makes a fresh object or a checked value; see
    /// `insert_null_checks`). Shorter than `vars` when the rest are not
    /// known to be.
    #[serde(default)]
    pub non_null: Vec<bool>,
}

impl Function {
    /// Whether variable `v` is known never to hold `null` / `undefined`.
    pub fn is_non_null(&self, v: Var) -> bool {
        self.non_null.get(v.0 as usize).copied().unwrap_or(false)
    }

    /// Records that variable `v` never holds `null` / `undefined`.
    pub fn set_non_null(&mut self, v: Var) {
        let i = v.0 as usize;
        if self.non_null.len() <= i {
            self.non_null.resize(i + 1, false);
        }
        self.non_null[i] = true;
    }
}

/// An array type of the program.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ArrayType {
    /// The type, for messages (`number[]`).
    pub name: String,
    pub elem: ElemKind,
    /// The check ([`Program::casts`]) of values written to arrays of this
    /// type through sites of another type ([`Inst::ArrayStoreCheck`]);
    /// `None` when there is nothing to check.
    #[serde(default)]
    pub check: Option<u32>,
    /// For a tuple type stored as an array: the checks of its elements by
    /// index (`check` beyond them).
    #[serde(default)]
    pub index_checks: Vec<Option<u32>>,
}

/// Rows of the itable index after those of the classes, before one row per
/// array type ([`Program::array_types`]): strings, and arrays without a type
/// (made by the runtime or the host, see [`Inst::ArrayTag`]) by element
/// representation ([`array_row`]).
pub const BUILTIN_ROWS: u32 = 8;

/// The row of strings among [`BUILTIN_ROWS`].
pub const STR_ROW: u32 = 0;

/// The row among [`BUILTIN_ROWS`] of arrays whose elements have
/// representation tag `prim` ([`ElemKind::prim_tag`]).
pub fn array_row(prim: u8) -> u32 {
    1 + if prim == 255 { 6 } else { prim.min(5) as u32 }
}

/// How objects of `class` implement interface `iface`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ITable {
    /// A class, or `classes.len() + row` for a built-in type: one of the
    /// [`BUILTIN_ROWS`], or `BUILTIN_ROWS + i` for array type `i`.
    pub class: u32,
    pub iface: u32,
    /// Offset and representation of each interface field in the class
    /// ([`ABSENT_FIELD`]: none, the property read and written by name).
    pub fields: Vec<(u32, ElemKind)>,
    pub methods: Vec<FuncId>,
}

/// In [`ITable::fields`]: an optional property the class does not have.
pub const ABSENT_FIELD: u32 = u32::MAX;

/// See [`Inst::FieldGet`].
pub const NO_CLASS: u32 = u32::MAX;

/// An interface as values without an itable for it are used through it
/// (an open interface, see `hir::Iface::open`): its members by name.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct IfaceMeta {
    pub fields: Vec<IfaceFieldMeta>,
    pub methods: Vec<IfaceMethodMeta>,
    pub open: bool,
}

/// A field of an [`IfaceMeta`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct IfaceFieldMeta {
    pub name: String,
    /// How a property read by name becomes the field's type.
    pub cast: DynParam,
    /// How a value of the field's type becomes `any` (to be written).
    pub boxed: DynRet,
    /// For a function-typed field: the classes whose objects hold its
    /// values (see `hir::Iface::field_classes`).
    pub classes: Option<Vec<u32>>,
    /// The function making a value from an object of another class one of
    /// the field's type (see `hir::Iface::field_adapters`).
    pub adapter: Option<u32>,
}

/// A method of an [`IfaceMeta`]; `get#x` / `set#x` read and write
/// property `x`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct IfaceMethodMeta {
    pub name: String,
    /// For a getter of a function type: the classes whose objects hold
    /// its values (see `hir::Iface::getter_classes`).
    pub classes: Option<Vec<u32>>,
    /// The same as [`IfaceFieldMeta::adapter`], for a getter.
    pub adapter: Option<u32>,
    /// How each argument (without `this`) becomes `any`.
    pub params: Vec<DynRet>,
    /// The last argument is the array of a rest parameter's arguments.
    pub rest: bool,
    /// How the result becomes the return type (`None`: `void`).
    pub ret: Option<DynParam>,
}

/// The memory layout and dispatch table of a class.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClassLayout {
    pub name: String,
    pub kind: ClassKind,
    pub parent: Option<u32>,
    /// Object size in bytes, header included.
    pub size: u32,
    /// Byte offset and representation of each field (in `hir::Class`
    /// order).
    pub fields: Vec<(u32, ElemKind)>,
    /// Offsets of reference fields (for the collector).
    pub ptr_offsets: Vec<u32>,
    /// Field names (in `fields` order), for dynamic access.
    pub field_names: Vec<String>,
    /// How `any` values are stored in each field.
    pub field_casts: Vec<DynParam>,
    /// By field, whether code assigns it other than in making the object
    /// (its literal, `this` in its constructor).
    pub assigned: Vec<bool>,
    /// Method names and their vtable slots, for dynamic calls.
    pub methods: Vec<(String, u32)>,
    pub vtable: Vec<FuncId>,
}

/// Whether a class field holds what the compiler put there when the object
/// was made: the function of a method or an accessor of an object literal,
/// a variable captured by a local class. No code names it.
pub fn is_method_field(name: &str) -> bool {
    name.ends_with("#fn") || name.ends_with("#cap")
}

/// By class, the classes whose objects are instances of it, in order: it,
/// its subclasses, and for a generic class (`C`, as `instanceof C` names it)
/// its instances (`C<number>`) and theirs.
pub fn instances(classes: &[ClassLayout]) -> Vec<Vec<u32>> {
    let generic: std::collections::HashMap<&str, u32> = classes
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.name.contains('<'))
        .map(|(i, c)| (c.name.as_str(), i as u32))
        .collect();
    let mut out = vec![Vec::new(); classes.len()];
    for k in 0..classes.len() as u32 {
        let mut next = Some(k);
        while let Some(c) = next {
            let class = &classes[c as usize];
            let base = class.name.split_once('<').map(|(base, _)| base);
            for of in [Some(c), base.and_then(|b| generic.get(b).copied())] {
                let list: Option<&mut Vec<u32>> = of.map(|of| &mut out[of as usize]);
                if let Some(list) = list.filter(|l| l.last() != Some(&k)) {
                    list.push(k);
                }
            }
            next = class.parent;
        }
    }
    out
}

impl ClassLayout {
    /// The non-zero 8-byte words (byte offset, value) of a new object:
    /// its fields start as `undefined`, which is not 0 in a `number` or
    /// `boolean` field (`tsl_runtime::UNDEFINED_F64`, `UNDEFINED_BOOL`).
    pub fn initial_words(&self) -> Vec<(u32, u64)> {
        let mut words: Vec<(u32, u64)> = Vec::new();
        for &(off, elem) in &self.fields {
            let (at, bits) = match elem {
                ElemKind::F64 => (off, UNDEFINED_F64_BITS),
                ElemKind::Bool => (off & !7, 2u64 << ((off & 7) * 8)),
                _ => continue,
            };
            match words.iter_mut().find(|(o, _)| *o == at) {
                Some((_, w)) => *w |= bits,
                None => words.push((at, bits)),
            }
        }
        words.sort_unstable();
        words
    }
}

/// `undefined` in a `number` slot (`tsl_runtime::UNDEFINED_F64`).
pub const UNDEFINED_F64_BITS: u64 = 0x7FF0_0000_0000_0001;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HostSig {
    pub name: String,
    pub params: Vec<MTy>,
    pub ret: Option<MTy>,
}

/// The built-in error classes and the byte offsets of their fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ErrorInfo {
    pub error: u32,
    pub type_error: u32,
    pub range_error: u32,
    /// For errors named `SyntaxError` (`JSON.parse`).
    pub syntax_error: u32,
    pub name_offset: u32,
    pub message_offset: u32,
    pub stack_offset: u32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Program {
    pub funcs: Vec<Function>,
    pub errors: Option<ErrorInfo>,
    pub classes: Vec<ClassLayout>,
    pub n_ifaces: u32,
    pub itables: Vec<ITable>,
    /// By interface (see [`IfaceMeta`]).
    #[serde(default)]
    pub ifaces: Vec<IfaceMeta>,
    /// The array types of the program (each array knows its type, see
    /// [`Inst::ArrayNew`]).
    #[serde(default)]
    pub array_types: Vec<ArrayType>,
    pub globals: Vec<MTy>,
    pub strings: Vec<String>,
    pub init: FuncId,
    pub hosts: Vec<HostSig>,
    /// Targets of `CheckedCast`.
    pub casts: Vec<CastTarget>,
    /// Static types described for the runtime library (see
    /// [`TypeDesc`]).
    pub types: Vec<TypeDesc>,
    /// Number of inline cache sites (`DynGet`).
    pub n_ics: u32,
    /// Key lists of dictionary literals (`DictNew`).
    pub key_lists: Vec<Vec<StrId>>,
    /// Source file names indexed by [`SourceLoc::file`].
    #[serde(default)]
    pub source_files: Vec<String>,
    /// The origins of inlined locations ([`SourceLoc::inlined`]).
    #[serde(default)]
    pub inline_locs: Vec<InlineLoc>,
}

/// Fingerprint of the MIR definitions (with those of `tsl_hir` they use),
/// stored by precompiled binaries: changes whenever this file does.
pub const SCHEMA_HASH: u64 = fnv1a(
    include_str!("lib.rs"),
    fnv1a(include_str!("packed.rs"), tsl_hir::SCHEMA_HASH),
);

pub use tsl_hir::fnv1a;
