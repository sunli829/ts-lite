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

use crate::{
    diagnostics::{
        codes,
        map::HashSet,
        names::{own_method, MemberName},
        Span,
    },
    hir::{self as hir, ExprKind, Ty},
    syntax::ast,
    types::{
        hir_build::{error_expr, mk, seq},
        narrow::{Base, NKey},
        Binding, Checker, FnCtx,
    },
};

/// Whether parts of a pattern are declared or assigned.
#[derive(Clone, Copy)]
pub(crate) enum Mode {
    Declare(ast::LetKind),
    Assign,
}

pub(crate) fn e(kind: ast::ExprKind, span: Span) -> ast::Expr {
    ast::Expr { kind, span }
}

/// A call of the prelude's function `name`.
pub(crate) fn prelude_call(name: &str, args: Vec<ast::Expr>, span: Span) -> ast::Expr {
    let callee = ast::ExprKind::Ident(ast::Ident::prelude(name, span));
    let call = ast::ExprKind::Call {
        callee: Box::new(e(callee, span)),
        type_args: Vec::new(),
        args,
        optional: false,
    };
    e(call, span)
}

pub(crate) fn ident(name: &str, span: Span) -> ast::Ident {
    ast::Ident {
        name: name.to_string(),
        span,
    }
}

/// `init` of a declaration of the object `pattern`, when what it may be is
/// `{}` (`re.exec(s) ?? {}`): with the properties read, which are
/// `undefined`, in that object.
fn with_missing(pattern: &ast::Pattern, init: &ast::Expr) -> Option<ast::Expr> {
    let ast::Pattern::Object {
        props, rest: None, ..
    } = pattern
    else {
        return None;
    };
    let fill = |x: &ast::Expr| {
        let empty = matches!(&x.kind, ast::ExprKind::Object(have) if have.is_empty());
        empty.then(|| {
            let named = props.iter().filter(|p| p.1.key.is_none());
            let missing = |p: &(ast::Ident, _)| (p.0.clone(), name_expr("undefined", x.span));
            let object = ast::ExprKind::Object(named.map(missing).collect());
            // (Of a type of its own, not that of the other value.)
            let own = ast::ExprKind::ConstAssert(Box::new(e(object, x.span)));
            let own = ast::ExprKind::Satisfies {
                expr: Box::new(e(own, x.span)),
                ty: ast::TypeExpr::Internal(Ty::Unknown.to_raw(), x.span),
            };
            Box::new(e(own, x.span))
        })
    };
    let kind = match &init.kind {
        ast::ExprKind::Logical { op, lhs, rhs } => ast::ExprKind::Logical {
            op: *op,
            lhs: lhs.clone(),
            rhs: fill(rhs)?,
        },
        ast::ExprKind::Cond { cond, then, else_ } => {
            let (a, b) = (fill(then), fill(else_));
            if a.is_none() && b.is_none() {
                return None;
            }
            ast::ExprKind::Cond {
                cond: cond.clone(),
                then: a.unwrap_or_else(|| then.clone()),
                else_: b.unwrap_or_else(|| else_.clone()),
            }
        }
        _ => return None,
    };
    Some(e(kind, init.span))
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

/// Whether nothing in the function assigns variable `name`.
fn unassigned(ctx: &FnCtx, name: &str) -> bool {
    let assigned = ctx.assigned_names.as_ref();
    assigned.is_some_and(|a| !a.contains(name)) && !ctx.assigned.by_closure(name)
}

/// Whether `object`, which may be `null` or `undefined` when `nullable`, has
/// property `name`.
fn has_property(object: &ast::Expr, name: &str, nullable: bool, span: Span) -> ast::Expr {
    let has = e(
        ast::ExprKind::Binary {
            op: ast::BinaryOp::In,
            lhs: Box::new(e(ast::ExprKind::Str(name.to_string()), span)),
            rhs: Box::new(object.clone()),
        },
        span,
    );
    match nullable {
        true => unless_null(object, has, span),
        false => has,
    }
}

/// Whether the value `object`, which may be of any type, has a property
/// `name` of its own.
fn has_own(object: &ast::Expr, name: &str, nullable: bool, span: Span) -> ast::Expr {
    let name = e(ast::ExprKind::Str(name.to_string()), span);
    let has = prelude_call("__hasOwn", vec![object.clone(), name], span);
    match nullable {
        true => unless_null(object, has, span),
        false => has,
    }
}

/// `object != null && test`.
fn unless_null(object: &ast::Expr, test: ast::Expr, span: Span) -> ast::Expr {
    let there = ast::ExprKind::Binary {
        op: ast::BinaryOp::LooseNe,
        lhs: Box::new(object.clone()),
        rhs: Box::new(e(ast::ExprKind::Null, span)),
    };
    e(
        ast::ExprKind::Logical {
            op: ast::LogicalOp::And,
            lhs: Box::new(e(there, span)),
            rhs: Box::new(test),
        },
        span,
    )
}

/// `value as ty`.
fn as_type(value: ast::Expr, ty: Ty) -> ast::Expr {
    let span = value.span;
    let ty = ast::TypeExpr::Internal(ty.to_raw(), span);
    let expr = Box::new(value);
    e(ast::ExprKind::As { expr, ty }, span)
}

/// The properties of an object literal.
type Properties = Vec<(ast::Ident, ast::Expr)>;

impl Checker<'_> {
    /// A new temporary holding `value`, taken apart by a pattern: what is
    /// known of its properties holds for the temporary's (`o.p ??= 1; const
    /// { p } = o`).
    fn pattern_temp(
        &mut self,
        ctx: &mut FnCtx,
        value: &ast::Expr,
        ty: Option<&ast::TypeExpr>,
        out: &mut Vec<hir::Stmt>,
    ) -> (ast::Expr, Ty) {
        let known = match ty {
            None => self.known_within(ctx, value),
            Some(_) => Vec::new(),
        };
        let (temp, ty) = self.object_temp(ctx, value, ty, out);
        if let (false, ast::ExprKind::Ident(name)) = (known.is_empty(), &temp.kind) {
            if let Some(Binding::Local { id, .. }) = self.lookup(ctx, &name.name) {
                let paths = known.into_iter();
                let paths = paths.map(|(p, t)| (NKey::Field(Base::Local(id), p), t));
                ctx.narrow.extend(paths);
            }
        }
        (temp, ty)
    }

    /// A new temporary holding `value` (declared in the current scope), its
    /// properties of the types they are declared with; returns a reference to
    /// it and its type.
    fn object_temp(
        &mut self,
        ctx: &mut FnCtx,
        value: &ast::Expr,
        ty: Option<&ast::TypeExpr>,
        out: &mut Vec<hir::Stmt>,
    ) -> (ast::Expr, Ty) {
        // (`const { slice } = Array.prototype`: its methods are found by the
        // name of the class.)
        if ty.is_none() && self.prototype_class(ctx, value).is_some() {
            return (value.clone(), Ty::AnyObject);
        }
        // (A variable nothing assigns: what its properties turn out to be
        // says what it is.)
        if let (None, Some(t)) = (ty, self.constant_union(ctx, value)) {
            return (value.clone(), t);
        }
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

    /// The type of `e` when it is a local variable of a union type that
    /// nothing assigns.
    fn constant_union(&mut self, ctx: &mut FnCtx, e: &ast::Expr) -> Option<Ty> {
        let ast::ExprKind::Ident(name) = &e.kind else {
            return None;
        };
        let Binding::Local { mutable, .. } = self.lookup(ctx, &name.name)? else {
            return None;
        };
        if mutable && !unassigned(ctx, &name.name) {
            return None;
        }
        let (_, ty) = self.path_of(ctx, e)?;
        (ty.is_union() && !ty.is_dynamic()).then_some(ty)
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
            .map(crate::types::typeops::tuple_elems)
            .collect::<Option<Vec<_>>>()?;
        let n = rows.first()?.len();
        if n == 0 || rows.iter().any(|r| r.len() != n) {
            return None;
        }
        let joined = crate::types::typeops::tuple_type(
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
        let tuple = match ty {
            None => self.literal_tuple(ctx, pattern, init),
            Some(_) => None,
        };
        let ty = ty.or(tuple.as_ref());
        let check = |c: &mut Self, ctx: &mut FnCtx, init: &ast::Expr, out: &mut Vec<hir::Stmt>| {
            let (src, src_ty) = c.pattern_temp(ctx, init, ty, out);
            c.destructure(ctx, Mode::Declare(kind), pattern, &src, src_ty, out);
        };
        let Some(filled) = ty.map_or_else(|| with_missing(pattern, init), |_| None) else {
            return check(self, ctx, init, out);
        };
        let (before, len) = (ctx.clone(), out.len());
        let ((), d) = self.speculate(|c| check(c, ctx, init, out));
        if !d.has_errors() {
            self.diags.extend(d);
            return;
        }
        *ctx = before;
        out.truncate(len);
        check(self, ctx, &filled, out);
    }

    /// The tuple type of array literal `init` taken apart by `pattern`, each
    /// name having the type of its own element (`const [user, count] =
    /// [load(), 1]`): when its elements are of several types.
    fn literal_tuple(
        &mut self,
        ctx: &mut FnCtx,
        pattern: &ast::Pattern,
        init: &ast::Expr,
    ) -> Option<ast::TypeExpr> {
        let (ast::Pattern::Array { elems, .. }, ast::ExprKind::Array(items)) =
            (pattern, &init.kind)
        else {
            return None;
        };
        let spread = |x: &ast::Expr| matches!(x.kind, ast::ExprKind::Spread(_));
        if items.len() < 2 || elems.len() > items.len() || items.iter().any(spread) {
            return None;
        }
        let before = ctx.clone();
        let (types, d) = self.speculate(|c| {
            let of = |x| c.untyped_property(ctx, x, None).ty;
            items.iter().map(of).collect::<Vec<_>>()
        });
        *ctx = before;
        let told = |&t: &Ty| t != Ty::Error && t != Ty::Void && t != Ty::Never;
        if d.has_errors() || !types.iter().all(told) || types.iter().all(|&t| t == types[0]) {
            return None;
        }
        let tuple = crate::types::typeops::tuple_type(types);
        Some(ast::TypeExpr::Internal(tuple.to_raw(), init.span))
    }

    /// `[a, b] = value` as an expression (its value is `value`).
    pub(crate) fn check_assign_pattern(
        &mut self,
        ctx: &mut FnCtx,
        pattern: &ast::Pattern,
        value: &ast::Expr,
        span: Span,
    ) -> hir::Expr {
        if let Some(x) = self.assign_array_literal(ctx, pattern, value, false, span) {
            return x;
        }
        if let Some(filled) = with_missing(pattern, value) {
            let before = ctx.clone();
            let (x, d) = self.speculate(|c| c.assign_pattern(ctx, pattern, value, span));
            if !d.has_errors() {
                self.diags.extend(d);
                return x;
            }
            *ctx = before;
            return self.assign_pattern(ctx, pattern, &filled, span);
        }
        // (`[this.at, this.alpha] = [at, alpha]`, values of several types:
        // each is checked against its own target, as those of variables.)
        if matches!(pattern, ast::Pattern::Array { .. })
            && matches!(value.kind, ast::ExprKind::Array(_))
        {
            let before = ctx.clone();
            let (x, d) = self.speculate(|c| c.assign_pattern(ctx, pattern, value, span));
            if !d.has_errors() {
                self.diags.extend(d);
                return x;
            }
            *ctx = before.clone();
            let (y, e) =
                self.speculate(|c| c.assign_array_literal(ctx, pattern, value, true, span));
            if let Some(y) = y.filter(|_| !e.has_errors()) {
                self.diags.extend(e);
                return y;
            }
            *ctx = before;
        }
        self.assign_pattern(ctx, pattern, value, span)
    }

    fn assign_pattern(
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

    /// `[a, b] = [x, y]` with variables: each value checked against its
    /// variable's type (as TypeScript types the literal by the pattern:
    /// `[outcome, note] = ["abort", "low"]` for `outcome: Outcome`), all
    /// evaluated before any is assigned. `any_target`: also with properties
    /// and elements, whose types are those they are read with.
    fn assign_array_literal(
        &mut self,
        ctx: &mut FnCtx,
        pattern: &ast::Pattern,
        value: &ast::Expr,
        any_target: bool,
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
                ..
            }) = el
            else {
                return None;
            };
            let ast::ExprKind::Ident(id) = &t.kind else {
                if !any_target {
                    return None;
                }
                // (As declared, not as narrowed here.)
                let mut at = ctx.clone();
                self.forget_target(&mut at, t);
                let (x, d) = self.speculate(|c| c.check_expr(&mut at, t, None));
                if d.has_errors() || !x.ty.is_value() {
                    return None;
                }
                targets.push((t, x.ty));
                continue;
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
                if let Some(tys) = crate::types::typeops::tuple_elems(src_ty) {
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
                        let tail_expr = if tail_start < tys.len() {
                            let items = (tail_start..tys.len())
                                .map(|i| index(src, number(i, span), span))
                                .collect();
                            let items = e(ast::ExprKind::Array(items), span);
                            let tail =
                                crate::types::typeops::tuple_type(tys[tail_start..].to_vec());
                            let items = self.check_expr_coerce(ctx, &items, tail);
                            self.bind_temp(ctx, items, out)
                        } else {
                            e(
                                ast::ExprKind::ConstAssert(Box::new(e(
                                    ast::ExprKind::Array(Vec::new()),
                                    span,
                                ))),
                                span,
                            )
                        };
                        self.destructure_part(ctx, mode, rest, &tail_expr, out);
                    }
                    return;
                }
                // (Another iterable, a `Set` or an `any`: an array of its
                // values, no more than the pattern names without a rest.)
                if src_ty.elem().is_none() {
                    let elem = match src_ty {
                        Ty::Any => Some(Ty::Any),
                        _ => self.spread_elem(src_ty, span),
                    };
                    if let Some(elem) = elem {
                        let count = rest.is_none().then_some(elems.len());
                        let items = self.first_values(ctx, src, elem, count, span);
                        let items = self.bind_temp(ctx, items, out);
                        self.destructure(ctx, mode, pattern, &items, Ty::array(elem), out);
                        return;
                    }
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
                            let at = self.check_expr(ctx, &at, None);
                            let at = self.bind_temp(ctx, at, out);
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
                    // (Of `[A, ...T[]]`: of `T`, each checked as it is read, as
                    // another reference to the array may have put something
                    // else there.)
                    let own = (src_ty.rest_elem(elems.len()))
                        .filter(|&t| self.castable(t) && src_ty.elem().unwrap().is_reference());
                    let plain = src_ty.without_ext();
                    let rest_ty = match (own, plain.kind()) {
                        (Some(own), _) => Ty::array(own),
                        (_, hir::TyKind::ReadonlyArray(elem)) => Ty::array(*elem),
                        _ => plain,
                    };
                    let item = index(src, name_expr(&format!("#i{}", self.temps), span), span);
                    let item = match own {
                        Some(own) => e(
                            ast::ExprKind::As {
                                expr: Box::new(item),
                                ty: ast::TypeExpr::Internal(own.to_raw(), span),
                            },
                            span,
                        ),
                        None => item,
                    };
                    let local = ctx.add_local(&name, rest_ty);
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
                            ty: rest_ty,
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
                                    asserted: false,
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
                                        args: vec![item],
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
                let computed = props.iter().any(|(_, el)| el.key.is_some());
                let mut keys = Vec::new();
                for (key, el) in props {
                    if let Some(computed) = &el.key {
                        let key = self.key_temp(ctx, computed, out);
                        let item = index(src, key.clone(), key.span);
                        keys.push(key);
                        let value = match &el.default {
                            Some(d) => or_default(item, d),
                            None => item,
                        };
                        self.destructure_part(ctx, mode, &el.pattern, &value, out);
                        continue;
                    }
                    keys.push(e(ast::ExprKind::Str(key.name.clone()), key.span));
                    // (`{ 0: first }` of an array.)
                    let element = key.name.parse::<usize>().ok().filter(|_| {
                        src_ty.elem().is_some()
                            || crate::types::typeops::tuple_elems(src_ty).is_some()
                    });
                    let item = match element {
                        Some(i) => index(src, number(i, key.span), key.span),
                        None => member(src, &key.name, key.span),
                    };
                    let value = match &el.default {
                        Some(d) => or_default(item, d),
                        None => item,
                    };
                    self.destructure_part(ctx, mode, &el.pattern, &value, out);
                }
                if src_ty.is_union() {
                    let vars = self.constant_parts(ctx, mode, props);
                    self.note_parts(ctx, src, src_ty, vars);
                }
                if let (Some(rest), true) = (rest, computed) {
                    let rest_of = self.rest_without(ctx, src, keys, span, out);
                    self.destructure_part(ctx, mode, rest, &rest_of, out);
                    return;
                }
                if let Some(rest) = rest {
                    if src_ty == Ty::Any {
                        let taken = (props.iter())
                            .map(|(k, _)| e(ast::ExprKind::Str(k.name.clone()), span))
                            .collect();
                        let callee = ast::Ident::prelude("__anyRest", span);
                        let value = ast::ExprKind::Call {
                            callee: Box::new(e(ast::ExprKind::Ident(callee), span)),
                            type_args: Vec::new(),
                            args: vec![src.clone(), e(ast::ExprKind::Array(taken), span)],
                            optional: false,
                        };
                        let value = self.check_expr(ctx, &e(value, span), None);
                        let tmp = self.bind_temp(ctx, value, out);
                        self.destructure_part(ctx, mode, rest, &tmp, out);
                        return;
                    }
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
                                let except = props.iter().map(|(k, _)| k.name.clone()).collect();
                                let names = may_lack(fs.iter().map(|f| &f.0), &fs);
                                let ty = Ty::object(fs);
                                let value = self.check_expr_coerce(ctx, &object, ty);
                                let spreads = Spreads::rest(src, names, except);
                                let ty = value.ty;
                                let value = self.settled(ctx, value, &spreads, ty, span);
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
                    // (A method or accessor of an object literal, stored as a
                    // function, by the property's name.)
                    let property = |field: String| match field.method_of() {
                        Some(m) => m.accessor_of().unwrap_or(m).to_string(),
                        None => field,
                    };
                    let taken: Vec<&str> = props.iter().map(|(k, _)| k.name.as_str()).collect();
                    if let Some(value) = self.indexed_rest(ctx, src, src_ty, &taken, span) {
                        let tmp = self.bind_temp(ctx, value, out);
                        self.destructure_part(ctx, mode, rest, &tmp, out);
                        return;
                    }
                    let Some(fields) = self.static_fields(src_ty) else {
                        self.error(
                            codes::NOT_IMPLEMENTED,
                            format!("the rest of a `{src_ty}` value cannot be taken"),
                            span,
                        );
                        return;
                    };
                    let mut names: Vec<String> = Vec::new();
                    for f in fields.into_iter().map(property) {
                        if !taken.contains(&f.as_str()) && !names.contains(&f) {
                            names.push(f);
                        }
                    }
                    // (Of the properties' own types: `number | "auto"` stays.)
                    let types = self.fields_of(src_ty).unwrap_or_default();
                    let remaining = names
                        .iter()
                        .map(|f| {
                            let read = member(src, f, span);
                            let optional = types
                                .iter()
                                .any(|(n, t)| n == f && t.has_member(Ty::Undefined));
                            let value = if optional {
                                e(ast::ExprKind::IfDefined(Box::new(read)), span)
                            } else {
                                read
                            };
                            (ident(f, span), value)
                        })
                        .collect();
                    let object = e(ast::ExprKind::Object(remaining), span);
                    let typed: Option<Vec<(String, Ty)>> = names
                        .iter()
                        .map(|n| types.iter().find(|f| f.0 == *n).map(|f| (n.clone(), f.1)))
                        .collect();
                    let value = match typed {
                        Some(fs) if !fs.is_empty() => {
                            self.check_expr_coerce(ctx, &object, Ty::object(fs))
                        }
                        _ => self.check_expr(ctx, &object, None),
                    };
                    let names = may_lack(&names, &types);
                    let except = taken.iter().map(|t| t.to_string()).collect();
                    let spreads = Spreads::rest(src, names, except);
                    let ty = value.ty;
                    let value = self.settled(ctx, value, &spreads, ty, span);
                    let tmp = self.bind_temp(ctx, value, out);
                    self.destructure_part(ctx, mode, rest, &tmp, out);
                }
            }
        }
    }

    /// A new constant that holds `key`, the computed key of a pattern.
    fn key_temp(
        &mut self,
        ctx: &mut FnCtx,
        key: &ast::Expr,
        out: &mut Vec<hir::Stmt>,
    ) -> ast::Expr {
        self.temps += 1;
        self.const_temp(ctx, &format!("#key{}", self.temps), key.clone(), out)
    }

    /// The rest of `src` in a pattern with computed keys: a copy, without
    /// `keys`.
    fn rest_without(
        &mut self,
        ctx: &mut FnCtx,
        src: &ast::Expr,
        keys: Vec<ast::Expr>,
        span: Span,
        out: &mut Vec<hir::Stmt>,
    ) -> ast::Expr {
        self.temps += 1;
        let copy = ast::ExprKind::Object(vec![(ident("...", span), src.clone())]);
        let rest = self.const_temp(ctx, &format!("#without{}", self.temps), e(copy, span), out);
        for key in keys {
            let delete = ast::ExprKind::Unary {
                op: ast::UnaryOp::Delete,
                expr: Box::new(index(&rest, key, span)),
            };
            let delete = stmt(ast::StmtKind::Expr(e(delete, span)), span);
            self.check_stmt(ctx, &delete, out);
        }
        rest
    }

    /// Declares the constant `name` with the value `init`.
    fn const_temp(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        init: ast::Expr,
        out: &mut Vec<hir::Stmt>,
    ) -> ast::Expr {
        let span = init.span;
        let constant = ast::StmtKind::Let {
            kind: ast::LetKind::Const,
            name: ident(name, span),
            ty: None,
            init: Some(init),
        };
        self.check_stmt(ctx, &stmt(constant, span), out);
        name_expr(name, span)
    }

    /// The variables that object pattern `props` declared and nothing
    /// assigns, by property.
    fn constant_parts(
        &mut self,
        ctx: &mut FnCtx,
        mode: Mode,
        props: &[(ast::Ident, ast::PatElem)],
    ) -> Vec<(ast::Ident, NKey)> {
        let Mode::Declare(kind) = mode else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (key, el) in props.iter().filter(|(_, el)| el.key.is_none()) {
            let ast::Pattern::Target(target) = &el.pattern else {
                continue;
            };
            let ast::ExprKind::Ident(name) = &target.kind else {
                continue;
            };
            // (A parameter's.)
            let constant = kind == ast::LetKind::Const || unassigned(ctx, &name.name);
            if el.default.is_some() || !constant {
                continue;
            }
            if let Some((var, _)) = self.path_of(ctx, target) {
                out.push((key.clone(), var));
            }
        }
        out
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
                let ty = self.type_with_default(ctx, value);
                let ty = ty.map(|t| ast::TypeExpr::Internal(t.to_raw(), value.span));
                let (src, ty) = self.pattern_temp(ctx, value, ty.as_ref(), out);
                self.destructure(ctx, mode, nested, &src, ty, out);
            }
        }
    }

    /// The type of `part`, or of the object literal that is its default
    /// (`{ a: { b } = {} }`): that of `part`, the properties the literal
    /// leaves out being `undefined`.
    fn type_with_default(&mut self, ctx: &mut FnCtx, value: &ast::Expr) -> Option<Ty> {
        let ast::ExprKind::Cond { then, else_, .. } = &value.kind else {
            return None;
        };
        let ast::ExprKind::Object(props) = &then.kind else {
            return None;
        };
        let (part, diags) = self.speculate(|c| c.check_expr(ctx, else_, None).ty);
        let part = part.without(Ty::Undefined);
        if diags.has_errors() || part == Ty::Never {
            return None;
        }
        let fits = |c: &mut Self, ctx: &mut FnCtx, t: Ty| {
            let (_, diags) = c.speculate(|c| c.check_expr_coerce(ctx, then, t));
            !diags.has_errors()
        };
        if fits(self, ctx, part) {
            return Some(part);
        }
        let fields = self.fields_of(part)?;
        let open = |(name, t): (String, Ty)| {
            let given = props.iter().any(|(k, _)| k.name == name);
            let t = if given {
                t
            } else {
                Ty::union([t, Ty::Undefined])
            };
            (name, t)
        };
        let whole = Ty::object(fields.into_iter().map(open).collect::<Vec<_>>());
        fits(self, ctx, whole).then_some(whole)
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
                let ty = self.type_with_default(ctx, value);
                let decl = stmt(
                    ast::StmtKind::Let {
                        kind,
                        name: name.clone(),
                        ty: ty.map(|t| ast::TypeExpr::Internal(t.to_raw(), value.span)),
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
            // (What the standard library's classes keep in their fields is
            // no property in JavaScript: `{ ...map }` is `{}`. Those of an
            // error are, for its type has them.)
            let error = self.known_error(c).is_some();
            let hidden = |f: &&crate::types::class::FieldInfo| {
                let named = error && f.access == crate::syntax::ast::Access::Public;
                self.is_internal(f) && !named
            };
            let fields = self.classes[c].fields.iter().filter(|f| !hidden(f));
            let fields = fields.filter(|f| f.name.own_method_of().is_none());
            let names = fields.map(|f| f.name.clone());
            return Some(names.filter(|n| n != ast::CALL_MEMBER).collect());
        }
        if ty.signature().is_some() {
            return Some(Vec::new());
        }
        // (With the properties read through accessors: a property is one
        // when an object of the type may have a getter of its name, see
        // `crate::types::prescan`.)
        self.members_of(ty).map(|m| {
            // (The function of one with properties is none of them.)
            let fields = m.fields.iter().filter(|f| f.0 != ast::CALL_MEMBER);
            let mut names: Vec<String> = fields.map(|f| f.0.clone()).collect();
            for (n, _, _) in &m.methods {
                if let Some(p) = n.getter_of() {
                    if !names.iter().any(|x| x == p) {
                        names.push(p.to_string());
                    }
                }
            }
            self.in_source_order(ty, &mut names, |n| n);
            names
        })
    }

    /// The field for the function an object of class `ty` may have of its
    /// own for its method `name` (see `crate::driver::methods`).
    fn own_method_field(&self, ty: Ty, name: &str) -> Option<String> {
        let own = own_method(name);
        let class = &self.classes[self.class_index(ty)?];
        class.field(&own).is_some().then_some(own)
    }

    /// The methods of an interface type, which its objects may have as
    /// properties of their own (`{ m() {} }`): spreading one copies them.
    /// Those of a class that the program sets on its objects.
    pub(crate) fn interface_methods(&mut self, ty: Ty) -> Vec<String> {
        if let Some(c) = self.class_index(ty) {
            let own = self.classes[c].fields.iter();
            let own = own.filter_map(|f| f.name.own_method_of());
            return own.map(str::to_owned).collect();
        }
        let members = self.members_of(ty).filter(|_| ty.is_structural());
        let methods = members.iter().flat_map(|m| &m.methods).map(|m| &m.0);
        let own = methods.filter(|n| !n.starts_with('#') && n.method_of().is_none());
        own.filter(|n| !n.is_accessor()).cloned().collect()
    }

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

    /// An array of the first `count` values (of all, for `None`) iterating
    /// `src` gives, of type `elem`: `for (const #x of src) { #values.push(#x);
    /// if (#values.length === count) break; }`.
    fn first_values(
        &mut self,
        ctx: &mut FnCtx,
        src: &ast::Expr,
        elem: Ty,
        count: Option<usize>,
        span: Span,
    ) -> hir::Expr {
        let ty = Ty::array(elem);
        let mut stmts = Vec::new();
        let none = mk(ExprKind::ArrayLit(Vec::new()), ty, span);
        let values = self.bind_temp(ctx, none, &mut stmts);
        self.temps += 1;
        let each = format!("#x{}", self.temps);
        let push = e(
            ast::ExprKind::Call {
                callee: Box::new(member(&values, "push", span)),
                type_args: Vec::new(),
                args: vec![name_expr(&each, span)],
                optional: false,
            },
            span,
        );
        let mut body = vec![stmt(ast::StmtKind::Expr(push), span)];
        if let Some(n) = count {
            let full = ast::ExprKind::Binary {
                op: ast::BinaryOp::Eq,
                lhs: Box::new(member(&values, "length", span)),
                rhs: Box::new(number(n, span)),
            };
            body.push(stmt(
                ast::StmtKind::If {
                    cond: e(full, span),
                    then: Box::new(stmt(ast::StmtKind::Break(None), span)),
                    else_: None,
                },
                span,
            ));
        }
        if count != Some(0) {
            let body = ast::Block {
                stmts: body.into(),
                span,
            };
            let each_of = ast::StmtKind::ForOf {
                kind: ast::LetKind::Const,
                name: ident(&each, span),
                iterable: src.clone(),
                body: Box::new(stmt(ast::StmtKind::Block(body), span)),
                is_await: false,
            };
            self.check_stmt(ctx, &stmt(each_of, span), &mut stmts);
        }
        let values = self.check_expr(ctx, &values, None);
        seq(stmts, values, ty, span)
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
        let mut found = Vec::new();
        let from_expected = expected
            .map(crate::types::expr::literal::one_array_of)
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
                    found.push(t);
                    if t == Ty::Error {
                        self.diags.extend(new_diags);
                    }
                    let t = match &item.kind {
                        ast::ExprKind::Spread(_) => match self.spread_elem(t, item.span) {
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
                        Some(c) => crate::types::typeops::common_type(c, t),
                    });
                }
                common.unwrap_or(Ty::Error)
            }
        };
        if elem_ty == Ty::Error {
            return error_expr(span);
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
        for (i, item) in items.iter().enumerate() {
            // (Arguments that are converted: each, and then put into it.)
            if self.converts_any {
                let one = std::slice::from_ref(item);
                if let Some(more) = self.converted_rest(ctx, one, array_ty) {
                    stmts.push(self.append(local, more, &items[i + 1..], span));
                    continue;
                }
                if !matches!(item.kind, ast::ExprKind::Spread(_)) {
                    let value = self.check_expr_coerce(ctx, item, elem_ty);
                    let value = self.bind_temp(ctx, value, &mut stmts);
                    self.check_stmt(ctx, &push(value), &mut stmts);
                    continue;
                }
            }
            match &item.kind {
                ast::ExprKind::Spread(inner) => {
                    // (Checked for an array of the expected elements, as the
                    // context of what it builds: `...xs.map((x) => ({ .. }))`.)
                    let iterable = match from_expected {
                        Some(_) if !matches!(inner.kind, ast::ExprKind::Ident(_)) => {
                            let v = self.check_expr(ctx, inner, Some(array_ty));
                            if v.ty.array_elem() == Some(elem_ty) {
                                stmts.push(self.append(local, v, &items[i + 1..], span));
                                continue;
                            }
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
                        _ => {
                            let ty = found.get(i).copied().unwrap_or_else(|| {
                                self.speculate(|c| c.check_expr(ctx, inner, None).ty).0
                            });
                            if ty.array_elem() == Some(elem_ty) {
                                let v = self.check_expr(ctx, inner, None);
                                stmts.push(self.append(local, v, &items[i + 1..], span));
                                continue;
                            }
                            (**inner).clone()
                        }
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

    /// Appends the elements of `more` to the array in `local`, of the same
    /// type, with room for those of `rest` that follow.
    fn append(
        &mut self,
        local: hir::LocalId,
        more: hir::Expr,
        rest: &[ast::Expr],
        span: Span,
    ) -> hir::Stmt {
        let elem = more.ty.array_elem().expect("an array");
        let array = ExprKind::Load(hir::Place::Local(local));
        let array = mk(array, Ty::array(elem), span);
        let single = |x: &&ast::Expr| !matches!(x.kind, ast::ExprKind::Spread(_));
        let room = rest.iter().filter(single).count() as f64;
        let room = mk(ExprKind::Const(hir::Const::F64(room)), Ty::F64, span);
        hir::Stmt::Expr(self.call_prelude_static_hir(
            crate::types::prelude::PreludeClass::Array,
            "append",
            &[elem],
            vec![array, more, room],
            span,
        ))
    }

    /// Whether `v`, spread into a dictionary, is of one of several object
    /// types without an index signature, or falsy (`...(c && o)`), or may
    /// lack some of its properties.
    fn spreads_one_of(&mut self, ctx: &mut FnCtx, v: &ast::Expr) -> bool {
        let ty = self.speculate(|c| c.check_expr(ctx, v, None).ty).0;
        let objects: Vec<Ty> = (ty.members().into_iter())
            .filter(|m| !m.is_nullish())
            .collect();
        // (A property may be missing.)
        let mut may_lack = |m: Ty| {
            let fields = self.fields_of(m).unwrap_or_default();
            fields.iter().any(|f| f.1.has_member(Ty::Undefined))
        };
        (objects.len() > 1 || objects.iter().any(|&m| may_lack(m)))
            && objects.iter().all(|&m| {
                m.widened() == Ty::Bool
                    || m.is_structural() && m.dict_value().is_none() && m.elem().is_none()
            })
    }

    /// The types of the values that spreading a value of type `m`, no union,
    /// gives.
    fn spread_values(&mut self, m: Ty) -> Vec<Ty> {
        if m.is_dynamic() {
            return vec![Ty::Any];
        }
        if m.widened() == Ty::Str {
            // (`"" | T`, of `s && o`, has none.)
            let empty = m == Ty::lit(hir::Lit::Str(String::new()));
            return if empty { Vec::new() } else { vec![Ty::Str] };
        }
        match m.dict_value().or(m.elem()) {
            Some(value) => vec![value],
            None => {
                let fields = self.fields_of(m).unwrap_or_default();
                let index = self.index_type(m);
                fields.into_iter().map(|f| f.1).chain(index).collect()
            }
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
        // (Of a union, `"live" | Record<string, V>`, its one dictionary. One
        // of a dynamic type may be given any property later.)
        let mut val_ty = expected.and_then(|t| {
            if t.members().into_iter().any(Ty::is_dynamic) {
                return Some(Ty::Any);
            }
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
        // Pre-evaluate spreads and values to determine common value type when
        // no `Record<string, V>` expected type is given.
        enum EvalEntry {
            /// A dictionary, and whether it may be `null` or `undefined` (as
            /// TypeScript allows, spreading nothing then).
            SpreadDict(ast::Expr, bool),
            SpreadStatic(ast::Expr, Ty, Vec<String>, bool),
            /// The properties of one of several object types, some of which
            /// the value may not have.
            SpreadParts(Properties, Spreads),
            /// A value whose properties are known only at run time.
            SpreadAny(ast::Expr),
            Named(String, hir::Expr, Span),
            Computed(hir::Expr, hir::Expr, Span),
        }
        let common = |val_ty: &mut Option<Ty>, t: Ty| {
            if !fixed {
                *val_ty = Some(match *val_ty {
                    Some(cur) => crate::types::typeops::common_type(cur, t),
                    None => t,
                });
            }
        };
        // (Each with the statements that evaluate the value it spreads, run
        // when the entries before it are in the dictionary.)
        let mut evals = Vec::with_capacity(entries.len());
        for en in entries {
            let mut before = Vec::new();
            let eval = match en {
                ast::ObjEntry::Spread(v) if self.spreads_one_of(ctx, v) => {
                    let spread = [(ident("...", v.span), v.clone())];
                    let mut spreads = Spreads::default();
                    let parts =
                        self.expand_object_spread(ctx, &spread, None, &mut before, &mut spreads);
                    let Some((parts, _)) = parts else {
                        return error_expr(span);
                    };
                    for (_, read) in parts.iter().filter(|_| !fixed) {
                        let t = self.speculate(|c| c.check_expr(ctx, read, None).ty).0;
                        common(&mut val_ty, t.without(Ty::Undefined));
                    }
                    EvalEntry::SpreadParts(parts, spreads)
                }
                ast::ObjEntry::Spread(v) => {
                    let (src, ty) = self.object_temp(ctx, v, None, &mut before);
                    if ty == Ty::Error {
                        return error_expr(span);
                    }
                    let of = ty.non_null();
                    if of == Ty::Never {
                        EvalEntry::SpreadParts(Vec::new(), Spreads::default())
                    } else if let Some(dv) = of
                        .dict_value()
                        .filter(|&dv| val_ty.is_none_or(|t| !fixed || self.extends_ty(dv, t)))
                    {
                        common(&mut val_ty, dv);
                        EvalEntry::SpreadDict(src, ty.is_nullable())
                    } else if let Some(mut fields) = self.static_fields(of) {
                        fields.retain(|f| f != ast::CALL_MEMBER && !self.is_private_field(of, f));
                        let types = self.fields_of(of).unwrap_or_default();
                        for (_, ft) in types.into_iter().filter(|t| fields.contains(&t.0)) {
                            common(&mut val_ty, ft);
                        }
                        EvalEntry::SpreadStatic(src, of, fields, ty.is_nullable())
                    } else {
                        for m in of.members() {
                            for t in self.spread_values(m) {
                                common(&mut val_ty, t);
                            }
                        }
                        EvalEntry::SpreadAny(src)
                    }
                }
                ast::ObjEntry::Named(k, v) => {
                    let e = self.check_expr(ctx, v, val_ty);
                    if e.ty != Ty::Error {
                        common(&mut val_ty, e.ty);
                    }
                    EvalEntry::Named(k.name.clone(), e, k.span)
                }
                ast::ObjEntry::Computed(k, v, _) => {
                    let ke = self.check_dict_key(ctx, k);
                    let ve = self.check_expr(ctx, v, val_ty);
                    if ve.ty != Ty::Error {
                        common(&mut val_ty, ve.ty);
                    }
                    EvalEntry::Computed(ke, ve, v.span)
                }
            };
            evals.push((before, eval));
        }
        let Some(vty) = val_ty.filter(|t| *t != Ty::Error) else {
            return error_expr(span);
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
        let mut stmts = vec![hir::Stmt::Let {
            local,
            init: hir::Expr {
                kind: ExprKind::DictNew(Vec::new()),
                ty: dict_ty,
                span,
            },
        }];
        let dref = || hir::Expr {
            kind: ExprKind::Load(hir::Place::Local(local)),
            ty: dict_ty,
            span,
        };
        for (before, ev) in evals {
            stmts.extend(before);
            match ev {
                EvalEntry::SpreadAny(src) => {
                    let copy = spread_into(&dname, &src, span);
                    stmts.push(hir::Stmt::Expr(self.check_expr(ctx, &copy, None)));
                }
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
                    let symbols = (self.symbol_ty().is_some()).then(|| {
                        let of = ast::Ident::prelude("__symbolNames", span);
                        let names = e(
                            ast::ExprKind::Call {
                                callee: Box::new(e(ast::ExprKind::Ident(of), span)),
                                type_args: Vec::new(),
                                args: vec![src.clone()],
                                optional: false,
                            },
                            span,
                        );
                        stmt(
                            ast::StmtKind::ForOf {
                                kind: ast::LetKind::Const,
                                name: ident(&kname, span),
                                iterable: names,
                                body: Box::new(assign.clone()),
                                is_await: false,
                            },
                            span,
                        )
                    });
                    let mut loop_stmt = stmt(
                        ast::StmtKind::ForIn {
                            kind: ast::LetKind::Const,
                            name: ident(&kname, span),
                            object: src,
                            body: Box::new(assign),
                        },
                        span,
                    );
                    if let Some(symbols) = symbols {
                        let both = ast::Block {
                            stmts: vec![loop_stmt, symbols].into(),
                            span,
                        };
                        loop_stmt = stmt(ast::StmtKind::Block(both), span);
                    }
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
                EvalEntry::SpreadStatic(src, of, fields, nullable) => {
                    // (Of `null` and `undefined`: nothing.)
                    let ex = |kind| ast::Expr { kind, span };
                    let there = nullable.then(|| {
                        let test = ast::ExprKind::Binary {
                            op: ast::BinaryOp::LooseNe,
                            lhs: Box::new(src.clone()),
                            rhs: Box::new(ex(ast::ExprKind::Null)),
                        };
                        self.check_expr(ctx, &ex(test), Some(Ty::Bool))
                    });
                    let src = match nullable {
                        true => ex(ast::ExprKind::NonNull(Box::new(src))),
                        false => src,
                    };
                    let types = self.fields_of(of).unwrap_or_default();
                    let whole = Spreads::rest(&src, may_lack(&fields, &types), Vec::new());
                    let mut sets = Vec::new();
                    for f in fields {
                        let fv = self.check_expr_coerce(ctx, &member(&src, &f, span), vty);
                        sets.push(hir::Stmt::Expr(hir::Expr {
                            kind: ExprKind::DictSet {
                                dict: Box::new(dref()),
                                key: Box::new(hir::Expr {
                                    kind: ExprKind::Const(hir::Const::Str(f)),
                                    ty: Ty::Str,
                                    span,
                                }),
                                value: Box::new(fv),
                                by_name: None,
                            },
                            ty: vty,
                            span,
                        }));
                    }
                    let mut sets = self.spread_in_dict(ctx, &whole, &dname, sets, span);
                    match there {
                        Some(cond) => stmts.push(hir::Stmt::If {
                            cond,
                            then: sets,
                            else_: Vec::new(),
                        }),
                        None => stmts.append(&mut sets),
                    }
                }
                EvalEntry::SpreadParts(parts, spreads) => {
                    let mut sets = Vec::new();
                    for (name, read) in parts {
                        let ex = |kind| e(kind, span);
                        let key = ex(ast::ExprKind::Str(name.name));
                        let put = |value: ast::Expr| {
                            let target = Box::new(index(&name_expr(&dname, span), key, span));
                            let op = None;
                            let value = Box::new(value);
                            let assign = ex(ast::ExprKind::Assign { op, target, value });
                            stmt(ast::StmtKind::Expr(assign), span)
                        };
                        // (One that is `undefined` is not there.)
                        let set = match read.kind {
                            ast::ExprKind::IfDefined(read) => {
                                let read = self.check_expr(ctx, &read, None);
                                let value = self.bind_temp(ctx, read, &mut sets);
                                let there = ast::ExprKind::Binary {
                                    op: ast::BinaryOp::Ne,
                                    lhs: Box::new(value.clone()),
                                    rhs: Box::new(name_expr("undefined", span)),
                                };
                                stmt(
                                    ast::StmtKind::If {
                                        cond: ex(there),
                                        then: Box::new(put(value)),
                                        else_: None,
                                    },
                                    span,
                                )
                            }
                            _ => put(read),
                        };
                        self.check_stmt(ctx, &set, &mut sets);
                    }
                    stmts.extend(self.spread_in_dict(ctx, &spreads, &dname, sets, span));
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
                            by_name: None,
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
                            by_name: None,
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

    /// The expected type of spread operand `value` (object literals, also
    /// as branches of conditionals) in an object literal of expected type
    /// `t`: the properties of `t` the literals give, optional where some does
    /// not.
    fn spread_context(&mut self, value: &ast::Expr, t: Ty) -> Option<Ty> {
        // (A branch of a conditional expression that is no literal, a call:
        // no properties named, the literal branches given the context.)
        // Each name with the number of literals that give it.
        fn keys(e: &ast::Expr, out: &mut Vec<(String, usize)>, leaves: &mut usize) -> bool {
            match &e.kind {
                ast::ExprKind::Cond { then, else_, .. } => [then, else_].into_iter().all(|x| {
                    let nested = matches!(
                        x.kind,
                        ast::ExprKind::Object(_) | ast::ExprKind::Cond { .. }
                    );
                    *leaves += usize::from(!nested);
                    !nested || keys(x, out, leaves)
                }),
                ast::ExprKind::Object(props) => {
                    *leaves += 1;
                    for (k, _) in props {
                        if k.name == "..." {
                            return false;
                        }
                        match out.iter_mut().find(|o| o.0 == k.name) {
                            Some(found) => found.1 += 1,
                            None => out.push((k.name.clone(), 1)),
                        }
                    }
                    true
                }
                _ => false,
            }
        }
        let (mut names, mut leaves) = (Vec::new(), 0);
        if !keys(value, &mut names, &mut leaves) || names.is_empty() {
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
            .map(|(n, given)| {
                let (_, ft) = fields.iter().find(|f| f.0 == n)?;
                // (Some may not have it.)
                let ty = match given == leaves {
                    true => *ft,
                    false => Ty::union([*ft, Ty::Undefined]),
                };
                Some((n, ty))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Ty::object(props))
    }

    /// The properties of an object literal with spread elements (named
    /// `...` in the property list): each spread value is copied field by
    /// field (later properties win). Returns the plain property list, the
    /// names in the order of the new object's properties (one written again
    /// stays where it was) and the statements evaluating the spread values.
    pub(crate) fn expand_object_spread(
        &mut self,
        ctx: &mut FnCtx,
        props: &[(ast::Ident, ast::Expr)],
        expected: Option<Ty>,
        out: &mut Vec<hir::Stmt>,
        spreads: &mut Spreads,
    ) -> Option<(Properties, Vec<String>)> {
        fn literals(e: &ast::Expr) -> bool {
            match &e.kind {
                ast::ExprKind::Object(props) => props.iter().all(|(k, _)| k.name != "..."),
                ast::ExprKind::Cond { then, else_, .. } => literals(then) && literals(else_),
                _ => false,
            }
        }
        let callable = props.iter().any(|(k, _)| k.name == ast::CALL_MEMBER);
        let mut plain = Properties::new();
        for (i, (key, value)) in props.iter().enumerate() {
            if key.name != "..." {
                plain.retain(|(k, _)| k.name != key.name);
                plain.push((key.clone(), value.clone()));
                if key.name != ast::CALL_MEMBER {
                    let name = key.name.accessor_of().unwrap_or(&key.name);
                    spreads.parts.push(SpreadPart::Name(name.to_string()));
                }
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
                    // (`...(c ? o : {})`: `{}` gives nothing.)
                    ast::ExprKind::Object(props) if props.is_empty() => {
                        Some(e(ast::ExprKind::Ident(ident("undefined", x.span)), x.span))
                    }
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
            self.evaluate_before(ctx, &mut plain, value, expected, out);
            // Object literals spread (`...(c ? {} : { s: "solid" })`) take
            // the properties they give from the enclosing literal's
            // expected type, as in TypeScript (literal types kept).
            let context = expected.and_then(|t| self.spread_context(value, t));
            let (src, ty) = match context {
                Some(t) => {
                    // (Converted when all are literals; with a call among
                    // them only checked with the context, their types kept.)
                    let e = if literals(value) {
                        self.check_expr_coerce(ctx, value, t)
                    } else {
                        self.check_expr(ctx, value, Some(t))
                    };
                    let ty = e.ty;
                    (self.bind_temp(ctx, e, out), ty)
                }
                // (Properties of their declared types: those of the new
                // object may be written.)
                None => self.object_temp(ctx, value, None, out),
            };
            // Each property of the value's type (of any member of a union;
            // `undefined` / `null` spread nothing), read when the value has
            // it (else `undefined`).
            let objs: Vec<Ty> = ty
                .members()
                .into_iter()
                .filter(|m| !m.is_nullish() && *m != Ty::Never)
                .collect();
            // (Nothing, or unreachable code.)
            if objs.is_empty() && ty != Ty::Error {
                continue;
            }
            // A value of a type without known properties (`object`,
            // `unknown`, a dictionary, maybe with `{}`; an array or a string,
            // whose are its elements): its own properties copied at run time,
            // into the new object's dynamic area (design doc 11.17).
            // (A value of type `{}` may have any.)
            let empty = |m: Ty| m.is_structural() && m == Ty::object(Vec::new());
            let open = |m: Ty| {
                m.is_dynamic()
                    || m.dict_value().is_some()
                    || m.widened() == Ty::Str
                    || (m.elem().is_some() && m != Ty::array(Ty::Never))
            };
            // (Of a union, `Headers | Record<string, string>`, those the
            // others have are read where the value has them.)
            let mixed = objs.iter().any(|&m| open(m));
            let unknown = |m: Ty| open(m) || empty(m);
            let mut src = src;
            spreads.open |= (objs.iter()).any(|&m| unknown(m) || self.index_type(m).is_some());
            if mixed {
                self.perf(
                    codes::PERF_OPEN_IFACE,
                    format!(
                        "spreading a value of type `{ty}`: its properties are copied by name at run time"
                    ),
                    value.span,
                    "give the value an object type",
                );
                // (Copied last: what is evaluated before may change them.)
                let made = matches!(
                    value.kind,
                    ast::ExprKind::Object(_) | ast::ExprKind::ObjectComputed(_)
                );
                if !made && !props[i + 1..].iter().all(|(_, x)| changes_nothing(x)) {
                    let copy = prelude_call("__asRecord", vec![src], value.span);
                    src = self.object_temp(ctx, &copy, None, out).0;
                }
            }
            if objs.iter().any(|&m| unknown(m))
                && (objs.iter())
                    .all(|&m| unknown(m) || self.static_fields(m).is_some_and(|f| f.is_empty()))
            {
                spreads.parts.push(SpreadPart::Source {
                    src,
                    names: Vec::new(),
                    except: Vec::new(),
                    literal: false,
                });
                continue;
            }
            let per: Option<Vec<Vec<(String, Ty)>>> = objs
                .iter()
                .map(|m| {
                    if open(*m) {
                        return Some(Vec::new());
                    }
                    let names = self.static_fields(*m)?;
                    let types = self.fields_of(*m).unwrap_or_default();
                    let methods = self.interface_methods(*m).into_iter().filter(|_| !mixed);
                    let mut of: Vec<(String, Ty)> = methods.map(|n| (n, Ty::Unknown)).collect();
                    of.extend(
                        names
                            .into_iter()
                            // (What a function with properties calls is none,
                            // but for a literal that is such a function.)
                            .filter(|n| callable || n != ast::CALL_MEMBER)
                            .filter(|n| !self.is_private_field(*m, n))
                            .filter_map(|n| {
                                let t = types
                                    .iter()
                                    .find(|f| f.0 == n)
                                    .map(|f| f.1)
                                    .unwrap_or(Ty::Undefined);
                                // Accessors and methods of a literal's
                                // shape (`get#x#fn`, `m#fn`): the getter's
                                // value, the method; setters copy nothing.
                                match n.method_of() {
                                    Some(s) if s.is_setter() => None,
                                    Some(s) => match s.getter_of() {
                                        Some(p) => {
                                            let ret = t.signature().map(|(_, r)| r)?;
                                            Some((p.to_string(), ret))
                                        }
                                        None => Some((s.to_string(), t)),
                                    },
                                    None => Some((n, t)),
                                }
                            })
                            .collect::<Vec<_>>(),
                    );
                    self.in_source_order(*m, &mut of, |f| &f.0);
                    Some(of)
                })
                .collect();
            let Some(per) = per else {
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
            // ViewStyle | ViewStyle[] | null`; all where another of its types
            // has any property, `Options | Record<string, string>`.)
            let takes_all =
                |m: Ty| m.dict_value().is_some() || m.is_dynamic() || m == Ty::AnyObject;
            let wanted = expected
                .filter(|t| !t.is_union() || !t.members().into_iter().any(takes_all))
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
                .and_then(|t| {
                    let methods = self.interface_methods(t).into_iter();
                    let fields = self.fields_of(t)?.into_iter().map(|f| f.0);
                    Some(fields.chain(methods).collect::<HashSet<String>>())
                });
            let mut names: Vec<String> = Vec::new();
            for fs in &per {
                for (f, _) in fs {
                    let known = wanted.as_ref().is_none_or(|w| w.contains(f));
                    if known && !names.contains(f) {
                        names.push(f.clone());
                    }
                }
            }
            let mut given = Vec::with_capacity(names.len());
            let sp = value.span;
            let undef = || e(ast::ExprKind::Ident(ident("undefined", sp)), sp);
            let has = |f: &str| match mixed {
                true => has_own(&src, f, nullable, sp),
                false => has_property(&src, f, nullable, sp),
            };
            // (What the ones without known properties may have in its place.)
            let others: Vec<Ty> = match mixed {
                true => (objs.iter().filter(|&&m| open(m)))
                    .map(|m| m.dict_value().unwrap_or(Ty::Unknown))
                    .collect(),
                false => Vec::new(),
            };
            for f in names {
                let everywhere = per.iter().all(|fs| fs.iter().any(|(n, _)| *n == f));
                let optional = per.iter().any(|fs| {
                    fs.iter()
                        .any(|(n, t)| *n == f && t.has_member(Ty::Undefined))
                });
                // (Not the method of its class: only its own is copied.)
                let own = match objs[..] {
                    [m] => self.own_method_field(m, &f),
                    _ => None,
                };
                let optional = optional && own.is_none();
                let read = if let Some(own) = &own {
                    member(&src, own, sp)
                } else if everywhere && !nullable {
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
                    let read = match mixed {
                        true => {
                            let types = per.iter().flatten().filter(|p| p.0 == f).map(|p| p.1);
                            let ty = Ty::union(types.chain(others.iter().copied()));
                            as_type(member(&as_type(src.clone(), Ty::Any), &f, sp), ty)
                        }
                        false => member(&src, &f, sp),
                    };
                    e(
                        ast::ExprKind::Cond {
                            cond: Box::new(has(&f)),
                            then: Box::new(read),
                            else_: Box::new(undef()),
                        },
                        sp,
                    )
                };
                // A property the value may lack (optional, or missing in
                // some member) keeps an earlier value of that name when it
                // reads `undefined`, unless it has it (`{ ...defaults,
                // ...options }`).
                let maybe = optional || own.is_some() || !everywhere || nullable;
                let prior = plain.iter().position(|(k, _)| k.name == f);
                let read = match prior {
                    Some(i) if maybe => {
                        let (_, p) = plain.remove(i);
                        // (Neither may have it.)
                        let (p, absent) = match p.kind {
                            ast::ExprKind::IfDefined(p) => (*p, true),
                            _ => (p, false),
                        };
                        let has_null = per
                            .iter()
                            .any(|fs| fs.iter().any(|(n, t)| *n == f && t.has_member(Ty::Null)));
                        let given = optional
                            && !matches!(p.kind, ast::ExprKind::Ident(ref n) if n.name == "undefined");
                        let merged = if has_null || given {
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
                            let defined = match given {
                                true => e(
                                    ast::ExprKind::Logical {
                                        op: ast::LogicalOp::Or,
                                        lhs: Box::new(defined),
                                        rhs: Box::new(has(&f)),
                                    },
                                    sp,
                                ),
                                false => defined,
                            };
                            // (Where the type has no `undefined`, it is there
                            // all the same, as in TypeScript.)
                            let valued = (per.iter().flatten())
                                .any(|(n, t)| *n == f && t.non_null() != Ty::Never);
                            let untyped = valued && !self.expected_optional(expected, &f);
                            let then = match given && untyped {
                                true => e(ast::ExprKind::NonNull(Box::new(read)), sp),
                                false => read,
                            };
                            e(
                                ast::ExprKind::Cond {
                                    cond: Box::new(defined),
                                    then: Box::new(then),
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
                        };
                        if absent {
                            e(ast::ExprKind::IfDefined(Box::new(merged)), sp)
                        } else {
                            merged
                        }
                    }
                    _ if maybe => e(ast::ExprKind::IfDefined(Box::new(read)), sp),
                    _ => read,
                };
                plain.retain(|(k, _)| k.name != f);
                plain.push((ident(&f, sp), read));
                given.push((f, maybe));
            }
            spreads.parts.push(SpreadPart::Source {
                src,
                names: given,
                except: Vec::new(),
                literal: literals(value),
            });
        }
        let names = spreads.names();
        Some((plain, names))
    }
}

impl Checker<'_> {
    /// Evaluates those of the properties `plain`, written before the spread
    /// of `value`, that must be evaluated before it: one of them or `value`
    /// may change what the other reads.
    fn evaluate_before(
        &mut self,
        ctx: &mut FnCtx,
        plain: &mut Properties,
        value: &ast::Expr,
        expected: Option<Ty>,
        out: &mut Vec<hir::Stmt>,
    ) {
        let quiet = changes_nothing(value);
        for (key, x) in plain {
            if is_constant(x) || quiet && changes_nothing(x) || key.name.is_accessor() {
                continue;
            }
            let read = match &mut x.kind {
                ast::ExprKind::IfDefined(read) => read,
                _ => x,
            };
            let context = expected.and_then(|t| self.property_context(t, &key.name));
            // (Where it needs a context that none of several types tells:
            // evaluated later.)
            let unknown = context.is_none() && expected.is_some();
            if unknown {
                let (_, found) = self.speculate(|c| c.check_expr(ctx, read, None));
                if found.has_errors() {
                    continue;
                }
            }
            let e = self.check_expr(ctx, read, context);
            *read = self.bind_temp(ctx, e, out);
        }
    }

    /// The type of the property `name` in a literal of type `t`: that of
    /// its one object type.
    fn property_context(&mut self, t: Ty, name: &str) -> Option<Ty> {
        let mut objs = (t.members().into_iter()).filter(|m| m.is_structural());
        let (Some(t), None) = (objs.next(), objs.next()) else {
            return None;
        };
        self.fields_of(t)?
            .into_iter()
            .find(|f| f.0 == name)
            .map(|f| f.1)
    }

    /// Whether `name` is a `private` or `protected` field of class `t`: no
    /// property its spread has, by its type.
    fn is_private_field(&self, t: Ty, name: &str) -> bool {
        let field = self
            .class_index(t)
            .and_then(|c| self.classes[c].field(name));
        field.is_some_and(|(_, f)| f.access != ast::Access::Public)
    }

    /// `value`, an object literal made of what the types of the values spread
    /// in it tell, with the properties they have at run time (of type `ty`,
    /// its own unless one is open).
    pub(crate) fn settled(
        &mut self,
        ctx: &mut FnCtx,
        value: hir::Expr,
        spreads: &Spreads,
        ty: Ty,
        span: Span,
    ) -> hir::Expr {
        if value.ty == Ty::Error {
            return value;
        }
        let mut stmts = Vec::new();
        let object = self.bind_temp(ctx, value.clone(), &mut stmts);
        let Some(settle) = spreads.settle(&object, ty, span) else {
            return value;
        };
        let settle = self.check_expr(ctx, &settle, None);
        if spreads.open {
            return seq(stmts, settle, ty, span);
        }
        stmts.push(hir::Stmt::Expr(settle));
        let value = self.check_expr(ctx, &object, None);
        seq(stmts, value, ty, span)
    }

    /// The statements that spread a value in dictionary `dict` (a variable):
    /// `sets`, by its type, when it has just the properties that tells,
    /// else by name.
    fn spread_in_dict(
        &mut self,
        ctx: &mut FnCtx,
        spreads: &Spreads,
        dict: &str,
        sets: Vec<hir::Stmt>,
        span: Span,
    ) -> Vec<hir::Stmt> {
        let [SpreadPart::Source { src, .. }] = &spreads.parts[..] else {
            return sets;
        };
        let Some(test) = spreads.are(span) else {
            return sets;
        };
        let copy = spread_into(dict, src, span);
        vec![hir::Stmt::If {
            cond: self.check_expr(ctx, &test, None),
            then: sets,
            else_: vec![hir::Stmt::Expr(self.check_expr(ctx, &copy, None))],
        }]
    }

    /// Whether the property `name` of an object of type `t` may be
    /// `undefined`.
    fn expected_optional(&mut self, t: Option<Ty>, name: &str) -> bool {
        let of = |m: Ty| self.fields_of(m).into_iter().flatten();
        let members = t.map(|t| t.members()).unwrap_or_default();
        let mut fields = members.into_iter().flat_map(of);
        fields.any(|f| f.0 == name && f.1.has_member(Ty::Undefined))
    }
}

/// Copies the own properties of `src` into `dict`, a variable.
fn spread_into(dict: &str, src: &ast::Expr, span: Span) -> ast::Expr {
    let none = e(ast::ExprKind::Array(Vec::new()), span);
    let args = vec![name_expr(dict, span), src.clone(), none];
    prelude_call("__spreadInto", args, span)
}

/// Whether evaluating `e` runs no code that may change a variable or an
/// object (a getter is not expected to).
fn changes_nothing(e: &ast::Expr) -> bool {
    use ast::ExprKind as E;
    match &e.kind {
        E::Number { .. }
        | E::Bool(_)
        | E::Str(_)
        | E::BigInt(_)
        | E::Null
        | E::Ident(_)
        | E::This
        | E::Lambda(_) => true,
        E::Member { object: x, .. }
        | E::As { expr: x, .. }
        | E::Satisfies { expr: x, .. }
        | E::Instantiation { expr: x, .. }
        | E::ConstAssert(x)
        | E::NonNull(x)
        | E::Chain(x)
        | E::Spread(x)
        | E::IfDefined(x) => changes_nothing(x),
        E::Unary { op, expr } => *op != ast::UnaryOp::Delete && changes_nothing(expr),
        E::Index {
            object: a,
            index: b,
            ..
        }
        | E::Binary { lhs: a, rhs: b, .. }
        | E::Logical { lhs: a, rhs: b, .. } => changes_nothing(a) && changes_nothing(b),
        E::Cond { cond, then, else_ } => {
            [cond, then, else_].into_iter().all(|x| changes_nothing(x))
        }
        E::Template { exprs: xs, .. } | E::Array(xs) => xs.iter().all(changes_nothing),
        E::Object(props) => props.iter().all(|(_, x)| changes_nothing(x)),
        E::ObjectComputed(entries) => entries.iter().all(|entry| match entry {
            ast::ObjEntry::Named(_, x) | ast::ObjEntry::Spread(x) => changes_nothing(x),
            ast::ObjEntry::Computed(k, x, _) => changes_nothing(k) && changes_nothing(x),
        }),
        _ => false,
    }
}

/// Whether `e` has the same value whenever it is evaluated.
fn is_constant(e: &ast::Expr) -> bool {
    use ast::ExprKind as E;
    match &e.kind {
        E::Number { .. } | E::Bool(_) | E::Str(_) | E::BigInt(_) | E::Null | E::Lambda(_) => true,
        E::Ident(name) => name.name == "undefined",
        E::Unary { expr, .. } | E::ConstAssert(expr) => is_constant(expr),
        E::Array(items) => items.iter().all(is_constant),
        E::Object(props) => props.iter().all(|(_, x)| is_constant(x)),
        _ => false,
    }
}

/// Each of `names`, and whether an object of type `types` may lack it.
fn may_lack<'a>(
    names: impl IntoIterator<Item = &'a String>,
    types: &[(String, Ty)],
) -> Vec<(String, bool)> {
    let maybe = |n: &String| (types.iter()).any(|t| t.0 == *n && t.1.has_member(Ty::Undefined));
    names.into_iter().map(|n| (n.clone(), maybe(n))).collect()
}

/// What an object literal with spreads is made of (see
/// `expand_object_spread`), in the order it is written.
#[derive(Default)]
pub(crate) struct Spreads {
    parts: Vec<SpreadPart>,
    /// Whether a value may be of a type that does not tell all properties,
    /// which may give those of the others values of any type.
    pub(crate) open: bool,
}

enum SpreadPart {
    /// A property.
    Name(String),
    /// A value spread (its temporary): the names it gives, and whether it
    /// may lack each.
    Source {
        src: ast::Expr,
        names: Vec<(String, bool)>,
        /// Those of it that are left out (`{ a, ...rest }`).
        except: Vec<String>,
        /// Whether it is an object literal: it has no others.
        literal: bool,
    },
}

impl SpreadPart {
    fn gives(&self, name: &str) -> bool {
        match self {
            Self::Name(n) => n == name,
            Self::Source { names, .. } => names.iter().any(|n| n.0 == name),
        }
    }
}

impl Spreads {
    /// The rest of `src` without `except`, by its type the properties
    /// `names` (each whether it may lack it).
    fn rest(src: &ast::Expr, names: Vec<(String, bool)>, except: Vec<String>) -> Self {
        let rest = SpreadPart::Source {
            src: src.clone(),
            names,
            except,
            literal: false,
        };
        Self {
            parts: vec![rest],
            open: false,
        }
    }

    /// The names it gives, each where it is first written.
    fn names(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut add = |n: &String| {
            if !out.contains(n) {
                out.push(n.clone());
            }
        };
        for part in &self.parts {
            match part {
                SpreadPart::Name(n) => add(n),
                SpreadPart::Source { names, .. } => names.iter().for_each(|n| add(&n.0)),
            }
        }
        out
    }

    /// The marked names of a value spread (see `Intrinsic::AnyOwnAre`), and
    /// whether no other part gives them.
    fn marked(&self, names: &[(String, bool)], except: &[String]) -> (String, bool) {
        let mut marked = String::new();
        let mut alone = true;
        for (name, maybe) in names {
            let writers = self.parts.iter().filter(|p| p.gives(name)).count();
            alone &= writers == 1;
            marked.push(match (*maybe, writers) {
                (false, _) => '!',
                (true, 1) => '?',
                (true, _) => '*',
            });
            marked.push_str(name);
            marked.push('\0');
        }
        for name in except {
            marked.push('-');
            marked.push_str(name);
            marked.push('\0');
        }
        (marked, alone)
    }

    /// Whether the values have at run time just the properties that their
    /// types tell; `None` when they do for sure.
    fn are(&self, span: Span) -> Option<ast::Expr> {
        let test = |part: &SpreadPart| {
            let SpreadPart::Source {
                src,
                names,
                except,
                literal,
            } = part
            else {
                return None;
            };
            let (marked, alone) = self.marked(names, except);
            let args = vec![src.clone(), e(ast::ExprKind::Str(marked), span)];
            (!(*literal && alone)).then(|| prelude_call("__spreadIs", args, span))
        };
        (self.parts.iter().filter_map(test)).reduce(|a, b| {
            let (lhs, rhs) = (Box::new(a), Box::new(b));
            let op = ast::LogicalOp::And;
            e(ast::ExprKind::Logical { op, lhs, rhs }, span)
        })
    }

    /// What gives `object` of type `ty`, made of what the types of the values
    /// tell, the properties they have at run time (its value the object to
    /// use when `open`); `None` when it has them.
    fn settle(&self, object: &ast::Expr, ty: Ty, span: Span) -> Option<ast::Expr> {
        let are = self.are(span)?;
        let (mut sources, mut parts) = (Vec::new(), Vec::new());
        for part in &self.parts {
            let text = match part {
                SpreadPart::Name(n) => format!(".{n}"),
                SpreadPart::Source {
                    src, names, except, ..
                } => {
                    sources.push(src.clone());
                    format!("*{}", self.marked(names, except).0)
                }
            };
            parts.push(e(ast::ExprKind::Str(text), span));
        }
        let array = |items| e(ast::ExprKind::Array(items), span);
        let open = e(ast::ExprKind::Bool(self.open), span);
        let args = vec![object.clone(), array(sources), array(parts), open];
        let all = prelude_call("__spreadAll", args, span);
        if self.open {
            let cond = ast::ExprKind::Cond {
                cond: Box::new(are),
                then: Box::new(as_type(object.clone(), ty)),
                else_: Box::new(as_type(all, ty)),
            };
            return Some(e(cond, span));
        }
        let (lhs, rhs) = (Box::new(are), Box::new(all));
        let op = ast::LogicalOp::Or;
        Some(e(ast::ExprKind::Logical { op, lhs, rhs }, span))
    }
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
