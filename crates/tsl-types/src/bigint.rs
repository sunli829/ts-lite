//! `bigint` (M6.3): values of the prelude's class `__bigint`
//! (`prelude/bigint.ts`); operators become calls of its methods.

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, CmpOp, ExprKind, FuncId, Ty};
use tsl_syntax::ast;

use crate::{expr::error_expr, Binding, Checker};

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

impl Checker<'_> {
    /// The `bigint` type, when the program uses it.
    pub(crate) fn bigint_ty(&self) -> Option<Ty> {
        match self.module_scope.get("__bigint") {
            Some(Binding::Class(c)) => Some(self.classes[*c].ty),
            _ => None,
        }
    }

    pub(crate) fn is_bigint(&self, ty: Ty) -> bool {
        self.bigint_ty() == Some(ty)
    }

    fn bigint_method(&mut self, name: &str) -> Option<(FuncId, Ty)> {
        let Some(Binding::Class(c)) = self.module_scope.get("__bigint").copied() else {
            return None;
        };
        self.resolve_class(c);
        let m = self.classes[c].method(name)?.func;
        let ret = self.method_ret(m, Span::default());
        Some((m, ret))
    }

    /// `receiver.name(args)` on a bigint (the methods are not virtual).
    pub(crate) fn bigint_call(
        &mut self,
        name: &str,
        args: Vec<hir::Expr>,
        span: Span,
    ) -> hir::Expr {
        match self.bigint_method(name) {
            Some((func, ret)) => mk(ExprKind::Call { func, args }, ret, span),
            None => error_expr(span),
        }
    }

    /// `a op b` with a bigint operand; the operands back when neither is
    /// a bigint.
    #[allow(clippy::result_large_err)]
    pub(crate) fn bigint_binary(
        &mut self,
        op: ast::BinaryOp,
        l: hir::Expr,
        r: hir::Expr,
        span: Span,
    ) -> Result<hir::Expr, (hir::Expr, hir::Expr)> {
        let (lb, rb) = (self.is_bigint(l.ty), self.is_bigint(r.ty));
        if !lb && !rb {
            return Err((l, r));
        }
        if !(lb && rb) {
            if l.ty != Ty::Error && r.ty != Ty::Error {
                self.error(
                    codes::BAD_OPERANDS,
                    format!(
                        "cannot mix `bigint` and `{}`; convert with `BigInt(...)` or `Number(...)`",
                        if lb { r.ty } else { l.ty }
                    ),
                    span,
                );
            }
            return Ok(error_expr(span));
        }
        use ast::BinaryOp as B;
        let method = match op {
            B::Add => "add",
            B::Sub => "sub",
            B::Mul => "mul",
            B::Div => "div",
            B::Rem => "mod",
            B::Exp => "pow",
            B::Shl => "shl",
            B::Shr => "shr",
            B::BitAnd => "bitAnd",
            B::BitOr => "bitOr",
            B::BitXor => "bitXor",
            B::Eq | B::Ne => {
                let eq = self.bigint_call("eq", vec![l, r], span);
                return Ok(if op == B::Eq {
                    eq
                } else {
                    mk(
                        ExprKind::Unary {
                            op: hir::UnOp::Not,
                            expr: Box::new(eq),
                        },
                        Ty::Bool,
                        span,
                    )
                });
            }
            B::Lt | B::Le | B::Gt | B::Ge => {
                let c = self.bigint_call("cmp", vec![l, r], span);
                let cmp = match op {
                    B::Lt => CmpOp::Lt,
                    B::Le => CmpOp::Le,
                    B::Gt => CmpOp::Gt,
                    _ => CmpOp::Ge,
                };
                return Ok(mk(
                    ExprKind::Compare {
                        op: cmp,
                        lhs: Box::new(c),
                        rhs: Box::new(mk(ExprKind::Const(hir::Const::I32(0)), Ty::I32, span)),
                    },
                    Ty::Bool,
                    span,
                ));
            }
            _ => {
                self.error(
                    codes::NOT_IMPLEMENTED,
                    format!(
                        "operator `{}` on `bigint` is not supported yet",
                        op.as_str()
                    ),
                    span,
                );
                return Ok(error_expr(span));
            }
        };
        Ok(self.bigint_call(method, vec![l, r], span))
    }

    /// A bigint literal `123n` (digits in decimal).
    pub(crate) fn bigint_literal(&mut self, digits: &str, span: Span) -> hir::Expr {
        let Some(Binding::Func(parse)) = self.module_scope.get("__bigintLit").copied() else {
            self.error(codes::UNKNOWN_TYPE, "`bigint` is not available", span);
            return error_expr(span);
        };
        let ty = self.bigint_ty().unwrap_or(Ty::Error);
        mk(
            ExprKind::Call {
                func: parse,
                args: vec![mk(
                    ExprKind::Const(hir::Const::Str(digits.to_string())),
                    Ty::Str,
                    span,
                )],
            },
            ty,
            span,
        )
    }
}
