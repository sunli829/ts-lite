//! The variables instructions and terminators write and read.
//!
//! One list of each, for reading them and for renaming them.

use crate::{Inst, NullKey, Terminator, Var};

/// The variable `$inst` writes, as `Option<&Var>` or `Option<&mut Var>`
/// (`$as_ref`: `as_ref` or `as_mut`).
macro_rules! def {
    ($inst:expr, $as_ref:ident) => {{
        use Inst::*;
        match $inst {
            Const { dst, .. }
            | Copy { dst, .. }
            | Unary { dst, .. }
            | Math { dst, .. }
            | Binary { dst, .. }
            | Compare { dst, .. }
            | Convert { dst, .. }
            | Concat { dst, .. }
            | GlobalGet { dst, .. }
            | StrLen { dst, .. }
            | StrIndex { dst, .. }
            | StrCodeUnit { dst, .. }
            | StrCodePointStr { dst, .. }
            | StrCharLen { dst, .. }
            | ToIndex { dst, .. }
            | ArrayNew { dst, .. }
            | ArrayLen { dst, .. }
            | ArrayGet { dst, .. }
            | ArrayPop { dst, .. }
            | NewObject { dst, .. }
            | FieldGet { dst, .. }
            | InstanceOf { dst, .. }
            | IfaceGet { dst, .. }
            | BoxNew { dst, .. }
            | BoxGet { dst, .. }
            | CaptureGet { dst, .. }
            | NewClosure { dst, .. }
            | BoxPrim { dst, .. }
            | UnboxPrim { dst, .. }
            | TypeTest { dst, .. }
            | TypeOf { dst, .. }
            | ValueEq { dst, .. }
            | CheckedCast { dst, .. }
            | DynGet { dst, .. }
            | DictNew { dst, .. }
            | DictGet { dst, .. }
            | DictDelete { dst, .. }
            | DictHas { dst, .. }
            | DictKeys { dst, .. }
            | DynCall { dst, .. }
            | DynIndex { dst, .. } => Some(dst),
            Call { dst, .. }
            | CallHost { dst, .. }
            | Intrinsic { dst, .. }
            | ArrayPush { dst, .. }
            | CallVirtual { dst, .. }
            | CallIface { dst, .. }
            | CallClosure { dst, .. } => dst.$as_ref(),
            GlobalSet { .. }
            | ArraySet { .. }
            | FieldSet { .. }
            | IfaceSet { .. }
            | BoxSet { .. }
            | CaptureSet { .. }
            | CheckNonNull { .. }
            | ArrayTag { .. }
            | ArrayStoreCheck { .. }
            | DictSet { .. } => None,
        }
    }};
}

/// Calls `$f` with each variable `$inst` reads, as `&Var` or `&mut Var`
/// (`$iter`: `iter` or `iter_mut`).
macro_rules! uses {
    ($inst:expr, $f:ident, $iter:ident) => {{
        use Inst::*;
        match $inst {
            Const { .. } | GlobalGet { .. } | NewObject { .. } | BoxNew { .. } => {}
            Math { a, b, .. } => {
                $f(a);
                $f(b);
            }
            Intrinsic { args, .. } => args.$iter().for_each(&mut $f),
            Copy { src, .. }
            | Unary { src, .. }
            | Convert { src, .. }
            | GlobalSet { src, .. }
            | ToIndex { src, .. }
            | BoxPrim { src, .. }
            | UnboxPrim { src, .. }
            | TypeTest { src, .. }
            | TypeOf { src, .. }
            | ArrayTag { array: src, .. }
            | CheckedCast { src, .. } => $f(src),
            CheckNonNull { src, key, .. } => {
                $f(src);
                if let NullKey::Index(i) = key {
                    $f(i);
                }
            }
            Binary { lhs, rhs, .. } | Compare { lhs, rhs, .. } | ValueEq { lhs, rhs, .. } => {
                $f(lhs);
                $f(rhs);
            }
            Concat { parts: vs, .. }
            | Call { args: vs, .. }
            | CallHost { args: vs, .. }
            | ArrayNew { items: vs, .. }
            | CallVirtual { args: vs, .. }
            | CallIface { args: vs, .. }
            | NewClosure { captures: vs, .. }
            | CallClosure { args: vs, .. }
            | DictNew { values: vs, .. } => vs.$iter().for_each(&mut $f),
            StrLen { string, .. } => $f(string),
            StrIndex { string, index, .. }
            | StrCodeUnit { string, index, .. }
            | StrCodePointStr { string, index, .. }
            | StrCharLen { string, index, .. } => {
                $f(string);
                $f(index);
            }
            ArrayLen { array, .. } | ArrayPop { array, .. } => $f(array),
            ArrayGet { array, index, .. } => {
                $f(array);
                $f(index);
            }
            ArraySet {
                array,
                index,
                value,
                ..
            }
            | ArrayStoreCheck {
                array,
                index,
                value,
                ..
            } => {
                $f(array);
                $f(index);
                $f(value);
            }
            ArrayPush { array, value, .. } => {
                $f(array);
                $f(value);
            }
            FieldGet { object, .. }
            | InstanceOf { object, .. }
            | IfaceGet { object, .. }
            | DynGet { object, .. } => $f(object),
            FieldSet { object, value, .. } | IfaceSet { object, value, .. } => {
                $f(object);
                $f(value);
            }
            BoxGet { boxed, .. } => $f(boxed),
            BoxSet { boxed, value } => {
                $f(boxed);
                $f(value);
            }
            CaptureGet { env, .. } => $f(env),
            CaptureSet { env, value, .. } => {
                $f(env);
                $f(value);
            }
            DictGet { dict, key, .. }
            | DictDelete { dict, key, .. }
            | DictHas { dict, key, .. } => {
                $f(dict);
                $f(key);
            }
            DictSet { dict, key, value } => {
                $f(dict);
                $f(key);
                $f(value);
            }
            DictKeys { dict, .. } => $f(dict),
            DynCall { callee, args, .. } => {
                $f(callee);
                args.$iter().for_each(&mut $f);
            }
            DynIndex { object, index, .. } => {
                $f(object);
                $f(index);
            }
        }
    }};
}

/// As `uses!`, for a terminator.
macro_rules! terminator_uses {
    ($terminator:expr, $f:ident) => {
        match $terminator {
            Terminator::Branch { cond, .. } => $f(cond),
            Terminator::Return(Some(v)) | Terminator::Throw(v) => $f(v),
            Terminator::Jump(_) | Terminator::Return(None) | Terminator::Unreachable => {}
        }
    };
}

impl Inst {
    /// The variable this instruction writes, if any.
    pub fn def(&self) -> Option<Var> {
        def!(self, as_ref).copied()
    }

    /// The variable this instruction writes, if any, for renaming it.
    pub fn def_mut(&mut self) -> Option<&mut Var> {
        def!(self, as_mut)
    }

    /// Calls `f` with each variable this instruction reads.
    pub fn uses(&self, mut f: impl FnMut(Var)) {
        let mut f = |v: &Var| f(*v);
        uses!(self, f, iter);
    }

    /// Calls `f` with each variable this instruction reads, for renaming it.
    pub fn uses_mut(&mut self, mut f: impl FnMut(&mut Var)) {
        uses!(self, f, iter_mut);
    }
}

impl Terminator {
    /// Calls `f` with each variable the terminator reads.
    pub fn uses(&self, mut f: impl FnMut(Var)) {
        let mut f = |v: &Var| f(*v);
        terminator_uses!(self, f);
    }

    /// Calls `f` with each variable the terminator reads, for renaming it.
    pub fn uses_mut(&mut self, mut f: impl FnMut(&mut Var)) {
        terminator_uses!(self, f);
    }

    /// The blocks control may continue in.
    pub fn successors(&self) -> impl Iterator<Item = usize> + use<> {
        let (a, b) = match self {
            Terminator::Jump(b) => (Some(b.0 as usize), None),
            Terminator::Branch { then, else_, .. } => {
                (Some(then.0 as usize), Some(else_.0 as usize))
            }
            _ => (None, None),
        };
        a.into_iter().chain(b)
    }
}
