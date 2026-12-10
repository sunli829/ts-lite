//! The standard library's built-in objects (S1): `Math` and `Number`.
//!
//! `Math.f(x)` becomes [`ExprKind::Math`] (a single instruction for
//! `sqrt`, `floor`, `ceil`, `trunc`, `abs`, `min` and `max` in native
//! code); the constants are compile-time constants. A local or module
//! declaration named `Math` / `Number` takes precedence.

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, Const, ExprKind, MathOp, Ty};
use tsl_syntax::ast;

use crate::{expr::error_expr, Checker, FnCtx};

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

fn num(x: f64, span: Span) -> hir::Expr {
    mk(ExprKind::Const(Const::F64(x)), Ty::F64, span)
}

impl Checker<'_> {
    /// The built-in object `object` names (`Math`, `Number`), unless a
    /// declaration shadows it.
    fn builtin_object<'e>(&self, ctx: &FnCtx, object: &'e ast::Expr) -> Option<&'e str> {
        let ast::ExprKind::Ident(id) = &object.kind else {
            return None;
        };
        let name = id.name.as_str();
        (matches!(name, "Math" | "Number") && self.lookup(ctx, name).is_none()).then_some(name)
    }

    /// `Math.PI`, `Number.MAX_SAFE_INTEGER`, ...
    pub(crate) fn std_member(
        &mut self,
        ctx: &FnCtx,
        object: &ast::Expr,
        property: &ast::Ident,
        span: Span,
    ) -> Option<hir::Expr> {
        let obj = self.builtin_object(ctx, object)?;
        use std::f64::consts as c;
        let value = match (obj, property.name.as_str()) {
            ("Math", "PI") => c::PI,
            ("Math", "E") => c::E,
            ("Math", "LN2") => c::LN_2,
            ("Math", "LN10") => c::LN_10,
            ("Math", "LOG2E") => c::LOG2_E,
            ("Math", "LOG10E") => c::LOG10_E,
            ("Math", "SQRT2") => c::SQRT_2,
            ("Math", "SQRT1_2") => c::FRAC_1_SQRT_2,
            ("Number", "MAX_SAFE_INTEGER") => 9007199254740991.0,
            ("Number", "MIN_SAFE_INTEGER") => -9007199254740991.0,
            ("Number", "EPSILON") => f64::EPSILON,
            ("Number", "MAX_VALUE") => f64::MAX,
            ("Number", "MIN_VALUE") => 5e-324,
            ("Number", "POSITIVE_INFINITY") => f64::INFINITY,
            ("Number", "NEGATIVE_INFINITY") => f64::NEG_INFINITY,
            ("Number", "NaN") => f64::NAN,
            _ => {
                self.error(
                    codes::NO_PROPERTY,
                    format!("`{obj}` has no property `{}`", property.name),
                    property.span,
                );
                return Some(error_expr(span));
            }
        };
        Some(num(value, span))
    }

    /// `Math.f(args)`, `Number.isInteger(x)`, ...
    pub(crate) fn std_call(
        &mut self,
        ctx: &mut FnCtx,
        object: &ast::Expr,
        property: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> Option<hir::Expr> {
        let obj = self.builtin_object(ctx, object)?;
        let name = property.name.as_str();
        if obj == "Number" {
            return Some(self.number_call(ctx, name, property, args, span));
        }
        let Some((op, arity)) = MathOp::by_name(name) else {
            self.error(
                codes::NO_PROPERTY,
                format!("`Math` has no function `{name}`"),
                property.span,
            );
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return Some(error_expr(span));
        };
        let vals: Vec<hir::Expr> = args
            .iter()
            .map(|a| self.check_expr_coerce(ctx, a, Ty::F64))
            .collect();
        // `min`, `max` and `hypot` take any number of operands.
        if matches!(op, MathOp::Min | MathOp::Max | MathOp::Hypot) {
            let mut it = vals.into_iter();
            let Some(first) = it.next() else {
                return Some(num(
                    match op {
                        MathOp::Min => f64::INFINITY,
                        MathOp::Max => f64::NEG_INFINITY,
                        _ => 0.0,
                    },
                    span,
                ));
            };
            let one = it.len() == 0;
            let mut acc = first;
            if one && op == MathOp::Hypot {
                // hypot(x) is |x|.
                return Some(mk(
                    ExprKind::Math {
                        op: MathOp::Abs,
                        args: vec![acc],
                    },
                    Ty::F64,
                    span,
                ));
            }
            if one {
                // min(x) / max(x) is x (as a number).
                return Some(acc);
            }
            for v in it {
                acc = mk(
                    ExprKind::Math {
                        op,
                        args: vec![acc, v],
                    },
                    Ty::F64,
                    span,
                );
            }
            return Some(acc);
        }
        if vals.len() != arity {
            self.error(
                codes::ARG_COUNT,
                format!(
                    "`Math.{name}` takes {arity} argument{} but {} were given",
                    if arity == 1 { "" } else { "s" },
                    vals.len()
                ),
                span,
            );
            return Some(error_expr(span));
        }
        Some(mk(ExprKind::Math { op, args: vals }, Ty::F64, span))
    }

    fn number_call(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        property: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let [arg] = args else {
            self.error(
                codes::ARG_COUNT,
                format!("`Number.{name}` takes 1 argument"),
                span,
            );
            return error_expr(span);
        };
        let x = self.check_expr_coerce(ctx, arg, Ty::F64);
        match name {
            "isNaN" | "isFinite" | "isInteger" | "isSafeInteger" => {
                self.number_test(ctx, name, x, span)
            }
            _ => {
                self.error(
                    codes::NO_PROPERTY,
                    format!("`Number` has no function `{name}`"),
                    property.span,
                );
                error_expr(span)
            }
        }
    }

    /// `isNaN(x)`, `isFinite(x)`, `Number.isInteger(x)`, ... on a `number`:
    /// written with comparisons on a temporary.
    pub(crate) fn number_test(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        x: hir::Expr,
        span: Span,
    ) -> hir::Expr {
        let local = ctx.add_local("#num", x.ty);
        let load = || mk(ExprKind::Load(hir::Place::Local(local)), Ty::F64, span);
        let cmp = |op, a: hir::Expr, b: hir::Expr| {
            mk(
                ExprKind::Compare {
                    op,
                    lhs: Box::new(a),
                    rhs: Box::new(b),
                },
                Ty::Bool,
                span,
            )
        };
        let sub = |a: hir::Expr, b: hir::Expr| {
            mk(
                ExprKind::Binary {
                    op: hir::BinOp::Sub,
                    lhs: Box::new(a),
                    rhs: Box::new(b),
                },
                Ty::F64,
                span,
            )
        };
        // x - x is 0 exactly for finite x.
        let finite = cmp(hir::CmpOp::Eq, sub(load(), load()), num(0.0, span));
        let and = |a: hir::Expr, b: hir::Expr| {
            mk(
                ExprKind::Logical {
                    and: true,
                    lhs: Box::new(a),
                    rhs: Box::new(b),
                },
                Ty::Bool,
                span,
            )
        };
        let integer = || {
            cmp(
                hir::CmpOp::Eq,
                mk(
                    ExprKind::Math {
                        op: MathOp::Trunc,
                        args: vec![load()],
                    },
                    Ty::F64,
                    span,
                ),
                load(),
            )
        };
        let test = match name {
            "isNaN" => cmp(hir::CmpOp::Ne, load(), load()),
            "isFinite" => finite,
            "isInteger" => and(finite, integer()),
            _ => {
                let abs = mk(
                    ExprKind::Math {
                        op: MathOp::Abs,
                        args: vec![load()],
                    },
                    Ty::F64,
                    span,
                );
                and(
                    and(finite, integer()),
                    cmp(hir::CmpOp::Le, abs, num(9007199254740991.0, span)),
                )
            }
        };
        mk(
            ExprKind::Seq {
                stmts: vec![hir::Stmt::Let { local, init: x }],
                value: Box::new(test),
            },
            Ty::Bool,
            span,
        )
    }
}
