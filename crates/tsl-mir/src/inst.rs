//! Instructions.

use tsl_hir::{Intrinsic, MathOp};

use super::types::{BlockId, Const, ElemKind, FuncId, MTy, PrimKind, StrId, TypeTest, Var};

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
