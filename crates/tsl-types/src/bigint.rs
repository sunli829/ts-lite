//! `bigint` (M6.3): values of the prelude's class `__bigint`
//! (`prelude/bigint.ts`), whose methods implement the operators (see
//! `operator`).

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, ExprKind, FuncId, Ty};

use crate::{expr::error_expr, Binding, Checker};

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

impl Checker<'_> {
    /// The `bigint` type, when the program uses it.
    pub(crate) fn bigint_ty(&self) -> Option<Ty> {
        match self.prelude_get("__bigint").as_ref() {
            Some(Binding::Class(c)) => Some(self.classes[*c].ty),
            _ => None,
        }
    }

    pub(crate) fn is_bigint(&self, ty: Ty) -> bool {
        self.bigint_ty() == Some(ty)
    }

    fn bigint_method(&mut self, name: &str) -> Option<(FuncId, Ty)> {
        let Some(Binding::Class(c)) = self.prelude_get("__bigint") else {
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

    /// A bigint literal `123n` (digits in decimal).
    pub(crate) fn bigint_literal(&mut self, digits: &str, span: Span) -> hir::Expr {
        let Some(Binding::Func(parse)) = self.prelude_get("__bigintLit") else {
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
