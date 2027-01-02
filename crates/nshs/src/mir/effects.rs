//! What instructions may do besides defining their result: the one
//! classification the passes (inlining, loop-invariant code motion) and
//! the backends (JIT leaf functions, GC roots) rely on.
//!
//! The match is exhaustive: a new instruction must be classified here.

use crate::mir::{BinOp, Function, Inst, Intrinsic, MTy, TypeTest, Var};

/// The effects of an instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Effects {
    /// It may run code of the program or of the host (which may do
    /// anything, including writing any field or variable).
    pub calls: bool,
    /// It may throw (out of range, `null`, a failed check, or memory
    /// exhausted while allocating).
    pub may_fail: bool,
    /// The collector may run while it executes: it allocates, or its
    /// runtime implementation may (conservatively). Raising an error is
    /// not counted (see `may_fail`).
    pub allocates: bool,
    /// It writes object fields other than through `FieldSet` (through an
    /// itable), so field reads cannot be assumed unchanged.
    pub writes_fields: bool,
}

const NONE: Effects = Effects {
    calls: false,
    may_fail: false,
    allocates: false,
    writes_fields: false,
};
/// Calls code.
const CALL: Effects = Effects {
    calls: true,
    may_fail: true,
    allocates: true,
    writes_fields: true,
};
/// May fail and allocate (most runtime operations).
const RUNTIME: Effects = Effects {
    calls: false,
    may_fail: true,
    allocates: true,
    writes_fields: false,
};
/// May fail; never allocates.
const CHECK: Effects = Effects {
    calls: false,
    may_fail: true,
    allocates: false,
    writes_fields: false,
};

impl Inst {
    /// The effects of this instruction in function `f` (for the types of
    /// its variables).
    pub fn effects(&self, f: &Function) -> Effects {
        self.effects_by(|v| f.vars[v.0 as usize].is_ref())
    }

    /// The array and the index of an array access that, once it is done,
    /// proves that the index is one of the array. (A checked read out of
    /// range only does when it throws; a checked write past the end appends.)
    pub fn valid_index(&self) -> Option<(Var, Var)> {
        match *self {
            Inst::ArrayGet {
                array,
                index,
                elem,
                checked,
                ..
            } if !checked || !elem.holds_undefined() => Some((array, index)),
            Inst::ArraySet { array, index, .. } => Some((array, index)),
            _ => None,
        }
    }

    /// Whether this instruction may run code of the program or the host.
    pub fn may_call(&self) -> bool {
        self.effects_by(|_| true).calls
    }

    /// The effects, given which variables hold references.
    pub(crate) fn effects_by(&self, is_ref: impl Fn(Var) -> bool) -> Effects {
        match self {
            Inst::Const { .. }
            | Inst::Copy { .. }
            | Inst::Unary { .. }
            | Inst::Math { .. }
            | Inst::Compare { .. }
            | Inst::GlobalGet { .. }
            | Inst::GlobalSet { .. }
            | Inst::StrLen { .. }
            | Inst::StrCodeUnit { .. }
            | Inst::ToIndex { .. }
            | Inst::ArrayTag { .. }
            | Inst::ArrayLen { .. }
            | Inst::FieldSet { .. }
            | Inst::FieldsInit { .. }
            | Inst::FieldsCopy { .. }
            | Inst::BoxGet { .. }
            | Inst::BoxSet { .. }
            | Inst::CaptureGet { .. }
            | Inst::CaptureSet { .. } => NONE,
            // Integer division by zero.
            Inst::Binary { op, ty, .. } => {
                if matches!(op, BinOp::Div | BinOp::Rem) && !matches!(ty, MTy::F64 | MTy::F32) {
                    CHECK
                } else {
                    NONE
                }
            }
            // Boxing or formatting a value allocates.
            Inst::Convert { dst, .. } => {
                if is_ref(*dst) {
                    RUNTIME
                } else {
                    NONE
                }
            }
            Inst::FieldGet { .. } => NONE,
            Inst::ArrayGet { checked, .. } => {
                if *checked {
                    CHECK
                } else {
                    NONE
                }
            }
            // (Checking a value against a union may box it.)
            Inst::ArrayStoreCheck { .. } => RUNTIME,
            // A checked write may append (and grow the array).
            Inst::ArraySet { checked, .. } => {
                if *checked {
                    RUNTIME
                } else {
                    NONE
                }
            }
            Inst::TypeTest { test, .. } => match test {
                TypeTest::Null | TypeTest::Undefined | TypeTest::Nullish | TypeTest::RefElems => {
                    NONE
                }
                // (Through a runtime helper.)
                _ => Effects {
                    allocates: true,
                    ..NONE
                },
            },
            Inst::CheckNonNull { .. } => CHECK,
            Inst::Intrinsic { op, .. } => intrinsic_effects(*op),
            Inst::Concat { .. }
            | Inst::StrIndex { .. }
            | Inst::StrCodePointStr { .. }
            | Inst::StrCharLen { .. }
            | Inst::ArrayNew { .. }
            | Inst::ArrayPush { .. }
            | Inst::ArrayPop { .. }
            | Inst::NewObject { .. }
            | Inst::InstanceOf { .. }
            | Inst::IfaceGet { open: false, .. }
            | Inst::BoxNew { .. }
            | Inst::NewClosure { .. }
            | Inst::BoxPrim { .. }
            | Inst::UnboxPrim { .. }
            | Inst::TypeOf { .. }
            | Inst::ValueEq { .. }
            | Inst::CheckedCast { .. }
            | Inst::DictNew { .. }
            | Inst::DictGet { .. }
            | Inst::DictSet { .. }
            | Inst::DictDelete { .. }
            | Inst::DictHas { .. }
            | Inst::DictKeys { .. } => RUNTIME,
            Inst::IfaceSet { open: false, .. } => Effects {
                writes_fields: true,
                ..RUNTIME
            },
            // (An object without the itable: by name, through accessors.)
            Inst::IfaceGet { open: true, .. } | Inst::IfaceSet { open: true, .. } => CALL,
            Inst::Call { .. }
            | Inst::CallHost { .. }
            | Inst::CallVirtual { .. }
            | Inst::CallIface { .. }
            | Inst::CallClosure { .. }
            | Inst::DynGet { .. }
            | Inst::DynCall { .. }
            | Inst::DynIndex { .. } => CALL,
        }
    }
}

/// The effects of a runtime library function.
pub fn intrinsic_effects(op: Intrinsic) -> Effects {
    use Intrinsic as I;
    match op {
        // (Native code does not expect the collector to run in these.)
        I::HashStr
        | I::HashNum
        | I::HashRef
        | I::HashValue
        | I::FnLength
        | I::ParseInt
        | I::ArrayExtra
        | I::ArraySetExtra
        | I::OwnWritten => NONE,
        // Byte memory: a range outside the bytes is a `RangeError`.
        I::BytesGetI8
        | I::BytesGetU8
        | I::BytesGetI16
        | I::BytesGetU16
        | I::BytesGetI32
        | I::BytesGetU32
        | I::BytesGetF32
        | I::BytesGetF64
        | I::BytesGetI64
        | I::BytesSet8
        | I::BytesSet16
        | I::BytesSet32
        | I::BytesSetF32
        | I::BytesSetF64
        | I::BytesSetI64
        | I::BytesElemIndex
        | I::BytesElemSlot
        | I::BytesCopy
        | I::BytesRepeat => CHECK,
        // (It reads the object's list of properties and fields.)
        I::AnyOwnAre => RUNTIME,
        // Converting to text or from JSON may call `toString` / `toJSON`.
        I::JsonStringify
        | I::Inspect
        | I::AnyKeys
        | I::AnySymbols
        | I::AnyNames
        | I::AnyBlank
        | I::AnyHas
        | I::AnyHasOwn
        | I::AnyDefine
        | I::AnyAccessor
        | I::AnyAttributes
        | I::AnyDelete
        | I::AnyArrange
        | I::AnyArrangeAs
        | I::AnySpread
        | I::FnBound
        | I::ClassNames
        | I::ClassMethods
        | I::ReflectDeepEqual => CALL,
        _ => RUNTIME,
    }
}
