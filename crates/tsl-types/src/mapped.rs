//! Value-level mapped expressions: `{ [P in keyof x as N]: e }`.
//!
//! The type of `x` is known when a body is checked (generic bodies are
//! checked per instance), so the expression is expanded here:
//!
//! - an object or tuple: one property per key, each `e` checked with `P` bound
//!   to the key (a string literal, or the index for tuples); the result is the
//!   object or tuple of the results;
//! - an array `U[]`: `x.map((_, P) => e)`, a plain loop.
//!
//! There are no runtime checks and nothing is copied beyond the result.

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, ExprKind, Ty};
use tsl_syntax::ast;

use crate::{
    destructure::{e, ident, member, name_expr},
    expr::{error_expr, mk},
    typeops::tuple_elems,
    Checker, FnCtx,
};

impl Checker<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn check_mapped(
        &mut self,
        ctx: &mut FnCtx,
        param: &ast::Ident,
        source: &ast::Expr,
        as_name: Option<&ast::TypeExpr>,
        value: &ast::Expr,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let ast::ExprKind::Ident(src) = &source.kind else {
            self.error(
                codes::NOT_IMPLEMENTED,
                "the source of a mapped expression must be a variable",
                source.span,
            );
            return error_expr(span);
        };
        let sty = {
            let mark = self.diags.len();
            let x = self.check_expr(ctx, source, None);
            if self.diags.len() > mark {
                return error_expr(span);
            }
            x.ty
        };
        if sty == Ty::Error {
            return error_expr(span);
        }
        // Arrays: a loop over the elements.
        if tuple_elems(sty).is_none() && sty.elem().is_some() {
            if as_name.is_some() {
                self.error(
                    codes::NOT_IMPLEMENTED,
                    "an `as` clause cannot rename the keys of an array",
                    span,
                );
                return error_expr(span);
            }
            let param_of = |name: &ast::Ident| ast::Param {
                name: name.clone(),
                ty: None,
                optional: false,
                default: None,
                rest: false,
                pattern: None,
                span: name.span,
            };
            let lambda = ast::Lambda {
                name: None,
                params: vec![param_of(&ident("#mv", span)), param_of(param)],
                ret: None,
                body: ast::LambdaBody::Expr(Box::new(value.clone())),
                is_arrow: true,
                is_async: false,
                is_generator: false,
                span,
            };
            let call = e(
                ast::ExprKind::Call {
                    optional: false,
                    callee: Box::new(member(&name_expr(&src.name, src.span), "map", span)),
                    type_args: Vec::new(),
                    args: vec![e(ast::ExprKind::Lambda(Box::new(lambda)), span)],
                },
                span,
            );
            return self.check_expr(ctx, &call, expected);
        }
        if sty == Ty::array(Ty::Never) {
            // `[]` maps to `[]`.
            return self.check_expr(ctx, &e(ast::ExprKind::Array(Vec::new()), span), Some(sty));
        }
        // Tuples (by index) and objects (by field name).
        let keys: Vec<(String, ast::ExprKind)> = if let Some(elems) = tuple_elems(sty) {
            (0..elems.len())
                .map(|i| {
                    let lit = ast::ExprKind::Number {
                        value: i as f64,
                        is_int: true,
                    };
                    (i.to_string(), lit)
                })
                .collect()
        } else if let Some(fields) = self.static_fields(sty) {
            fields
                .into_iter()
                .map(|f| (f.clone(), ast::ExprKind::Str(f)))
                .collect()
        } else {
            self.error(
                codes::TYPE_MISMATCH,
                format!(
                    "a mapped expression needs an object, tuple or array, not a value of type \
                     `{sty}`"
                ),
                source.span,
            );
            return error_expr(span);
        };
        let mut stmts = Vec::new();
        let mut props = Vec::new();
        for (key, lit) in keys {
            let targets = match as_name {
                None => vec![key.clone()],
                Some(remap) => {
                    self.mapped_keys.push((param.name.clone(), key.clone()));
                    let env = vec![(param.name.clone(), Ty::Str)];
                    let res = self.with_type_env(&env, |this| this.key_names(remap));
                    self.mapped_keys.pop();
                    match res {
                        Some(ks) => ks,
                        None => {
                            self.error(
                                codes::NOT_IMPLEMENTED,
                                "the `as` clause must give string literal keys or `never`",
                                remap.span(),
                            );
                            return error_expr(span);
                        }
                    }
                }
            };
            if targets.is_empty() {
                continue;
            }
            self.temps += 1;
            let temp = format!("#map{}", self.temps);
            ctx.scopes.push(Default::default());
            let bind = ast::Stmt {
                kind: ast::StmtKind::Let {
                    kind: ast::LetKind::Const,
                    name: param.clone(),
                    ty: None,
                    init: Some(e(lit, param.span)),
                },
                span: param.span,
            };
            self.check_stmt(ctx, &bind, &mut stmts);
            let decl = ast::Stmt {
                kind: ast::StmtKind::Let {
                    kind: ast::LetKind::Const,
                    name: ident(&temp, value.span),
                    ty: None,
                    init: Some(value.clone()),
                },
                span: value.span,
            };
            self.check_stmt(ctx, &decl, &mut stmts);
            let binding = ctx.scopes.pop().and_then(|mut s| s.remove(&temp));
            if let Some(b) = binding {
                ctx.scopes
                    .last_mut()
                    .expect("scope")
                    .insert(temp.clone(), b);
            }
            for k in targets {
                props.push((ident(&k, value.span), name_expr(&temp, value.span)));
            }
        }
        let value = self.object_literal(ctx, &props, expected, span);
        let ty = value.ty;
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        )
    }
}
