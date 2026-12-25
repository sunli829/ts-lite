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

    /// The tuple of the unions of the elements of a union of tuples of
    /// one length, when each of them converts to it.
    fn joined_tuple(&mut self, ty: Ty) -> Option<Ty> {
        if !ty.is_union() {
            return None;
        }
        let rows: Vec<Vec<Ty>> = ty
            .members()
            .into_iter()
            .map(crate::typeops::tuple_elems)
            .collect::<Option<Vec<_>>>()?;
        let n = rows.first()?.len();
        if n == 0 || rows.iter().any(|r| r.len() != n) {
            return None;
        }
        let joined = crate::typeops::tuple_type(
            (0..n)
                .map(|k| Ty::union(rows.iter().map(|r| r[k])))
                .collect(),
        );
        ty.members()
            .into_iter()
            .all(|m| self.can_coerce_to(m, joined))
            .then_some(joined)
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
        if let Some(x) = self.assign_array_literal(ctx, pattern, value, span) {
            return x;
        }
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

    /// `[a, b] = [x, y]` with variables: each value checked against its
    /// variable's type (as TypeScript types the literal by the pattern:
    /// `[outcome, note] = ["abort", "low"]` for `outcome: Outcome`), all
    /// evaluated before any is assigned.
    fn assign_array_literal(
        &mut self,
        ctx: &mut FnCtx,
        pattern: &ast::Pattern,
        value: &ast::Expr,
        span: Span,
    ) -> Option<hir::Expr> {
        let (
            ast::Pattern::Array {
                elems, rest: None, ..
            },
            ast::ExprKind::Array(items),
        ) = (pattern, &value.kind)
        else {
            return None;
        };
        if elems.len() != items.len()
            || items
                .iter()
                .any(|x| matches!(x.kind, ast::ExprKind::Spread(_)))
        {
            return None;
        }
        let mut targets = Vec::new();
        for el in elems {
            let Some(ast::PatElem {
                pattern: ast::Pattern::Target(t),
                default: None,
            }) = el
            else {
                return None;
            };
            let ast::ExprKind::Ident(id) = &t.kind else {
                return None;
            };
            let ty = match self.resolve_name(ctx, &id.name)? {
                Binding::Local { id, .. } => ctx.locals[id.0 as usize].ty,
                Binding::Global { id, .. } => self.globals[id.0 as usize].ty?,
                Binding::Captured(i) => ctx.captures[i as usize].ty,
                _ => return None,
            };
            targets.push((t, ty));
        }
        let mut stmts = Vec::new();
        let mut temps = Vec::new();
        for (item, (_, ty)) in items.iter().zip(&targets) {
            let v = self.check_expr_coerce(ctx, item, *ty);
            temps.push(self.bind_temp(ctx, v, &mut stmts));
        }
        for ((target, _), tmp) in targets.iter().zip(&temps) {
            let assign = e(
                ast::ExprKind::Assign {
                    op: None,
                    target: Box::new((*target).clone()),
                    value: Box::new(tmp.clone()),
                },
                span,
            );
            let x = self.check_expr(ctx, &assign, None);
            stmts.push(hir::Stmt::Expr(x));
        }
        let value = self.check_expr(ctx, &e(ast::ExprKind::Array(temps), span), None);
        let ty = value.ty;
        Some(hir::Expr {
            kind: ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        })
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
            // (Its names declared, as errors, so that their uses report
            // nothing more.)
            if let Mode::Declare(_) = mode {
                let mut targets = Vec::new();
                pattern_targets(pattern, &mut targets);
                for t in targets {
                    self.bind(ctx, mode, t, src, out);
                }
            }
            return;
        }
        match pattern {
            ast::Pattern::Target(target) => self.bind(ctx, mode, target, src, out),
            ast::Pattern::Array { elems, rest, span } => {
                let span = *span;
                // A union of tuples of one length (rows `as const`): as the
                // tuple of the unions of their elements.
                if let Some(joined) = self.joined_tuple(src_ty) {
                    let v = self.check_expr(ctx, src, None);
                    let v = self.coerce(v, joined);
                    let tmp = self.bind_temp(ctx, v, out);
                    self.destructure(ctx, mode, pattern, &tmp, joined, out);
                    return;
                }
                // A tuple: its elements are fields; apply `el.default` when the
                // element may be `undefined` (e.g. optional tuple elements).
                if let Some(tys) = crate::typeops::tuple_elems(src_ty) {
                    if elems.len() > tys.len() {
                        self.error(
                            codes::NOT_IMPLEMENTED,
                            "tuple pattern has more elements than the tuple",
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
                    if let Some(rest) = rest {
                        let tail_start = elems.len();
                        let tail_expr = if tail_start == tys.len() {
                            e(
                                ast::ExprKind::ConstAssert(Box::new(e(
                                    ast::ExprKind::Array(Vec::new()),
                                    span,
                                ))),
                                span,
                            )
                        } else {
                            let props: Vec<(ast::Ident, ast::Expr)> = (tail_start..tys.len())
                                .enumerate()
                                .map(|(j, i)| {
                                    (
                                        ident(&j.to_string(), span),
                                        index(src, number(i, span), span),
                                    )
                                })
                                .collect();
                            e(ast::ExprKind::Object(props), span)
                        };
                        self.destructure_part(ctx, mode, rest, &tail_expr, out);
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
                                    ty: Some(ast::TypeExpr::Internal(Ty::I32.to_raw(), span)),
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
                    if let Some(val_ty) = src_ty.dict_value() {
                        // `const { a, ...rest } = dict`: copy all remaining
                        // keys into a fresh dictionary.
                        self.temps += 1;
                        let rname = format!("#drest{}", self.temps);
                        let dict_ty = Ty::dict(val_ty);
                        let local = ctx.add_local(&rname, dict_ty);
                        ctx.scopes.last_mut().expect("scope").insert(
                            rname.clone(),
                            Binding::Local {
                                id: local,
                                mutable: false,
                            },
                        );
                        out.push(hir::Stmt::Let {
                            local,
                            init: hir::Expr {
                                kind: ExprKind::DictNew(Vec::new()),
                                ty: dict_ty,
                                span,
                            },
                        });
                        let kname = format!("#dk{}", self.temps);
                        let raw_val = index(src, name_expr(&kname, span), span);
                        let copied_val = if val_ty.is_nullable() {
                            raw_val
                        } else {
                            e(ast::ExprKind::NonNull(Box::new(raw_val)), span)
                        };
                        let assign = stmt(
                            ast::StmtKind::Expr(e(
                                ast::ExprKind::Assign {
                                    op: None,
                                    target: Box::new(index(
                                        &name_expr(&rname, span),
                                        name_expr(&kname, span),
                                        span,
                                    )),
                                    value: Box::new(copied_val),
                                },
                                span,
                            )),
                            span,
                        );
                        let mut loop_body = assign;
                        for (k, _) in props {
                            let ne = e(
                                ast::ExprKind::Binary {
                                    op: ast::BinaryOp::Ne,
                                    lhs: Box::new(name_expr(&kname, span)),
                                    rhs: Box::new(e(ast::ExprKind::Str(k.name.clone()), span)),
                                },
                                span,
                            );
                            loop_body = stmt(
                                ast::StmtKind::If {
                                    cond: ne,
                                    then: Box::new(loop_body),
                                    else_: None,
                                },
                                span,
                            );
                        }
                        let loop_stmt = stmt(
                            ast::StmtKind::ForIn {
                                kind: ast::LetKind::Const,
                                name: ident(&kname, span),
                                object: src.clone(),
                                body: Box::new(loop_body),
                            },
                            span,
                        );
                        self.check_stmt(ctx, &loop_stmt, out);
                        self.destructure_part(ctx, mode, rest, &name_expr(&rname, span), out);
                        return;
                    }
                    // Of a union of object types: the rest of the member it
                    // is (`tag === "path" ? { d } : { cx, cy, r }`), see
                    // `member_split`.
                    if self.static_fields(src_ty).is_none() {
                        if let Some(split) = self.member_split(ctx, src) {
                            let saved = ctx.narrow.clone();
                            let mut parts = Vec::new();
                            let mut types = Vec::new();
                            for (test, facts) in split {
                                let m = facts[0].1;
                                let fields = self.fields_of(m).unwrap_or_default();
                                let fs: Vec<(String, Ty)> = fields
                                    .into_iter()
                                    .filter(|f| !props.iter().any(|(k, _)| k.name == f.0))
                                    .collect();
                                let object = e(
                                    ast::ExprKind::Object(
                                        fs.iter()
                                            .map(|f| (ident(&f.0, span), member(src, &f.0, span)))
                                            .collect(),
                                    ),
                                    span,
                                );
                                self.apply_facts(ctx, &facts);
                                let ty = Ty::object(fs);
                                let value = self.check_expr_coerce(ctx, &object, ty);
                                ctx.narrow = saved.clone();
                                types.push(ty);
                                parts.push((test, value));
                            }
                            let union = Ty::union(types);
                            let (_, last) = parts.pop().expect("members");
                            let last = self.coerce(last, union);
                            let value =
                                parts.into_iter().rev().fold(last, |else_, (test, then)| {
                                    let then = self.coerce(then, union);
                                    hir::Expr {
                                        kind: ExprKind::Cond {
                                            cond: Box::new(test.expect("a member's test")),
                                            then: Box::new(then),
                                            else_: Box::new(else_),
                                        },
                                        ty: union,
                                        span,
                                    }
                                });
                            let tmp = self.bind_temp(ctx, value, out);
                            self.destructure_part(ctx, mode, rest, &tmp, out);
                            return;
                        }
                    }
                    let Some(fields) = self.static_fields(src_ty) else {
                        self.error(
                            codes::NOT_IMPLEMENTED,
                            format!("the rest of a `{src_ty}` value cannot be taken"),
                            span,
                        );
                        return;
                    };
                    let names: Vec<String> = fields
                        .into_iter()
                        .filter(|f| !props.iter().any(|(k, _)| &k.name == f))
                        .collect();
                    let remaining = names
                        .iter()
                        .map(|f| (ident(f, span), member(src, f, span)))
                        .collect();
                    let object = e(ast::ExprKind::Object(remaining), span);
                    // (Of the properties' own types: `number | "auto"` stays.)
                    let types = self.fields_of(src_ty).unwrap_or_default();
                    let typed: Option<Vec<(String, Ty)>> = names
                        .iter()
                        .map(|n| types.iter().find(|f| f.0 == *n).map(|f| (n.clone(), f.1)))
                        .collect();
                    match typed {
                        Some(fs) if !fs.is_empty() => {
                            let value = self.check_expr_coerce(ctx, &object, Ty::object(fs));
                            let tmp = self.bind_temp(ctx, value, out);
                            self.destructure_part(ctx, mode, rest, &tmp, out);
                        }
                        _ => self.destructure_part(ctx, mode, rest, &object, out),
                    }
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
        // (With the properties read through accessors: a property is one
        // when a getter of its name exists anywhere, see `accessor_names`.)
        self.members_of(ty).map(|m| {
            let mut names: Vec<String> = m.fields.iter().map(|f| f.0.clone()).collect();
            for (n, _, _) in &m.methods {
                if let Some(p) = n.strip_prefix("get#") {
                    if !names.iter().any(|x| x == p) {
                        names.push(p.to_string());
                    }
                }
            }
            names
        })
    }

    /// An array literal with spread elements: a new array, then each part
    /// pushed in order.
    /// `array.push(a, ...xs, b)` (`obj` the array, of elements `elem`): the
    /// arguments evaluated first, then pushed in order, the spread ones one
    /// by one; the new length.
    pub(crate) fn push_spread(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        elem: Ty,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let mut stmts = Vec::new();
        let bind = |c: &mut Self, ctx: &mut FnCtx, init: hir::Expr, stmts: &mut Vec<hir::Stmt>| {
            c.temps += 1;
            let name = format!("#pushing{}", c.temps);
            let local = ctx.add_local(&name, init.ty);
            ctx.scopes.last_mut().expect("scope").insert(
                name.clone(),
                Binding::Local {
                    id: local,
                    mutable: false,
                },
            );
            stmts.push(hir::Stmt::Let { local, init });
            name
        };
        let array = bind(self, ctx, obj, &mut stmts);
        let mut parts = Vec::new();
        for a in args {
            match &a.kind {
                // (Checked for an array of the elements, as the context of
                // what it builds: `...xs.map((x) => ({ .. }))`.)
                ast::ExprKind::Spread(inner) => {
                    let v = self.check_expr(ctx, inner, Some(Ty::array(elem)));
                    let name = bind(self, ctx, v, &mut stmts);
                    parts.push((true, name_expr(&name, a.span)));
                }
                _ => {
                    let v = self.check_expr_coerce(ctx, a, elem);
                    let name = bind(self, ctx, v, &mut stmts);
                    parts.push((false, name_expr(&name, a.span)));
                }
            }
        }
        let push = |x: ast::Expr| {
            stmt(
                ast::StmtKind::Expr(e(
                    ast::ExprKind::Call {
                        optional: false,
                        callee: Box::new(member(&name_expr(&array, span), "push", span)),
                        type_args: Vec::new(),
                        args: vec![x],
                    },
                    span,
                )),
                span,
            )
        };
        for (spread, x) in parts {
            if spread {
                self.temps += 1;
                let each = format!("#x{}", self.temps);
                let s = stmt(
                    ast::StmtKind::ForOf {
                        kind: ast::LetKind::Const,
                        name: ident(&each, span),
                        iterable: x,
                        body: Box::new(push(name_expr(&each, span))),
                        is_await: false,
                    },
                    span,
                );
                self.check_stmt(ctx, &s, &mut stmts);
            } else {
                self.check_stmt(ctx, &push(x), &mut stmts);
            }
        }
        let length = self.check_expr(ctx, &member(&name_expr(&array, span), "length", span), None);
        let ty = length.ty;
        hir::Expr {
            kind: ExprKind::Seq {
                stmts,
                value: Box::new(length),
            },
            ty,
            span,
        }
    }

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
        let from_expected = expected
            .map(crate::expr::one_array_of)
            .and_then(|t| t.elem());
        let elem_ty = match from_expected {
            Some(t) => t,
            None => {
                let mut common: Option<Ty> = None;
                for item in items {
                    let probe = match &item.kind {
                        ast::ExprKind::Spread(inner) => inner,
                        _ => item,
                    };
                    let (t, new_diags) = self.speculate(|c| c.check_expr(ctx, probe, None).ty);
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
                    // (Checked for an array of the expected elements, as the
                    // context of what it builds: `...xs.map((x) => ({ .. }))`.)
                    let iterable = match from_expected {
                        Some(_) if !matches!(inner.kind, ast::ExprKind::Ident(_)) => {
                            let v = self.check_expr(ctx, inner, Some(array_ty));
                            self.temps += 1;
                            let tmp = format!("#spreading{}", self.temps);
                            let l = ctx.add_local(&tmp, v.ty);
                            ctx.scopes.last_mut().expect("scope").insert(
                                tmp.clone(),
                                Binding::Local {
                                    id: l,
                                    mutable: false,
                                },
                            );
                            stmts.push(hir::Stmt::Let { local: l, init: v });
                            name_expr(&tmp, inner.span)
                        }
                        _ => (**inner).clone(),
                    };
                    self.temps += 1;
                    let x = format!("#x{}", self.temps);
                    let each = stmt(
                        ast::StmtKind::ForOf {
                            kind: ast::LetKind::Const,
                            name: ident(&x, span),
                            iterable,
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

    /// Builds a `Record<string, V>` dictionary from object entries that
    /// include a spread of a dictionary or dynamic computed keys.
    pub(crate) fn build_dict_literal(
        &mut self,
        ctx: &mut FnCtx,
        entries: &[ast::ObjEntry],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // (Of a union, `"live" | Record<string, V>`, its one dictionary.)
        let mut val_ty = expected.and_then(|t| {
            let dicts: Vec<Ty> = t
                .members()
                .into_iter()
                .filter_map(|m| m.dict_value())
                .collect();
            match dicts[..] {
                [v] => Some(v),
                _ => None,
            }
        });
        // (The expected value type stays: the values are converted to it.)
        let fixed = val_ty.is_some();
        let mut stmts = Vec::new();
        // Pre-evaluate spreads and values to determine common value type when
        // no `Record<string, V>` expected type is given.
        enum EvalEntry {
            /// A dictionary, and whether it may be `null` or `undefined` (as
            /// TypeScript allows, spreading nothing then).
            SpreadDict(ast::Expr, bool),
            SpreadStatic(ast::Expr, Vec<String>),
            Named(String, hir::Expr, Span),
            Computed(hir::Expr, hir::Expr, Span),
        }
        let mut evals = Vec::with_capacity(entries.len());
        for en in entries {
            match en {
                ast::ObjEntry::Spread(v) => {
                    let (src, ty) = self.pattern_temp(ctx, v, None, &mut stmts);
                    let nullable = ty.is_nullable() && ty.dict_value().is_none();
                    let dict = if nullable {
                        ty.non_null().dict_value()
                    } else {
                        ty.dict_value()
                    };
                    if let Some(dv) = dict {
                        if !fixed {
                            val_ty = Some(match val_ty {
                                Some(cur) => crate::typeops::common_type(cur, dv),
                                None => dv,
                            });
                        }
                        evals.push(EvalEntry::SpreadDict(src, nullable));
                    } else if let Some(fields) = self.static_fields(ty) {
                        if let Some(fmap) = self.fields_of(ty) {
                            for (_, ft) in fmap.into_iter().filter(|_| !fixed) {
                                val_ty = Some(match val_ty {
                                    Some(cur) => crate::typeops::common_type(cur, ft),
                                    None => ft,
                                });
                            }
                        }
                        evals.push(EvalEntry::SpreadStatic(src, fields));
                    } else if ty != Ty::Error {
                        self.error(
                            codes::NOT_IMPLEMENTED,
                            format!("spreading a value of type `{ty}` is not implemented yet"),
                            v.span,
                        );
                        return crate::expr::error_expr(span);
                    }
                }
                ast::ObjEntry::Named(k, v) => {
                    let e = self.check_expr(ctx, v, val_ty);
                    if e.ty != Ty::Error && !fixed {
                        val_ty = Some(match val_ty {
                            Some(cur) => crate::typeops::common_type(cur, e.ty),
                            None => e.ty,
                        });
                    }
                    evals.push(EvalEntry::Named(k.name.clone(), e, k.span));
                }
                ast::ObjEntry::Computed(k, v) => {
                    let ke = self.check_dict_key(ctx, k);
                    let ve = self.check_expr(ctx, v, val_ty);
                    if ve.ty != Ty::Error && !fixed {
                        val_ty = Some(match val_ty {
                            Some(cur) => crate::typeops::common_type(cur, ve.ty),
                            None => ve.ty,
                        });
                    }
                    evals.push(EvalEntry::Computed(ke, ve, v.span));
                }
            }
        }
        let Some(vty) = val_ty.filter(|t| *t != Ty::Error) else {
            return crate::expr::error_expr(span);
        };
        let dict_ty = Ty::dict(vty);
        self.temps += 1;
        let dname = format!("#dict{}", self.temps);
        let local = ctx.add_local(&dname, dict_ty);
        ctx.scopes.last_mut().expect("scope").insert(
            dname.clone(),
            Binding::Local {
                id: local,
                mutable: false,
            },
        );
        stmts.push(hir::Stmt::Let {
            local,
            init: hir::Expr {
                kind: ExprKind::DictNew(Vec::new()),
                ty: dict_ty,
                span,
            },
        });
        let dref = || hir::Expr {
            kind: ExprKind::Load(hir::Place::Local(local)),
            ty: dict_ty,
            span,
        };
        for ev in evals {
            match ev {
                EvalEntry::SpreadDict(src, nullable) => {
                    self.temps += 1;
                    let kname = format!("#dk{}", self.temps);
                    let raw_val = index(&src, name_expr(&kname, span), span);
                    let copied_val = if vty.is_nullable() {
                        raw_val
                    } else {
                        e(ast::ExprKind::NonNull(Box::new(raw_val)), span)
                    };
                    let assign = stmt(
                        ast::StmtKind::Expr(e(
                            ast::ExprKind::Assign {
                                op: None,
                                target: Box::new(index(
                                    &name_expr(&dname, span),
                                    name_expr(&kname, span),
                                    span,
                                )),
                                value: Box::new(copied_val),
                            },
                            span,
                        )),
                        span,
                    );
                    let not_null = e(
                        ast::ExprKind::Binary {
                            op: ast::BinaryOp::LooseNe,
                            lhs: Box::new(src.clone()),
                            rhs: Box::new(e(ast::ExprKind::Null, span)),
                        },
                        span,
                    );
                    let mut loop_stmt = stmt(
                        ast::StmtKind::ForIn {
                            kind: ast::LetKind::Const,
                            name: ident(&kname, span),
                            object: src,
                            body: Box::new(assign),
                        },
                        span,
                    );
                    if nullable {
                        loop_stmt = stmt(
                            ast::StmtKind::If {
                                cond: not_null,
                                then: Box::new(loop_stmt),
                                else_: None,
                            },
                            span,
                        );
                    }
                    self.check_stmt(ctx, &loop_stmt, &mut stmts);
                }
                EvalEntry::SpreadStatic(src, fields) => {
                    for f in fields {
                        let fv = self.check_expr_coerce(ctx, &member(&src, &f, span), vty);
                        stmts.push(hir::Stmt::Expr(hir::Expr {
                            kind: ExprKind::DictSet {
                                dict: Box::new(dref()),
                                key: Box::new(hir::Expr {
                                    kind: ExprKind::Const(hir::Const::Str(f)),
                                    ty: Ty::Str,
                                    span,
                                }),
                                value: Box::new(fv),
                            },
                            ty: vty,
                            span,
                        }));
                    }
                }
                EvalEntry::Named(k, ve, sp) => {
                    let ve = self.coerce_value(ctx, ve, vty);
                    stmts.push(hir::Stmt::Expr(hir::Expr {
                        kind: ExprKind::DictSet {
                            dict: Box::new(dref()),
                            key: Box::new(hir::Expr {
                                kind: ExprKind::Const(hir::Const::Str(k)),
                                ty: Ty::Str,
                                span: sp,
                            }),
                            value: Box::new(ve),
                        },
                        ty: vty,
                        span: sp,
                    }));
                }
                EvalEntry::Computed(ke, ve, sp) => {
                    let ve = self.coerce_value(ctx, ve, vty);
                    stmts.push(hir::Stmt::Expr(hir::Expr {
                        kind: ExprKind::DictSet {
                            dict: Box::new(dref()),
                            key: Box::new(ke),
                            value: Box::new(ve),
                        },
                        ty: vty,
                        span: sp,
                    }));
                }
            }
        }
        hir::Expr {
            kind: ExprKind::Seq {
                stmts,
                value: Box::new(dref()),
            },
            ty: dict_ty,
            span,
        }
    }

    /// The properties of an object literal with spread elements (named
    /// `...` in the property list): each spread value is copied field by
    /// field (later properties win). Returns the plain property list and
    /// the statements evaluating the spread values.
    /// The expected type of spread operand `value` (object literals, also
    /// as branches of conditionals) in an object literal of expected type
    /// `t`: the properties of `t` the literals give, all optional.
    fn spread_context(&mut self, value: &ast::Expr, t: Ty) -> Option<Ty> {
        // (A branch of a conditional expression that is no literal, a call:
        // no properties named, the literal branches given the context.)
        fn keys(e: &ast::Expr, out: &mut Vec<String>) -> bool {
            match &e.kind {
                ast::ExprKind::Cond { then, else_, .. } => {
                    let leaf = |x: &ast::Expr| {
                        matches!(
                            x.kind,
                            ast::ExprKind::Object(_) | ast::ExprKind::Cond { .. }
                        )
                    };
                    (!leaf(then) || keys(then, out)) && (!leaf(else_) || keys(else_, out))
                }
                ast::ExprKind::Object(props) => {
                    for (k, _) in props {
                        if k.name == "..." {
                            return false;
                        }
                        if !out.contains(&k.name) {
                            out.push(k.name.clone());
                        }
                    }
                    true
                }
                _ => false,
            }
        }
        let mut names = Vec::new();
        if !keys(value, &mut names) || names.is_empty() {
            return None;
        }
        // (Of a union, its one object type: `ViewStyle` of `false |
        // ViewStyle | ViewStyle[] | null`.)
        let objs: Vec<Ty> = t
            .members()
            .into_iter()
            .filter(|m| m.is_structural() && m.elem().is_none())
            .collect();
        let [t] = objs[..] else {
            return None;
        };
        let fields = self.fields_of(t)?;
        let props = names
            .into_iter()
            .map(|n| {
                let (_, ft) = fields.iter().find(|f| f.0 == n)?;
                Some((n, Ty::union([*ft, Ty::Undefined])))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Ty::object(props))
    }

    pub(crate) fn expand_object_spread(
        &mut self,
        ctx: &mut FnCtx,
        props: &[(ast::Ident, ast::Expr)],
        expected: Option<Ty>,
        out: &mut Vec<hir::Stmt>,
        dynamic: &mut Vec<DynSpread>,
    ) -> Option<Vec<(ast::Ident, ast::Expr)>> {
        let mut plain: Vec<(ast::Ident, ast::Expr)> = Vec::new();
        // (The names written, in order: those after a spread of unknown
        // properties are not copied from it.)
        let mut written: Vec<String> = Vec::new();
        for (key, value) in props {
            if key.name != "..." {
                plain.retain(|(k, _)| k.name != key.name);
                plain.push((key.clone(), value.clone()));
                written.push(key.name.clone());
                continue;
            }
            // `...(c && o)` spreads `o` or a falsy value (no properties: a
            // falsy string is empty): the same as `...(c ? o : undefined)`.
            fn and_to_cond(x: &ast::Expr) -> Option<ast::Expr> {
                match &x.kind {
                    ast::ExprKind::Logical {
                        op: ast::LogicalOp::And,
                        lhs,
                        rhs,
                    } => Some(e(
                        ast::ExprKind::Cond {
                            cond: lhs.clone(),
                            then: Box::new(and_to_cond(rhs).unwrap_or_else(|| (**rhs).clone())),
                            else_: Box::new(e(
                                ast::ExprKind::Ident(ident("undefined", x.span)),
                                x.span,
                            )),
                        },
                        x.span,
                    )),
                    ast::ExprKind::Cond { cond, then, else_ } => {
                        let (t, f) = (and_to_cond(then), and_to_cond(else_));
                        (t.is_some() || f.is_some()).then(|| {
                            e(
                                ast::ExprKind::Cond {
                                    cond: cond.clone(),
                                    then: Box::new(t.unwrap_or_else(|| (**then).clone())),
                                    else_: Box::new(f.unwrap_or_else(|| (**else_).clone())),
                                },
                                x.span,
                            )
                        })
                    }
                    _ => None,
                }
            }
            let rewritten = and_to_cond(value);
            let value = rewritten.as_ref().unwrap_or(value);
            // Object literals spread (`...(c ? {} : { s: "solid" })`) take
            // the properties they give from the enclosing literal's
            // expected type, as in TypeScript (literal types kept).
            let context = expected.and_then(|t| self.spread_context(value, t));
            let (src, ty) = match context {
                Some(t) => {
                    // (Converted when all are literals; with a call among
                    // them only checked with the context, their types kept.)
                    fn literals(e: &ast::Expr) -> bool {
                        match &e.kind {
                            ast::ExprKind::Object(_) => true,
                            ast::ExprKind::Cond { then, else_, .. } => {
                                literals(then) && literals(else_)
                            }
                            _ => false,
                        }
                    }
                    let e = if literals(value) {
                        self.check_expr_coerce(ctx, value, t)
                    } else {
                        self.check_expr(ctx, value, Some(t))
                    };
                    let ty = e.ty;
                    (self.bind_temp(ctx, e, out), ty)
                }
                None => self.pattern_temp(ctx, value, None, out),
            };
            // Each property of the value's type (of any member of a union;
            // `undefined` / `null` spread nothing), read when the value has
            // it (else `undefined`).
            let objs: Vec<Ty> = ty
                .members()
                .into_iter()
                .filter(|m| !m.is_nullish())
                .collect();
            // A value of a type without known properties (`object`,
            // `unknown`, maybe with `{}`): its own properties copied at run
            // time, into the new object's dynamic area (design doc 11.17).
            let unknown = |m: &Ty| m.is_dynamic() || *m == Ty::AnyObject;
            if objs.iter().any(unknown)
                && objs
                    .iter()
                    .all(|m| unknown(m) || self.static_fields(*m).is_some_and(|f| f.is_empty()))
            {
                self.perf(
                    codes::PERF_OPEN_IFACE,
                    format!(
                        "spreading a value of type `{ty}`: its properties are copied by name at run time"
                    ),
                    value.span,
                    "give the value an object type",
                );
                dynamic.push(DynSpread {
                    src,
                    after: written.len(),
                    skip: Vec::new(),
                });
                continue;
            }
            let per: Option<Vec<Vec<(String, Ty)>>> = objs
                .iter()
                .map(|m| {
                    let names = self.static_fields(*m)?;
                    let types = self.fields_of(*m).unwrap_or_default();
                    Some(
                        names
                            .into_iter()
                            .filter_map(|n| {
                                let t = types
                                    .iter()
                                    .find(|f| f.0 == n)
                                    .map(|f| f.1)
                                    .unwrap_or(Ty::Undefined);
                                // Accessors and methods of a literal's
                                // shape (`get#x#fn`, `m#fn`): the getter's
                                // value, the method; setters copy nothing.
                                match n.strip_suffix("#fn") {
                                    Some(s) if s.starts_with("set#") => None,
                                    Some(s) => match s.strip_prefix("get#") {
                                        Some(p) => {
                                            let ret = t.signature().map(|(_, r)| r)?;
                                            Some((p.to_string(), ret))
                                        }
                                        None => Some((s.to_string(), t)),
                                    },
                                    None => Some((n, t)),
                                }
                            })
                            .collect(),
                    )
                })
                .collect();
            let (Some(per), false) = (per, objs.is_empty()) else {
                if ty != Ty::Error {
                    self.error(
                        codes::NOT_IMPLEMENTED,
                        format!("spreading a value of type `{ty}` is not implemented yet"),
                        value.span,
                    );
                }
                return None;
            };
            let nullable = objs.len() < ty.members().len();
            // (Properties the expected object type does not have are not
            // copied: as in TypeScript, spread ones are not excess.)
            // (Of a union, its one object type: `ViewStyle` of `false |
            // ViewStyle | ViewStyle[] | null`.)
            let wanted = expected
                .and_then(|t| {
                    let objs: Vec<Ty> = t
                        .members()
                        .into_iter()
                        .filter(|m| m.is_structural() && m.elem().is_none())
                        .collect();
                    match objs[..] {
                        [o] => Some(o),
                        _ => None,
                    }
                })
                .filter(|t| t.dict_value().is_none())
                .and_then(|t| self.fields_of(t));
            let mut names: Vec<String> = Vec::new();
            for fs in &per {
                for (f, _) in fs {
                    let known = wanted.as_ref().is_none_or(|w| w.iter().any(|x| x.0 == *f));
                    if known && !names.contains(f) {
                        names.push(f.clone());
                    }
                }
            }
            let sp = value.span;
            let undef = || e(ast::ExprKind::Ident(ident("undefined", sp)), sp);
            for f in names {
                let everywhere = per.iter().all(|fs| fs.iter().any(|(n, _)| *n == f));
                let optional = per.iter().any(|fs| {
                    fs.iter()
                        .any(|(n, t)| *n == f && t.members().contains(&Ty::Undefined))
                });
                let read = if everywhere && !nullable {
                    member(&src, &f, sp)
                } else if everywhere {
                    let link = e(
                        ast::ExprKind::Member {
                            object: Box::new(src.clone()),
                            property: ident(&f, sp),
                            optional: true,
                        },
                        sp,
                    );
                    e(ast::ExprKind::Chain(Box::new(link)), sp)
                } else {
                    let has = e(
                        ast::ExprKind::Binary {
                            op: ast::BinaryOp::In,
                            lhs: Box::new(e(ast::ExprKind::Str(f.clone()), sp)),
                            rhs: Box::new(src.clone()),
                        },
                        sp,
                    );
                    let cond = if nullable {
                        let not_null = e(
                            ast::ExprKind::Binary {
                                op: ast::BinaryOp::LooseNe,
                                lhs: Box::new(src.clone()),
                                rhs: Box::new(e(ast::ExprKind::Null, sp)),
                            },
                            sp,
                        );
                        e(
                            ast::ExprKind::Logical {
                                op: ast::LogicalOp::And,
                                lhs: Box::new(not_null),
                                rhs: Box::new(has),
                            },
                            sp,
                        )
                    } else {
                        has
                    };
                    e(
                        ast::ExprKind::Cond {
                            cond: Box::new(cond),
                            then: Box::new(member(&src, &f, sp)),
                            else_: Box::new(undef()),
                        },
                        sp,
                    )
                };
                // A property the value may lack (optional, or missing in
                // some member) keeps an earlier value of that name when it
                // reads `undefined` (object types do not record whether an
                // optional property is present).
                let prior = plain.iter().position(|(k, _)| k.name == f);
                let read = match prior {
                    Some(i) if optional || !everywhere || nullable => {
                        let (_, p) = plain.remove(i);
                        let has_null = per.iter().any(|fs| {
                            fs.iter()
                                .any(|(n, t)| *n == f && t.members().contains(&Ty::Null))
                        });
                        if has_null {
                            // (`null` is a value: only `undefined` keeps
                            // the earlier one.)
                            let defined = e(
                                ast::ExprKind::Binary {
                                    op: ast::BinaryOp::Ne,
                                    lhs: Box::new(read.clone()),
                                    rhs: Box::new(undef()),
                                },
                                sp,
                            );
                            e(
                                ast::ExprKind::Cond {
                                    cond: Box::new(defined),
                                    then: Box::new(read),
                                    else_: Box::new(p),
                                },
                                sp,
                            )
                        } else {
                            e(
                                ast::ExprKind::Logical {
                                    op: ast::LogicalOp::Coalesce,
                                    lhs: Box::new(read),
                                    rhs: Box::new(p),
                                },
                                sp,
                            )
                        }
                    }
                    _ => read,
                };
                plain.retain(|(k, _)| k.name != f);
                plain.push((ident(&f, sp), read));
                written.push(f.clone());
            }
        }
        for d in dynamic.iter_mut() {
            d.skip = written[d.after..].to_vec();
            d.skip.dedup();
        }
        Some(plain)
    }
}

/// A spread of a value of a type without known properties (see
/// `expand_object_spread`): `src` (its temporary) copied into the new
/// object at run time, except the names `skip` written after it.
pub(crate) struct DynSpread {
    pub(crate) src: ast::Expr,
    after: usize,
    pub(crate) skip: Vec<String>,
}

/// The names (targets) a pattern declares.
fn pattern_targets<'a>(p: &'a ast::Pattern, out: &mut Vec<&'a ast::Expr>) {
    match p {
        ast::Pattern::Target(t) => out.push(t),
        ast::Pattern::Array { elems, rest, .. } => {
            for el in elems.iter().flatten() {
                pattern_targets(&el.pattern, out);
            }
            if let Some(r) = rest {
                pattern_targets(r, out);
            }
        }
        ast::Pattern::Object { props, rest, .. } => {
            for (_, el) in props {
                pattern_targets(&el.pattern, out);
            }
            if let Some(r) = rest {
                pattern_targets(r, out);
            }
        }
    }
}
