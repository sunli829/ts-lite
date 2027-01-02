//! Members, elements and entries read.

use super::{literal::keeps_declared_literals, ops::str_literal_as_string, wants_literal};
use crate::{
    diagnostics::{
        codes,
        names::{array_index, getter, number_text},
        Diagnostic, Span,
    },
    hir,
    hir::{Const, ExprKind, Lit, Place, Ty},
    syntax::ast,
    types::{
        class::StaticMember,
        hir_build::{error_expr, mk, seq},
        narrow::NKey,
        prelude::PreludeFn,
        Binding, Checker, FnCtx,
    },
};

/// A read of an array element: as it is (a slot out of range or not
/// assigned yet is `undefined`, as in JavaScript, whatever the type).
pub(crate) fn checked_elem(read: hir::Expr) -> hir::Expr {
    read
}

/// `(o as any)[k] as ty`.
pub(super) fn run_time_property(o: &ast::Expr, k: &ast::Expr, ty: Ty, span: Span) -> ast::Expr {
    let ex = |kind| ast::Expr { kind, span };
    let as_type = |x, ty: Ty| {
        ex(ast::ExprKind::As {
            expr: Box::new(x),
            ty: ast::TypeExpr::Internal(ty.to_raw(), span),
        })
    };
    let read = ex(ast::ExprKind::Index {
        object: Box::new(as_type(o.clone(), Ty::Any)),
        index: Box::new(k.clone()),
        optional: false,
    });
    as_type(read, ty)
}

/// `last` of `chain`, `k === "a" ? .. : k === "b" ? .. : last` with at most
/// `tests` tests.
fn last_read(chain: &mut hir::Expr, tests: usize) -> &mut hir::Expr {
    if tests == 0 || !matches!(chain.kind, ExprKind::Cond { .. }) {
        return chain;
    }
    match &mut chain.kind {
        ExprKind::Cond { else_, .. } => last_read(else_, tests - 1),
        _ => unreachable!("a conditional"),
    }
}

impl Checker<'_> {
    /// `value`, or `missing` (of the same type) for a `key` that is
    /// `undefined` or `null`.
    pub(super) fn unless_missing(
        &mut self,
        key: hir::Expr,
        missing: hir::Expr,
        value: hir::Expr,
    ) -> hir::Expr {
        let (ty, span) = (value.ty, value.span);
        let test = self.null_compare(key, hir::TypeTest::Nullish, true, span);
        let kind = ExprKind::Cond {
            cond: Box::new(test),
            then: Box::new(missing),
            else_: Box::new(value),
        };
        mk(kind, ty, span)
    }

    /// Has `read`, of the last property `key` may name, give `undefined` for
    /// a `key` that is missing (`undefined as K`) and names nothing. (Not read
    /// by name, whose call would slow down the loop around it.)
    fn read_unless_missing(&mut self, key: hir::Expr, read: &mut hir::Expr) {
        let (ty, span) = (read.ty, read.span);
        if !ty.holds_missing() {
            return;
        }
        let none = mk(ExprKind::Const(Const::Undefined), ty, span);
        let last = std::mem::replace(read, none);
        let none = self.missing_value(ty, span);
        *read = self.unless_missing(key, none, last);
    }

    /// The value of the first of `others` whose test holds, or `last`.
    pub(super) fn one_of(
        &mut self,
        ctx: &mut FnCtx,
        others: Vec<(ast::Expr, hir::Expr)>,
        last: hir::Expr,
        span: Span,
    ) -> hir::Expr {
        let mut value = last;
        for (test, then) in others.into_iter().rev() {
            let cond = self.check_expr(ctx, &test, None);
            let (then, else_, ty) = if then.ty == value.ty {
                let ty = then.ty;
                (then, value, ty)
            } else {
                match self.unify_branches(then, value, span) {
                    Some(v) => v,
                    None => return error_expr(span),
                }
            };
            let kind = ExprKind::Cond {
                cond: Box::new(cond),
                then: Box::new(then),
                else_: Box::new(else_),
            };
            value = mk(kind, ty, span);
        }
        value
    }

    /// Checks `object.property`.
    pub(super) fn check_member_expr(
        &mut self,
        ctx: &mut FnCtx,
        ast_expr: &ast::Expr,
        object: &ast::Expr,
        property: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        if let Some(n) = Self::rest_length(ctx, object, &property.name) {
            return mk(ExprKind::Const(Const::I32(n as i32)), Ty::I32, span);
        }
        let missing_ok = std::mem::take(&mut self.dict_missing_ok);
        if matches!(object.kind, ast::ExprKind::Super) {
            return self.super_property(ctx, property, span);
        }
        if let Some(e) = self.class_prototype(ctx, object, property, span) {
            return e;
        }
        if let Some(e) = self.prototype_method(ctx, object, property, span) {
            return e;
        }
        if let Some(e) = self.static_member(ctx, object, property, span) {
            if let Some((key @ NKey::Field(..), _)) = self.path_of(ctx, ast_expr) {
                if let Some(t) = self.narrowed(ctx, &key) {
                    return self.narrow_path_read(ctx, &key, e, t);
                }
            }
            return e;
        }
        let obj = self.check_expr(ctx, object, None);
        self.dict_missing_ok = missing_ok;
        let e = self.member_access(ctx, obj, property, span);
        self.dict_missing_ok = false;
        // A narrowed field path (`x.f` after `x.f !== null`).
        if let Some((key @ NKey::Field(..), _)) = self.path_of(ctx, ast_expr) {
            if let Some(t) = self.narrowed(ctx, &key) {
                return self.narrow_path_read(ctx, &key, e, t);
            }
        }
        e
    }

    /// A dynamic operation on `any` values (design doc 11.17): `op` with
    /// the arguments converted to `any`; the result is `any`.
    pub(crate) fn any_prim(
        &mut self,
        op: hir::InstPrim,
        args: Vec<hir::Expr>,
        span: Span,
    ) -> hir::Expr {
        use hir::InstPrim::{ReflectCall, ReflectProp, ReflectSet, ReflectSpread};
        if let [obj, key, ..] = &args[..] {
            if obj.ty.is_dynamic()
                && matches!(op, ReflectProp | ReflectCall | ReflectSpread | ReflectSet)
            {
                self.note_any_property(key, op == ReflectSet, span);
            }
        }
        let args = args.into_iter().map(|a| self.coerce(a, Ty::Any)).collect();
        mk(ExprKind::InstPrim { op, args }, Ty::Any, span)
    }

    /// A string constant (a property name) as an expression.
    pub(crate) fn str_const(name: &str, span: Span) -> hir::Expr {
        mk(ExprKind::Const(Const::Str(name.to_string())), Ty::Str, span)
    }

    /// `obj.name` of an `any` value: read at run time (P2001).
    fn any_member(&mut self, ctx: &mut FnCtx, obj: hir::Expr, name: &str, span: Span) -> hir::Expr {
        self.perf(
            codes::PERF_ANY_ACCESS,
            format!("property `{name}` of an `any` value read at run time"),
            span,
            "give the value a type",
        );
        let key = Self::str_const(name, span);
        if !self.accessors.is_class_method(name) {
            return self.any_prim(hir::InstPrim::ReflectProp, vec![obj, key], span);
        }
        self.any_called.insert(name.to_string());
        self.any_property_or_method(ctx, obj, key, span)
    }

    /// Property `key`, a string or a symbol, of `obj`, an `any` value, which
    /// may be a method, read as a function bound to the object.
    fn any_property_or_method(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        key: hir::Expr,
        span: Span,
    ) -> hir::Expr {
        let mut stmts = Vec::new();
        ctx.scopes.push(Default::default());
        let mut bind = |c: &mut Self, ctx: &mut FnCtx, x| {
            let x = c.bind_temp(ctx, x, &mut stmts);
            c.check_expr(ctx, &x, None)
        };
        let obj = bind(self, ctx, obj);
        let key = bind(self, ctx, key);
        let args = vec![obj.clone(), key.clone()];
        let read = self.any_prim(hir::InstPrim::ReflectProp, args, span);
        let read = bind(self, ctx, read);
        ctx.scopes.pop();
        let args = vec![read, obj, key];
        let value = self.call_prelude_fn_hir(PreludeFn::MethodOr, &[], args, span);
        seq(stmts, value, Ty::Any, span)
    }

    /// Checks `inner!`.
    pub(super) fn check_non_null(
        &mut self,
        ctx: &mut FnCtx,
        inner: &ast::Expr,
        span: Span,
    ) -> hir::Expr {
        let x = match self.pop_non_null(ctx, inner) {
            Some(Ok(last)) => return last,
            Some(Err(x)) => x,
            None => self.check_expr(ctx, inner, None),
        };
        if !x.ty.is_nullable() {
            return x;
        }
        let (t, ty) = (x.ty.non_null(), x.ty);
        let checked = mk(ExprKind::NonNull(Box::new(x)), ty, span);
        self.narrow_expr(checked, t)
    }

    /// `obj.property` for a checked, non-null object.
    pub(crate) fn member_access(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        property: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        let obj = str_literal_as_string(crate::types::hir_build::used(obj));
        if let Some(e) = self.constructor_of(&obj, property, span) {
            return e;
        }
        let obj = match property.name.as_str() {
            "name" | "prototype" => self.as_class_object(obj),
            _ => obj,
        };
        if property.name == "prototype" && !self.in_prelude(span) {
            if obj.ty == Ty::Any {
                return self.any_prototype(obj, span);
            }
            if self.is_class_object(obj.ty) {
                return self.prototype_of(obj, span);
            }
        }
        let obj = if property.name == "length" {
            let obj = self.as_one_array(obj);
            let access = |c: &mut Self, ctx: &mut FnCtx, m| c.member_access(ctx, m, property, span);
            match self.of_each_kind(ctx, obj, span, access) {
                Ok(e) => return e,
                Err(obj) => obj,
            }
        } else {
            obj
        };
        // Any property of `never` (unreachable code) is `never`, as in
        // TypeScript.
        if obj.ty == Ty::Never {
            let span = obj.span;
            return mk(
                ExprKind::Deref {
                    expr: Box::new(obj),
                    access: hir::Access::Read(property.name.clone()),
                },
                Ty::Never,
                span,
            );
        }
        if obj.ty == Ty::Any {
            return self.any_member(ctx, obj, &property.name, span);
        }
        if obj.ty.is_dynamic() {
            self.diags.push(
                Diagnostic::error(
                    codes::NO_PROPERTY,
                    format!("`{}` cannot be read from `{}`", property.name, obj.ty),
                )
                .with_span(property.span)
                .with_help("narrow the value first, e.g. with `typeof` or `instanceof`"),
            );
            return error_expr(span);
        }
        if let Some(v) = obj.ty.dict_value() {
            let key = mk(
                ExprKind::Const(hir::Const::Str(property.name.clone())),
                Ty::Str,
                property.span,
            );
            let missing_ok = std::mem::take(&mut self.dict_missing_ok);
            return self.dict_read(obj, key, v, missing_ok, span);
        }
        {
            {
                let obj = match obj.ty.is_nullable() {
                    true => self.assumed(ctx, obj),
                    false => obj,
                };
                if obj.ty.is_nullable() && !obj.ty.is_nullish() {
                    self.diags.push(
                        Diagnostic::error(
                            codes::TYPE_MISMATCH,
                            format!(
                                "the value may be `{}` (its type is `{}`)",
                                obj.ty.nullish_part(),
                                obj.ty
                            ),
                        )
                        .with_span(obj.span)
                        .with_help("check it first, or use `?.` or `!`"),
                    );
                    return error_expr(span);
                }
                if let Some(e) = self.function_property(&obj, &property.name, span) {
                    return e;
                }
                if let Some(e) = self.function_method_value(ctx, &obj, property, span) {
                    return e;
                }
                if let Some(class) = self.class_index(obj.ty) {
                    return self.field_read(ctx, obj, class, property, span);
                }
                let mut obj = obj;
                if let Some((array, fields)) = obj.ty.array_ext() {
                    if let Some(f) = fields.iter().find(|f| f.0 == property.name) {
                        return self.ext_read(obj, &property.name, f.1, span);
                    }
                    obj.ty = array;
                }
                if property.name == "length" {
                    // (One stored as an array may be used as one of any
                    // length: `const xs: number[] = pair; xs.push(3)`.)
                    if let Some(array) = obj.ty.tuple_array() {
                        let mut obj = obj;
                        obj.ty = array;
                        return mk(ExprKind::ArrayLen(Box::new(obj)), Ty::I32, span);
                    }
                    if let Some(elems) = crate::types::typeops::tuple_elems(obj.ty) {
                        let n = mk(
                            ExprKind::Const(hir::Const::I32(elems.len() as i32)),
                            Ty::I32,
                            span,
                        );
                        return seq(vec![hir::Stmt::Expr(obj)], n, Ty::I32, span);
                    }
                }
                if obj.ty.is_structural() {
                    // A method as a value (`login.set`): bound to the object.
                    if let Some(m) = self.members_of(obj.ty) {
                        if let Some((_, params, ret)) =
                            m.methods.iter().find(|x| x.0 == property.name).cloned()
                        {
                            if !m.overloads.contains_key(&property.name) {
                                let rest = m.rest_methods.contains(&property.name);
                                return self.bound_iface_method(
                                    ctx, obj, property, params, ret, rest, span,
                                );
                            }
                        }
                    }
                    if let Some(value) = self.json_property(ctx, obj.ty, property, span) {
                        return value;
                    }
                    if let Some(e) = self.iface_field_read(obj, property, span) {
                        return e;
                    }
                    return error_expr(span);
                }
                // A field common to all members of a union of objects.
                if let Some(common) = self.union_common(obj.ty) {
                    let shared = self.fields_of(common).unwrap_or_default();
                    if shared.iter().any(|f| f.0 == property.name) {
                        let obj = self.narrow_expr(obj, common);
                        if let Some(e) = self.iface_field_read(obj, property, span) {
                            return e;
                        }
                        return error_expr(span);
                    }
                    if let Some(plan) = self.find_union_disc_field(obj.ty, &shared, &property.name)
                    {
                        return self.union_disc_field_read(ctx, obj, common, plan, property, span);
                    }
                }
                let obj = match self.match_info_read(ctx, obj, property, span) {
                    Ok(e) => return e,
                    Err(obj) => obj,
                };
                // A property of every member of a union of interfaces and
                // object types, of different types (`Finish | {
                // backgroundColor: string }`): of an object with that property
                // of their union, read by name if need be (P2005). (Not by
                // the member it is, as below: an object that was parsed is of
                // none that can be told.)
                let obj = match self.union_prop_view(obj.ty, &property.name) {
                    Some(view) if self.retypes_to(obj.ty, view) => {
                        let o = self.coerce(obj, view);
                        return self.member_access(ctx, o, property, span);
                    }
                    Some(view) => match self.implicit_open(obj, view) {
                        Ok(o) => return self.member_access(ctx, o, property, span),
                        Err(obj) => obj,
                    },
                    None => obj,
                };
                // A property of every class in a union (with different
                // types): read from the object's class.
                let obj = match self.union_class_dispatch(ctx, obj, span, |this, ctx, member| {
                    this.member_access(ctx, member, property, span)
                }) {
                    Ok(e) => return e,
                    Err(obj) => obj,
                };
                match (obj.ty, property.name.as_str()) {
                    (Ty::Error, _) => error_expr(span),
                    (Ty::Str, "length") => mk(ExprKind::StrLen(Box::new(obj)), Ty::I32, span),
                    (t, "length") if t.elem().is_some() => {
                        mk(ExprKind::ArrayLen(Box::new(obj)), Ty::I32, span)
                    }
                    (t, name) => {
                        if let Some(value) = self.builtin_method_value(ctx, &obj, property, span) {
                            return value;
                        }
                        if let Some(value) = self.json_property(ctx, t, property, span) {
                            return value;
                        }
                        self.error(
                            codes::NO_PROPERTY,
                            format!("type `{t}` has no property `{name}`"),
                            property.span,
                        );
                        error_expr(span)
                    }
                }
            }
        }
    }

    /// `object[index]` on the checked `obj`.
    pub(super) fn index_expr(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        object_span: Span,
        index: &ast::Expr,
        span: Span,
    ) -> hir::Expr {
        let element =
            |c: &mut Self, ctx: &mut FnCtx, m| c.index_expr(ctx, m, object_span, index, span);
        let obj = match self.of_each_kind(ctx, obj, span, element) {
            Ok(e) => return e,
            Err(obj) => obj,
        };
        let obj = match self.index_op_read(ctx, obj, index, span) {
            Ok(e) => return e,
            Err(obj) => obj,
        };
        // The name of a member of an enum used through another name.
        if self.enum_types.contains(&obj.ty) {
            let (of, _) = self.speculate(|c| c.check_expr(ctx, index, None).ty);
            if of.repr().is_numeric() {
                let obj = self.coerce(obj, Ty::Any);
                let name = self.index_expr(ctx, obj, object_span, index, span);
                return self.cast_dynamic(name, Ty::Str);
            }
        }
        if let Some(v) = obj.ty.dict_value() {
            // `d[k]` with `k` the key of `for (const k in d)`: present
            // (unless deleted meanwhile, then a `TypeError` as for `!`).
            let iter_key = match (&obj.kind, &index.kind) {
                (ExprKind::Load(place), ast::ExprKind::Ident(k)) => {
                    ctx.dict_keys.iter().any(|(dp, kn)| {
                        *kn == k.name
                            && match (dp, place) {
                                (hir::Place::Local(a), hir::Place::Local(b)) => a == b,
                                (hir::Place::Global(a), hir::Place::Global(b)) => a == b,
                                _ => false,
                            }
                    })
                }
                _ => false,
            };
            let missing_ok = std::mem::take(&mut self.dict_missing_ok);
            let key = self.check_dict_key(ctx, index);
            return self.dict_read(obj, key, v, missing_ok && !iter_key, span);
        }
        // (In an instance of a generic function: `x[k]` of a `T` that is
        // `unknown` there.)
        if obj.ty.is_dynamic() && obj.ty != Ty::Any && !self.type_env.is_empty() {
            let mut object = obj;
            object.ty = Ty::Any;
            return self.index_expr(ctx, object, object_span, index, span);
        }
        if obj.ty == Ty::Any {
            // `x[k]` of an `any` value: read at run time (P2001).
            let key = self.check_expr(ctx, index, None);
            let key = self.runtime_key(key);
            self.perf(
                codes::PERF_ANY_ACCESS,
                "element or property of an `any` value read at run time".into(),
                span,
                "give the value a type",
            );
            if key.ty.is_numeric() || self.in_prelude(span) {
                return self.any_prim(hir::InstPrim::ReflectProp, vec![obj, key], span);
            }
            self.any_called_by_key = true;
            return self.any_property_or_method(ctx, obj, key, span);
        }
        if obj.ty.is_dynamic() {
            self.diags.push(
                Diagnostic::error(
                    codes::NOT_INDEXABLE,
                    "a value of type `unknown` cannot be indexed",
                )
                .with_span(obj.span)
                .with_help("narrow the value first"),
            );
            self.check_expr(ctx, index, None);
            return error_expr(span);
        }
        self.index_access(ctx, obj, index, object_span, span)
    }

    /// `obj`, when its type is a union of arrays of different elements
    /// (`number[] | string[]`), or of tuples stored as arrays and `[]`, as the
    /// array of any of them it can be used as.
    pub(crate) fn as_one_array(&mut self, obj: hir::Expr) -> hir::Expr {
        let members = obj.ty.members();
        let array = |m: &Ty| m.elem().or_else(|| m.tuple_array()?.elem());
        let Some(elems) = members.iter().map(array).collect::<Option<Vec<Ty>>>() else {
            return obj;
        };
        // (Nothing but their length tells tuples apart.)
        let tuples = members.iter().any(|m| m.is_tuple());
        let elem = Ty::union(elems.iter().copied());
        if elems.len() < 2 || elem == elems[0] && !tuples {
            return obj;
        }
        let any = self.coerce(obj, Ty::Any);
        self.cast_dynamic(any, Ty::readonly_array(elem))
    }

    /// `obj`, when its type is a union of promises, as the promise of any of
    /// their values it can be used as (`Promise<A | B>`): the object may have
    /// been made as another instance, which says nothing of the member it is.
    pub(super) fn as_one_promise(&mut self, obj: hir::Expr) -> hir::Expr {
        if !obj.ty.is_union() {
            return obj;
        }
        let promises = obj.ty.members().into_iter().map(|m| self.promise_elem(m));
        let Some(elems) = promises.collect::<Option<Vec<Ty>>>() else {
            return obj;
        };
        let one = self.promise_of(Ty::union(elems), obj.span);
        let (promise, d) = self.speculate(|c| c.coerce(obj.clone(), one));
        match d.has_errors() {
            true => obj,
            false => {
                self.diags.extend(d);
                promise
            }
        }
    }

    /// `access` to what the members of union type of `obj` have in common,
    /// `length` and elements, when they are of different kinds (`string |
    /// Uint8Array`): that of the one it is. `Err` gives `obj` back.
    pub(super) fn of_each_kind(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        span: Span,
        access: impl Fn(&mut Self, &mut FnCtx, hir::Expr) -> hir::Expr,
    ) -> Result<hir::Expr, hir::Expr> {
        if !obj.ty.is_union() || obj.ty.is_nullable() {
            return Err(obj);
        }
        let (strings, others): (Vec<Ty>, Vec<Ty>) =
            (obj.ty.members().into_iter()).partition(|m| m.repr() == Ty::Str);
        let (arrays, classes): (Vec<Ty>, Vec<Ty>) = others.iter().partition(|m| m.elem().is_some());
        // (Classes alone, and arrays of different elements: elsewhere.)
        let classes_only = strings.is_empty() && arrays.is_empty();
        let known = classes.iter().all(|m| self.class_index(*m).is_some());
        if classes_only || arrays.len() > 1 || !known {
            return Err(obj);
        }
        let (test, these, others) = match strings.is_empty() {
            false => (hir::TypeTest::Str, strings, others),
            true => (hir::TypeTest::Array, arrays, classes),
        };
        if others.is_empty() {
            return Err(obj);
        }
        let value = ctx.add_local("<one of>", obj.ty);
        let load = mk(ExprKind::Load(Place::Local(value)), obj.ty, obj.span);
        let is_one = ExprKind::TypeTest {
            expr: Box::new(load.clone()),
            test,
        };
        let mut of = |members: Vec<Ty>| {
            let one = self.narrow_expr(load.clone(), Ty::union(members));
            access(self, ctx, one)
        };
        let (then, else_) = (of(these), of(others));
        let number = |t: Ty| if t.is_numeric() { Ty::F64 } else { t };
        let ty = Ty::union([number(then.ty), number(else_.ty)]);
        let chosen = ExprKind::Cond {
            cond: Box::new(mk(is_one, Ty::Bool, span)),
            then: Box::new(self.coerce(then, ty)),
            else_: Box::new(self.coerce(else_, ty)),
        };
        let init = hir::Stmt::Let {
            local: value,
            init: obj,
        };
        Ok(seq(vec![init], mk(chosen, ty, span), ty, span))
    }

    /// Checks `e` where `undefined` is an expected result (`e ?? x`,
    /// `e === undefined`, `typeof e`, `e?.p`, a condition, a value of a
    /// type that includes `undefined`): an optional chain then gives
    /// `undefined` when it short-circuits. Element reads `a[i]` / `s[i]`
    /// are `T` here too and fail out of range (a `T` is never `undefined`;
    /// `a.at(i)` is the read that may be missing).
    pub(crate) fn check_maybe_missing(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        expected: Option<Ty>,
    ) -> hir::Expr {
        match &e.kind {
            ast::ExprKind::Chain(inner) => {
                // (As in `check_expr`.)
                let keep = std::mem::take(&mut self.keep_literals) || wants_literal(expected);
                let saved = std::mem::replace(&mut self.literal_ctx, keep);
                let mut x = self.optional_chain(ctx, inner, expected, true);
                self.literal_ctx = saved;
                // (A chain is never fresh: a declared union of literals, or of
                // literals and other types, is kept as in `check_expr`.)
                if !keep && !keeps_declared_literals(x.ty) {
                    x.ty = x.ty.widened();
                }
                x
            }
            _ => {
                self.missing_ok = true;
                self.check_expr(ctx, e, expected)
            }
        }
    }

    /// What module variable `g` is declared as.
    pub(crate) fn global_init(&self, g: hir::GlobalId) -> Option<&ast::Expr> {
        let module = self.module;
        let (&item, _) = self.let_globals.iter().find(|(_, &id)| id == g)?;
        match &module.items[item] {
            ast::Item::Stmt(ast::Stmt {
                kind: ast::StmtKind::Let { init, .. },
                ..
            }) => init.as_ref(),
            _ => None,
        }
    }

    /// Resolves a computed property key expression to a compile-time property
    /// name when possible: `const` string/number, enum member, or `const`
    /// `symbol` variable (see `symkeys`).
    pub(crate) fn static_prop_key(&mut self, ctx: &mut FnCtx, key: &ast::Expr) -> Option<String> {
        if let Some(c) = self.const_of(ctx, key) {
            return match c {
                Const::Str(s) => Some(s),
                Const::F64(n) => Some(number_text(n)),
                _ => None,
            };
        }
        if let Some(key) = crate::types::symkeys::registered(key) {
            return Some(crate::diagnostics::names::registered_symbol_name(key));
        }
        // (`N.key` of a namespace or a module.)
        if let ast::ExprKind::Member { .. } = &key.kind {
            if let Some(named) = self.ns_rewrite(ctx, key) {
                return self.static_prop_key(ctx, &named);
            }
        }
        if let ast::ExprKind::Ident(id) = &key.kind {
            if let Some(sty) = self.symbol_ty() {
                // (One of a function that names a member is the module's: see
                // `syntax`'s `localkeys`.)
                if let Some(Binding::Global {
                    id: g,
                    mutable: false,
                }) = self.resolve_name(ctx, &id.name)
                {
                    if self.globals[g.0 as usize].ty == Some(sty) {
                        let name = self.globals[g.0 as usize].name.clone();
                        return Some(crate::types::symkeys::symbol_key(
                            &name,
                            self.global_init(g),
                        ));
                    }
                }
            }
        }
        // A variable of a literal type (`k: K` where `K` is `"a"`): not a
        // string only said to be it.
        let said = match &key.kind {
            ast::ExprKind::As { .. } => true,
            ast::ExprKind::Ident(id) => id.name.ends_with(crate::types::loops::OWN_KEY),
            _ => false,
        };
        if said {
            return None;
        }
        let (path, declared) = self.path_of(ctx, key)?;
        let ty = ctx.known(&path).unwrap_or(declared);
        match ty.literals()?.1.as_slice() {
            [Lit::Str(s)] if ty.is_literal() => Some(s.clone()),
            [Lit::Num(bits)] if ty.is_literal() => Some(number_text(f64::from_bits(*bits))),
            _ => None,
        }
    }

    /// `o[k]` with `k` a union of literals naming properties of `o`
    /// (`variants[props.variant]`, `{ 0: "zero", 1: "one" }[bit]`): the
    /// property `k` names (a union of their types). `obj` when it is not.
    fn read_by_key_union(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        index: &ast::Expr,
        span: Span,
    ) -> Result<hir::Expr, hir::Expr> {
        // (Of a union: every member an object.)
        let object = |c: &Self, t: Ty| {
            (t.is_structural() || c.class_index(t).is_some())
                && t.elem().is_none()
                && t.dict_value().is_none()
                && crate::types::typeops::tuple_elems(t).is_none()
        };
        if !object(self, obj.ty) {
            let of = obj.ty.is_union().then(|| obj.ty.flat().members());
            if !of.is_some_and(|of| !of.is_empty() && of.iter().all(|&m| object(self, m))) {
                return Err(obj);
            }
        }
        // (A key that is `any` may name anything: so is the value.)
        if self.speculate(|c| c.check_expr(ctx, index, None).ty).0 == Ty::Any {
            let object = obj.span;
            let obj = self.coerce(obj, Ty::Any);
            return Ok(self.index_expr(ctx, obj, object, index, span));
        }
        let names = self.key_literals(obj.ty);
        let numbers: Vec<Lit> = (names.iter())
            .filter_map(|n| Some(Lit::Num(f64::from(array_index(n)?).to_bits())))
            .collect();
        let strings = names.into_iter().map(Lit::Str).collect();
        // (Checked against the union of its property names, or of those
        // that are numbers.)
        for (base, names) in [(Ty::Str, strings), (Ty::F64, numbers)] {
            if names.is_empty() {
                continue;
            }
            let key_ty = Ty::literal(base, names);
            let (t, d) = self.speculate(|c| {
                let x = c.check_expr(ctx, index, Some(key_ty));
                // (The key's own literals when narrower: `f[k]` with `k:
                // "a" | "b"` reads those two.)
                let own = x.ty;
                let t = c.coerce(x, key_ty).ty;
                if own.lit_within(key_ty) {
                    own
                } else {
                    t
                }
            });
            let keys = (t.literals())
                .filter(|(b, keys)| !d.has_errors() && *b == base && !keys.is_empty())
                .map(|(_, keys)| keys);
            if let Some(keys) = keys {
                return Ok(self.read_one_of(ctx, obj, index, key_ty, &keys, span));
            }
        }
        Err(obj)
    }

    /// `({ a: x, b: y })[key]`, an object literal looked up where it is
    /// written by any string or number: the property of that name, or
    /// `undefined`. `obj`, the literal, when it is no such lookup.
    pub(super) fn literal_lookup(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        object: &ast::Expr,
        index: &ast::Expr,
        span: Span,
    ) -> Result<hir::Expr, hir::Expr> {
        let mut literal = object;
        while let ast::ExprKind::ConstAssert(inner) = &literal.kind {
            literal = inner;
        }
        let is_literal = matches!(
            literal.kind,
            ast::ExprKind::Object(_) | ast::ExprKind::ObjectComputed(_)
        );
        if !is_literal || !matches!(obj.ty.kind(), hir::TyKind::Object(..)) {
            return Err(obj);
        }
        let (key, _) = self.speculate(|c| c.check_expr(ctx, index, None).ty);
        if !matches!(key, Ty::Str | Ty::F64) || self.static_prop_key(ctx, index).is_some() {
            return Err(obj);
        }
        let fields = self.fields_of(obj.ty).unwrap_or_default();
        let ty = Ty::union((fields.into_iter().map(|f| f.1)).chain([Ty::Undefined]));
        let mut stmts = Vec::new();
        let object = self.bind_temp(ctx, obj, &mut stmts);
        let read = run_time_property(&object, index, ty, span);
        let value = self.check_expr(ctx, &read, None);
        let ty = value.ty;
        Ok(seq(stmts, value, ty, span))
    }

    /// The names of the properties of an object of type `ty`: of a union,
    /// those all its members have.
    pub(crate) fn key_literals(&mut self, ty: Ty) -> Vec<String> {
        let mut members = ty.flat().members().into_iter();
        let first = members.next().and_then(|m| self.property_names(m));
        let mut names = first.unwrap_or_default();
        for m in members {
            let others = self.property_names(m).unwrap_or_default();
            names.retain(|n| others.contains(n));
        }
        names
    }

    /// Whether `name` is a method of class type `ty` whose result is being
    /// inferred.
    fn is_being_inferred(&self, ty: Ty, name: &Lit) -> bool {
        let Lit::Str(name) = name else { return false };
        let class = self.class_index(ty).map(|c| &self.classes[c]);
        let method = class.and_then(|c| c.method(name).or_else(|| c.getter(name)));
        method.is_some_and(|m| {
            let info = &self.funcs[m.func.0 as usize];
            info.ret.is_none() && matches!(info.state, crate::types::CheckState::InProgress)
        })
    }

    /// The property of `obj` that `index`, one of `keys` (of type
    /// `key_ty`), names.
    fn read_one_of(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        index: &ast::Expr,
        key_ty: Ty,
        keys: &[Lit],
        span: Span,
    ) -> hir::Expr {
        let idx = self.check_expr_coerce(ctx, index, key_ty);
        let mut stmts = Vec::with_capacity(2);
        let own_ty = obj.ty;
        let o = self.bind_temp(ctx, obj, &mut stmts);
        let i = self.bind_temp(ctx, idx, &mut stmts);
        let ex = |kind| ast::Expr { kind, span };
        let prop = |k: &Lit| {
            let name = match k {
                Lit::Str(s) => s.clone(),
                Lit::Num(bits) => f64::from_bits(*bits).to_string(),
                Lit::Bool(b) => b.to_string(),
            };
            ex(ast::ExprKind::Member {
                object: Box::new(o.clone()),
                property: ast::Ident { name, span },
                optional: false,
            })
        };
        let is_key = |k: &Lit| {
            let key = match k {
                Lit::Str(s) => ast::ExprKind::Str(s.clone()),
                Lit::Num(bits) => ast::ExprKind::Number {
                    value: f64::from_bits(*bits),
                    is_int: true,
                },
                Lit::Bool(b) => ast::ExprKind::Bool(*b),
            };
            ex(ast::ExprKind::Binary {
                op: ast::BinaryOp::Eq,
                lhs: Box::new(i.clone()),
                rhs: Box::new(ex(key)),
            })
        };
        // (`pick(k: keyof P) { return this[k]; }` may give `pick` itself, whose
        // result is not known yet: any value, as in TypeScript.)
        if keys.iter().any(|k| self.is_being_inferred(own_ty, k)) {
            let read = run_time_property(&o, &i, Ty::Any, span);
            let value = self.check_expr(ctx, &read, None);
            return seq(stmts, value, Ty::Any, span);
        }
        // (The last also when it is no other: a string only said to be one of
        // them reads the property it names.)
        let checked = match &index.kind {
            ast::ExprKind::As { .. } => true,
            ast::ExprKind::Ident(id) => id.name.ends_with(crate::types::loops::OWN_KEY),
            _ => false,
        };
        let types: Option<Vec<Ty>> = checked.then(|| {
            let read = |k: &Lit| self.speculate(|c| c.check_expr(ctx, &prop(k), None).ty).0;
            keys.iter().map(read).collect()
        });
        // (Otherwise one of its own properties is read, none of them a
        // function: built here, without the chain of conditionals.)
        let plain = !checked && {
            let fields = self.fields_of(own_ty).unwrap_or_default();
            keys.iter().all(|k| match k {
                Lit::Str(s) => fields.iter().any(|(name, ty)| {
                    name == s && ty.is_value() && !ty.is_dynamic() && ty.signature().is_none()
                }),
                _ => false,
            })
        };
        let any_other = types.map(|types| run_time_property(&o, &i, Ty::union(types), span));
        let (last, rest) = match any_other {
            Some(other) => (other, keys),
            None => {
                let (last, rest) = keys.split_last().expect("a key");
                (prop(last), rest)
            }
        };
        if !plain {
            let chain = rest.iter().rev().fold(last, |chain, k| {
                ex(ast::ExprKind::Cond {
                    cond: Box::new(is_key(k)),
                    then: Box::new(prop(k)),
                    else_: Box::new(chain),
                })
            });
            let mut value = self.check_expr(ctx, &chain, None);
            if !checked {
                let i = self.check_expr(ctx, &i, None);
                self.read_unless_missing(i, last_read(&mut value, rest.len()));
            }
            let ty = value.ty;
            return seq(stmts, value, ty, span);
        }
        let mut last = self.check_expr(ctx, &last, None);
        let key = self.check_expr(ctx, &i, None);
        self.read_unless_missing(key, &mut last);
        let others = (rest.iter())
            .map(|k| (is_key(k), self.check_expr(ctx, &prop(k), None)))
            .collect();
        let value = self.one_of(ctx, others, last, span);
        let ty = value.ty;
        seq(stmts, value, ty, span)
    }

    /// `obj[index]` for a checked, non-null object.
    pub(crate) fn index_access(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        index: &ast::Expr,
        object_span: Span,
        span: Span,
    ) -> hir::Expr {
        let obj = str_literal_as_string(crate::types::hir_build::function_as_any(obj));
        // `o[KEY]`, `o[E.A]`, `o[SYM]` on a static object / class / interface.
        if obj.ty.is_structural() || self.class_index(obj.ty).is_some() {
            if let Some(name) = self.static_prop_key(ctx, index) {
                let prop = ast::Ident {
                    name,
                    span: index.span,
                };
                return self.member_access(ctx, obj, &prop, span);
            }
        }
        // `t[0]` on a tuple, or `o[1]` on an object / class / interface with a
        // numeric property name.
        if let ast::ExprKind::Number { value, .. } = &index.kind {
            if *value >= 0.0
                && !obj.ty.is_dynamic()
                && obj.ty != Ty::Str
                && obj.ty.elem().is_none()
                && obj.ty.dict_value().is_none()
                && (obj.ty.is_structural() || self.class_index(obj.ty).is_some())
            {
                let name = ast::Ident {
                    name: number_text(*value),
                    span: index.span,
                };
                return self.member_access(ctx, obj, &name, span);
            }
        }
        let obj = match self.tuple_union_elem(obj.ty, index) {
            Some(_) => obj,
            None => self.as_one_array(obj),
        };
        if let Some(elems) = union_of_lists(obj.ty) {
            let key = self.check_expr(ctx, index, None);
            let key = self.runtime_key(key);
            let obj = self.coerce(obj, Ty::Any);
            let read = self.any_prim(hir::InstPrim::ReflectProp, vec![obj, key], span);
            return match elems == Ty::Any {
                true => read,
                false => self.cast_dynamic(read, elems),
            };
        }
        let obj = match self.read_by_key_union(ctx, obj, index, span) {
            Ok(value) => return value,
            Err(obj) => obj,
        };
        if let Some(value) = self.index_type(obj.ty) {
            let missing_ok = std::mem::take(&mut self.dict_missing_ok);
            let key = self.check_dict_key(ctx, index);
            return self.index_read(obj, key, value, missing_ok, span);
        }
        let mut obj = obj;
        if let Some(array) = obj.ty.tuple_array() {
            obj.ty = array;
        }
        // `t[i]` on a tuple with an index known only at run time: the
        // element at `i` (a union of the element types), a `RangeError`
        // out of bounds as for arrays.
        if let Some(elems) = crate::types::typeops::tuple_elems(obj.ty).filter(|e| !e.is_empty()) {
            let idx = self.check_index(ctx, index);
            if idx.ty == Ty::Error {
                return error_expr(span);
            }
            let mut stmts = Vec::new();
            let t = self.bind_temp(ctx, obj, &mut stmts);
            let i = self.bind_temp(ctx, idx, &mut stmts);
            let ex = |kind| ast::Expr { kind, span };
            let num = |k: usize| {
                ex(ast::ExprKind::Number {
                    value: k as f64,
                    is_int: true,
                })
            };
            let elem = |k: usize| {
                ex(ast::ExprKind::Index {
                    object: Box::new(t.clone()),
                    index: Box::new(num(k)),
                    optional: false,
                })
            };
            // (Out of bounds: indexing an array of the elements throws.)
            let mut chain = ex(ast::ExprKind::Index {
                object: Box::new(ex(ast::ExprKind::Array(
                    (0..elems.len()).map(elem).collect(),
                ))),
                index: Box::new(i.clone()),
                optional: false,
            });
            for k in (0..elems.len()).rev() {
                chain = ex(ast::ExprKind::Cond {
                    cond: Box::new(ex(ast::ExprKind::Binary {
                        op: ast::BinaryOp::Eq,
                        lhs: Box::new(i.clone()),
                        rhs: Box::new(num(k)),
                    })),
                    then: Box::new(elem(k)),
                    else_: Box::new(chain),
                });
            }
            let value = self.check_expr(ctx, &chain, None);
            let ty = value.ty;
            return seq(stmts, value, ty, span);
        }
        {
            {
                let missing_ok = std::mem::take(&mut self.match_missing_ok);
                let first =
                    matches!(index.kind, ast::ExprKind::Number { value, .. } if value == 0.0);
                let idx = self.check_index(ctx, index);
                match obj.ty {
                    Ty::Error => error_expr(span),
                    // (Where a value cannot be: `Array.isArray(x) ? x[0] :
                    // x` for a `T` that is no array.)
                    Ty::Never => seq(vec![hir::Stmt::Expr(idx)], obj, Ty::Never, span),
                    // A group of a regular expression match: a `string` (the
                    // whole match `m[0]` always is; a group that did not take
                    // part throws a `TypeError`, as an index out of bounds
                    // does), or `string | undefined` where that is expected
                    // (`m[2] ?? ""`, `if (m[2])`).
                    t if t.is_match() => {
                        let read = mk(
                            ExprKind::Load(Place::Elem {
                                array: Box::new(obj),
                                index: Box::new(idx),
                            }),
                            t.elem().unwrap_or(Ty::Error),
                            span,
                        );
                        let first = first && *t.kind() != crate::hir::TyKind::MatchGroups;
                        if missing_ok && !first {
                            read
                        } else {
                            mk(ExprKind::NonNull(Box::new(read)), Ty::Str, span)
                        }
                    }
                    t if t.elem().is_some() => {
                        // (Checked, as another reference to the array may have
                        // put something else there; of the common type where
                        // it cannot be.)
                        let fixed = fixed_elem_at(t, index)
                            .filter(|&own| t.elem().unwrap().is_reference() && self.castable(own));
                        let read = checked_elem(mk(
                            ExprKind::Load(Place::Elem {
                                array: Box::new(obj),
                                index: Box::new(idx),
                            }),
                            t.elem().unwrap(),
                            span,
                        ));
                        match fixed {
                            Some(ty) => self.narrow_checked(read, ty),
                            None => read,
                        }
                    }
                    Ty::Str => mk(
                        ExprKind::StrIndex {
                            string: Box::new(obj),
                            index: Box::new(idx),
                        },
                        Ty::Str,
                        span,
                    ),
                    // A union of tuples stored as arrays whose elements have
                    // one representation (`["a", "b"] | ["c", "d"]`): read as
                    // an array, the element at a known index the union of
                    // theirs.
                    t if self.tuple_union_elem(t, index).is_some() => {
                        let (ty, arr) = self.tuple_union_elem(t, index).expect("checked");
                        // (An empty one, of `pair ?? []`, is not stored as the
                        // others are: nothing is read from it.)
                        let mut stmts = Vec::new();
                        let (mut obj, mut idx, mut there) = (obj, idx, None);
                        if t.members().contains(&Ty::array(Ty::Never)) {
                            let of = self.bind_temp(ctx, obj, &mut stmts);
                            let at = self.bind_temp(ctx, idx, &mut stmts);
                            let len = crate::types::destructure::member(&of, "length", span);
                            let test = ast::Expr {
                                kind: ast::ExprKind::Binary {
                                    op: ast::BinaryOp::Lt,
                                    lhs: Box::new(at.clone()),
                                    rhs: Box::new(len),
                                },
                                span,
                            };
                            there = Some(self.check_cond(ctx, &test));
                            obj = self.check_expr(ctx, &of, None);
                            idx = self.check_expr(ctx, &at, None);
                        }
                        obj.ty = arr;
                        let elem = arr.elem().expect("array type");
                        let same = self.same_repr_subtype(ty, elem);
                        let read = checked_elem(mk(
                            ExprKind::Load(Place::Elem {
                                array: Box::new(obj),
                                index: Box::new(idx),
                            }),
                            if same { ty } else { elem },
                            span,
                        ));
                        let read = self.narrow_expr(read, ty);
                        let Some(there) = there else {
                            return read;
                        };
                        let value = ExprKind::Cond {
                            cond: Box::new(there),
                            then: Box::new(read),
                            else_: Box::new(self.missing_value(ty, span)),
                        };
                        seq(stmts, mk(value, ty, span), ty, span)
                    }
                    t => {
                        self.error(
                            codes::NOT_INDEXABLE,
                            format!("a value of type `{t}` cannot be indexed"),
                            object_span,
                        );
                        error_expr(span)
                    }
                }
            }
        }
    }

    /// The type `symbol`.
    pub(crate) fn symbol_ty(&self) -> Option<Ty> {
        match *self.prelude_get("__symbol").as_ref()? {
            Binding::Class(c) => Some(self.classes[c].ty),
            _ => None,
        }
    }

    pub(crate) fn is_symbol(&self, ty: Ty) -> bool {
        self.symbol_ty() == Some(ty)
    }

    /// Key `k` of a property looked up at run time: its name when it is, or
    /// may be, a symbol.
    pub(super) fn runtime_key(&mut self, k: hir::Expr) -> hir::Expr {
        let span = k.span;
        if self.symbol_ty().is_none() {
            return k;
        }
        if self.is_symbol(k.ty) {
            return self.call_prelude_fn_hir(
                crate::types::prelude::PreludeFn::SymbolName,
                &[],
                vec![k],
                span,
            );
        }
        let dynamic = k.ty.is_dynamic() && k.ty != Ty::AnyObject;
        if dynamic || k.ty.members().iter().any(|m| self.is_symbol(*m)) {
            let k = self.coerce(k, Ty::Any);
            return self.call_prelude_fn_hir(
                crate::types::prelude::PreludeFn::PropertyKey,
                &[],
                vec![k],
                span,
            );
        }
        k
    }

    /// Checks a dictionary key (`string` or numeric key coerced to `string`).
    pub(crate) fn check_dict_key(&mut self, ctx: &mut FnCtx, key: &ast::Expr) -> hir::Expr {
        let k = self.check_expr(ctx, key, None);
        let k = self.runtime_key(k);
        if k.ty == Ty::Error || k.ty == Ty::Str {
            return k;
        }
        if k.ty.is_dynamic() {
            return self.stringify(ctx, k);
        }
        if k.ty.is_numeric() {
            return self.stringify(ctx, k);
        }
        if k.ty.is_union()
            && k.ty
                .members()
                .iter()
                .all(|m| *m == Ty::Str || m.is_numeric())
        {
            return self.stringify(ctx, k);
        }
        self.coerce(k, Ty::Str)
    }

    /// `dict[key]`, of the dictionary's value type.
    fn dict_get(&mut self, dict: hir::Expr, key: hir::Expr, value: Ty, span: Span) -> hir::Expr {
        self.perf(codes::PERF_DICT, "dictionary lookup".into(), span, "");
        // The runtime gives `T | undefined`; the type is `T`, as in
        // TypeScript without `noUncheckedIndexedAccess` (a missing entry is
        // `undefined` in the representation of `T`). The extension types
        // (`i32`, ...) cannot hold it and keep `T | undefined`.
        let by_name = self.entry_fn(PreludeFn::EntryGet, value, span);
        let get = mk(
            ExprKind::DictGet {
                dict: Box::new(dict),
                key: Box::new(key),
                by_name,
            },
            Ty::union([value, Ty::Undefined]),
            span,
        );
        if !value.holds_missing() {
            return get;
        }
        self.narrow_expr(get, value)
    }

    /// A read of `dict[key]`: `T` as in TypeScript, a `TypeError` when the
    /// entry is missing (`T` values are never `undefined`); `T |
    /// undefined` where `undefined` is expected (`missing_ok`: `d[k] ?? x`,
    /// `if (d[k])`, `d[k] === undefined`, `d[k]?.p`).
    pub(crate) fn dict_read(
        &mut self,
        dict: hir::Expr,
        key: hir::Expr,
        value: Ty,
        missing_ok: bool,
        span: Span,
    ) -> hir::Expr {
        let got = self.dict_get(dict, key, value, span);
        if missing_ok || value.has_member(Ty::Undefined) {
            return got;
        }
        let ty = got.ty;
        let checked = mk(ExprKind::NonNull(Box::new(got)), ty, span);
        self.narrow_expr(checked, value)
    }

    /// Checks an index: an integer (converted to `i32`) or a `number`.
    pub(super) fn check_index(&mut self, ctx: &mut FnCtx, index: &ast::Expr) -> hir::Expr {
        let mut idx = self.check_expr(ctx, index, Some(Ty::I32));
        // (A numeric literal type, `0 | 1`: as its base.)
        if idx.ty.is_literal() && idx.ty.repr().is_numeric() {
            idx.ty = idx.ty.repr();
        }
        match idx.ty {
            Ty::F64 | Ty::Error | Ty::I32 => idx,
            Ty::U8 => self.coerce(idx, Ty::I32),
            // (`for (const i in a) a[i]`.)
            t if t.is_dynamic()
                || t.members()
                    .iter()
                    .all(|m| m.lit_within(Ty::Str) || *m == Ty::Str || m.is_numeric()) =>
            {
                let key = self.coerce(idx, Ty::Unknown);
                self.call_prelude_fn_hir(PreludeFn::ElementIndex, &[], vec![key], index.span)
            }
            t => {
                self.diags.push(
                    Diagnostic::error(
                        codes::TYPE_MISMATCH,
                        format!("an index must be an `i32` or a `number`, found `{t}`"),
                    )
                    .with_span(index.span)
                    .with_help("convert it with `i32(...)`"),
                );
                error_expr(index.span)
            }
        }
    }

    /// The type of `t[index]` for a union `t` of tuples stored as arrays
    /// whose elements all have one representation: at a literal index in
    /// all of them, the union of their elements there; otherwise the union
    /// of all of their elements. With the array type `t` is read as.
    fn tuple_union_elem(&mut self, t: Ty, index: &ast::Expr) -> Option<(Ty, Ty)> {
        if !t.is_union() {
            return None;
        }
        let members = t.members();
        let mut all = Vec::new();
        for &m in &members {
            if m != Ty::array(Ty::Never) {
                all.push(m.tuple_array()?.elem()?);
            }
        }
        let u = Ty::union(all.iter().copied());
        if !all.iter().all(|&e| self.elem_repr_within(e, u)) {
            return None;
        }
        if let ast::ExprKind::Number { value, .. } = index.kind {
            let k = value as usize;
            if value >= 0.0 && value.fract() == 0.0 {
                let at: Option<Vec<Ty>> = (members.iter())
                    .filter(|m| **m != Ty::array(Ty::Never))
                    .map(|m| m.tuple_fields().and_then(|es| es.get(k).copied()))
                    .collect();
                if let Some(at) = at {
                    return Some((Ty::union(at), Ty::readonly_array(u)));
                }
            }
        }
        Some((u, Ty::readonly_array(u)))
    }

    /// Field value `read` as the type `narrowed` a subclass declares the
    /// field again with. (Functions stay as they are when an adapter was
    /// stored, or would be needed.)
    fn read_narrowed(&mut self, read: hir::Expr, narrowed: Ty) -> hir::Expr {
        let span = read.span;
        let (cast, diags) = self.speculate(|c| c.as_cast(read.clone(), narrowed, span));
        if diags.has_errors() || cast.ty != narrowed {
            read
        } else {
            cast
        }
    }

    pub(crate) fn field_read(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        class: usize,
        property: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        let of = self.classes[class].field(&property.name).map(|f| f.1);
        if of.is_some_and(|f| f.ty == Ty::Error) {
            self.settle_fields(class);
        }
        if let Some((fi, f)) = self.classes[class].field(&property.name) {
            let (ty, access, owner) = (f.ty, f.access, f.owner);
            let narrowed = f.narrowed.filter(|&t| t != ty);
            self.check_access(ctx, access, owner, &property.name, property.span);
            let read = mk(
                ExprKind::Load(Place::Field {
                    object: Box::new(obj),
                    class: hir::ClassId(class as u32),
                    field: fi as u32,
                }),
                ty,
                span,
            );
            return match narrowed {
                Some(t) => self.read_narrowed(read, t),
                None => read,
            };
        }
        if self.has_accessor(class, &property.name) {
            return self.getter_read(ctx, obj, class, property, span);
        }
        if let Some(m) = self.classes[class].method(&property.name).cloned() {
            self.check_access(ctx, m.access, m.owner, &property.name, property.span);
            return self.bound_method(obj, class, m.as_ref(), span);
        }
        // A property of `C & { p?: T }` the class does not declare.
        if let Some((_, extra)) = obj.ty.ext_parts() {
            if let Some(&(_, t)) = extra.iter().find(|f| f.0 == property.name) {
                return self.ext_read(obj, &property.name, t, span);
            }
        }
        let mut generic = self.classes[class].generic_methods.iter();
        if let Some(g) = generic.find(|g| g.name == property.name).cloned() {
            return self.generic_method_value(ctx, obj, class, &g, span);
        }
        if let Some(value) = self.classes[class].index {
            let missing_ok = std::mem::take(&mut self.dict_missing_ok);
            let key = Self::str_const(&property.name, property.span);
            return self.index_read(obj, key, value, missing_ok, span);
        }
        if let Some(value) = self.json_property(ctx, obj.ty, property, span) {
            return value;
        }
        self.error(
            codes::NO_PROPERTY,
            format!("type `{}` has no property `{}`", obj.ty, property.name),
            property.span,
        );
        error_expr(span)
    }

    /// Property `name` of type `ty` that the class of `obj` does not declare
    /// (`(e as Error & { code?: string }).code`, `"code" in e`): read by
    /// name from the object and checked to be a `ty` (P2003, design doc
    /// 11.17).
    pub(crate) fn ext_read(&mut self, obj: hir::Expr, name: &str, ty: Ty, span: Span) -> hir::Expr {
        self.perf(
            codes::PERF_DYN_PROP,
            format!(
                "property `{name}` is not declared by `{}`; read by name at run time",
                obj.ty.without_ext()
            ),
            span,
            "declare the property in the class",
        );
        let key = Self::str_const(name, span);
        let read = self.any_prim(hir::InstPrim::ReflectProp, vec![obj, key], span);
        if ty.is_dynamic() {
            return self.coerce(read, ty);
        }
        self.narrow_expr(read, ty)
    }

    /// `Class.member` for static fields; `None` if `object` is not a class.
    pub(crate) fn static_member(
        &mut self,
        ctx: &mut FnCtx,
        object: &ast::Expr,
        property: &ast::Ident,
        span: Span,
    ) -> Option<hir::Expr> {
        let ast::ExprKind::Ident(id) = &object.kind else {
            return None;
        };
        if let Some(Binding::Enum(e)) = self.lookup(ctx, &id.name) {
            return Some(self.enum_member(e, property, span));
        }
        let Some(Binding::Class(c)) = self.lookup(ctx, &id.name) else {
            return None;
        };
        let statics = &self.classes[c].statics;
        // (An accessor beside a method of its name reads that: see
        // `crate::driver::methods`.)
        let read = statics.contains_key(&getter(&property.name));
        let own = statics.get(&property.name).filter(|_| !read).copied();
        Some(match own {
            Some(StaticMember::Field {
                global,
                access,
                owner,
                ..
            }) => {
                self.check_access(ctx, access, owner, &property.name, property.span);
                let ty = self.globals[global.0 as usize].ty.or_else(|| {
                    let t = self.static_field_ty(c, &property.name, global);
                    (t != Ty::Error).then_some(t)
                });
                match ty {
                    Some(ty) => {
                        let read = mk(ExprKind::Load(Place::Global(global)), ty, span);
                        match self.globals[global.0 as usize].maybe_unset {
                            true => mk(ExprKind::NonNull(Box::new(read)), ty, span),
                            false => read,
                        }
                    }
                    None => {
                        self.error(
                            codes::NEEDS_RETURN_TYPE,
                            format!(
                                "the type of `{}.{}` is not known yet; add a type annotation",
                                id.name, property.name
                            ),
                            span,
                        );
                        error_expr(span)
                    }
                }
            }
            Some(StaticMember::Method {
                func,
                access,
                owner,
            }) => {
                self.check_access(ctx, access, owner, &property.name, property.span);
                self.function_value(Binding::Func(func), span)
            }
            None if self.classes[c]
                .statics
                .contains_key(&getter(&property.name)) =>
            {
                let Some(StaticMember::Method {
                    func,
                    access,
                    owner,
                }) = self.classes[c]
                    .statics
                    .get(&getter(&property.name))
                    .copied()
                else {
                    return Some(error_expr(span));
                };
                self.check_access(ctx, access, owner, &property.name, property.span);
                let ret = self.method_ret(func, span);
                mk(
                    ExprKind::Call {
                        func,
                        args: Vec::new(),
                    },
                    ret,
                    span,
                )
            }
            None if property.name == "name" => {
                let short =
                    crate::types::classval::name_of_class(&self.classes[c].name).to_string();
                mk(ExprKind::Const(Const::Str(short)), Ty::Str, span)
            }
            None if property.name == "length" && self.class_length(c).is_some() => {
                let n = self.class_length(c).expect("tested");
                mk(ExprKind::Const(Const::F64(n)), Ty::F64, span)
            }
            None if self.is_json(c) && matches!(&property.name[..], "stringify" | "parse") => {
                self.json_function(ctx, property, span)
            }
            None if let Some(m) = self.classes[c]
                .generic_methods
                .iter()
                .find(|m| m.is_static && m.name == property.name)
                .cloned() =>
            {
                self.check_access(ctx, m.access, m.owner, &property.name, property.span);
                let function = self.generic_static(id, &m, span);
                self.check_expr(ctx, &function, None)
            }
            None => {
                self.error(
                    codes::NO_PROPERTY,
                    format!(
                        "class `{}` has no static member `{}`",
                        id.name, property.name
                    ),
                    property.span,
                );
                error_expr(span)
            }
        })
    }

    /// Whether class `c` is `JSON`.
    pub(crate) fn is_json(&self, c: usize) -> bool {
        self.prelude_get("JSON") == Some(Binding::Class(c))
    }

    /// `JSON.stringify` or `JSON.parse`, as `property` says, as a value.
    fn json_function(&mut self, ctx: &mut FnCtx, property: &ast::Ident, span: Span) -> hir::Expr {
        let name = format!("__{}Value", property.name);
        let id = ast::ExprKind::Ident(ast::Ident::prelude(&name, span));
        self.check_expr(ctx, &ast::Expr { kind: id, span }, None)
    }

    /// Property `property` of a `JSON` that is in a variable (`const { parse }
    /// = JSON`).
    fn json_property(
        &mut self,
        ctx: &mut FnCtx,
        of: Ty,
        property: &ast::Ident,
        span: Span,
    ) -> Option<hir::Expr> {
        if !matches!(&property.name[..], "stringify" | "parse") {
            return None;
        }
        (self.is_typeof_json(of, span)).then(|| self.json_function(ctx, property, span))
    }

    /// Whether `ty` is `typeof JSON`.
    pub(super) fn is_typeof_json(&mut self, ty: Ty, span: Span) -> bool {
        match self.prelude_get("JSON") {
            Some(Binding::Class(json)) if ty.is_structural() => self.class_typeof(json, span) == ty,
            _ => false,
        }
    }

    /// When every member of a discriminated union `ty` has property `prop`
    /// (with differing types), finds a common discriminant field that
    /// separates the members: `(disc_name, disc_ty, result_ty, [(member,
    /// disc_values)])`.
    #[allow(clippy::type_complexity)]
    fn find_union_disc_field(
        &mut self,
        ty: Ty,
        shared: &[(String, Ty)],
        prop: &str,
    ) -> Option<(String, Ty, Ty, Vec<(Ty, Vec<hir::Const>)>)> {
        let members = ty.members();
        if members.len() < 2 {
            return None;
        }
        let mut field_tys = Vec::with_capacity(members.len());
        for &m in &members {
            let fields = self.fields_of(m)?;
            let (_, ft) = fields.into_iter().find(|(n, _)| n == prop)?;
            field_tys.push(ft);
        }
        for (disc_name, disc_ty) in shared {
            let mut per_member = Vec::with_capacity(members.len());
            let mut seen: Vec<hir::Const> = Vec::new();
            let mut ok = true;
            for &m in &members {
                let Some(vs) = self.discriminant(m, disc_name) else {
                    ok = false;
                    break;
                };
                if vs.is_empty() || vs.iter().any(|v| seen.contains(v)) {
                    ok = false;
                    break;
                }
                seen.extend(vs.iter().cloned());
                per_member.push((m, vs));
            }
            if ok {
                self.note_tag(&members, disc_name);
                let result_ty = Ty::union(field_tys);
                return Some((disc_name.clone(), *disc_ty, result_ty, per_member));
            }
        }
        None
    }

    /// Reads a property present on every member of a discriminated union
    /// with different types by dispatching on the discriminant field.
    #[allow(clippy::type_complexity)]
    fn union_disc_field_read(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        common: Ty,
        plan: (String, Ty, Ty, Vec<(Ty, Vec<hir::Const>)>),
        property: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        let (disc_name, disc_ty, result_ty, members) = plan;
        let obj_ty = obj.ty;
        let u = ctx.add_local("#u", obj_ty);
        let let_u = hir::Stmt::Let {
            local: u,
            init: obj,
        };
        let load_u = || mk(ExprKind::Load(hir::Place::Local(u)), obj_ty, span);
        let disc_ident = ast::Ident {
            name: disc_name,
            span,
        };
        let narrowed_common = self.narrow_expr(load_u(), common);
        let Some(d_expr) = self.iface_field_read(narrowed_common, &disc_ident, span) else {
            return error_expr(span);
        };
        let d = ctx.add_local("#d", disc_ty);
        let let_d = hir::Stmt::Let {
            local: d,
            init: d_expr,
        };
        let mut acc: Option<hir::Expr> = None;
        for (m, vs) in members.into_iter().rev() {
            let narrowed = self.narrow_expr(load_u(), m);
            let val = if let Some(c) = self.class_index(m) {
                self.field_read(ctx, narrowed, c, property, span)
            } else if let Some(e) = self.iface_field_read(narrowed, property, span) {
                e
            } else {
                return error_expr(span);
            };
            let branch = self.coerce(val, result_ty);
            acc = Some(match acc {
                None => branch,
                Some(else_) => {
                    let mut cond: Option<hir::Expr> = None;
                    for v in vs {
                        let cmp = mk(
                            ExprKind::Compare {
                                op: hir::CmpOp::Eq,
                                lhs: Box::new(mk(
                                    ExprKind::Load(hir::Place::Local(d)),
                                    disc_ty,
                                    span,
                                )),
                                rhs: Box::new(mk(ExprKind::Const(v), disc_ty, span)),
                            },
                            Ty::Bool,
                            span,
                        );
                        cond = Some(match cond {
                            None => cmp,
                            Some(prev) => mk(
                                ExprKind::Logical {
                                    and: false,
                                    lhs: Box::new(prev),
                                    rhs: Box::new(cmp),
                                },
                                Ty::Bool,
                                span,
                            ),
                        });
                    }
                    mk(
                        ExprKind::Cond {
                            cond: Box::new(cond.expect("non-empty discriminants")),
                            then: Box::new(branch),
                            else_: Box::new(else_),
                        },
                        result_ty,
                        span,
                    )
                }
            });
        }
        seq(
            vec![let_u, let_d],
            acc.expect("non-empty members"),
            result_ty,
            span,
        )
    }
}

/// The type of the elements of `t`, a union of arrays and tuples not all of
/// which are arrays.
fn union_of_lists(t: Ty) -> Option<Ty> {
    let members = t.members();
    let arrays = members.iter().filter(|m| m.elem().is_some()).count();
    if members.len() < 2 || arrays == 0 || arrays == members.len() {
        return None;
    }
    let elems = members.into_iter().map(|m| match m.elem() {
        Some(elem) => Some(elem),
        None => crate::types::typeops::tuple_elems(m).map(Ty::union),
    });
    Some(Ty::union(elems.collect::<Option<Vec<Ty>>>()?))
}

/// The type of its own that the element of array type `array` at `index` has,
/// written as a number (see [`Ty::fixed_elem`]).
pub(super) fn fixed_elem_at(array: Ty, index: &ast::Expr) -> Option<Ty> {
    match index.kind {
        ast::ExprKind::Number { value, .. } if value >= 0.0 && value.fract() == 0.0 => {
            array.fixed_elem(value as usize)
        }
        _ => None,
    }
}
