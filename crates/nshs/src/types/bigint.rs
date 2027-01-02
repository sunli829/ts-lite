//! `bigint` (M6.3): values of the prelude's class `__bigint`
//! (`prelude/bigint.ts`), whose methods implement the operators (see
//! `operator`).

use crate::{
    diagnostics::{codes, Span},
    hir::{self as hir, ExprKind, FuncId, Ty},
    types::{
        hir_build::{error_expr, mk},
        Binding, Checker,
    },
};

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

    /// Whether `value` is not `0n`.
    pub(crate) fn bigint_truth(&mut self, value: hir::Expr) -> hir::Expr {
        let span = value.span;
        let class = self.resolved_class_index(value.ty).expect("a class");
        let (field, small) = self.classes[class].field("small").expect("its field");
        let place = hir::Place::Field {
            object: Box::new(value),
            class: hir::ClassId(class as u32),
            field: field as u32,
        };
        let small = mk(ExprKind::Load(place), small.ty, span);
        mk(ExprKind::Convert(Box::new(small)), Ty::Bool, span)
    }

    /// A bigint literal `123n` (digits in decimal).
    pub(crate) fn bigint_literal(&mut self, digits: &str, span: Span) -> hir::Expr {
        let small = digits.parse::<i64>().ok();
        let make = match small {
            Some(_) => "__bigintSmall",
            None => "__bigintLit",
        };
        let Some(Binding::Func(func)) = self.prelude_get(make) else {
            self.error(codes::UNKNOWN_TYPE, "`bigint` is not available", span);
            return error_expr(span);
        };
        let ty = self.bigint_ty().unwrap_or(Ty::Error);
        let arg = match small {
            Some(small) => mk(ExprKind::Const(hir::Const::I64(small)), Ty::I64, span),
            None => mk(
                ExprKind::Const(hir::Const::Str(digits.to_string())),
                Ty::Str,
                span,
            ),
        };
        let args = vec![arg];
        mk(ExprKind::Call { func, args }, ty, span)
    }
}
