//! Interfaces, object types, type aliases and object literals.
//!
//! Interface-like types (declared interfaces and object type literals) are
//! structural: a value of a class type or another interface-like type is
//! assignable when it has every member with exactly the same type.
//! Values stay plain object references; member access goes through the
//! itable of the object's class for that interface.

use tsl_diagnostics::names::{getter, setter};

pub(crate) mod conform;
pub(crate) mod itable;
pub(crate) mod object;
pub(crate) mod thunk;

use tsl_diagnostics::{codes, map::HashMap, Diagnostic, Span};
use tsl_hir as hir;
use tsl_hir::{ExprKind, FuncId, Place, Ty, TyKind};
use tsl_syntax::ast;

use crate::{
    class::ResolveState,
    hir_build::{error_expr, mk},
    prof, Binding, Checker, FnCtx,
};

/// Construct signature of a constructor / class-value interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CtorSig {
    pub params: Vec<Ty>,
    pub ret: Ty,
    pub rest: bool,
    pub is_abstract: bool,
}

/// The members of an interface-like type.
#[derive(Debug, Clone, Default)]
pub(crate) struct Members {
    /// Name, type, readonly.
    pub fields: Vec<(String, Ty, bool)>,
    /// Name, parameter types, return type.
    pub methods: Vec<(String, Vec<Ty>, Ty)>,
    /// Interface methods whose last parameter is a rest parameter (`...xs:
    /// T[]`).
    pub rest_methods: tsl_diagnostics::map::HashSet<String>,
    /// Generic methods: name, the interface declaring it, the index of its
    /// signature there, and its number of type parameters.
    pub generic: Vec<(String, usize, usize, usize)>,
    /// Construct signature (`new (...) => Ret`), when this interface
    /// describes a class / constructor value.
    pub ctor: Option<CtorSig>,
    /// Overloaded methods (several signatures of one name): their
    /// signatures (parameter types, return type), in order. The method in
    /// `methods` then has the dispatch signature: each parameter the union
    /// of the signatures' (`undefined` where one has fewer), the result the
    /// union of theirs.
    pub overloads: HashMap<String, Vec<(Vec<Ty>, Ty)>>,
}

pub(crate) struct IfaceInfo {
    pub name: String,
    pub ty: Ty,
    pub sigs: Vec<ast::MemberSig>,
    pub extends: Vec<(ast::Ident, Vec<ast::TypeExpr>)>,
    /// (Shared: read far more often than made.)
    pub members: std::rc::Rc<Members>,
    pub state: ResolveState,
    /// Non-empty for generic interface templates (never resolved).
    pub type_params: Vec<ast::TypeParam>,
    /// Type parameter bindings of a generic interface instance.
    pub type_args: Vec<(String, Ty)>,
    pub template: Option<usize>,
    /// The instances of generic methods called on this interface type:
    /// name, type arguments, parameter types and return type. They follow
    /// `members.methods` in the interface's method list.
    pub generic_instances: Vec<(String, Vec<Ty>, Vec<Ty>, Ty)>,
    /// The class it extends, directly or through its bases (`interface
    /// Buffer extends Uint8Array`): its values are taken as instances of
    /// it, checked when converted to it (see `coerce`).
    pub class_base: Option<usize>,
    /// The value type of its string index signature (see
    /// `ast::InterfaceDecl::index`), as declared and as resolved.
    pub index: Option<ast::TypeExpr>,
    pub index_ty: Option<Ty>,
}

impl Checker<'_> {
    pub(crate) fn declare_interface(&mut self, d: &ast::InterfaceDecl) {
        // Declaration merging: another declaration of an interface of this
        // name in the same scope adds its members (as in TypeScript; also
        // `declare module "x" { interface I { ... } }` in a module, which
        // the driver names as `x`'s `I`).
        let existing = self
            .type_scope
            .get(&d.name.name)
            .or_else(|| self.module_scope.get(&d.name.name))
            .copied();
        if let Some(Binding::Interface(i)) = existing {
            let namespaced = d.name.name.contains('.') || d.name.name.starts_with('#');
            let same_scope = namespaced
                || self.global_file_ifaces.contains(&i)
                    == self.module.global_files.contains(&d.name.span.file);
            if same_scope
                && self.in_prelude(d.name.span) == self.prelude_ifaces.contains(&i)
                && matches!(self.ifaces[i].state, ResolveState::Pending)
                && self.ifaces[i].type_params.len() == d.type_params.len()
                && self.ifaces[i].template.is_none()
            {
                self.ifaces[i].sigs.extend(d.members.iter().cloned());
                self.ifaces[i].extends.extend(d.extends.iter().cloned());
                if self.ifaces[i].index.is_none() {
                    self.ifaces[i].index = d.index.clone();
                }
                return;
            }
        }
        let idx = self.ifaces.len();
        if self.in_prelude(d.name.span) {
            self.prelude_ifaces.insert(idx);
        }
        if self.module.global_files.contains(&d.name.span.file) {
            self.global_file_ifaces.insert(idx);
        }
        self.ifaces.push(IfaceInfo {
            name: d.name.name.clone(),
            ty: Ty::new_interface(&d.name.name),
            sigs: d.members.clone(),
            extends: d.extends.clone(),
            members: Default::default(),
            state: ResolveState::Pending,
            type_params: d.type_params.clone(),
            type_args: Vec::new(),
            template: None,
            generic_instances: Vec::new(),
            class_base: None,
            index: d.index.clone(),
            index_ty: None,
        });
        self.declare_module_name(&d.name, Binding::Interface(idx));
    }

    /// Resolves an object type literal.
    pub(crate) fn object_type(&mut self, sigs: &[ast::MemberSig], span: Span) -> Ty {
        let needs_iface = sigs.iter().any(|s| match s {
            ast::MemberSig::Property {
                name,
                ty,
                readonly,
                optional,
            } => {
                (*readonly && self.accessor_names.contains(&name.name))
                    || (*optional && matches!(ty, ast::TypeExpr::Func { .. }))
            }
            _ => true,
        });
        if !needs_iface {
            let mut fields = Vec::new();
            for s in sigs {
                if let ast::MemberSig::Property {
                    name, ty, optional, ..
                } = s
                {
                    let t = self.resolve_type(ty);
                    let t = if *optional {
                        Ty::union([t, Ty::Undefined])
                    } else {
                        t
                    };
                    if fields.iter().any(|(n, _)| n == &name.name) {
                        self.error(
                            codes::DUPLICATE,
                            format!("property `{}` is declared more than once", name.name),
                            name.span,
                        );
                        continue;
                    }
                    fields.push((name.name.clone(), t));
                }
            }
            let ty = Ty::object(fields);
            self.record_sig_discriminants(ty, sigs);
            return ty;
        }
        // With methods: an anonymous interface.
        let idx = self.ifaces.len();
        let ty = Ty::new_interface("{ ... }");
        self.ifaces.push(IfaceInfo {
            name: "{ ... }".into(),
            ty,
            sigs: sigs.to_vec(),
            extends: Vec::new(),
            members: Default::default(),
            state: ResolveState::Pending,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template: None,
            generic_instances: Vec::new(),
            class_base: None,
            index: None,
            index_ty: None,
        });
        let _ = span;
        // (Its member types resolve where it is written.)
        self.anon_iface_ns.insert(idx, self.ns.clone());
        self.resolve_interface(idx);
        ty
    }

    /// `A & B`: the type with the members of all of them. Object types and
    /// interfaces merge into one (an object type when they have only
    /// properties, an interface otherwise); a primitive with object types
    /// ("branded" primitives, `string & { __tag: "id" }`) is the primitive.
    pub(crate) fn intersection_type(&mut self, tys: Vec<Ty>, span: Span) -> Ty {
        if tys.contains(&Ty::Error) {
            return Ty::Error;
        }
        // `unknown` adds nothing.
        let tys: Vec<Ty> = tys.into_iter().filter(|t| *t != Ty::Unknown).collect();
        if tys.contains(&Ty::Never) {
            return Ty::Never;
        }
        let mut tys = tys;
        tys.dedup();
        if tys.len() == 1 {
            return tys[0];
        }
        // Over a union, of each member (as TypeScript: `A & (B | C)` is
        // `(A & B) | (A & C)`); `null` / `undefined` with object types have
        // no common value.
        if let Some(i) = tys.iter().position(|t| t.is_union()) {
            let rest: Vec<Ty> = tys
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, t)| *t)
                .collect();
            let mut out = Vec::new();
            for m in tys[i].members() {
                if m.is_nullish() && rest.iter().all(|t| t.is_structural()) {
                    continue;
                }
                let mut parts = rest.clone();
                parts.push(m);
                match self.intersection_type(parts, span) {
                    Ty::Error => return Ty::Error,
                    Ty::Never => {}
                    t => out.push(t),
                }
            }
            return if out.is_empty() {
                Ty::Never
            } else {
                Ty::union(out)
            };
        }
        // A function type with object types: a function with properties,
        // its function the hidden property `#call`.
        let is_fn = |t: &Ty| t.signature().is_some() && !t.is_structural();
        if tys.iter().any(is_fn) && !tys.iter().all(is_fn) {
            tys = tys
                .into_iter()
                .map(|t| {
                    if is_fn(&t) {
                        Ty::object(vec![(ast::CALL_MEMBER.to_string(), t)])
                    } else {
                        t
                    }
                })
                .collect();
        }
        let (structural, other): (Vec<Ty>, Vec<Ty>) = tys
            .iter()
            .partition(|t| t.is_structural() || t.dict_value().is_some());
        if let [prim] = other.as_slice() {
            if !prim.is_reference() || prim.repr() == Ty::Str {
                return *prim;
            }
        }
        // A class with object types (`Error & { code?: string }`): the class
        // with the properties it does not declare (design doc 11.17).
        if let [class] = other.as_slice() {
            if let Some(e) = self.class_ext(*class, &structural) {
                return e;
            }
        }
        if !other.is_empty() {
            // Distinct primitives have no common value; classes and unions
            // are not merged.
            let all_prims = other
                .iter()
                .all(|t| !t.is_reference() || t.repr() == Ty::Str);
            if all_prims {
                // The values in all of them (`keyof P & string`: the string
                // keys); distinct primitives have none.
                let meet = |a: Ty, b: Ty| {
                    let mut out = Vec::new();
                    for m in a.members() {
                        for x in b.members() {
                            if m == x || m.lit_within(x) {
                                out.push(m);
                            } else if x.lit_within(m) {
                                out.push(x);
                            } else if let (Some((mb, mv)), Some((xb, xv))) =
                                (m.literals(), x.literals())
                            {
                                let common: Vec<_> =
                                    mv.into_iter().filter(|v| xv.contains(v)).collect();
                                if mb == xb && !common.is_empty() {
                                    out.push(Ty::literal(mb, common));
                                }
                            }
                        }
                    }
                    Ty::union(out)
                };
                let common = other[1..].iter().fold(other[0], |acc, t| meet(acc, *t));
                return if common.members().is_empty() {
                    Ty::Never
                } else {
                    common
                };
            }
            self.error(
                codes::INTERSECTION,
                format!(
                    "an intersection with `{}` is not supported yet",
                    other.iter().find(|t| t.is_reference()).unwrap_or(&other[0])
                ),
                span,
            );
            return Ty::Error;
        }
        let mut merged = Members::default();
        let mut has_methods = false;
        for &t in &structural {
            let Some(m) = self.members_of(t).map(|m| (*m).clone()) else {
                self.error(
                    codes::INTERSECTION,
                    format!("an intersection with `{t}` is not supported yet"),
                    span,
                );
                return Ty::Error;
            };
            if m.ctor.is_some() {
                self.error(
                    codes::INTERSECTION,
                    format!("an intersection with `{t}` is not supported yet"),
                    span,
                );
                return Ty::Error;
            }
            for (name, ty, ro) in m.fields {
                match merged.fields.iter_mut().find(|f| f.0 == name) {
                    None => merged.fields.push((name, ty, ro)),
                    Some(f) if f.1 == ty || self.same_repr_subtype(f.1, ty) => {}
                    Some(f) if self.same_repr_subtype(ty, f.1) => f.1 = ty,
                    Some(f) => {
                        let (a, b) = (f.1, ty);
                        if a.is_structural() && b.is_structural() {
                            f.1 = self.intersection_type(vec![a, b], span);
                        } else {
                            // (No value has both types.)
                            f.1 = Ty::Never;
                        }
                    }
                }
            }
            for (name, ps, r) in m.methods {
                has_methods = true;
                if !merged.methods.iter().any(|x| x.0 == name) {
                    if let Some(o) = m.overloads.get(&name) {
                        merged.overloads.insert(name.clone(), o.clone());
                    }
                    merged.methods.push((name, ps, r));
                }
            }
            // (Generic methods refer to their interfaces' signatures.)
            for g in m.generic {
                has_methods = true;
                if !merged.generic.iter().any(|x| x.0 == g.0) {
                    merged.generic.push(g);
                }
            }
            merged.rest_methods.extend(m.rest_methods);
        }
        if !has_methods {
            let ty = Ty::object(merged.fields.into_iter().map(|(n, t, _)| (n, t)).collect());
            self.inherit_discriminants(ty, &structural);
            return ty;
        }
        let name = structural
            .iter()
            .map(|t| t.to_string())
            .collect::<Vec<_>>()
            .join(" & ");
        let ty = Ty::new_interface(&name);
        self.ifaces.push(IfaceInfo {
            name,
            ty,
            sigs: Vec::new(),
            extends: Vec::new(),
            members: std::rc::Rc::new(merged),
            state: ResolveState::Done,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template: None,
            generic_instances: Vec::new(),
            class_base: None,
            index: None,
            index_ty: None,
        });
        self.inherit_discriminants(ty, &structural);
        ty
    }

    /// The discriminants (literal-typed properties) of `parts` are those of
    /// their intersection `ty` too.
    fn inherit_discriminants(&mut self, ty: Ty, parts: &[Ty]) {
        let found: Vec<((Ty, String), Vec<hir::Const>)> = self
            .discriminants
            .iter()
            .filter(|((t, _), _)| parts.contains(t))
            .map(|((_, n), v)| ((ty, n.clone()), v.clone()))
            .collect();
        for (key, values) in found {
            let entry = self.discriminants.entry(key).or_default();
            for v in values {
                if !entry.contains(&v) {
                    entry.push(v);
                }
            }
        }
    }

    /// `class & objs` (see [`tsl_hir::TyKind::Ext`]): the properties of
    /// object types `objs` that the class does not declare; `None` when an
    /// object type has methods or other members, or the class declares a
    /// property with another type.
    fn class_ext(&mut self, class: Ty, objs: &[Ty]) -> Option<Ty> {
        let (base, mut extra) = match class.ext_parts() {
            Some((b, f)) => (b, f),
            None => (class, Vec::new()),
        };
        let c = self.class_index(base)?;
        for &o in objs {
            let m = self.members_of(o)?;
            if !m.methods.is_empty() || !m.generic.is_empty() || m.ctor.is_some() {
                return None;
            }
            for (name, ty, _) in m.fields.iter().cloned() {
                if let Some((_, f)) = self.classes[c].field(&name) {
                    if f.ty == ty || self.same_repr_subtype(f.ty, ty) {
                        continue;
                    }
                    return None;
                }
                if self.classes[c].method(&name).is_some()
                    || self.classes[c].method(&getter(&name)).is_some()
                {
                    return None;
                }
                match extra.iter().find(|f| f.0 == name) {
                    Some(f) if f.1 == ty => {}
                    Some(_) => return None,
                    None => extra.push((name, ty)),
                }
            }
        }
        if extra.is_empty() {
            return Some(base);
        }
        Some(Ty::ext(base, extra))
    }

    pub(crate) fn resolve_alias(&mut self, name: &ast::Ident, item: usize) -> Ty {
        if let Some(&t) = self.aliases.get(&item) {
            return t;
        }
        if self.resolving_aliases.contains(&item) {
            // An object type that refers to itself (`type Tree = { kids:
            // Tree[] }`): an interface of that name, as TypeScript's object
            // types are structural either way.
            let module = self.module;
            if let ast::Item::TypeAlias {
                ty: ast::TypeExpr::Object(sigs, _),
                ..
            } = &module.items[item]
            {
                if let Some(&idx) = self.recursive_aliases.get(&item) {
                    return self.ifaces[idx].ty;
                }
                let idx = self.ifaces.len();
                let ty = Ty::new_interface(&name.name);
                self.ifaces.push(IfaceInfo {
                    name: name.name.clone(),
                    ty,
                    sigs: sigs.clone(),
                    extends: Vec::new(),
                    members: Default::default(),
                    state: ResolveState::Pending,
                    type_params: Vec::new(),
                    type_args: Vec::new(),
                    template: None,
                    generic_instances: Vec::new(),
                    class_base: None,
                    index: None,
                    index_ty: None,
                });
                self.recursive_aliases.insert(item, idx);
                // (Its code is the alias's module's, whatever names it.)
                let ns = self.item_ns(item);
                self.anon_iface_ns.insert(idx, ns);
                return ty;
            }
            // A union that refers to itself (`type Json = ... | Json[]`):
            // a recursive type, defined once the body is resolved.
            return *self
                .recursive_unions
                .entry(item)
                .or_insert_with(|| Ty::reserve_recursive(&name.name));
        }
        self.resolving_aliases.push(item);
        let module = self.module;
        let ast::Item::TypeAlias {
            ty, type_params, ..
        } = &module.items[item]
        else {
            unreachable!("alias item")
        };
        if !type_params.is_empty() {
            self.resolving_aliases.pop();
            if crate::all_defaulted(type_params) {
                return self
                    .instantiate_alias(item, Vec::new(), name.span)
                    .unwrap_or(Ty::Error);
            }
            return self.needs_type_args(name);
        }
        let ns = self.item_ns(item);
        // (A type declared in a function, hoisted as `#type#N#Name`: its own
        // name, in its body, is itself.)
        let own = match &module.items[item] {
            ast::Item::TypeAlias { name: n, .. } if n.name.contains("#type#") => {
                n.name.rsplit('#').next().map(str::to_string)
            }
            _ => None,
        };
        let pushed = own.is_some();
        if let Some(n) = own {
            self.local_types.push((n, Binding::Alias(item)));
        }
        let waits = self.typeof_waits.as_ref().map(Vec::len);
        let later = self.typeof_later;
        let t = self.with_ns(ns.clone(), |this| this.resolve_type(ty));
        // (Not known yet while a signature waits for a `typeof`, see
        // `late_sigs`: resolved again then, not kept.)
        if self.typeof_waits.as_ref().map(Vec::len) != waits || self.typeof_later != later {
            if pushed {
                self.local_types.pop();
            }
            self.resolving_aliases.pop();
            return t;
        }
        if pushed {
            self.local_types.pop();
        }
        self.resolving_aliases.pop();
        if let Some(&r) = self.recursive_unions.get(&item) {
            let t = if t == Ty::Error {
                t
            } else if r.define_recursive(t) {
                r
            } else {
                self.error(
                    codes::UNKNOWN_TYPE,
                    format!("type alias `{}` refers to itself", name.name),
                    name.span,
                );
                Ty::Error
            };
            self.aliases.insert(item, t);
            return t;
        }
        if let Some(&idx) = self.recursive_aliases.get(&item) {
            let t = self.ifaces[idx].ty;
            self.aliases.insert(item, t);
            self.with_ns(ns, |this| this.resolve_interface(idx));
            return t;
        }
        self.aliases.insert(item, t);
        t
    }

    pub(crate) fn record_sig_discriminants(&mut self, ty: Ty, sigs: &[ast::MemberSig]) {
        let props: Vec<(String, ast::TypeExpr, bool)> = sigs
            .iter()
            .filter_map(|s| match s {
                ast::MemberSig::Property {
                    name, ty, optional, ..
                } => Some((name.name.clone(), ty.clone(), *optional)),
                _ => None,
            })
            .collect();
        self.record_discriminants(ty, props.iter().map(|(n, t, o)| (n.as_str(), t, *o)));
    }

    pub(crate) fn resolve_interface(&mut self, idx: usize) {
        if !self.ifaces[idx].type_params.is_empty() {
            return;
        }
        if self.ifaces[idx].state == ResolveState::Pending {
            let (ty, sigs) = (self.ifaces[idx].ty, self.ifaces[idx].sigs.clone());
            self.record_sig_discriminants(ty, &sigs);
        }
        let env = self.ifaces[idx].type_args.clone();
        let ns = self.iface_ns(idx);
        // (The object type of a recursive type declared in a function: its
        // name is itself, as in `resolve_alias`.)
        let module = self.module;
        let own = self
            .recursive_aliases
            .iter()
            .find(|(_, &i)| i == idx)
            .and_then(|(&item, _)| match &module.items[item] {
                ast::Item::TypeAlias { name, .. } if name.name.contains("#type#") => name
                    .name
                    .rsplit('#')
                    .next()
                    .map(|n| (n.to_string(), Binding::Alias(item))),
                _ => None,
            });
        let pushed = own.is_some();
        if let Some(b) = own {
            self.local_types.push(b);
        }
        self.with_ns(ns, |this| {
            this.with_type_env(&env, |this| this.resolve_interface_inner(idx))
        });
        if pushed {
            self.local_types.pop();
        }
    }

    fn resolve_interface_inner(&mut self, idx: usize) {
        match self.ifaces[idx].state {
            ResolveState::Done => return,
            // (Its own members are known: see below.)
            ResolveState::InProgress => return,
            ResolveState::Pending => {}
        }
        self.ifaces[idx].state = ResolveState::InProgress;
        let mut members = Members::default();
        let sigs_list = self.ifaces[idx].sigs.clone();
        let has_ctor = members.ctor.is_some()
            || sigs_list
                .iter()
                .any(|s| matches!(s, ast::MemberSig::Ctor { .. }));
        for (si, sig) in sigs_list.into_iter().enumerate() {
            match sig {
                ast::MemberSig::Property {
                    name,
                    ty,
                    readonly,
                    optional,
                } => {
                    let t = self.resolve_type(&ty);
                    let t = if optional {
                        Ty::union([t, Ty::Undefined])
                    } else {
                        t
                    };
                    let is_opt_method = optional && matches!(ty, ast::TypeExpr::Func { .. });
                    if has_ctor || is_opt_method || self.accessor_names.contains(&name.name) {
                        // Accessor-backed property (constructor static,
                        // optional method, or property with a getter/setter
                        // somewhere in the program): dispatched via
                        // `get#`/`set#`.
                        self.accessor_names.insert(name.name.clone());
                        let g = getter(&name.name);
                        if !members.methods.iter().any(|m| m.0 == g) {
                            members.methods.push((g, Vec::new(), t));
                        }
                        if !readonly && !is_opt_method {
                            let s = setter(&name.name);
                            if !members.methods.iter().any(|m| m.0 == s) {
                                members.methods.push((s, vec![t], Ty::Void));
                            }
                        }
                    } else {
                        self.add_member_field(&mut members, &name, t, readonly);
                    }
                }
                ast::MemberSig::Ctor { params, ret, .. } => {
                    let ps = self.param_types(&params);
                    let rest = params.last().is_some_and(|p| p.rest);
                    let r = self.resolve_type(&ret);
                    members.ctor = Some(CtorSig {
                        params: ps.clone(),
                        ret: r,
                        rest,
                        is_abstract: false,
                    });
                    if !members.methods.iter().any(|m| m.0 == "#new") {
                        members.methods.push(("#new".to_string(), ps, r));
                    }
                    if !members.methods.iter().any(|m| m.0 == "#hasInstance") {
                        members.methods.push((
                            "#hasInstance".to_string(),
                            vec![Ty::Unknown],
                            Ty::Bool,
                        ));
                    }
                }
                ast::MemberSig::Method {
                    name,
                    type_params,
                    params,
                    ret,
                } => {
                    if !type_params.is_empty() {
                        if members.methods.iter().any(|m| m.0 == name.name)
                            || members.fields.iter().any(|f| f.0 == name.name)
                        {
                            self.duplicate_member(&name);
                            continue;
                        }
                        members.generic.retain(|g| g.0 != name.name);
                        members
                            .generic
                            .push((name.name.clone(), idx, si, type_params.len()));
                        continue;
                    }
                    let mut ps = Vec::new();
                    let has_rest = params.last().is_some_and(|p| p.rest);
                    for p in &params {
                        match &p.ty {
                            Some(t) => {
                                let mut ty = self.param_type_of(p, t);
                                if p.default.is_some() && ty != Ty::Error {
                                    ty = Ty::union([ty, Ty::Undefined]);
                                }
                                ps.push(ty);
                            }
                            None => {
                                self.implicit_any(p);
                                ps.push(Ty::Error);
                            }
                        }
                    }
                    let r = self.resolve_type(&ret);
                    if members.fields.iter().any(|f| f.0 == name.name) {
                        self.duplicate_member(&name);
                        continue;
                    }
                    match members.methods.iter_mut().find(|m| m.0 == name.name) {
                        Some(m) if m.1 == ps && m.2 == r => {}
                        // Another signature: an overload (rest parameters
                        // excepted).
                        Some(m) if !has_rest && !members.rest_methods.contains(&name.name) => {
                            let sigs = members
                                .overloads
                                .entry(name.name.clone())
                                .or_insert_with(|| vec![(m.1.clone(), m.2)]);
                            sigs.push((ps, r));
                            let (dp, mut dr) = dispatch_sig(sigs);
                            // (Promises of different values,
                            // `Promise<Dirent[]>` and `Promise<string[]>`: a
                            // `Promise<unknown>`, retyped as each overload's
                            // promise, as a union of promises is no promise.)
                            let rets: Vec<Ty> = sigs.iter().map(|s| s.1).collect();
                            if dr.is_union() && rets.iter().all(|&r| self.promise_elem(r).is_some())
                            {
                                dr = self.promise_of(Ty::Unknown, name.span);
                            } else if dr.is_union() && rets.contains(&Ty::Void) {
                                // (`void` for one, a value for another:
                                // `unknown`, converted to each overload's
                                // result, as a union with `void` holds no
                                // value.)
                                dr = Ty::Unknown;
                            }
                            m.1 = dp;
                            m.2 = dr;
                        }
                        Some(_) => self.duplicate_member(&name),
                        None => {
                            if has_rest {
                                members.rest_methods.insert(name.name.clone());
                            }
                            members.methods.push((name.name.clone(), ps, r));
                        }
                    }
                }
            }
        }
        // The interface's own members first, visible while its bases
        // resolve (a base may refer to them: `interface P extends
        // Host {}` with `type Host = { [K in "a"]?: P[K] }`); bases add the
        // members it does not declare.
        self.ifaces[idx].members = std::rc::Rc::new(members.clone());
        if let Some(t) = self.ifaces[idx].index.clone() {
            let ty = self.resolve_type(&t);
            self.ifaces[idx].index_ty = Some(ty);
        }
        for (base, args) in self.ifaces[idx].extends.clone() {
            match self.module_get(&base.name) {
                Some(Binding::Interface(b)) => {
                    // A generic base: its instance for the type arguments
                    // (resolved with this interface's type parameters).
                    let b = if self.ifaces[b].type_params.is_empty() {
                        if let Some(a) = args.first() {
                            self.error(
                                codes::TYPE_MISMATCH,
                                format!("interface `{}` is not generic", base.name),
                                a.span(),
                            );
                        }
                        b
                    } else {
                        let ty = if args.is_empty()
                            && !crate::all_defaulted(&self.ifaces[b].type_params)
                        {
                            self.needs_type_args(&base)
                        } else {
                            self.resolve_generic(&base, &args, base.span)
                        };
                        match Some(ty)
                            .filter(|&t| t != Ty::Error)
                            .and_then(|t| self.iface_index(t))
                        {
                            Some(i) => i,
                            None => {
                                add_call_base(&mut members, ty);
                                continue;
                            }
                        }
                    };
                    if self.ifaces[b].state == ResolveState::InProgress {
                        let name = self.ifaces[idx].name.clone();
                        self.error(
                            codes::NOT_A_CLASS,
                            format!("interface `{name}` extends itself"),
                            base.span,
                        );
                        continue;
                    }
                    self.resolve_interface(b);
                    if let Some(c) = self.ifaces[b].class_base {
                        self.ifaces[idx].class_base.get_or_insert(c);
                    }
                    if let Some(t) = self.ifaces[b].index_ty {
                        self.ifaces[idx].index_ty.get_or_insert(t);
                    }
                    let bm = (*self.ifaces[b].members).clone();
                    for f in bm.fields {
                        if !members.fields.iter().any(|g| g.0 == f.0) {
                            members.fields.push(f);
                        }
                    }
                    for m in bm.methods {
                        if !members.methods.iter().any(|g| g.0 == m.0) {
                            if bm.rest_methods.contains(&m.0) {
                                members.rest_methods.insert(m.0.clone());
                            }
                            if let Some(o) = bm.overloads.get(&m.0) {
                                members.overloads.insert(m.0.clone(), o.clone());
                            }
                            members.methods.push(m);
                        }
                    }
                    for g in bm.generic {
                        if !members.generic.iter().any(|x| x.0 == g.0) {
                            members.generic.push(g);
                        }
                    }
                    if members.ctor.is_none() {
                        members.ctor = bm.ctor;
                    }
                }
                // Another type with members (a type alias of an object
                // type, `Omit<P, "k">`, a class): its members, as in tsc.
                _ => {
                    let texpr = if args.is_empty() {
                        ast::TypeExpr::Named(base.clone())
                    } else {
                        ast::TypeExpr::Generic {
                            name: base.clone(),
                            args: args.clone(),
                            span: base.span,
                        }
                    };
                    let ty = self.resolve_type(&texpr);
                    if ty == Ty::Error || add_call_base(&mut members, ty) {
                        continue;
                    }
                    if let Some(c) = self.class_index(ty) {
                        self.ifaces[idx].class_base.get_or_insert(c);
                    }
                    let Some(bm) = self
                        .members_of(ty)
                        .map(|m| (*m).clone())
                        .or_else(|| self.class_members(ty))
                    else {
                        self.error(
                            codes::NOT_A_CLASS,
                            format!("`{}` is not an interface", base.name),
                            base.span,
                        );
                        continue;
                    };
                    for f in bm.fields {
                        if !members.fields.iter().any(|g| g.0 == f.0) {
                            members.fields.push(f);
                        }
                    }
                    for m in bm.methods {
                        if !members.methods.iter().any(|g| g.0 == m.0) {
                            if bm.rest_methods.contains(&m.0) {
                                members.rest_methods.insert(m.0.clone());
                            }
                            if let Some(o) = bm.overloads.get(&m.0) {
                                members.overloads.insert(m.0.clone(), o.clone());
                            }
                            members.methods.push(m);
                        }
                    }
                    for g in bm.generic {
                        if !members.generic.iter().any(|x| x.0 == g.0) {
                            members.generic.push(g);
                        }
                    }
                }
            }
        }
        let info = &mut self.ifaces[idx];
        info.members = std::rc::Rc::new(members);
        info.state = ResolveState::Done;
    }

    fn add_member_field(&mut self, members: &mut Members, name: &ast::Ident, t: Ty, ro: bool) {
        if members.methods.iter().any(|m| m.0 == name.name) {
            self.duplicate_member(name);
            return;
        }
        match members.fields.iter().find(|f| f.0 == name.name) {
            Some(f) if f.1 == t => {}
            Some(_) => self.duplicate_member(name),
            None => members.fields.push((name.name.clone(), t, ro)),
        }
    }

    fn duplicate_member(&mut self, name: &ast::Ident) {
        self.error(
            codes::DUPLICATE,
            format!(
                "member `{}` conflicts with another member of the same name",
                name.name
            ),
            name.span,
        );
    }

    /// The public instance members of class type `ty`, for an interface
    /// extending the class (as in TypeScript).
    pub(crate) fn class_members(&mut self, ty: Ty) -> Option<Members> {
        let c = self.class_index(ty)?;
        self.resolve_class(c);
        let mut m = Members::default();
        for f in &self.classes[c].fields {
            if f.access == ast::Access::Public {
                m.fields.push((f.name.clone(), f.ty, f.readonly));
            }
        }
        let methods: Vec<(String, FuncId)> = self.classes[c]
            .methods
            .iter()
            .filter(|x| x.access == ast::Access::Public)
            .map(|x| (x.name.clone(), x.func))
            .collect();
        for (name, f) in methods {
            let info = &self.funcs[f.0 as usize];
            if let Some(r) = info.ret {
                m.methods.push((name, info.params.clone(), r));
            }
        }
        Some(m)
    }

    /// The members of an interface-like type.
    pub(crate) fn members_of(&mut self, ty: Ty) -> Option<std::rc::Rc<Members>> {
        prof("members_of", || self.members_of_(ty))
    }

    fn members_of_(&mut self, ty: Ty) -> Option<std::rc::Rc<Members>> {
        match ty.kind() {
            TyKind::Object(fields) => {
                let mut direct = Vec::new();
                let mut methods = Vec::new();
                for (n, t) in fields {
                    if self.accessor_names.contains(&n) {
                        methods.push((getter(&n), Vec::new(), t));
                        methods.push((setter(&n), vec![t], Ty::Void));
                    } else {
                        direct.push((n, t, false));
                    }
                }
                Some(std::rc::Rc::new(Members {
                    overloads: Default::default(),
                    fields: direct,
                    methods,
                    rest_methods: Default::default(),
                    generic: Vec::new(),
                    ctor: None,
                }))
            }
            TyKind::Interface(uid) => {
                let _ = uid;
                let idx = self.iface_index(ty)?;
                self.resolve_interface(idx);
                Some(self.ifaces[idx].members.clone())
            }
            _ => None,
        }
    }

    /// Registers an interface-like type that is accessed dynamically.
    pub(crate) fn iface_id(&mut self, ty: Ty) -> hir::IfaceId {
        if let Some(&i) = self.used_iface_ids.get(&ty) {
            return hir::IfaceId(i);
        }
        let id = self.used_ifaces.len() as u32;
        self.used_ifaces.push(ty);
        self.used_iface_ids.insert(ty, id);
        hir::IfaceId(id)
    }

    /// `object.name` on an interface-like type.
    pub(crate) fn iface_field_read(
        &mut self,
        obj: hir::Expr,
        property: &ast::Ident,
        span: Span,
    ) -> Option<hir::Expr> {
        let members = self.members_of(obj.ty)?;
        if let Some(i) = members.fields.iter().position(|f| f.0 == property.name) {
            let ty = members.fields[i].1;
            let iface = self.iface_id(obj.ty);
            return Some(mk(
                ExprKind::Load(Place::IfaceField {
                    object: Box::new(obj),
                    iface,
                    member: i as u32,
                }),
                ty,
                span,
            ));
        }
        let gname = getter(&property.name);
        if let Some(gi) = members.methods.iter().position(|m| m.0 == gname) {
            let ret = members.methods[gi].2;
            let iface = self.iface_id(obj.ty);
            return Some(mk(
                ExprKind::CallIface {
                    iface,
                    method: gi as u32,
                    args: vec![obj],
                },
                ret,
                span,
            ));
        }
        if members
            .methods
            .iter()
            .any(|m| m.0 == setter(&property.name))
        {
            self.error(
                codes::NO_PROPERTY,
                format!("property `{}` has a setter but no getter", property.name),
                property.span,
            );
            return Some(error_expr(span));
        }
        // A property its index signature covers: read by name (P2003).
        if let Some(t) = self
            .iface_index(obj.ty)
            .and_then(|i| self.ifaces[i].index_ty)
            .filter(|_| !members.methods.iter().any(|m| m.0 == property.name))
        {
            return Some(self.ext_read(obj, &property.name, t, span));
        }
        let msg = if members.methods.iter().any(|m| m.0 == property.name) {
            "using a method as a value is not implemented yet".to_string()
        } else {
            format!("type `{}` has no property `{}`", obj.ty, property.name)
        };
        self.error(codes::NO_PROPERTY, msg, property.span);
        Some(error_expr(span))
    }

    pub(crate) fn iface_field_place(
        &mut self,
        obj: hir::Expr,
        property: &ast::Ident,
    ) -> Option<Option<(Place, Ty)>> {
        let members = self.members_of(obj.ty)?;
        let Some(i) = members.fields.iter().position(|f| f.0 == property.name) else {
            self.error(
                codes::NO_PROPERTY,
                format!("type `{}` has no field `{}`", obj.ty, property.name),
                property.span,
            );
            return Some(None);
        };
        let (_, ty, readonly) = members.fields[i].clone();
        if readonly {
            self.error(
                codes::ASSIGN_CONST,
                format!(
                    "cannot assign to `{}` because it is read-only",
                    property.name
                ),
                property.span,
            );
            return Some(None);
        }
        let iface = self.iface_id(obj.ty);
        Some(Some((
            Place::IfaceField {
                object: Box::new(obj),
                iface,
                member: i as u32,
            },
            ty,
        )))
    }

    pub(crate) fn iface_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> Option<hir::Expr> {
        let members = self.members_of(obj.ty)?;
        if let Some(g) = members.generic.iter().find(|g| g.0 == method.name).cloned() {
            return Some(self.generic_iface_call(ctx, obj, &members, g, type_args, args, span));
        }
        if let Some(t) = type_args.first() {
            self.error(codes::TYPE_MISMATCH, "this method is not generic", t.span());
        }
        let Some(i) = members.methods.iter().position(|m| m.0 == method.name) else {
            if members.fields.iter().any(|f| f.0 == method.name)
                || members.methods.iter().any(|m| m.0 == getter(&method.name))
            {
                let value = self.iface_field_read(obj, method, span)?;
                return Some(self.call_value(ctx, value, args, span));
            }
            let msg = format!("type `{}` has no method `{}`", obj.ty, method.name);
            self.error(codes::NO_PROPERTY, msg, method.span);
            self.check_args_only(ctx, args);
            return Some(error_expr(span));
        };
        let (_, params, ret) = members.methods[i].clone();
        if let Some(sigs) = members.overloads.get(&method.name).cloned() {
            let iface = self.iface_id(obj.ty);
            return Some(self.iface_overload_call(
                ctx,
                obj,
                (iface, i as u32),
                &method.name,
                (&params, ret),
                &sigs,
                args,
                span,
            ));
        }
        let has_rest = members.rest_methods.contains(&method.name);
        let iface = self.iface_id(obj.ty);
        let mut all = vec![obj];
        if has_rest && !params.is_empty() {
            let fixed = params.len() - 1;
            let split = args.len().min(fixed);
            all.extend(self.check_args(ctx, &method.name, &params[..fixed], &args[..split], span));
            all.push(self.rest_array(ctx, &args[split..], params[fixed], span));
        } else {
            all.extend(self.check_args(ctx, &method.name, &params, args, span));
        }
        Some(mk(
            ExprKind::CallIface {
                iface,
                method: i as u32,
                args: all,
            },
            ret,
            span,
        ))
    }

    /// A call of overloaded interface method `slot` (with the dispatch
    /// signature `dispatch`): the first of `sigs` the arguments match, its
    /// arguments converted to the dispatch parameters (omitted ones
    /// `undefined`) and the result converted to its return type.
    #[allow(clippy::too_many_arguments)]
    fn iface_overload_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        (iface, slot): (hir::IfaceId, u32),
        name: &str,
        (params, ret): (&[Ty], Ty),
        sigs: &[(Vec<Ty>, Ty)],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let mut last = Vec::new();
        for (ps, r) in sigs {
            let mark = self.diags.len();
            let Some(checked) = self.check_overload_args(ctx, ps, false, args, Vec::new()) else {
                crate::overload::keep_errors(&mut last, self.diags.split_off(mark));
                continue;
            };
            let mut all = vec![obj];
            for (k, &p) in params.iter().enumerate() {
                let e = match checked.get(k).cloned().flatten() {
                    Some(e) => self.coerce(e, p),
                    None => mk(ExprKind::Const(hir::Const::Undefined), p, span),
                };
                all.push(e);
            }
            let call = mk(
                ExprKind::CallIface {
                    iface,
                    method: slot,
                    args: all,
                },
                ret,
                span,
            );
            return self.convert_overload_ret(call, ret, *r);
        }
        for a in args {
            let mark = self.diags.len();
            self.check_expr(ctx, a, None);
            self.diags.truncate(mark);
        }
        let list: Vec<String> = sigs
            .iter()
            .map(|(ps, r)| {
                let ps: Vec<String> = ps.iter().map(|t| t.to_string()).collect();
                format!("`{name}({}): {r}`", ps.join(", "))
            })
            .collect();
        self.diags.push(
            Diagnostic::error(
                codes::TYPE_MISMATCH,
                format!("no overload of `{name}` matches this call"),
            )
            .with_span(span)
            .with_note(format!("the overloads are {}", list.join(", "))),
        );
        for d in last {
            if d.severity == tsl_diagnostics::Severity::Error {
                self.diags.push(d);
            }
        }
        error_expr(span)
    }

    /// `obj.m<T>(args)` for generic method `g` of interface type `obj.ty`:
    /// a call of the interface method for the instance.
    #[allow(clippy::too_many_arguments)]
    fn generic_iface_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        members: &Members,
        (name, decl, si, _): (String, usize, usize, usize),
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let ast::MemberSig::Method {
            type_params,
            params,
            ret,
            ..
        } = self.ifaces[decl].sigs[si].clone()
        else {
            unreachable!("a method signature")
        };
        let outer = self.ifaces[decl].type_args.clone();
        let sig = crate::generics::GenericSig {
            type_params: &type_params,
            params: &params,
            ret: Some(&ret),
            outer: outer.clone(),
            ns: self.iface_ns(decl),
        };
        let Some((tys, checked)) = self.infer_call(ctx, &sig, type_args, args, span) else {
            return error_expr(span);
        };
        // (The signature's types resolve where the interface is declared.)
        let decl_ns = self.iface_ns(decl);
        let tys = self.with_ns(decl_ns.clone(), |this| {
            this.with_defaults(&type_params, tys, &outer)
        });
        let Some(env) = self.with_ns(decl_ns.clone(), |this| {
            this.with_type_env(&outer, |this| {
                this.type_arguments(&type_params, &tys, &name, span)
            })
        }) else {
            return error_expr(span);
        };
        let mut full = outer;
        full.extend(env);
        let (ptys, rty) = self.with_ns(decl_ns, |this| {
            this.with_type_env(&full, |this| {
                // (An optional parameter's type with `undefined`.)
                let ps: Vec<Ty> = params
                    .iter()
                    .map(|p| match &p.ty {
                        Some(t) if p.optional => Ty::union([this.resolve_type(t), Ty::Undefined]),
                        Some(t) => this.resolve_type(t),
                        None => Ty::Error,
                    })
                    .collect();
                (ps, this.resolve_type(&ret))
            })
        });
        let Some(owner) = self.iface_index(obj.ty) else {
            return error_expr(span);
        };
        let insts = &mut self.ifaces[owner].generic_instances;
        let k = match insts.iter().position(|x| x.0 == name && x.1 == tys) {
            Some(k) => k,
            None => {
                insts.push((name.clone(), tys, ptys.clone(), rty));
                insts.len() - 1
            }
        };
        let iface = self.iface_id(obj.ty);
        let mut all = vec![obj];
        all.extend(self.instance_args(ctx, &name, &ptys, args, checked, span));
        mk(
            ExprKind::CallIface {
                iface,
                method: (members.methods.len() + k) as u32,
                args: all,
            },
            rty,
            span,
        )
    }
}

/// A base that is a function type (an interface with only a call
/// signature, `interface Accessor<T> { (): T }`): the interface's function,
/// the hidden member `#call` (unless it declares one). Whether it was one.
fn add_call_base(members: &mut Members, ty: Ty) -> bool {
    if ty.signature().is_none() || ty.is_structural() {
        return false;
    }
    if !members.fields.iter().any(|f| f.0 == ast::CALL_MEMBER) {
        members
            .fields
            .push((ast::CALL_MEMBER.to_string(), ty, true));
    }
    true
}

/// The dispatch signature of overloaded interface method signatures `sigs`
/// (see `Members::overloads`).
fn dispatch_sig(sigs: &[(Vec<Ty>, Ty)]) -> (Vec<Ty>, Ty) {
    let n = sigs.iter().map(|s| s.0.len()).max().unwrap_or(0);
    let params = (0..n)
        .map(|i| {
            Ty::union(
                sigs.iter()
                    .map(|s| s.0.get(i).copied().unwrap_or(Ty::Undefined)),
            )
        })
        .collect();
    let ret = Ty::union(sigs.iter().map(|s| s.1));
    (params, ret)
}
