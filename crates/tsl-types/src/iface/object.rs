//! Object literals.

use tsl_diagnostics::{
    codes,
    map::HashMap,
    names::{getter, method_field, setter, MemberName},
    Diagnostic, Span,
};
use tsl_hir as hir;
use tsl_hir::{ExprKind, Ty, TyKind};
use tsl_syntax::ast;

use crate::{
    class::{ClassInfo, ResolveState},
    hir_build::{error_expr, mk, seq},
    synth::{return_call, Params},
    Binding, Checker, FnCtx,
};

/// The hidden name the functions of an expando's object refer to it by,
/// when they do (see `tsl_syntax::expando`).
fn expando_self(props: &[(ast::Ident, ast::Expr)]) -> Option<String> {
    use tsl_syntax::visit::{walk_expr, VisitMut};
    struct Find(Option<String>);
    impl VisitMut for Find {
        fn visit_expr(&mut self, e: &mut ast::Expr) {
            if self.0.is_some() {
                return;
            }
            if let ast::ExprKind::Ident(id) = &e.kind {
                if id.name.starts_with(tsl_syntax::expando::SELF_PREFIX) {
                    self.0 = Some(id.name.clone());
                }
                return;
            }
            walk_expr(self, e);
        }
    }
    let mut find = Find(None);
    for (_, v) in props {
        let mut v = v.clone();
        find.visit_expr(&mut v);
        if find.0.is_some() {
            break;
        }
    }
    find.0
}

impl Checker<'_> {
    /// The anonymous class used for object literals of object type `shape`.
    /// Its fields are in `order` (the properties of the first literal of
    /// that type, as written), so that `JSON.stringify`, `Object.keys`,
    /// `for...in` and `console.log` list them in source order as in
    /// JavaScript; the type itself keeps its properties sorted.
    pub(crate) fn shape_class(&mut self, shape: Ty, order: &[String]) -> usize {
        if let Some(&c) = self.shape_classes.get(&shape) {
            return c;
        }
        let TyKind::Object(mut fields) = shape.kind() else {
            unreachable!("object type")
        };
        fields.sort_by_key(|(n, _)| order.iter().position(|o| o == n).unwrap_or(usize::MAX));
        let idx = self.classes.len();
        self.classes.push(ClassInfo {
            name: crate::generics::shown_name(shape.to_string()),
            ty: Ty::new_class(&shape.to_string()),
            item: usize::MAX,
            parent: None,
            fields: fields
                .into_iter()
                .map(|(name, ty)| crate::class::FieldInfo {
                    name,
                    ty,
                    readonly: false,
                    access: ast::Access::Public,
                    owner: idx,
                    span: Span::default(),
                    init: None,
                    param: None,
                })
                .collect(),
            methods: Vec::new(),
            vtable: Vec::new(),
            statics: HashMap::default(),
            ctor: hir::FuncId(u32::MAX),
            ctor_access: ast::Access::Public,
            is_abstract: false,
            state: ResolveState::Done,
            anonymous: true,
            kind: if crate::typeops::tuple_elems(shape).is_some() {
                hir::ClassKind::Tuple
            } else {
                hir::ClassKind::ObjectLiteral
            },
            type_params: Vec::new(),
            type_args: Vec::new(),
            template: None,
            generic_methods: Vec::new(),
            late_slots: Vec::new(),
            operators: Vec::new(),
        });
        self.shape_classes.insert(shape, idx);
        let methods: Vec<(usize, String, Ty)> = self.classes[idx]
            .fields
            .iter()
            .enumerate()
            .filter_map(|(i, f)| Some((i, f.name.method_of()?.to_string(), f.ty)))
            .collect();
        for (field, name, fty) in methods {
            self.shape_method(idx, field, name, fty);
        }
        idx
    }

    /// A method of a shape class that calls the function stored in field
    /// `field`.
    pub(super) fn shape_method(&mut self, class: usize, field: usize, name: String, fty: Ty) {
        let (params, ret) = fty.signature().expect("function type");
        let params = Params::method(class, self.classes[class].ty, &params);
        let span = Span::default();
        let callee = hir::Place::Field {
            object: Box::new(params.this()),
            class: hir::ClassId(class as u32),
            field: field as u32,
        };
        let call = ExprKind::CallClosure {
            callee: Box::new(mk(ExprKind::Load(callee), fty, span)),
            args: params.args(),
        };
        let body = return_call(mk(call, ret, span), ret);
        let fname = format!("{}.{name}", self.classes[class].name);
        let func = self.build_func(fname, params, ret, body, &[]);
        if fty.has_rest() {
            self.rest_methods.push(func);
        }
        let c = &mut self.classes[class];
        let slot = c.vtable.len() as u32;
        c.vtable.push(func);
        c.methods.push(crate::class::MethodInfo {
            name,
            func,
            slot,
            owner: class,
            access: ast::Access::Public,
            is_abstract: false,
        });
    }

    /// The member of the union `t` an object literal with `props` is
    /// checked against: the only object type whose fields the literal can
    /// fill (all its properties are fields, and all required fields are
    /// given). `None` when there is no such member, or more than one.
    fn literal_target(&mut self, t: Ty, props: &[(ast::Ident, ast::Expr)]) -> Option<Ty> {
        match self.literal_fits(t, props)[..] {
            [m] => Some(m),
            _ => None,
        }
    }

    /// Of the object types an object literal with the properties `props`
    /// fits by its property names (see `literal_fits`), the first it can be
    /// created as without errors (`{ state: "done" }` for `Partial<Search>
    /// | Partial<Weather>`: either, as in TypeScript).
    fn first_literal_target(
        &mut self,
        ctx: &mut FnCtx,
        t: Ty,
        props: &[(ast::Ident, ast::Expr)],
        span: Span,
    ) -> Option<Ty> {
        let fits = self.literal_fits(t, props);
        if fits.len() < 2 {
            return None;
        }
        for m in fits {
            let mut ok = false;
            self.probe(ctx, Some(span), |this, ctx| {
                let before = this.diags.len();
                let e = this.object_literal_inner(ctx, props, Some(m), span);
                ok = e.ty != Ty::Error && !this.has_errors_since(before);
            });
            if ok {
                return Some(m);
            }
        }
        None
    }

    /// The object types of union `t` an object literal with the properties
    /// `props` fits by its property names and discriminants.
    fn literal_fits(&mut self, t: Ty, props: &[(ast::Ident, ast::Expr)]) -> Vec<Ty> {
        let mut found = Vec::new();
        for m in t.members() {
            if !m.is_structural() {
                continue;
            }
            let Some(members) = self.members_of(m) else {
                continue;
            };
            let given = |name: &str| props.iter().any(|(k, _)| k.name == name);
            let fits = props.iter().all(|(k, _)| {
                let g = getter(&k.name);
                let s = setter(&k.name);
                members.fields.iter().any(|f| f.0 == k.name)
                    || members
                        .methods
                        .iter()
                        .any(|m| m.0 == k.name || m.0 == g || m.0 == s)
            }) && members
                .fields
                .iter()
                .all(|f| f.1.is_nullable() || given(&f.0))
                && members.methods.iter().all(|(mname, _, ret)| {
                    if let Some(p) = mname.getter_of() {
                        ret.is_nullable() || given(p) || given(mname)
                    } else if let Some(p) = mname.setter_of() {
                        let g = getter(p);
                        let nullable = members
                            .methods
                            .iter()
                            .any(|(gn, _, gret)| *gn == g && gret.is_nullable());
                        nullable || given(p) || given(mname)
                    } else {
                        given(mname)
                    }
                });
            let disc_ok = props.iter().all(|(k, v)| {
                let Some(allowed) = self.discriminants.get(&(m, k.name.clone())) else {
                    return true;
                };
                let lit = match &v.kind {
                    ast::ExprKind::Bool(b) => Some(hir::Const::Bool(*b)),
                    ast::ExprKind::Str(s) => Some(hir::Const::Str(s.clone())),
                    ast::ExprKind::Number { value, .. } => Some(hir::Const::F64(*value)),
                    _ => None,
                };
                lit.is_none_or(|c| allowed.contains(&c))
            });
            if fits && disc_ok {
                found.push(m);
            }
        }
        found
    }

    pub(crate) fn object_literal(
        &mut self,
        ctx: &mut FnCtx,
        props: &[(ast::Ident, ast::Expr)],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // The functions of a function with properties made from an
        // expando refer to it by a hidden name (see
        // `tsl_syntax::expando`), bound as `this` is below.
        if props.first().is_some_and(|p| p.0.name == ast::CALL_MEMBER) {
            if let Some(name) = expando_self(props) {
                return self.object_with_self(ctx, props, expected, span, &name);
            }
        }
        // Methods using `this` refer to a hidden variable holding the
        // object (see `objthis`).
        let uses_this = props
            .iter()
            .any(|(_, v)| matches!(&v.kind, ast::ExprKind::Lambda(l) if !l.is_arrow));
        if uses_this {
            self.temps += 1;
            let name = format!("#self{}", self.temps);
            let mut rewritten = props.to_vec();
            let mut found = false;
            for (_, v) in &mut rewritten {
                if let ast::ExprKind::Lambda(l) = &mut v.kind {
                    if l.is_arrow {
                        continue;
                    }
                    found |= match &mut l.body {
                        ast::LambdaBody::Block(b) => {
                            crate::objthis::replace_this(&mut b.stmts, &name)
                        }
                        ast::LambdaBody::Expr(_) => false,
                    };
                }
            }
            if found {
                return self.object_with_self(ctx, &rewritten, expected, span, &name);
            }
        }
        self.object_literal_inner(ctx, props, expected, span)
    }

    /// An object literal whose methods refer to the object as `name`.
    fn object_with_self(
        &mut self,
        ctx: &mut FnCtx,
        props: &[(ast::Ident, ast::Expr)],
        expected: Option<Ty>,
        span: Span,
        name: &str,
    ) -> hir::Expr {
        let target = match expected {
            Some(t) if t.is_structural() => Some(t),
            Some(t) if t.is_union() => self.literal_target(t, props),
            _ => None,
        };
        let self_ty = match target {
            Some(t) => t,
            None => {
                // The type of the object: from a first guess (methods
                // return their declared type, or `never`), checked again
                // until it no longer changes.
                let mut guess = None;
                for _ in 0..4 {
                    let mut found = Ty::Error;
                    self.probe(ctx, Some(span), |this, ctx| {
                        let g = match guess {
                            Some(g) => g,
                            None => this.self_guess(ctx, props),
                        };
                        found = this.bind_self(ctx, props, expected, span, name, g).ty;
                    });
                    if found == Ty::Error || Some(found) == guess {
                        break;
                    }
                    guess = Some(found);
                }
                guess.unwrap_or(Ty::Error)
            }
        };
        if self_ty == Ty::Error {
            return self.object_literal_inner(ctx, props, expected, span);
        }
        self.bind_self(ctx, props, expected, span, name, self_ty)
    }

    /// The first guess of the type of an object literal with methods
    /// using `this`.
    fn self_guess(&mut self, ctx: &mut FnCtx, props: &[(ast::Ident, ast::Expr)]) -> Ty {
        let mut fields = Vec::new();
        for (k, v) in props {
            let expando = props.first().is_some_and(|p| p.0.name == ast::CALL_MEMBER);
            let ty = match &v.kind {
                ast::ExprKind::Lambda(l) if !l.is_arrow || expando => {
                    let (params, _) = self.closure_param_types(&l.params, None);
                    let ret = match &l.ret {
                        Some(t) => self.resolve_type(t),
                        None => Ty::Never,
                    };
                    Ty::func_rest(params, ret, l.params.last().is_some_and(|p| p.rest))
                }
                _ => self.check_expr(ctx, v, None).ty,
            };
            fields.push((k.name.clone(), ty));
        }
        Ty::object(fields)
    }

    /// Declares the hidden variable `name` of type `self_ty` and assigns
    /// it the object literal.
    fn bind_self(
        &mut self,
        ctx: &mut FnCtx,
        props: &[(ast::Ident, ast::Expr)],
        expected: Option<Ty>,
        span: Span,
        name: &str,
        self_ty: Ty,
    ) -> hir::Expr {
        ctx.boxed_names.insert(name.to_string());
        let local = ctx.add_local(name, self_ty);
        ctx.scopes.last_mut().expect("scope").insert(
            name.to_string(),
            Binding::Local {
                id: local,
                mutable: true,
            },
        );
        let value = self.object_literal_inner(ctx, props, expected, span);
        if value.ty == Ty::Error {
            return value;
        }
        // While guessing, the object's type may differ from the guess.
        let value = if value.ty == self_ty || ctx.probing {
            value
        } else {
            self.coerce(value, self_ty)
        };
        let ty = value.ty;
        seq(
            vec![hir::Stmt::Let {
                local,
                init: crate::stmt::zero_value(self_ty, span),
            }],
            mk(
                ExprKind::Assign {
                    place: hir::Place::Local(local),
                    value: Box::new(value),
                },
                ty,
                span,
            ),
            ty,
            span,
        )
    }

    fn object_literal_inner(
        &mut self,
        ctx: &mut FnCtx,
        props: &[(ast::Ident, ast::Expr)],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // `Record<string, T> | undefined` or a union with a single dictionary
        // member and no structural object/interface members (e.g.
        // `Headers | Record<string, string> | [string, string][]`): check as
        // that dictionary type.
        let expected = expected.map(|t| {
            if t.non_null().dict_value().is_some() {
                t.non_null()
            } else if t.is_union() && !t.members().iter().any(|m| m.is_structural()) {
                let dicts: Vec<Ty> = t
                    .members()
                    .into_iter()
                    .filter(|m| m.dict_value().is_some())
                    .collect();
                if dicts.len() == 1 {
                    dicts[0]
                } else {
                    t
                }
            } else {
                t
            }
        });
        if let Some(v) = expected.and_then(|t| t.dict_value()) {
            let mut out: Vec<(String, hir::Expr)> = Vec::new();
            for (k, e) in props {
                let x = self.check_expr_coerce(ctx, e, v);
                out.retain(|(name, _)| *name != k.name);
                out.push((k.name.clone(), x));
            }
            return mk(ExprKind::DictNew(out), expected.expect("dictionary"), span);
        }
        let target = match expected {
            Some(Ty::Error) => {
                for (_, v) in props {
                    self.check_expr(ctx, v, None);
                }
                return error_expr(span);
            }
            Some(t) if t.is_structural() => Some(t),
            Some(t) if t.is_union() => self
                .literal_target(t, props)
                .or_else(|| self.first_literal_target(ctx, t, props, span)),
            Some(t) if self.class_index(t).is_some() => {
                self.diags.push(
                    Diagnostic::error(
                        codes::TYPE_MISMATCH,
                        format!("an object literal is not an instance of class `{t}`"),
                    )
                    .with_span(span)
                    .with_help(format!("create it with `new {t}(...)`")),
                );
                return error_expr(span);
            }
            _ => None,
        };
        // Accessors (`get#x` / `set#x`, see the lowering) conflict with a
        // property `x` only.
        let accessor = |n: &str| n.accessor_of().map(str::to_string);
        let mut seen: Vec<String> = Vec::new();
        for (name, _) in props {
            let key = name.name.clone();
            let clash = seen.contains(&key)
                || match accessor(&name.name) {
                    Some(p) => seen.contains(&p),
                    None => seen
                        .iter()
                        .any(|s| accessor(s).as_deref() == Some(name.name.as_str())),
                };
            if clash {
                let shown = accessor(&name.name).unwrap_or_else(|| name.name.clone());
                self.error(
                    codes::DUPLICATE,
                    format!("property `{shown}` is specified more than once"),
                    name.span,
                );
                return error_expr(span);
            }
            seen.push(key);
        }
        let has_accessors = props.iter().any(|(n, _)| accessor(&n.name).is_some());
        for (n, _) in props {
            if let Some(p) = accessor(&n.name) {
                self.accessor_names.insert(p);
            }
        }
        if let Some(t) = target.filter(|_| has_accessors) {
            // Check the object literal as an anonymous class with `get#`/`set#`
            // methods, using property/method types from `t` as hints, then
            // coerce to `t`.
            let members = self.members_of(t).unwrap_or_default();
            let mut values: Vec<(String, hir::Expr)> = Vec::new();
            for (name, v) in props {
                if let Some(p) = name.name.getter_of() {
                    let exp = members
                        .methods
                        .iter()
                        .find(|m| m.0 == name.name)
                        .map(|m| Ty::func(Vec::new(), m.2))
                        .or_else(|| {
                            members
                                .fields
                                .iter()
                                .find(|f| f.0 == p)
                                .map(|f| Ty::func(Vec::new(), f.1))
                        });
                    let e = self.check_expr(ctx, v, exp);
                    values.push((method_field(&name.name), e));
                    continue;
                }
                if let Some(p) = name.name.setter_of() {
                    let exp = members
                        .methods
                        .iter()
                        .find(|m| m.0 == name.name)
                        .and_then(|m| m.1.first().copied())
                        .or_else(|| members.fields.iter().find(|f| f.0 == p).map(|f| f.1))
                        .or_else(|| {
                            let getter = method_field(&getter(p));
                            let (_, ret) = values
                                .iter()
                                .find(|(n, _)| *n == getter)?
                                .1
                                .ty
                                .signature()?;
                            Some(ret)
                        })
                        .map(|pt| Ty::func(vec![pt], Ty::Void));
                    let e = self.check_expr(ctx, v, exp);
                    values.push((method_field(&name.name), e));
                    continue;
                }
                let exp_field = members
                    .fields
                    .iter()
                    .find(|f| f.0 == name.name)
                    .map(|f| f.1)
                    .or_else(|| {
                        let g = getter(&name.name);
                        members.methods.iter().find(|m| m.0 == g).map(|m| m.2)
                    });
                if let Some(fty) = exp_field {
                    values.push((name.name.clone(), self.check_expr_coerce(ctx, v, fty)));
                } else if let Some((_, mps, mret)) =
                    members.methods.iter().find(|m| m.0 == name.name)
                {
                    let mty = Ty::func(mps.clone(), *mret);
                    let e = self.check_expr_coerce(ctx, v, mty);
                    values.push((method_field(&name.name), e));
                } else {
                    let e = self.check_expr(ctx, v, None);
                    self.check_storable(&e, v.span);
                    values.push((name.name.clone(), e));
                }
            }
            // Optional properties of the target the literal omits:
            // `undefined` (as for literals without accessors).
            let given = |values: &Vec<(String, hir::Expr)>, n: &str| {
                values
                    .iter()
                    .any(|(v, _)| v == n || *v == method_field(&getter(n)))
            };
            let optional: Vec<(String, Ty)> = members
                .fields
                .iter()
                .map(|(n, t, _)| (n.clone(), *t))
                .chain(members.methods.iter().filter_map(|(n, ps, r)| {
                    let p = n.getter_of()?;
                    // (A function-typed property, not an optional method,
                    // when it has a setter.)
                    let prop = r.non_null().signature().is_none()
                        || members.methods.iter().any(|m| m.0 == setter(p));
                    (ps.is_empty() && prop).then(|| (p.to_string(), *r))
                }))
                .filter(|(_, t)| *t == Ty::Any || *t == Ty::Unknown || t.has_member(Ty::Undefined))
                .collect();
            for (n, t) in optional {
                if !given(&values, &n) {
                    values.push((n, mk(ExprKind::Const(hir::Const::Undefined), t, span)));
                }
            }
            if values.iter().any(|(_, e)| e.ty == Ty::Error) {
                return error_expr(span);
            }
            let shape = Ty::object(values.iter().map(|(n, e)| (n.clone(), e.ty)).collect());
            let order: Vec<String> = values.iter().map(|(n, _)| n.clone()).collect();
            let class = self.shape_class(shape, &order);
            let fields = values
                .into_iter()
                .map(|(name, e)| {
                    let (fi, _) = self.classes[class].field(&name).expect("shape field");
                    (fi as u32, e)
                })
                .collect();
            let obj = mk(
                ExprKind::ObjectLit {
                    class: hir::ClassId(class as u32),
                    fields,
                },
                self.classes[class].ty,
                span,
            );
            return self.coerce(obj, t);
        }
        let (shape, values): (Ty, Vec<(String, hir::Expr)>) = match target {
            Some(t) => {
                let members = self.members_of(t).unwrap_or_default();
                // Combine direct fields and accessor-backed properties
                // (`get#x`) so plain object literals `{ x: 1 }` satisfy
                // accessor-backed interfaces seamlessly.
                let mut all_fields: Vec<(String, Ty)> = members
                    .fields
                    .iter()
                    .map(|(n, fty, _)| (n.clone(), *fty))
                    .collect();
                for (n, _, ret) in &members.methods {
                    if let Some(p) = n.getter_of() {
                        if !all_fields.iter().any(|(f, _)| f == p) {
                            all_fields.push((p.to_string(), *ret));
                        }
                    }
                }
                let plain_methods: Vec<(String, Vec<Ty>, Ty)> = members
                    .methods
                    .iter()
                    .filter(|(n, _, _)| !n.is_getter() && !n.is_setter())
                    .cloned()
                    .collect();
                // Methods are stored as function values in hidden fields
                // `name#fn`; the shape class gets methods calling them.
                let method_fields: Vec<(String, Ty)> = plain_methods
                    .iter()
                    .map(|(n, p, r)| (method_field(n), Ty::func(p.clone(), *r)))
                    .collect();
                let mut values = Vec::new();
                // (Properties an index signature covers: more fields of the
                // object, read by name, see `iface_field_read`.)
                let index_ty = self.iface_index(t).and_then(|i| self.ifaces[i].index_ty);
                let mut extra: Vec<(String, Ty)> = Vec::new();
                for (name, v) in props {
                    let hidden = method_field(&name.name);
                    let method = method_fields.iter().find(|m| m.0 == hidden).map(|m| m.1);
                    match all_fields.iter().find(|f| f.0 == name.name) {
                        Some((_, ty)) => {
                            let ty = *ty;
                            values.push((name.name.clone(), self.check_expr_coerce(ctx, v, ty)));
                        }
                        None if method.is_some() => {
                            let e = self.check_expr_coerce(ctx, v, method.expect("method"));
                            values.push((hidden, e));
                        }
                        None if index_ty.is_some() => {
                            let e = self.check_expr(ctx, v, None);
                            extra.push((name.name.clone(), e.ty));
                            values.push((name.name.clone(), e));
                        }
                        None => {
                            self.error(
                                codes::NO_PROPERTY,
                                format!("type `{t}` has no property `{}`", name.name),
                                name.span,
                            );
                            self.check_expr(ctx, v, None);
                        }
                    }
                }
                for (name, fty) in &all_fields {
                    if !props.iter().any(|(n, _)| &n.name == name) {
                        if fty.is_nullable() {
                            // An omitted optional property is `undefined`.
                            values.push((
                                name.clone(),
                                hir::Expr {
                                    kind: ExprKind::Const(hir::Const::Undefined),
                                    ty: *fty,
                                    span,
                                },
                            ));
                            continue;
                        }
                        self.error(
                            codes::NO_PROPERTY,
                            format!("property `{name}` is missing in an object of type `{t}`"),
                            span,
                        );
                    }
                }
                for (name, _, _) in &plain_methods {
                    if !props.iter().any(|(n, _)| &n.name == name) {
                        self.error(
                            codes::NO_PROPERTY,
                            format!("method `{name}` is missing in an object of type `{t}`"),
                            span,
                        );
                    }
                }
                let shape = Ty::object(
                    all_fields
                        .into_iter()
                        .chain(method_fields)
                        .chain(extra)
                        .collect(),
                );
                (shape, values)
            }
            None => {
                let mut values: Vec<(String, hir::Expr)> = Vec::new();
                for (name, v) in props {
                    if accessor(&name.name).is_some() {
                        // An accessor: a function in hidden field
                        // `get#x#fn`, called by method `get#x` of the
                        // object's class (see `shape_class`). A setter's
                        // parameter has the getter's type.
                        let expected = name.name.setter_of().and_then(|p| {
                            let getter = method_field(&getter(p));
                            let (_, ret) = values
                                .iter()
                                .find(|(n, _)| *n == getter)?
                                .1
                                .ty
                                .signature()?;
                            Some(Ty::func(vec![ret], Ty::Void))
                        });
                        let e = self.check_expr(ctx, v, expected);
                        values.push((method_field(&name.name), e));
                        continue;
                    }
                    // (Inside an `unknown` value, `[]` is an `unknown[]`:
                    // `expect(x).toEqual({ files: [] })`.)
                    let inner = expected
                        .filter(|t| matches!(*t, Ty::Unknown | Ty::Any))
                        .filter(|_| {
                            matches!(v.kind, ast::ExprKind::Array(_) | ast::ExprKind::Object(_))
                        });
                    let e = self.check_expr(ctx, v, inner);
                    self.check_storable(&e, v.span);
                    values.push((name.name.clone(), e));
                }
                let shape = Ty::object(values.iter().map(|(n, e)| (n.clone(), e.ty)).collect());
                (shape, values)
            }
        };
        if values.iter().any(|(_, e)| e.ty == Ty::Error) {
            return error_expr(span);
        }
        let order: Vec<String> = values.iter().map(|(n, _)| n.clone()).collect();
        let class = self.shape_class(shape, &order);
        let fields = values
            .into_iter()
            .map(|(name, e)| {
                let (fi, _) = self.classes[class].field(&name).expect("shape field");
                (fi as u32, e)
            })
            .collect();
        // With accessors, the object has the class type (reads and writes
        // of `x` call them).
        let ty = if has_accessors {
            self.classes[class].ty
        } else {
            target.unwrap_or(shape)
        };
        mk(
            ExprKind::ObjectLit {
                class: hir::ClassId(class as u32),
                fields,
            },
            ty,
            span,
        )
    }
}
