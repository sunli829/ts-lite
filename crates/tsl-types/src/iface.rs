//! Interfaces, object types, type aliases and object literals.
//!
//! Interface-like types (declared interfaces and object type literals) are
//! structural: a value of a class type or another interface-like type is
//! assignable when it has every member with exactly the same type.
//! Values stay plain object references; member access goes through the
//! itable of the object's class for that interface.

use tsl_diagnostics::{
    codes,
    map::{HashMap, HashSet},
    Diagnostic, Span,
};
use tsl_hir::{self as hir, ExprKind, FuncId, LocalId, Place, Ty, TyKind};
use tsl_syntax::ast;

use crate::{
    class::{ClassInfo, ResolveState},
    prof, prof_add, Binding, Checker, FnCtx,
};

/// Construct signature of a constructor / class-value interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CtorSig {
    pub params: Vec<Ty>,
    pub ret: Ty,
    pub rest: bool,
    pub is_abstract: bool,
}

/// The names under which values of a type with members `m` have
/// properties: fields (an object literal's getter `get#n#fn` as `n`),
/// methods, and accessors (as their properties).
fn member_names(m: &Members) -> HashSet<String> {
    let mut out = HashSet::default();
    for (n, _, _) in &m.fields {
        if let Some(p) = n.strip_prefix("get#").and_then(|p| p.strip_suffix("#fn")) {
            out.insert(p.to_string());
        }
        out.insert(n.clone());
    }
    for (n, _, _) in &m.methods {
        if let Some(p) = n.strip_prefix("get#").or_else(|| n.strip_prefix("set#")) {
            out.insert(p.to_string());
        }
        out.insert(n.clone());
    }
    out
}

/// The properties a value must have to convert to a type with members
/// `m` (see [`member_names`]): those that cannot be `undefined`, and the
/// methods.
fn required_names(m: &Members) -> Vec<String> {
    let optional = |t: Ty| t.has_member(Ty::Undefined) || matches!(t, Ty::Unknown | Ty::Any);
    let mut out: Vec<String> = m
        .fields
        .iter()
        .filter(|f| !optional(f.1))
        .map(|f| f.0.clone())
        .collect();
    for (n, ps, r) in &m.methods {
        let required = match (n.strip_prefix("get#"), n.strip_prefix("set#")) {
            (Some(p), _) => (!optional(*r)).then_some(p),
            (_, Some(p)) => ps.first().is_none_or(|&t| !optional(t)).then_some(p),
            _ => Some(n.as_str()),
        };
        out.extend(required.map(str::to_string));
    }
    out
}

/// Whether an interface field of type `t` may be missing from a class
/// (an optional property, as [`required_names`] has it).
pub(crate) fn optional_field(t: Ty) -> bool {
    t.has_member(Ty::Undefined)
}

/// Whether a class field of type `have`, not of interface field type
/// `want`'s representation, is read and written by name as it: `want` is
/// optional, and each of `have`'s members one of its (`number` for `number
/// | undefined`).
fn by_name_fits(have: Ty, want: Ty) -> bool {
    let members = want.members();
    // (A function of the parameters of one among them, returning one of
    // the values it returns in its representation: `() => "a"` for `() =>
    // string | undefined`; a read checks the closure's representation.)
    let fn_fits = |m: Ty| {
        let Some((ps, r)) = m.signature() else {
            return false;
        };
        members.iter().any(|w| {
            w.signature().is_some_and(|(wps, wr)| {
                wps == ps
                    && (wr == r
                        || r.repr() == wr.repr()
                            && r.members()
                                .iter()
                                .all(|x| wr.members().iter().any(|y| x == y || x.lit_within(*y))))
            })
        })
    };
    optional_field(want)
        && have.members().iter().all(|m| {
            m.is_value()
                && (members.contains(m) || members.iter().any(|w| m.lit_within(*w)) || fn_fits(*m))
        })
}

/// Whether members `m` have a field, method or accessor named `name`.
fn has_name(m: &Members, name: &str) -> bool {
    m.fields
        .iter()
        .any(|f| f.0 == name || f.0.strip_suffix("#fn") == Some(name))
        || m.methods.iter().any(|x| {
            x.0 == name || x.0.strip_prefix("get#").or(x.0.strip_prefix("set#")) == Some(name)
        })
}

/// For matching classes to an interface (see [`Checker::class_mismatch`]):
/// which of its members a class must have, and the others by the names of
/// the class members that decide whether a class has them. A class is
/// checked against the members it must have and those it has a member for:
/// an interface of optional members (the props of a component) has a
/// hundred of them, a class a few.
#[derive(Default)]
struct MemberIndex {
    /// The fields and methods a class without a member for them does not
    /// have.
    required: Vec<Slot>,
    /// The others, by the names of the class members for them.
    optional: HashMap<String, Vec<Slot>>,
}

/// A member of an interface, by its index.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Slot {
    Field(usize),
    Method(usize),
}

/// The names of a class's members: fields, methods and accessors'
/// properties (`p` for `get#p`), each once.
fn member_names_of(c: &crate::class::ClassInfo) -> Vec<String> {
    let mut out: Vec<String> = c
        .fields
        .iter()
        .map(|f| f.name.as_str())
        .chain(c.methods.iter().map(|m| {
            m.name
                .strip_prefix("get#")
                .or(m.name.strip_prefix("set#"))
                .unwrap_or(&m.name)
        }))
        .map(str::to_string)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn member_index(m: &Members) -> MemberIndex {
    let mut out = MemberIndex::default();
    for (i, (n, t, _)) in m.fields.iter().enumerate() {
        if optional_field(*t) {
            let slots = out.optional.entry(n.clone()).or_default();
            slots.push(Slot::Field(i));
        } else {
            out.required.push(Slot::Field(i));
        }
    }
    for (i, (n, ps, r)) in m.methods.iter().enumerate() {
        // (An optional property a class may not have, see
        // `class_mismatch_of`.)
        let property = if let Some(p) = n.strip_prefix("get#") {
            (optional_field(*r) || r.is_nullable() && r.non_null().signature().is_some())
                .then_some(p)
        } else if let Some(p) = n.strip_prefix("set#") {
            ps.first().is_some_and(|&t| optional_field(t)).then_some(p)
        } else {
            None
        };
        match property {
            // (Accessors count by their property's name, see
            // `Checker::class_member_names`.)
            Some(p) => {
                let slots = out.optional.entry(p.to_string()).or_default();
                slots.push(Slot::Method(i));
            }
            None => out.required.push(Slot::Method(i)),
        }
    }
    out
}

/// How a class field's type is matched with an interface member's (see
/// [`Checker::field_type_fits`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum FieldUse {
    /// The interface's field.
    Field,
    /// The result of a method of it, `have` that of the class's (see
    /// `retypes_to`).
    Result,
    /// Its getter.
    Get,
    /// Its setter.
    Set,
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

/// Whether `t` is a function type, or one with `null` / `undefined`.
pub(crate) fn fn_like(t: Ty) -> bool {
    let fns: Vec<Ty> = t
        .members()
        .into_iter()
        .filter(|m| !m.is_nullish())
        .collect();
    !fns.is_empty() && fns.iter().all(|m| m.signature().is_some())
}

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

fn error_expr(span: Span) -> hir::Expr {
    mk(ExprKind::Const(hir::Const::Bool(false)), Ty::Error, span)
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
                    || self.classes[c]
                        .method(&crate::accessor::getter(&name))
                        .is_some()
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
                        let g = crate::accessor::getter(&name.name);
                        if !members.methods.iter().any(|m| m.0 == g) {
                            members.methods.push((g, Vec::new(), t));
                        }
                        if !readonly && !is_opt_method {
                            let s = crate::accessor::setter(&name.name);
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
                        methods.push((crate::accessor::getter(&n), Vec::new(), t));
                        methods.push((crate::accessor::setter(&n), vec![t], Ty::Void));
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

    /// Why class `class` does not structurally match `members`, if it
    /// does not.
    /// Whether a value of type `from` converts to `to` as it is (its static
    /// type changed: `MenuEntry[] | null` as `{ label: string }[] | null`).
    pub(crate) fn retypes_to(&mut self, from: Ty, to: Ty) -> bool {
        if from == Ty::Error || to == Ty::Error || from == Ty::Void || to == Ty::Void {
            return false;
        }
        let x = hir::Expr {
            kind: ExprKind::Load(hir::Place::Local(hir::LocalId(u32::MAX))),
            ty: from,
            span: Span::default(),
        };
        let (y, d) = self.speculate(|c| c.coerce(x.clone(), to));
        !d.has_errors() && y.ty == to && crate::expr::same_value(&x, &y)
    }

    /// Whether class `class` has a method or accessor named `name`.
    /// [`by_name_fits`], and also with members of other representations
    /// read by name as values of `want`: objects that convert to one of its
    /// object types (`{ duration: 800 }` for `Motion | undefined`, checked
    /// against its interface when read), arrays of its arrays' literal
    /// elements (`"tabular-nums"[]` for `readonly FontVariant[]`).
    pub(crate) fn by_name_fits_deep(&mut self, have: Ty, want: Ty) -> bool {
        if by_name_fits(have, want) {
            return true;
        }
        if !optional_field(want) || self.by_name_stack.contains(&(have, want)) {
            return optional_field(want);
        }
        self.by_name_stack.push((have, want));
        let wants = want.members();
        let mut ok = true;
        for m in have.members() {
            if !m.is_value() {
                ok = false;
                break;
            }
            if wants.contains(&m) || wants.iter().any(|w| m.lit_within(*w)) || by_name_fits(m, want)
            {
                continue;
            }
            let fits = if let Some(me) = m.elem() {
                wants.iter().any(|w| {
                    w.elem().is_some_and(|we| {
                        me.repr() == we.repr()
                            && me
                                .members()
                                .iter()
                                .all(|x| we.members().iter().any(|y| x == y || x.lit_within(*y)))
                    })
                })
            } else if m.is_reference()
                && m.signature().is_none()
                && (self.class_index(m).is_some() || m.is_structural())
            {
                let objects: Vec<Ty> = wants
                    .iter()
                    .copied()
                    .filter(|w| w.is_structural() && w.signature().is_none() && !w.is_nullish())
                    .collect();
                objects
                    .into_iter()
                    .any(|w| self.conversion_mismatch(m, w) == Some(None))
            } else {
                false
            };
            if !fits {
                ok = false;
                break;
            }
        }
        self.by_name_stack.pop();
        ok
    }

    fn has_member_named(&self, class: usize, name: &str) -> bool {
        self.classes[class].methods.iter().any(|m| {
            m.name == name
                || m.name.strip_prefix("get#").or(m.name.strip_prefix("set#")) == Some(name)
        })
    }

    pub(crate) fn class_mismatch(&mut self, class: usize, members: &Members) -> Option<String> {
        self.class_mismatch_of(class, members, None)
    }

    /// [`Checker::class_mismatch`], with only the fields and methods `only`
    /// of `members` (all of them when `None`).
    fn class_mismatch_of(
        &mut self,
        class: usize,
        members: &Members,
        only: Option<&[Slot]>,
    ) -> Option<String> {
        // (Why it does not match, unless only whether it does is asked.)
        macro_rules! why {
            ($($t:tt)*) => {
                Some(if self.quiet_mismatch { String::new() } else { format!($($t)*) })
            };
        }
        if let Some(wc) = &members.ctor {
            if !wc.is_abstract && self.classes[class].method("#new").is_none() {
                return Some(
                    "cannot assign an abstract class to a concrete constructor type".into(),
                );
            }
        }
        let all: Vec<Slot>;
        let only = match only {
            Some(o) => o,
            None => {
                all = (0..members.fields.len())
                    .map(Slot::Field)
                    .chain((0..members.methods.len()).map(Slot::Method))
                    .collect();
                &all
            }
        };
        for &slot in only {
            let i = match slot {
                Slot::Method(i) => i,
                Slot::Field(i) => {
                    let (name, ty, _) = &members.fields[i];
                    match self.classes[class].field(name).map(|(_, f)| f.ty) {
                        Some(fty) if self.field_type_fits(fty, *ty, FieldUse::Field) => {}
                        Some(fty) => {
                            return why!("field `{name}` has type `{fty}`, but `{ty}` is required")
                        }
                        // An optional property the class does not have (`{
                        // opacity: 0.5 }` as a `ViewStyle`): read by name, so
                        // `undefined`, or what was written through the
                        // interface (the itable has no field for it, see
                        // `hir::ITable::fields`).
                        None if self.absent_ok
                            && optional_field(*ty)
                            && !self.has_member_named(class, name) => {}
                        None => return why!("field `{name}` is missing"),
                    }
                    continue;
                }
            };
            let (name, params, ret) = &members.methods[i];
            if let Some(m) = self.classes[class].method(name).cloned() {
                let have_params = self.funcs[m.func.0 as usize].params.clone();
                let have_ret = if self.funcs[m.func.0 as usize].ret.is_none() {
                    self.ensure_checked(m.func, None);
                    self.funcs[m.func.0 as usize].ret.unwrap_or(Ty::Error)
                } else {
                    self.funcs[m.func.0 as usize].ret.unwrap_or(Ty::Error)
                };
                let ret_ok = if name == "#new" {
                    self.covariant_ctor_ret(have_ret, *ret)
                } else {
                    have_ret == *ret
                        || self.same_repr_subtype(have_ret, *ret)
                        || self.field_type_fits(have_ret, *ret, FieldUse::Result)
                };
                // As in TypeScript, a method may take fewer parameters (the
                // itable entry drops the rest, see `fewer_params_thunk`),
                // and supertypes of the expected ones with the same
                // representation (`unknown` for `Record<string, unknown>`).
                let params_ok = have_params.len() <= params.len()
                    && have_params
                        .iter()
                        .zip(params.iter())
                        .all(|(&h, &w)| h == w || (name != "#new" && self.same_repr_subtype(w, h)));
                if !params_ok || !ret_ok {
                    return why!("method `{name}` has a different signature");
                }
                continue;
            }
            if let Some(prop) = name.strip_prefix("get#") {
                if let Some((_, f)) = self.classes[class].field(prop) {
                    let fty = f.ty;
                    // (A function of another signature: converted as it is
                    // read, see `converting_field_thunk`.)
                    if self.field_type_fits(fty, *ret, FieldUse::Get) {
                        continue;
                    }
                    return why!("field `{prop}` has type `{fty}`, but `{ret}` is required");
                }
                // Optional interface method `f?(...): R`: satisfied by a real
                // class method `f` with matching signature, or omitted.
                if ret.is_nullable() {
                    if let Some((fps, fret)) = ret.non_null().signature() {
                        if let Some(m) = self.classes[class].method(prop).cloned() {
                            let have_params = self.funcs[m.func.0 as usize].params.clone();
                            let have_ret = if self.funcs[m.func.0 as usize].ret.is_none() {
                                self.ensure_checked(m.func, None);
                                self.funcs[m.func.0 as usize].ret.unwrap_or(Ty::Error)
                            } else {
                                self.funcs[m.func.0 as usize].ret.unwrap_or(Ty::Error)
                            };
                            if have_params == fps && have_ret == fret {
                                continue;
                            }
                            return why!("method `{prop}` has a different signature");
                        }
                        continue;
                    }
                }
                // An optional property it does not have: read by name, from
                // the dynamic area (see `opt_method_getter_thunk`).
                if self.absent_ok && optional_field(*ret) && !self.has_member_named(class, prop) {
                    continue;
                }
                return why!("property `{prop}` is missing");
            }
            if let Some(prop) = name.strip_prefix("set#") {
                if let Some(fty) = self.classes[class].field(prop).map(|(_, f)| f.ty) {
                    // (A `readonly` field too, as in TypeScript, where
                    // `readonly` does not affect assignability; writes
                    // through the interface change it, as in JavaScript.)
                    if params
                        .first()
                        .is_some_and(|&t| self.field_type_fits(fty, t, FieldUse::Set))
                    {
                        continue;
                    }
                    return why!(
                        "field `{prop}` has type `{}`, but `{}` is required",
                        fty,
                        params.first().copied().unwrap_or(Ty::Error)
                    );
                }
                // A getter without a setter (as TypeScript allows): writes
                // through the interface throw a `TypeError`, as in
                // JavaScript's strict mode.
                if self.classes[class]
                    .method(&crate::accessor::getter(prop))
                    .is_some()
                {
                    continue;
                }
                // (An optional property it does not have: written by name,
                // into the dynamic area, see `dyn_setter_thunk`.)
                if self.absent_ok
                    && params.first().is_some_and(|&t| optional_field(t))
                    && !self.has_member_named(class, prop)
                {
                    continue;
                }
                return why!("property `{prop}` is read-only or missing a setter");
            }
            if name == "#new" {
                return Some(
                    "cannot assign an abstract class to a concrete constructor type".into(),
                );
            }
            // A function-valued property of an object literal's shape for a
            // method (`{ set: (v: T) => void }` as `{ set(v: T): void }`, as
            // TypeScript allows): a method of the shape calling it.
            if self.classes[class].anonymous {
                if let Some((fi, f)) = self.classes[class].field(name) {
                    let fty = f.ty;
                    if let Some((fps, fret)) = fty.signature() {
                        let ret_ok = fret == *ret
                            || self.same_repr_subtype(fret, *ret)
                            || self.retypes_to(fret, *ret);
                        let params_ok = fps.len() <= params.len()
                            && fps
                                .iter()
                                .zip(params.iter())
                                .all(|(&h, &w)| h == w || self.same_repr_subtype(w, h));
                        if ret_ok && params_ok {
                            self.shape_method(class, fi, name.clone(), fty);
                            continue;
                        }
                        return why!("method `{name}` has a different signature");
                    }
                }
            }
            return why!("method `{name}` is missing");
        }
        for (name, _, _, n) in &members.generic {
            let Some(g) = self.classes[class]
                .generic_methods
                .iter()
                .find(|g| &g.name == name && !g.is_static)
                .cloned()
            else {
                return why!("generic method `{name}` is missing");
            };
            if self.class_decl(g.owner).methods[g.mi].type_params.len() != *n {
                return why!("generic method `{name}` has a different number of type parameters");
            }
        }
        None
    }

    /// Whether a class field of type `have` is the interface member of type
    /// `want` it is matched with by name.
    fn field_type_fits(&mut self, have: Ty, want: Ty, used: FieldUse) -> bool {
        if have == want {
            return true;
        }
        let key = (have, want, used);
        if let Some(&fits) = self.field_fits.as_ref().and_then(|m| m.get(&key)) {
            return fits;
        }
        let fits = match used {
            FieldUse::Result => self.retypes_to(have, want),
            // (Of another representation, `number` for `number |
            // undefined`: read by name too.)
            FieldUse::Field => {
                have.within(want) || self.absent_ok && self.by_name_fits_deep(have, want)
            }
            // (A function of another signature: converted as it is read, see
            // `converting_field_thunk`.)
            FieldUse::Get => {
                self.fn_field_converts(have, want)
                    || self.absent_ok && self.by_name_fits_deep(have, want)
            }
            // (Of a wider type, `number | undefined` for `number`: a write
            // converts as `as` does, see `converting_field_thunk`. A function
            // field of another signature: a write converts the value, or
            // throws a `TypeError` when it cannot; TypeScript does not check
            // writes.)
            FieldUse::Set => {
                self.absent_ok && self.by_name_fits_deep(have, want)
                    || fn_like(have) && fn_like(want)
            }
        };
        // (Not inside another trial: it may assume a pair to fit.)
        if self.by_name_stack.is_empty() && self.fn_field_trials.is_empty() {
            if let Some(m) = &mut self.field_fits {
                m.insert(key, fits);
            }
        }
        fits
    }

    fn members_mismatch(&mut self, have: &Members, want: &Members) -> Option<String> {
        if let Some(wc) = &want.ctor {
            let Some(hc) = &have.ctor else {
                return Some("construct signature is missing".into());
            };
            if !wc.is_abstract && hc.is_abstract {
                return Some(
                    "cannot assign an abstract class to a concrete constructor type".into(),
                );
            }
            if hc.params != wc.params
                || hc.rest != wc.rest
                || !self.covariant_ctor_ret(hc.ret, wc.ret)
            {
                return Some("construct signature does not match".into());
            }
        }
        for (name, ty, _) in &want.fields {
            match have.fields.iter().find(|f| &f.0 == name) {
                Some(f) if f.1.within(*ty) => {}
                // (An object type, array or function for `object`: the same
                // reference.)
                Some(f) if *ty == Ty::AnyObject && self.is_non_primitive(f.1) => {}
                Some(f) => {
                    return Some(format!(
                        "property `{name}` has type `{}`, but `{ty}` is required",
                        f.1
                    ))
                }
                None => return Some(format!("property `{name}` is missing")),
            }
        }
        for (name, params, ret) in &want.methods {
            match have.methods.iter().find(|m| &m.0 == name) {
                // (Parameters may be supertypes of the expected ones with
                // the same representation, and the result a subtype.)
                Some(m)
                    if &m.1 == params
                        || (name != "#new"
                            && m.1.len() == params.len()
                            && m.1
                                .iter()
                                .zip(params)
                                .all(|(&h, &w)| h == w || self.same_repr_subtype(w, h))) =>
                {
                    let ret_ok = if name == "#new" {
                        self.covariant_ctor_ret(m.2, *ret)
                    } else {
                        m.2 == *ret
                            || self.same_repr_subtype(m.2, *ret)
                            // A function-valued property of another
                            // signature (see `class_mismatch`).
                            || (name.starts_with("get#")
                                && params.is_empty()
                                && self.fn_field_converts(m.2, *ret))
                    };
                    if !ret_ok {
                        return Some(format!("method `{name}` has a different signature"));
                    }
                }
                // A function-valued property of another signature, written
                // (see `class_mismatch`).
                Some(m)
                    if name.starts_with("set#")
                        && m.1.len() == 1
                        && params.len() == 1
                        && fn_like(m.1[0])
                        && fn_like(params[0]) => {}
                Some(_) => return Some(format!("method `{name}` has a different signature")),
                None => {
                    // A function-valued property for a method (`{ set: (v:
                    // T) => void }` as `{ set(v: T): void }`), as TypeScript
                    // allows; see `class_mismatch`.
                    let getter = format!("get#{name}");
                    let field = have
                        .fields
                        .iter()
                        .find(|f| &f.0 == name)
                        .map(|f| f.1)
                        .or_else(|| {
                            have.methods
                                .iter()
                                .find(|m| m.0 == getter && m.1.is_empty())
                                .map(|m| m.2)
                        })
                        .and_then(|t| t.signature());
                    if let Some((fps, fret)) = field {
                        let ok = (fret == *ret
                            || self.same_repr_subtype(fret, *ret)
                            || self.retypes_to(fret, *ret))
                            && fps.len() <= params.len()
                            && fps
                                .iter()
                                .zip(params)
                                .all(|(&h, &w)| h == w || self.same_repr_subtype(w, h));
                        if ok {
                            continue;
                        }
                        return Some(format!("method `{name}` has a different signature"));
                    }
                    return Some(format!("method `{name}` is missing"));
                }
            }
        }
        for (name, _, _, n) in &want.generic {
            match have.generic.iter().find(|g| &g.0 == name) {
                Some(g) if g.3 == *n => {}
                Some(_) => {
                    return Some(format!(
                        "generic method `{name}` has a different number of type parameters"
                    ))
                }
                None => return Some(format!("generic method `{name}` is missing")),
            }
        }
        None
    }

    /// Whether a value of type `from` may be used where `to` (an
    /// interface-like type) is expected; the reason when it may not.
    /// [`Checker::structural_mismatch`] for a conversion: optional
    /// properties of `to` that `from`'s objects lack, or have in another
    /// representation, are read and written by name (their itables have
    /// no field for them, see `hir::ITable::fields`).
    pub(crate) fn conversion_mismatch(&mut self, from: Ty, to: Ty) -> Option<Option<String>> {
        let saved = std::mem::replace(&mut self.absent_ok, true);
        let out = self.structural_mismatch(from, to);
        self.absent_ok = saved;
        out
    }

    pub(crate) fn structural_mismatch(&mut self, from: Ty, to: Ty) -> Option<Option<String>> {
        prof("structural_mismatch", || {
            self.structural_mismatch_(from, to)
        })
    }

    fn structural_mismatch_(&mut self, from: Ty, to: Ty) -> Option<Option<String>> {
        let want = self.members_of(to)?;
        if let Some(class) = self.class_index(from) {
            return Some(self.class_mismatch(class, &want));
        }
        if let Some(have) = self.members_of(from) {
            // An object type (an object literal's) without optional
            // properties of `to`: they are read by name (as in
            // `class_mismatch`, its objects' itables have no field for them).
            if self.absent_ok && matches!(from.kind_ref(), hir::TyKind::Object(_)) {
                let mut read_by_name = HashSet::default();
                for f in &want.fields {
                    let fits = match have.fields.iter().find(|h| h.0 == f.0) {
                        Some(h) => !h.1.within(f.1) && self.by_name_fits_deep(h.1, f.1),
                        None => optional_field(f.1) && !has_name(&have, &f.0),
                    };
                    if fits {
                        read_by_name.insert(f.0.clone());
                    }
                }
                let by_name = |f: &(String, Ty, bool)| read_by_name.contains(&f.0);
                // (Optional methods `f?(): R` it omits, or has as a field
                // of a function its objects' itables convert, as in
                // `class_mismatch`.)
                let mut methods = Vec::new();
                for (i, (n, _, r)) in want.methods.iter().enumerate() {
                    let Some(p) = n.strip_prefix("get#") else {
                        continue;
                    };
                    if !(r.is_nullable() && r.non_null().signature().is_some()) {
                        continue;
                    }
                    let fits = match have.fields.iter().find(|h| h.0 == p) {
                        Some(h) => h.1 == *r || self.fn_field_converts(h.1, *r),
                        None => !has_name(&have, p),
                    };
                    if fits {
                        methods.push(i);
                    }
                }
                // (Accessors of a property of another representation, as
                // the fields above.)
                for (i, (n, ps, r)) in want.methods.iter().enumerate() {
                    let (p, t) = match (n.strip_prefix("get#"), n.strip_prefix("set#")) {
                        (Some(p), _) => (p, *r),
                        (_, Some(p)) => match ps.first() {
                            Some(&t) => (p, t),
                            None => continue,
                        },
                        _ => continue,
                    };
                    let have_ty = have
                        .methods
                        .iter()
                        .find(|m| m.0 == format!("get#{p}"))
                        .map(|m| m.2)
                        .or_else(|| have.fields.iter().find(|f| f.0 == p).map(|f| f.1));
                    let fits = match have_ty {
                        Some(h) => h == t || self.by_name_fits_deep(h, t),
                        None => optional_field(t) && !has_name(&have, p),
                    };
                    if fits && !methods.contains(&i) {
                        methods.push(i);
                    }
                }
                if want.fields.iter().any(by_name) || !methods.is_empty() {
                    let mut want = (*want).clone();
                    want.fields.retain(|f| !by_name(f));
                    let mut i = 0;
                    want.methods.retain(|_| {
                        i += 1;
                        !methods.contains(&(i - 1))
                    });
                    return Some(self.members_mismatch(&have, &want));
                }
            }
            return Some(self.members_mismatch(&have, &want));
        }
        if let Some(mismatch) = self.builtin_mismatch(from, &want) {
            return Some(mismatch);
        }
        Some(Some(format!("`{from}` is not an object type")))
    }

    /// Why a value of built-in type `from` (a string or an array, see
    /// [`crate::proto::is_builtin_impl`]) does not match `members`, if it
    /// does not (`None` when `from` is no such type). Its methods are the
    /// functions given to its prototype; it has no fields.
    pub(crate) fn builtin_mismatch(
        &mut self,
        from: Ty,
        members: &Members,
    ) -> Option<Option<String>> {
        if !crate::proto::is_builtin_impl(from) {
            return None;
        }
        if members.ctor.is_some() {
            return Some(Some(format!("`{from}` is not a constructor")));
        }
        if let Some((name, _, _)) = members.fields.first() {
            return Some(Some(format!(
                "property `{name}` of `{from}` cannot be read through an interface"
            )));
        }
        if let Some((name, ..)) = members.generic.first() {
            return Some(Some(format!("generic method `{name}` is missing")));
        }
        for (name, params, ret) in &members.methods {
            let Some(f) = self.proto_method_for(from, name) else {
                if let Some(prop) = name.strip_prefix("get#").or(name.strip_prefix("set#")) {
                    return Some(Some(format!("property `{prop}` is missing")));
                }
                return Some(Some(format!("method `{name}` is missing")));
            };
            if self.funcs[f.0 as usize].ret.is_none() {
                self.ensure_checked(f, None);
            }
            let have_ret = self.funcs[f.0 as usize].ret.unwrap_or(Ty::Error);
            // The first parameter is `this`.
            let have = &self.funcs[f.0 as usize].params;
            if have.len() != params.len() + 1 || have[1..] != params[..] || have_ret != *ret {
                return Some(Some(format!("method `{name}` has a different signature")));
            }
        }
        Some(None)
    }

    /// Records that values of built-in type `from` became values of
    /// interface `iface` at `span`.
    pub(crate) fn note_builtin_impl(&mut self, from: Ty, iface: Ty, span: Span) {
        if !self
            .builtin_impls
            .iter()
            .any(|&(t, i, _)| t == from && i == iface)
        {
            self.builtin_impls.push((from, iface, span));
        }
    }

    /// Records that arrays of type `from` are used as arrays of type `to`
    /// (and so their elements, when arrays, likewise).
    pub(crate) fn note_array_upcast(&mut self, from: Ty, to: Ty) {
        let (Some(fe), Some(te)) = (from.elem(), to.elem()) else {
            return;
        };
        if fe == te || self.array_upcasts.contains(&(from, to)) {
            return;
        }
        self.array_upcasts.push((from, to));
        self.note_array_upcast(fe, te);
    }

    /// The array types whose values may be used as arrays of type `ty`
    /// (see `note_array_upcast`), `ty` first.
    fn array_subtypes(&self, ty: Ty) -> Vec<Ty> {
        let mut out = vec![ty];
        let mut i = 0;
        while i < out.len() {
            let elem = out[i].elem();
            for &(from, to) in &self.array_upcasts {
                if elem.is_some()
                    && to.elem() == elem
                    && !out.iter().any(|t| t.elem() == from.elem())
                {
                    out.push(from);
                }
            }
            i += 1;
        }
        out
    }

    /// The interfaces values of built-in types may be values of, with the
    /// type and where it became one: those they were converted to, and
    /// those such an interface converts to.
    fn builtin_uses(&mut self, iface: Ty) -> Vec<(Ty, Span)> {
        let mut out: Vec<(Ty, Span)> = Vec::new();
        for (from, i, span) in self.builtin_impls.clone() {
            if out.iter().any(|(t, _)| *t == from) {
                continue;
            }
            if i == iface || self.structural_mismatch(i, iface) == Some(None) {
                out.push((from, span));
            }
        }
        out
    }

    /// Instantiates the prototype methods that implement the interfaces
    /// used dynamically for the built-in types converted to interfaces;
    /// returns whether any new function was created (to be checked).
    pub(crate) fn instantiate_builtin_impls(&mut self) -> bool {
        let before = self.funcs.len();
        for ty in self.used_ifaces.clone() {
            let Some(members) = self.members_of(ty) else {
                continue;
            };
            for (from, _) in self.builtin_uses(ty) {
                if self.builtin_mismatch(from, &members) != Some(None) {
                    continue;
                }
                for (n, _, _) in &members.methods {
                    self.proto_method_for(from, n).expect("matched method");
                }
            }
        }
        self.funcs.len() > before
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
        let gname = crate::accessor::getter(&property.name);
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
            .any(|m| m.0 == crate::accessor::setter(&property.name))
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
                || members
                    .methods
                    .iter()
                    .any(|m| m.0 == crate::accessor::getter(&method.name))
            {
                let value = self.iface_field_read(obj, method, span)?;
                return Some(self.call_value(ctx, value, args, span));
            }
            let msg = format!("type `{}` has no method `{}`", obj.ty, method.name);
            self.error(codes::NO_PROPERTY, msg, method.span);
            for a in args {
                self.check_expr(ctx, a, None);
            }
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
            generic_slots: Vec::new(),
            filler_slots: Vec::new(),
            operators: Vec::new(),
        });
        self.shape_classes.insert(shape, idx);
        let methods: Vec<(usize, String, Ty)> = self.classes[idx]
            .fields
            .iter()
            .enumerate()
            .filter_map(|(i, f)| Some((i, f.name.strip_suffix("#fn")?.to_string(), f.ty)))
            .collect();
        for (field, name, fty) in methods {
            self.shape_method(idx, field, name, fty);
        }
        idx
    }

    /// A method of a shape class that calls the function stored in field
    /// `field`.
    fn shape_method(&mut self, class: usize, field: usize, name: String, fty: Ty) {
        let (params, ret) = fty.signature().expect("function type");
        let span = Span::default();
        let this_ty = self.classes[class].ty;
        let mut locals = vec![hir::Local {
            name: "this".into(),
            ty: this_ty,
            boxed: false,
        }];
        let mut args = Vec::new();
        for (i, &ty) in params.iter().enumerate() {
            locals.push(hir::Local {
                name: format!("<arg{i}>"),
                ty,
                boxed: false,
            });
            args.push(mk(
                ExprKind::Load(hir::Place::Local(hir::LocalId(i as u32 + 1))),
                ty,
                span,
            ));
        }
        let callee = mk(
            ExprKind::Load(hir::Place::Field {
                object: Box::new(mk(
                    ExprKind::Load(hir::Place::Local(hir::LocalId(0))),
                    this_ty,
                    span,
                )),
                class: hir::ClassId(class as u32),
                field: field as u32,
            }),
            fty,
            span,
        );
        let call = mk(
            ExprKind::CallClosure {
                callee: Box::new(callee),
                args,
            },
            ret,
            span,
        );
        let body = crate::return_call(call, ret);
        let fname = format!("{}.{name}", self.classes[class].name);
        let func = hir::FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: fname.clone(),
            params,
            ret: Some(ret),
            hir: Some(hir::Function {
                name: fname,
                params: (0..locals.len() as u32).map(hir::LocalId).collect(),
                ret,
                locals,
                body,
                span,
                captures: None,
            }),
            this_class: Some(class),
            class_scope: Some(class),
        });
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
                ok = e.ty != Ty::Error
                    && !this
                        .diags
                        .iter()
                        .skip(before)
                        .any(|d| d.severity == tsl_diagnostics::Severity::Error);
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
                let g = crate::accessor::getter(&k.name);
                let s = crate::accessor::setter(&k.name);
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
                    if let Some(p) = mname.strip_prefix("get#") {
                        ret.is_nullable() || given(p) || given(mname)
                    } else if let Some(p) = mname.strip_prefix("set#") {
                        let g = crate::accessor::getter(p);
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
        mk(
            ExprKind::Seq {
                stmts: vec![hir::Stmt::Let {
                    local,
                    init: crate::zero_value(self_ty, span),
                }],
                value: Box::new(mk(
                    ExprKind::Assign {
                        place: hir::Place::Local(local),
                        value: Box::new(value),
                    },
                    ty,
                    span,
                )),
            },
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
        let accessor = |n: &str| {
            n.strip_prefix("get#")
                .or_else(|| n.strip_prefix("set#"))
                .map(str::to_string)
        };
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
                if let Some(p) = name.name.strip_prefix("get#") {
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
                    values.push((format!("{}#fn", name.name), e));
                    continue;
                }
                if let Some(p) = name.name.strip_prefix("set#") {
                    let exp = members
                        .methods
                        .iter()
                        .find(|m| m.0 == name.name)
                        .and_then(|m| m.1.first().copied())
                        .or_else(|| members.fields.iter().find(|f| f.0 == p).map(|f| f.1))
                        .or_else(|| {
                            let getter = format!("get#{p}#fn");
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
                    values.push((format!("{}#fn", name.name), e));
                    continue;
                }
                let exp_field = members
                    .fields
                    .iter()
                    .find(|f| f.0 == name.name)
                    .map(|f| f.1)
                    .or_else(|| {
                        let g = crate::accessor::getter(&name.name);
                        members.methods.iter().find(|m| m.0 == g).map(|m| m.2)
                    });
                if let Some(fty) = exp_field {
                    values.push((name.name.clone(), self.check_expr_coerce(ctx, v, fty)));
                } else if let Some((_, mps, mret)) =
                    members.methods.iter().find(|m| m.0 == name.name)
                {
                    let mty = Ty::func(mps.clone(), *mret);
                    let e = self.check_expr_coerce(ctx, v, mty);
                    values.push((format!("{}#fn", name.name), e));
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
                    .any(|(v, _)| v == n || *v == format!("get#{n}#fn"))
            };
            let optional: Vec<(String, Ty)> = members
                .fields
                .iter()
                .map(|(n, t, _)| (n.clone(), *t))
                .chain(members.methods.iter().filter_map(|(n, ps, r)| {
                    let p = n.strip_prefix("get#")?;
                    // (A function-typed property, not an optional method,
                    // when it has a setter.)
                    let prop = r.non_null().signature().is_none()
                        || members.methods.iter().any(|m| m.0 == format!("set#{p}"));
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
                    if let Some(p) = n.strip_prefix("get#") {
                        if !all_fields.iter().any(|(f, _)| f == p) {
                            all_fields.push((p.to_string(), *ret));
                        }
                    }
                }
                let plain_methods: Vec<(String, Vec<Ty>, Ty)> = members
                    .methods
                    .iter()
                    .filter(|(n, _, _)| !n.starts_with("get#") && !n.starts_with("set#"))
                    .cloned()
                    .collect();
                // Methods are stored as function values in hidden fields
                // `name#fn`; the shape class gets methods calling them.
                let method_fields: Vec<(String, Ty)> = plain_methods
                    .iter()
                    .map(|(n, p, r)| (format!("{n}#fn"), Ty::func(p.clone(), *r)))
                    .collect();
                let mut values = Vec::new();
                // (Properties an index signature covers: more fields of the
                // object, read by name, see `iface_field_read`.)
                let index_ty = self.iface_index(t).and_then(|i| self.ifaces[i].index_ty);
                let mut extra: Vec<(String, Ty)> = Vec::new();
                for (name, v) in props {
                    let hidden = format!("{}#fn", name.name);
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
                        let expected = name.name.strip_prefix("set#").and_then(|p| {
                            let getter = format!("get#{p}#fn");
                            let (_, ret) = values
                                .iter()
                                .find(|(n, _)| *n == getter)?
                                .1
                                .ty
                                .signature()?;
                            Some(Ty::func(vec![ret], Ty::Void))
                        });
                        let e = self.check_expr(ctx, v, expected);
                        values.push((format!("{}#fn", name.name), e));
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

    /// Checks the `implements` clauses of all classes.
    pub(crate) fn check_implements(&mut self) {
        for idx in 0..self.classes.len() {
            let c = &self.classes[idx];
            if c.anonymous || !c.type_params.is_empty() || c.template.is_some() {
                continue;
            }
            self.check_class_implements(idx);
        }
    }

    /// Checks the `implements` clauses of one class.
    pub(crate) fn check_class_implements(&mut self, idx: usize) {
        let ns = self.class_ns(idx);
        self.with_ns(ns, |this| this.check_class_implements_inner(idx));
    }

    fn check_class_implements_inner(&mut self, idx: usize) {
        {
            let decl = self.class_decl(idx);
            let env = self.classes[idx].type_args.clone();
            for (i, args) in &decl.implements {
                let ty = match self.module_get(&i.name) {
                    Some(Binding::Interface(k)) if self.ifaces[k].type_params.is_empty() => {
                        self.ifaces[k].ty
                    }
                    // A generic interface: its instance, with the class's
                    // type parameters bound.
                    Some(Binding::Interface(k)) => {
                        if args.is_empty() && !crate::all_defaulted(&self.ifaces[k].type_params) {
                            self.needs_type_args(i);
                            continue;
                        }
                        let ty =
                            self.with_type_env(&env, |this| this.resolve_generic(i, args, i.span));
                        if ty == Ty::Error {
                            continue;
                        }
                        ty
                    }
                    _ => {
                        self.error(
                            codes::NOT_A_CLASS,
                            format!("`{}` is not an interface", i.name),
                            i.span,
                        );
                        continue;
                    }
                };
                let members = self.members_of(ty).unwrap_or_default();
                if let Some(reason) = self.class_mismatch(idx, &members) {
                    self.diags.push(
                        Diagnostic::error(
                            codes::TYPE_MISMATCH,
                            format!(
                                "class `{}` does not implement interface `{}`",
                                decl.name.name, i.name
                            ),
                        )
                        .with_span(i.span)
                        .with_note(reason),
                    );
                }
            }
        }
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

    /// The classes that get an itable for an interface of `members`, with
    /// its members each has one of its own for or must have (the others are
    /// optional and absent).
    fn itable_classes(
        &mut self,
        members: &Members,
        index: &MemberIndex,
    ) -> Vec<(usize, Vec<Slot>)> {
        let saved = (
            std::mem::replace(&mut self.absent_ok, true),
            std::mem::replace(&mut self.quiet_mismatch, true),
        );
        let out = self.itable_classes_(members, index);
        (self.absent_ok, self.quiet_mismatch) = saved;
        out
    }

    fn itable_classes_(
        &mut self,
        members: &Members,
        index: &MemberIndex,
    ) -> Vec<(usize, Vec<Slot>)> {
        // (A class matches only with every member it must have: those with
        // the one the fewest classes have. An accessor's may be a field or a
        // method of its property's name, a method's a field.)
        let required: Vec<&str> = index
            .required
            .iter()
            .map(|&slot| match slot {
                Slot::Field(i) => members.fields[i].0.as_str(),
                Slot::Method(i) => {
                    let name = members.methods[i].0.as_str();
                    let accessor = name.strip_prefix("get#").or(name.strip_prefix("set#"));
                    accessor.unwrap_or(name)
                }
            })
            .filter(|n| *n != "#new")
            .collect();
        let candidates: Vec<usize> = match self.classes_with_all(&required) {
            Some(classes) => classes,
            // Of optional properties only (a "weak type", as the props of a
            // component or a style): the classes with one of them, or with
            // no members (`{}`), as TypeScript allows to convert. (Others
            // given the type by `as` are read by name, without an itable.)
            None if index.required.is_empty()
                && members.ctor.is_none()
                && members.generic.is_empty() =>
            {
                let all: Vec<&str> = index.optional.keys().map(String::as_str).collect();
                self.classes_with_member_or_empty(&all)
            }
            None => (0..self.classes.len()).collect(),
        };
        let verify = std::env::var_os("TSL_VERIFY_ITABLES").is_some();
        let mut names = std::mem::take(&mut self.class_member_names);
        let mut out = Vec::new();
        if verify && !required.is_empty() {
            for class in 0..self.classes.len() {
                let c = &self.classes[class];
                let skip =
                    c.is_abstract || c.state != ResolveState::Done || !c.type_params.is_empty();
                if !skip && !candidates.contains(&class) {
                    assert!(
                        self.class_mismatch(class, members).is_some(),
                        "class `{}` matches an interface it has not the members of",
                        self.classes[class].name
                    );
                }
            }
        }
        for class in candidates {
            let c = &self.classes[class];
            if c.is_abstract || c.state != ResolveState::Done || !c.type_params.is_empty() {
                continue;
            }
            let mut only = index.required.clone();
            for n in names.entry(class).or_insert_with(|| member_names_of(c)) {
                if let Some(slots) = index.optional.get(n) {
                    only.extend(slots);
                }
            }
            only.sort_unstable();
            let ok = self
                .class_mismatch_of(class, members, Some(&only))
                .is_none();
            if verify && ok != self.class_mismatch(class, members).is_none() {
                panic!(
                    "class `{}` matches an interface on some members only",
                    self.classes[class].name
                );
            }
            if ok {
                out.push((class, only));
            }
        }
        self.class_member_names = names;
        out
    }

    /// Which of the interfaces `used` are open: one of `opened`, or one
    /// a value of them converts to. (A conversion needs every property
    /// the target requires: pairs without one are not tried, a trial
    /// costing as much as a failed conversion with its message.
    /// `TSL_VERIFY_OPEN` tries them all, to check that.)
    fn open_ifaces(&mut self, used: &[Ty], opened: &[Ty]) -> Vec<bool> {
        let verify = std::env::var_os("TSL_VERIFY_OPEN").is_some();
        let names: Vec<Option<HashSet<String>>> = opened
            .iter()
            .map(|&t| self.members_of(t).map(|m| member_names(&m)))
            .collect();
        let mut out = Vec::with_capacity(used.len());
        for &u in used {
            let required = self.members_of(u).map(|m| required_names(&m));
            let mut open = false;
            for (k, &t) in opened.iter().enumerate() {
                let may = match (&required, &names[k]) {
                    (Some(req), Some(have)) => req.iter().all(|n| have.contains(n)),
                    _ => true,
                };
                let fits = t == u || (may && self.can_coerce_to(t, u));
                if verify && !may && t != u && self.can_coerce_to(t, u) {
                    panic!("`{t}` converts to `{u}` without all of its required properties");
                }
                if fits {
                    open = true;
                    if !verify {
                        break;
                    }
                }
            }
            out.push(open);
        }
        out
    }

    /// Instantiates the generic methods that implement the generic
    /// interface methods called so far, in every class that gets an itable;
    /// returns whether any new function was created (to be checked).
    pub(crate) fn instantiate_iface_generics(&mut self) -> bool {
        let before = self.funcs.len();
        for ty in self.used_ifaces.clone() {
            let Some(idx) = self.iface_index(ty) else {
                continue;
            };
            let insts = self.ifaces[idx].generic_instances.clone();
            if insts.is_empty() {
                continue;
            }
            let members = self.members_of(ty).unwrap_or_default();
            for (class, _) in self.itable_classes(&members, &member_index(&members)) {
                for (name, tys, _, _) in &insts {
                    self.class_generic_instance(class, name, tys);
                }
            }
        }
        self.funcs.len() > before
    }

    /// Class `class`'s instance of its generic method `name` for `tys`.
    fn class_generic_instance(
        &mut self,
        class: usize,
        name: &str,
        tys: &[Ty],
    ) -> Option<hir::FuncId> {
        let g = self.classes[class]
            .generic_methods
            .iter()
            .find(|g| g.name == name && !g.is_static)
            .cloned()?;
        let span = self.class_decl(g.owner).methods[g.mi].name.span;
        self.instantiate_method(g.owner, g.mi, tys.to_vec(), span)
    }

    /// Interfaces and itables of the program: every class that matches an
    /// interface accessed dynamically gets an itable for it.
    pub(crate) fn finish_ifaces(&mut self) -> (Vec<hir::Iface>, Vec<hir::ITable>) {
        // (The classes and types are complete.)
        self.field_fits = Some(HashMap::default());
        let mut ifaces = Vec::new();
        let mut itables = Vec::new();
        // The object types of functions' parameters: a function called by
        // reflection (read from an `any`) converts its arguments to them.
        let params: Vec<Ty> = self
            .funcs
            .iter()
            .filter(|f| f.hir.is_some())
            .flat_map(|f| f.params.iter().copied())
            .collect();
        let mut seen = tsl_diagnostics::map::HashSet::default();
        let mut todo = params;
        prof("interfaces: parameters", || {
            while let Some(x) = todo.pop() {
                if !seen.insert(x) {
                    continue;
                }
                for m in x.flat().members() {
                    if let Some(e) = m.elem() {
                        todo.push(e);
                    } else if m.is_structural() && m.signature().is_none() && !m.is_nullish() {
                        self.iface_id(m);
                    }
                }
            }
        });
        let opened_started = std::time::Instant::now();
        // The object types in the properties of open interfaces (read by
        // name, so checked at run time against their types: `Close[]`
        // checks its elements against `Close`'s interface).
        let mut k = 0;
        while k < self.opened_ifaces.len() {
            let t = self.opened_ifaces[k];
            k += 1;
            let members = self.members_of(t).unwrap_or_default();
            // (Function-typed properties: adapters for values from dynamic
            // objects, see `hir::Iface::field_adapters`.)
            let fn_props: Vec<Ty> = members
                .fields
                .iter()
                .map(|f| f.1)
                .chain(
                    members
                        .methods
                        .iter()
                        .filter(|m| m.0.starts_with("get#") && m.1.is_empty())
                        .map(|m| m.2),
                )
                .filter(|&p| self.read_by_adapter(p))
                .collect();
            for p in fn_props {
                self.any_to_callable(p);
            }
            self.register_nested_ifaces(members.fields.iter().map(|f| f.1).collect());
        }
        // The object types in the optional properties of all of them: those
        // a class does not have, or has of a narrower type, are read by name
        // (`hir::ABSENT_FIELD`, `opt_method_getter_thunk`), and checked.
        let mut k = 0;
        while k < self.used_ifaces.len() {
            let t = self.used_ifaces[k];
            k += 1;
            let members = self.members_of(t).unwrap_or_default();
            let optional: Vec<Ty> = members
                .fields
                .iter()
                .map(|f| f.1)
                .chain(
                    members
                        .methods
                        .iter()
                        .filter(|m| m.0.starts_with("get#") && m.1.is_empty())
                        .map(|m| m.2),
                )
                .filter(|&t| optional_field(t))
                .collect();
            self.register_nested_ifaces(optional);
        }
        prof_add("interfaces: opened", opened_started.elapsed());
        let used = self.used_ifaces.clone();
        // Open interfaces: those an `as` gave to objects without all of
        // their members, and those such values convert to.
        let opened = self.opened_ifaces.clone();
        let open: Vec<bool> = prof("interfaces: open", || self.open_ifaces(&used, &opened));
        if crate::timing_on() {
            eprintln!(
                "timing     interfaces: {} used, {} opened, {} classes",
                used.len(),
                opened.len(),
                self.classes.len()
            );
        }
        // Only the methods (and accessors) that some call names get their
        // functions: an object type of many optional properties is one of
        // hundreds of classes, and an accessor for each of both would be
        // most of the program.
        let mut called = CalledMethods::default();
        called.add(self);
        let unused = self.unused_entry();
        // The entries left out so far: by interface and method, the
        // itables of the classes with a member of their own for it.
        let mut left_out: HashMap<(u32, u32), Vec<u32>> = HashMap::default();
        let mut itables_of: Vec<std::ops::Range<usize>> = Vec::new();
        for (k, ty) in used.iter().enumerate() {
            let first_itable = itables.len();
            let members = prof("interfaces: members", || {
                self.members_of(*ty).unwrap_or_default()
            });
            let insts = self
                .iface_index(*ty)
                .map(|i| self.ifaces[i].generic_instances.clone())
                .unwrap_or_default();
            // (Function-typed fields: the classes that hold such values.)
            let holders = |this: &Self, n: &str, t: Ty| -> Option<Vec<u32>> {
                this.read_by_adapter(t).then(|| {
                    this.classes_with_field(n)
                        .into_iter()
                        .filter(|&c| {
                            this.classes[c]
                                .field(n)
                                .map(|(_, f)| f.ty)
                                .is_some_and(|h| this.fn_field_fits(h, t))
                        })
                        .map(|c| c as u32)
                        .collect()
                })
            };
            // (By member: the classes holding its function values.)
            type Holders = Vec<Option<Vec<u32>>>;
            let (field_classes, getter_classes): (Holders, Holders) =
                prof("interfaces: holders", || {
                    (
                        members
                            .fields
                            .iter()
                            .map(|(n, t, _)| holders(self, n, *t))
                            .collect(),
                        members
                            .methods
                            .iter()
                            .map(|(n, _, r)| {
                                n.strip_prefix("get#").and_then(|p| holders(self, p, *r))
                            })
                            .collect(),
                    )
                });
            let adapter = |this: &Self, held: &Option<Vec<u32>>, t: Ty| {
                held.as_ref()
                    .filter(|_| open[k])
                    .and_then(|_| this.any_casts.get(&t).copied())
            };
            let field_adapters = members
                .fields
                .iter()
                .zip(&field_classes)
                .map(|((_, t, _), held)| adapter(self, held, *t))
                .collect();
            let getter_adapters = members
                .methods
                .iter()
                .zip(&getter_classes)
                .map(|((_, _, r), held)| adapter(self, held, *r))
                .collect();
            ifaces.push(hir::Iface {
                field_classes,
                getter_classes,
                field_adapters,
                getter_adapters,
                method_sigs: members
                    .methods
                    .iter()
                    .map(|(n, ps, r)| (ps.clone(), *r, members.rest_methods.contains(n)))
                    .chain(insts.iter().map(|(_, _, ps, r)| (ps.clone(), *r, false)))
                    .collect(),
                open: open[k],
                ty: *ty,
                fields: members
                    .fields
                    .iter()
                    .map(|(n, t, _)| hir::Field {
                        name: n.clone(),
                        ty: *t,
                    })
                    .collect(),
                methods: members
                    .methods
                    .iter()
                    .map(|m| m.0.clone())
                    .chain(
                        insts.iter().map(|(n, tys, _, _)| {
                            format!("{n}<{}>", crate::generics::type_list(tys))
                        }),
                    )
                    .collect(),
            });
            let match_started = std::time::Instant::now();
            let classes = prof("interfaces: matching classes", || {
                self.itable_classes(&members, &member_index(&members))
            });
            if crate::timing_on() && match_started.elapsed().as_millis() >= 100 {
                eprintln!(
                    "timing     slow match: {:.1} ms, {} classes, {} fields, {} methods: {}",
                    match_started.elapsed().as_secs_f64() * 1000.0,
                    classes.len(),
                    members.fields.len(),
                    members.methods.len(),
                    ty
                );
            }
            let itables_started = std::time::Instant::now();
            // (The entries of the members a class does not have, shared by
            // all: made when first needed.)
            let mut absent: Vec<Option<hir::FuncId>> = vec![None; members.methods.len()];
            for (class, own) in classes {
                let generic: Vec<hir::FuncId> = insts
                    .iter()
                    .filter_map(|(n, tys, _, _)| self.class_generic_instance(class, n, tys))
                    .collect();
                let mut fields = vec![hir::ABSENT_FIELD; members.fields.len()];
                let mut entries = vec![None; members.methods.len()];
                for slot in own {
                    match slot {
                        Slot::Field(i) => {
                            let (n, t, _) = &members.fields[i];
                            if let Some((k, f)) = self.classes[class].field(n) {
                                if f.ty.within(*t) {
                                    fields[i] = k as u32;
                                }
                            }
                        }
                        Slot::Method(i) => {
                            let at = (k as u32, i as u32);
                            entries[i] = Some(if called.has(at) {
                                self.itable_entry(class, &members.methods[i])
                            } else {
                                left_out.entry(at).or_default().push(itables.len() as u32);
                                unused
                            });
                        }
                    }
                }
                let mut methods = Vec::with_capacity(entries.len() + generic.len());
                for (i, own) in entries.into_iter().enumerate() {
                    methods.push(match own.or(absent[i]) {
                        Some(f) => f,
                        None if !called.has((k as u32, i as u32)) => unused,
                        None => {
                            let f = self.itable_entry(class, &members.methods[i]);
                            *absent[i].insert(f)
                        }
                    });
                }
                methods.extend(generic);
                itables.push(hir::ITable {
                    class: hir::Implementor::Class(hir::ClassId(class as u32)),
                    iface: hir::IfaceId(k as u32),
                    fields,
                    methods,
                });
            }
            prof_add("interfaces: class itables", itables_started.elapsed());
            // Built-in values: one itable per type (readonly arrays share
            // the itable of their mutable type, see `tsl_mir::ArrayType`).
            let mut seen: Vec<Option<Ty>> = Vec::new();
            let uses = prof("interfaces: builtin uses", || self.builtin_uses(*ty));
            for (from, _) in uses {
                if self.builtin_mismatch(from, &members) != Some(None) {
                    continue;
                }
                let methods: Vec<hir::FuncId> = members
                    .methods
                    .iter()
                    .map(|(n, _, _)| self.proto_method_for(from, n).expect("matched method"))
                    .collect();
                // Arrays used as arrays of `from` run its implementation.
                for t in self.array_subtypes(from) {
                    if seen.contains(&t.elem()) {
                        continue;
                    }
                    seen.push(t.elem());
                    itables.push(hir::ITable {
                        class: hir::Implementor::Builtin(t),
                        iface: hir::IfaceId(k as u32),
                        fields: Vec::new(),
                        methods: methods.clone(),
                    });
                }
            }
            itables_of.push(first_itable..itables.len());
        }
        // (The functions made call more: usually none.)
        while let Some(more) = called.add(self) {
            for (k, i) in more {
                let Some(ty) = used.get(k as usize) else {
                    continue;
                };
                let members = self.members_of(*ty).unwrap_or_default();
                let Some(method) = members.methods.get(i as usize) else {
                    continue;
                };
                let own = left_out.remove(&(k, i)).unwrap_or_default();
                let mut absent = None;
                for t in itables_of[k as usize].clone() {
                    let hir::Implementor::Class(class) = itables[t].class else {
                        continue;
                    };
                    let class = class.0 as usize;
                    itables[t].methods[i as usize] = if own.binary_search(&(t as u32)).is_ok() {
                        self.itable_entry(class, method)
                    } else {
                        *absent.get_or_insert_with(|| self.itable_entry(class, method))
                    };
                }
            }
        }
        self.drop_uncalled(&called, &mut ifaces, &mut itables);
        if crate::timing_on() {
            eprintln!(
                "timing     interfaces: {} itables, {} entries",
                itables.len(),
                itables.iter().map(|t| t.methods.len()).sum::<usize>()
            );
        }
        (ifaces, itables)
    }

    /// Leaves the methods no call names out of the itables: each
    /// interface has those called first, and its itables only these.
    fn drop_uncalled(
        &mut self,
        called: &CalledMethods,
        ifaces: &mut [hir::Iface],
        itables: &mut [hir::ITable],
    ) {
        fn reorder<T>(list: &mut Vec<T>, order: &[u32]) {
            let mut old: Vec<Option<T>> = std::mem::take(list).into_iter().map(Some).collect();
            list.extend(
                order
                    .iter()
                    .map(|&i| old[i as usize].take().expect("each once")),
            );
        }
        // By interface: the methods in their new order (`None`: as they
        // were), and how many are called.
        let orders: Vec<Option<(Vec<u32>, usize)>> = ifaces
            .iter()
            .enumerate()
            .map(|(k, i)| {
                // (Instances of generic methods come after the others, and
                // a class may have fewer.)
                let generic = self
                    .iface_index(i.ty)
                    .is_some_and(|i| !self.ifaces[i].generic_instances.is_empty());
                let (mut order, rest): (Vec<u32>, Vec<u32>) =
                    (0..i.methods.len() as u32).partition(|&m| called.has((k as u32, m)));
                let n_called = order.len();
                order.extend(rest);
                (!generic).then_some((order, n_called))
            })
            .collect();
        for (i, order) in ifaces.iter_mut().zip(&orders) {
            if let Some((order, _)) = order {
                reorder(&mut i.methods, order);
                reorder(&mut i.method_sigs, order);
                reorder(&mut i.getter_classes, order);
                reorder(&mut i.getter_adapters, order);
            }
        }
        for t in itables {
            if let Some((order, n)) = &orders[t.iface.0 as usize] {
                t.methods = order[..*n].iter().map(|&m| t.methods[m as usize]).collect();
            }
        }
        // The calls name them by their new places.
        let places: Vec<Option<Vec<u32>>> = orders
            .into_iter()
            .map(|o| {
                let (order, _) = o?;
                let mut places = vec![0; order.len()];
                for (to, from) in order.into_iter().enumerate() {
                    places[from as usize] = to as u32;
                }
                Some(places)
            })
            .collect();
        let mut to_new = |e: &mut hir::Expr| {
            if let ExprKind::CallIface { iface, method, .. } = &mut e.kind {
                if let Some(Some(places)) = places.get(iface.0 as usize) {
                    *method = places[*method as usize];
                }
            }
        };
        let funcs = self.funcs.iter_mut().filter_map(|f| f.hir.as_mut());
        for f in funcs.chain(&mut self.init) {
            for s in &mut f.body {
                crate::hirwalk::visit_stmt_mut(s, &mut to_new);
            }
        }
    }

    /// The entry of the interface methods no call names: never called.
    fn unused_entry(&mut self) -> hir::FuncId {
        let name = "<unused>".to_string();
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params: Vec::new(),
            ret: Some(Ty::Void),
            hir: Some(hir::Function {
                name,
                params: Vec::new(),
                ret: Ty::Void,
                locals: Vec::new(),
                body: vec![hir::Stmt::Return(None)],
                span: Span::default(),
                captures: None,
            }),
            this_class: None,
            class_scope: None,
        })
    }

    /// The function of class `class` for interface method `(n, params, ret)`,
    /// which it has (`class_mismatch`).
    fn itable_entry(
        &mut self,
        class: usize,
        (n, params, ret): &(String, Vec<Ty>, Ty),
    ) -> hir::FuncId {
        if let Some(m) = self.classes[class].method(n) {
            let f = m.func;
            if self.funcs[f.0 as usize].params.len() < params.len() {
                self.fewer_params_thunk(class, f, params, *ret)
            } else {
                f
            }
        } else if let Some(prop) = n.strip_prefix("get#") {
            if let Some((fi, f)) = self.classes[class].field(prop) {
                let fty = f.ty;
                if fty == *ret {
                    self.make_field_accessor_thunk(class, prop, fi, fty, false)
                } else {
                    self.converting_field_thunk(class, prop, fi, fty, *ret, false)
                        .expect("a getter converts (`class_mismatch`)")
                }
            } else {
                self.opt_method_getter_thunk(class, prop, *ret)
            }
        } else if let Some(prop) = n.strip_prefix("set#") {
            match self.classes[class].field(prop) {
                Some((fi, f)) if f.ty == params[0] => {
                    let fty = f.ty;
                    self.make_field_accessor_thunk(class, prop, fi, fty, true)
                }
                Some((fi, f)) => {
                    let fty = f.ty;
                    self.converting_field_thunk(class, prop, fi, fty, params[0], true)
                        .unwrap_or_else(|| self.no_setter_thunk(class, prop, params))
                }
                None if self.has_member_named(class, prop) => {
                    self.no_setter_thunk(class, prop, params)
                }
                None => self.dyn_setter_thunk(class, prop, params[0]),
            }
        } else {
            unreachable!("matched method `{n}`")
        }
    }

    /// Synthesizes (and caches) the itable entry for class method `method`
    /// taking fewer parameters than interface parameters `params`: it takes
    /// them all and calls the method with the leading ones.
    fn fewer_params_thunk(
        &mut self,
        class: usize,
        method: hir::FuncId,
        params: &[Ty],
        ret: Ty,
    ) -> hir::FuncId {
        let key = (method, params.len());
        if let Some(&id) = self.fewer_params_thunks.get(&key) {
            return id;
        }
        let class_ty = self.classes[class].ty;
        let span = Span::default();
        let n_used = self.funcs[method.0 as usize].params.len();
        let mut locals = vec![hir::Local {
            name: "this".into(),
            ty: class_ty,
            boxed: false,
        }];
        locals.extend(params.iter().enumerate().map(|(i, &ty)| hir::Local {
            name: format!("#p{i}"),
            ty,
            boxed: false,
        }));
        let args: Vec<hir::Expr> = (0..=n_used)
            .map(|i| {
                mk(
                    ExprKind::Load(Place::Local(LocalId(i as u32))),
                    locals[i].ty,
                    span,
                )
            })
            .collect();
        let call = mk(ExprKind::Call { func: method, args }, ret, span);
        let body = crate::return_call(call, ret);
        let name = format!("{}#fewer", self.funcs[method.0 as usize].name);
        let param_ids: Vec<LocalId> = (0..locals.len() as u32).map(LocalId).collect();
        let id = hir::FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params: params.to_vec(),
            ret: Some(ret),
            hir: Some(hir::Function {
                name,
                params: param_ids,
                ret,
                locals,
                body,
                span,
                captures: None,
            }),
            this_class: Some(class),
            class_scope: Some(class),
        });
        self.fewer_params_thunks.insert(key, id);
        id
    }

    /// Synthesizes (and caches) a 1-statement getter or setter thunk reading or
    /// writing plain field `field_idx` of `class`, used when a class with a
    /// plain field implements an accessor-backed interface property or an
    /// abstract base property.
    pub(crate) fn make_field_accessor_thunk(
        &mut self,
        class: usize,
        prop: &str,
        field_idx: usize,
        field_ty: Ty,
        is_setter: bool,
    ) -> hir::FuncId {
        let key = (class, prop.to_string(), is_setter);
        if let Some(&id) = self.field_accessor_thunks.get(&key) {
            return id;
        }
        let class_ty = self.classes[class].ty;
        let class_id = hir::ClassId(class as u32);
        let span = Span::default();
        let this_expr = mk(ExprKind::Load(Place::Local(LocalId(0))), class_ty, span);
        let place = Place::Field {
            object: Box::new(this_expr),
            class: class_id,
            field: field_idx as u32,
        };
        let (name, params, ret, locals, body) = if is_setter {
            let locals = vec![
                hir::Local {
                    name: "this".into(),
                    ty: class_ty,
                    boxed: false,
                },
                hir::Local {
                    name: "v".into(),
                    ty: field_ty,
                    boxed: false,
                },
            ];
            let assign = mk(
                ExprKind::Assign {
                    place,
                    value: Box::new(mk(ExprKind::Load(Place::Local(LocalId(1))), field_ty, span)),
                },
                field_ty,
                span,
            );
            (
                format!("{}.set#{prop}", self.classes[class].name),
                vec![field_ty],
                Ty::Void,
                locals,
                vec![hir::Stmt::Expr(assign), hir::Stmt::Return(None)],
            )
        } else {
            let locals = vec![hir::Local {
                name: "this".into(),
                ty: class_ty,
                boxed: false,
            }];
            let load = mk(ExprKind::Load(place), field_ty, span);
            (
                format!("{}.get#{prop}", self.classes[class].name),
                Vec::new(),
                field_ty,
                locals,
                vec![hir::Stmt::Return(Some(load))],
            )
        };
        let param_ids: Vec<LocalId> = (0..locals.len() as u32).map(LocalId).collect();
        let id = hir::FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params,
            ret: Some(ret),
            hir: Some(hir::Function {
                name,
                params: param_ids,
                ret,
                locals,
                body,
                span,
                captures: None,
            }),
            this_class: Some(class),
            class_scope: Some(class),
        });
        self.field_accessor_thunks.insert(key, id);
        id
    }

    /// Whether property type `t`, which cannot be checked at run time, is
    /// one of functions, or of values and one function type (`boolean | (()
    /// => boolean)`): read by name from an object that may hold another
    /// type of value, it is adapted (see `hir::Iface::field_adapters`).
    fn read_by_adapter(&self, t: Ty) -> bool {
        !self.castable(t) && (fn_like(t) || self.value_or_fn(t))
    }

    /// Whether `t` is a union of one function type and values that can be
    /// checked at run time, which `any_to_callable` converts any value to.
    pub(crate) fn value_or_fn(&self, t: Ty) -> bool {
        let members = t.flat().members();
        let (fns, rest): (Vec<Ty>, Vec<Ty>) = members
            .into_iter()
            .partition(|m| m.signature().is_some() && !m.is_structural());
        matches!(fns[..], [f] if !f.has_rest())
            && rest.iter().any(|m| !m.is_nullish())
            && self.castable(Ty::union(rest))
    }

    /// Whether a function value of type `have` (a field's) converts to
    /// `want` (a property read through an interface), as TypeScript allows
    /// a function of fewer parameters or a wider result: an adapter.
    pub(crate) fn fn_field_converts(&mut self, have: Ty, want: Ty) -> bool {
        if !fn_like(have) || !fn_like(want) {
            return false;
        }
        if self.fn_field_trials.contains(&(have, want)) {
            return false;
        }
        self.fn_field_trials.push((have, want));
        let ok = self.can_coerce_to(have, want);
        self.fn_field_trials.pop();
        ok
    }

    /// The itable entry reading (or, `is_setter`, writing) field
    /// `field_idx` of `class`, of function type `field_ty`, as interface
    /// property type `want`: the value converted (a function adapter). A
    /// written function whose result is wider than the field's has it
    /// narrowed as `as` does (`undefined` passes); `None` when a written
    /// value cannot be converted.
    fn converting_field_thunk(
        &mut self,
        class: usize,
        prop: &str,
        field_idx: usize,
        field_ty: Ty,
        want: Ty,
        is_setter: bool,
    ) -> Option<hir::FuncId> {
        let key = (
            class,
            format!("{}#{prop}", if is_setter { "cset" } else { "cget" }),
            want,
        );
        if let Some(&id) = self.opt_method_thunks.get(&key) {
            return Some(id);
        }
        let class_ty = self.classes[class].ty;
        let span = Span::default();
        let this_expr = mk(ExprKind::Load(Place::Local(LocalId(0))), class_ty, span);
        let place = Place::Field {
            object: Box::new(this_expr),
            class: hir::ClassId(class as u32),
            field: field_idx as u32,
        };
        let mut locals = vec![hir::Local {
            name: "this".into(),
            ty: class_ty,
            boxed: false,
        }];
        let (name, params, ret, body) = if is_setter {
            locals.push(hir::Local {
                name: "v".into(),
                ty: want,
                boxed: false,
            });
            let v = mk(ExprKind::Load(Place::Local(LocalId(1))), want, span);
            let value = if self.fn_field_converts(want, field_ty) {
                self.coerce(v, field_ty)
            } else if self.by_name_fits_deep(field_ty, want) {
                // (`number | undefined` for `number`: as `as` converts.)
                self.as_cast(v, field_ty, span)
            } else {
                self.fn_downcast(&v, field_ty, span)?
            };
            let assign = mk(
                ExprKind::Assign {
                    place,
                    value: Box::new(value),
                },
                field_ty,
                span,
            );
            (
                format!("{}.cset#{prop}", self.classes[class].name),
                vec![want],
                Ty::Void,
                vec![hir::Stmt::Expr(assign), hir::Stmt::Return(None)],
            )
        } else {
            let load = mk(ExprKind::Load(place), field_ty, span);
            let value = self.coerce(load, want);
            (
                format!("{}.cget#{prop}", self.classes[class].name),
                Vec::new(),
                want,
                vec![hir::Stmt::Return(Some(value))],
            )
        };
        let param_ids: Vec<LocalId> = (0..locals.len() as u32).map(LocalId).collect();
        let id = hir::FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params,
            ret: Some(ret),
            hir: Some(hir::Function {
                name,
                params: param_ids,
                ret,
                locals,
                body,
                span,
                captures: None,
            }),
            this_class: Some(class),
            class_scope: Some(class),
        });
        self.opt_method_thunks.insert(key, id);
        Some(id)
    }

    /// The itable entry of interface setter `set#prop` for a class with
    /// only a getter of `prop` (or a function field a write cannot convert
    /// to): it throws a `TypeError`.
    fn no_setter_thunk(&mut self, class: usize, prop: &str, params: &[Ty]) -> hir::FuncId {
        let key = (class, format!("set#{prop}"), Ty::Void);
        if let Some(&id) = self.opt_method_thunks.get(&key) {
            return id;
        }
        let class_ty = self.classes[class].ty;
        let span = Span::default();
        let mut locals = vec![hir::Local {
            name: "this".into(),
            ty: class_ty,
            boxed: false,
        }];
        locals.extend(params.iter().enumerate().map(|(i, &ty)| hir::Local {
            name: format!("#p{i}"),
            ty,
            boxed: false,
        }));
        // (As JavaScript names it: `x of #<C>`, literals' classes `Object`.)
        let cname = &self.classes[class].name;
        let cname = cname.rsplit('.').next().unwrap_or(cname);
        let cname = if cname.starts_with('#') || cname.is_empty() {
            "Object"
        } else {
            cname
        };
        let what = format!("{prop} of #<{cname}>");
        let name_arg = mk(ExprKind::Const(hir::Const::Str(what)), Ty::Str, span);
        let fail = self.call_prelude_fn_hir(
            crate::prelude::PreludeFn::NoSetter,
            &[],
            vec![name_arg],
            span,
        );
        let name = format!("{}.noset#{prop}", self.classes[class].name);
        let param_ids: Vec<LocalId> = (0..locals.len() as u32).map(LocalId).collect();
        let id = hir::FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params: params.to_vec(),
            ret: Some(Ty::Void),
            hir: Some(hir::Function {
                name,
                params: param_ids,
                ret: Ty::Void,
                locals,
                body: vec![hir::Stmt::Expr(fail)],
                span,
                captures: None,
            }),
            this_class: Some(class),
            class_scope: Some(class),
        });
        self.opt_method_thunks.insert(key, id);
        id
    }

    /// Whether the object types an `any` value converted to `t` is checked
    /// against (its members', elements', ...) are interfaces already (as
    /// the conversion needs; those registered while interfaces are
    /// finished are not).
    fn cast_ifaces_known(&self, t: Ty) -> bool {
        let mut todo = vec![t];
        let mut seen = Vec::new();
        while let Some(x) = todo.pop() {
            if seen.contains(&x) {
                continue;
            }
            seen.push(x);
            for m in x.without_ext().flat().members() {
                if let Some(e) = m.elem() {
                    todo.push(e);
                } else if let Some(v) = m.dict_value() {
                    todo.push(v);
                } else if let Some(es) = m.tuple_fields() {
                    todo.extend(es);
                } else if m.is_structural()
                    && m.signature().is_none()
                    && !m.is_nullish()
                    && !self.used_iface_ids.contains_key(&m)
                {
                    return false;
                }
            }
        }
        true
    }

    /// Registers the object types in `types` (their members', elements',
    /// tuples' elements) as interfaces, for values read by name and checked
    /// against them.
    fn register_nested_ifaces(&mut self, mut todo: Vec<Ty>) {
        let mut seen = Vec::new();
        while let Some(x) = todo.pop() {
            if seen.contains(&x) {
                continue;
            }
            seen.push(x);
            for m in x.flat().members() {
                if let Some(e) = m.elem() {
                    todo.push(e);
                } else if let Some(es) = m.tuple_fields().filter(|_| m.tuple_array().is_some()) {
                    todo.extend(es);
                } else if m.is_structural() && m.signature().is_none() && !m.is_nullish() {
                    self.iface_id(m);
                }
            }
        }
    }

    /// A setter thunk for an optional property `prop` the class does not
    /// have: writes it by name, into the object's dynamic area (design doc
    /// 11.17). One for every class (its receiver is not used as a class).
    fn dyn_setter_thunk(&mut self, class: usize, prop: &str, param: Ty) -> hir::FuncId {
        let key = (usize::MAX, format!("set#{prop}"), param);
        if let Some(&id) = self.opt_method_thunks.get(&key) {
            return id;
        }
        let class_ty = self.classes[class].ty;
        let span = Span::default();
        let locals = vec![
            hir::Local {
                name: "this".into(),
                ty: class_ty,
                boxed: false,
            },
            hir::Local {
                name: "#p0".into(),
                ty: param,
                boxed: false,
            },
        ];
        let this = mk(ExprKind::Load(Place::Local(LocalId(0))), class_ty, span);
        let value = mk(ExprKind::Load(Place::Local(LocalId(1))), param, span);
        let key_expr = Self::str_const(prop, span);
        let write = self.any_prim(hir::InstPrim::ReflectSet, vec![this, key_expr, value], span);
        let name = format!("dynset#{prop}");
        let id = hir::FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params: vec![param],
            ret: Some(Ty::Void),
            hir: Some(hir::Function {
                name,
                params: vec![LocalId(0), LocalId(1)],
                ret: Ty::Void,
                locals,
                body: vec![hir::Stmt::Expr(write)],
                span,
                captures: None,
            }),
            this_class: Some(class),
            class_scope: Some(class),
        });
        self.opt_method_thunks.insert(key, id);
        id
    }

    /// Synthesizes (and caches) a getter thunk for an optional interface method
    /// `f?(...): R` on `class`: returns a bound closure if `class` implements
    /// method `f`, or `undefined` if omitted.
    fn opt_method_getter_thunk(&mut self, class: usize, prop: &str, ret_ty: Ty) -> hir::FuncId {
        let omitted = self.classes[class].method(prop).is_none();
        // (One thunk returns `undefined` for every class omitting it: an
        // interface of optional members, as the props of a component, gets
        // an itable in most classes. Its receiver, of the first class's
        // type, is not used.)
        let key = (
            if omitted { usize::MAX } else { class },
            prop.to_string(),
            ret_ty,
        );
        if let Some(&id) = self.opt_method_thunks.get(&key) {
            return id;
        }
        let class_ty = self.classes[class].ty;
        let span = Span::default();
        let locals = vec![hir::Local {
            name: "this".into(),
            ty: class_ty,
            boxed: false,
        }];
        let value = if let Some(m) = self.classes[class].method(prop).cloned() {
            let fty = ret_ty.non_null();
            let (ps, r) = fty.signature().expect("optional method function type");
            let adapter = self.bound_adapter(class, &m, &ps, r, fty, span);
            let closure = mk(
                ExprKind::Closure {
                    func: adapter,
                    captures: vec![mk(ExprKind::Load(Place::Local(LocalId(0))), class_ty, span)],
                },
                fty,
                span,
            );
            self.coerce(closure, ret_ty)
        } else if !(self.castable(ret_ty) && self.cast_ifaces_known(ret_ty)) {
            // (Of a type an `any` value cannot be checked against now: as
            // if absent.)
            mk(ExprKind::Const(hir::Const::Undefined), ret_ty, span)
        } else {
            // Read by name: the object's dynamic area may have it (a spread
            // of an `object` value, `Object.assign`; design doc 11.17),
            // `undefined` when it does not.
            let this = mk(ExprKind::Load(Place::Local(LocalId(0))), class_ty, span);
            let key = Self::str_const(prop, span);
            let read = self.any_prim(hir::InstPrim::ReflectProp, vec![this, key], span);
            self.as_cast(read, ret_ty, span)
        };
        let name = if omitted {
            format!("opt#{prop}")
        } else {
            format!("{}.opt#{prop}", self.classes[class].name)
        };
        let id = hir::FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params: Vec::new(),
            ret: Some(ret_ty),
            hir: Some(hir::Function {
                name,
                params: vec![LocalId(0)],
                ret: ret_ty,
                locals,
                body: vec![hir::Stmt::Return(Some(value))],
                span,
                captures: None,
            }),
            this_class: Some(class),
            class_scope: Some(class),
        });
        self.opt_method_thunks.insert(key, id);
        id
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

/// The interface methods the functions checked so far call.
#[derive(Default)]
struct CalledMethods {
    /// By interface and method.
    found: HashSet<(u32, u32)>,
    /// How many functions were looked at.
    seen: usize,
    init: bool,
}

impl CalledMethods {
    fn has(&self, at: (u32, u32)) -> bool {
        self.found.contains(&at)
    }

    /// Adds the calls of the functions made since: those not found before,
    /// `None` when there are none.
    fn add(&mut self, c: &Checker<'_>) -> Option<Vec<(u32, u32)>> {
        let mut new = Vec::new();
        let mut note = |e: &hir::Expr| {
            if let ExprKind::CallIface { iface, method, .. } = &e.kind {
                if self.found.insert((iface.0, *method)) {
                    new.push((iface.0, *method));
                }
            }
        };
        let init = c.init.iter().filter(|_| !self.init);
        for f in c.funcs[self.seen..]
            .iter()
            .filter_map(|f| f.hir.as_ref())
            .chain(init)
        {
            for s in &f.body {
                crate::hirwalk::visit_stmt(s, &mut note);
            }
        }
        self.init = true;
        self.seen = c.funcs.len();
        (!new.is_empty()).then_some(new)
    }
}
