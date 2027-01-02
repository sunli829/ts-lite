//! Conditions, unary and binary operators, and texts.

use super::{coerce::literal_texts, numeric_literal, wants_literal};
use crate::{
    diagnostics::{codes, names::MemberName as _, Diagnostic, Span},
    hir,
    hir::{BinOp, CmpOp, Const, ExprKind, Ty, UnOp},
    syntax::ast,
    types::{
        hir_build::{error_expr, mk, seq, used},
        narrow::nullish_literal,
        prelude::PreludeFn,
        Checker, FnCtx,
    },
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

/// `cond ? then : else_`, of one type.
fn when(cond: hir::Expr, then: hir::Expr, else_: hir::Expr, span: Span) -> hir::Expr {
    let ty = then.ty;
    let kind = ExprKind::Cond {
        cond: Box::new(cond),
        then: Box::new(then),
        else_: Box::new(else_),
    };
    mk(kind, ty, span)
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
        ctx.join(saved);
        logical_bool(and, lhs, rhs, span)
    }

    /// `a && b` / `a || b` as a value: one of the operands, as in
    /// JavaScript (`name || "anon"`). Boolean operands keep the boolean
    /// form; otherwise `(#t = a, truthy(#t) ? .. : ..)`, typed as the union
    /// of the right operand and the part of the left one that can be the
    /// result (its falsy members for `&&`, its truthy ones for `||`).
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
        let (taken, skipped) = if and { (t, f) } else { (f, t) };
        self.apply_facts(ctx, &taken);
        let before = ctx.narrow.clone();
        // (Not for the object of `x && { … }`: it is one of its own.)
        let own = and
            && matches!(
                r.kind,
                ast::ExprKind::Object(..) | ast::ExprKind::ObjectComputed(..)
            );
        let hint = expected.or_else(|| {
            let left = lhs.ty.non_null();
            if !and && crate::types::narrow::empty_beside_tuple(r, left) {
                return Some(Ty::array(Ty::Never));
            }
            (left.is_value() && !own).then_some(left)
        });
        let rhs = self.check_expr(ctx, r, hint);
        self.after_operand(ctx, saved, &before, skipped, rhs.ty);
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
            truthy_part(lhs.ty)
        };
        if !and && self.falsy_part(lhs.ty) == Ty::Never {
            // `obj || x` with a non-null object: `obj`, unless it is absent
            // after all (`({} as T).a || []`, `items[0] || other`).
            if !lhs.ty.is_reference() {
                return lhs;
            }
            return self.or_when_absent(ctx, lhs, rhs, expected, span);
        }
        let mut stmts = Vec::new();
        let tmp = self.temp(ctx, lhs, &mut stmts);
        if kept == Ty::Never {
            // `obj && x` with a non-null object (or `null || x`): `x`,
            // nothing when the object is absent after all.
            let ty = rhs.ty;
            if !and || !tmp.ty.is_reference() {
                return seq(stmts, rhs, ty, span);
            }
            // Only absence can short-circuit an object. Test it directly:
            // the branch also proves the reference safe to read on the RHS.
            // Preserve the missing value even in a number or boolean slot.
            if ty.holds_missing() {
                let none = self.missing_value(ty, span);
                let value = if tmp.ty.is_union() || tmp.ty.widened() == Ty::Str {
                    when(self.truthy(tmp), rhs, none, span)
                } else {
                    let missing = self.null_compare(tmp, hir::TypeTest::Nullish, true, span);
                    when(missing, none, rhs, span)
                };
                return seq(stmts, value, ty, span);
            }
            // Integer extensions and f32 need a union to hold undefined.
            let test = self.truthy(tmp);
            let or_none = Ty::union([ty, Ty::Undefined]);
            let taken = expected
                .is_some_and(|t| t == Ty::Void || self.can_coerce_to(Ty::Undefined, t))
                && self.can_coerce_to(ty, or_none);
            let value = if taken {
                let none = mk(ExprKind::Const(Const::Undefined), Ty::Undefined, span);
                when(
                    test,
                    self.coerce(rhs, or_none),
                    self.coerce(none, or_none),
                    span,
                )
            } else {
                let none = mk(ExprKind::Const(Const::Undefined), Ty::Undefined, span);
                let message = format!("`&&` gives `undefined` where a `{ty}` is expected");
                let fail = self.fail_as(ctx, none, ty, &message, span);
                when(test, rhs, fail, span)
            };
            let ty = value.ty;
            return seq(stmts, value, ty, span);
        }
        let test = self.truthy(tmp.clone());
        let left = self.narrow_expr(tmp, kept);
        // (The falsy values of the left operand stay those, `false | string`
        // for `b && s`: they are no fresh literals, which would widen.)
        let falsy = (and && wants_literal(Some(kept)))
            .then(|| Ty::union([kept, rhs.ty]))
            .filter(|u| !u.is_dynamic() && rhs.ty.is_value());
        let joined = falsy.and_then(|u| {
            let a = self.coerce_to_union(left.clone(), u).ok()?;
            let b = self.coerce_to_union(rhs.clone(), u).ok()?;
            Some((a, b, u))
        });
        let (a, b, ty) = match joined.or_else(|| self.unify_branches(left, rhs, span)) {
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

    /// `lhs || rhs` where `lhs` is an object by its type, but may be absent
    /// after all (read from a missing element). Its type is that of `lhs`,
    /// as in TypeScript, or the union of both where that is expected.
    fn or_when_absent(
        &mut self,
        ctx: &mut FnCtx,
        lhs: hir::Expr,
        rhs: hir::Expr,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let ty = lhs.ty;
        let mut stmts = Vec::new();
        let tmp = self.temp(ctx, lhs, &mut stmts);
        let test = self.truthy(tmp.clone());
        let fits = |c: &mut Self, e: &hir::Expr| {
            let (e, diags) = c.speculate(|c| c.coerce(e.clone(), ty));
            (!diags.has_errors() && e.ty == ty).then_some(e)
        };
        if let Some(other) = fits(self, &rhs) {
            return seq(stmts, when(test, tmp, other, span), ty, span);
        }
        // (`items[0] || find()` with a `T | null`: `null` is as absent as the
        // element was.)
        let mut more = Vec::new();
        let other = self.temp(ctx, rhs, &mut more);
        let some = other.ty.non_null();
        if some != other.ty && some != Ty::Never && self.falsy_part(some) == Ty::Never {
            let narrowed = self.narrow_expr(other.clone(), some);
            if let Some(found) = fits(self, &narrowed) {
                let there = self.truthy(other.clone());
                let none = seq(Vec::new(), other, ty, span);
                let value = seq(more, when(there, found, none, span), ty, span);
                return seq(stmts, when(test, tmp, value, span), ty, span);
            }
        }
        let union = Ty::union([ty, other.ty]);
        // (`pair || []` of a tuple: a `never[]` beside it, as for `??`.)
        let empty = expected.is_none() && ty.is_tuple() && other.ty == Ty::array(Ty::Never);
        let value = if empty || expected.is_some_and(|t| self.can_coerce_to(union, t)) {
            let other = self.coerce(other, union);
            let value = seq(more, other, union, span);
            when(test, self.coerce(tmp, union), value, span)
        } else {
            let message = format!("`||` gives a `{}` where a `{ty}` is expected", other.ty);
            let fail = self.fail_as(ctx, other, ty, &message, span);
            when(test, tmp, seq(more, fail, ty, span), span)
        };
        let ty = value.ty;
        seq(stmts, value, ty, span)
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
                    .filter(crate::types::narrow::lit_falsy)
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
        self.as_it_is(used(e), &mut |c, e| c.truth_of(e))
    }

    fn truth_of(&mut self, e: hir::Expr) -> hir::Expr {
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
            t if self.is_bigint(t) => self.bigint_truth(e),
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
        let cond = self.converting(false, |this| this.check_cond(ctx, c));
        let saved = ctx.narrow.clone();
        let tuple = self.tuple_ret_hint.filter(|h| h.span == span);
        // An empty array in one branch (`wide ? xs.map(f) : []`): an array
        // of the other branch's type, as TypeScript's `never[]` joins it.
        let empty =
            |x: &ast::Expr| matches!(&x.kind, ast::ExprKind::Array(items) if items.is_empty());
        let then_expected = if expected.is_none() && empty(then) && !empty(else_) {
            self.apply_facts(ctx, &f);
            let (other, _) = self.speculate(|c| c.check_tuple_result(ctx, else_, None, tuple));
            ctx.narrow = saved.clone();
            // (Of a tuple, `["quote"] as const`, the array of its elements.)
            Some(other.ty.tuple_array().unwrap_or(other.ty)).filter(|t| t.elem().is_some())
        } else {
            expected
        };
        self.apply_facts(ctx, &t);
        self.keep_literals = keep;
        let (then_ast, else_ast) = (then, else_);
        let then = self.check_tuple_result(ctx, then, then_expected, tuple);
        let then_state = std::mem::replace(&mut ctx.narrow, saved.clone());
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
        let else_ = self.check_tuple_result(ctx, else_, hint, tuple);
        // (The tuple of the other branch as the array the empty one is.)
        let (then, else_) = match (then.ty.tuple_array(), else_.ty.tuple_array()) {
            (Some(a), None) if empty(else_ast) && else_.ty == a => (self.coerce(then, a), else_),
            (None, Some(b)) if empty(then_ast) && then.ty == b => (then, self.coerce(else_, b)),
            _ => (then, else_),
        };
        // (A `void` branch beside a value: `undefined`.)
        let (then, else_) = match (then.ty, else_.ty) {
            (Ty::Void, t) if t.is_value() && expected != Some(Ty::Void) => {
                (self.storable(then), else_)
            }
            (t, Ty::Void) if t.is_value() && expected != Some(Ty::Void) => {
                (then, self.storable(else_))
            }
            _ => (then, else_),
        };
        // (`c ? record : {}`: the empty one is such a record, as TypeScript's
        // subtype reduction reads them.)
        let none = |x: &ast::Expr| matches!(&x.kind, ast::ExprKind::Object(p) if p.is_empty());
        let (then, else_) = match (then.ty.dict_value(), else_.ty.dict_value()) {
            (Some(_), None) if none(else_ast) => {
                let dict = then.ty;
                (then, self.check_expr_coerce(ctx, else_ast, dict))
            }
            (None, Some(_)) if none(then_ast) => {
                let dict = else_.ty;
                (self.check_expr_coerce(ctx, then_ast, dict), else_)
            }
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
            let then_state = std::mem::replace(&mut ctx.narrow, saved);
            self.apply_facts(ctx, &f);
            let b = self.check_expr_coerce(ctx, else_ast, n);
            ctx.join(then_state);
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
        ctx.join(then_state);
        // (An object beside `{}`, `c ? options : {}`: likewise, its
        // properties optional.)
        let nothing =
            |x: &ast::Expr| matches!(&x.kind, ast::ExprKind::Object(props) if props.is_empty());
        if expected.is_none() && nothing(then_ast) != nothing(else_ast) {
            if let Some(n) = crate::types::typeops::normalized_objects(at, bt) {
                let (a, b) = (self.coerce(then, n), self.coerce(else_, n));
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
        }
        // An object literal beside an object of a type with more properties
        // that may be missing (`c ? { nodes } : full`): made as one of that
        // type, so that they can be read of either.
        if expected.is_none() {
            let (a, b) = (is_object_literal(then_ast), is_object_literal(else_ast));
            let (literal, facts, other) = match (a, b) {
                (true, false) => (then_ast, &t, bt),
                (false, true) => (else_ast, &f, at),
                _ => (then_ast, &t, Ty::Error),
            };
            if let Some(made) = self.literal_as(ctx, literal, facts, if a { at } else { bt }, other)
            {
                let (x, y) = if a { (made, else_) } else { (then, made) };
                return mk(
                    ExprKind::Cond {
                        cond: Box::new(cond),
                        then: Box::new(x),
                        else_: Box::new(y),
                    },
                    other,
                    span,
                );
            }
        }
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
            let (Some((_, ar)), Some((_, br))) = (at.signature(), bt.signature()) else {
                return None;
            };
            // (One of type `() => void` has no result: `c ? () => 1 : () =>
            // {}` stays either.)
            if at == bt || (ar == Ty::Void) != (br == Ty::Void) {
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

    /// Object literal `literal`, of type `own` by itself, made as a value of
    /// object type `other`, which has more properties than it, all of them
    /// optional. `facts` hold where it is evaluated.
    fn literal_as(
        &mut self,
        ctx: &mut FnCtx,
        literal: &ast::Expr,
        facts: &crate::types::narrow::Facts,
        own: Ty,
        other: Ty,
    ) -> Option<hir::Expr> {
        if own == other || !other.is_structural() || other.is_union() {
            return None;
        }
        let (have, want) = (self.members_of(own)?, self.members_of(other)?);
        if want.fields.len() <= have.fields.len() {
            return None;
        }
        let saved = ctx.narrow.clone();
        self.apply_facts(ctx, facts);
        let (e, d) = self.speculate(|c| c.check_expr_coerce(ctx, literal, other));
        ctx.narrow = saved;
        (!d.has_errors() && e.ty == other).then(|| {
            self.diags.extend(d);
            e
        })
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
                    .all(|(k, v)| k.name != "..." && crate::types::defaults::simple_operand(v)),
                ast::ExprKind::Cond { cond, then, else_ } => {
                    crate::types::defaults::simple_operand(cond) && simple(then) && simple(else_)
                }
                _ => false,
            }
        }
        if !simple(a) || !simple(b) {
            return None;
        }
        let n = crate::types::typeops::normalized_objects(at, bt)?;
        // (Not for the same properties of other types.)
        let names = |t: Ty| {
            let mut v: Vec<String> = match t.kind() {
                crate::hir::TyKind::Object(f, _) => f.iter().map(|x| x.0.clone()).collect(),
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
                if let Some(tag) = self.builtin_tag(ctx, expr) {
                    return mk(ExprKind::Const(Const::Str(tag.into())), Ty::Str, span);
                }
                if let ast::ExprKind::Member {
                    object, property, ..
                } = &expr.kind
                {
                    if self.is_object_method(ctx, object, &property.name) {
                        let tag = Const::Str("function".into());
                        return mk(ExprKind::Const(tag), Ty::Str, span);
                    }
                }
                if let Some(tag) = self.typeof_any_member(ctx, expr, span) {
                    return tag;
                }
                let x = self.check_maybe_missing(ctx, expr, None);
                self.type_of(x, span)
            }
            ast::UnaryOp::Delete => {
                if let ast::ExprKind::Chain(link) = &expr.kind {
                    return self.delete_optional(ctx, link, span);
                }
                if let Some(of_global) = self.strip_global_this(ctx, expr, true) {
                    return self.unary(ctx, op, &of_global, expected, span);
                }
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
                        let value = dict.ty.dict_value().unwrap_or(Ty::Any);
                        let by_name = self.entry_fn(PreludeFn::EntryDelete, value, span);
                        return mk(
                            ExprKind::DictDelete {
                                dict: Box::new(dict),
                                key: Box::new(key),
                                by_name,
                            },
                            Ty::Bool,
                            span,
                        );
                    }
                }
                // Of an `any` value: at run time.
                if let Some((object, index, property)) = dict_target {
                    let of = self.object_ty(ctx, object);
                    // (An element of an array is `undefined` then.)
                    let element = index.is_some() && of.is_some_and(|t| t.elem().is_some());
                    if of == Some(Ty::Any) || element {
                        let obj = self.check_expr(ctx, object, None);
                        self.forget_target(ctx, expr);
                        let key = match (index, property) {
                            (Some(i), _) => {
                                let key = self.check_expr(ctx, i, None);
                                let key = self.runtime_key(key);
                                self.stringify(ctx, key)
                            }
                            (_, Some(p)) => Self::str_const(&p.name, p.span),
                            _ => unreachable!(),
                        };
                        return self.intrinsic(
                            hir::Intrinsic::AnyDelete,
                            vec![obj, key],
                            Ty::Bool,
                            span,
                        );
                    }
                }
                // (`delete o["p"]` is `delete o.p`.)
                let mut named = expr.clone();
                if let ast::ExprKind::Index { object, index, .. } = &expr.kind {
                    if let Some(name) = self.static_prop_key(ctx, index) {
                        named.kind = ast::ExprKind::Member {
                            object: object.clone(),
                            property: ast::Ident {
                                name,
                                span: index.span,
                            },
                            optional: false,
                        };
                    }
                }
                let deleted = (self.index_delete(ctx, &named, span))
                    .or_else(|| self.delete_property(ctx, &named, span))
                    .or_else(|| self.keyed_delete(ctx, expr, span));
                if let Some(e) = deleted {
                    return e;
                }
                self.diags.push(
                    Diagnostic::error(
                        codes::NOT_IMPLEMENTED,
                        "`delete` is only supported on dictionary entries and optional properties",
                    )
                    .with_span(span),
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
                    // (As `Number(x)`.)
                    t if t.is_reference() && !self.is_bigint(t) => {
                        let to = crate::types::prelude::PreludeFn::ToNumber;
                        let x = self.coerce(x, Ty::Unknown);
                        self.call_prelude_fn_hir(to, &[], vec![x], span)
                    }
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
                // (A number or a `bigint`: of what it is.)
                if x.ty.members().iter().any(|m| self.is_bigint(*m)) && x.ty.is_union() {
                    return self.unary_bigint_or_number(ctx, op, x, span);
                }
                // (Of another type: of the number it converts to, `+x`.)
                if !ok && !self.is_bigint(x.ty) && !x.ty.is_numeric() {
                    let kind = ast::ExprKind::Unary {
                        op: ast::UnaryOp::Plus,
                        expr: Box::new(expr.clone()),
                    };
                    let number = ast::Expr { kind, span };
                    return self.unary(ctx, op, &number, expected, span);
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

    /// `-x` or `~x` of a union with `bigint`: `typeof x === "bigint" ? -x :
    /// -x`, each branch of its type.
    fn unary_bigint_or_number(
        &mut self,
        ctx: &mut FnCtx,
        op: ast::UnaryOp,
        x: hir::Expr,
        span: Span,
    ) -> hir::Expr {
        let e = |kind| ast::Expr { kind, span };
        let mut stmts = Vec::new();
        let x = self.bind_temp(ctx, x, &mut stmts);
        let of = |op| {
            let expr = Box::new(x.clone());
            Box::new(e(ast::ExprKind::Unary { op, expr }))
        };
        let is_bigint = ast::ExprKind::Binary {
            op: ast::BinaryOp::Eq,
            lhs: of(ast::UnaryOp::TypeOf),
            rhs: Box::new(e(ast::ExprKind::Str("bigint".into()))),
        };
        let value = e(ast::ExprKind::Cond {
            cond: Box::new(e(is_bigint)),
            then: of(op),
            else_: of(op),
        });
        let value = self.check_expr(ctx, &value, None);
        let ty = value.ty;
        seq(stmts, value, ty, span)
    }

    /// `delete o?.x`: `true` when `o` is `null` or `undefined`.
    fn delete_optional(&mut self, ctx: &mut FnCtx, link: &ast::Expr, span: Span) -> hir::Expr {
        let e = |kind| ast::Expr { kind, span };
        let mut target = link.clone();
        let object = match &mut target.kind {
            ast::ExprKind::Member {
                object, optional, ..
            }
            | ast::ExprKind::Index {
                object, optional, ..
            } => {
                // (`a?.b.c`: the chain is its object.)
                if !std::mem::take(optional) {
                    let chain = std::mem::replace(&mut object.kind, ast::ExprKind::Null);
                    object.kind = ast::ExprKind::Chain(Box::new(e(chain)));
                }
                object
            }
            _ => return self.unary(ctx, ast::UnaryOp::Delete, link, None, span),
        };
        let mut stmts = Vec::new();
        if !matches!(object.kind, ast::ExprKind::Ident(_)) {
            let value = self.check_expr(ctx, object, None);
            **object = self.bind_temp(ctx, value, &mut stmts);
        }
        let kind = ast::ExprKind::Cond {
            cond: Box::new(e(ast::ExprKind::Binary {
                op: ast::BinaryOp::LooseEq,
                lhs: object.clone(),
                rhs: Box::new(e(ast::ExprKind::Null)),
            })),
            then: Box::new(e(ast::ExprKind::Bool(true))),
            else_: Box::new(e(ast::ExprKind::Unary {
                op: ast::UnaryOp::Delete,
                expr: Box::new(target),
            })),
        };
        let value = self.check_expr(ctx, &e(kind), None);
        let ty = value.ty;
        seq(stmts, value, ty, span)
    }

    /// Whether `object` has property `key`, looked up at run time.
    fn has_property(&mut self, object: hir::Expr, key: hir::Expr, span: Span) -> hir::Expr {
        let args = vec![self.coerce(object, Ty::Unknown), key];
        self.intrinsic(hir::Intrinsic::AnyHas, args, Ty::Bool, span)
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
        // (A variable narrowed to no type has a value all the same when it is
        // not what its type says: as another type's, see `coerce`.)
        let is_value = |x: &hir::Expr| matches!(x.kind, ExprKind::Impossible(_));
        if a.ty == Ty::Never {
            let t = b.ty;
            let a = if is_value(&a) { self.coerce(a, t) } else { a };
            return Ok((a, b, t));
        }
        if b.ty == Ty::Never {
            let t = a.ty;
            let b = if is_value(&b) { self.coerce(b, t) } else { b };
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
        if let Some(of) = self.builtin_tag(ctx, x) {
            return mk(ExprKind::Const(Const::Bool(of == tag)), Ty::Bool, span);
        }
        if let Some(tag_of) = self.typeof_any_member(ctx, x, span) {
            let lit = mk(ExprKind::Const(Const::Str(tag.into())), Ty::Str, span);
            let compare = ExprKind::Compare {
                op: hir::CmpOp::Eq,
                lhs: Box::new(tag_of),
                rhs: Box::new(lit),
            };
            return mk(compare, Ty::Bool, span);
        }
        let x = self.check_expr(ctx, x, None);
        self.as_it_is(x, &mut |c, x| c.typeof_is(x, tag, span))
    }

    /// `typeof x === tag`.
    fn typeof_is(&mut self, x: hir::Expr, tag: &str, span: Span) -> hir::Expr {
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

    /// `typeof x.m` with an `any` `x`, whose method `m` reads `undefined`
    /// (it is called on `x`, but no value of its own).
    fn typeof_any_member(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        span: Span,
    ) -> Option<hir::Expr> {
        // (`x?.m`: a chain of one link; of more, its links before `m` are a
        // chain of their own.)
        let link = match &e.kind {
            ast::ExprKind::Chain(link) => link,
            _ => e,
        };
        let ast::ExprKind::Member {
            object,
            property,
            optional,
        } = &link.kind
        else {
            return None;
        };
        if matches!(property.name.as_str(), "constructor" | "prototype") {
            return None;
        }
        if let Some(method) = self.prototype_method(ctx, object, property, span) {
            return Some(self.type_of(method, span));
        }
        let chained = !std::ptr::eq(link, e) && !matches!(object.kind, ast::ExprKind::Ident(_));
        let object = &ast::Expr {
            kind: if chained {
                ast::ExprKind::Chain(object.clone())
            } else {
                object.kind.clone()
            },
            span: object.span,
        };
        if self.is_global_this(ctx, object) {
            return None;
        }
        let (o, _) = self.speculate(|c| c.check_expr(ctx, object, None));
        if !o.ty.is_dynamic() {
            return None;
        }
        // (The method is one the program may call then.)
        self.any_called.insert(property.name.clone());
        let o = self.check_expr(ctx, object, None);
        let name = ExprKind::Const(Const::Str(property.name.clone()));
        let args = vec![
            o,
            mk(name, Ty::Str, span),
            mk(
                ExprKind::Const(Const::Bool(*optional || chained)),
                Ty::Bool,
                span,
            ),
        ];
        Some(self.call_prelude_fn_hir(PreludeFn::TypeofMember, &[], args, span))
    }

    /// The namespace `e` names, if it is one's name.
    fn namespace_named(&mut self, ctx: &mut FnCtx, e: &ast::Expr) -> Option<usize> {
        let ast::ExprKind::Ident(id) = &e.kind else {
            return None;
        };
        match self.resolve_name(ctx, &id.name) {
            Some(crate::types::Binding::Namespace(i)) => Some(i),
            _ => None,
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
            if let Some(equal) = self.constructor_equality(ctx, lhs, rhs, span) {
                return match op.strict() {
                    ast::BinaryOp::Eq => equal,
                    _ => mk(
                        ExprKind::Unary {
                            op: hir::UnOp::Not,
                            expr: Box::new(equal),
                        },
                        Ty::Bool,
                        span,
                    ),
                };
            }
            // (`f === String`: as the object it is where `f` is of any type.)
            for (function, other, left) in [(lhs, rhs, true), (rhs, lhs, false)] {
                let ast::ExprKind::Ident(id) = &function.kind else {
                    continue;
                };
                if self.function_namespace(ctx, &id.name).is_none()
                    || !self
                        .speculate(|c| c.check_expr(ctx, other, None).ty)
                        .0
                        .is_dynamic()
                {
                    continue;
                }
                let any = ast::Expr {
                    kind: ast::ExprKind::As {
                        expr: Box::new(function.clone()),
                        ty: ast::TypeExpr::Internal(Ty::Any.to_raw(), span),
                    },
                    span: function.span,
                };
                return match left {
                    true => self.binary(ctx, op, &any, rhs, expected, span),
                    false => self.binary(ctx, op, lhs, &any, expected, span),
                };
            }
            // (A namespace is one object, but a value of it is made anew.)
            if let (Some(a), Some(b)) = (
                self.namespace_named(ctx, lhs),
                self.namespace_named(ctx, rhs),
            ) {
                let equal = (a == b) == (op.strict() == ast::BinaryOp::Eq);
                return mk(ExprKind::Const(Const::Bool(equal)), Ty::Bool, span);
            }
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
            if let Some(name) = self.static_prop_key(ctx, lhs) {
                let name = ast::Ident {
                    name,
                    span: lhs.span,
                };
                if let Some(has) = self.prototype_has(ctx, rhs, &name) {
                    return mk(ExprKind::Const(Const::Bool(has)), Ty::Bool, span);
                }
            }
            let dict = self.check_expr(ctx, rhs, None);
            let by_name = dict.ty == Ty::Any || self.index_type(dict.ty).is_some();
            let mut lhs = lhs;
            // (A global known now, which its object may not have at run
            // time.)
            if let (ast::ExprKind::Str(name), true) = (&lhs.kind, self.is_global_this(ctx, rhs)) {
                let global = format!("{}{name}", ast::GLOBAL_REF);
                let constant = matches!(&name[..], "NaN" | "Infinity" | "undefined" | "globalThis");
                if constant || self.module_get(&global).is_some() {
                    return mk(ExprKind::Const(Const::Bool(true)), Ty::Bool, span);
                }
            }
            // (A symbol constant: the property the compiler named after it.)
            let named;
            if !by_name && dict.ty.dict_value().is_none() {
                let name = self.static_prop_key(ctx, lhs);
                if let Some(name) = name.filter(|n| crate::diagnostics::names::is_symbol(n)) {
                    named = ast::Expr {
                        kind: ast::ExprKind::Str(name.as_str().into()),
                        span: lhs.span,
                    };
                    lhs = &named;
                }
            }
            let key = if by_name || dict.ty.dict_value().is_some() {
                self.check_dict_key(ctx, lhs)
            } else {
                let key = self.check_expr(ctx, lhs, None);
                let key = self.runtime_key(key);
                self.stringify(ctx, key)
            };
            if dict.ty == Ty::Error {
                return error_expr(span);
            }
            if let Some(value) = dict.ty.dict_value() {
                let by_name = self.entry_fn(PreludeFn::EntryHas, value, span);
                return mk(
                    ExprKind::DictHas {
                        dict: Box::new(dict),
                        key: Box::new(key),
                        by_name,
                    },
                    Ty::Bool,
                    span,
                );
            }
            // An `any` or `object` value: looked up by name at run time
            // (`unknown` is an error, as in tsc).
            // (So is a property an index signature covers.)
            if dict.ty == Ty::Any || dict.ty == Ty::AnyObject || self.index_type(dict.ty).is_some()
            {
                // (A method the program may call then.)
                if let ast::ExprKind::Str(name) = &lhs.kind {
                    self.any_called.insert(name.clone());
                }
                return self.has_property(dict, key, span);
            }
            // A literal key on a statically known object or union of objects.
            if let ast::ExprKind::Str(k) = &lhs.kind {
                if dict.ty.is_union() {
                    let members = dict.ty.members();
                    let all_always = members.iter().all(|&m| {
                        self.type_has_prop(m, k) == crate::types::narrow::PropPresence::Always
                    });
                    let of_class =
                        |c: &Self, m: Ty| c.class_index(m).is_some_and(|i| !c.may_be_literal(i, k));
                    if all_always && members.iter().all(|&m| of_class(self, m)) {
                        return seq(
                            vec![hir::Stmt::Expr(dict)],
                            mk(ExprKind::Const(hir::Const::Bool(true)), Ty::Bool, span),
                            Ty::Bool,
                            span,
                        );
                    }
                    return self.has_property(dict, key, span);
                }
                // (A method it may be without, an accessor.)
                let class = self.class_index(dict.ty);
                if class.is_some_and(|c| self.is_optional_method(c, k)) {
                    let e = |kind| ast::Expr { kind, span };
                    let read = e(ast::ExprKind::Member {
                        object: Box::new(rhs.clone()),
                        property: ast::Ident {
                            name: k.to_string(),
                            span,
                        },
                        optional: false,
                    });
                    let none = ast::Ident {
                        name: "undefined".into(),
                        span,
                    };
                    let given = e(ast::ExprKind::Binary {
                        op: ast::BinaryOp::Ne,
                        lhs: Box::new(read),
                        rhs: Box::new(e(ast::ExprKind::Ident(none))),
                    });
                    return self.check_expr(ctx, &given, None);
                }
                // A property a class does not declare: a subclass or the
                // object's dynamic area may have it (design doc 11.17).
                if self.class_index(dict.ty).is_some()
                    && self.type_has_prop(dict.ty, k) != crate::types::narrow::PropPresence::Always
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
                    return self.has_property(dict, key, span);
                }
                let class = self.class_index(dict.ty).is_some();
                if class || self.members_of(dict.ty).is_some() {
                    let presence = self.type_has_prop(dict.ty, k);
                    // (It may have one its type does not tell, or, only said to
                    // be of the type as what `JSON.parse` gives, lack one.)
                    let literal =
                        (self.class_index(dict.ty)).is_some_and(|c| self.may_be_literal(c, k));
                    let always = presence == crate::types::narrow::PropPresence::Always;
                    if !class || !always || literal {
                        return self.has_property(dict, key, span);
                    }
                    return seq(
                        vec![hir::Stmt::Expr(dict)],
                        mk(ExprKind::Const(hir::Const::Bool(true)), Ty::Bool, span),
                        Ty::Bool,
                        span,
                    );
                }
            }
            // (One of several objects: looked up in the one it is.)
            let objects = dict.ty.is_union()
                && (dict.ty.members().into_iter())
                    .all(|m| m.dict_value().is_some() || self.static_fields(m).is_some());
            if objects && key.ty.widened() == Ty::Str {
                return self.has_property(dict, key, span);
            }
            // A key computed at run time (the object may have others than its
            // type tells).
            if !dict.ty.is_union() && key.ty == Ty::Str && self.static_fields(dict.ty).is_some() {
                return self.has_property(dict, key, span);
            }
            let primitive = |t: Ty| t.is_numeric() || t.is_nullish() || t.widened() == Ty::Str;
            if dict
                .ty
                .members()
                .into_iter()
                .any(|t| primitive(t) || t == Ty::Bool)
            {
                self.error(
                    codes::BAD_OPERANDS,
                    format!("`in` needs an object, found `{}`", dict.ty),
                    rhs.span,
                );
                return error_expr(span);
            }
            // (An array's methods are not known by name at run time.)
            if let ast::ExprKind::Str(name) = &lhs.kind {
                if dict.ty.elem().is_some() && self.has_builtin_method(dict.ty, name) {
                    let yes = mk(ExprKind::Const(hir::Const::Bool(true)), Ty::Bool, span);
                    return seq(vec![hir::Stmt::Expr(dict)], yes, Ty::Bool, span);
                }
            }
            return self.has_property(dict, key, span);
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
        let (l, r) = (used(l), used(r));
        if keep {
            // (Compared as they are.)
            return self.as_it_is(l, &mut |c, l| {
                c.as_it_is(r.clone(), &mut |c, r| {
                    c.binary_values(ctx, (op, loose), l.clone(), r, span)
                })
            });
        }
        self.binary_values(ctx, (op, loose), l, r, span)
    }

    /// `l op r`, of the operands as checked (`loose`: `==` and `!=`).
    fn binary_values(
        &mut self,
        ctx: &mut FnCtx,
        (op, loose): (ast::BinaryOp, bool),
        l: hir::Expr,
        r: hir::Expr,
        span: Span,
    ) -> hir::Expr {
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
        // An operand of type `never` (unreachable code, e.g. a call that
        // does not return): any operator applies, as in TypeScript.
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
        if loose && self.may_convert(l.ty, r.ty) {
            let values = vec![self.coerce(l, Ty::Unknown), self.coerce(r, Ty::Unknown)];
            let equal = self.call_prelude_fn_hir(PreludeFn::LooseEquals, &[], values, span);
            if op == ast::BinaryOp::Eq {
                return equal;
            }
            let not = ExprKind::Unary {
                op: hir::UnOp::Not,
                expr: Box::new(equal),
            };
            return mk(not, Ty::Bool, span);
        }
        if loose && l.ty.is_nullable() && r.ty.is_nullable() {
            return self.loose_eq(ctx, l, r, op == ast::BinaryOp::Eq, span);
        }
        // (A `bigint` and a `number`: ordered by their values.)
        if op.is_comparison() && !op.is_equality() {
            let zero = |span| mk(ExprKind::Const(Const::F64(0.0)), Ty::F64, span);
            if self.is_bigint(l.ty) && r.ty.is_numeric() {
                let order =
                    self.call_prelude_fn_hir(PreludeFn::BigintCompare, &[], vec![l, r], span);
                return self.numeric_binary_hir(op, order, zero(span), span);
            }
            if self.is_bigint(r.ty) && l.ty.is_numeric() {
                let mut stmts = Vec::new();
                let l = self.temp(ctx, l, &mut stmts);
                let order =
                    self.call_prelude_fn_hir(PreludeFn::BigintCompare, &[], vec![r, l], span);
                let value = self.numeric_binary_hir(op, zero(span), order, span);
                return seq(stmts, value, Ty::Bool, span);
            }
        }
        // Otherwise `==` is `===`: the operands are of one kind.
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
                let x = self.added(x);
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

    /// What `x` is in `x + "text"`: an object's own value (`valueOf`), if
    /// it may have one.
    pub(super) fn added(&mut self, x: hir::Expr) -> hir::Expr {
        let own = x.ty.is_dynamic()
            || !x.ty.is_union()
                && self.class_index(x.ty).is_some()
                && !self.is_bigint(x.ty)
                && ["valueOf", "@@toPrimitive"]
                    .iter()
                    .any(|m| self.has_method(x.ty, m));
        if !own {
            return x;
        }
        let span = x.span;
        let x = self.coerce(x, Ty::Unknown);
        self.call_prelude_fn_hir(PreludeFn::Added, &[], vec![x], span)
    }

    /// Whether values of types `a` and `b` may be the same function.
    fn comparable_functions(&mut self, a: Ty, b: Ty) -> bool {
        let function = |t: Ty| t.members().into_iter().find(|m| m.signature().is_some());
        match (function(a), function(b)) {
            (Some(f), Some(g)) => self.function_extends(f, g) || self.function_extends(g, f),
            _ => false,
        }
    }

    /// Whether objects of types `a` and `b` have a property in common.
    fn comparable_objects(&mut self, a: Ty, b: Ty) -> bool {
        let mut fields = |t: Ty| -> Vec<String> {
            let mut names = Vec::new();
            for m in t.members() {
                if let Some((_, added)) = m.ext_parts() {
                    names.extend(added.into_iter().map(|f| f.0));
                }
                if let Some(c) = self.class_index(m) {
                    names.extend(self.classes[c].fields.iter().map(|f| f.name.clone()));
                } else if let Some(m) = self.members_of(m) {
                    names.extend(m.fields.iter().map(|f| f.0.clone()));
                    let accessors = m.methods.iter().filter_map(|m| m.0.accessor_of());
                    names.extend(accessors.map(str::to_string));
                }
            }
            names
        };
        let of_a = fields(a);
        fields(b).iter().any(|name| of_a.contains(name))
    }

    /// Whether one of `a` and `b` is a dictionary the other, an object, may be
    /// used as.
    fn comparable_dicts(&mut self, a: Ty, b: Ty) -> bool {
        [(a, b), (b, a)].into_iter().any(|(dict, object)| {
            Self::dict_member(dict).is_some_and(|d| {
                let other = |m: Ty| !m.is_nullish() && m != d;
                object
                    .members()
                    .into_iter()
                    .filter(|&m| other(m))
                    .any(|m| self.dict_view(m, d))
            })
        })
    }

    /// A binary operator on checked operands of static types (after
    /// strings, `never` and dynamic operands are handled).
    fn numeric_binary_hir(
        &mut self,
        op: ast::BinaryOp,
        mut l: hir::Expr,
        mut r: hir::Expr,
        span: Span,
    ) -> hir::Expr {
        // (An array with properties: as the array it is.)
        for x in [&mut l, &mut r] {
            if let Some((array, _)) = x.ty.array_ext() {
                x.ty = array;
            }
        }
        // (Each operand may be a string: TypeScript's comparable operands.)
        let both_strings = [l.ty, r.ty]
            .iter()
            .all(|t| t.members().iter().any(|m| m.widened() == Ty::Str));
        let equality = matches!(op, ast::BinaryOp::Eq | ast::BinaryOp::Ne);
        let operands = (l.clone(), r.clone());
        let (l, r, ty) = match self.unify(l, r) {
            Ok(v) => v,
            // (Functions of different types, one of which may be used as the
            // other, objects with a property in common, and arrays.)
            Err((a, b))
                if equality
                    && (self.comparable_functions(a, b)
                        || self.comparable_dicts(a, b)
                        || self.comparable_objects(a, b)
                        || shares_member(a, b)
                        || (a.elem().is_some() && b.elem().is_some())) =>
            {
                let (l, r) = operands;
                let (l, r) = (self.coerce(l, Ty::Unknown), self.coerce(r, Ty::Unknown));
                (l, r, Ty::Unknown)
            }
            Err((a, b)) => {
                self.bad_operands(op, a, b, span);
                return error_expr(span);
            }
        };
        if ty == Ty::Error {
            return error_expr(span);
        }
        // (Interface values that may be strings compare those by content,
        // functions may be adapters of the same one.)
        if equality
            && (ty.is_union()
                || ty.is_dynamic()
                || self.holds_strings(ty)
                || ty.signature().is_some())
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
            // Other operands (`a[key] < b[key]` of `number | string`, dates;
            // TypeScript allows comparable types): ordered as JavaScript
            // orders them, strings by their code units when both are, else
            // as numbers.
            let strings = both_strings
                && (ty.members().iter()).all(|m| matches!(m.widened(), Ty::Str | Ty::F64));
            let others = !ty.is_union() || !ty.has_member(Ty::Str);
            let nullish = |t: Ty| t.members().iter().any(|m| m.is_nullish());
            if !ok && ordered && (strings || others && !nullish(l.ty) && !nullish(r.ty)) {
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

    /// Whether `==` may convert values of types `a` and `b`: they may be of
    /// different kinds, neither `null` nor `undefined`.
    pub(crate) fn may_convert(&self, a: Ty, b: Ty) -> bool {
        #[derive(PartialEq)]
        enum Kind {
            Number,
            Text,
            Bool,
            Bigint,
            Object,
        }
        let kinds = |t: Ty| -> Vec<Kind> {
            let there = t.members().into_iter().filter(|m| !m.is_nullish());
            let kind = |m: Ty| match m.widened() {
                m if m.is_numeric() => Kind::Number,
                Ty::Str => Kind::Text,
                Ty::Bool => Kind::Bool,
                m if self.is_bigint(m) => Kind::Bigint,
                _ => Kind::Object,
            };
            there.map(kind).collect()
        };
        if a.is_dynamic() || b.is_dynamic() {
            return true;
        }
        let (a, b) = (kinds(a), kinds(b));
        a.iter().any(|k| b.iter().any(|l| k != l))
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
        self.as_it_is(used(e), &mut |c, e| c.text_of(ctx, e))
    }

    fn text_of(&mut self, ctx: &mut FnCtx, e: hir::Expr) -> hir::Expr {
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
                || self.classes[c].getter("@@toStringTag").is_some()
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
        if let Some(array) = e.ty.tuple_array() {
            let mut e = e;
            e.ty = Ty::readonly_array(array.elem().expect("array type"));
            return self.stringify(ctx, e);
        }
        // A tuple: its elements joined with `,` (`null` / `undefined` as
        // empty strings), as for arrays.
        if let Some(elems) = crate::types::typeops::tuple_elems(e.ty) {
            let span = e.span;
            let mut stmts = Vec::new();
            let t = self.bind_temp(ctx, e, &mut stmts);
            let ex = |kind| ast::Expr { kind, span };
            let mut out: Option<hir::Expr> = None;
            for (i, ty) in elems.iter().enumerate() {
                let mut item = ex(ast::ExprKind::Index {
                    object: Box::new(t.clone()),
                    index: Box::new(crate::types::destructure::number(i, span)),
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
        // An interface's value may be of a class with a `toString()`, and so
        // may one of a union (`string | URL`), or of a class with subclasses.
        let object = |m: Ty| m.is_structural() || self.class_index(m).is_some();
        if e.ty.members().into_iter().any(object) {
            let e = self.coerce(e, Ty::Unknown);
            return self.dynamic_to_string(ctx, e);
        }
        // Arrays (their elements joined with `,`) and other objects
        // (`[object Object]`): formatted at run time.
        if e.ty.elem().is_some()
            || crate::types::typeops::tuple_elems(e.ty).is_some()
            || (e.ty.is_reference()
                && e.ty.signature().is_none()
                && e.ty != Ty::Str
                && !e.ty.is_dynamic()
                && !e.ty.is_union()
                && !e.ty.is_nullish()
                && e.ty != Ty::Unknown)
        {
            let e = self.coerce(e, Ty::Unknown);
            return self.dynamic_to_string(ctx, e);
        }
        if e.ty.signature().is_some() {
            return self.function_text(e);
        }
        let e = self.storable(e);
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
        let other = mk(
            ExprKind::Cond {
                cond: Box::new(mk(
                    ExprKind::TypeTest {
                        expr: Box::new(v.clone()),
                        test: hir::TypeTest::Function,
                    },
                    Ty::Bool,
                    span,
                )),
                then: Box::new(self.function_text(v.clone())),
                else_: Box::new(self.call_prelude_fn_hir(PreludeFn::AnyText, &[], vec![v], span)),
            },
            Ty::Str,
            span,
        );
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

    /// `String(f)` of a function: as of a built-in one of its name, whose
    /// source JavaScript does not give either.
    pub(crate) fn function_text(&mut self, f: hir::Expr) -> hir::Expr {
        let span = f.span;
        let text = |s: &str| mk(ExprKind::Const(Const::Str(s.into())), Ty::Str, span);
        let args = vec![self.coerce(f, Ty::Unknown)];
        let op = hir::Intrinsic::FnName;
        let name = mk(ExprKind::Intrinsic { op, args }, Ty::Str, span);
        let parts = vec![text("function "), name, text("() { [native code] }")];
        mk(ExprKind::Concat(parts), Ty::Str, span)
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

/// Whether `a` and `b` have a member in common besides `null` and
/// `undefined` (`T | null` and `T | undefined`).
fn shares_member(a: Ty, b: Ty) -> bool {
    let of_b = b.members();
    (a.members().into_iter()).any(|m| !m.is_nullish() && of_b.contains(&m))
}

/// The members of `ty` that have truthy values: not `null` and `undefined`,
/// nor the falsy values of literal types (`false`, `0`, `""`).
fn truthy_part(ty: Ty) -> Ty {
    let ty = ty.non_null();
    if ty.is_dynamic() || ty.members().iter().all(|m| m.literals().is_none()) {
        return ty;
    }
    Ty::union(ty.members().into_iter().filter_map(|m| {
        let Some((base, values)) = m.literals() else {
            return Some(m);
        };
        let truthy: Vec<hir::Lit> = (values.into_iter())
            .filter(|v| !crate::types::narrow::lit_falsy(v))
            .collect();
        (!truthy.is_empty()).then(|| Ty::literal(base, truthy))
    }))
}

/// Whether `e` is an object literal with properties written in it.
fn is_object_literal(e: &ast::Expr) -> bool {
    matches!(&e.kind, ast::ExprKind::Object(props) if !props.is_empty())
}
