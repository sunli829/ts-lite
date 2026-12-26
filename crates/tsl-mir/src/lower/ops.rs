//! Operators, constants and conversions.

use tsl_hir as hir;
use tsl_hir::{ExprKind, Place, Ty};

use super::{layout::mty, FnBuilder};
use crate::*;

/// A string operand of a concatenation: a number or boolean converted to a
/// string is passed unconverted ([`Inst::Concat`] formats it).
pub(super) fn concat_operand(e: &hir::Expr) -> &hir::Expr {
    match &e.kind {
        ExprKind::Convert(inner) if inner.ty.is_numeric() || inner.ty.repr() == Ty::Bool => inner,
        _ => e,
    }
}

/// Whether evaluating `e` may assign an (unboxed) local variable, so that an
/// earlier operand reading one must be copied first (see `operands`).
/// Conservative: calls, assignments and the like count.
pub(super) fn may_assign_local(e: &hir::Expr) -> bool {
    match &e.kind {
        ExprKind::Const(_)
        | ExprKind::Load(
            Place::Local(_)
            | Place::Global(_)
            | Place::Capture(_)
            | Place::CaptureSlot(_)
            | Place::CaptureBox(_)
            | Place::CaptureCell(_),
        )
        | ExprKind::BoxOf(_)
        | ExprKind::CaptureBoxOf(_)
        | ExprKind::CaptureCellOf(_)
        | ExprKind::NewCell(_) => false,
        ExprKind::CellLet { .. } => true,
        ExprKind::Closure { captures, .. } => captures.iter().any(may_assign_local),
        ExprKind::CheckedCast(_) => true,
        ExprKind::DictNew(_)
        | ExprKind::DictGet { .. }
        | ExprKind::DictSet { .. }
        | ExprKind::DictDelete { .. }
        | ExprKind::DictHas { .. }
        | ExprKind::DictKeys(_) => true,
        ExprKind::BoxValue(e)
        | ExprKind::UnboxValue(e)
        | ExprKind::TypeOf(e)
        | ExprKind::TypeTest { expr: e, .. } => may_assign_local(e),
        ExprKind::ValueEq { lhs, rhs, .. } => may_assign_local(lhs) || may_assign_local(rhs),
        ExprKind::Deref { expr, .. } => may_assign_local(expr),
        ExprKind::NonNull(_) | ExprKind::Seq { .. } => true,
        ExprKind::CallClosure { .. } => true,
        ExprKind::Load(Place::Elem { array, index }) => {
            may_assign_local(array) || may_assign_local(index)
        }
        ExprKind::Load(Place::Field { object, .. } | Place::IfaceField { object, .. }) => {
            may_assign_local(object)
        }
        ExprKind::CallIface { .. } => true,
        ExprKind::ObjectLit { fields, .. } => fields.iter().any(|(_, e)| may_assign_local(e)),
        ExprKind::New { .. } | ExprKind::CallVirtual { .. } => true,
        ExprKind::InstanceOf { expr, .. } => may_assign_local(expr),
        ExprKind::Assign { .. }
        | ExprKind::CompoundAssign { .. }
        | ExprKind::Update { .. }
        | ExprKind::Call { .. }
        | ExprKind::CallHost { .. }
        | ExprKind::ArrayPush { .. }
        | ExprKind::ArrayPop(_) => true,
        ExprKind::ArrayLit(items) => items.iter().any(may_assign_local),
        ExprKind::ArrayLen(a) => may_assign_local(a),
        ExprKind::StrCodePointStr { string, index } | ExprKind::StrCharLen { string, index } => {
            may_assign_local(string) || may_assign_local(index)
        }
        ExprKind::Binary { lhs, rhs, .. }
        | ExprKind::Compare { lhs, rhs, .. }
        | ExprKind::Logical { lhs, rhs, .. } => may_assign_local(lhs) || may_assign_local(rhs),
        ExprKind::Math { op, args } => {
            *op == hir::MathOp::Random || args.iter().any(may_assign_local)
        }
        ExprKind::Intrinsic { .. } | ExprKind::InstPrim { .. } => true,
        ExprKind::Unary { expr, .. } | ExprKind::Convert(expr) | ExprKind::StrLen(expr) => {
            may_assign_local(expr)
        }
        ExprKind::StrIndex { string, index } => may_assign_local(string) || may_assign_local(index),
        ExprKind::Await { .. } | ExprKind::Yield { .. } => {
            unreachable!("`await` / `yield` are rewritten by the checker")
        }
        ExprKind::Concat(parts) => parts.iter().any(may_assign_local),
        ExprKind::Cond { cond, then, else_ } => {
            may_assign_local(cond) || may_assign_local(then) || may_assign_local(else_)
        }
    }
}

/// The string a constant expression (converted to a union or not) is.
fn const_str(e: &hir::Expr) -> Option<&str> {
    match &e.kind {
        hir::ExprKind::Const(hir::Const::Str(s)) => Some(s),
        hir::ExprKind::Seq { stmts, value } if stmts.is_empty() => const_str(value),
        _ => None,
    }
}

impl<'a> FnBuilder<'a> {
    pub(super) fn konst(&mut self, value: Const, ty: MTy) -> Var {
        let dst = self.new_var(ty);
        self.emit(Inst::Const { dst, value });
        dst
    }

    /// `undefined` in the representation of `ty` (0 for the integer
    /// types, which cannot hold it).
    pub(super) fn missing(&mut self, ty: MTy) -> Var {
        let undefined = self.konst(Const::Undefined, MTy::Ref);
        if ty.is_ref() {
            return undefined;
        }
        let dst = self.new_var(ty);
        self.emit(Inst::UnboxPrim {
            dst,
            src: undefined,
        });
        dst
    }

    /// Lowers operands left to right. A variable read is copied when a
    /// later operand has side effects that could change it.
    pub(super) fn operands(&mut self, exprs: &[&hir::Expr]) -> Vec<Var> {
        let mut out = Vec::with_capacity(exprs.len());
        for (i, e) in exprs.iter().enumerate() {
            let v = match self.expr(e) {
                Some(v) => v,
                // A `never` operand (a call that does not return): the rest
                // is unreachable; the operand is a placeholder, as for a
                // `never` local.
                None if e.ty == Ty::Never => {
                    self.terminate(Terminator::Unreachable);
                    self.after_jump();
                    self.konst(Const::I32(0), MTy::I32)
                }
                None => panic!("operand value"),
            };
            let reads_local = matches!(e.kind, ExprKind::Load(Place::Local(_)));
            if reads_local && exprs[i + 1..].iter().any(|x| may_assign_local(x)) {
                let copy = self.new_var(self.vars[v.0 as usize]);
                self.emit(Inst::Copy { dst: copy, src: v });
                out.push(copy);
            } else {
                out.push(v);
            }
        }
        out
    }

    pub(super) fn str_len(&mut self, s: &hir::Expr) -> Var {
        let string = self.expr(s).expect("string value");
        self.deref_named(string, NullOp::Read, "length");
        let dst = self.new_var(MTy::I32);
        self.emit(Inst::StrLen { dst, string });
        dst
    }

    /// A host function bound to a dedicated instruction (`InstPrim`).
    pub(super) fn inst_prim(&mut self, op: hir::InstPrim, args: &[hir::Expr]) -> Var {
        let refs: Vec<&hir::Expr> = args.iter().collect();
        match op {
            hir::InstPrim::StrCodeUnit => {
                let vs = self.operands(&refs);
                let dst = self.new_var(MTy::F64);
                self.emit(Inst::StrCodeUnit {
                    dst,
                    string: vs[0],
                    index: vs[1],
                });
                dst
            }
            // Reflection on `unknown` values: the runtime's type-directed
            // lookups.
            hir::InstPrim::ReflectGet => {
                let vs = self.operands(&refs);
                let dst = self.new_var(MTy::Ref);
                self.emit(Inst::DynIndex {
                    dst,
                    object: vs[0],
                    index: vs[1],
                });
                dst
            }
            hir::InstPrim::ReflectLength => {
                let object = self.expr(&args[0]).expect("reflected value");
                let name = self.tables.intern("length");
                let dst = self.new_var(MTy::Ref);
                let ic = self.tables.n_ics;
                self.tables.n_ics += 1;
                self.emit(Inst::DynGet {
                    dst,
                    object,
                    name,
                    ic,
                });
                dst
            }
            // (A constant property name; of an array, an index may be written
            // as a string.)
            hir::InstPrim::ReflectProp
                if const_str(&args[1])
                    .is_some_and(|k| !k.starts_with(|c: char| c.is_ascii_digit())) =>
            {
                let object = self.expr(&args[0]).expect("read value");
                let name = const_str(&args[1]).expect("a constant name");
                let name = self.tables.intern(name);
                let dst = self.new_var(MTy::Ref);
                let ic = self.tables.n_ics;
                self.tables.n_ics += 1;
                self.emit(Inst::DynGet {
                    dst,
                    object,
                    name,
                    ic,
                });
                dst
            }
            hir::InstPrim::ReflectApply
            | hir::InstPrim::ReflectCall
            | hir::InstPrim::ReflectProp
            | hir::InstPrim::ReflectSet => {
                let vs = self.operands(&refs);
                // `ReflectCall(o, name, args...)` calls method `name` of `o`;
                // `ReflectProp(o, key)` may call a getter, `ReflectSet(o,
                // key, value)` a setter.
                let name = match op {
                    hir::InstPrim::ReflectCall => Some(self.tables.intern(crate::DYN_METHOD_NAME)),
                    hir::InstPrim::ReflectProp => Some(self.tables.intern(crate::DYN_GET_NAME)),
                    hir::InstPrim::ReflectSet => Some(self.tables.intern(crate::DYN_SET_NAME)),
                    _ => None,
                };
                let dst = self.new_var(MTy::Ref);
                self.emit(Inst::DynCall {
                    dst,
                    callee: vs[0],
                    name,
                    args: vs[1..].to_vec(),
                });
                dst
            }
        }
    }

    pub(super) fn binary(&mut self, op: hir::BinOp, ty: Ty, lhs: Var, rhs: Var) -> Var {
        let op = match op {
            hir::BinOp::Add => BinOp::Add,
            hir::BinOp::Sub => BinOp::Sub,
            hir::BinOp::Mul => BinOp::Mul,
            hir::BinOp::Div => BinOp::Div,
            hir::BinOp::Rem => BinOp::Rem,
            hir::BinOp::Pow => BinOp::Pow,
            hir::BinOp::Shl => BinOp::Shl,
            hir::BinOp::Shr => BinOp::Shr,
            hir::BinOp::UShr => BinOp::UShr,
            hir::BinOp::BitAnd => BinOp::And,
            hir::BinOp::BitOr => BinOp::Or,
            hir::BinOp::BitXor => BinOp::Xor,
        };
        let bitwise = matches!(
            op,
            BinOp::Shl | BinOp::Shr | BinOp::UShr | BinOp::And | BinOp::Or | BinOp::Xor
        );
        let ty = ty.repr();
        if ty == Ty::F64 && bitwise {
            // JavaScript semantics: operate on the 32-bit integer values.
            let a = self.conv(ConvOp::F64ToI32, MTy::I32, lhs);
            let b = self.conv(ConvOp::F64ToI32, MTy::I32, rhs);
            let r = self.new_var(MTy::I32);
            self.emit(Inst::Binary {
                dst: r,
                op,
                ty: MTy::I32,
                lhs: a,
                rhs: b,
            });
            let back = if op == BinOp::UShr {
                ConvOp::U32ToF64
            } else {
                ConvOp::I32ToF64
            };
            return self.conv(back, MTy::F64, r);
        }
        let m = mty(ty).expect("numeric");
        let dst = self.new_var(m);
        self.emit(Inst::Binary {
            dst,
            op,
            ty: m,
            lhs,
            rhs,
        });
        if ty == Ty::U8 {
            return self.conv(ConvOp::WrapU8, MTy::I32, dst);
        }
        dst
    }

    pub(super) fn unary(&mut self, op: hir::UnOp, ty: Ty, v: Var) -> Var {
        let ty = ty.repr();
        if ty == Ty::F64 && op == hir::UnOp::BitNot {
            let i = self.conv(ConvOp::F64ToI32, MTy::I32, v);
            let r = self.new_var(MTy::I32);
            self.emit(Inst::Unary {
                dst: r,
                op: UnOp::BitNot,
                ty: MTy::I32,
                src: i,
            });
            return self.conv(ConvOp::I32ToF64, MTy::F64, r);
        }
        let m = mty(ty).expect("value");
        let dst = self.new_var(m);
        self.emit(Inst::Unary {
            dst,
            op: match op {
                hir::UnOp::Neg => UnOp::Neg,
                hir::UnOp::Not => UnOp::Not,
                hir::UnOp::BitNot => UnOp::BitNot,
            },
            ty: m,
            src: v,
        });
        if ty == Ty::U8 {
            return self.conv(ConvOp::WrapU8, MTy::I32, dst);
        }
        dst
    }

    fn conv(&mut self, op: ConvOp, ty: MTy, src: Var) -> Var {
        let dst = self.new_var(ty);
        self.emit(Inst::Convert { dst, op, src });
        dst
    }

    /// Converts between HIR types (see `hir::ExprKind::Convert`).
    pub(super) fn convert(&mut self, from: Ty, to: Ty, v: Var) -> Var {
        use ConvOp::*;
        let steps: &[(ConvOp, MTy)] = match (from.repr(), to.repr()) {
            (a, b) if a == b => return v,
            // A string or an array as an interface value: the same
            // reference.
            (a, b) if (a == Ty::Str || a.elem().is_some()) && b.is_structural() => return v,
            (Ty::U8, Ty::I32) => return v,
            (Ty::U8 | Ty::I32, Ty::I64) => &[(I32ToI64, MTy::I64)],
            (Ty::U8 | Ty::I32, Ty::F64) => &[(I32ToF64, MTy::F64)],
            (Ty::U8 | Ty::I32, Ty::F32) => &[(I32ToF32, MTy::F32)],
            (Ty::I32, Ty::U8) => &[(WrapU8, MTy::I32)],
            (Ty::I64, Ty::I32) => &[(I64ToI32, MTy::I32)],
            (Ty::I64, Ty::U8) => &[(I64ToI32, MTy::I32), (WrapU8, MTy::I32)],
            (Ty::I64, Ty::F64) => &[(I64ToF64, MTy::F64)],
            (Ty::I64, Ty::F32) => &[(I64ToF32, MTy::F32)],
            (Ty::F64, Ty::I32) => &[(F64ToI32, MTy::I32)],
            (Ty::F64, Ty::U8) => &[(F64ToI32, MTy::I32), (WrapU8, MTy::I32)],
            (Ty::F64, Ty::I64) => &[(F64ToI64, MTy::I64)],
            (Ty::F64, Ty::F32) => &[(F64ToF32, MTy::F32)],
            (Ty::F32, Ty::F64) => &[(F32ToF64, MTy::F64)],
            (Ty::F32, Ty::I32) => &[(F32ToI32, MTy::I32)],
            (Ty::F32, Ty::U8) => &[(F32ToI32, MTy::I32), (WrapU8, MTy::I32)],
            (Ty::F32, Ty::I64) => &[(F32ToI64, MTy::I64)],
            (Ty::Bool, Ty::F64) => &[(BoolToI32, MTy::I32), (I32ToF64, MTy::F64)],
            (Ty::Str, Ty::F64) => &[(StrToF64, MTy::F64)],
            (Ty::U8 | Ty::I32, Ty::Bool) => &[(I32ToBool, MTy::Bool)],
            (Ty::I64, Ty::Bool) => &[(I64ToBool, MTy::Bool)],
            (Ty::F32, Ty::Bool) => &[(F32ToBool, MTy::Bool)],
            (Ty::F64, Ty::Bool) => &[(F64ToBool, MTy::Bool)],
            (Ty::Str, Ty::Bool) => &[(StrToBool, MTy::Bool)],
            (u, Ty::Bool) if u.is_union() || u.is_dynamic() => &[(UnionToBool, MTy::Bool)],
            (u, Ty::Str) if u.is_union() || u.is_nullish() || u.is_dynamic() => {
                &[(UnionToStr, MTy::Str)]
            }
            (r, Ty::Bool) if r.is_reference() => &[(RefToBool, MTy::Bool)],
            (Ty::Bool, Ty::Str) => &[(BoolToStr, MTy::Str)],
            (Ty::U8 | Ty::I32, Ty::Str) => &[(I32ToStr, MTy::Str)],
            (Ty::I64, Ty::Str) => &[(I64ToStr, MTy::Str)],
            (Ty::F32, Ty::Str) => &[(F32ToStr, MTy::Str)],
            (Ty::F64, Ty::Str) => &[(F64ToStr, MTy::Str)],
            (a, b) => panic!("no conversion from {a} to {b}"),
        };
        let mut v = v;
        for &(op, ty) in steps {
            v = self.conv(op, ty, v);
        }
        v
    }
}
