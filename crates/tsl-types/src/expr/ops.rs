//! Conditions, unary and binary operators, and texts.

use tsl_diagnostics::{
    codes,
    names::{getter, is_hidden_field},
    Diagnostic, Span,
};
use tsl_hir as hir;
use tsl_hir::{BinOp, CmpOp, Const, ExprKind, Ty, UnOp};
use tsl_syntax::ast;

use super::{coerce::literal_texts, numeric_literal, wants_literal};
use crate::{
    hir_build::{error_expr, mk, seq},
    narrow::nullish_literal,
    Checker, FnCtx,
};

/// The value of `e` when it is a constant string (possibly after side
/// effects: `typeof x` of a static type is `Seq { x; "tag" }`).
fn const_str(e: &hir::Expr) -> Option<&str> {
    match &e.kind {
        ExprKind::Const(hir::Const::Str(s)) => Some(s),
        ExprKind::Seq { value, .. } => const_str(value),
        _ => None,
    }
}

/// The statements that evaluate `e` for its side effects only (none for
/// constants and variable reads).
fn side_effects(e: hir::Expr) -> Vec<hir::Stmt> {
    match e.kind {
        ExprKind::Const(_) | ExprKind::Load(hir::Place::Local(_)) => Vec::new(),
        ExprKind::Seq { mut stmts, value } => {
            stmts.extend(side_effects(*value));
            stmts
        }
        _ => vec![hir::Stmt::Expr(e)],
    }
}

/// `stmts` then the constant `value`.
fn seq_const(stmts: Vec<hir::Stmt>, value: hir::Const, ty: Ty, span: Span) -> hir::Expr {
    let c = mk(ExprKind::Const(value), ty, span);
    if stmts.is_empty() {
        return c;
    }
    seq(stmts, c, ty, span)
}

/// The boolean constant `e` evaluates to (after side effects), if any.
fn const_bool(e: &hir::Expr) -> Option<bool> {
    match &e.kind {
        ExprKind::Const(hir::Const::Bool(b)) => Some(*b),
        ExprKind::Seq { value, .. } => const_bool(value),
        _ => None,
    }
}

/// `lhs && rhs` / `lhs || rhs` on booleans; decided now when `lhs` is a
/// constant (`true && x` is `x`, `false && x` is `false`).
pub(super) fn logical_bool(and: bool, lhs: hir::Expr, rhs: hir::Expr, span: Span) -> hir::Expr {
    match const_bool(&lhs) {
        Some(b) if b == and => {
            let stmts = side_effects(lhs);
            if stmts.is_empty() {
                rhs
            } else {
                let ty = rhs.ty;
                seq(stmts, rhs, ty, span)
            }
        }
        Some(b) => seq_const(side_effects(lhs), hir::Const::Bool(b), Ty::Bool, span),
        None => mk(
            ExprKind::Logical {
                and,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            },
            Ty::Bool,
            span,
        ),
    }
}

/// The HIR operator of an arithmetic or bitwise AST operator.
pub(super) fn bin_op(op: ast::BinaryOp) -> BinOp {
    match op {
        ast::BinaryOp::Add => BinOp::Add,
        ast::BinaryOp::Sub => BinOp::Sub,
        ast::BinaryOp::Mul => BinOp::Mul,
        ast::BinaryOp::Div => BinOp::Div,
        ast::BinaryOp::Rem => BinOp::Rem,
        ast::BinaryOp::Exp => BinOp::Pow,
        ast::BinaryOp::Shl => BinOp::Shl,
        ast::BinaryOp::Shr => BinOp::Shr,
        ast::BinaryOp::UShr => BinOp::UShr,
        ast::BinaryOp::BitAnd => BinOp::BitAnd,
        ast::BinaryOp::BitOr => BinOp::BitOr,
        ast::BinaryOp::BitXor => BinOp::BitXor,
        _ => unreachable!("not an arithmetic operator: {op:?}"),
    }
}

/// A value of a string literal type (or a union of them) as a `string`,
/// for its properties and methods (the same representation).
pub(super) fn str_literal_as_string(mut e: hir::Expr) -> hir::Expr {
    if e.ty.is_literal() && e.ty.widened() == Ty::Str {
        e.ty = Ty::Str;
    }
    e
}

impl Checker<'_> {
    /// Checks a condition and applies truthiness (design doc 1.5).
    pub(crate) fn check_cond(&mut self, ctx: &mut FnCtx, e: &ast::Expr) -> hir::Expr {
        // `a && b` / `a || b` as a condition: only its truthiness matters,
        // so the operands are tested as conditions (no operand value).
        if let ast::ExprKind::Logical { op, lhs, rhs } = &e.kind {
            if *op != ast::LogicalOp::Coalesce {
                return self.logical_cond(ctx, *op == ast::LogicalOp::And, lhs, rhs, e.span);
            }
        }
        let x = self.check_maybe_missing(ctx, e, None);
        self.truthy(x)
    }

    /// `a && b` / `a || b` as a boolean.
    fn logical_cond(
        &mut self,
        ctx: &mut FnCtx,
        and: bool,
        l: &ast::Expr,
        r: &ast::Expr,
        span: Span,
    ) -> hir::Expr {
        let (t, f) = self.cond_facts(ctx, l);
        let lhs = self.check_cond(ctx, l);
        let saved = ctx.narrow.clone();
        self.apply_facts(ctx, if and { &t } else { &f });
        let rhs = self.check_cond(ctx, r);
        ctx.narrow = saved;
        logical_bool(and, lhs, rhs, span)
    }

    /// `a && b` / `a || b` as a value: one of the operands, as in
    /// JavaScript (`name || "anon"`). Boolean operands keep the boolean
    /// form; otherwise `(#t = a, truthy(#t) ? .. : ..)`, typed as the union
    /// of the right operand and the part of the left one that can be the
    /// result (its falsy members for `&&`, its non-null members for `||`).
    pub(super) fn logical_value(
        &mut self,
        ctx: &mut FnCtx,
        and: bool,
        l: &ast::Expr,
        r: &ast::Expr,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let (t, f) = self.cond_facts(ctx, l);
        // (A literal type of the left operand is kept where one is
        // expected.)
        self.keep_literals = wants_literal(expected);
        let lhs = self.check_maybe_missing(ctx, l, None);
        self.keep_literals = false;
        if lhs.ty == Ty::Error {
            return error_expr(span);
        }
        let saved = ctx.narrow.clone();
        self.apply_facts(ctx, if and { &t } else { &f });
        let hint = expected.or_else(|| lhs.ty.non_null().is_value().then(|| lhs.ty.non_null()));
        let rhs = self.check_expr(ctx, r, hint);
        ctx.narrow = saved;
        if rhs.ty == Ty::Error {
            return error_expr(span);
        }
        // `x && f()` with `f` giving nothing: `undefined` once it ran (as in
        // JavaScript).
        let rhs = if rhs.ty == Ty::Void {
            seq(
                vec![hir::Stmt::Expr(rhs)],
                mk(ExprKind::Const(Const::Undefined), Ty::Undefined, span),
                Ty::Undefined,
                span,
            )
        } else {
            rhs
        };
        if lhs.ty == Ty::Bool && rhs.ty == Ty::Bool {
            return logical_bool(and, lhs, rhs, span);
        }
        // The left operand's type when it is the result.
        let kept = if and {
            self.falsy_part(lhs.ty)
        } else {
            lhs.ty.non_null()
        };
        if !and && self.falsy_part(lhs.ty) == Ty::Never {
            // `obj || x` with a non-null object: always `obj`.
            return lhs;
        }
        let mut stmts = Vec::new();
        let tmp = self.temp(ctx, lhs, &mut stmts);
        if kept == Ty::Never {
            // `obj && x` with a non-null object (or `null || x`): always `x`.
            let ty = rhs.ty;
            return seq(stmts, rhs, ty, span);
        }
        let test = self.truthy(tmp.clone());
        let left = self.narrow_expr(tmp, kept);
        let (a, b, ty) = match self.unify_branches(left, rhs, span) {
            Some(v) => v,
            None => return error_expr(span),
        };
        let (then, else_) = if and { (b, a) } else { (a, b) };
        seq(
            stmts,
            mk(
                ExprKind::Cond {
                    cond: Box::new(test),
                    then: Box::new(then),
                    else_: Box::new(else_),
                },
                ty,
                span,
            ),
            ty,
            span,
        )
    }

    /// The members of `ty` that have falsy values (`null`, `undefined`,
    /// `false`, `0`, `""`, `0n`); objects are always truthy.
    fn falsy_part(&self, ty: Ty) -> Ty {
        if ty.is_dynamic() {
            return ty;
        }
        // (`boolean` gives `false`, and a literal type its falsy values, as
        // in TypeScript.)
        Ty::union(ty.members().into_iter().filter_map(|m| {
            if m == Ty::Bool {
                return Some(Ty::lit(hir::Lit::Bool(false)));
            }
            // (`string` gives `""`.)
            if m == Ty::Str {
                return Some(Ty::lit(hir::Lit::Str(String::new())));
            }
            if let Some((base, values)) = m.literals() {
                let falsy: Vec<hir::Lit> = values
                    .into_iter()
                    .filter(crate::narrow::lit_falsy)
                    .collect();
                return (!falsy.is_empty()).then(|| Ty::literal(base, falsy));
            }
            (m.is_nullish()
                || m == Ty::Str
                || m.is_numeric()
                || m.is_dynamic()
                || self.is_bigint(m))
            .then_some(m)
        }))
    }

    pub(crate) fn truthy(&mut self, e: hir::Expr) -> hir::Expr {
        match e.ty {
            Ty::Bool | Ty::Error => e,
            // (Unreachable code: see `coerce`.)
            Ty::Never => {
                let span = e.span;
                seq(
                    vec![hir::Stmt::Expr(e)],
                    mk(ExprKind::Const(Const::Bool(false)), Ty::Bool, span),
                    Ty::Bool,
                    span,
                )
            }
            t if t.is_numeric() || t == Ty::Str || t.is_reference() => {
                let span = e.span;
                mk(ExprKind::Convert(Box::new(e)), Ty::Bool, span)
            }
            // A literal type (`true` read from a `Record<string, true>`,
            // which may be `undefined`): as its base.
            t if t.repr() != t => {
                let mut e = e;
                e.ty = t.repr();
                self.truthy(e)
            }
            t => {
                self.error(
                    codes::TYPE_MISMATCH,
                    format!("a value of type `{t}` cannot be used as a condition"),
                    e.span,
                );
                error_expr(e.span)
            }
        }
    }

    /// Checks a conditional expression `c ? then : else_`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_cond_expr(
        &mut self,
        ctx: &mut FnCtx,
        c: &ast::Expr,
        then: &ast::Expr,
        else_: &ast::Expr,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // (`const d = c ? "up" : "down"` has type `"up" | "down"`.)
        let keep = self.literal_ctx;
        let (t, f) = self.cond_facts(ctx, c);
        let cond = self.check_cond(ctx, c);
        let saved = ctx.narrow.clone();
        // An empty array in one branch (`wide ? xs.map(f) : []`): an array
        // of the other branch's type, as TypeScript's `never[]` joins it.
        let empty =
            |x: &ast::Expr| matches!(&x.kind, ast::ExprKind::Array(items) if items.is_empty());
        let then_expected = if expected.is_none() && empty(then) && !empty(else_) {
            self.apply_facts(ctx, &f);
            let (other, _) = self.speculate(|c| c.check_expr(ctx, else_, None));
            ctx.narrow = saved.clone();
            // (Of a tuple, `["quote"] as const`, the array of its elements.)
            Some(other.ty.tuple_array().unwrap_or(other.ty)).filter(|t| t.elem().is_some())
        } else {
            expected
        };
        self.apply_facts(ctx, &t);
        self.keep_literals = keep;
        let (then_ast, else_ast) = (then, else_);
        let then = self.check_expr(ctx, then, then_expected);
        ctx.narrow = saved.clone();
        self.apply_facts(ctx, &f);
        let hint = if then.ty.is_numeric() && !(keep && wants_literal(expected)) {
            Some(then.ty.repr())
        } else if expected.is_none()
            && empty(else_)
            && then.ty.tuple_array().unwrap_or(then.ty).elem().is_some()
        {
            Some(then.ty.tuple_array().unwrap_or(then.ty))
        } else {
            expected
        };
        self.keep_literals = keep;
        let else_ = self.check_expr(ctx, else_, hint);
        // (The tuple of the other branch as the array the empty one is.)
        let (then, else_) = match (then.ty.tuple_array(), else_.ty.tuple_array()) {
            (Some(a), None) if empty(else_ast) && else_.ty == a => (self.coerce(then, a), else_),
            (None, Some(b)) if empty(then_ast) && then.ty == b => (then, self.coerce(else_, b)),
            _ => (then, else_),
        };
        let (at, bt) = (then.ty, else_.ty);
        // Object literals with different properties (`c ? { x: 1 } : {}`):
        // one object type with the properties of both, those missing in one
        // `T | undefined`, as TypeScript's normalization of object literal
        // unions reads them; both built with that layout.
        if let (None, Some(n)) = (
            expected,
            self.normalized_literals(then_ast, else_ast, at, bt),
        ) {
            ctx.narrow = saved.clone();
            self.apply_facts(ctx, &t);
            let a = self.check_expr_coerce(ctx, then_ast, n);
            ctx.narrow = saved.clone();
            self.apply_facts(ctx, &f);
            let b = self.check_expr_coerce(ctx, else_ast, n);
            ctx.narrow = saved;
            return mk(
                ExprKind::Cond {
                    cond: Box::new(cond),
                    then: Box::new(a),
                    else_: Box::new(b),
                },
                n,
                span,
            );
        }
        ctx.narrow = saved;
        // Branches each of the expected type whose union is not (`c ? 0 :
        // tip` for `number | { topLeft?: number; ... }`, `tip` an object
        // read by name as the member): each converted to it, as TypeScript
        // checks each branch against the contextual type.
        if let Some(exp) = expected.filter(|e| {
            at != bt && at.is_value() && bt.is_value() && *e != Ty::Void && !e.is_dynamic()
        }) {
            if self.can_coerce_to(at, exp)
                && self.can_coerce_to(bt, exp)
                && !self.can_coerce_to(Ty::union([at, bt]), exp)
            {
                let (a, b) = (self.coerce(then, exp), self.coerce(else_, exp));
                return mk(
                    ExprKind::Cond {
                        cond: Box::new(cond),
                        then: Box::new(a),
                        else_: Box::new(b),
                    },
                    exp,
                    span,
                );
            }
        }
        // Functions one of which converts to the other (`head ? TableHead :
        // TableCell`, their props alike): of that type, as TypeScript's
        // subtype reduction of a conditional's union reads them.
        let fn_join = |c: &mut Self| -> Option<Ty> {
            if at == bt || at.signature().is_none() || bt.signature().is_none() {
                return None;
            }
            if c.can_coerce_to(bt, at) {
                Some(at)
            } else if c.can_coerce_to(at, bt) {
                Some(bt)
            } else {
                None
            }
        };
        let join = fn_join(self);
        let unified = match self.unify(then.clone(), else_.clone()) {
            Ok(v) => Ok(v),
            Err(e) if join.is_some() => match join {
                Some(j) => Ok((
                    self.coerce(then.clone(), j),
                    self.coerce(else_.clone(), j),
                    j,
                )),
                None => Err(e),
            },
            Err(e) if at.is_value() && bt.is_value() => {
                // Different types: the result is their union.
                let u = Ty::union([at, bt]);
                if u == Ty::Unknown || u == Ty::Any {
                    let (a, b) = (self.coerce(then, u), self.coerce(else_, u));
                    return mk(
                        ExprKind::Cond {
                            cond: Box::new(cond),
                            then: Box::new(a),
                            else_: Box::new(b),
                        },
                        u,
                        span,
                    );
                }
                match (
                    self.coerce_to_union(then.clone(), u),
                    self.coerce_to_union(else_.clone(), u),
                ) {
                    (Ok(a), Ok(b)) => Ok((a, b, u)),
                    _ => Err(e),
                }
            }
            Err(e) => Err(e),
        };
        match unified {
            Ok((then, else_, ty)) => mk(
                ExprKind::Cond {
                    cond: Box::new(cond),
                    then: Box::new(then),
                    else_: Box::new(else_),
                },
                ty,
                span,
            ),
            // A `void` branch and a value where no value is used (`() => (c
            // ? save() : nav.pop())` for a `() => void`): `void`, the value
            // discarded.
            Err((a, b))
                if (a == Ty::Void || b == Ty::Void)
                    && matches!(expected, None | Some(Ty::Void))
                    && a != Ty::Error
                    && b != Ty::Error =>
            {
                let discard = |x: hir::Expr| {
                    if x.ty == Ty::Void {
                        return x;
                    }
                    let span = x.span;
                    seq(
                        vec![hir::Stmt::Expr(x)],
                        mk(ExprKind::Const(Const::Undefined), Ty::Void, span),
                        Ty::Void,
                        span,
                    )
                };
                mk(
                    ExprKind::Cond {
                        cond: Box::new(cond),
                        then: Box::new(discard(then)),
                        else_: Box::new(discard(else_)),
                    },
                    Ty::Void,
                    span,
                )
            }
            Err((a, b)) => {
                self.error(
                    codes::TYPE_MISMATCH,
                    format!("the branches have different types: `{a}` and `{b}`"),
                    span,
                );
                error_expr(span)
            }
        }
    }

    /// The normalized type of conditional branches `a` / `b` (see
    /// `check_cond_expr`): both object literals of simple values (checked
    /// again with it), of object types `at` / `bt` with different
    /// properties, those in both of one type.
    fn normalized_literals(&mut self, a: &ast::Expr, b: &ast::Expr, at: Ty, bt: Ty) -> Option<Ty> {
        // (Also conditional expressions of such literals, nested.)
        fn simple(e: &ast::Expr) -> bool {
            match &e.kind {
                ast::ExprKind::Object(props) => props
                    .iter()
                    .all(|(k, v)| k.name != "..." && crate::defaults::simple_operand(v)),
                ast::ExprKind::Cond { cond, then, else_ } => {
                    crate::defaults::simple_operand(cond) && simple(then) && simple(else_)
                }
                _ => false,
            }
        }
        if !simple(a) || !simple(b) {
            return None;
        }
        let n = crate::typeops::normalized_objects(at, bt)?;
        // (Not for the same properties of other types.)
        let names = |t: Ty| {
            let mut v: Vec<String> = match t.kind() {
                tsl_hir::TyKind::Object(f) => f.into_iter().map(|x| x.0).collect(),
                _ => Vec::new(),
            };
            v.sort();
            v
        };
        (names(at) != names(bt)).then_some(n)
    }

    pub(super) fn unary(
        &mut self,
        ctx: &mut FnCtx,
        op: ast::UnaryOp,
        expr: &ast::Expr,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        match op {
            ast::UnaryOp::Void => {
                let x = self.check_expr(ctx, expr, None);
                seq(
                    vec![hir::Stmt::Expr(x)],
                    mk(ExprKind::Const(hir::Const::Undefined), Ty::Undefined, span),
                    Ty::Undefined,
                    span,
                )
            }
            ast::UnaryOp::TypeOf => {
                if self.is_global_this(ctx, expr) {
                    return mk(ExprKind::Const(Const::Str("object".into())), Ty::Str, span);
                }
                let x = self.check_maybe_missing(ctx, expr, None);
                self.type_of(x, span)
            }
            ast::UnaryOp::Delete => {
                let dict_target = match &expr.kind {
                    ast::ExprKind::Index {
                        object,
                        index,
                        optional: false,
                    } => Some((object, Some(index), None)),
                    ast::ExprKind::Member {
                        object,
                        property,
                        optional: false,
                    } => Some((object, None, Some(property))),
                    _ => None,
                };
                if let Some((object, index, property)) = dict_target {
                    if self
                        .path_of(ctx, object)
                        .is_some_and(|(_, t)| t.dict_value().is_some())
                    {
                        let dict = self.check_expr(ctx, object, None);
                        let key = match (index, property) {
                            (Some(i), _) => self.check_dict_key(ctx, i),
                            (_, Some(p)) => mk(
                                ExprKind::Const(hir::Const::Str(p.name.clone())),
                                Ty::Str,
                                p.span,
                            ),
                            _ => unreachable!(),
                        };
                        return mk(
                            ExprKind::DictDelete {
                                dict: Box::new(dict),
                                key: Box::new(key),
                            },
                            Ty::Bool,
                            span,
                        );
                    }
                }
                if let ast::ExprKind::Member {
                    object,
                    property,
                    optional: false,
                } = &expr.kind
                {
                    let obj = self.check_expr(ctx, object, None);
                    if obj.ty == Ty::Error {
                        return error_expr(span);
                    }
                    // An optional (nullable) field is set to `undefined`.
                    let nullable_field = self.class_index(obj.ty).is_some_and(|c| {
                        self.classes[c]
                            .field(&property.name)
                            .is_some_and(|(_, f)| f.ty.is_nullable())
                    });
                    if nullable_field {
                        let assign = ast::Expr {
                            kind: ast::ExprKind::Assign {
                                op: None,
                                target: Box::new(expr.clone()),
                                value: Box::new(crate::destructure::name_expr("undefined", span)),
                            },
                            span,
                        };
                        let a = self.check_expr(ctx, &assign, None);
                        return seq(
                            vec![hir::Stmt::Expr(a)],
                            mk(ExprKind::Const(hir::Const::Bool(true)), Ty::Bool, span),
                            Ty::Bool,
                            span,
                        );
                    }
                }
                self.diags.push(
                    Diagnostic::error(
                        codes::NOT_IMPLEMENTED,
                        "`delete` is only supported on dictionary entries and optional properties",
                    )
                    .with_span(span)
                    .with_help("for an optional property, assign `undefined` instead"),
                );
                error_expr(span)
            }
            ast::UnaryOp::Not => {
                let x = self.check_cond(ctx, expr);
                mk(
                    ExprKind::Unary {
                        op: UnOp::Not,
                        expr: Box::new(x),
                    },
                    Ty::Bool,
                    span,
                )
            }
            ast::UnaryOp::Plus => {
                let x = self.check_expr(ctx, expr, expected.filter(|t| t.is_numeric()));
                match x.ty {
                    t if t.is_numeric() || t == Ty::Error => x,
                    Ty::Str | Ty::Bool => mk(ExprKind::Convert(Box::new(x)), Ty::F64, span),
                    t => {
                        self.error(
                            codes::BAD_OPERANDS,
                            format!("unary `+` cannot be applied to `{t}`"),
                            span,
                        );
                        error_expr(span)
                    }
                }
            }
            ast::UnaryOp::Neg | ast::UnaryOp::BitNot => {
                let x = self.check_expr(ctx, expr, expected.filter(|t| t.is_numeric()));
                let sym = if op == ast::UnaryOp::Neg { "-" } else { "~" };
                let x = match self.operator_unary(sym, x, span) {
                    Ok(e) => return e,
                    Err(x) => x,
                };
                let ok = match op {
                    ast::UnaryOp::Neg => x.ty.is_numeric() && x.ty != Ty::U8,
                    _ => x.ty.is_integer() || x.ty == Ty::F64,
                };
                if x.ty == Ty::Error {
                    return x;
                }
                if !ok {
                    let sym = if op == ast::UnaryOp::Neg { "-" } else { "~" };
                    self.error(
                        codes::BAD_OPERANDS,
                        format!("unary `{sym}` cannot be applied to `{}`", x.ty),
                        span,
                    );
                    return error_expr(span);
                }
                let ty = x.ty;
                mk(
                    ExprKind::Unary {
                        op: if op == ast::UnaryOp::Neg {
                            UnOp::Neg
                        } else {
                            UnOp::BitNot
                        },
                        expr: Box::new(x),
                    },
                    ty,
                    span,
                )
            }
        }
    }

    /// Checks two operands so that a bare numeric literal takes the type of
    /// the other operand.
    fn check_pair(
        &mut self,
        ctx: &mut FnCtx,
        a: &ast::Expr,
        b: &ast::Expr,
        expected: Option<Ty>,
        keep_literals: bool,
    ) -> (hir::Expr, hir::Expr) {
        let hint = |t: Ty| {
            if t.is_numeric() {
                Some(t.repr())
            } else {
                expected
            }
        };
        if numeric_literal(a).is_some() && numeric_literal(b).is_none() {
            self.keep_literals = keep_literals;
            let rb = self.check_expr(ctx, b, expected);
            self.keep_literals = keep_literals;
            let ra = self.check_expr(ctx, a, hint(rb.ty));
            (ra, rb)
        } else {
            self.keep_literals = keep_literals;
            let ra = self.check_expr(ctx, a, expected);
            self.keep_literals = keep_literals;
            let rb = self.check_expr(ctx, b, hint(ra.ty));
            (ra, rb)
        }
    }

    /// Reports `a === b` where the literal types of the operands have no
    /// value in common (`"up" | "down"` and `"left"`): always false.
    fn no_overlap(&mut self, op: ast::BinaryOp, a: Ty, b: Ty, span: Span) {
        let lits = |t: Ty| match t.non_null().literals() {
            Some(l) if t.members().iter().all(|m| m.is_literal() || m.is_nullish()) => Some(l),
            _ => None,
        };
        let (Some((ba, va)), Some((bb, vb))) = (lits(a), lits(b)) else {
            return;
        };
        let nullish = |t: Ty| t.members().iter().any(|m| m.is_nullish());
        if ba != bb || va.iter().any(|v| vb.contains(v)) || (nullish(a) && nullish(b)) {
            return;
        }
        let always = if op.strict() == ast::BinaryOp::Eq {
            "false"
        } else {
            "true"
        };
        self.error(
            codes::TYPE_MISMATCH,
            format!("this comparison is always {always}: `{a}` and `{b}` have no value in common"),
            span,
        );
    }

    /// Brings two operands to a common type using implicit widening.
    #[allow(clippy::result_large_err)]
    pub(crate) fn unify(
        &mut self,
        a: hir::Expr,
        b: hir::Expr,
    ) -> Result<(hir::Expr, hir::Expr, Ty), (Ty, Ty)> {
        if a.ty == b.ty {
            let t = a.ty;
            return Ok((a, b, t));
        }
        if a.ty == Ty::Error || b.ty == Ty::Error {
            return Ok((a, b, Ty::Error));
        }
        // Literal types: their union when the representations agree
        // (`"up"` and `"down"`, `10` and `number`), otherwise their bases.
        let (wa, wb) = (a.ty.widened(), b.ty.widened());
        if wa != a.ty || wb != b.ty {
            // (A union with literal members holding the other value, `S |
            // false | null` and `S` for `p.s !== undefined ? p.s : {}`: that
            // union, its `false` not widened.)
            if b.ty.is_union() && wb != b.ty {
                if let Ok(a2) = self.coerce_to_union(a.clone(), b.ty) {
                    let t = b.ty;
                    return Ok((a2, b, t));
                }
            }
            if a.ty.is_union() && wa != a.ty {
                if let Ok(b2) = self.coerce_to_union(b.clone(), a.ty) {
                    let t = a.ty;
                    return Ok((a, b2, t));
                }
            }
            let (mut a, mut b) = (a, b);
            if wa == wb {
                let t = Ty::union([a.ty, b.ty]);
                a.ty = t;
                b.ty = t;
                return Ok((a, b, t));
            }
            // (Also with `null` / `undefined` on one side: `Kind` and
            // `Kind | undefined` give `Kind | undefined`.)
            // (And `undefined` with `Kind | undefined`: `kind &&
            // voices[kind]`.)
            let only_nullish = |t: Ty| t.non_null() == Ty::Never;
            if wa.non_null() == wb.non_null() || only_nullish(wa) || only_nullish(wb) {
                let t = Ty::union([a.ty, b.ty]);
                let a = self.coerce(a, t);
                let b = self.coerce(b, t);
                return Ok((a, b, t));
            }
            a.ty = wa;
            b.ty = wb;
            return self.unify(a, b);
        }
        if b.ty.is_union() || b.ty.is_nullish() {
            if let Ok(a2) = self.coerce_to_union(a.clone(), b.ty) {
                let t = b.ty;
                return Ok((a2, b, t));
            }
        }
        if a.ty.is_union() || a.ty.is_nullish() {
            if let Ok(b2) = self.coerce_to_union(b.clone(), a.ty) {
                let t = a.ty;
                return Ok((a, b2, t));
            }
        }
        if self.upcasts_to(a.ty, b.ty) {
            let t = b.ty;
            let a = self.coerce(a, t);
            return Ok((a, b, t));
        }
        if self.upcasts_to(b.ty, a.ty) {
            let t = a.ty;
            let b = self.coerce(b, t);
            return Ok((a, b, t));
        }
        if b.ty.is_structural() && self.structural_mismatch(a.ty, b.ty) == Some(None) {
            let t = b.ty;
            let a = self.coerce(a, t);
            return Ok((a, b, t));
        }
        if a.ty.is_structural() && self.structural_mismatch(b.ty, a.ty) == Some(None) {
            let t = a.ty;
            let b = self.coerce(b, t);
            return Ok((a, b, t));
        }
        if a.ty == Ty::Never {
            let t = b.ty;
            return Ok((a, b, t));
        }
        if b.ty == Ty::Never {
            let t = a.ty;
            return Ok((a, b, t));
        }
        if a.ty.widens_to(b.ty) {
            let t = b.ty;
            let a = self.coerce(a, t);
            return Ok((a, b, t));
        }
        if b.ty.widens_to(a.ty) {
            let t = a.ty;
            let b = self.coerce(b, t);
            return Ok((a, b, t));
        }
        Err((a.ty, b.ty))
    }

    /// `typeof x === tag`: decided from the type of `x` when it can be (no
    /// member or every member has the tag), a type test when one member of
    /// a union has it, otherwise a comparison of the run-time tag.
    fn typeof_test(&mut self, ctx: &mut FnCtx, x: &ast::Expr, tag: &str, span: Span) -> hir::Expr {
        let x = self.check_expr(ctx, x, None);
        let constant = |x: hir::Expr, b: bool| {
            seq(
                vec![hir::Stmt::Expr(x)],
                mk(ExprKind::Const(Const::Bool(b)), Ty::Bool, span),
                Ty::Bool,
                span,
            )
        };
        if x.ty.is_union() && !x.ty.is_dynamic() {
            let members = x.ty.members();
            let matched: Vec<Ty> = members
                .iter()
                .copied()
                .filter(|&m| self.typeof_tag_of(m) == tag)
                .collect();
            if matched.is_empty() || matched.len() == members.len() {
                let all = !matched.is_empty();
                return self.static_typeof_test(x, all, tag, span);
            }
            let test = match matched[..] {
                [Ty::Str] => Some(hir::TypeTest::Str),
                [Ty::Undefined] => Some(hir::TypeTest::Undefined),
                [m] if m.is_numeric() || m == Ty::Bool => Some(hir::TypeTest::Prim(m)),
                _ => None,
            };
            if let Some(test) = test {
                return mk(
                    ExprKind::TypeTest {
                        expr: Box::new(x),
                        test,
                    },
                    Ty::Bool,
                    span,
                );
            }
        }
        if !x.ty.is_union() && !x.ty.is_dynamic() && !self.holds_strings(x.ty) {
            let all = self.typeof_tag_of(x.ty) == tag;
            return self.static_typeof_test(x, all, tag, span);
        }
        // (The tags a type test gives exactly, without making the string.)
        let test = match tag {
            "number" => Some(hir::TypeTest::Number),
            "string" => Some(hir::TypeTest::Str),
            "boolean" => Some(hir::TypeTest::Prim(Ty::Bool)),
            "undefined" => Some(hir::TypeTest::Undefined),
            _ => None,
        };
        if let Some(test) = test {
            return mk(
                ExprKind::TypeTest {
                    expr: Box::new(x),
                    test,
                },
                Ty::Bool,
                span,
            );
        }
        let tag_of = self.type_of(x.clone(), span);
        if let Some(t) = const_str(&tag_of) {
            return constant(tag_of.clone(), t == tag);
        }
        let known = hir::TypeOfTag::ALL.into_iter().find(|t| t.name() == tag);
        if let Some(t) = known.filter(|_| x.ty.is_dynamic() || x.ty.is_union()) {
            return mk(
                ExprKind::TypeTest {
                    expr: Box::new(x),
                    test: hir::TypeTest::TypeOf(t),
                },
                Ty::Bool,
                span,
            );
        }
        let lit = mk(ExprKind::Const(Const::Str(tag.into())), Ty::Str, span);
        mk(
            ExprKind::Compare {
                op: hir::CmpOp::Eq,
                lhs: Box::new(tag_of),
                rhs: Box::new(lit),
            },
            Ty::Bool,
            span,
        )
    }

    /// `typeof x === tag` where the type of `x` gives the tag (`all`: every
    /// value of the type has it; otherwise none has): still `undefined` /
    /// `null` when the slot holds them.
    fn static_typeof_test(&mut self, x: hir::Expr, all: bool, tag: &str, span: Span) -> hir::Expr {
        let missing = x.ty.holds_missing();
        let test = |x: hir::Expr, test: hir::TypeTest| {
            mk(
                ExprKind::TypeTest {
                    expr: Box::new(x),
                    test,
                },
                Ty::Bool,
                span,
            )
        };
        let not = |e: hir::Expr| {
            mk(
                ExprKind::Unary {
                    op: hir::UnOp::Not,
                    expr: Box::new(e),
                },
                Ty::Bool,
                span,
            )
        };
        match (missing, all, tag) {
            (true, _, "undefined") => test(x, hir::TypeTest::Undefined),
            // (`typeof null` is "object".)
            (true, true, "object") => not(test(x, hir::TypeTest::Undefined)),
            (true, true, _) => not(test(x, hir::TypeTest::Nullish)),
            (true, false, "object") => test(x, hir::TypeTest::Null),
            _ => seq(
                vec![hir::Stmt::Expr(x)],
                mk(ExprKind::Const(Const::Bool(all)), Ty::Bool, span),
                Ty::Bool,
                span,
            ),
        }
    }

    pub(super) fn binary(
        &mut self,
        ctx: &mut FnCtx,
        op: ast::BinaryOp,
        lhs: &ast::Expr,
        rhs: &ast::Expr,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let expected = if op.is_comparison() {
            None
        } else {
            expected.filter(|t| t.is_numeric())
        };
        if op.is_equality() {
            let literal = match (nullish_literal(rhs), nullish_literal(lhs)) {
                (Some(t), _) => Some((lhs, t)),
                (None, Some(t)) => Some((rhs, t)),
                _ => None,
            };
            if let Some((other, lit)) = literal {
                return self.nullish_compare(ctx, other, lit, op, span);
            }
            let typeof_lit = match (&lhs.kind, &rhs.kind) {
                (
                    ast::ExprKind::Unary {
                        op: ast::UnaryOp::TypeOf,
                        expr,
                    },
                    ast::ExprKind::Str(tag),
                )
                | (
                    ast::ExprKind::Str(tag),
                    ast::ExprKind::Unary {
                        op: ast::UnaryOp::TypeOf,
                        expr,
                    },
                ) => Some((expr, tag)),
                _ => None,
            };
            if let Some((x, tag)) = typeof_lit {
                let test = self.typeof_test(ctx, x, tag, span);
                return if op.strict() == ast::BinaryOp::Eq {
                    test
                } else {
                    mk(
                        ExprKind::Unary {
                            op: hir::UnOp::Not,
                            expr: Box::new(test),
                        },
                        Ty::Bool,
                        span,
                    )
                };
            }
        }
        let loose = op != op.strict();
        let op = op.strict();
        if op == ast::BinaryOp::In {
            let dict = self.check_expr(ctx, rhs, None);
            let key = if dict.ty.dict_value().is_some() {
                self.check_dict_key(ctx, lhs)
            } else {
                self.check_expr_coerce(ctx, lhs, Ty::Str)
            };
            if dict.ty == Ty::Error {
                return error_expr(span);
            }
            if dict.ty.dict_value().is_some() {
                return mk(
                    ExprKind::DictHas {
                        dict: Box::new(dict),
                        key: Box::new(key),
                    },
                    Ty::Bool,
                    span,
                );
            }
            // An `any` or `object` value: looked up by name at run time
            // (`unknown` is an error, as in tsc).
            if dict.ty == Ty::Any || dict.ty == Ty::AnyObject {
                let any_obj = self.coerce(dict, Ty::Unknown);
                return self.intrinsic(
                    tsl_hir::Intrinsic::AnyHas,
                    vec![any_obj, key],
                    Ty::Bool,
                    span,
                );
            }
            // A literal key on a statically known object or union of objects.
            if let ast::ExprKind::Str(k) = &lhs.kind {
                if dict.ty.is_union() {
                    let members = dict.ty.members();
                    let all_always = members
                        .iter()
                        .all(|&m| self.type_has_prop(m, k) == crate::narrow::PropPresence::Always);
                    let all_never = members
                        .iter()
                        .all(|&m| self.type_has_prop(m, k) == crate::narrow::PropPresence::Never);
                    if all_always || all_never {
                        return seq(
                            vec![hir::Stmt::Expr(dict)],
                            mk(
                                ExprKind::Const(hir::Const::Bool(all_always)),
                                Ty::Bool,
                                span,
                            ),
                            Ty::Bool,
                            span,
                        );
                    }
                    let any_obj = self.coerce(dict, Ty::Unknown);
                    return self.intrinsic(
                        tsl_hir::Intrinsic::AnyHas,
                        vec![any_obj, key],
                        Ty::Bool,
                        span,
                    );
                }
                // A property a class does not declare: a subclass or the
                // object's dynamic area may have it (design doc 11.17).
                if self.class_index(dict.ty).is_some()
                    && self.type_has_prop(dict.ty, k) != crate::narrow::PropPresence::Always
                {
                    self.perf(
                        codes::PERF_DYN_PROP,
                        format!(
                            "`{}` does not declare `{k}`; looked up by name at run time",
                            dict.ty.without_ext()
                        ),
                        span,
                        "declare the property in the class",
                    );
                    let any_obj = self.coerce(dict, Ty::Unknown);
                    return self.intrinsic(
                        tsl_hir::Intrinsic::AnyHas,
                        vec![any_obj, key],
                        Ty::Bool,
                        span,
                    );
                }
                if self.class_index(dict.ty).is_some() || self.members_of(dict.ty).is_some() {
                    let found =
                        self.type_has_prop(dict.ty, k) == crate::narrow::PropPresence::Always;
                    return seq(
                        vec![hir::Stmt::Expr(dict)],
                        mk(ExprKind::Const(hir::Const::Bool(found)), Ty::Bool, span),
                        Ty::Bool,
                        span,
                    );
                }
            }
            // A key computed at run time on an object with known fields:
            // compared with each field name.
            if !dict.ty.is_union() && key.ty == Ty::Str {
                if let Some(fields) = self.static_fields(dict.ty) {
                    let mut stmts = vec![hir::Stmt::Expr(dict)];
                    let k = self.bind_temp(ctx, key, &mut stmts);
                    let ex = |kind| ast::Expr { kind, span };
                    let test = fields
                        .into_iter()
                        .filter(|f| !is_hidden_field(f))
                        .map(|f| {
                            ex(ast::ExprKind::Binary {
                                op: ast::BinaryOp::Eq,
                                lhs: Box::new(k.clone()),
                                rhs: Box::new(ex(ast::ExprKind::Str(f))),
                            })
                        })
                        .reduce(|a, b| {
                            ex(ast::ExprKind::Logical {
                                op: ast::LogicalOp::Or,
                                lhs: Box::new(a),
                                rhs: Box::new(b),
                            })
                        })
                        .unwrap_or_else(|| ex(ast::ExprKind::Bool(false)));
                    let value = self.check_expr(ctx, &test, None);
                    return seq(stmts, value, Ty::Bool, span);
                }
            }
            self.error(
                codes::NOT_IMPLEMENTED,
                format!(
                    "`in` on `{}` is not implemented yet (only dictionaries)",
                    dict.ty
                ),
                rhs.span,
            );
            return error_expr(span);
        }
        // (The operands of `===` keep their literal types for the check
        // that they can be equal.)
        let keep = op.is_equality();
        let (mut l, mut r) = self.check_pair(ctx, lhs, rhs, expected, keep);
        if keep {
            self.no_overlap(op, l.ty, r.ty, span);
            l.ty = l.ty.widened();
            r.ty = r.ty.widened();
        } else {
            // (Values of literal types, `"a" | "b"` declared so, are of
            // their base: `label + tone` concatenates.)
            for x in [&mut l, &mut r] {
                if x.ty.is_literal() {
                    x.ty = x.ty.repr();
                }
            }
        }
        // Equality of two compile-time constant strings (also `typeof x ===
        // "number"` with `x` of a static type): decided now.
        if op.is_equality() {
            if let (Some(a), Some(b)) = (const_str(&l), const_str(&r)) {
                let result = (a == b) == (op == ast::BinaryOp::Eq);
                let mut stmts = side_effects(l);
                stmts.extend(side_effects(r));
                return seq_const(stmts, hir::Const::Bool(result), Ty::Bool, span);
            }
        }
        // An operand of type `never` (unreachable code, e.g. a value
        // narrowed away): any operator applies, as in TypeScript.
        if l.ty == Ty::Never || r.ty == Ty::Never {
            let (value, ty) = if op.is_comparison() || op.is_equality() {
                (hir::Const::Bool(false), Ty::Bool)
            } else if op == ast::BinaryOp::Add && (l.ty == Ty::Str || r.ty == Ty::Str) {
                (hir::Const::Str(String::new()), Ty::Str)
            } else {
                (hir::Const::F64(0.0), Ty::F64)
            };
            return seq(
                vec![hir::Stmt::Expr(l), hir::Stmt::Expr(r)],
                mk(ExprKind::Const(value), ty, span),
                ty,
                span,
            );
        }
        if loose && l.ty.is_nullable() && r.ty.is_nullable() {
            return self.loose_eq(ctx, l, r, op == ast::BinaryOp::Eq, span);
        }
        // Otherwise `==` is `===` (no conversions, design doc 3.4).
        let (l, r) = if l.ty == Ty::Str || r.ty == Ty::Str {
            (l, r)
        } else {
            match self.operator_binary(op, l, r, span) {
                Ok(e) => return e,
                Err(pair) => pair,
            }
        };
        if op == ast::BinaryOp::Add && (l.ty == Ty::Str || r.ty == Ty::Str) {
            let mut parts = Vec::new();
            for x in [l, r] {
                let x = self.stringify(ctx, x);
                match x.kind {
                    ExprKind::Concat(inner) => parts.extend(inner),
                    _ => parts.push(x),
                }
            }
            return mk(ExprKind::Concat(parts), Ty::Str, span);
        }
        if l.ty.is_dynamic() || r.ty.is_dynamic() {
            return self.dynamic_binary(op, l, r, span);
        }
        self.numeric_binary_hir(op, l, r, span)
    }

    /// A binary operator on checked operands of static types (after
    /// strings, `never` and dynamic operands are handled).
    fn numeric_binary_hir(
        &mut self,
        op: ast::BinaryOp,
        l: hir::Expr,
        r: hir::Expr,
        span: Span,
    ) -> hir::Expr {
        // (Each operand may be a string: TypeScript's comparable operands.)
        let both_strings = [l.ty, r.ty]
            .iter()
            .all(|t| t.members().iter().any(|m| m.widened() == Ty::Str));
        let (l, r, ty) = match self.unify(l, r) {
            Ok(v) => v,
            Err((a, b)) => {
                self.bad_operands(op, a, b, span);
                return error_expr(span);
            }
        };
        if ty == Ty::Error {
            return error_expr(span);
        }
        // (Interface values that may be strings compare those by content.)
        if matches!(op, ast::BinaryOp::Eq | ast::BinaryOp::Ne)
            && (ty.is_union() || self.holds_strings(ty))
        {
            return mk(
                ExprKind::ValueEq {
                    lhs: Box::new(l),
                    rhs: Box::new(r),
                    equal: op == ast::BinaryOp::Eq,
                },
                Ty::Bool,
                span,
            );
        }
        if op.is_comparison() {
            let ordered = !matches!(op, ast::BinaryOp::Eq | ast::BinaryOp::Ne);
            let ok = ty.is_numeric()
                || ty == Ty::Str
                || (!ordered && (ty == Ty::Bool || ty.is_reference()));
            // `number | string` operands (`a[key] < b[key]`, TypeScript
            // allows comparable types): ordered as JavaScript orders them,
            // strings by their code units when both are, else as numbers.
            if !ok
                && ordered
                && both_strings
                && ty.is_union()
                && ty
                    .members()
                    .iter()
                    .all(|m| matches!(m.widened(), Ty::Str | Ty::F64))
            {
                use crate::prelude::PreludeFn;
                let (l, r) = (self.coerce(l, Ty::Unknown), self.coerce(r, Ty::Unknown));
                let c = self.call_prelude_fn_hir(PreludeFn::AnyCompare, &[], vec![l, r], span);
                let zero = mk(ExprKind::Const(Const::F64(0.0)), Ty::F64, span);
                return self.numeric_binary_hir(op, c, zero, span);
            }
            if !ok {
                self.bad_operands(op, ty, ty, span);
                return error_expr(span);
            }
            let op = match op {
                ast::BinaryOp::Eq => CmpOp::Eq,
                ast::BinaryOp::Ne => CmpOp::Ne,
                ast::BinaryOp::Lt => CmpOp::Lt,
                ast::BinaryOp::Le => CmpOp::Le,
                ast::BinaryOp::Gt => CmpOp::Gt,
                _ => CmpOp::Ge,
            };
            return mk(
                ExprKind::Compare {
                    op,
                    lhs: Box::new(l),
                    rhs: Box::new(r),
                },
                Ty::Bool,
                span,
            );
        }
        let ok = if op.is_bitwise() {
            ty.is_integer() || ty == Ty::F64
        } else if op == ast::BinaryOp::Exp {
            ty.is_float()
        } else {
            ty.is_numeric()
        };
        if !ok {
            if op == ast::BinaryOp::Exp && ty.is_integer() {
                self.diags.push(
                    Diagnostic::error(
                        codes::BAD_OPERANDS,
                        format!("`**` is not defined for `{ty}`"),
                    )
                    .with_span(span)
                    .with_help("convert the operands to `number` with `f64(...)`"),
                );
            } else {
                self.bad_operands(op, ty, ty, span);
            }
            return error_expr(span);
        }
        let op = bin_op(op);
        mk(
            ExprKind::Binary {
                op,
                lhs: Box::new(l),
                rhs: Box::new(r),
            },
            ty,
            span,
        )
    }

    /// `l == r` (`l != r` when `!equal`) on values that may both be `null`
    /// or `undefined`: `(#a == null) ? (#b == null) : #a === #b`.
    fn loose_eq(
        &mut self,
        ctx: &mut FnCtx,
        l: hir::Expr,
        r: hir::Expr,
        equal: bool,
        span: Span,
    ) -> hir::Expr {
        let mut stmts = Vec::new();
        let a = self.temp(ctx, l, &mut stmts);
        let b = self.temp(ctx, r, &mut stmts);
        let a_nullish = self.null_compare(a.clone(), hir::TypeTest::Nullish, true, span);
        let b_nullish = self.null_compare(b.clone(), hir::TypeTest::Nullish, equal, span);
        let (a, b) = (self.coerce(a, Ty::Unknown), self.coerce(b, Ty::Unknown));
        let strict = mk(
            ExprKind::ValueEq {
                lhs: Box::new(a),
                rhs: Box::new(b),
                equal,
            },
            Ty::Bool,
            span,
        );
        let value = mk(
            ExprKind::Cond {
                cond: Box::new(a_nullish),
                then: Box::new(b_nullish),
                else_: Box::new(strict),
            },
            Ty::Bool,
            span,
        );
        seq(stmts, value, Ty::Bool, span)
    }

    /// A binary operator with an `any` operand (design doc 1.2.2, P2).
    fn dynamic_binary(
        &mut self,
        op: ast::BinaryOp,
        l: hir::Expr,
        r: hir::Expr,
        span: Span,
    ) -> hir::Expr {
        // `===` / `!==` compare `unknown` values by identity / value, as in
        // TypeScript.
        if (l.ty.is_dynamic() || r.ty.is_dynamic())
            && matches!(op, ast::BinaryOp::Eq | ast::BinaryOp::Ne)
        {
            let l = self.coerce(l, Ty::Unknown);
            let r = self.coerce(r, Ty::Unknown);
            return mk(
                ExprKind::ValueEq {
                    lhs: Box::new(l),
                    rhs: Box::new(r),
                    equal: op == ast::BinaryOp::Eq,
                },
                Ty::Bool,
                span,
            );
        }
        if l.ty == Ty::Any || r.ty == Ty::Any {
            return self.any_binary(op, l, r, span);
        }
        if l.ty.is_dynamic() || r.ty.is_dynamic() {
            let u = if l.ty.is_dynamic() { &l } else { &r };
            self.diags.push(
                Diagnostic::error(
                    codes::BAD_OPERANDS,
                    format!("operator `{}` cannot be applied to `unknown`", op.as_str()),
                )
                .with_span(u.span)
                .with_help("narrow the value first, e.g. with `typeof`"),
            );
            return error_expr(span);
        }
        unreachable!("dynamic_binary without an `unknown` operand")
    }

    /// A binary operator with an `any` operand (design doc 11.17, P2006):
    /// `+` by the operands' kinds at run time, comparisons as JavaScript
    /// orders values, other arithmetic on the operands as numbers.
    fn any_binary(
        &mut self,
        op: ast::BinaryOp,
        l: hir::Expr,
        r: hir::Expr,
        span: Span,
    ) -> hir::Expr {
        use ast::BinaryOp as B;

        use crate::prelude::PreludeFn;
        self.perf(
            codes::PERF_ANY_OP,
            format!("operator `{}` on an `any` value at run time", op.as_str()),
            span,
            "give the value a type",
        );
        let any = |c: &mut Self, x: hir::Expr| c.coerce(x, Ty::Unknown);
        match op {
            B::Add => {
                let (l, r) = (any(self, l), any(self, r));
                let v = self.call_prelude_fn_hir(PreludeFn::AnyAdd, &[], vec![l, r], span);
                let mut v = v;
                v.ty = Ty::Any;
                v
            }
            B::Lt | B::Gt | B::Le | B::Ge => {
                let (l, r) = (any(self, l), any(self, r));
                let c = self.call_prelude_fn_hir(PreludeFn::AnyCompare, &[], vec![l, r], span);
                let zero = mk(ExprKind::Const(Const::F64(0.0)), Ty::F64, span);
                self.numeric_binary_hir(op, c, zero, span)
            }
            _ => {
                let num = |c: &mut Self, x: hir::Expr| {
                    if x.ty.is_dynamic() {
                        c.call_prelude_fn_hir(PreludeFn::ToNumber, &[], vec![x], span)
                    } else {
                        x
                    }
                };
                let (l, r) = (num(self, l), num(self, r));
                self.numeric_binary_hir(op, l, r, span)
            }
        }
    }

    pub(crate) fn bad_operands(&mut self, op: ast::BinaryOp, a: Ty, b: Ty, span: Span) {
        let mut d = Diagnostic::error(
            codes::BAD_OPERANDS,
            format!(
                "operator `{}` cannot be applied to `{a}` and `{b}`",
                op.as_str()
            ),
        )
        .with_span(span);
        if a.is_numeric() && b.is_numeric() {
            d = d.with_help(
                "the operands have different numeric types; convert one explicitly, e.g. with \
                 `f64(...)` or `i32(...)`",
            );
        }
        self.diags.push(d);
    }

    /// `String(e)` in concatenation and template strings.
    pub(crate) fn stringify(&mut self, ctx: &mut FnCtx, e: hir::Expr) -> hir::Expr {
        if self.is_bigint(e.ty) {
            let span = e.span;
            let undef = mk(
                ExprKind::Const(hir::Const::Undefined),
                Ty::union([Ty::F64, Ty::Undefined]),
                span,
            );
            return self.bigint_call("toString", vec![e, undef], span);
        }
        // An instance of a class with `toString()` (or `[Symbol.toStringTag]`):
        if let Some(c) = self.class_index(e.ty) {
            if self.classes[c].method("toString").is_some() {
                let span = e.span;
                let name = ast::Ident {
                    name: "toString".into(),
                    span,
                };
                let call = self.instance_call(ctx, e, c, &name, &[], span);
                if call.ty == Ty::Str || call.ty == Ty::Error {
                    return call;
                }
                self.error(
                    codes::TYPE_MISMATCH,
                    format!("`toString()` returns `{}`, not `string`", call.ty),
                    span,
                );
                return error_expr(span);
            }
            if self.classes[c].field("@@toStringTag").is_some()
                || self.classes[c].method(&getter("@@toStringTag")).is_some()
            {
                let span = e.span;
                let prop = ast::Ident {
                    name: "@@toStringTag".into(),
                    span,
                };
                let tag = self.field_read(ctx, e, c, &prop, span);
                let tag_str = self.stringify(ctx, tag);
                let prefix = mk(
                    ExprKind::Const(Const::Str("[object ".into())),
                    Ty::Str,
                    span,
                );
                let suffix = mk(ExprKind::Const(Const::Str("]".into())), Ty::Str, span);
                return mk(
                    ExprKind::Concat(vec![prefix, tag_str, suffix]),
                    Ty::Str,
                    span,
                );
            }
        }
        // A tuple: its elements joined with `,` (`null` / `undefined` as
        // empty strings), as for arrays.
        if let Some(elems) = crate::typeops::tuple_elems(e.ty) {
            let span = e.span;
            let mut stmts = Vec::new();
            let t = self.bind_temp(ctx, e, &mut stmts);
            let ex = |kind| ast::Expr { kind, span };
            let mut out: Option<hir::Expr> = None;
            for (i, ty) in elems.iter().enumerate() {
                let mut item = ex(ast::ExprKind::Index {
                    object: Box::new(t.clone()),
                    index: Box::new(crate::destructure::number(i, span)),
                    optional: false,
                });
                if ty.is_nullable() {
                    item = ex(ast::ExprKind::Logical {
                        op: ast::LogicalOp::Coalesce,
                        lhs: Box::new(item),
                        rhs: Box::new(ex(ast::ExprKind::Str(String::new()))),
                    });
                }
                let x = self.check_expr(ctx, &item, None);
                let x = self.stringify(ctx, x);
                out = Some(match out {
                    None => x,
                    Some(acc) => {
                        let comma = mk(ExprKind::Const(Const::Str(",".into())), Ty::Str, span);
                        mk(ExprKind::Concat(vec![acc, comma, x]), Ty::Str, span)
                    }
                });
            }
            let value = out
                .unwrap_or_else(|| mk(ExprKind::Const(Const::Str(String::new())), Ty::Str, span));
            return seq(stmts, value, Ty::Str, span);
        }
        // An array: its prototype's `toString()` (the elements' strings,
        // each converted by its static type, joined with `,`).
        let e = if e.ty.elem().is_some() && !e.ty.is_union() {
            let span = e.span;
            let name = ast::Ident {
                name: "toString".into(),
                span,
            };
            match self.proto_call(ctx, e, &name, &[], &[], span) {
                Ok(call) => return call,
                Err(e) => e,
            }
        } else {
            e
        };
        // Arrays (their elements joined with `,`) and other objects
        // (`[object Object]`): formatted at run time as union values.
        if e.ty.elem().is_some()
            || crate::typeops::tuple_elems(e.ty).is_some()
            || (e.ty.is_reference()
                && e.ty.signature().is_none()
                && e.ty != Ty::Str
                && !e.ty.is_dynamic()
                && !e.ty.is_union()
                && !e.ty.is_nullish()
                && e.ty != Ty::Unknown)
        {
            let span = e.span;
            let t = e.ty;
            let u = self.coerce(e, Ty::union([t, Ty::Undefined]));
            return mk(ExprKind::Convert(Box::new(u)), Ty::Str, span);
        }
        // A value of any type: its `toString()` if it is an object with one
        // (tested at run time through the interface `{ toString(): string }`),
        // otherwise formatted as a union value.
        if e.ty == Ty::Unknown || e.ty == Ty::AnyObject || e.ty.is_dynamic() {
            return self.dynamic_to_string(ctx, e);
        }
        match e.ty {
            Ty::Str | Ty::Error | Ty::Never => e,
            t if t.is_numeric()
                || t == Ty::Bool
                || t.is_union()
                || t.is_nullish()
                || t.is_dynamic() =>
            {
                let span = e.span;
                mk(ExprKind::Convert(Box::new(e)), Ty::Str, span)
            }
            t => {
                self.error(
                    codes::TYPE_MISMATCH,
                    format!("a value of type `{t}` cannot be converted to a string"),
                    e.span,
                );
                error_expr(e.span)
            }
        }
    }

    /// `String(e)` of a value of type `unknown` / `object` / `any`: calls
    /// its `toString()` when it has an itable for `{ toString(): string }`
    /// (class instances with such a method), otherwise formats it as a
    /// union value.
    fn dynamic_to_string(&mut self, ctx: &mut FnCtx, e: hir::Expr) -> hir::Expr {
        let span = e.span;
        let sig = ast::MemberSig::Method {
            name: ast::Ident {
                name: "toString".into(),
                span,
            },
            type_params: Vec::new(),
            params: Vec::new(),
            ret: ast::TypeExpr::Named(ast::Ident {
                name: "string".into(),
                span,
            }),
        };
        let iface = self.object_type(&[sig], span);
        let id = self.iface_id(iface);
        let mut stmts = Vec::new();
        let t = self.bind_temp(ctx, e, &mut stmts);
        let v = self.check_expr(ctx, &t, None);
        let test = mk(
            ExprKind::TypeTest {
                expr: Box::new(v.clone()),
                test: hir::TypeTest::Iface(id),
            },
            Ty::Bool,
            span,
        );
        let mut recv = v.clone();
        recv.ty = iface;
        let call = mk(
            ExprKind::CallIface {
                iface: id,
                method: 0,
                args: vec![recv],
            },
            Ty::Str,
            span,
        );
        let other = mk(ExprKind::Convert(Box::new(v)), Ty::Str, span);
        let value = mk(
            ExprKind::Cond {
                cond: Box::new(test),
                then: Box::new(call),
                else_: Box::new(other),
            },
            Ty::Str,
            span,
        );
        seq(stmts, value, Ty::Str, span)
    }

    /// Checks a template literal: the concatenation of its parts.
    pub(super) fn check_template(
        &mut self,
        ctx: &mut FnCtx,
        quasis: &[String],
        exprs: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let mut parts = Vec::new();
        // In the context of a literal type, the strings it can be when its
        // values are of literal types (`` `h${level}` `` of `"h1" | "h2"`
        // for `level: 1 | 2`), as TypeScript's template literal types.
        let mut values = wants_literal(expected).then(|| vec![String::new()]);
        for (i, q) in quasis.iter().enumerate() {
            if !q.is_empty() {
                parts.push(mk(ExprKind::Const(Const::Str(q.clone())), Ty::Str, span));
            }
            if let Some(vs) = &mut values {
                vs.iter_mut().for_each(|v| v.push_str(q));
            }
            if let Some(x) = exprs.get(i) {
                let x = self.check_expr(ctx, x, None);
                values = values.and_then(|vs| {
                    let texts = literal_texts(x.ty)?;
                    (vs.len() * texts.len() <= 64).then(|| {
                        vs.iter()
                            .flat_map(|v| texts.iter().map(move |t| format!("{v}{t}")))
                            .collect()
                    })
                });
                parts.push(self.stringify(ctx, x));
            }
        }
        let ty = match values {
            Some(vs) => Ty::literal(Ty::Str, vs.into_iter().map(hir::Lit::Str).collect()),
            None => Ty::Str,
        };
        mk(ExprKind::Concat(parts), ty, span)
    }
}
