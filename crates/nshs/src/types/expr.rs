//! Expression checking.

pub(crate) mod adapter;
pub(crate) mod assign;
pub(crate) mod call;
pub(crate) mod class_objects;
pub(crate) mod coerce;
pub(crate) mod fn_methods;
pub(crate) mod indexed;
pub(crate) mod literal;
pub(crate) mod member;
pub(crate) mod open;
pub(crate) mod ops;
mod ordered;

use literal::{several_literals, tuple_targets};
use ops::logical_bool;

use crate::{
    diagnostics::{codes, Diagnostic, Severity, Span},
    hir,
    hir::{Const, ExprKind, Lit, Place, Ty},
    syntax::ast,
    types::{
        builtin_args::gives_operands,
        hir_build::{error_expr, mk, seq},
        narrow::NKey,
        Binding, Checker, FnCtx,
    },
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
        if let Some(target) = expected.filter(|_| self.module.generic_ctors) {
            if let Some(maker) = self.generic_maker(ctx, e, target) {
                return self.check_expr(ctx, &maker, None);
            }
        }
        let keep = std::mem::take(&mut self.keep_literals)
            || wants_literal(expected)
            || self.infer_literals;
        let keep_unions = std::mem::take(&mut self.keep_literal_unions);
        // (Branches keep their literals for a union of them to be kept.)
        let saved = std::mem::replace(&mut self.literal_ctx, keep || keep_unions);
        let missing_ok = std::mem::take(&mut self.missing_ok);
        let expected = expected.map(Ty::flat);
        self.index_missing_ok = missing_ok && matches!(e.kind, ast::ExprKind::Index { .. });
        self.ident_missing_ok = (missing_ok && matches!(e.kind, ast::ExprKind::Ident(_)))
            .then(|| expected.unwrap_or(Ty::Unknown));
        self.dict_missing_ok = missing_ok
            && matches!(
                e.kind,
                ast::ExprKind::Member { .. } | ast::ExprKind::Index { .. }
            );
        // (Type arguments may name local variables: `signal<keyof typeof
        // ranges>(...)`.)
        let typeof_args = match &e.kind {
            ast::ExprKind::Call { type_args, .. } | ast::ExprKind::New { type_args, .. } => {
                type_args.iter().any(crate::types::typeops::has_typeof)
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
        if crate::types::hirwalk::expr_has_effect(&x) {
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
        let fresh = self.fresh_literal(ctx, e) || self.inferred_literal_field(ctx, e, &x);
        let widen = fresh && !(several && keep_unions);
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

    /// Whether `e`, checked as `read`, is a `readonly` field that has the
    /// type of its literal initializer (`readonly kind = "a"`): it widens as
    /// a `const` does (`let k = x.kind`).
    fn inferred_literal_field(&self, ctx: &FnCtx, e: &ast::Expr, read: &hir::Expr) -> bool {
        let ast::ExprKind::Member {
            object, property, ..
        } = &e.kind
        else {
            return false;
        };
        if !read.ty.is_literal() {
            return false;
        }
        let class = match (&read.kind, &object.kind) {
            (ExprKind::Load(Place::Field { class, field, .. }), _) => {
                self.classes[class.0 as usize].fields[*field as usize].set_by
            }
            (ExprKind::Load(Place::Global(_)), ast::ExprKind::Ident(id)) => {
                let Some(Binding::Class(c)) = self.lookup(ctx, &id.name) else {
                    return false;
                };
                match self.classes[c].statics.get(&property.name) {
                    Some(&crate::types::class::StaticMember::Field { owner, .. }) => owner,
                    _ => return false,
                }
            }
            _ => return false,
        };
        self.classes[class].item != usize::MAX
            && (self.class_decl(class).fields.iter())
                .any(|f| f.name.name == property.name && f.ty.is_none())
    }

    /// Whether `e` is a fresh literal, whose literal type widens where no
    /// literal type is expected.
    pub(crate) fn fresh_literal(&self, ctx: &FnCtx, e: &ast::Expr) -> bool {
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
                        || self.on_demand_types.contains_key(&id)
                        || declared.is_some_and(|d| d.widened() == d)
                }
                Some(_) => false,
                // (One of a function around this one.)
                None => {
                    let of = |c: &FnCtx| {
                        let mut scopes = c.scopes.iter().rev();
                        let Binding::Local { id: l, .. } = scopes.find_map(|s| s.get(&id.name))?
                        else {
                            return Some(false);
                        };
                        let declared = c.locals[l.0 as usize].ty;
                        Some(c.const_locals.contains_key(l) || declared.widened() == declared)
                    };
                    (self.outer.iter().rev().find_map(of))
                        .or_else(|| self.widens_around_class(ctx, &id.name))
                        .unwrap_or(false)
                }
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
        // (What is computed of an argument is not one.)
        if self.converts_any && !gives_operands(e) {
            return self.converting(false, |c| c.check_expr_inner(ctx, e, expected));
        }
        self.in_loop = ctx.labels.iter().any(|l| l.is_loop);
        if ctx.probing && !ctx.evolving.is_empty() {
            self.evolve(ctx, e);
        }
        let span = e.span;
        // (`const m: Record<string, T> = Object.create(null)`: a dictionary
        // of the type, as `{}` is.)
        if expected.is_some_and(|t| t.dict_value().is_some() || t.is_structural())
            && self.is_bare_object(ctx, e)
        {
            let kind = ast::ExprKind::Object(Vec::new());
            return self.check_expr(ctx, &ast::Expr { kind, span }, expected);
        }
        if let Some(e) = self.strip_global_this(ctx, e, false) {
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
            ast::ExprKind::Later(values) => self.later_value(ctx, values, expected, span),
            ast::ExprKind::IfDefined(x) => self.check_expr(ctx, x, expected),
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
                if matches!(expr.kind, ast::ExprKind::ConstAssert(_)) {
                    let x = self.check_expr(ctx, expr, None);
                    let _ = self.coerce(x.clone(), target);
                    return x;
                }
                // An object literal: checked against the type, of which its
                // properties keep their own types (as in TypeScript, where
                // `satisfies` only gives the context).
                if let Some(own) = self.satisfying(ctx, expr, target) {
                    return self.check_expr_coerce(ctx, expr, own);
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
            // (Compiled when parsed, see `crate::syntax::jsx`.)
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
            ast::ExprKind::Update {
                op,
                prefix,
                asserted,
                target,
            } => {
                let increment = *op == ast::UpdateOp::Inc;
                if *asserted {
                    self.update_asserted(ctx, target, increment, *prefix, span)
                } else {
                    self.update(ctx, target, increment, *prefix, span)
                }
            }
            // `?.` links are resolved by `optional_chain` (they occur only in
            // a `Chain`).
            ast::ExprKind::Call {
                callee,
                type_args,
                args,
                ..
            } => {
                if let Some(new) = self.called_class(ctx, callee, type_args, args) {
                    return self.check_expr(ctx, &new, expected);
                }
                // An arrow function called at once (`(() => { ... })()`)
                // returns the expected type, as TypeScript types its result
                // in context.
                // (One that makes a generic function: that function type of a
                // union, not the union.)
                let made = |t: Ty| match &callee.kind {
                    ast::ExprKind::Lambda(l)
                        if l.inferred_name.as_deref() == Some(ast::GENERIC_VALUE) =>
                    {
                        Some(t.non_null()).filter(|t| t.signature().is_some())
                    }
                    _ => Some(t),
                };
                if let (ast::ExprKind::Lambda(lam), Some(t), true) =
                    (&callee.kind, expected.and_then(made), args.is_empty())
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
                let made = match self.tuple_spread_literal(ctx, items, expected, span) {
                    None => self.fixed_array_literal(ctx, items, expected, span),
                    made => made,
                };
                match made {
                    Some(x) => x,
                    None => self.spread_array(ctx, items, expected, span),
                }
            }
            ast::ExprKind::Array(items) if !tuple_targets(expected, items.len()).is_empty() => {
                self.check_tuple_literal(ctx, items, expected, span)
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
                self.check_yield(ctx, arg.as_deref(), *delegate, expected, span)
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
                    "`super` can only be used as `super(...)` or `super.member`",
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
                match self.builtin_instance_test(ctx, expr, class) {
                    Some(test) => self.check_expr(ctx, &test, expected),
                    None => self.check_instanceof(ctx, expr, class, span),
                }
            }
            ast::ExprKind::InstanceOfExpr { expr, rhs } => {
                let x = self.check_expr(ctx, expr, None);
                self.instanceof_value(ctx, x, rhs, span)
            }
            ast::ExprKind::Member {
                object, property, ..
            } => {
                let expected = expected.map(|t| (span, t));
                let saved = std::mem::replace(&mut self.call_expected, expected);
                let read = self.check_member_expr(ctx, ast_expr, object, property, span);
                self.call_expected = saved;
                read
            }
            ast::ExprKind::Index { object, index, .. } => {
                let missing_ok = std::mem::take(&mut self.index_missing_ok);
                self.dict_missing_ok = false;
                if let Some(e) = self.enum_index(ctx, e) {
                    return self.check_expr(ctx, &e, expected);
                }
                let obj = self.check_expr(ctx, object, None);
                let obj = match object.kind {
                    ast::ExprKind::Object(_)
                    | ast::ExprKind::ObjectComputed(_)
                    | ast::ExprKind::ConstAssert(_) => {
                        match self.literal_lookup(ctx, obj, object, index, span) {
                            Ok(value) => return value,
                            Err(obj) => obj,
                        }
                    }
                    _ => obj,
                };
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
            ast::ExprKind::ImportMeta(url) => {
                let name = ast::Ident {
                    name: "url".into(),
                    span,
                };
                let ex = |kind| ast::Expr { kind, span };
                let url = ex(ast::ExprKind::Str(url.clone()));
                let meta = ex(ast::ExprKind::Object(vec![(name, url)]));
                self.check_expr(ctx, &meta, expected)
            }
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
        // (`String`, a function with properties, where these may be asked
        // for.)
        if let Some(expected) = expected.filter(|t| t.is_dynamic()) {
            if let Some(i) = self.function_namespace(ctx, id.name.as_str()) {
                let value = self.prelude_object(ctx, i, span);
                return self.coerce(value, expected);
            }
        }
        // A generic function as a value: its type arguments come
        // from the expected function type.
        if let Some(Binding::Func(f)) = self.resolve_name(ctx, &id.name) {
            if !self.funcs[f.0 as usize].type_params.is_empty() {
                return self.generic_value(f, &[], expected, span);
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
        self.ident(ctx, id)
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
                        Some(inst) => self.class_as_value(ctx, inst, span),
                        None => error_expr(span),
                    };
                }
                _ => {}
            }
        }
        // (A method, or a local function that captures variables.)
        if let ast::ExprKind::Member {
            object,
            property,
            optional: false,
        } = &expr.kind
        {
            let (of, _) = self.speculate(|c| c.check_expr(ctx, object, None).ty);
            let method = self.class_index(of).and_then(|c| {
                let mut methods = self.classes[c].generic_methods.iter();
                let named = methods.find(|m| m.name == property.name && !m.is_static);
                Some((c, named?.clone()))
            });
            if let Some((class, g)) = method {
                let types = type_args.iter().map(|t| self.resolve_type_in(ctx, t));
                let types: Vec<Ty> = types.collect();
                let object = self.check_expr(ctx, object, None);
                let name = &self.class_decl(g.owner).methods[g.mi].name.name;
                self.check_access(ctx, g.access, g.owner, name, span);
                return self.generic_method_of(object, (class, &g), Ok(types), span);
            }
        }
        self.error(
            codes::TYPE_MISMATCH,
            "type arguments can only be given to a generic function or class here",
            span,
        );
        error_expr(span)
    }

    /// Checks a class expression: the class value.
    fn check_class_expr(&mut self, ctx: &mut FnCtx, qualified: &str, span: Span) -> hir::Expr {
        let Some(Binding::Class(c)) = self.module_scope.get(qualified).copied() else {
            return error_expr(span);
        };
        self.bind_class_captures(ctx, c);
        self.class_as_value(ctx, c, span)
    }

    /// Whether `e` is `Object.create(null)`.
    fn is_bare_object(&self, ctx: &FnCtx, e: &ast::Expr) -> bool {
        let ast::ExprKind::Call { callee, args, .. } = &e.kind else {
            return false;
        };
        let ast::ExprKind::Member {
            object, property, ..
        } = &callee.kind
        else {
            return false;
        };
        let of_null = matches!(
            args[..],
            [ast::Expr {
                kind: ast::ExprKind::Null,
                ..
            }]
        );
        let object = matches!(&object.kind, ast::ExprKind::Ident(id) if id.name == "Object")
            && matches!(
                self.lookup(ctx, "Object"),
                None | Some(Binding::Namespace(_))
            );
        of_null && property.name == "create" && object
    }

    /// Checks `expr as T`.
    fn check_as(
        &mut self,
        ctx: &mut FnCtx,
        expr: &ast::Expr,
        ty: &ast::TypeExpr,
        span: Span,
    ) -> hir::Expr {
        let mut target = self.resolve_type_in(ctx, ty);
        // (An argument that is converted: from what it is.)
        if self.converts_any {
            let of = self.speculate(|c| c.check_expr(ctx, expr, None).ty).0;
            if of == Ty::Any && target != Ty::Error {
                return self.check_expr(ctx, expr, None);
            }
        }
        if !target.is_dynamic() {
            if let Some(literal) = self.literal_in_cast(ctx, expr) {
                if let Some(object) = self.literal_cast(ctx, literal, target) {
                    return object;
                }
            }
        }
        let bare = ast::Expr {
            kind: ast::ExprKind::Object(Vec::new()),
            span: expr.span,
        };
        let dictionary = target.dict_value().is_some() || target.is_structural();
        let expr = match dictionary && self.is_bare_object(ctx, expr) {
            true => &bare,
            false => expr,
        };
        // A function that returns something said to return `never` (`f as
        // never as (p: P) => never`): it does return, as in TypeScript.
        if target.signature().is_some_and(|(_, ret)| ret == Ty::Never) {
            let mut of = expr;
            while let ast::ExprKind::As { expr, .. } | ast::ExprKind::NonNull(expr) = &of.kind {
                of = expr;
            }
            let (of, _) = self.speculate(|c| c.check_expr(ctx, of, Some(target)).ty);
            if of.signature().is_none_or(|(_, ret)| ret != Ty::Never) {
                let (params, _) = target.signature().expect("a function type");
                target = Ty::func_rest(params.to_vec(), Ty::Any, target.has_rest());
            }
        }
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
        } else if let Some(class) = self.constructor_as(ctx, expr, target) {
            class
        } else if self.elements(target).is_some()
            && matches!(
                expr.kind,
                ast::ExprKind::Array(_) | ast::ExprKind::Call { .. }
            )
        {
            // (An array of other elements, of which some are the target's,
            // `[...map] as [string, string][]`: likewise.)
            let (x, diags) = self.speculate(|c| c.check_expr(ctx, expr, Some(target)));
            let (other, failed) = match diags.has_errors() {
                true => self.speculate(|c| c.check_expr(ctx, expr, None)),
                false => (error_expr(span), Default::default()),
            };
            if !diags.has_errors() || failed.has_errors() {
                self.diags.extend(diags);
                x
            } else {
                self.diags.extend(failed);
                other
            }
        } else {
            self.check_expr(ctx, expr, Some(target))
        };
        if let (Some(_), Some(elems)) = (x.ty.elem(), crate::types::typeops::tuple_elems(target)) {
            if elems.is_empty() && x.ty == Ty::array(Ty::Never) {
                return x;
            }
            return self.array_as_tuple(ctx, x, target, elems, span);
        }
        // (`chunk as R` in an instance with `R = never`, of which there is no
        // value.)
        let written = matches!(ty, ast::TypeExpr::Named(name) if name.name == "never");
        if target == Ty::Never && !written && !matches!(x.ty, Ty::Never | Ty::Error) {
            let message = "no value is of the type `never` this is said to be of";
            return self.fail_as(ctx, x, target, message, span);
        }
        // (`x as T` in an instance with `T = void`: whatever it is, it is not
        // used, as when an `any` is assigned to one.)
        if x.ty.is_dynamic() && matches!(target, Ty::Void | Ty::Undefined) {
            let any = self.coerce(x, Ty::Any);
            return self.coerce(any, target);
        }
        self.converted_in_place(ctx, x, target, |c, x| c.as_cast(x, target, span))
    }

    /// `x as [A, B]` of an array: the same array when tuples of the type are
    /// arrays of such elements, else a tuple of its elements.
    fn array_as_tuple(
        &mut self,
        ctx: &mut FnCtx,
        x: hir::Expr,
        target: Ty,
        elems: Vec<Ty>,
        span: Span,
    ) -> hir::Expr {
        let elem = x.ty.elem().expect("an array");
        let fits = |e: Ty| {
            elem.is_dynamic()
                || e.widened() == elem.widened()
                || elem.members().iter().any(|m| m.widened() == e.widened())
        };
        if let Some(array) = target.tuple_array() {
            let of = array.elem().expect("an array");
            let same = of.is_reference() == elem.is_reference()
                && (elem.is_reference() || of.repr() == elem.repr());
            if same && elems.iter().all(|&e| fits(e) || e.is_reference()) {
                // (Elements that may be of other types are checked.)
                let known = elems.iter().all(|&e| self.same_repr_subtype(elem, e));
                if known || elem.is_prim_elem() || !self.castable(target) {
                    return seq(Vec::new(), x, target, span);
                }
                let any = self.coerce(x, Ty::Any);
                return self.cast_dynamic(any, target);
            }
        }
        let mut stmts = Vec::new();
        let array = self.bind_temp(ctx, x, &mut stmts);
        let expr = |kind| ast::Expr { kind, span };
        let items = (elems.iter().enumerate())
            .map(|(i, ty)| {
                let index = || Box::new(crate::types::destructure::number(i, span));
                let element = expr(ast::ExprKind::Index {
                    object: Box::new(array.clone()),
                    index: index(),
                    optional: false,
                });
                let element = expr(ast::ExprKind::As {
                    expr: Box::new(element),
                    ty: ast::TypeExpr::Internal(ty.to_raw(), span),
                });
                if !ty.has_member(Ty::Undefined) {
                    return element;
                }
                // (It may be shorter.)
                let length = crate::types::destructure::member(&array, "length", span);
                expr(ast::ExprKind::Cond {
                    cond: Box::new(expr(ast::ExprKind::Binary {
                        op: ast::BinaryOp::Lt,
                        lhs: index(),
                        rhs: Box::new(length),
                    })),
                    then: Box::new(element),
                    else_: Box::new(crate::types::destructure::name_expr("undefined", span)),
                })
            })
            .collect();
        let tuple = self.check_expr_coerce(ctx, &expr(ast::ExprKind::Array(items)), target);
        seq(stmts, tuple, target, span)
    }

    /// `convert(x)`, which may make a new array of an `any` value: the variable
    /// or property `x` is read from holds that then, so that what is written to
    /// one is there in the other.
    pub(crate) fn converted_in_place(
        &mut self,
        ctx: &mut FnCtx,
        x: hir::Expr,
        target: Ty,
        convert: impl FnOnce(&mut Self, hir::Expr) -> hir::Expr,
    ) -> hir::Expr {
        let copies = |t: Ty| matches!(t.kind(), hir::TyKind::Array(e) if !e.is_reference());
        // (An argument is converted for what is called only.)
        let given = self.converts_any;
        if x.ty != Ty::Any || given || !target.members().into_iter().any(copies) {
            return convert(self, x);
        }
        let span = x.span;
        let mut stmts = Vec::new();
        /// Where the value is read from.
        enum From {
            Place(Place),
            /// The object and the name of the property.
            Property(Vec<hir::Expr>),
        }
        let from = match x.kind {
            ExprKind::Load(
                place @ (Place::Local(_)
                | Place::Global(_)
                | Place::CaptureSlot(_)
                | Place::CaptureBox(_)
                | Place::CaptureCell(_)),
            ) => From::Place(place),
            ExprKind::InstPrim {
                op: hir::InstPrim::ReflectProp,
                args,
            } => From::Property(
                (args.into_iter())
                    .map(|a| self.temp(ctx, a, &mut stmts))
                    .collect(),
            ),
            kind => return convert(self, mk(kind, Ty::Any, span)),
        };
        let read = match &from {
            From::Place(place) => mk(ExprKind::Load(place.clone()), Ty::Any, span),
            From::Property(args) => self.any_prim(hir::InstPrim::ReflectProp, args.clone(), span),
        };
        let before = self.temp(ctx, read, &mut stmts);
        let after = convert(self, before.clone());
        if after.ty == Ty::Error {
            return after;
        }
        let ty = after.ty;
        let after = self.temp(ctx, after, &mut stmts);
        let as_any = |c: &mut Self, x: &hir::Expr| c.coerce(x.clone(), Ty::Any);
        let (lhs, rhs) = (as_any(self, &before), as_any(self, &after));
        let value = as_any(self, &after);
        let write = match from {
            From::Place(place) => {
                let value = Box::new(value);
                mk(ExprKind::Assign { place, value }, Ty::Any, span)
            }
            From::Property(mut args) => {
                args.push(value);
                self.any_prim(hir::InstPrim::ReflectSet, args, span)
            }
        };
        stmts.push(hir::Stmt::If {
            cond: mk(
                ExprKind::ValueEq {
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                    equal: false,
                },
                Ty::Bool,
                span,
            ),
            then: vec![hir::Stmt::Expr(write)],
            else_: Vec::new(),
        });
        seq(stmts, after, ty, span)
    }

    /// `x instanceof Array` and `x instanceof Function`, whose instances are
    /// of no class here, as `Array.isArray(x)` and `typeof x ===
    /// "function"`.
    pub(crate) fn builtin_instance_test(
        &mut self,
        ctx: &mut FnCtx,
        expr: &ast::Expr,
        class: &ast::Ident,
    ) -> Option<ast::Expr> {
        if !matches!(&*class.name, "Array" | "Function") {
            return None;
        }
        let shadowed = matches!(
            self.lookup(ctx, &class.name),
            Some(
                Binding::Class(_)
                    | Binding::Local { .. }
                    | Binding::Captured(_)
                    | Binding::Global { .. }
            )
        );
        if shadowed {
            return None;
        }
        let span = expr.span;
        let e = |kind| ast::Expr { kind, span };
        Some(e(if class.name == "Array" {
            let ident = |name: &str| ast::Ident {
                name: name.to_string(),
                span,
            };
            ast::ExprKind::Call {
                callee: Box::new(e(ast::ExprKind::Member {
                    object: Box::new(e(ast::ExprKind::Ident(ident("Array")))),
                    property: ident("isArray"),
                    optional: false,
                })),
                type_args: Vec::new(),
                args: vec![expr.clone()],
                optional: false,
            }
        } else {
            let tag = e(ast::ExprKind::Unary {
                op: ast::UnaryOp::TypeOf,
                expr: Box::new(expr.clone()),
            });
            ast::ExprKind::Binary {
                op: ast::BinaryOp::Eq,
                lhs: Box::new(tag),
                rhs: Box::new(e(ast::ExprKind::Str("function".into()))),
            }
        }))
    }

    /// Checks `expr instanceof C` with `C` a (possibly dotted) name.
    fn check_instanceof(
        &mut self,
        ctx: &mut FnCtx,
        expr: &ast::Expr,
        class: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        // (A class that decides itself, `static [Symbol.hasInstance](x)`.)
        let own = ast::Ident {
            name: "@@hasInstance".into(),
            span,
        };
        if let Some(Binding::Class(c)) = self.lookup(ctx, &class.name) {
            if self.classes[c].statics.contains_key(&own.name) {
                let args = std::slice::from_ref(expr);
                return self.static_call(ctx, c, &own, &[], args, span);
            }
        }
        // (Every object and function is one of `Object`.)
        let found = self.lookup(ctx, &class.name);
        if class.name == "Object" && (found.is_none() || found == self.prelude_get("Object")) {
            let ex = |kind| ast::Expr { kind, span };
            let callee = ast::ExprKind::Member {
                object: Box::new(ex(ast::ExprKind::Ident(class.clone()))),
                property: ast::Ident {
                    name: "__isObject".into(),
                    span,
                },
                optional: false,
            };
            let call = ast::ExprKind::Call {
                callee: Box::new(ex(callee)),
                type_args: Vec::new(),
                args: vec![expr.clone()],
                optional: false,
            };
            return self.check_expr(ctx, &ex(call), None);
        }
        let x = self.check_expr(ctx, expr, None);
        let direct_class = if !class.name.contains('.') {
            match self.resolve_name(ctx, &class.name) {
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
        let x = crate::types::hir_build::possible(x);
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
        self.as_it_is(x, &mut |c, x| c.is_instance(ctx, x, target, span))
    }

    /// Whether `x` is an instance of class `target`.
    fn is_instance(
        &mut self,
        ctx: &mut FnCtx,
        x: hir::Expr,
        target: usize,
        span: Span,
    ) -> hir::Expr {
        // A generic class: a test for each of its instantiations
        // among the members of the operand's type (`v instanceof
        // Promise` on `Promise<number> | string`), if one says enough.
        let members = x.ty.members();
        if !self.classes[target].type_params.is_empty()
            && !x.ty.is_dynamic()
            && !(members.iter()).any(|&m| self.may_hold_instance(m, target, span))
        {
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
        if let Some(import) = id.name.strip_prefix(ast::RUN_MODULE) {
            return self.module_runs(import, span);
        }
        let found = self.resolve_name(ctx, &id.name);
        if found.is_none() && id.name == "globalThis" {
            // (Itself: the object of the properties programs add.)
            return self.ident(ctx, &ast::Ident::prelude("__globalObject", span));
        }
        match found {
            Some(Binding::Local { id: local, .. }) => {
                let missing_ok = std::mem::take(&mut self.ident_missing_ok);
                let ty = ctx.locals[local.0 as usize].ty;
                let e = mk(ExprKind::Load(Place::Local(local)), ty, span);
                // (`x: never`, for what is not of any type it could have.)
                let e = match ty {
                    Ty::Never => mk(
                        ExprKind::Impossible(Box::new(hir::Expr { ty: Ty::Any, ..e })),
                        ty,
                        span,
                    ),
                    _ => e,
                };
                // (`let x;` is `undefined` until assigned.)
                let slot = crate::types::evolve::Slot::Local(local);
                if ctx.narrow.contains_key(&NKey::Unassigned(slot))
                    && !self.evolving_unset(ctx, slot)
                {
                    self.error(
                        codes::UNINITIALIZED,
                        format!("`{}` is used before being assigned", id.name),
                        span,
                    );
                }

                match self.narrowed(ctx, &NKey::Local(local)) {
                    Some(t)
                        if !ctx.locals[local.0 as usize].boxed
                            || !ctx.assigned.by_closure(&id.name) =>
                    {
                        self.narrow_expr(e, t)
                    }
                    // (Closures may assign it: checked when read, as a module
                    // variable is; read as declared where `undefined` is
                    // expected, `v ?? d`.)
                    Some(_) if missing_ok.is_some_and(|to| self.can_coerce_to(e.ty, to)) => e,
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
            Some(Binding::Func(f)) if !self.passing_this && self.takes_this(f) => {
                let name = self.value_of_this_function(f);
                let value = ast::Expr {
                    kind: ast::ExprKind::Ident(ast::Ident { name, span }),
                    span,
                };
                self.check_expr(ctx, &value, None)
            }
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
                        self.global_type_on_demand(global, !self.param_default)
                    } else {
                        None
                    }
                });
                let slot = crate::types::evolve::Slot::Global(global);
                let unset = ctx.narrow.contains_key(&NKey::Unassigned(slot))
                    && self.evolving_unset(ctx, slot);
                let known = known.map(|t| match unset {
                    true => self.globals[global.0 as usize].ty.unwrap_or(t),
                    false => t,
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
            Some(Binding::Enum(e)) => self.enum_value(ctx, e, span),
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
            Some(Binding::Class(c)) => self.class_as_value(ctx, c, span),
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
                    if let Some(e) = self.global_var_named(ctx, id, false) {
                        return self.check_expr(ctx, &e, None);
                    }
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
        // (Generated code has no place.)
        if span.end == 0 || self.module.prelude_files.contains(&span.file) {
            return;
        }
        let p1 = code.starts_with("NSHS-P1");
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
