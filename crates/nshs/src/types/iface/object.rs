//! Object literals.

use std::{borrow::Cow, rc::Rc};

use super::{IfaceInfo, Members};
use crate::{
    diagnostics::{
        codes,
        map::{HashMap, HashSet},
        names::{array_index, getter, method_field, sort_index_names, MemberName},
        Diagnostic, Span,
    },
    hir,
    hir::{ExprKind, Ty, TyKind},
    syntax::ast,
    types::{
        class::{ClassInfo, ResolveState},
        hir_build::{error_expr, mk, seq},
        objthis::view_of,
        signature::accepts_undefined,
        synth::{return_call, Params},
        Binding, Checker, FnCtx,
    },
};

/// In `Checker::typeof_pending` for expressions not evaluated.
const TYPES_ONLY: hir::GlobalId = hir::GlobalId(u32::MAX);

/// The hidden name the functions of an expando's object refer to it by,
/// when they do (see `crate::syntax::expando`).
fn expando_self(props: &[(ast::Ident, ast::Expr)]) -> Option<String> {
    use crate::syntax::visit::{walk_expr, VisitMut};
    struct Find(Option<String>);
    impl VisitMut for Find {
        fn visit_expr(&mut self, e: &mut ast::Expr) {
            if self.0.is_some() {
                return;
            }
            if let ast::ExprKind::Ident(id) = &e.kind {
                if id.name.starts_with(crate::syntax::expando::SELF_PREFIX) {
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

/// The object type of the properties `values`.
fn shape_of<N: AsRef<str>>(values: &[(N, hir::Expr)]) -> Ty {
    let field = |(n, e): &(N, hir::Expr)| (n.as_ref().to_string(), e.ty);
    Ty::object(values.iter().map(field).collect())
}

impl Checker<'_> {
    /// A class of the compiler's own, of objects with `fields`.
    pub(super) fn anonymous_class(
        &mut self,
        name: String,
        ty: Ty,
        fields: Vec<(String, Ty)>,
        kind: hir::ClassKind,
    ) -> usize {
        let idx = self.classes.len();
        self.classes.push(ClassInfo {
            name,
            ty,
            item: usize::MAX,
            parent: None,
            fields: fields
                .into_iter()
                .map(|(name, ty)| crate::types::class::FieldInfo {
                    name,
                    ty,
                    readonly: false,
                    access: ast::Access::Public,
                    owner: idx,
                    set_by: idx,
                    narrowed: None,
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
            kind,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template: None,
            generic_methods: Vec::new(),
            late_slots: Vec::new(),
            operators: Vec::new(),
            index: None,
        });
        idx
    }

    /// The anonymous class used for object literals of object type `shape`.
    /// Its fields are in `order` (the properties of the first literal of
    /// that type, as written), so that `JSON.stringify`, `Object.keys`,
    /// `for...in` and `console.log` list them in source order as in
    /// JavaScript; the type itself keeps its properties sorted.
    pub(crate) fn shape_class(&mut self, shape: Ty, order: &[impl AsRef<str>]) -> usize {
        if let Some(&c) = self.shape_classes.get(&shape) {
            return c;
        }
        let TyKind::Object(fields, _) = shape.kind() else {
            unreachable!("object type")
        };
        let mut fields = fields.clone();
        let place = |n: &str| order.iter().position(|o| o.as_ref() == n);
        fields.sort_by_key(|(n, _)| place(n).unwrap_or(usize::MAX));
        sort_index_names(&mut fields, |(n, _)| array_index(n));
        // (Those of a program this one goes on from are laid out as there.)
        if let Some(link) = self.link.filter(|l| !l.shapes.is_empty()) {
            if let Some(order) = link.shapes.get(&self.shape_key(shape, link)) {
                fields
                    .sort_by_key(|(n, _)| order.iter().position(|o| o == n).unwrap_or(usize::MAX));
            }
        }
        let kind = match crate::types::typeops::tuple_elems(shape) {
            Some(_) => hir::ClassKind::Tuple,
            None => hir::ClassKind::ObjectLiteral,
        };
        let name = shape.name();
        let ty = Ty::new_class(&name);
        let name = crate::types::generics::shown_name(name);
        let idx = self.anonymous_class(name, ty, fields, kind);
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
        let params = Params::method(class, self.classes[class].ty, params);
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
        c.methods.push(crate::types::class::MethodInfo {
            name,
            func,
            slot,
            owner: class,
            access: ast::Access::Public,
            is_abstract: false,
            type_args: None,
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
    /// (One said to be of its type with `as` may lack some.)
    pub(crate) fn literal_fits(&mut self, t: Ty, props: &[(ast::Ident, ast::Expr)]) -> Vec<Ty> {
        let found = self.literal_fits_with(t, props, false);
        match found.is_empty() && self.casting_literal {
            true => self.literal_fits_with(t, props, true),
            false => found,
        }
    }

    fn literal_fits_with(
        &mut self,
        t: Ty,
        props: &[(ast::Ident, ast::Expr)],
        may_lack: bool,
    ) -> Vec<Ty> {
        let mut found = Vec::new();
        for m in t.members() {
            if !m.is_structural() || m.is_tuple() {
                continue;
            }
            let Some(members) = self.members_of(m) else {
                continue;
            };
            // (`get x() {}` gives a property `x`, as `x: 1` does.)
            fn property(k: &str) -> Option<&str> {
                k.accessor_of()
            }
            let given = |name: &str| {
                let mut names = props.iter().map(|(k, _)| &k.name);
                may_lack || names.any(|k| k == name || property(k) == Some(name))
            };
            let fits = props.iter().all(|(k, _)| {
                let of = property(&k.name).unwrap_or_default();
                (members.fields.iter()).any(|f| f.0 == k.name || f.0 == of)
                    || members.generic.iter().any(|g| g.0 == k.name)
                    || (members.methods.iter())
                        .any(|m| m.0 == k.name || property(&m.0) == Some(&k.name))
            }) && members.generic.iter().all(|g| given(&g.0))
                && members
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
            if fits && self.told_apart(m, props) != Some(false) {
                found.push(m);
            }
        }
        found
    }

    /// Whether the discriminants among `props` are those of object type `m`
    /// (`None`: there are none).
    fn told_apart(&mut self, m: Ty, props: &[(ast::Ident, ast::Expr)]) -> Option<bool> {
        let mut of = None;
        for (k, v) in props {
            let Some(allowed) = self.discriminant(m, &k.name) else {
                continue;
            };
            let lit = match &v.kind {
                ast::ExprKind::Bool(b) => hir::Const::Bool(*b),
                ast::ExprKind::Str(s) => hir::Const::Str(s.clone()),
                ast::ExprKind::Number { value, .. } => hir::Const::F64(*value),
                _ => continue,
            };
            of = Some(of.unwrap_or(true) && allowed.contains(&lit));
        }
        of
    }

    /// The object type of union `t` that `{ ...x, kind: "a" }` is by the
    /// discriminants written after what is spread.
    pub(crate) fn spread_target(&mut self, t: Ty, props: &[(ast::Ident, ast::Expr)]) -> Option<Ty> {
        let from = props.iter().rposition(|(k, _)| k.name == "...")?;
        let mut found = Vec::new();
        for m in t.members() {
            if m.is_structural() && self.told_apart(m, &props[from + 1..]) == Some(true) {
                found.push(m);
            }
        }
        match found[..] {
            [m] => Some(m),
            _ => None,
        }
    }

    pub(crate) fn object_literal(
        &mut self,
        ctx: &mut FnCtx,
        props: &[(ast::Ident, ast::Expr)],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // (`{}` takes any properties, as in TypeScript.)
        let expected = expected.filter(|t| t.non_null() != Ty::object(Vec::new()));
        if let Some(t) = expected.filter(|t| !t.is_structural()) {
            if let Some(object) = self.literal_of_class(ctx, props, t, span) {
                return object;
            }
        }
        // The functions of a function with properties made from an
        // expando refer to it by a hidden name (see
        // `crate::syntax::expando`), bound as `this` is below.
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
            for (key, v) in &mut rewritten {
                if let ast::ExprKind::Lambda(l) = &mut v.kind {
                    if l.is_arrow {
                        continue;
                    }
                    let ast::LambdaBody::Block(b) = &mut l.body else {
                        continue;
                    };
                    // (A generator's body runs later than its call.)
                    // (One with a `this` parameter takes it itself.)
                    let takes = b.stmts.iter().any(|s| {
                        matches!(&s.kind, ast::StmtKind::Let { name, .. } if name.name == "#this")
                    });
                    let given = self.borrowed_methods.contains(&key.name) && !l.is_generator;
                    let given = given && !takes;
                    found |= if given {
                        crate::types::objthis::take_receiver(&mut b.stmts, &name)
                    } else {
                        crate::types::objthis::replace_this(&mut b.stmts, &name)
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
                let mut settled = false;
                for _ in 0..3 {
                    let mut found = Ty::Error;
                    self.probe(ctx, Some(span), |this, ctx| {
                        let g = match guess {
                            Some(g) => g,
                            None => this.self_guess(ctx, props, name),
                        };
                        found = this.bind_self(ctx, props, expected, span, name, g).ty;
                    });
                    settled = found == Ty::Error || Some(found) == guess;
                    if settled {
                        break;
                    }
                    guess = Some(found);
                }
                let guess = guess.unwrap_or(Ty::Error);
                let recursive = match settled {
                    true => None,
                    false => self.recursive_self(ctx, props, expected, span, name, guess),
                };
                recursive.unwrap_or(guess)
            }
        };
        if self_ty == Ty::Error {
            return self.object_literal_inner(ctx, props, expected, span);
        }
        self.bind_self(ctx, props, expected, span, name, self_ty)
    }

    /// The type of an object literal whose methods give the object itself
    /// (`return this`): an interface that refers to itself, with the
    /// properties found from `guess`.
    fn recursive_self(
        &mut self,
        ctx: &mut FnCtx,
        props: &[(ast::Ident, ast::Expr)],
        expected: Option<Ty>,
        span: Span,
        name: &str,
        guess: Ty,
    ) -> Option<Ty> {
        let of = |this: &mut Self, t: Ty| {
            let mut members = Members::default();
            for (name, t) in this.fields_of(t)? {
                let accessor = name.method_of().filter(|m| m.is_getter() || m.is_setter());
                match (accessor, t.signature()) {
                    (Some(m), Some((params, ret))) => {
                        members.methods.push((m.to_string(), params.to_vec(), ret));
                    }
                    _ => members.fields.push((name, t, false)),
                }
            }
            Some(members)
        };
        let members = of(self, guess)?;
        let (idx, ty) = self.literal_interface("{ ... }", members);
        for _ in 0..3 {
            let mut found = Ty::Error;
            self.probe(ctx, Some(span), |this, ctx| {
                found = this.bind_self(ctx, props, expected, span, name, ty).ty;
            });
            let members = std::rc::Rc::new(of(self, found)?);
            let now = &self.ifaces[idx].members;
            if now.fields == members.fields && now.methods == members.methods {
                return Some(ty);
            }
            self.ifaces[idx].members = members;
        }
        None
    }

    /// An interface with these members, not declared.
    pub(super) fn literal_interface(&mut self, name: &str, members: Members) -> (usize, Ty) {
        let idx = self.ifaces.len();
        let ty = Ty::new_interface(name);
        self.ifaces.push(IfaceInfo {
            name: name.into(),
            ty,
            sigs: Rc::default(),
            extends: Vec::new(),
            members: std::rc::Rc::new(members),
            state: ResolveState::Done,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template: None,
            generic_instances: Vec::new(),
            class_base: None,
        });
        self.anon_iface_ns.insert(idx, self.ns.clone());
        (idx, ty)
    }

    /// The first guess of the type of an object literal with methods
    /// using `this`, `name`: of what comes before each property.
    fn self_guess(&mut self, ctx: &mut FnCtx, props: &[(ast::Ident, ast::Expr)], name: &str) -> Ty {
        let mut fields = Vec::new();
        for (k, v) in props {
            let expando = props.first().is_some_and(|p| p.0.name == ast::CALL_MEMBER);
            let ty = match &v.kind {
                ast::ExprKind::Lambda(l) if !l.is_arrow || expando => {
                    // (An untyped setter's parameter has the getter's type.)
                    let read = k.name.setter_of().map(getter);
                    let read = (fields.iter())
                        .find(|f: &&(String, Ty)| Some(&f.0) == read.as_ref())
                        .and_then(|f| Some([f.1.signature()?.1]));
                    let (params, _) =
                        self.closure_param_types(&l.params, read.as_ref().map(|t| &t[..]));
                    let ret = match &l.ret {
                        Some(t) => self.resolve_type(t),
                        None => Ty::Never,
                    };
                    Ty::func_rest(params, ret, l.params.last().is_some_and(|p| p.rest))
                }
                ast::ExprKind::Later(_) => {
                    self.declare_self(ctx, name, Ty::object(fields.clone()));
                    self.check_expr(ctx, v, None).ty
                }
                _ => self.check_expr(ctx, v, None).ty,
            };
            fields.push((k.name.clone(), ty));
        }
        Ty::object(fields)
    }

    /// Declares the hidden variable `name` of an object literal, and one of
    /// the type other objects its methods are called on are seen as.
    fn declare_self(&mut self, ctx: &mut FnCtx, name: &str, ty: Ty) -> hir::LocalId {
        ctx.boxed_names.insert(name.to_string());
        let id = ctx.add_local(name, ty);
        let binding = Binding::Local { id, mutable: true };
        let view = self.public_view(ty);
        let view = Binding::Local {
            id: ctx.add_local(&view_of(name), view),
            mutable: false,
        };
        let scope = ctx.scopes.last_mut().expect("scope");
        scope.insert(name.to_string(), binding);
        scope.insert(view_of(name), view);
        id
    }

    /// The type of the objects with the properties of `ty`, that of an
    /// object literal, whatever they are: its methods are functions, its
    /// accessors values.
    fn public_view(&mut self, ty: Ty) -> Ty {
        let fields = self.fields_of(ty).unwrap_or_default();
        if fields.iter().all(|f| f.0.method_of().is_none()) {
            return ty;
        }
        let public = fields.into_iter().filter_map(|(name, t)| {
            let Some(method) = name.method_of() else {
                return Some((name, t));
            };
            match method.getter_of() {
                Some(property) => Some((property.to_string(), t.signature()?.1)),
                None if method.is_setter() => None,
                None => Some((method.to_string(), t)),
            }
        });
        Ty::object(public.collect())
    }

    /// The value of a property of an expando function which is assigned
    /// `values` later: nothing yet, of their type.
    pub(crate) fn later_value(
        &mut self,
        ctx: &mut FnCtx,
        values: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // (They may read module variables declared between: only their types
        // are asked for.)
        let asked = self.typeof_pending.insert(TYPES_ONLY);
        let mut ty = Ty::Never;
        self.probe(ctx, Some(span), |this, ctx| {
            for v in values {
                let t = this.check_expr(ctx, v, expected).ty;
                ty = crate::types::typeops::common_type(ty, t);
            }
        });
        if asked {
            self.typeof_pending.remove(&TYPES_ONLY);
        }
        if ty == Ty::Error {
            for v in values {
                self.check_expr(ctx, v, expected);
            }
            return error_expr(span);
        }
        crate::types::stmt::zero_value(ty, span)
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
        let local = self.declare_self(ctx, name, self_ty);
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
                init: crate::types::stmt::zero_value(self_ty, span),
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

    /// An object of the class of `shape` with the properties `values`, in
    /// their order; those named in `if_defined` are none when `undefined`.
    pub(crate) fn shape_object<N: AsRef<str>>(
        &mut self,
        shape: Ty,
        values: Vec<(N, hir::Expr)>,
        if_defined: &[impl AsRef<str>],
        span: Span,
    ) -> hir::Expr {
        self.shape_object_without(shape, values, if_defined, &[], span)
    }

    /// [`Self::shape_object`] without values for the properties `omitted`,
    /// which are `undefined` in it: a component has hundreds it is mostly
    /// not given.
    fn shape_object_without<N: AsRef<str>>(
        &mut self,
        shape: Ty,
        values: Vec<(N, hir::Expr)>,
        if_defined: &[impl AsRef<str>],
        omitted: &[&str],
        span: Span,
    ) -> hir::Expr {
        let mut order: Vec<&str> = values.iter().map(|(n, _)| n.as_ref()).collect();
        order.extend(omitted);
        // (Methods and accessors of numbers too: `{ 1() {} }`.)
        sort_index_names(&mut order, |n| {
            let n = n.method_of().unwrap_or(n);
            array_index(n.accessor_of().unwrap_or(n))
        });
        let class = self.shape_class(shape, &order);
        let field = |name: &str| {
            let (i, _) = self.classes[class].field(name).expect("shape field");
            i as u32
        };
        let if_defined = if_defined.iter().map(AsRef::as_ref);
        let if_defined: HashSet<&str> = if_defined.chain(omitted.iter().copied()).collect();
        let own = order.iter().map(|n| {
            let optional = if_defined.contains(n);
            field(n) | if optional { hir::OWN_IF_DEFINED } else { 0 }
        });
        let own = own.collect();
        let fields = (values.into_iter())
            .map(|(name, e)| (field(name.as_ref()), e))
            .collect();
        let class = hir::ClassId(class as u32);
        let literal = ExprKind::ObjectLit { class, fields, own };
        mk(literal, shape, span)
    }

    /// Gives the properties of `object`, when it is an object literal, the
    /// order of `names`.
    pub(crate) fn order_properties(&self, object: &mut hir::Expr, names: &[String]) {
        match &mut object.kind {
            ExprKind::Seq { value, .. } => self.order_properties(value, names),
            ExprKind::ObjectLit { class, own, .. } => {
                let fields = &self.classes[class.0 as usize].fields;
                own.sort_by_key(|&f| {
                    let name = &*fields[(f & !hir::OWN_IF_DEFINED) as usize].name;
                    let name = name.method_of().unwrap_or(name);
                    let name = name.accessor_of().unwrap_or(name);
                    names.iter().position(|n| n == name).unwrap_or(names.len())
                });
            }
            _ => {}
        }
    }

    /// Function `f` as an interface with a call signature whose other
    /// properties are optional (`FC<P>`): an object of it, without them.
    pub(crate) fn callable_object(&mut self, f: &hir::Expr, target: Ty) -> Option<hir::Expr> {
        let span = f.span;
        let call = self.function_type(target)?;
        let (function, d) = self.speculate(|c| c.coerce(f.clone(), call));
        let members = self.members_of(target)?;
        let property = |name: &str| name.is_getter() || name.is_setter();
        if d.has_errors() || members.methods.iter().any(|m| !property(&m.0)) {
            return None;
        }
        let mut values = vec![(ast::CALL_MEMBER.to_string(), function)];
        let mut omitted = Vec::new();
        for (name, ty) in self.fields_of(target)? {
            if name == ast::CALL_MEMBER {
                continue;
            }
            if !accepts_undefined(ty) {
                return None;
            }
            let undefined = ExprKind::Const(hir::Const::Undefined);
            omitted.push(name.clone());
            values.push((name, mk(undefined, ty, span)));
        }
        let mut object = self.shape_object(shape_of(&values), values, &omitted, span);
        object.ty = target;
        Some(object)
    }

    /// Checks `v`, the value of a property (an element) of a literal of no
    /// known type, where `expected` is expected for the whole.
    pub(crate) fn untyped_property(
        &mut self,
        ctx: &mut FnCtx,
        v: &ast::Expr,
        expected: Option<Ty>,
    ) -> hir::Expr {
        // (Inside an `unknown` value, `[]` is an `unknown[]`:
        // `expect(x).toEqual({ files: [] })`.)
        let literal = matches!(v.kind, ast::ExprKind::Array(_) | ast::ExprKind::Object(_));
        let inner = expected.filter(|t| literal && t.is_dynamic());
        let e = self.check_expr(ctx, v, inner);
        let e = self.storable(e);
        // (The properties of an `any` value may be given values of any
        // type.)
        if expected == Some(Ty::Any) && e.ty != Ty::Error {
            return self.coerce(e, Ty::Any);
        }
        e
    }

    /// The function given for method `name` of type `ty` in an object
    /// literal. An iterable's may give an iterator written by hand (see
    /// [`Checker::iterated`]).
    fn method_value(&mut self, ctx: &mut FnCtx, name: &str, v: &ast::Expr, ty: Ty) -> hir::Expr {
        let iterates = matches!(name, "@@iterator" | "@@asyncIterator");
        let ret = ty.signature().filter(|_| iterates).map(|s| s.1);
        let Some((ret, protocol)) = ret.and_then(|r| Some((r, self.iterated(r)?.2))) else {
            return self.check_expr_coerce(ctx, v, ty);
        };
        let checked = ctx.clone();
        let (x, d) = self.speculate(|c| c.check_expr_coerce(ctx, v, ty));
        if !d.has_errors() {
            self.diags.extend(d);
            return x;
        }
        *ctx = checked;
        let f = self.check_expr_coerce(ctx, v, Ty::func(Vec::new(), protocol));
        let params = Params::closure(ty, f.span);
        let call = params.call_captured(f.ty, Vec::new());
        let result = self.convert_result(call, ret);
        self.build_closure("<iterator>", params, f, return_call(result, ret))
    }

    /// `v`, the property of type `ty` of an object literal said to be of a
    /// class type with `as`: it may be `null` or `undefined` all the same
    /// (`{ ...options } as Response`), as what a field holds may.
    fn partial_value(&mut self, ctx: &mut FnCtx, v: &ast::Expr, ty: Ty) -> hir::Expr {
        if !ty.holds_missing() || ty.is_dynamic() {
            return self.check_expr_coerce(ctx, v, ty);
        }
        let any = Ty::union([ty, Ty::Null, Ty::Undefined]);
        let e = self.check_expr_coerce(ctx, v, any);
        self.narrow_expr(e, ty)
    }

    /// `v`, the property of an object literal that is the generic method
    /// `sig` of its type: a generic function, or one with the types of `v`
    /// from there.
    fn generic_member_value(
        &mut self,
        ctx: &mut FnCtx,
        v: &ast::Expr,
        sig: (usize, usize),
    ) -> hir::Expr {
        let untyped = match &v.kind {
            ast::ExprKind::Lambda(l) => l.params.iter().any(|p| p.ty.is_none()) || l.ret.is_none(),
            _ => false,
        };
        let context = self.contextual_type(sig);
        if let Some(ty) = context.filter(|_| untyped) {
            return self.check_expr_coerce(ctx, v, ty);
        }
        let e = self.check_expr(ctx, v, None);
        match context {
            Some(ty) if self.generic_function(e.ty).is_none() => self.coerce(e, ty),
            _ => e,
        }
    }

    /// See [`LiteralShape`].
    fn literal_shape(&mut self, t: Ty) -> Rc<LiteralShape> {
        let members = self.members_of(t).unwrap_or_default();
        let known = self.literal_shapes.get(&t);
        if let Some(known) = known.filter(|s| Rc::ptr_eq(&s.members, &members)) {
            return known.clone();
        }
        // Combine direct fields and accessor-backed properties (`get#x`) so
        // plain object literals `{ x: 1 }` satisfy accessor-backed
        // interfaces seamlessly.
        let mut fields: Vec<(String, Ty)> = (members.fields.iter())
            .map(|(n, ty, _)| (n.clone(), *ty))
            .collect();
        let mut by_name: HashMap<String, LiteralPart> = HashMap::default();
        for (n, ty) in &fields {
            by_name.entry(n.clone()).or_insert(LiteralPart::Field(*ty));
        }
        for (n, _, ret) in &members.methods {
            if let Some(p) = n.getter_of() {
                by_name.entry(p.to_string()).or_insert_with(|| {
                    fields.push((p.to_string(), *ret));
                    LiteralPart::Field(*ret)
                });
            }
        }
        let methods: Vec<(String, String, Ty)> = (members.methods.iter())
            .filter(|(n, _, _)| !n.is_getter() && !n.is_setter())
            .map(|(n, p, r)| {
                let rest = members.rest_methods.contains(n);
                (
                    n.clone(),
                    method_field(n),
                    Ty::func_rest(p.clone(), *r, rest),
                )
            })
            .collect();
        for (n, hidden, ty) in &methods {
            let method = || LiteralPart::Method(hidden.clone(), *ty);
            by_name.entry(n.clone()).or_insert_with(method);
        }
        let mut shape = LiteralShape {
            members,
            fields,
            methods,
            by_name,
            shape: Ty::Error,
        };
        shape.shape = Ty::object(shape.properties().collect());
        let shape = Rc::new(shape);
        self.literal_shapes.insert(t, shape.clone());
        shape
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
        if let Some((dict, v)) = expected.and_then(|t| Some((t, t.dict_value()?))) {
            if let Some((k, _)) = props.iter().find(|(k, _)| k.name.is_accessor()) {
                return self.accessor_in_dict(dict, k.span);
            }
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
            // (`{ 0: "a" }` is no tuple.)
            Some(t) if t.is_tuple() => None,
            Some(t) if t.is_structural() => Some(t),
            Some(t) if t.is_union() => self
                .literal_target(t, props)
                .or_else(|| self.first_literal_target(ctx, t, props, span)),
            // (The type of an object literal with accessors is its class.)
            Some(t)
                if self
                    .class_index(t)
                    .is_some_and(|c| !self.classes[c].anonymous) =>
            {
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
        fn accessor(n: &str) -> Option<&str> {
            n.accessor_of()
        }
        let mut seen: Vec<&str> = Vec::new();
        for (name, _) in props {
            let key = name.name.as_str();
            let clash = seen.contains(&key)
                || match accessor(&name.name) {
                    Some(p) => seen.contains(&p),
                    None => seen.iter().any(|s| accessor(s) == Some(name.name.as_str())),
                };
            if clash {
                let shown = accessor(&name.name).unwrap_or(&name.name);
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
        // The properties the object has only when they are not `undefined`:
        // spread ones here, omitted ones below.
        let mut if_defined: Vec<Cow<str>> = props
            .iter()
            .filter(|(_, v)| matches!(v.kind, ast::ExprKind::IfDefined(_)))
            .map(|(n, _)| Cow::from(&n.name))
            .collect();
        for (n, _) in props {
            if let Some(p) = accessor(&n.name) {
                self.note_accessor(p);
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
                        let mut methods = members.methods.iter();
                        methods
                            .find(|m| m.0.getter_of() == Some(&name.name))
                            .map(|m| m.2)
                    });
                if let Some(fty) = exp_field {
                    values.push((name.name.clone(), self.check_expr_coerce(ctx, v, fty)));
                } else if let Some((_, mps, mret)) =
                    members.methods.iter().find(|m| m.0 == name.name)
                {
                    let rest = members.rest_methods.contains(&name.name);
                    let mty = Ty::func_rest(mps.clone(), *mret, rest);
                    let e = self.method_value(ctx, &name.name, v, mty);
                    values.push((method_field(&name.name), e));
                } else if let Some(sig) = generic_member(&members, &name.name) {
                    let e = self.generic_member_value(ctx, v, sig);
                    values.push((name.name.clone(), e));
                } else {
                    let e = self.check_expr(ctx, v, None);
                    let e = self.storable(e);
                    values.push((name.name.clone(), e));
                }
            }
            // Optional properties of the target the literal omits:
            // `undefined` (as for literals without accessors).
            let given = |values: &Vec<(String, hir::Expr)>, n: &str| {
                values
                    .iter()
                    .any(|(v, _)| v == n || v.method_of().and_then(|m| m.getter_of()) == Some(n))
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
                        || members.methods.iter().any(|m| m.0.setter_of() == Some(p));
                    (ps.is_empty() && prop).then(|| (p.to_string(), *r))
                }))
                .filter(|(_, t)| *t == Ty::Any || *t == Ty::Unknown || t.has_member(Ty::Undefined))
                .collect();
            let missing: Vec<(&str, Ty)> = (optional.iter())
                .filter(|(n, _)| !given(&values, n))
                .map(|(n, t)| (n.as_str(), *t))
                .collect();
            if values.iter().any(|(_, e)| e.ty == Ty::Error) {
                return error_expr(span);
            }
            let fields = values.iter().map(|(n, e)| (n.clone(), e.ty));
            let omitted = missing.iter().map(|&(n, t)| (n.to_string(), t));
            let shape = Ty::object(fields.chain(omitted).collect());
            let omitted: Vec<&str> = missing.iter().map(|m| m.0).collect();
            let mut obj = self.shape_object_without(shape, values, &if_defined, &omitted, span);
            obj.ty = self.classes[self.shape_classes[&shape]].ty;
            return self.coerce(obj, t);
        }
        let of = target.map(|t| (t, self.literal_shape(t)));
        // (Those that have no value, see `Self::shape_object_without`.)
        let mut omitted: Vec<&str> = Vec::new();
        let (shape, values): (Ty, Vec<(Cow<str>, hir::Expr)>) = match &of {
            Some((t, of)) => {
                let t = *t;
                let members = &of.members;
                let mut values = Vec::new();
                let partial = self.casting_literal && self.partial_views.contains(&t);
                // (Properties an index signature covers: more fields of the
                // object, read by name, see `Checker::index_read`.)
                let index = members.index;
                let mut extra: Vec<(String, Ty)> = Vec::new();
                for (name, v) in props {
                    match of.by_name.get(&name.name) {
                        Some(&LiteralPart::Field(ty)) => {
                            let e = match partial {
                                true => self.partial_value(ctx, v, ty),
                                false => self.check_expr_coerce(ctx, v, ty),
                            };
                            values.push((Cow::from(&name.name), e));
                        }
                        Some(LiteralPart::Method(hidden, ty)) => {
                            let ty = *ty;
                            let e = match partial {
                                true if !name.name.starts_with("@@") => {
                                    self.partial_value(ctx, v, ty)
                                }
                                _ => self.method_value(ctx, &name.name, v, ty),
                            };
                            if matches!(v.kind, ast::ExprKind::IfDefined(_)) {
                                if_defined.push(hidden.into());
                            }
                            values.push((hidden.into(), e));
                        }
                        None if generic_member(members, &name.name).is_some() => {
                            let sig = generic_member(members, &name.name).expect("checked");
                            let e = self.generic_member_value(ctx, v, sig);
                            extra.push((name.name.clone(), e.ty));
                            values.push((Cow::from(&name.name), e));
                        }
                        None if index.is_some() => {
                            let e = self.check_expr_coerce(ctx, v, index.expect("checked"));
                            extra.push((name.name.clone(), e.ty));
                            values.push((Cow::from(&name.name), e));
                        }
                        None if partial => {
                            let e = self.check_expr(ctx, v, None);
                            let e = self.storable(e);
                            extra.push((name.name.clone(), e.ty));
                            values.push((Cow::from(&name.name), e));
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
                let given: HashSet<&str> = props.iter().map(|(n, _)| n.name.as_str()).collect();
                let lacks = |name: &str| !partial && !given.contains(name);
                for (name, fty) in &of.fields {
                    if lacks(name) {
                        // An omitted optional property reads as `undefined`.
                        if fty.is_nullable() {
                            omitted.push(name);
                            continue;
                        }
                        // (Said to be of the type, with others in it, see
                        // `Checker::literals_in_cast`: it reads the same.)
                        if self.casting_literal && fty.holds_missing() {
                            if_defined.push(name.into());
                            values.push((name.into(), self.missing_value(*fty, span)));
                            continue;
                        }
                        self.error(
                            codes::NO_PROPERTY,
                            format!("property `{name}` is missing in an object of type `{t}`"),
                            span,
                        );
                    }
                }
                for (name, ..) in &members.generic {
                    if lacks(name) {
                        self.error(
                            codes::NO_PROPERTY,
                            format!("method `{name}` is missing in an object of type `{t}`"),
                            span,
                        );
                    }
                }
                for (name, hidden, ty) in of.methods.iter().filter(|m| lacks(&m.0)) {
                    if self.casting_literal {
                        if_defined.push(hidden.into());
                        values.push((hidden.into(), self.missing_value(*ty, span)));
                    } else {
                        self.error(
                            codes::NO_PROPERTY,
                            format!("method `{name}` is missing in an object of type `{t}`"),
                            span,
                        );
                    }
                }
                let shape = match extra.is_empty() {
                    true => of.shape,
                    false => Ty::object(of.properties().chain(extra).collect()),
                };
                (shape, values)
            }
            None => {
                let mut values: Vec<(Cow<str>, hir::Expr)> = Vec::new();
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
                        values.push((method_field(&name.name).into(), e));
                        continue;
                    }
                    let e = self.untyped_property(ctx, v, expected);
                    values.push((Cow::from(&name.name), e));
                }
                (shape_of(&values), values)
            }
        };
        if values.iter().any(|(_, e)| e.ty == Ty::Error) {
            return error_expr(span);
        }
        let mut object = self.shape_object_without(shape, values, &if_defined, &omitted, span);
        // With accessors, the object has the class type (reads and writes
        // of `x` call them).
        if has_accessors {
            object.ty = self.classes[self.shape_classes[&shape]].ty;
        } else if let Some(t) = target {
            object.ty = t;
        }
        object
    }
}

/// What the object literals of a type have.
pub(crate) struct LiteralShape {
    /// Those of the type this was made of.
    members: Rc<Members>,
    fields: Vec<(String, Ty)>,
    /// Name, the hidden field `name#fn` that stores it as a function value
    /// (the shape class gets methods calling them), and its type.
    methods: Vec<(String, String, Ty)>,
    by_name: HashMap<String, LiteralPart>,
    /// The type of an object with these only.
    shape: Ty,
}

/// What a name is in a [`LiteralShape`].
enum LiteralPart {
    Field(Ty),
    /// The hidden field and the type.
    Method(String, Ty),
}

impl LiteralShape {
    /// The fields of the objects.
    fn properties(&self) -> impl Iterator<Item = (String, Ty)> + '_ {
        let methods = self
            .methods
            .iter()
            .map(|(_, hidden, ty)| (hidden.clone(), *ty));
        self.fields.iter().cloned().chain(methods)
    }
}

/// The signature of the generic method `name` of an object type.
fn generic_member(members: &Members, name: &str) -> Option<(usize, usize)> {
    let of = members.generic.iter().find(|g| g.0 == name)?;
    Some((of.1, of.2))
}
