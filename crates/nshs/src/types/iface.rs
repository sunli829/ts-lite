//! Interfaces, object types, type aliases and object literals.
//!
//! Interface-like types (declared interfaces and object type literals) are
//! structural: a value of a class type or another interface-like type is
//! assignable when it has compatible members (see `conform`).
//! Values stay plain object references; member access goes through the
//! itable of the object's class for that interface.

pub(crate) mod class_literal;
pub(crate) mod conform;
pub(crate) mod generic;
pub(crate) mod itable;
pub(crate) mod object;
pub(crate) mod thunk;

use std::rc::Rc;

use crate::{
    diagnostics::{
        codes,
        map::{HashMap, HashSet},
        names::{getter, setter, MemberName, NEW_MEMBER},
        Diagnostic, Span,
    },
    hir,
    hir::{ExprKind, Place, Ty, TyKind},
    syntax::ast,
    types::{
        class::{MethodInfo, ResolveState},
        hir_build::{error_expr, mk},
        overload::{Matched, MethodSig, Overload},
        prof,
        signature::Signature,
        synth::{return_call, Params},
        Binding, Checker, FnCtx,
    },
};

/// The methods with several signatures in `sigs`, one of them generic.
fn generic_overloads(sigs: &[ast::MemberSig]) -> HashSet<String> {
    let mut seen: HashMap<&str, (usize, bool)> = HashMap::default();
    for s in sigs {
        if let ast::MemberSig::Method {
            name, type_params, ..
        } = s
        {
            let of = seen.entry(&name.name).or_default();
            *of = (of.0 + 1, of.1 || !type_params.is_empty());
        }
    }
    let several = seen
        .into_iter()
        .filter(|(_, (n, generic))| *n > 1 && *generic);
    several.map(|(name, _)| name.to_string()).collect()
}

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
    pub rest_methods: crate::diagnostics::map::HashSet<String>,
    /// Generic methods: name, the interface declaring it, the index of its
    /// signature there, and its number of type parameters.
    pub generic: Vec<(String, usize, usize, usize)>,
    /// The members whose types are `this` (see [`crate::types::thistype`]).
    pub of_this: crate::diagnostics::map::HashSet<String>,
    /// Construct signature (`new (...) => Ret`), when this interface
    /// describes a class / constructor value.
    pub ctor: Option<CtorSig>,
    /// Overloaded methods (several signatures of one name): their
    /// signatures, in order. The method in `methods` then has the dispatch
    /// signature (see `overload::dispatch_sig`).
    pub overloads: HashMap<String, Vec<MethodSig>>,
    /// Those with a generic signature, with the interface declaring them:
    /// `overloads` has their type parameters as `any` (or as the
    /// constraints), a call finds the types.
    pub generic_overloads: HashMap<String, usize>,
    /// The value type of its index signature (`[key: string]: T` next to
    /// other members): that of the properties it does not declare, read by
    /// name. (Its values are open: some have other members.)
    pub index: Option<Ty>,
}

impl Members {
    /// Whether they are those of `{}`.
    pub fn is_nothing(&self) -> bool {
        let named = self.fields.is_empty() && self.methods.is_empty() && self.generic.is_empty();
        named && self.ctor.is_none() && self.index.is_none()
    }

    /// The signature of method `i`.
    pub fn signature(&self, i: usize) -> Signature {
        let (name, params, ret) = &self.methods[i];
        Signature {
            params: params.clone(),
            rest: self.rest_methods.contains(name),
            ret: *ret,
        }
    }

    /// The signature to match and call a class method with. A write through
    /// an `unknown` property must check the value at a narrower setter, as
    /// for an `any` argument. The interface itself still exposes `unknown`.
    pub(super) fn implementation_signature(&self, i: usize) -> Signature {
        let mut sig = self.signature(i);
        if sig.params == [Ty::Unknown] && self.methods[i].0.is_setter() {
            sig.params[0] = Ty::Any;
        }
        sig
    }

    /// Adds property `name` as accessors, `get#name` and, unless
    /// `readonly`, `set#name`.
    fn add_accessors(&mut self, name: &str, ty: Ty, readonly: bool) {
        let get = (getter(name), Vec::new(), ty);
        let set = (setter(name), vec![ty], Ty::Void);
        for m in std::iter::once(get).chain((!readonly).then_some(set)) {
            if !self.methods.iter().any(|x| x.0 == m.0) {
                self.methods.push(m);
            }
        }
    }

    /// Takes the properties out, name, type and readonly; `accessors` gets
    /// the names of those that are accessors.
    fn take_properties(&mut self, accessors: &mut HashSet<String>) -> Vec<(String, Ty, bool)> {
        let mut properties = std::mem::take(&mut self.fields);
        let setters: HashSet<String> = (self.methods.iter())
            .filter_map(|m| m.0.setter_of().map(str::to_string))
            .collect();
        self.methods.retain(|m| {
            if let Some(name) = m.0.getter_of() {
                properties.push((name.to_string(), m.2, !setters.contains(name)));
                accessors.insert(name.to_string());
            }
            !m.0.is_accessor()
        });
        properties
    }

    /// The properties, fields and accessors; `None` when there are other
    /// members too.
    pub(crate) fn only_properties(&self) -> Option<Vec<(String, Ty)>> {
        if self.ctor.is_some() || !self.generic.is_empty() {
            return None;
        }
        let mut properties: Vec<(String, Ty)> =
            self.fields.iter().map(|f| (f.0.clone(), f.1)).collect();
        for (name, _, ty) in &self.methods {
            if let Some(name) = name.getter_of() {
                properties.push((name.to_string(), *ty));
            } else if !name.is_accessor() {
                return None;
            }
        }
        Some(properties)
    }

    /// The type of property `name`, a field's or a getter's.
    pub(crate) fn property(&self, name: &str) -> Option<Ty> {
        let field = self.fields.iter().find(|f| f.0 == name).map(|f| f.1);
        field.or_else(|| {
            let get = |m: &&(String, Vec<Ty>, Ty)| m.0.getter_of() == Some(name);
            self.methods.iter().find(get).map(|m| m.2)
        })
    }

    /// Adds the members of a base that these do not declare.
    fn inherit(&mut self, base: Members) {
        let declared: HashSet<String> = self
            .fields
            .iter()
            .map(|f| &f.0)
            .chain(self.methods.iter().map(|m| &m.0))
            .map(|n| n.accessor_of().unwrap_or(n).to_string())
            .collect();
        for f in base.fields {
            if !declared.contains(&f.0) {
                self.fields.push(f);
            }
        }
        let own = |n: &String| declared.contains(n.accessor_of().unwrap_or(n));
        let of_this = base.of_this.into_iter().filter(|n| !own(n));
        self.of_this.extend(of_this);
        for m in base.methods {
            if declared.contains(m.0.accessor_of().unwrap_or(&m.0)) {
                continue;
            }
            if base.rest_methods.contains(&m.0) {
                self.rest_methods.insert(m.0.clone());
            }
            if let Some(o) = base.overloads.get(&m.0) {
                self.overloads.insert(m.0.clone(), o.clone());
            }
            if let Some(i) = base.generic_overloads.get(&m.0) {
                self.generic_overloads.insert(m.0.clone(), *i);
            }
            self.methods.push(m);
        }
        for g in base.generic {
            if !self.generic.iter().any(|x| x.0 == g.0) {
                self.generic.push(g);
            }
        }
        self.index = self.index.or(base.index);
    }
}

pub(crate) struct IfaceInfo {
    pub name: String,
    pub ty: Ty,
    pub sigs: Rc<Vec<ast::MemberSig>>,
    pub extends: Vec<(ast::Ident, Vec<ast::TypeExpr>)>,
    /// (Shared: read far more often than made.)
    pub members: Rc<Members>,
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
}

impl Checker<'_> {
    pub(crate) fn declare_interface(&mut self, d: &ast::InterfaceDecl) {
        self.self_names.insert(d.name.span);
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
            // (The interfaces of a module of the host are the library's, and
            // the program's augmentation of the module adds to them.)
            let same_owner = d.name.name.starts_with('#')
                || self.in_prelude(d.name.span) == self.prelude_ifaces.contains(&i);
            if same_scope
                && same_owner
                && matches!(self.ifaces[i].state, ResolveState::Pending)
                && self.ifaces[i].type_params.len() == d.type_params.len()
                && self.ifaces[i].template.is_none()
            {
                Rc::make_mut(&mut self.ifaces[i].sigs).extend(d.members.iter().cloned());
                self.ifaces[i].extends.extend(d.extends.iter().cloned());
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
            sigs: Rc::new(d.members.clone()),
            extends: d.extends.clone(),
            members: Default::default(),
            state: ResolveState::Pending,
            type_params: d.type_params.clone(),
            type_args: Vec::new(),
            template: None,
            generic_instances: Vec::new(),
            class_base: None,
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
                (*readonly && self.accessors.any(&name.name))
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
        // With methods: an anonymous interface, of the type parameters in
        // scope (what its generic methods are is known when they are called).
        let is_generic = sigs.iter().any(
            |s| matches!(s, ast::MemberSig::Method { type_params, .. } if !type_params.is_empty()),
        );
        let type_args = match is_generic {
            true => self.type_params_in_scope(),
            false => Vec::new(),
        };
        let key = (span, self.ns.clone(), type_args.clone());
        // (Code the compiler writes may be all in one place.)
        let known = self.generic_objects.get(&key).into_iter().flatten();
        if let Some((_, ty)) = known.into_iter().find(|k| k.0 == sigs) {
            return *ty;
        }
        let idx = self.ifaces.len();
        let ty = Ty::new_interface("{ ... }");
        self.ifaces.push(IfaceInfo {
            name: "{ ... }".into(),
            ty,
            sigs: Rc::new(sigs.to_vec()),
            extends: Vec::new(),
            members: Default::default(),
            state: ResolveState::Pending,
            type_params: Vec::new(),
            type_args,
            template: None,
            generic_instances: Vec::new(),
            class_base: None,
        });
        if is_generic {
            let known = self.generic_objects.entry(key).or_default();
            known.push((sigs.to_vec(), ty));
        }
        // (Its member types resolve where it is written.)
        self.anon_iface_ns.insert(idx, self.ns.clone());
        self.resolve_interface(idx);
        self.same_indexed(ty)
    }

    /// `A & B`: the type with the members of all of them. Object types and
    /// interfaces merge into one (an object type when they have only
    /// properties, an interface otherwise); a primitive with object types
    /// ("branded" primitives, `string & { __tag: "id" }`) is the primitive.
    pub(crate) fn intersection_type(&mut self, tys: Vec<Ty>, span: Span) -> Ty {
        if tys.contains(&Ty::Error) {
            return Ty::Error;
        }
        // `unknown` adds nothing; anything with `any` is `any`.
        let tys: Vec<Ty> = tys.into_iter().filter(|t| *t != Ty::Unknown).collect();
        if tys.contains(&Ty::Any) {
            return Ty::Any;
        }
        if tys.contains(&Ty::Never) {
            return Ty::Never;
        }
        let mut tys = tys;
        tys.dedup();
        if tys.len() == 1 {
            return tys[0];
        }
        // A dictionary with objects all of whose properties it covers: a
        // dictionary.
        let dict = tys.iter().copied().find(|t| t.dict_value().is_some());
        if let Some((dict, value)) = dict.and_then(|t| Some((t, t.dict_value()?))) {
            let covered = |c: &mut Self, t: Ty| {
                let members = t.is_structural().then(|| c.members_of(t)).flatten();
                members.is_some_and(|m| {
                    m.methods.is_empty()
                        && m.index.is_none()
                        && m.fields.iter().all(|f| c.extends_ty(f.1, value))
                })
            };
            if tys.iter().all(|&t| t == dict || covered(self, t)) {
                return dict;
            }
        }
        // Over a union, of each member (as TypeScript: `A & (B | C)` is
        // `(A & B) | (A & C)`); `null` / `undefined` with object types have
        // no common value.
        if let Some(i) = (tys.iter()).position(|t| t.is_union() || t.members().len() > 1) {
            let rest: Vec<Ty> = tys
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, t)| *t)
                .collect();
            let mut out = Vec::new();
            for m in tys[i].members() {
                let object = |t: &Ty| t.is_structural() || self.class_index(*t).is_some();
                if m.is_nullish() && rest.iter().all(object) {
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
        // An array with object types: the array with their properties.
        if let [array] = other.as_slice() {
            if let Some(e) = self.array_with(*array, &structural) {
                return e;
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
            let all_prims = other.iter().all(|t| {
                !t.is_reference() || t.repr() == Ty::Str || matches!(*t, Ty::Null | Ty::Undefined)
            });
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
        if let Some(t) = self.late_intersection(&structural) {
            return t;
        }
        let mut merged = Members::default();
        let mut has_methods = false;
        let mut parts = Vec::new();
        for &t in &structural {
            let members = match t.dict_value() {
                Some(v) => Some(Members::of_dictionary(v)),
                None => self.members_of(t).map(|m| (*m).clone()),
            };
            let Some(m) = members else {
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
            parts.push(m);
        }
        // The properties read through accessors in one of them.
        let mut accessors: HashSet<String> = HashSet::default();
        for mut m in parts {
            for (name, ty, ro) in m.take_properties(&mut accessors) {
                match merged.fields.iter_mut().find(|f| f.0 == name) {
                    None => merged.fields.push((name, ty, ro)),
                    Some(f) if f.1 == ty || self.same_repr_subtype(f.1, ty) => {}
                    Some(f) if self.same_repr_subtype(ty, f.1) => f.1 = ty,
                    Some(f) => {
                        let (a, b) = (f.1, ty);
                        if a.is_structural() && b.is_structural() {
                            f.1 = self.intersection_type(vec![a, b], span);
                        } else if !(conform::fn_like(a) && conform::fn_like(b)) {
                            // (`number | undefined` with `number`; `never`
                            // when no value has both types: of literal
                            // types, as no object has. One of the type
                            // `Object.assign` gives may.)
                            let (t, d) = self.speculate(|c| c.intersection_type(vec![a, b], span));
                            let literals = a.widened() != a && b.widened() != b;
                            f.1 = match d.has_errors() || t == Ty::Never {
                                true if literals => Ty::Never,
                                true => Ty::Any,
                                false => t,
                            };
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
                    if let Some(i) = m.generic_overloads.get(&name) {
                        merged.generic_overloads.insert(name.clone(), *i);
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
            merged.index = match (merged.index, m.index) {
                (Some(a), Some(b)) if a != b => Some(self.intersection_type(vec![a, b], span)),
                (a, b) => a.or(b),
            };
        }
        // (Optional methods, `f?(): R`, are an interface's.)
        has_methods |= (merged.fields.iter()).any(|f| {
            accessors.contains(&f.0) && conform::optional_field(f.1) && conform::fn_like(f.1)
        });
        if !has_methods {
            let fields = merged.fields.into_iter().map(|(n, t, _)| (n, t)).collect();
            let ty = match merged.index {
                Some(index) => self.indexed_object(fields, index),
                None => Ty::object(fields),
            };
            self.inherit_discriminants(ty, &structural);
            return ty;
        }
        for (name, ty, readonly) in std::mem::take(&mut merged.fields) {
            if accessors.contains(&name) {
                merged.add_accessors(&name, ty, readonly);
            } else {
                merged.fields.push((name, ty, readonly));
            }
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
            sigs: Rc::default(),
            extends: Vec::new(),
            members: Rc::new(merged),
            state: ResolveState::Done,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template: None,
            generic_instances: Vec::new(),
            class_base: None,
        });
        self.inherit_discriminants(ty, &structural);
        ty
    }

    /// `A & B` where the members of one are being resolved (`interface Code
    /// { inner?: Block[] }` with `type Block = { type: "code" } & Code`): an
    /// interface that takes them when it is first asked for its own.
    fn late_intersection(&mut self, parts: &[Ty]) -> Option<Ty> {
        let late = (self.late_intersections.iter()).find(|(_, p)| p[..] == *parts);
        if let Some((&i, _)) = late {
            return (self.ifaces[i].state != ResolveState::InProgress).then(|| self.ifaces[i].ty);
        }
        if !self.being_resolved(parts) {
            return None;
        }
        let names: Vec<String> = parts.iter().map(Ty::to_string).collect();
        let name = names.join(" & ");
        let ty = Ty::new_interface(&name);
        let idx = self.ifaces.len();
        self.ifaces.push(IfaceInfo {
            name,
            ty,
            sigs: Rc::default(),
            extends: Vec::new(),
            members: Default::default(),
            state: ResolveState::Pending,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template: None,
            generic_instances: Vec::new(),
            class_base: None,
        });
        self.late_intersections.insert(idx, parts.to_vec());
        self.inherit_discriminants(ty, parts);
        Some(ty)
    }

    /// Whether the members of one of `parts` are not known yet.
    fn being_resolved(&self, parts: &[Ty]) -> bool {
        parts.iter().any(|t| {
            self.iface_index(*t).is_some_and(|i| {
                let info = &self.ifaces[i];
                let late = self.late_intersections.get(&i);
                info.state == ResolveState::InProgress
                    || info.state == ResolveState::Pending
                        && late.is_some_and(|p| self.being_resolved(p))
            })
        })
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

    /// `array & objs` (see [`crate::hir::TyKind::Ext`]): `None` when an object
    /// type has anything but properties, or one that arrays have.
    fn array_with(&mut self, array: Ty, objs: &[Ty]) -> Option<Ty> {
        let (base, mut extra) = match array.array_ext() {
            Some((base, fields)) => (base, fields.to_vec()),
            None => (array, Vec::new()),
        };
        base.array_elem()?;
        for &o in objs {
            let fields = self.members_of(o)?.only_properties()?;
            for (name, ty) in fields.into_iter().map(|f| (f.0, f.1)) {
                let own = name == "length"
                    || name.parse::<usize>().is_ok()
                    || matches!(&*name, "push" | "pop")
                    || self
                        .proto_methods
                        .contains_key(&("Array".to_string(), name.clone()));
                match extra.iter().find(|f| f.0 == name) {
                    _ if own => return None,
                    Some(f) if f.1 == ty => {}
                    Some(_) => return None,
                    None => extra.push((name, ty)),
                }
            }
        }
        Some(match extra.is_empty() {
            true => base,
            false => Ty::ext(base, extra),
        })
    }

    /// `class & objs` (see [`crate::hir::TyKind::Ext`]): the properties of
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
            // (`Partial<C>`: nothing more.)
            let named = |f: &(String, Ty, bool)| {
                self.classes[c].field(&f.0).is_some() || self.has_member_named(c, &f.0)
            };
            if m.fields.iter().all(named) {
                let absent_ok = std::mem::replace(&mut self.absent_ok, true);
                let all = self.extends_ty(base, o);
                self.absent_ok = absent_ok;
                if all {
                    continue;
                }
            }
            if !m.methods.is_empty() || !m.generic.is_empty() || m.ctor.is_some() {
                return None;
            }
            for (name, ty, _) in m.fields.iter().cloned() {
                if let Some((_, f)) = self.classes[c].field(&name) {
                    // (As declared, when it is one of `ty` anyway:
                    // `Partial<C>`.)
                    let declared = f.ty;
                    if declared == ty || self.extends_ty(declared, ty) {
                        continue;
                    }
                    return None;
                }
                if self.classes[c].method(&name).is_some()
                    || self.classes[c].getter(&name).is_some()
                {
                    let own = self.property_of(base, &name, Span::default());
                    if own.is_some_and(|own| self.extends_ty(own, ty)) {
                        continue;
                    }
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

    /// The interface alias `item` is, an object type that refers to itself:
    /// the instance `shown` of it with these type arguments. `None` for
    /// another type.
    pub(crate) fn recursive_object(
        &mut self,
        item: usize,
        shown: &str,
        type_args: Vec<(String, Ty)>,
    ) -> Option<Ty> {
        let module = self.module;
        let ast::Item::TypeAlias { ty, .. } = &module.items[item] else {
            return None;
        };
        let (sigs, extends) = object_parts(ty)?;
        let key = (item, type_args.iter().map(|(_, t)| *t).collect());
        if let Some(&idx) = self.recursive_aliases.get(&key) {
            return Some(self.ifaces[idx].ty);
        }
        let idx = self.ifaces.len();
        let ty = Ty::new_interface(shown);
        self.ifaces.push(IfaceInfo {
            name: shown.to_string(),
            ty,
            sigs: Rc::new(sigs),
            extends,
            members: Default::default(),
            state: ResolveState::Pending,
            type_params: Vec::new(),
            type_args,
            template: None,
            generic_instances: Vec::new(),
            class_base: None,
        });
        self.recursive_aliases.insert(key, idx);
        // (Its code is the alias's module's, whatever names it.)
        let ns = self.item_ns(item);
        self.anon_iface_ns.insert(idx, ns);
        Some(ty)
    }

    pub(crate) fn resolve_alias(&mut self, name: &ast::Ident, item: usize) -> Ty {
        if let Some(&t) = self.aliases.get(&item) {
            return t;
        }
        if self.resolving_aliases.contains(&item) {
            // An object type that refers to itself (`type Tree = { kids:
            // Tree[] }`): an interface of that name, as TypeScript's object
            // types are structural either way.
            if let Some(t) = self.recursive_object(item, &name.name, Vec::new()) {
                return t;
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
            if crate::types::all_defaulted(type_params) {
                return self
                    .instantiate_alias(item, Vec::new(), name.span)
                    .unwrap_or(Ty::Error);
            }
            return self.needs_type_args(name);
        }
        let ns = self.item_ns(item);
        let (t, waits) =
            self.noting_waits(|this| this.with_ns(ns.clone(), |this| this.resolve_type(ty)));
        // (Not known yet while a signature waits for a `typeof`, see
        // `late_sigs`: resolved again then, not kept.)
        if waits {
            self.resolving_aliases.pop();
            return t;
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
        if let Some(&idx) = self.recursive_aliases.get(&(item, Vec::new())) {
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
        // (Being resolved, its own members are known: see below.)
        if !self.ifaces[idx].type_params.is_empty()
            || self.ifaces[idx].state != ResolveState::Pending
        {
            return;
        }
        let (ty, sigs) = (self.ifaces[idx].ty, self.ifaces[idx].sigs.clone());
        self.record_sig_discriminants(ty, &sigs);
        let env = self.ifaces[idx].type_args.clone();
        let ns = self.iface_ns(idx);
        let ((), waits) = self.noting_waits(|this| {
            this.with_ns(ns, |this| {
                this.with_type_env(&env, |this| this.resolve_interface_inner(idx, &sigs))
            })
        });
        // (Resolved again once what a `typeof` in it names is known.)
        if waits {
            self.ifaces[idx].state = ResolveState::Pending;
        }
    }

    /// Calls `f`, and says whether a type it resolved waits for a `typeof`
    /// of a function (see `late_sigs`), so that it is not the type yet.
    pub(crate) fn noting_waits<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> (R, bool) {
        let count = |c: &Self| c.typeof_waits.as_ref().map(Vec::len);
        let (waits, later) = (count(self), std::mem::take(&mut self.typeof_later));
        let r = f(self);
        let more = count(self) != waits || self.typeof_later;
        self.typeof_later |= later;
        (r, more)
    }

    fn resolve_interface_inner(&mut self, idx: usize, sigs_list: &[ast::MemberSig]) {
        if let Some(parts) = self.late_intersections.get(&idx).cloned() {
            if self.being_resolved(&parts) {
                return;
            }
            self.ifaces[idx].state = ResolveState::InProgress;
            let whole = self.intersection_type(parts, Span::default());
            if let Some(members) = self.members_of(whole) {
                self.ifaces[idx].members = members;
            }
            self.ifaces[idx].state = ResolveState::Done;
            return;
        }
        self.ifaces[idx].state = ResolveState::InProgress;
        let mut members = Members::default();
        let has_ctor = members.ctor.is_some()
            || sigs_list
                .iter()
                .any(|s| matches!(s, ast::MemberSig::Ctor { .. }));
        let generic_overloads = generic_overloads(sigs_list);
        for (si, sig) in sigs_list.iter().enumerate() {
            match sig {
                ast::MemberSig::Property {
                    name,
                    ty,
                    readonly,
                    optional,
                } => {
                    let t = self.resolve_type(ty);
                    let t = if *optional {
                        Ty::union([t, Ty::Undefined])
                    } else {
                        t
                    };
                    let is_opt_method = *optional && matches!(ty, ast::TypeExpr::Func { .. });
                    if has_ctor || is_opt_method {
                        // Accessor-backed property (constructor static or
                        // optional method): dispatched via `get#`/`set#`.
                        members.add_accessors(&name.name, t, *readonly);
                    } else {
                        self.add_member_field(&mut members, name, t, *readonly);
                    }
                }
                ast::MemberSig::Ctor { params, ret, .. } => {
                    let ps = self.param_types(params);
                    let rest = params.last().is_some_and(|p| p.rest);
                    let r = self.resolve_type(ret);
                    members.ctor = Some(CtorSig {
                        params: ps.clone(),
                        ret: r,
                        rest,
                        is_abstract: false,
                    });
                    if !members.methods.iter().any(|m| m.0 == NEW_MEMBER) {
                        members.methods.push((NEW_MEMBER.to_string(), ps, r));
                    }
                    if !members.methods.iter().any(|m| m.0 == "#hasInstance") {
                        members.methods.push((
                            "#hasInstance".to_string(),
                            vec![Ty::Unknown],
                            Ty::Bool,
                        ));
                    }
                }
                ast::MemberSig::Index(ty) => members.index = Some(self.resolve_type(ty)),
                ast::MemberSig::Method {
                    name,
                    type_params,
                    params,
                    ret,
                } => {
                    let overloaded = generic_overloads.contains(&name.name);
                    if overloaded {
                        members.generic_overloads.insert(name.name.clone(), idx);
                    }
                    if !type_params.is_empty() && !overloaded {
                        if members.methods.iter().any(|m| m.0 == name.name)
                            || members.fields.iter().any(|f| f.0 == name.name)
                        {
                            self.duplicate_member(name);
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
                    let mut erased: Vec<(String, Ty)> = Vec::new();
                    for p in type_params {
                        let t = match &p.constraint {
                            Some(c) => self.with_type_env(&erased, |this| this.resolve_type(c)),
                            None => Ty::Any,
                        };
                        erased.push((p.name.name.clone(), t));
                    }
                    for p in params {
                        match &p.ty {
                            Some(t) => {
                                let mut ty =
                                    self.with_type_env(&erased, |this| this.param_type_of(p, t));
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
                    let r = self.with_type_env(&erased, |this| this.resolve_type(ret));
                    if members.fields.iter().any(|f| f.0 == name.name) {
                        self.duplicate_member(name);
                        continue;
                    }
                    match members.methods.iter_mut().find(|m| m.0 == name.name) {
                        Some(m) if m.1 == ps && m.2 == r => {}
                        // Another signature: an overload.
                        Some(m) => {
                            let first = MethodSig {
                                params: m.1.clone(),
                                ret: m.2,
                                has_rest: members.rest_methods.contains(&name.name),
                            };
                            let sigs = members
                                .overloads
                                .entry(name.name.clone())
                                .or_insert_with(|| vec![first]);
                            sigs.push(MethodSig {
                                params: ps,
                                ret: r,
                                has_rest,
                            });
                            let sigs = sigs.clone();
                            let all = self.dispatch_sig(&sigs, name.span);
                            m.1 = all.params;
                            m.2 = all.ret;
                            if all.has_rest {
                                members.rest_methods.insert(name.name.clone());
                            }
                        }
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
        self.note_this_members(&self.ifaces[idx].sigs, &mut members);
        self.split_accessors(&mut members);
        // The interface's own members first, visible while its bases
        // resolve (a base may refer to them: `interface P extends
        // Host {}` with `type Host = { [K in "a"]?: P[K] }`); bases add the
        // members it does not declare.
        self.ifaces[idx].members = Rc::new(members.clone());
        for (base, args) in self.ifaces[idx].extends.clone() {
            match self.type_get(&base.name) {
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
                            && !crate::types::all_defaulted(&self.ifaces[b].type_params)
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
                    let mut bm = (*self.ifaces[b].members).clone();
                    bm.seen_from(self.ifaces[b].ty, self.ifaces[idx].ty);
                    let ctor = bm.ctor.clone();
                    members.inherit(bm);
                    if members.ctor.is_none() {
                        members.ctor = ctor;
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
                    // (`Record<string, V>`: an index signature.)
                    if let Some(value) = ty.dict_value() {
                        members.index.get_or_insert(value);
                        continue;
                    }
                    if let Some(c) = self.class_index(ty) {
                        self.ifaces[idx].class_base.get_or_insert(c);
                    }
                    let Some(mut bm) = self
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
                    bm.seen_from(ty, self.ifaces[idx].ty);
                    members.inherit(bm);
                }
            }
        }
        let info = &mut self.ifaces[idx];
        info.members = Rc::new(members);
        info.state = ResolveState::Done;
    }

    /// Makes the properties of `members` that an object with an accessor may
    /// be read through (see [`crate::types::prescan`]) accessors.
    fn split_accessors(&self, members: &mut Members) {
        if !members.fields.iter().any(|f| self.accessors.any(&f.0)) {
            return;
        }
        let optional = |t: Ty| t.has_member(Ty::Undefined) || t.is_dynamic();
        let fields = members.fields.iter().filter(|f| !optional(f.1));
        let methods = members.methods.iter().filter(|m| !m.0.starts_with('#'));
        let required: Vec<String> = fields
            .map(|f| f.0.clone())
            .chain(
                methods
                    .filter(|m| m.0.accessor_of().is_none())
                    .map(|m| m.0.clone()),
            )
            .collect();
        // (Anything may be used as a type without required properties: what
        // has an accessor is read by name. But not the methods of classes.)
        let split = |name: &str, ty: Ty| match required[..] {
            _ if name == ast::CALL_MEMBER => false,
            [] => ty.non_null().signature().is_some() && self.accessors.is_class_method(name),
            _ => self.accessors.may_have(name, &required),
        };
        let fields = std::mem::take(&mut members.fields);
        for (name, ty, readonly) in fields {
            if split(&name, ty) {
                members.add_accessors(&name, ty, readonly);
            } else {
                members.fields.push((name, ty, readonly));
            }
        }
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
        let class = &self.classes[c];
        let later = !self.declared || !self.captures_known(c);
        let waits = later
            && (class.state != ResolveState::Done
                || class.fields.iter().any(|f| f.ty == Ty::Error));
        // (The types of initializers are known once all is declared.)
        self.typeof_later |= waits;
        let early = if waits {
            self.early_fields(c)
        } else {
            Vec::new()
        };
        for (i, f) in self.classes[c].fields.iter().enumerate() {
            if f.access == ast::Access::Public && !f.name.is_captured() {
                let ty = early.get(i).map_or(f.ty, |e| e.1);
                m.fields.push((f.name.clone(), ty, f.readonly));
            }
        }
        let methods: Vec<MethodInfo> = self.classes[c]
            .methods
            .iter()
            .filter(|x| x.access == ast::Access::Public)
            .cloned()
            .collect();
        for x in methods {
            let i = x.func.0 as usize;
            // (What it returns is inferred.)
            if self.funcs[i].ret.is_none() && later {
                self.typeof_later = true;
                continue;
            }
            let ret = self.method_ret(x.func, Span::default());
            self.settle_default_params(x.func);
            let mut params = self.funcs[i].params.clone();
            // (Those with default values may be omitted.)
            for (t, p) in params.iter_mut().zip(self.param_decls(x.func)) {
                if p.default.is_some() && *t != Ty::Error {
                    *t = Ty::union([*t, Ty::Undefined]);
                }
            }
            let mut sig = MethodSig {
                ret,
                params,
                has_rest: self.rest_methods.contains(&x.func),
            };
            if let Some(all) = self.overloads.get(&x.func) {
                let sigs: Vec<MethodSig> = (all.iter())
                    .map(|o| MethodSig {
                        params: o.params.clone(),
                        ret: o.ret,
                        has_rest: o.has_rest,
                    })
                    .collect();
                sig = self.dispatch_sig(&sigs, Span::default());
                m.overloads.insert(x.name.clone(), sigs);
            }
            if sig.has_rest {
                m.rest_methods.insert(x.name.clone());
            }
            if self.gives_this(&x) {
                let name = x.name.accessor_of().unwrap_or(&x.name);
                m.of_this.insert(name.to_string());
            }
            m.methods.push((x.name, sig.params, sig.ret));
        }
        m.generic = self.generic_members(c);
        Some(m)
    }

    /// The public generic methods of class `class` as those of an interface:
    /// a hidden one that has their signatures.
    pub(crate) fn generic_members(&mut self, class: usize) -> Vec<(String, usize, usize, usize)> {
        let generic = self.classes[class].generic_methods.iter();
        let generic: Vec<(usize, usize)> = generic
            .filter(|g| !g.is_static && g.access == ast::Access::Public)
            .map(|g| (g.owner, g.mi))
            .collect();
        let mut out = Vec::new();
        for (owner, mi) in generic {
            let decl = &self.class_decl(owner).methods[mi];
            let Some(ret) = &decl.ret else { continue };
            let idx = match self.class_ifaces.get(&owner) {
                Some(&idx) => idx,
                None => {
                    let name = self.classes[owner].name.clone();
                    let (idx, _) = self.literal_interface(&name, Members::default());
                    self.ifaces[idx].type_args = self.classes[owner].type_args.clone();
                    self.anon_iface_ns.insert(idx, self.class_ns(owner));
                    self.class_ifaces.insert(owner, idx);
                    idx
                }
            };
            let sigs = Rc::make_mut(&mut self.ifaces[idx].sigs);
            let of = |s: &ast::MemberSig| matches!(s, ast::MemberSig::Method { name, .. } if name.name == decl.name.name);
            let si = sigs.iter().position(of).unwrap_or(sigs.len());
            if si == sigs.len() {
                sigs.push(ast::MemberSig::Method {
                    name: decl.name.clone(),
                    type_params: decl.type_params.clone(),
                    params: decl.params.clone(),
                    ret: ret.clone(),
                });
            }
            out.push((decl.name.name.clone(), idx, si, decl.type_params.len()));
        }
        out
    }

    /// The members of an interface-like type.
    pub(crate) fn members_of(&mut self, ty: Ty) -> Option<Rc<Members>> {
        prof("members_of", || self.members_of_(ty))
    }

    fn members_of_(&mut self, ty: Ty) -> Option<Rc<Members>> {
        match ty.kind() {
            TyKind::Object(fields, _) => {
                // (Once: accessors noted later do not change what the reads
                // checked before refer to.)
                if let Some(members) = self.object_members.get(&ty) {
                    return Some(members.clone());
                }
                let mut members = Members {
                    fields: fields.iter().map(|(n, t)| (n.clone(), *t, false)).collect(),
                    ..Members::default()
                };
                self.split_accessors(&mut members);
                let members = Rc::new(members);
                self.object_members.insert(ty, members.clone());
                Some(members)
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
            .any(|m| m.0.setter_of() == Some(&property.name))
        {
            self.error(
                codes::NO_PROPERTY,
                format!("property `{}` has a setter but no getter", property.name),
                property.span,
            );
            return Some(error_expr(span));
        }
        // A property its index signature covers.
        if let Some(t) =
            (members.index).filter(|_| !members.methods.iter().any(|m| m.0 == property.name))
        {
            let missing_ok = std::mem::take(&mut self.dict_missing_ok);
            let key = Self::str_const(&property.name, property.span);
            return Some(self.index_read(obj, key, t, missing_ok, span));
        }
        if members.generic.iter().any(|g| g.0 == property.name) {
            let expected = self.call_expected.filter(|e| e.0 == span).map(|e| e.1);
            return Some(self.generic_iface_value(obj, &property.name, Err(expected), span));
        }
        // A method as a value: a closure that calls it on the object, as of
        // a class's (overloaded ones have no one type).
        let mut named = (members.methods.iter().enumerate()).filter(|(_, m)| m.0 == property.name);
        if let (Some((method, (name, params, ret))), None) = (named.next(), named.next()) {
            let rest = members.rest_methods.contains(name);
            let fty = Ty::func_rest(params.clone(), *ret, rest);
            let iface = self.iface_id(obj.ty);
            let params = Params::closure(fty, span);
            let mut args = vec![params.captured(obj.ty)];
            args.extend(params.args());
            let call = ExprKind::CallIface {
                iface,
                method: method as u32,
                args,
            };
            let body = return_call(mk(call, *ret, span), *ret);
            let name = format!("<bound {name}>");
            return Some(self.build_closure(&name, params, obj, body));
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
            return Some(self.generic_iface_call(ctx, obj, &g.0, type_args, args, span));
        }
        if let Some(&decl) = members.generic_overloads.get(&method.name) {
            let call = (decl, method, type_args);
            return Some(self.generic_overload_call(ctx, obj, &members, call, args, span));
        }
        if let Some(t) = type_args.first() {
            self.error(codes::TYPE_MISMATCH, "this method is not generic", t.span());
        }
        let Some(i) = members.methods.iter().position(|m| m.0 == method.name) else {
            if members.fields.iter().any(|f| f.0 == method.name)
                || members
                    .methods
                    .iter()
                    .any(|m| m.0.getter_of() == Some(&method.name))
                || members.index.is_some()
            {
                let value = self.iface_field_read(obj, method, span)?;
                return Some(self.call_value(ctx, value, args, span));
            }
            let obj = match self.object_proto_call(ctx, obj, method, args, span) {
                Ok(e) => return Some(e),
                Err(obj) => obj,
            };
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
                (&params, ret, members.rest_methods.contains(&method.name)),
                &sigs,
                args,
                span,
            ));
        }
        let has_rest = members.rest_methods.contains(&method.name);
        let converts = self.iface_converts(obj.ty, &method.name, span);
        let iface = self.iface_id(obj.ty);
        let mut all = vec![obj];
        self.converting(converts, |c| {
            if has_rest && !params.is_empty() {
                let fixed = params.len() - 1;
                let split = args.len().min(fixed);
                all.extend(c.check_args(ctx, &method.name, &params[..fixed], &args[..split], span));
                all.push(c.rest_array(ctx, &args[split..], params[fixed], span));
            } else {
                all.extend(c.check_args(ctx, &method.name, &params, args, span));
            }
        });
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

    /// `obj.method<T>(args)` of an overloaded method with generic signatures,
    /// declared by interface `decl`.
    fn generic_overload_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        members: &Members,
        (decl, method, type_args): (usize, &ast::Ident, &[ast::TypeExpr]),
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let sigs: Vec<ast::OverloadSig> = (self.ifaces[decl].sigs.iter())
            .filter_map(|s| match s {
                ast::MemberSig::Method {
                    name,
                    type_params,
                    params,
                    ret,
                } if name.name == method.name => Some(ast::OverloadSig {
                    type_params: type_params.clone(),
                    params: params.clone(),
                    ret: ret.clone(),
                    span: name.span,
                }),
                _ => None,
            })
            .collect();
        let outer = self.ifaces[decl].type_args.clone();
        let ns = self.iface_ns(decl);
        let name = &method.name;
        let Some(m) =
            self.match_generic_overload(ctx, name, &sigs, &outer, type_args, args, span, None, &ns)
        else {
            return error_expr(span);
        };
        let slot = members.methods.iter().position(|m| m.0 == *name);
        let slot = slot.expect("an overloaded method");
        let (_, params, all_ret) = &members.methods[slot];
        let has_rest = members.rest_methods.contains(name);
        let iface = self.iface_id(obj.ty);
        let all = self.dispatch_args(ctx, obj, (params, has_rest), args, &m, span);
        let call = ExprKind::CallIface {
            iface,
            method: slot as u32,
            args: all,
        };
        self.convert_overload_ret(mk(call, *all_ret, span), *all_ret, m.ret)
    }

    /// The object and the checked arguments of a call of an overloaded
    /// method, as its dispatch signature takes them.
    fn dispatch_args(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        (params, has_rest): (&[Ty], bool),
        args: &[ast::Expr],
        matched: &Matched,
        span: Span,
    ) -> Vec<hir::Expr> {
        let mut all = vec![obj];
        let fixed = params.len() - has_rest as usize;
        // (An `any` value as it is, where the method takes it so.)
        let mut checked = matched.checked.clone();
        for (i, own) in &matched.own {
            let param = match has_rest && *i >= fixed {
                true => params[fixed].elem(),
                false => params.get(*i).copied(),
            };
            if param.is_some_and(|p| self.can_coerce_to(own.ty, p)) {
                checked[*i] = Some(own.clone());
            }
        }
        for (k, &p) in params[..fixed].iter().enumerate() {
            let e = match checked.get(k).cloned().flatten() {
                Some(e) => {
                    let (given, errors) = self.speculate(|c| c.coerce(e.clone(), p));
                    // (A literal typed by the signature, `number[]` for an
                    // `any[]`, is made as the method takes it.)
                    match errors.has_errors() {
                        true => self.check_expr_coerce(ctx, &args[k], p),
                        false => given,
                    }
                }
                None => mk(ExprKind::Const(hir::Const::Undefined), p, span),
            };
            all.push(e);
        }
        if has_rest {
            let from = fixed.min(args.len());
            let (tail, checked) = (&args[from..], checked[from..].to_vec());
            all.push(self.rest_array_checked(ctx, tail, checked, params[fixed], span));
        }
        all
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
        (params, ret, has_rest): (&[Ty], Ty, bool),
        sigs: &[MethodSig],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let overloads: Vec<Overload> = sigs.iter().map(Overload::of).collect();
        let converts = self.iface_converts(obj.ty, name, span);
        let matched = self.converting(converts, |c| c.match_overload(ctx, &overloads, args, false));
        let last = match matched {
            Ok(m) => {
                let all = self.converting(converts, |c| {
                    c.dispatch_args(ctx, obj, (params, has_rest), args, &m, span)
                });
                let call = mk(
                    ExprKind::CallIface {
                        iface,
                        method: slot,
                        args: all,
                    },
                    ret,
                    span,
                );
                return self.convert_overload_ret(call, ret, m.ret);
            }
            Err(last) => last,
        };
        for a in args {
            let mark = self.diags.len();
            self.check_expr(ctx, a, None);
            self.diags.truncate(mark);
        }
        let list: Vec<String> = sigs
            .iter()
            .map(|s| {
                let ps: Vec<String> = s.params.iter().map(|t| t.to_string()).collect();
                format!("`{name}({}): {}`", ps.join(", "), s.ret)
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
            if d.severity == crate::diagnostics::Severity::Error {
                self.diags.push(d);
            }
        }
        error_expr(span)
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

/// The members written in object type `ty`, and the named types it has those
/// of too (`Base<T> & { kids: Node<T>[] }`). `None` when it is of others.
#[allow(clippy::type_complexity)]
fn object_parts(
    ty: &ast::TypeExpr,
) -> Option<(Vec<ast::MemberSig>, Vec<(ast::Ident, Vec<ast::TypeExpr>)>)> {
    match ty {
        ast::TypeExpr::Object(sigs, _) => Some((sigs.clone(), Vec::new())),
        ast::TypeExpr::Intersection(parts, _) => {
            let (mut sigs, mut named) = (Vec::new(), Vec::new());
            for p in parts {
                match p {
                    ast::TypeExpr::Object(s, _) => sigs.extend(s.iter().cloned()),
                    ast::TypeExpr::Named(n) => named.push((n.clone(), Vec::new())),
                    ast::TypeExpr::Generic { name, args, .. } => {
                        named.push((name.clone(), args.clone()));
                    }
                    _ => return None,
                }
            }
            Some((sigs, named))
        }
        _ => None,
    }
}
