//! Expression checking.

pub(crate) mod adapter;
pub(crate) mod assign;
pub(crate) mod call;
pub(crate) mod coerce;
pub(crate) mod literal;
pub(crate) mod member;
pub(crate) mod open;
pub(crate) mod ops;

use literal::{several_literals, tuple_targets};
use ops::logical_bool;
use tsl_diagnostics::{codes, Diagnostic, Severity, Span};
use tsl_hir as hir;
use tsl_hir::{Const, ExprKind, Lit, Place, Ty};
use tsl_syntax::ast;

use crate::{
    hir_build::{error_expr, mk, seq},
    narrow::NKey,
    Binding, Checker, FnCtx,
};

/// A numeric literal, possibly negated.
fn numeric_literal(e: &ast::Expr) -> Option<(f64, bool)> {
    match &e.kind {
        ast::ExprKind::Number { value, is_int } => Some((*value, *is_int)),
        ast::ExprKind::Unary {
            op: ast::UnaryOp::Neg,
            expr,
        } => numeric_literal(expr).map(|(v, i)| (-v, i)),
        _ => None,
    }
}

/// Whether an expected type has literal types (an expression checked for
/// it keeps its literal type).
pub(crate) fn wants_literal(expected: Option<Ty>) -> bool {
    expected.is_some_and(|t| t.members().iter().any(|m| m.is_literal()))
}

impl Checker<'_> {
    /// Checks `e` as a value of type `target` (not yet converted to it).
    pub(crate) fn check_expr_for(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        target: Ty,
    ) -> hir::Expr {
        if target.has_member(Ty::Undefined) || target.is_dynamic() {
            self.check_maybe_missing(ctx, e, Some(target))
        } else {
            self.check_expr(ctx, e, Some(target))
        }
    }

    /// Checks `e`. The result has a literal type only where `expected`
    /// has one (`let d: "up" | "down" = "up"`) or for the initializer of a
    /// `const` (`keep_literals`); elsewhere literal types are widened to
    /// their bases (the same representation).
    pub(crate) fn check_expr(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        expected: Option<Ty>,
    ) -> hir::Expr {
        let keep = std::mem::take(&mut self.keep_literals)
            || wants_literal(expected)
            || self.infer_literals;
        let keep_unions = std::mem::take(&mut self.keep_literal_unions);
        // (Branches keep their literals for a union of them to be kept.)
        let saved = std::mem::replace(&mut self.literal_ctx, keep || keep_unions);
        let missing_ok = std::mem::take(&mut self.missing_ok);
        let expected = expected.map(Ty::flat);
        self.index_missing_ok = missing_ok && matches!(e.kind, ast::ExprKind::Index { .. });
        self.ident_missing_ok = missing_ok && matches!(e.kind, ast::ExprKind::Ident(_));
        self.dict_missing_ok = missing_ok
            && matches!(
                e.kind,
                ast::ExprKind::Member { .. } | ast::ExprKind::Index { .. }
            );
        // (Type arguments may name local variables: `signal<keyof typeof
        // ranges>(...)`.)
        let typeof_args = match &e.kind {
            ast::ExprKind::Call { type_args, .. } | ast::ExprKind::New { type_args, .. } => {
                type_args.iter().any(crate::typeops::has_typeof)
            }
            _ => false,
        };
        let mut x = if typeof_args {
            let locals = self.typeof_locals_of(ctx);
            let saved = std::mem::replace(&mut self.typeof_locals, locals);
            let x = self.check_expr_inner(ctx, e, expected);
            self.typeof_locals = saved;
            x
        } else {
            self.check_expr_inner(ctx, e, expected)
        };
        if crate::hirwalk::expr_has_effect(&x) {
            ctx.effects += 1;
        }
        self.literal_ctx = saved;
        // As in TypeScript, fresh literals widen (`"a"`, `cond ? 1 : 2`, a
        // `const` of a literal): a variable, property or result declared
        // with a union of literals keeps it (`outcome: Outcome`), and so
        // does a type assertion (`"a" as E`, `x as const`).
        // (Single literal types widen as before; a union of several literals
        // that is not fresh, an enumeration such as `Outcome`, is kept.)
        let as_like = matches!(
            e.kind,
            ast::ExprKind::As { .. } | ast::ExprKind::ConstAssert(_)
        );
        let several = several_literals(x.ty);
        let widen = if several {
            !keep_unions && self.fresh_literal(ctx, e)
        } else {
            self.fresh_literal(ctx, e)
        };
        if !keep && !as_like && widen {
            x.ty = x.ty.widened();
        }
        // An integer of the prelude or an extension (`xs.length`, a byte of
        // a `Uint8Array`) in user code: a `number`, user code having only
        // `number` (design doc 1.3). (Not the checker's own temporaries, nor
        // where an integer is asked for.)
        if is_internal_numeric(x.ty)
            && !expected.is_some_and(is_internal_numeric)
            && !matches!(&e.kind, ast::ExprKind::Ident(id) if id.name.starts_with('#'))
            && !self.in_prelude(e.span)
        {
            let span = x.span;
            x = mk(ExprKind::Convert(Box::new(x)), Ty::F64, span);
        }
        x
    }

    /// Whether `e` is a fresh literal, whose literal type widens where no
    /// literal type is expected.
    fn fresh_literal(&self, ctx: &FnCtx, e: &ast::Expr) -> bool {
        use ast::ExprKind as E;
        match &e.kind {
            E::Number { .. }
            | E::Str(_)
            | E::Bool(_)
            | E::Template { .. }
            | E::Unary { .. }
            | E::Binary { .. } => true,
            E::Cond { then, else_, .. } => {
                self.fresh_literal(ctx, then) && self.fresh_literal(ctx, else_)
            }
            E::Logical { lhs, rhs, .. } => {
                self.fresh_literal(ctx, lhs) && self.fresh_literal(ctx, rhs)
            }
            // A `const` of a literal (`const a = "x"; let b = a`), or a
            // variable declared without literal types narrowed to one (`s
            // === "linux"`: the literal compared with, as in TypeScript).
            E::Ident(id) => match self.lookup(ctx, &id.name) {
                Some(Binding::Local { id, .. }) => {
                    let declared = ctx.locals[id.0 as usize].ty;
                    ctx.const_locals.contains_key(&id) || declared.widened() == declared
                }
                Some(Binding::Global { id, .. }) => {
                    let declared = self.globals[id.0 as usize].ty;
                    self.const_globals.contains_key(&id)
                        || declared.is_some_and(|d| d.widened() == d)
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn check_expr_inner(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        expected: Option<Ty>,
    ) -> hir::Expr {
        self.in_loop = ctx.labels.iter().any(|l| l.is_loop);
        if ctx.probing && !ctx.evolving.is_empty() {
            self.evolve(ctx, e);
        }
        let span = e.span;
        if let Some(e) = self.strip_global_this(ctx, e) {
            return self.check_expr(ctx, &e, expected);
        }
        // (`new Array(n).fill(v)` takes its element type from the expected
        // type, as calls do.)
        let saved = std::mem::replace(&mut self.call_expected, expected.map(|t| (span, t)));
        let filled = self.array_fill(ctx, e);
        self.call_expected = saved;
        if let Some(e) = filled {
            return e;
        }
        let ast_expr = e;
        if let Some((value, is_int)) = numeric_literal(e) {
            return self.literal(value, is_int, expected, span);
        }
        if matches!(
            e.kind,
            ast::ExprKind::Member { .. } | ast::ExprKind::Call { .. }
        ) {
            if let Some(r) = self.ns_rewrite(ctx, e) {
                return self.check_expr(ctx, &r, expected);
            }
        }
        match &e.kind {
            ast::ExprKind::Chain(inner) => self.optional_chain(ctx, inner, expected, false),
            ast::ExprKind::Number { .. } => unreachable!("handled above"),
            ast::ExprKind::Bool(b) => mk(
                ExprKind::Const(Const::Bool(*b)),
                Ty::lit(Lit::Bool(*b)),
                span,
            ),
            ast::ExprKind::Str(s) => mk(
                ExprKind::Const(Const::Str(s.clone())),
                Ty::lit(Lit::Str(s.clone())),
                span,
            ),
            ast::ExprKind::Template { quasis, exprs } => {
                self.check_template(ctx, quasis, exprs, expected, span)
            }
            ast::ExprKind::Ident(id) => self.check_ident_expr(ctx, id, expected, span),
            ast::ExprKind::Comma(items) => self.check_comma(ctx, items, expected, span),
            ast::ExprKind::Spread(_) => {
                self.error(
                    codes::NOT_IMPLEMENTED,
                    "spread is only implemented for the rest parameter of a call",
                    span,
                );
                error_expr(span)
            }
            ast::ExprKind::Instantiation { expr, type_args } => {
                self.check_instantiation(ctx, expr, type_args, expected, span)
            }
            ast::ExprKind::ClassExpr { qualified, .. } => {
                self.check_class_expr(ctx, qualified, span)
            }
            ast::ExprKind::Unary { op, expr } => self.unary(ctx, *op, expr, expected, span),
            ast::ExprKind::As { expr, ty } => self.check_as(ctx, expr, ty, span),
            ast::ExprKind::Satisfies { expr, ty } => {
                let target = self.resolve_type_in(ctx, ty);
                // An object literal satisfying a dictionary (`{ a: {..} }
                // satisfies Record<string, G>`): an object of its own
                // properties, each of the dictionary's value type (as in
                // TypeScript, where `satisfies` only gives the context).
                let context = match (&expr.kind, target.dict_value()) {
                    (ast::ExprKind::Object(props), Some(v))
                        if target.non_null() == target
                            && !props.iter().any(|(k, _)| k.name == "...") =>
                    {
                        Some(Ty::object(
                            props.iter().map(|(k, _)| (k.name.clone(), v)).collect(),
                        ))
                    }
                    _ => None,
                };
                // (Each property checked against the value type: what
                // satisfying the dictionary requires.)
                if let Some(c) = context {
                    return self.check_expr_coerce(ctx, expr, c);
                }
                let x = self.check_expr(ctx, expr, Some(target));
                // Only checked: the expression keeps its own type.
                let _ = self.coerce(x.clone(), target);
                x
            }
            ast::ExprKind::ConstAssert(inner) => {
                self.check_const_assert(ctx, inner, expected, span)
            }
            // A JSX element: the component's result (or a fragment's
            // children) as the JSX element type.
            // (Compiled when parsed, see `tsl_syntax::jsx`.)
            ast::ExprKind::JsxElement(_) => error_expr(span),
            ast::ExprKind::Jsx(inner, elem) => {
                let elem = self.resolve_type(elem);
                if elem == Ty::Error {
                    return self.check_expr(ctx, inner, None);
                }
                // (A fragment's array: as the element type's array member.)
                let expected = match inner.kind {
                    ast::ExprKind::Array(_) => {
                        elem.members().into_iter().find(|m| m.elem().is_some())
                    }
                    _ => Some(elem),
                };
                // A component taking no props (`function App()`) used without
                // attributes or children (`<App />`): called without them.
                let without_props;
                let inner: &ast::Expr = match &inner.kind {
                    ast::ExprKind::Call {
                        callee,
                        args,
                        type_args,
                        optional,
                    } if matches!(args.as_slice(), [a] if matches!(&a.kind, ast::ExprKind::Object(ps) if ps.is_empty()))
                        && self
                            .speculate(|c| c.check_expr(ctx, callee, None).ty)
                            .0
                            .signature()
                            .is_some_and(|(ps, _)| ps.is_empty()) =>
                    {
                        without_props = ast::Expr {
                            kind: ast::ExprKind::Call {
                                callee: callee.clone(),
                                args: Vec::new(),
                                type_args: type_args.clone(),
                                optional: *optional,
                            },
                            span: inner.span,
                        };
                        &without_props
                    }
                    _ => inner,
                };
                let with_ref;
                let inner: &ast::Expr = match self.jsx_ref_assign(ctx, inner) {
                    Some(e) => {
                        with_ref = e;
                        &with_ref
                    }
                    None => inner,
                };
                let x = self.check_expr(ctx, inner, expected);
                self.coerce(x, elem)
            }
            ast::ExprKind::Binary { op, lhs, rhs } => {
                self.binary(ctx, *op, lhs, rhs, expected, span)
            }
            ast::ExprKind::Logical {
                op: ast::LogicalOp::Coalesce,
                lhs,
                rhs,
            } => self.coalesce(ctx, lhs, rhs, expected, span),
            ast::ExprKind::Logical { op, lhs: l, rhs: r } => {
                self.logical_value(ctx, *op == ast::LogicalOp::And, l, r, expected, span)
            }
            ast::ExprKind::Cond {
                cond: c,
                then,
                else_,
            } => self.check_cond_expr(ctx, c, then, else_, expected, span),
            ast::ExprKind::Assign { op, target, value } => {
                self.assign(ctx, *op, target, value, span)
            }
            ast::ExprKind::Update { op, prefix, target } => {
                self.update(ctx, target, *op == ast::UpdateOp::Inc, *prefix, span)
            }
            // `?.` links are resolved by `optional_chain` (they occur only in
            // a `Chain`).
            ast::ExprKind::Call {
                callee,
                type_args,
                args,
                ..
            } => {
                // An arrow function called at once (`(() => { ... })()`)
                // returns the expected type, as TypeScript types its result
                // in context.
                if let (ast::ExprKind::Lambda(lam), Some(t), true) =
                    (&callee.kind, expected, args.is_empty())
                {
                    if lam.params.is_empty()
                        && lam.ret.is_none()
                        && !lam.is_async
                        && !lam.is_generator
                        && type_args.is_empty()
                        && t.is_value()
                        && !t.is_dynamic()
                    {
                        let mut lam = (**lam).clone();
                        lam.ret = Some(ast::TypeExpr::Internal(t.to_raw(), callee.span));
                        let call = ast::Expr {
                            kind: ast::ExprKind::Call {
                                optional: false,
                                callee: Box::new(ast::Expr {
                                    kind: ast::ExprKind::Lambda(Box::new(lam)),
                                    span: callee.span,
                                }),
                                type_args: Vec::new(),
                                args: Vec::new(),
                            },
                            span,
                        };
                        return self.check_expr(ctx, &call, None);
                    }
                }
                let saved = std::mem::replace(&mut self.call_expected, expected.map(|t| (span, t)));
                let e = self.call_spread(ctx, callee, type_args, args, span);
                self.call_expected = saved;
                e
            }
            ast::ExprKind::Array(items)
                if items
                    .iter()
                    .any(|x| matches!(x.kind, ast::ExprKind::Spread(_))) =>
            {
                match self.tuple_spread_literal(ctx, items, expected, span) {
                    Some(x) => x,
                    None => self.spread_array(ctx, items, expected, span),
                }
            }
            ast::ExprKind::Array(items) if !tuple_targets(expected, items.len()).is_empty() => {
                // (Of several tuples of its length, the first it is one of:
                // `["stock", "In stock"] | ["sale", "On sale"]`.)
                let ts = tuple_targets(expected, items.len());
                let t = if ts.len() == 1 {
                    ts[0]
                } else {
                    ts.iter()
                        .copied()
                        .find(|&t| {
                            let (_, d) = self
                                .speculate(|c| c.check_tuple_literal(ctx, items, Some(t), span));
                            !d.has_errors()
                        })
                        .unwrap_or(ts[0])
                };
                self.check_tuple_literal(ctx, items, Some(t), span)
            }
            ast::ExprKind::Array(items) => self.array_literal(ctx, items, expected, span),
            ast::ExprKind::Object(props) if props.iter().any(|(k, _)| k.name == "...") => {
                match self.union_spread(ctx, props, expected, span) {
                    Some(e) => e,
                    None => self.check_object_spread(ctx, props, expected, span),
                }
            }
            ast::ExprKind::ObjectComputed(entries) => {
                self.check_object_computed(ctx, entries, expected, span)
            }
            ast::ExprKind::Mapped {
                param,
                source,
                as_name,
                value,
            } => self.check_mapped(ctx, param, source, as_name.as_ref(), value, expected, span),
            ast::ExprKind::Object(props) => self.object_literal(ctx, props, expected, span),
            ast::ExprKind::AssignPattern { pattern, value } => {
                self.check_assign_pattern(ctx, pattern, value, span)
            }
            ast::ExprKind::Await(x) => self.check_await(ctx, x, span),
            ast::ExprKind::BigInt(digits) => self.bigint_literal(digits, span),
            ast::ExprKind::Yield { arg, delegate } => {
                self.check_yield(ctx, arg.as_deref(), *delegate, span)
            }
            ast::ExprKind::Lambda(lam) => self.check_lambda(ctx, lam, expected),
            ast::ExprKind::This if ctx.is_lambda => match self.capture(ctx, "this") {
                Some(i) => self.read_capture(ctx, i, span),
                None => {
                    self.error(
                        codes::NO_THIS,
                        "`this` can only be used inside methods, constructors and arrow functions \
                         within them",
                        span,
                    );
                    error_expr(span)
                }
            },
            ast::ExprKind::This => match ctx.this_class {
                Some(c) => mk(
                    ExprKind::Load(Place::Local(hir::LocalId(0))),
                    self.classes[c].ty,
                    span,
                ),
                None => {
                    self.error(
                        codes::NO_THIS,
                        "`this` can only be used inside methods and constructors",
                        span,
                    );
                    error_expr(span)
                }
            },
            ast::ExprKind::Super => {
                self.error(
                    codes::SUPER,
                    "`super` can only be used as `super(...)` or `super.method(...)`",
                    span,
                );
                error_expr(span)
            }
            ast::ExprKind::New {
                class,
                type_args,
                args,
            } => self.check_new(ctx, class, type_args, args, expected, span),
            ast::ExprKind::NewExpr {
                callee,
                type_args,
                args,
            } => self.new_from_value(ctx, callee, type_args, args, span),
            ast::ExprKind::InstanceOf { expr, class } => {
                self.check_instanceof(ctx, expr, class, span)
            }
            ast::ExprKind::InstanceOfExpr { expr, rhs } => {
                let x = self.check_expr(ctx, expr, None);
                self.instanceof_value(ctx, x, rhs, span)
            }
            ast::ExprKind::Member {
                object, property, ..
            } => self.check_member_expr(ctx, ast_expr, object, property, span),
            ast::ExprKind::Index { object, index, .. } => {
                let missing_ok = std::mem::take(&mut self.index_missing_ok);
                self.dict_missing_ok = false;
                if let Some(e) = self.enum_index(ctx, e) {
                    return self.check_expr(ctx, &e, expected);
                }
                let obj = self.check_expr(ctx, object, None);
                self.match_missing_ok = missing_ok;
                self.dict_missing_ok = missing_ok;
                let x = self.index_expr(ctx, obj, object.span, index, span);
                self.match_missing_ok = false;
                self.dict_missing_ok = false;
                // A narrowed tuple element (`r[0]` after `r[0] !== null`).
                if let Some((key @ NKey::Field(..), _)) = self.path_of(ctx, e) {
                    if let Some(t) = self.narrowed(ctx, &key) {
                        return self.narrow_path_read(ctx, &key, x, t);
                    }
                }
                x
            }
            ast::ExprKind::Null => mk(ExprKind::Const(hir::Const::Null), Ty::Null, span),
            ast::ExprKind::NonNull(inner) => self.check_non_null(ctx, inner, span),
        }
    }

    /// Checks an identifier used as a value.
    fn check_ident_expr(
        &mut self,
        ctx: &mut FnCtx,
        id: &ast::Ident,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // A generic function as a value: its type arguments come
        // from the expected function type.
        if let Some(Binding::Func(f)) = self.resolve_name(ctx, &id.name) {
            if !self.funcs[f.0 as usize].type_params.is_empty() {
                // (adapted when it has fewer parameters, as below)
                let x = self.generic_value(f, &[], expected, span);
                return self.fewer_params(ctx, id, x, expected);
            }
        }
        if let Some(Binding::Namespace(i)) = self.resolve_name(ctx, &id.name) {
            let ns = self.module.namespaces[i].clone();
            if !ns.starts_with('#') {
                return self.namespace_value(ctx, i, expected, span);
            }
            if ns.starts_with("#m") {
                return self.module_namespace_value(ctx, &ns, expected, span);
            }
        }
        let x = self.ident(ctx, id);
        let x = self.rest_adapter(ctx, id, x, expected);
        self.fewer_params(ctx, id, x, expected)
    }

    /// Checks a comma expression `a, b, c`.
    fn check_comma(
        &mut self,
        ctx: &mut FnCtx,
        items: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let (last, init) = items.split_last().expect("a comma expression");
        let stmts = init
            .iter()
            .map(|x| hir::Stmt::Expr(self.check_expr(ctx, x, None)))
            .collect();
        let value = self.check_expr(ctx, last, expected);
        let ty = value.ty;
        seq(stmts, value, ty, span)
    }

    /// Checks an instantiation expression `f<T>` / `C<T>`.
    fn check_instantiation(
        &mut self,
        ctx: &mut FnCtx,
        expr: &ast::Expr,
        type_args: &[ast::TypeExpr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        if let ast::ExprKind::Ident(id) = &expr.kind {
            match self.resolve_name(ctx, &id.name) {
                Some(Binding::Func(f)) if !self.funcs[f.0 as usize].type_params.is_empty() => {
                    return self.generic_value(f, type_args, expected, span);
                }
                Some(Binding::Class(c)) if !self.classes[c].type_params.is_empty() => {
                    let tys: Vec<Ty> = type_args
                        .iter()
                        .map(|t| self.resolve_type_in(ctx, t))
                        .collect();
                    return match self.instantiate_class(c, tys, span) {
                        Some(inst) => self.class_as_value(inst, span),
                        None => error_expr(span),
                    };
                }
                _ => {}
            }
        }
        self.error(
            codes::TYPE_MISMATCH,
            "type arguments can only be given to a generic function or class here",
            span,
        );
        error_expr(span)
    }

    /// Checks a class expression: the class value, after staging its captures.
    fn check_class_expr(&mut self, ctx: &mut FnCtx, qualified: &str, span: Span) -> hir::Expr {
        let Some(Binding::Class(c)) = self.module_scope.get(qualified).copied() else {
            return error_expr(span);
        };
        self.bind_class_captures(ctx, c);
        let stmts = self.stage_class_captures_stmts(ctx, c, span);
        let val = self.class_as_value(c, span);
        if stmts.is_empty() {
            val
        } else {
            let ty = val.ty;
            seq(stmts, val, ty, span)
        }
    }

    /// Checks `expr as T`.
    fn check_as(
        &mut self,
        ctx: &mut FnCtx,
        expr: &ast::Expr,
        ty: &ast::TypeExpr,
        span: Span,
    ) -> hir::Expr {
        let target = self.resolve_type_in(ctx, ty);
        // An object literal without all of the target's properties (`{} as
        // T`): checked as it is, then given the type (design doc 11.17).
        let x = if matches!(expr.kind, ast::ExprKind::Object(_)) && target.is_structural() {
            let (x, diags) = self.speculate(|c| c.check_expr(ctx, expr, Some(target)));
            if diags.iter().any(|d| d.severity == Severity::Error) {
                self.check_expr(ctx, expr, None)
            } else {
                self.diags.extend(diags);
                x
            }
        } else {
            self.check_expr(ctx, expr, Some(target))
        };
        if let (Some(_), Some(elems)) = (x.ty.elem(), crate::typeops::tuple_elems(target)) {
            if elems.is_empty() && x.ty == Ty::array(Ty::Never) {
                return x;
            }
            if !elems.is_empty() {
                self.diags.push(
                            Diagnostic::error(
                                codes::TYPE_MISMATCH,
                                format!("cannot convert `{}` to `{target}` with `as`", x.ty),
                            )
                            .with_span(span)
                            .with_help(
                                "an array is not a tuple; build the tuple from its elements, e.g. `[a[0], a[1]]`",
                            ),
                        );
                return error_expr(span);
            }
        }
        self.as_cast(x, target, span)
    }

    /// Checks `expr instanceof C` with `C` a (possibly dotted) name.
    fn check_instanceof(
        &mut self,
        ctx: &mut FnCtx,
        expr: &ast::Expr,
        class: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        let x = self.check_expr(ctx, expr, None);
        let direct_class = if !class.name.contains('.') {
            match self.lookup(ctx, &class.name) {
                Some(Binding::Class(c)) => Some(c),
                Some(Binding::Local { .. } | Binding::Captured(_) | Binding::Global { .. }) => {
                    let rhs = Self::dotted_to_expr(class);
                    return self.instanceof_value(ctx, x, &rhs, span);
                }
                _ => None,
            }
        } else if let Some(Binding::Class(c)) = self.module_get(&class.name) {
            Some(c)
        } else {
            let rhs = Self::dotted_to_expr(class);
            return self.instanceof_value(ctx, x, &rhs, span);
        };
        let Some(target) = direct_class.or_else(|| self.class_by_name(class)) else {
            return error_expr(span);
        };
        if x.ty == Ty::Error {
            return error_expr(span);
        }
        // `never` (unreachable code, e.g. an instantiation over an
        // empty tuple) is assignable to anything, as in TypeScript.
        if x.ty == Ty::Never {
            return mk(ExprKind::Const(Const::Bool(false)), Ty::Bool, span);
        }
        // In a generic instance (`v: V` with `V = string`), as tsc
        // allows on a type parameter: never an instance.
        if (!x.ty.is_reference() || x.ty == Ty::Str) && !self.type_env.is_empty() {
            return seq(
                vec![hir::Stmt::Expr(x)],
                mk(ExprKind::Const(Const::Bool(false)), Ty::Bool, span),
                Ty::Bool,
                span,
            );
        }
        if !x.ty.is_reference() || x.ty == Ty::Str {
            self.error(
                codes::TYPE_MISMATCH,
                format!("`instanceof` needs an object, found `{}`", x.ty),
                expr.span,
            );
            return error_expr(span);
        }
        // A generic class: a test for each of its instantiations
        // among the members of the operand's type (`v instanceof
        // Promise` on `Promise<number> | string`).
        if !self.classes[target].type_params.is_empty() && !x.ty.is_dynamic() {
            let classes: Vec<usize> =
                x.ty.members()
                    .into_iter()
                    .filter_map(|m| self.class_index(m))
                    .filter(|&k| k != target && self.is_instance_of(k, target))
                    .collect();
            let mut stmts = Vec::new();
            let v = self.temp(ctx, x, &mut stmts);
            let mut test: Option<hir::Expr> = None;
            for k in classes {
                let t = mk(
                    ExprKind::InstanceOf {
                        expr: Box::new(v.clone()),
                        class: hir::ClassId(k as u32),
                    },
                    Ty::Bool,
                    span,
                );
                test = Some(match test {
                    None => t,
                    Some(prev) => logical_bool(false, prev, t, span),
                });
            }
            let value =
                test.unwrap_or_else(|| mk(ExprKind::Const(Const::Bool(false)), Ty::Bool, span));
            return seq(stmts, value, Ty::Bool, span);
        }
        mk(
            ExprKind::InstanceOf {
                expr: Box::new(x),
                class: hir::ClassId(target as u32),
            },
            Ty::Bool,
            span,
        )
    }

    fn ident(&mut self, ctx: &mut FnCtx, id: &ast::Ident) -> hir::Expr {
        let span = id.span;
        match self.resolve_name(ctx, &id.name) {
            Some(Binding::Local { id: local, .. }) => {
                let missing_ok = std::mem::take(&mut self.ident_missing_ok);
                let ty = ctx.locals[local.0 as usize].ty;
                let e = mk(ExprKind::Load(Place::Local(local)), ty, span);
                if ctx.narrow.contains_key(&NKey::Unassigned(local)) {
                    self.error(
                        codes::UNINITIALIZED,
                        format!("`{}` is used before being assigned", id.name),
                        span,
                    );
                }

                match self.narrowed(ctx, &NKey::Local(local)) {
                    Some(t)
                        if !ctx.locals[local.0 as usize].boxed
                            || !ctx.closure_assigned.contains(&id.name) =>
                    {
                        self.narrow_expr(e, t)
                    }
                    // (Closures may assign it: checked when read, as a module
                    // variable is; read as declared where `undefined` is
                    // expected, `v ?? d`.)
                    Some(_) if missing_ok => e,
                    Some(t) => self.narrow_checked(e, t),
                    _ => e,
                }
            }
            Some(Binding::Captured(i)) => self.read_capture(ctx, i, span),
            Some(Binding::SelfFn) => match self.self_type(ctx) {
                Some(ty) => mk(ExprKind::Load(Place::Local(hir::LocalId(0))), ty, span),
                None => {
                    self.error(
                        codes::NEEDS_RETURN_TYPE,
                        format!(
                            "function `{}` needs an explicit return type to refer to itself",
                            id.name
                        ),
                        span,
                    );
                    error_expr(span)
                }
            },
            Some(b @ (Binding::Func(_) | Binding::Host(_))) => self.function_value(b, span),
            // (A name whose import failed, reported there.)
            Some(Binding::Global { id: global, .. })
                if self.globals[global.0 as usize].ty == Some(Ty::Error) =>
            {
                error_expr(span)
            }
            Some(Binding::Global { id: global, .. }) => {
                // (A `var` with a written type reads as `undefined` until its
                // declaration runs, as in JavaScript: `var kept: T | undefined
                // = kept`.)
                let hoisted = self.var_globals.contains(&global)
                    && self.globals[global.0 as usize].ty.is_some();
                if ctx.is_init
                    && !ctx.declared_globals[global.0 as usize]
                    && self.typeof_pending.is_empty()
                    && !hoisted
                {
                    self.error(
                        codes::UNINITIALIZED,
                        format!("`{}` is used before its declaration", id.name),
                        span,
                    );
                    return error_expr(span);
                }
                // (While the type of another global is found on demand, for
                // `typeof`: the globals its initializer reads too; in a
                // function checked before a constant's declaration: the
                // constant.)
                let known = self.globals[global.0 as usize].ty.or_else(|| {
                    if !self.typeof_pending.is_empty() {
                        self.global_type_on_demand(global, false)
                    } else if !ctx.is_init {
                        self.global_type_on_demand(global, true)
                    } else {
                        None
                    }
                });
                match known {
                    Some(ty) => {
                        let mut e = mk(ExprKind::Load(Place::Global(global)), ty, span);
                        if self.globals[global.0 as usize].maybe_unset {
                            e = mk(ExprKind::NonNull(Box::new(e)), ty, span);
                        }
                        let key = NKey::Global(global);
                        match self.narrowed(ctx, &key) {
                            Some(t) => self.narrow_path_read(ctx, &key, e, t),
                            None => e,
                        }
                    }
                    None => {
                        let decl = self.globals[global.0 as usize].span;
                        self.diags.push(
                            Diagnostic::error(
                                codes::NEEDS_RETURN_TYPE,
                                format!(
                                    "the type of `{}` is not known yet; add a type annotation",
                                    id.name
                                ),
                            )
                            .with_span(span)
                            .with_note(format!(
                                "`{}` is declared at offset {} without a type annotation",
                                id.name, decl.start
                            )),
                        );
                        error_expr(span)
                    }
                }
            }
            Some(Binding::Enum(_)) => {
                self.error(
                    codes::NOT_IMPLEMENTED,
                    format!(
                        "using enum `{}` itself as a value is not supported; use its members",
                        id.name
                    ),
                    span,
                );
                error_expr(span)
            }
            Some(Binding::Namespace(i)) if !self.module.namespaces[i].starts_with('#') => {
                self.namespace_value(ctx, i, None, span)
            }
            Some(Binding::Namespace(_) | Binding::HostNamespace(_)) => {
                self.error(
                    codes::NOT_IMPLEMENTED,
                    format!(
                        "using namespace `{}` itself as a value is not supported; use its members",
                        id.name
                    ),
                    span,
                );
                error_expr(span)
            }
            Some(Binding::Interface(_) | Binding::Alias(_) | Binding::HostClass(_)) => {
                self.error(
                    codes::UNRESOLVED_NAME,
                    format!("`{}` is a type, not a value", id.name),
                    span,
                );
                error_expr(span)
            }
            Some(Binding::Class(c)) => {
                let stmts = self.stage_class_captures_stmts(ctx, c, span);
                let val = self.class_as_value(c, span);
                if stmts.is_empty() {
                    val
                } else {
                    let ty = val.ty;
                    seq(stmts, val, ty, span)
                }
            }
            None if self.captured_by_class(ctx, &id.name, span).is_some() => {
                let e = self
                    .captured_by_class(ctx, &id.name, span)
                    .expect("capture");
                self.check_expr(ctx, &e, None)
            }
            None => match id.name.as_str() {
                "NaN" => mk(ExprKind::Const(Const::F64(f64::NAN)), Ty::F64, span),
                "Infinity" => mk(ExprKind::Const(Const::F64(f64::INFINITY)), Ty::F64, span),
                "undefined" => mk(ExprKind::Const(hir::Const::Undefined), Ty::Undefined, span),
                _ => {
                    self.error(
                        codes::UNRESOLVED_NAME,
                        format!("cannot find `{}` in this scope", id.name),
                        span,
                    );
                    error_expr(span)
                }
            },
        }
    }

    /// Reports a use of the dynamic layer (design doc 1.2.4).
    pub(crate) fn perf(&mut self, code: &'static str, message: String, span: Span, help: &str) {
        if self.module.prelude_files.contains(&span.file) {
            return;
        }
        let p1 = code.starts_with("TSL-P1");
        let mut d = if p1 {
            Diagnostic::info(code, message)
        } else {
            Diagnostic::warning(code, message)
        }
        .with_span(span)
        .with_note(if p1 {
            "cost: P1, a hash lookup"
        } else {
            "cost: P2, about 5-20x slower than typed code"
        });
        if self.in_loop {
            d = d.with_note("this is inside a loop");
        }
        if !help.is_empty() {
            d = d.with_help(help.to_string());
        }
        self.diags.push(d);
    }

    /// The type of the closure being checked, referred to by its own name.
    fn self_type(&self, ctx: &mut FnCtx) -> Option<Ty> {
        ctx.self_used = true;
        ctx.self_name.as_ref().and_then(|(_, t)| *t)
    }
}

/// The numeric types only the prelude and extensions write (`i32`, `i64`,
/// `u8`, `f32`): user code has only `number` (design doc 1.3).
pub(crate) fn is_internal_numeric(t: Ty) -> bool {
    matches!(t, Ty::I32 | Ty::I64 | Ty::U8 | Ty::F32)
}

/// `obj` about to be used as `access` says: a `TypeError` at run time when
/// it is `null` or `undefined` (whatever its static type, as in
/// JavaScript). Values that are never (literals, new objects) are left as
/// they are.
pub(crate) fn deref(obj: hir::Expr, access: hir::Access) -> hir::Expr {
    let fresh = matches!(
        obj.kind,
        ExprKind::New { .. }
            | ExprKind::ArrayLit(_)
            | ExprKind::ObjectLit { .. }
            | ExprKind::Concat(_)
            | ExprKind::Closure { .. }
            | ExprKind::DictNew(_)
            | ExprKind::Const(hir::Const::Str(_))
            | ExprKind::Deref { .. }
    );
    if fresh || !obj.ty.is_reference() || obj.ty.is_nullish() {
        return obj;
    }
    let (ty, span) = (obj.ty, obj.span);
    mk(
        ExprKind::Deref {
            expr: Box::new(obj),
            access,
        },
        ty,
        span,
    )
}
