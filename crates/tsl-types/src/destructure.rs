//! Destructuring and spread (M7.4).
//!
//! Everything is rewritten into ordinary code before checking: the value
//! goes to a temporary, and each part of the pattern becomes a declaration
//! (or assignment) of an element read (`tmp[i]`) or property read
//! (`tmp.key`). A default applies when the part is `undefined` (an array
//! element out of range included: read with `at`): `part === undefined ?
//! default : part`. The rest of an array
//! is copied into a new array, the rest of an object becomes an object
//! literal with the remaining (statically known) fields. Spreading arrays
//! in array literals pushes their elements; spreading objects in object
//! literals copies their fields.

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, ExprKind, Ty};
use tsl_syntax::ast;

use crate::{Binding, Checker, FnCtx};

/// Whether parts of a pattern are declared or assigned.
#[derive(Clone, Copy)]
pub(crate) enum Mode {
    Declare(ast::LetKind),
    Assign,
}

pub(crate) fn e(kind: ast::ExprKind, span: Span) -> ast::Expr {
    ast::Expr { kind, span }
}

pub(crate) fn ident(name: &str, span: Span) -> ast::Ident {
    ast::Ident {
        name: name.to_string(),
        span,
    }
}

/// `part === undefined ? default : part`.
fn or_default(part: ast::Expr, default: &ast::Expr) -> ast::Expr {
    let span = part.span;
    let missing = e(
        ast::ExprKind::Binary {
            op: ast::BinaryOp::Eq,
            lhs: Box::new(part.clone()),
            rhs: Box::new(name_expr("undefined", span)),
        },
        span,
    );
    e(
        ast::ExprKind::Cond {
            cond: Box::new(missing),
            then: Box::new(default.clone()),
            else_: Box::new(part),
        },
        span,
    )
}

pub(crate) fn name_expr(name: &str, span: Span) -> ast::Expr {
    e(ast::ExprKind::Ident(ident(name, span)), span)
}

pub(crate) fn number(n: usize, span: Span) -> ast::Expr {
    e(
        ast::ExprKind::Number {
            value: n as f64,
            is_int: true,
        },
        span,
    )
}

pub(crate) fn member(object: &ast::Expr, name: &str, span: Span) -> ast::Expr {
    e(
        ast::ExprKind::Member {
            object: Box::new(object.clone()),
            property: ident(name, span),
            optional: false,
        },
        span,
    )
}

fn index(object: &ast::Expr, i: ast::Expr, span: Span) -> ast::Expr {
    e(
        ast::ExprKind::Index {
            object: Box::new(object.clone()),
            index: Box::new(i),
            optional: false,
        },
        span,
    )
}

fn stmt(kind: ast::StmtKind, span: Span) -> ast::Stmt {
    ast::Stmt { kind, span }
}

impl Checker<'_> {
    /// A new temporary holding `value` (declared in the current scope);
    /// returns a reference to it and its type.
    fn pattern_temp(
        &mut self,
        ctx: &mut FnCtx,
        value: &ast::Expr,
        ty: Option<&ast::TypeExpr>,
        out: &mut Vec<hir::Stmt>,
    ) -> (ast::Expr, Ty) {
        self.temps += 1;
        let name = format!("#tmp{}", self.temps);
        let span = value.span;
        let decl = stmt(
            ast::StmtKind::Let {
                kind: ast::LetKind::Const,
                name: ident(&name, span),
                ty: ty.cloned(),
                init: Some(value.clone()),
            },
            span,
        );
        self.check_stmt(ctx, &decl, out);
        let ty = match self.lookup(ctx, &name) {
            Some(Binding::Local { id, .. }) => ctx.locals[id.0 as usize].ty,
            _ => Ty::Error,
        };
        (name_expr(&name, span), ty)
    }

    /// `const <pattern> = init` (or `let` / `var`).
    pub(crate) fn check_let_pattern(
        &mut self,
        ctx: &mut FnCtx,
        kind: ast::LetKind,
        pattern: &ast::Pattern,
        ty: Option<&ast::TypeExpr>,
        init: &ast::Expr,
        out: &mut Vec<hir::Stmt>,
    ) {
        let (src, src_ty) = self.pattern_temp(ctx, init, ty, out);
        self.destructure(ctx, Mode::Declare(kind), pattern, &src, src_ty, out);
    }

    /// `[a, b] = value` as an expression (its value is `value`).
    pub(crate) fn check_assign_pattern(
        &mut self,
        ctx: &mut FnCtx,
        pattern: &ast::Pattern,
        value: &ast::Expr,
        span: Span,
    ) -> hir::Expr {
        let mut stmts = Vec::new();
        let (src, ty) = self.pattern_temp(ctx, value, None, &mut stmts);
        self.destructure(ctx, Mode::Assign, pattern, &src, ty, &mut stmts);
        let value = self.check_expr(ctx, &src, None);
        hir::Expr {
            kind: ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        }
    }

    /// Destructures the parameters with patterns (at the start of a body).
    pub(crate) fn param_patterns(
        &mut self,
        ctx: &mut FnCtx,
        params: &[ast::Param],
        out: &mut Vec<hir::Stmt>,
    ) {
        for p in params {
            if let Some(pattern) = &p.pattern {
                let src = name_expr(&p.name.name, p.span);
                let ty = match self.lookup(ctx, &p.name.name) {
                    Some(Binding::Local { id, .. }) => ctx.locals[id.0 as usize].ty,
                    _ => Ty::Error,
                };
                self.destructure(
                    ctx,
                    Mode::Declare(ast::LetKind::Let),
                    pattern,
                    &src,
                    ty,
                    out,
                );
            }
        }
    }

    /// Binds (or assigns) the parts of `pattern` from `src` (a temporary
    /// of type `src_ty`).
    fn destructure(
        &mut self,
        ctx: &mut FnCtx,
        mode: Mode,
        pattern: &ast::Pattern,
        src: &ast::Expr,
        src_ty: Ty,
        out: &mut Vec<hir::Stmt>,
    ) {
        if src_ty == Ty::Error {
            return;
        }
        match pattern {
            ast::Pattern::Target(target) => self.bind(ctx, mode, target, src, out),
            ast::Pattern::Array { elems, rest, span } => {
                let span = *span;
                // A tuple: its elements are fields; apply `el.default` when the
                // element may be `undefined` (e.g. optional tuple elements).
                if let Some(tys) = crate::typeops::tuple_elems(src_ty) {
                    if rest.is_some() || elems.len() > tys.len() {
                        self.error(
                            codes::NOT_IMPLEMENTED,
                            "this tuple pattern is not supported (rest elements, or more elements than the tuple has)",
                            span,
                        );
                        return;
                    }
                    for (i, el) in elems.iter().enumerate() {
                        let Some(el) = el else { continue };
                        let item = index(src, number(i, span), span);
                        let value = match &el.default {
                            Some(d) => {
                                let v = self.check_expr(ctx, &item, None);
                                let tmp = self.bind_temp(ctx, v, out);
                                or_default(tmp, d)
                            }
                            None => item,
                        };
                        self.destructure_part(ctx, mode, &el.pattern, &value, out);
                    }
                    return;
                }
                if src_ty.elem().is_none() {
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!("a value of type `{src_ty}` cannot be destructured as an array"),
                        span,
                    );
                    return;
                }
                for (i, el) in elems.iter().enumerate() {
                    let Some(el) = el else { continue };
                    // With a default, the element may be missing: `src.at(i)`
                    // (`T | undefined`); without, `src[i]` (out of range
                    // fails).
                    let value = match &el.default {
                        Some(d) => {
                            let at = e(
                                ast::ExprKind::Call {
                                    callee: Box::new(member(src, "at", span)),
                                    type_args: Vec::new(),
                                    args: vec![number(i, span)],
                                    optional: false,
                                },
                                span,
                            );
                            or_default(at, d)
                        }
                        None => index(src, number(i, span), span),
                    };
                    self.destructure_part(ctx, mode, &el.pattern, &value, out);
                }
                if let Some(rest) = rest {
                    // A copy of the remaining elements.
                    self.temps += 1;
                    let name = format!("#rest{}", self.temps);
                    let local = ctx.add_local(&name, src_ty);
                    ctx.scopes.last_mut().expect("scope").insert(
                        name.clone(),
                        Binding::Local {
                            id: local,
                            mutable: true,
                        },
                    );
                    out.push(hir::Stmt::Let {
                        local,
                        init: hir::Expr {
                            kind: ExprKind::ArrayLit(Vec::new()),
                            ty: src_ty,
                            span,
                        },
                    });
                    let i = format!("#i{}", self.temps);
                    let copy = stmt(
                        ast::StmtKind::For {
                            init: Some(Box::new(stmt(
                                ast::StmtKind::Let {
                                    kind: ast::LetKind::Let,
                                    name: ident(&i, span),
                                    ty: Some(ast::TypeExpr::Named(ident("i32", span))),
                                    init: Some(number(elems.len(), span)),
                                },
                                span,
                            ))),
                            cond: Some(e(
                                ast::ExprKind::Binary {
                                    op: ast::BinaryOp::Lt,
                                    lhs: Box::new(name_expr(&i, span)),
                                    rhs: Box::new(member(src, "length", span)),
                                },
                                span,
                            )),
                            update: Some(e(
                                ast::ExprKind::Update {
                                    op: ast::UpdateOp::Inc,
                                    prefix: false,
                                    target: Box::new(name_expr(&i, span)),
                                },
                                span,
                            )),
                            body: Box::new(stmt(
                                ast::StmtKind::Expr(e(
                                    ast::ExprKind::Call {
                                        optional: false,
                                        callee: Box::new(member(
                                            &name_expr(&name, span),
                                            "push",
                                            span,
                                        )),
                                        type_args: Vec::new(),
                                        args: vec![index(src, name_expr(&i, span), span)],
                                    },
                                    span,
                                )),
                                span,
                            )),
                        },
                        span,
                    );
                    self.check_stmt(ctx, &copy, out);
                    self.destructure_part(ctx, mode, rest, &name_expr(&name, span), out);
                }
            }
            ast::Pattern::Object { props, rest, span } => {
                let span = *span;
                for (key, el) in props {
                    let item = member(src, &key.name, key.span);
                    let value = match &el.default {
                        Some(d) => or_default(item, d),
                        None => item,
                    };
                    self.destructure_part(ctx, mode, &el.pattern, &value, out);
                }
                if let Some(rest) = rest {
                    let Some(fields) = self.static_fields(src_ty) else {
                        self.error(
                            codes::NOT_IMPLEMENTED,
                            format!("the rest of a `{src_ty}` value cannot be taken"),
                            span,
                        );
                        return;
                    };
                    let remaining = fields
                        .into_iter()
                        .filter(|f| !props.iter().any(|(k, _)| &k.name == f))
                        .map(|f| (ident(&f, span), member(src, &f, span)))
                        .collect();
                    let object = e(ast::ExprKind::Object(remaining), span);
                    self.destructure_part(ctx, mode, rest, &object, out);
                }
            }
        }
    }

    /// One part of a pattern with the value `value`: bound directly, or
    /// through a temporary for a nested pattern.
    fn destructure_part(
        &mut self,
        ctx: &mut FnCtx,
        mode: Mode,
        pattern: &ast::Pattern,
        value: &ast::Expr,
        out: &mut Vec<hir::Stmt>,
    ) {
        match pattern {
            ast::Pattern::Target(target) => self.bind(ctx, mode, target, value, out),
            nested => {
                let (src, ty) = self.pattern_temp(ctx, value, None, out);
                self.destructure(ctx, mode, nested, &src, ty, out);
            }
        }
    }

    /// Declares or assigns one target.
    fn bind(
        &mut self,
        ctx: &mut FnCtx,
        mode: Mode,
        target: &ast::Expr,
        value: &ast::Expr,
        out: &mut Vec<hir::Stmt>,
    ) {
        let span = target.span;
        match mode {
            Mode::Declare(kind) => {
                let ast::ExprKind::Ident(name) = &target.kind else {
                    self.error(codes::TYPE_MISMATCH, "a name is expected here", span);
                    return;
                };
                let decl = stmt(
                    ast::StmtKind::Let {
                        kind,
                        name: name.clone(),
                        ty: None,
                        init: Some(value.clone()),
                    },
                    span,
                );
                self.check_stmt(ctx, &decl, out);
            }
            Mode::Assign => {
                let assign = e(
                    ast::ExprKind::Assign {
                        op: None,
                        target: Box::new(target.clone()),
                        value: Box::new(value.clone()),
                    },
                    span,
                );
                let x = self.check_expr(ctx, &assign, None);
                out.push(hir::Stmt::Expr(x));
            }
        }
    }

    /// The field names of a statically known object type (class instance,
    /// interface or object type).
    pub(crate) fn static_fields(&mut self, ty: Ty) -> Option<Vec<String>> {
        if let Some(c) = self.class_index(ty) {
            return Some(
                self.classes[c]
                    .fields
                    .iter()
                    .map(|f| f.name.clone())
                    .collect(),
            );
        }
        self.members_of(ty)
            .map(|m| m.fields.iter().map(|f| f.0.clone()).collect())
    }

    /// An array literal with spread elements: a new array, then each part
    /// pushed in order.
    pub(crate) fn spread_array(
        &mut self,
        ctx: &mut FnCtx,
        items: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // The element type: from the expected type, or the common type of
        // the items (the element types of spread items).
        let mut stmts = Vec::new();
        let elem_ty = match expected.and_then(|t| t.elem()) {
            Some(t) => t,
            None => {
                let mut common: Option<Ty> = None;
                for item in items {
                    let probe = match &item.kind {
                        ast::ExprKind::Spread(inner) => inner,
                        _ => item,
                    };
                    let saved = std::mem::take(&mut self.diags);
                    let t = self.check_expr(ctx, probe, None).ty;
                    let new_diags = std::mem::replace(&mut self.diags, saved);
                    if t == Ty::Error {
                        self.diags.extend(new_diags);
                    }
                    let t = match &item.kind {
                        ast::ExprKind::Spread(_) => match self.iter_elem(t, item.span) {
                            Some(el) => el,
                            None => {
                                if t != Ty::Error {
                                    self.error(
                                        codes::TYPE_MISMATCH,
                                        format!(
                                            "a value of type `{t}` cannot be spread into an array"
                                        ),
                                        item.span,
                                    );
                                }
                                Ty::Error
                            }
                        },
                        _ => t,
                    };
                    common = Some(match common {
                        None => t,
                        Some(c) => crate::typeops::common_type(c, t),
                    });
                }
                common.unwrap_or(Ty::Error)
            }
        };
        if elem_ty == Ty::Error {
            return crate::expr::error_expr(span);
        }
        let array_ty = Ty::array(elem_ty);
        self.temps += 1;
        let name = format!("#spread{}", self.temps);
        let local = ctx.add_local(&name, array_ty);
        ctx.scopes.last_mut().expect("scope").insert(
            name.clone(),
            Binding::Local {
                id: local,
                mutable: true,
            },
        );
        stmts.push(hir::Stmt::Let {
            local,
            init: hir::Expr {
                kind: ExprKind::ArrayLit(Vec::new()),
                ty: array_ty,
                span,
            },
        });
        let push = |x: ast::Expr| {
            stmt(
                ast::StmtKind::Expr(e(
                    ast::ExprKind::Call {
                        optional: false,
                        callee: Box::new(member(&name_expr(&name, span), "push", span)),
                        type_args: Vec::new(),
                        args: vec![x],
                    },
                    span,
                )),
                span,
            )
        };
        for item in items {
            match &item.kind {
                ast::ExprKind::Spread(inner) => {
                    self.temps += 1;
                    let x = format!("#x{}", self.temps);
                    let each = stmt(
                        ast::StmtKind::ForOf {
                            kind: ast::LetKind::Const,
                            name: ident(&x, span),
                            iterable: (**inner).clone(),
                            body: Box::new(push(name_expr(&x, span))),
                            is_await: false,
                        },
                        span,
                    );
                    self.check_stmt(ctx, &each, &mut stmts);
                }
                _ => self.check_stmt(ctx, &push(item.clone()), &mut stmts),
            }
        }
        hir::Expr {
            kind: ExprKind::Seq {
                stmts,
                value: Box::new(hir::Expr {
                    kind: ExprKind::Load(hir::Place::Local(local)),
                    ty: array_ty,
                    span,
                }),
            },
            ty: array_ty,
            span,
        }
    }

    /// The properties of an object literal with spread elements (named
    /// `...` in the property list): each spread value is copied field by
    /// field (later properties win). Returns the plain property list and
    /// the statements evaluating the spread values.
    pub(crate) fn expand_object_spread(
        &mut self,
        ctx: &mut FnCtx,
        props: &[(ast::Ident, ast::Expr)],
        out: &mut Vec<hir::Stmt>,
    ) -> Option<Vec<(ast::Ident, ast::Expr)>> {
        let mut plain: Vec<(ast::Ident, ast::Expr)> = Vec::new();
        for (key, value) in props {
            if key.name != "..." {
                plain.retain(|(k, _)| k.name != key.name);
                plain.push((key.clone(), value.clone()));
                continue;
            }
            let (src, ty) = self.pattern_temp(ctx, value, None, out);
            let Some(fields) = self.static_fields(ty) else {
                if ty != Ty::Error {
                    self.error(
                        codes::NOT_IMPLEMENTED,
                        format!("spreading a value of type `{ty}` is not implemented yet"),
                        value.span,
                    );
                }
                return None;
            };
            for f in fields {
                plain.retain(|(k, _)| k.name != f);
                plain.push((ident(&f, value.span), member(&src, &f, value.span)));
            }
        }
        Some(plain)
    }
}
