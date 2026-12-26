//! Members, elements and entries read.

use tsl_diagnostics::{
    codes,
    names::{getter, MemberName},
    Diagnostic, Span,
};
use tsl_hir as hir;
use tsl_hir::{Const, ExprKind, Lit, Place, Ty};
use tsl_syntax::ast;

use super::{literal::keeps_declared_literals, ops::str_literal_as_string, wants_literal};
use crate::{
    class::StaticMember,
    hir_build::{error_expr, mk, seq},
    narrow::NKey,
    Binding, Checker, FnCtx,
};

/// A read of an array element: as it is (a slot out of range or not
/// assigned yet is `undefined`, as in JavaScript, whatever the type).
pub(crate) fn checked_elem(read: hir::Expr) -> hir::Expr {
    read
}

impl Checker<'_> {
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
        if let Some(e) = self.static_member(ctx, object, property, span) {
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
        let args = args.into_iter().map(|a| self.coerce(a, Ty::Any)).collect();
        mk(ExprKind::InstPrim { op, args }, Ty::Any, span)
    }

    /// A string constant (a property name) as an expression.
    pub(crate) fn str_const(name: &str, span: Span) -> hir::Expr {
        mk(ExprKind::Const(Const::Str(name.to_string())), Ty::Str, span)
    }

    /// `obj.name` of an `any` value: read at run time (P2001).
    pub(crate) fn any_member(&mut self, obj: hir::Expr, name: &str, span: Span) -> hir::Expr {
        self.perf(
            codes::PERF_ANY_ACCESS,
            format!("property `{name}` of an `any` value read at run time"),
            span,
            "give the value a type",
        );
        let key = Self::str_const(name, span);
        self.any_prim(hir::InstPrim::ReflectProp, vec![obj, key], span)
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
        let obj = str_literal_as_string(obj);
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
            return self.any_member(obj, &property.name, span);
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
                if let Some(class) = self.class_index(obj.ty) {
                    return self.field_read(ctx, obj, class, property, span);
                }
                if property.name == "length" {
                    if let Some(elems) = crate::typeops::tuple_elems(obj.ty) {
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
                // A property of every class in a union (with different
                // types): read from the object's class.
                let obj = match self.union_class_dispatch(ctx, obj, span, |this, ctx, member| {
                    this.member_access(ctx, member, property, span)
                }) {
                    Ok(e) => return e,
                    Err(obj) => obj,
                };
                // A property of every member of a union of interfaces and
                // object types, of different types (`Finish | {
                // backgroundColor: string }`): read by name, as an object
                // with that property of their union (P2005).
                let obj = match self.union_prop_view(obj.ty, &property.name) {
                    Some(view) => match self.implicit_open(obj, view) {
                        Ok(o) => return self.member_access(ctx, o, property, span),
                        Err(obj) => obj,
                    },
                    None => obj,
                };
                match (obj.ty, property.name.as_str()) {
                    (Ty::Error, _) => error_expr(span),
                    (Ty::Str, "length") => mk(ExprKind::StrLen(Box::new(obj)), Ty::I32, span),
                    (t, "length") if t.elem().is_some() => {
                        mk(ExprKind::ArrayLen(Box::new(obj)), Ty::I32, span)
                    }
                    (t, name) => {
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
        let obj = match self.index_op_read(ctx, obj, index, span) {
            Ok(e) => return e,
            Err(obj) => obj,
        };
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
        if obj.ty == Ty::Any {
            // `x[k]` of an `any` value: read at run time (P2001).
            let key = self.check_expr(ctx, index, None);
            self.perf(
                codes::PERF_ANY_ACCESS,
                "element or property of an `any` value read at run time".into(),
                span,
                "give the value a type",
            );
            return self.any_prim(hir::InstPrim::ReflectProp, vec![obj, key], span);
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

    /// Whether `ty` is the prelude's `TemplateStringsArray` (by identity: a
    /// user class of that name is not).
    pub(crate) fn is_template_strings_array(&self, ty: Ty) -> bool {
        matches!(
            (self.class_index(ty), self.prelude_get("TemplateStringsArray")),
            (Some(c), Some(Binding::Class(p))) if c == p
        )
    }

    pub(crate) fn template_strings_as_array(&self, e: hir::Expr) -> hir::Expr {
        let Some(c) = self
            .class_index(e.ty)
            .filter(|_| self.is_template_strings_array(e.ty))
        else {
            return e;
        };
        let Some((fi, _)) = self.classes[c].field("__cooked") else {
            return e;
        };
        let span = e.span;
        mk(
            ExprKind::Load(Place::Field {
                object: Box::new(e),
                class: hir::ClassId(c as u32),
                field: fi as u32,
            }),
            Ty::array(Ty::Str),
            span,
        )
    }

    /// Resolves a computed property key expression to a compile-time property
    /// name when possible: `const` string/number, enum member, or `const`
    /// `symbol` variable (`@@symL#id` / `@@symG#id`).
    pub(crate) fn static_prop_key(&mut self, ctx: &mut FnCtx, key: &ast::Expr) -> Option<String> {
        if let Some(c) = self.const_of(ctx, key) {
            return match c {
                Const::Str(s) => Some(s),
                Const::F64(n) if n.fract() == 0.0 && n.abs() < 1e21 => Some((n as i64).to_string()),
                _ => None,
            };
        }
        if let ast::ExprKind::Ident(id) = &key.kind {
            let sym_ty = self
                .prelude_get("__symbol")
                .as_ref()
                .and_then(|b| match *b {
                    Binding::Class(c) => Some(self.classes[c].ty),
                    _ => None,
                });
            if let Some(sty) = sym_ty {
                match self.resolve_name(ctx, &id.name) {
                    Some(Binding::Local {
                        id: l,
                        mutable: false,
                    }) if ctx.locals[l.0 as usize].ty == sty => {
                        return Some(format!("@@symL#{}", l.0));
                    }
                    Some(Binding::Global {
                        id: g,
                        mutable: false,
                    }) if self.globals[g.0 as usize].ty == Some(sty) => {
                        return Some(format!("@@symG#{}", g.0));
                    }
                    _ => {}
                }
            }
        }
        None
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
        let obj = str_literal_as_string(obj);
        if self.is_template_strings_array(obj.ty) {
            let arr = self.template_strings_as_array(obj);
            return self.index_access(ctx, arr, index, object_span, span);
        }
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
        if let ast::ExprKind::Number {
            value,
            is_int: true,
        } = &index.kind
        {
            if *value >= 0.0
                && value.fract() == 0.0
                && !obj.ty.is_dynamic()
                && obj.ty != Ty::Str
                && obj.ty.elem().is_none()
                && obj.ty.dict_value().is_none()
                && (obj.ty.is_structural() || self.class_index(obj.ty).is_some())
            {
                let name = ast::Ident {
                    name: (*value as u64).to_string(),
                    span: index.span,
                };
                return self.member_access(ctx, obj, &name, span);
            }
        }
        // `o[k]` with `k` a union of string literals naming properties of
        // `o` (`variants[props.variant]`): the property `k` names (a union
        // of their types).
        if (obj.ty.is_structural() || self.class_index(obj.ty).is_some())
            && obj.ty.elem().is_none()
            && obj.ty.dict_value().is_none()
            && crate::typeops::tuple_elems(obj.ty).is_none()
        {
            // (Checked against the union of its property names.)
            let mut names: Vec<String> = Vec::new();
            if let Some(m) = self.members_of(obj.ty) {
                names.extend(m.fields.iter().map(|f| f.0.clone()));
                names.extend(
                    m.methods
                        .iter()
                        .filter_map(|f| f.0.getter_of().map(str::to_string)),
                );
            } else if let Some(c) = self.class_index(obj.ty) {
                names.extend(self.classes[c].fields.iter().map(|f| f.name.clone()));
            }
            names.retain(|n| !n.starts_with('#'));
            let key_ty = (names.len() > 1)
                .then(|| Ty::literal(Ty::Str, names.iter().map(|n| Lit::Str(n.clone())).collect()));
            let probe = key_ty.map(|kt| {
                self.speculate(|c| {
                    let x = c.check_expr(ctx, index, Some(kt));
                    // (The key's own literals when narrower: `f[k]` with
                    // `k: "a" | "b"` reads those two.)
                    let own = x.ty;
                    let t = c.coerce(x, kt).ty;
                    if own.lit_within(kt) {
                        own
                    } else {
                        t
                    }
                })
            });
            let keys: Option<Vec<String>> = probe
                .filter(|(_, diags)| !diags.has_errors())
                .and_then(|(t, _)| t.literals())
                .and_then(|(base, values)| {
                    (base == Ty::Str)
                        .then(|| {
                            values
                                .into_iter()
                                .map(|v| match v {
                                    Lit::Str(s) => Some(s),
                                    _ => None,
                                })
                                .collect::<Option<Vec<String>>>()
                        })
                        .flatten()
                });
            if let (Some(keys), Some(kt)) = (keys.filter(|ks| ks.len() > 1), key_ty) {
                {
                    let idx = self.check_expr_coerce(ctx, index, kt);
                    let mut stmts = Vec::new();
                    let o = self.bind_temp(ctx, obj, &mut stmts);
                    let i = self.bind_temp(ctx, idx, &mut stmts);
                    let ex = |kind| ast::Expr { kind, span };
                    let prop = |k: &str| {
                        ex(ast::ExprKind::Member {
                            object: Box::new(o.clone()),
                            property: ast::Ident {
                                name: k.to_string(),
                                span,
                            },
                            optional: false,
                        })
                    };
                    let (last, rest) = keys.split_last().expect("several keys");
                    let mut chain = prop(last);
                    for k in rest.iter().rev() {
                        chain = ex(ast::ExprKind::Cond {
                            cond: Box::new(ex(ast::ExprKind::Binary {
                                op: ast::BinaryOp::Eq,
                                lhs: Box::new(i.clone()),
                                rhs: Box::new(ex(ast::ExprKind::Str(k.clone()))),
                            })),
                            then: Box::new(prop(k)),
                            else_: Box::new(chain),
                        });
                    }
                    let value = self.check_expr(ctx, &chain, None);
                    let ty = value.ty;
                    return seq(stmts, value, ty, span);
                }
            }
        }
        // `t[i]` on a tuple with an index known only at run time: the
        // element at `i` (a union of the element types), a `RangeError`
        // out of bounds as for arrays.
        if let Some(elems) = crate::typeops::tuple_elems(obj.ty).filter(|e| !e.is_empty()) {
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
                    // A group of a regular expression match: a `string` (the
                    // whole match `m[0]` always is; a group that did not take
                    // part throws a `TypeError`, as an index out of bounds
                    // does), or `string | undefined` where that is expected
                    // (`m[2] ?? ""`, `if (m[2])`).
                    t if matches!(t.kind_ref(), tsl_hir::TyKind::MatchArray(_)) => {
                        let read = mk(
                            ExprKind::Load(Place::Elem {
                                array: Box::new(obj),
                                index: Box::new(idx),
                            }),
                            t.elem().unwrap_or(Ty::Error),
                            span,
                        );
                        if missing_ok && !first {
                            read
                        } else {
                            mk(ExprKind::NonNull(Box::new(read)), Ty::Str, span)
                        }
                    }
                    t if t.elem().is_some() => checked_elem(mk(
                        ExprKind::Load(Place::Elem {
                            array: Box::new(obj),
                            index: Box::new(idx),
                        }),
                        t.elem().unwrap(),
                        span,
                    )),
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
                        let mut obj = obj;
                        obj.ty = arr;
                        checked_elem(mk(
                            ExprKind::Load(Place::Elem {
                                array: Box::new(obj),
                                index: Box::new(idx),
                            }),
                            ty,
                            span,
                        ))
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

    /// Checks a dictionary key (`string` or numeric key coerced to `string`).
    pub(crate) fn check_dict_key(&mut self, ctx: &mut FnCtx, key: &ast::Expr) -> hir::Expr {
        let k = self.check_expr(ctx, key, None);
        if k.ty == Ty::Error || k.ty == Ty::Str {
            return k;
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
        let get = mk(
            ExprKind::DictGet {
                dict: Box::new(dict),
                key: Box::new(key),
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
            m.tuple_array()?;
            all.extend(m.tuple_fields()?);
        }
        let u = Ty::union(all.iter().copied());
        if !all.iter().all(|&e| self.same_repr_subtype(e, u)) {
            return None;
        }
        if let ast::ExprKind::Number { value, .. } = index.kind {
            let k = value as usize;
            if value >= 0.0 && value.fract() == 0.0 {
                let at: Option<Vec<Ty>> = members
                    .iter()
                    .map(|m| m.tuple_fields().and_then(|es| es.get(k).copied()))
                    .collect();
                if let Some(at) = at {
                    return Some((Ty::union(at), Ty::readonly_array(u)));
                }
            }
        }
        Some((u, Ty::readonly_array(u)))
    }

    pub(crate) fn field_read(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        class: usize,
        property: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        if let Some((fi, f)) = self.classes[class].field(&property.name) {
            let (ty, access, owner) = (f.ty, f.access, f.owner);
            self.check_access(ctx, access, owner, &property.name, property.span);
            return mk(
                ExprKind::Load(Place::Field {
                    object: Box::new(obj),
                    class: hir::ClassId(class as u32),
                    field: fi as u32,
                }),
                ty,
                span,
            );
        }
        if self.has_accessor(class, &property.name) {
            return self.getter_read(ctx, obj, class, property, span);
        }
        if let Some(m) = self.classes[class].method(&property.name).cloned() {
            self.check_access(ctx, m.access, m.owner, &property.name, property.span);
            return self.bound_method(obj, class, &m, span);
        }
        // A property of `C & { p?: T }` the class does not declare.
        if let Some((_, extra)) = obj.ty.ext_parts() {
            if let Some(&(_, t)) = extra.iter().find(|f| f.0 == property.name) {
                return self.ext_read(obj, &property.name, t, span);
            }
        }
        if self.classes[class]
            .generic_methods
            .iter()
            .any(|g| g.name == property.name)
        {
            self.error(
                codes::NOT_IMPLEMENTED,
                "using a generic method as a value is not implemented yet",
                property.span,
            );
        } else {
            self.error(
                codes::NO_PROPERTY,
                format!("type `{}` has no property `{}`", obj.ty, property.name),
                property.span,
            );
        }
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
        Some(match self.classes[c].statics.get(&property.name).copied() {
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
                    Some(ty) => mk(ExprKind::Load(Place::Global(global)), ty, span),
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
                let short = crate::classval::short_class_name(&self.classes[c].name).to_string();
                mk(ExprKind::Const(Const::Str(short)), Ty::Str, span)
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
                let Some(vs) = self.discriminants.get(&(m, disc_name.clone())) else {
                    ok = false;
                    break;
                };
                if vs.is_empty() || vs.iter().any(|v| seen.contains(v)) {
                    ok = false;
                    break;
                }
                seen.extend(vs.iter().cloned());
                per_member.push((m, vs.clone()));
            }
            if ok {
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
