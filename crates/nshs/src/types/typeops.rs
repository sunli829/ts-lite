//! Type-level features (M7.7): literal types, tuples, intersections,
//! `keyof`, `typeof`, indexed access, conditional and mapped types, and the
//! built-in utility types.
//!
//! Everything is computed when the type is resolved; generics are
//! monomorphized, so the operands are known. Literal types are erased to
//! their base types (`"a"` is `string`), but the literal values of
//! properties are remembered as discriminants for narrowing
//! discriminated unions. Tuples are object types with fields `"0"`, `"1"`,
//! ...

use crate::{
    diagnostics::{
        codes,
        map::HashMap,
        names::{array_index, getter, number_text, sort_index_names, MemberName},
        Span,
    },
    hir::{self, Const, FuncId, Lit, Ty, TyKind},
    syntax::ast,
    types::{
        class::{ResolveState, StaticMember},
        Binding, Checker, FnCtx, RetMode,
    },
};

/// The literal values a type expression allows, if it is a literal type or
/// a union of them.
pub(crate) fn literal_values(te: &ast::TypeExpr) -> Option<Vec<Const>> {
    match te {
        ast::TypeExpr::Literal(l, _) => Some(vec![lit_const(l)]),
        ast::TypeExpr::Union(members, _) => {
            let mut out = Vec::new();
            for m in members {
                out.extend(literal_values(m)?);
            }
            Some(out)
        }
        _ => None,
    }
}

pub(crate) fn lit_const(l: &ast::LitType) -> Const {
    match l {
        ast::LitType::Str(s) => Const::Str(s.clone()),
        ast::LitType::Num(n) => Const::F64(*n),
        ast::LitType::Bool(b) => Const::Bool(*b),
    }
}

pub(crate) fn literal_const(l: &Lit) -> Const {
    match l {
        Lit::Bool(b) => Const::Bool(*b),
        Lit::Num(bits) => Const::F64(f64::from_bits(*bits)),
        Lit::Str(s) => Const::Str(s.clone()),
    }
}

/// The tuple type `[A, B]` (`[]` is `never[]`).
pub(crate) fn tuple_type(elems: Vec<Ty>) -> Ty {
    if elems.is_empty() {
        return Ty::array(Ty::Never);
    }
    Ty::tuple(elems)
}

/// The common type of two values, e.g. of the elements of an array
/// literal: the wider of two numeric types, or their union.
pub(crate) fn common_type(a: Ty, b: Ty) -> Ty {
    if a == Ty::Error || b == Ty::Error {
        return Ty::Error;
    }
    let covers = |t: Ty, x: Ty| t.members().iter().any(|&m| m == x || x.widens_to(m));
    if covers(a, b) {
        a
    } else if !b.is_union() && a.members().iter().all(|&m| m == b || m.widens_to(b)) {
        b
    } else {
        Ty::union([a, b])
    }
}

/// Object types `a` and `b` (not tuples) with different properties as one,
/// as TypeScript's normalization of object literal unions reads them: the
/// properties of both, those missing in one `T | undefined`; a property in
/// both has one type, or one of them is the other with `undefined`.
pub(crate) fn normalized_objects(a: Ty, b: Ty) -> Option<Ty> {
    normalized_objects_with(a, b, false)
}

/// [`normalized_objects`], with literal types of one base in a property
/// joined (`{ value: "all" }` and `{ value: "losers" }`: `"all" |
/// "losers"`), for the items of an array literal.
pub(crate) fn normalized_objects_with(a: Ty, b: Ty, join_literals: bool) -> Option<Ty> {
    let (TyKind::Object(fa, _), TyKind::Object(fb, _)) = (a.kind(), b.kind()) else {
        return None;
    };
    if a == b || tuple_elems(a).is_some() || tuple_elems(b).is_some() {
        return None;
    }
    let mut out: Vec<(String, Ty)> = Vec::new();
    for (n, t) in fa.iter() {
        match fb.iter().find(|x| x.0 == *n) {
            Some((_, u)) if u == t => out.push((n.clone(), *t)),
            Some((_, u)) if Ty::union([*u, Ty::Undefined]) == *t => out.push((n.clone(), *t)),
            Some((_, u)) if Ty::union([*t, Ty::Undefined]) == *u => out.push((n.clone(), *u)),
            Some((_, u))
                if join_literals
                    && u.members().iter().all(|m| m.is_literal())
                    && t.members().iter().all(|m| m.is_literal())
                    && u.widened() == t.widened() =>
            {
                out.push((n.clone(), Ty::union([*t, *u])))
            }
            Some(_) => return None,
            None => out.push((n.clone(), Ty::union([*t, Ty::Undefined]))),
        }
    }
    for (n, u) in fb.iter() {
        if !fa.iter().any(|x| x.0 == *n) {
            out.push((n.clone(), Ty::union([*u, Ty::Undefined])));
        }
    }
    Some(Ty::object(out))
}

/// The element type of a tuple read as an array: the common type of its
/// elements.
pub(crate) fn tuple_union(ty: Ty) -> Option<Ty> {
    let elems = tuple_elems(ty)?;
    // Literals stay a union of literals (`["a", "b"] as const` iterates
    // `"a" | "b"`, as in TypeScript).
    if !elems.is_empty() && elems.iter().all(|t| t.is_literal()) {
        return Some(Ty::union(elems));
    }
    elems.into_iter().reduce(common_type)
}

/// The element types of a tuple type (`never[]` is the empty tuple `[]`).
pub(crate) fn tuple_elems(ty: Ty) -> Option<Vec<Ty>> {
    if ty == Ty::array(Ty::Never) {
        return Some(Vec::new());
    }
    ty.tuple_fields()
}

impl Checker<'_> {
    /// Records the literal values of the properties of `ty` (an object
    /// type, interface or class) declared with literal types.
    pub(crate) fn record_discriminants<'t>(
        &mut self,
        ty: Ty,
        props: impl Iterator<Item = (&'t str, &'t ast::TypeExpr, bool)>,
    ) {
        for (name, te, optional) in props {
            if let Some(mut values) = literal_values(te) {
                // (`x?: "a"` may also be `undefined`.)
                if optional {
                    values.push(Const::Undefined);
                }
                let entry = self
                    .discriminants
                    .entry((ty, name.to_string()))
                    .or_default();
                for v in values {
                    if !entry.contains(&v) {
                        entry.push(v);
                    }
                }
            }
        }
    }

    /// The values of property `name` of `ty` (an object type, interface or
    /// class) when they tell it apart from others: as declared with literal
    /// types, or those its type has (`readonly kind = "a"`, `kind: Kind`).
    pub(crate) fn discriminant(&mut self, ty: Ty, name: &str) -> Option<Vec<Const>> {
        if name == "length" {
            // (A tuple's: `t.length === 2`.)
            if let Some(elems) = tuple_elems(ty) {
                let least = ty.tuple_required().unwrap_or(elems.len());
                return Some(
                    (least..=elems.len())
                        .map(|n| Const::F64(n as f64))
                        .collect(),
                );
            }
        }
        if let Some(values) = self.discriminants.get(&(ty, name.to_string())) {
            return Some(values.clone());
        }
        let field = match self.class_index(ty) {
            Some(c) => {
                let (_, field) = self.classes[c].field(name)?;
                field.narrowed.unwrap_or(field.ty)
            }
            None if ty.elem().is_some() || ty.dict_value().is_some() => return None,
            None => {
                let members = self.members_of(ty)?;
                members.fields.iter().find(|f| f.0 == name)?.1
            }
        };
        let of = |m: Ty| match m {
            Ty::Null => Some(vec![Const::Null]),
            Ty::Undefined => Some(vec![Const::Undefined]),
            m => Some(m.literals()?.1.iter().map(literal_const).collect()),
        };
        let values: Option<Vec<Vec<Const>>> = (field.members()).into_iter().map(of).collect();
        values.map(|v| v.concat()).filter(|v| !v.is_empty())
    }

    /// Sorts the properties of object type `ty` as its literals have them.
    /// (Without one: array indices first, as in any object.)
    pub(crate) fn in_source_order<T>(&self, ty: Ty, fields: &mut [T], name: impl Fn(&T) -> &str) {
        if let Some(&c) = self.shape_classes.get(&ty) {
            let order = &self.classes[c].fields;
            fields.sort_by_key(|f| {
                order
                    .iter()
                    .position(|o| o.name == name(f))
                    .unwrap_or(usize::MAX)
            });
        } else {
            sort_index_names(fields, |f| array_index(name(f)));
        }
    }

    /// The fields of a structural type or class: name, type.
    pub(crate) fn fields_of(&mut self, ty: Ty) -> Option<Vec<(String, Ty)>> {
        if let Some(c) = self.class_index(ty) {
            if self.is_unresolved(c) && self.is_for_later(c) {
                return Some(Vec::new());
            }
            if self.classes[c].state == ResolveState::Fields {
                let mut fields = self.early_fields(c);
                fields.retain(|f| !f.0.starts_with('#') && f.0.own_method_of().is_none());
                return Some(fields);
            }
            // (A declaration's type: of the fields without one inferred now.)
            if !self.declared && self.classes[c].fields.iter().any(|f| f.ty == Ty::Error) {
                self.check_field_initializers();
            }
            return Some(
                self.classes[c]
                    .fields
                    .iter()
                    .filter(|f| !f.name.starts_with('#') && f.name.own_method_of().is_none())
                    .map(|f| (f.name.clone(), f.ty))
                    .collect(),
            );
        }
        let m = self.members_of(ty)?;
        let mut fields: Vec<(String, Ty)> =
            m.fields.iter().map(|(n, t, _)| (n.clone(), *t)).collect();
        if m.ctor.is_none() {
            for (n, _, ret) in &m.methods {
                if let Some(prop) = n.getter_of() {
                    if !fields.iter().any(|(f, _)| f == prop) {
                        fields.push((prop.to_string(), *ret));
                    }
                }
            }
        }
        self.in_source_order(ty, &mut fields, |f| &f.0);
        Some(fields)
    }

    /// `typeof globalThis` (of any type: what it has only the run knows),
    /// `typeof globalThis.x` and that of a property of the global object.
    fn typeof_global(&mut self, name: &ast::Ident) -> Option<Ty> {
        let property = match name.name.strip_prefix("globalThis.") {
            Some(x) => {
                let global = format!("{}{x}", ast::GLOBAL_REF);
                if self.module_get(&global).is_some() {
                    let name = ast::Ident {
                        name: global,
                        span: name.span,
                    };
                    return Some(self.resolve_type(&ast::TypeExpr::TypeOf(name)));
                }
                x
            }
            None if name.name == "globalThis" => return Some(Ty::Any),
            None => &name.name,
        };
        let ty = self.global_var(property)?;
        Some(self.resolve_type(&ty))
    }

    /// The names of the properties of a structural type or class, as `keyof`
    /// gives them: its fields, accessors and methods.
    pub(crate) fn property_names(&mut self, ty: Ty) -> Option<Vec<String>> {
        if let Some(c) = self.class_index(ty) {
            if self.is_unresolved(c) {
                return Some(self.early_names(c));
            }
        }
        let mut names: Vec<String> = self.fields_of(ty)?.into_iter().map(|f| f.0).collect();
        let methods: Vec<String> = match self.class_index(ty) {
            Some(c) => {
                let class = &self.classes[c];
                names.retain(|n| {
                    let field = class.field(n);
                    field.is_some_and(|(_, f)| f.access == ast::Access::Public)
                        && !n.is_compiler_field()
                });
                let public = class.methods.iter();
                let public = public.filter(|m| m.access == ast::Access::Public);
                let generic = class.generic_methods.iter();
                let generic = generic.filter(|g| !g.is_static).map(|g| g.name.clone());
                public.map(|m| m.name.clone()).chain(generic).collect()
            }
            None => {
                let m = self.members_of(ty)?;
                let generic = m.generic.iter().map(|g| g.0.clone());
                m.methods
                    .iter()
                    .map(|m| m.0.clone())
                    .chain(generic)
                    .collect()
            }
        };
        for m in methods {
            let name = m.accessor_of().unwrap_or(&m);
            // (Not those whose keys are symbols, nor the compiler's.)
            let hidden = name.contains('#') || name.starts_with("@@");
            if !hidden && !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
        }
        Some(names)
    }

    /// The type of property `name` of a structural type or class: a method's
    /// is a function type.
    pub(crate) fn property_of(&mut self, ty: Ty, name: &str, span: Span) -> Option<Ty> {
        let fields = self.fields_of(ty)?;
        if let Some((_, t)) = fields.into_iter().find(|f| f.0 == name) {
            return Some(t);
        }
        self.property_by_method(ty, name, span)
    }

    /// [`Self::property_of`], for one that is no field.
    fn property_by_method(&mut self, ty: Ty, name: &str, span: Span) -> Option<Ty> {
        let Some(c) = self.class_index(ty) else {
            let m = self.members_of(ty)?;
            let i = m.methods.iter().position(|m| m.0 == name)?;
            let s = m.signature(i);
            return Some(Self::value_type(s.params, s.ret, s.rest).0);
        };
        if let Some(get) = self.classes[c].getter(name).map(|m| m.func) {
            return Some(self.method_ret(get, span));
        }
        if let Some(set) = self.classes[c].setter(name).map(|m| m.func) {
            return self.funcs[set.0 as usize].params.first().copied();
        }
        let f = self.classes[c].method(name)?.func;
        let ret = self.method_ret(f, span);
        let (params, rest) = (self.value_params(f).0, self.func_shape(f).rest);
        Some(Self::value_type(params, ret, rest).0)
    }

    /// Whether `keys` is `keyof T`, or a part of it (`keyof T & string`), where
    /// `T` is `any`.
    fn is_key_of_any(&mut self, keys: &ast::TypeExpr) -> bool {
        match keys {
            ast::TypeExpr::KeyOf(of, _) => self.resolve_type(of) == Ty::Any,
            ast::TypeExpr::Intersection(parts, _) => parts.iter().any(|p| self.is_key_of_any(p)),
            _ => false,
        }
    }

    /// Whether `name` is a generic method of the objects of class type `ty`.
    fn has_generic_method(&self, ty: Ty, name: &str) -> bool {
        let class = self.class_index(ty).map(|c| &self.classes[c]);
        class.is_some_and(|c| {
            let mut methods = c.generic_methods.iter();
            methods.any(|m| !m.is_static && m.name == name)
        })
    }

    /// The properties of a structural type or class, with its accessors and
    /// methods.
    fn properties_of(&mut self, ty: Ty, span: Span) -> Option<Vec<(String, Ty)>> {
        let mut out = Vec::new();
        let names = self.property_names(ty)?;
        // (Those of a class may get their types from what is checked here.)
        let fields: Option<HashMap<String, Ty>> = match self.class_index(ty) {
            Some(_) => None,
            // (Of two of a name the first.)
            None => Some(self.fields_of(ty)?.into_iter().rev().collect()),
        };
        for n in names {
            let known = fields.as_ref().map(|f| f.get(&n).copied());
            let found = match known {
                Some(Some(t)) => Some(t),
                Some(None) => self.property_by_method(ty, &n, span),
                None => self.property_of(ty, &n, span),
            };
            let Some(t) = found else {
                continue;
            };
            self.note_method_property(ty, &n);
            out.push((n, t));
        }
        Some(out)
    }

    /// Notes that property `name` of an object type made of `ty`'s may be a
    /// method of its objects.
    fn note_method_property(&mut self, ty: Ty, name: &str) {
        let method = match self.class_index(ty) {
            // (A class whose members are not resolved yet too.)
            Some(c) if self.is_unresolved(c) => {
                let methods = &self.class_decl(c).methods;
                methods.iter().any(|m| !m.is_static && m.name.name == name)
            }
            Some(c) => self.classes[c].method(name).is_some(),
            None => (self.members_of(ty)).is_some_and(|m| m.methods.iter().any(|m| m.0 == name)),
        };
        if method {
            self.note_accessor(name);
        }
    }

    /// The literal keys named by a key type expression: `"a" | "b"`,
    /// `keyof T`, template literal types, `Exclude`/`Extract`, or conditionals.
    pub(crate) fn key_names(&mut self, te: &ast::TypeExpr) -> Option<Vec<String>> {
        if let ast::TypeExpr::KeyOf(inner, _) = te {
            let t = self.resolve_type(inner);
            return self.property_names(t);
        }
        if let ast::TypeExpr::Named(id) = te {
            if id.name == "never" {
                return Some(Vec::new());
            }
            if let Some((_, k)) = self.mapped_keys.iter().rev().find(|(p, _)| *p == id.name) {
                return Some(vec![k.clone()]);
            }
            // An alias of a literal union.
            if let Some(Binding::Alias(item)) = self.type_get(&id.name) {
                let module = self.module;
                if let ast::Item::TypeAlias {
                    ty, type_params, ..
                } = &module.items[item]
                {
                    if type_params.is_empty() {
                        return self.key_names(ty);
                    }
                }
            }
        }
        if let ast::TypeExpr::Union(parts, _) = te {
            let mut out = Vec::new();
            for p in parts {
                for k in self.key_names(p)? {
                    if !out.contains(&k) {
                        out.push(k);
                    }
                }
            }
            return Some(out);
        }
        // `string & K` (keys as strings): the keys of the other parts.
        if let ast::TypeExpr::Intersection(parts, _) = te {
            let mut out: Option<Vec<String>> = None;
            for p in parts {
                if matches!(p, ast::TypeExpr::Named(id) if id.name == "string") {
                    continue;
                }
                let keys = self.key_names(p)?;
                out = Some(match out {
                    None => keys,
                    Some(prev) => prev.into_iter().filter(|k| keys.contains(k)).collect(),
                });
            }
            return out;
        }
        if let ast::TypeExpr::TemplateLiteral { quasis, types, .. } = te {
            let mut acc = vec![quasis.first().cloned().unwrap_or_default()];
            for (i, t) in types.iter().enumerate() {
                let parts = self.key_names(t)?;
                let tail = quasis.get(i + 1).map(|s| s.as_str()).unwrap_or("");
                let mut next = Vec::with_capacity(acc.len() * parts.len());
                for prefix in &acc {
                    for part in &parts {
                        next.push(format!("{prefix}{part}{tail}"));
                    }
                }
                acc = next;
            }
            return Some(acc);
        }
        if let ast::TypeExpr::Conditional {
            check,
            extends,
            then,
            else_,
            ..
        } = te
        {
            let matched = if let (Some(c_keys), Some(e_keys)) =
                (self.key_names(check), self.key_names(extends))
            {
                !c_keys.is_empty() && c_keys.iter().all(|k| e_keys.contains(k))
            } else {
                let c = self.resolve_type(check);
                let e = self.resolve_type(extends);
                c != Ty::Error && e != Ty::Error && self.extends_ty(c, e)
            };
            return self.key_names(if matched { then } else { else_ });
        }
        if let ast::TypeExpr::Generic { name, args, .. } = te {
            if args.len() == 2 && matches!(name.name.as_str(), "Exclude" | "Extract") {
                if let (Some(left), Some(right)) =
                    (self.key_names(&args[0]), self.key_names(&args[1]))
                {
                    let keep = name.name == "Extract";
                    return Some(
                        left.into_iter()
                            .filter(|k| right.contains(k) == keep)
                            .collect(),
                    );
                }
            }
            if args.len() == 1
                && matches!(
                    name.name.as_str(),
                    "Uppercase" | "Lowercase" | "Capitalize" | "Uncapitalize"
                )
            {
                let inner = self.key_names(&args[0])?;
                return Some(
                    inner
                        .into_iter()
                        .map(|s| match name.name.as_str() {
                            "Uppercase" => s.to_uppercase(),
                            "Lowercase" => s.to_lowercase(),
                            "Capitalize" => {
                                let mut ch = s.chars();
                                match ch.next() {
                                    Some(c) => format!("{}{}", c.to_uppercase(), ch.as_str()),
                                    None => String::new(),
                                }
                            }
                            "Uncapitalize" => {
                                let mut ch = s.chars();
                                match ch.next() {
                                    Some(c) => format!("{}{}", c.to_lowercase(), ch.as_str()),
                                    None => String::new(),
                                }
                            }
                            _ => unreachable!(),
                        })
                        .collect(),
                );
            }
        }
        if let Some(values) = literal_values(te) {
            return values
                .into_iter()
                .map(|v| match v {
                    Const::Str(s) => Some(s),
                    Const::F64(n) => Some(number_text(n)),
                    _ => None,
                })
                .collect();
        }
        // Otherwise the literals of the type it stands for (`K[number]` with
        // `K` bound to `("label" | "hint")[]`).
        if !matches!(te, ast::TypeExpr::Index { .. } | ast::TypeExpr::Named(_)) {
            return None;
        }
        let (t, diags) = self.speculate(|c| c.resolve_type(te));
        if diags.has_errors() || t == Ty::Error {
            return None;
        }
        let mut out = Vec::new();
        for m in t.members() {
            let (_, values) = m.literals()?;
            for v in values {
                out.push(match v {
                    crate::hir::Lit::Str(s) => s.to_string(),
                    crate::hir::Lit::Num(bits) => number_text(f64::from_bits(bits)),
                    crate::hir::Lit::Bool(_) => return None,
                });
            }
        }
        Some(out)
    }

    /// The instance of generic function `f` for its type parameters'
    /// constraints (or `any`: a call gives what it was given), for
    /// `typeof f`.
    pub(crate) fn typeof_generic_instance(&mut self, f: FuncId, span: Span) -> Option<FuncId> {
        let crate::types::FuncSource::Function(item) = self.funcs[f.0 as usize].source else {
            return None;
        };
        let module = self.module;
        let ast::Item::Function(decl) = &module.items[item] else {
            return None;
        };
        let ns = self.item_ns(item);
        let mut env: Vec<(String, Ty)> = Vec::new();
        for p in &decl.type_params {
            let t = match &p.constraint {
                Some(c) => {
                    let e = env.clone();
                    self.with_ns(ns.clone(), |this| {
                        this.with_type_env(&e, |this| this.resolve_type(c))
                    })
                }
                None => Ty::Any,
            };
            env.push((p.name.name.clone(), t));
        }
        let tys = env.into_iter().map(|(_, t)| t).collect();
        let inst = self.instantiate_fn(f, tys, span)?;
        if self.funcs[inst.0 as usize].ret.is_none() {
            self.ensure_checked(inst, Some(span));
        }
        Some(inst)
    }

    /// `typeof a.b` where `a.b` is not a declaration: the type of property
    /// `b` of the value `a`, or of the default export of module namespace
    /// `a` (an `export =` value, as `typeof import("path").basename`).
    /// The type of static member `name` of `class`, or of its `prototype`.
    fn static_member_type(&mut self, class: usize, name: &str) -> Option<Ty> {
        if name == "prototype" {
            return Some(self.classes[class].ty);
        }
        if let Some(object) = self.statics_holder(class) {
            let object = self.classes[object].ty;
            return self.value_member_type(object, name);
        }
        self.resolve_class(class);
        let statics = &self.classes[class].statics;
        let (func, is_getter) = match statics.get(name).copied() {
            Some(StaticMember::Field { global, .. }) => {
                let known = self.globals[global.0 as usize].ty;
                return Some(known.unwrap_or_else(|| self.static_field_ty(class, name, global)));
            }
            Some(StaticMember::Method { func, .. }) => (func, false),
            None => match statics.get(&getter(name)).copied()? {
                StaticMember::Method { func, .. } => (func, true),
                StaticMember::Field { .. } => return None,
            },
        };
        let s = self.func_signature(func);
        match is_getter {
            true => Some(s.ret),
            false => Some(Self::value_type(s.params, s.ret, s.rest).0),
        }
    }

    fn typeof_property(&mut self, name: &str, missing: bool) -> Option<Ty> {
        let (head, member) = name.rsplit_once('.')?;
        let value_ty = |this: &mut Self, b: Option<Binding>| match b {
            Some(Binding::Global { id, .. }) => this.globals[id.0 as usize]
                .ty
                .or_else(|| this.global_type_on_demand(id, false)),
            _ => None,
        };
        // (`typeof C.s`, `typeof C.prototype`.)
        if let Some(Binding::Class(c)) = self.module_get(head) {
            return self.static_member_type(c, member);
        }
        // (A local's property, `typeof slice.content`, or a property's,
        // `typeof a.b.c`, as well.)
        let mut obj = self.typeof_locals.get(head).copied();
        if obj.is_none() {
            obj = value_ty(self, self.module_get(head));
        }
        if obj.is_none() && missing {
            obj = value_ty(self, self.module_get(&format!("{head}.default")));
        }
        if obj.is_none() && head.contains('.') {
            obj = self.typeof_property(head, missing);
        }
        self.typeof_member(obj?, member)
    }

    /// The type of property or method `member` of a value of type `obj`.
    fn typeof_member(&mut self, obj: Ty, member: &str) -> Option<Ty> {
        // (Of one of several types: of each of them.)
        if obj.is_union() {
            let each: Option<Vec<Ty>> = (obj.members().into_iter())
                .map(|m| self.typeof_member(m, member))
                .collect();
            return each.map(Ty::union);
        }
        if self.class_index(obj).is_some() {
            return self.property_of(obj, member, Span::default());
        }
        // (An object type not yet declared as an interface: its fields.)
        if let Some(t) = self
            .fields_of(obj)
            .and_then(|fs| fs.into_iter().find(|f| f.0 == member))
            .map(|f| f.1)
        {
            return Some(t);
        }
        let m = self.members_of(obj)?;
        if let Some(f) = m.fields.iter().find(|f| f.0 == member) {
            return Some(f.1);
        }
        let (_, ps, r) = m.methods.iter().find(|x| x.0 == member)?;
        Some(Ty::func_rest(
            ps.clone(),
            *r,
            m.rest_methods.contains(member),
        ))
    }

    /// The type that property or method `name` of a value of type `obj` has
    /// as a value itself.
    fn value_member_type(&mut self, obj: Ty, name: &str) -> Option<Ty> {
        const VALUE: &str = "#value";
        self.type_in_module(|this, ctx| {
            let id = ctx.add_local(VALUE, obj);
            let binding = Binding::Local { id, mutable: false };
            let scope = ctx.scopes.last_mut().expect("scope");
            scope.insert(VALUE.to_string(), binding);
            let span = Span::default();
            let ident = |name: &str| ast::Ident {
                name: name.into(),
                span,
            };
            let object = ast::Expr {
                kind: ast::ExprKind::Ident(ident(VALUE)),
                span,
            };
            let kind = ast::ExprKind::Member {
                object: Box::new(object),
                property: ident(name),
                optional: false,
            };
            this.check_expr(ctx, &ast::Expr { kind, span }, None).ty
        })
    }

    /// The type that `of` finds in a function of the module's own (`None`
    /// when it has errors).
    pub(crate) fn type_in_module(
        &mut self,
        of: impl FnOnce(&mut Self, &mut FnCtx) -> Ty,
    ) -> Option<Ty> {
        let before = self.diags.len();
        let mut ctx = FnCtx::new(RetMode::Known(Ty::Void), false, self.globals.len());
        let mut ty = Ty::Error;
        self.probe(&mut ctx, None, |this, ctx| ty = of(this, ctx));
        let failed = self.has_errors_since(before);
        self.diags.truncate(before);
        (ty != Ty::Error && !failed).then_some(ty)
    }

    /// Resolves the type forms added in M7.7.
    pub(crate) fn resolve_type_op(&mut self, t: &ast::TypeExpr) -> Ty {
        match t {
            ast::TypeExpr::Literal(l, _) => Ty::lit(match l {
                ast::LitType::Str(s) => Lit::Str(s.clone()),
                ast::LitType::Num(n) => Lit::num(*n),
                ast::LitType::Bool(b) => Lit::Bool(*b),
            }),
            ast::TypeExpr::Tuple(elems, _) => {
                let mut fixed: Vec<Ty> = Vec::new();
                // (From which element on they may be missing.)
                let mut required = None;
                let mut rest_elems: Vec<Ty> = Vec::new();
                for el in elems {
                    match el {
                        ast::TupleElem::Required(e) => {
                            let ty = self.resolve_type(e);
                            if ty == Ty::Error {
                                return Ty::Error;
                            }
                            fixed.push(ty);
                        }
                        ast::TupleElem::Optional(e) => {
                            let ty = self.resolve_type(e);
                            if ty == Ty::Error {
                                return Ty::Error;
                            }
                            required.get_or_insert(fixed.len());
                            fixed.push(Ty::union([ty, Ty::Undefined]));
                        }
                        ast::TupleElem::Rest(e) => {
                            let ty = self.resolve_type(e);
                            if ty == Ty::Error {
                                return Ty::Error;
                            }
                            if let Some(inner) = tuple_elems(ty) {
                                if let Some(n) = ty.tuple_required().filter(|n| *n < inner.len()) {
                                    required.get_or_insert(fixed.len() + n);
                                }
                                fixed.extend(inner);
                            } else if let Some(arr_elem) = ty.elem() {
                                rest_elems.push(arr_elem);
                            } else {
                                self.error(
                                    codes::TYPE_MISMATCH,
                                    format!(
                                        "a rest element type must be an array or tuple type, found `{ty}`"
                                    ),
                                    e.span(),
                                );
                                return Ty::Error;
                            }
                        }
                    }
                }
                if !rest_elems.is_empty() {
                    // (Those before a rest element; what follows one may be
                    // at any index.)
                    let rest = |e: &ast::TupleElem| matches!(e, ast::TupleElem::Rest(_));
                    let leading = elems.iter().take_while(|e| !rest(e)).count();
                    let known = required.unwrap_or(leading).min(leading);
                    let fixed_types = fixed[..known].to_vec();
                    // (What may be after those: less than the array's own
                    // type, where that tells more.)
                    let after = (fixed[known..].iter().copied().chain(rest_elems))
                        .reduce(common_type)
                        .unwrap_or(Ty::Error);
                    let common = (fixed[..known].iter().copied().chain([after]))
                        .reduce(common_type)
                        .unwrap_or(Ty::Error);
                    let array = Ty::array(common);
                    self.variadic_tuples.insert(array);
                    if common == Ty::Error || fixed_types.iter().all(|t| *t == common) {
                        return array;
                    }
                    let fields = fixed_types.into_iter().enumerate();
                    let mut fields: Vec<_> = fields.map(|(i, t)| (i.to_string(), t)).collect();
                    if after != common {
                        fields.push((hir::REST.to_string(), after));
                    }
                    let ty = Ty::ext(array, fields);
                    self.variadic_tuples.insert(ty);
                    return ty;
                }
                match required {
                    Some(n) => Ty::optional_tuple(fixed, n),
                    None => tuple_type(fixed),
                }
            }
            ast::TypeExpr::KeyOf(inner, _) => {
                let t = self.resolve_type(inner);
                if t == Ty::AnyObject || self.is_empty_object(t) {
                    return Ty::Never;
                }
                // The property names of an object type or interface of
                // properties (as in TypeScript); `string` otherwise.
                let props_only = (t.is_structural() || self.class_index(t).is_some())
                    && self.index_type(t).is_none()
                    && self.ctor_sig_of(t).is_none();
                // (Of a union of object types: the properties all of them
                // have.)
                let of_objects = t.is_union()
                    && t.flat().members().into_iter().all(|m| {
                        (m.is_structural() || self.class_index(m).is_some())
                            && m.elem().is_none()
                            && !m.is_tuple()
                            && self.index_type(m).is_none()
                            && self.ctor_sig_of(m).is_none()
                    });
                if of_objects {
                    let names = self.key_literals(t);
                    return match names.is_empty() {
                        true => Ty::Never,
                        false => Ty::literal(Ty::Str, names.into_iter().map(Lit::Str).collect()),
                    };
                }
                match self.property_names(t) {
                    Some(names) if props_only && !names.is_empty() => {
                        Ty::literal(Ty::Str, names.into_iter().map(Lit::Str).collect())
                    }
                    _ => Ty::Str,
                }
            }
            ast::TypeExpr::TypeOf(name) if self.typeof_locals.contains_key(&name.name) => {
                self.typeof_locals[&name.name]
            }
            ast::TypeExpr::TypeOf(name) => match self.module_get(&name.name).or_else(|| {
                // (An imported function or variable named before the
                // imports of values are linked: linked now.)
                self.link_modules(false);
                self.module_get(&name.name)
            }) {
                Some(Binding::Global { id, .. }) => match self.globals[id.0 as usize]
                    .ty
                    .or_else(|| self.global_type_on_demand(id, false))
                {
                    Some(t) => t,
                    None => {
                        self.error(
                            codes::NEEDS_RETURN_TYPE,
                            format!(
                                "the type of `{}` is not known yet; add a type annotation",
                                name.name
                            ),
                            name.span,
                        );
                        Ty::Error
                    }
                },
                Some(Binding::Func(f)) => {
                    // A generic function: its instance for its type
                    // parameters' constraints (or `any`).
                    let f = if self.funcs[f.0 as usize].type_params.is_empty() {
                        f
                    } else {
                        self.typeof_generic_instance(f, name.span).unwrap_or(f)
                    };
                    // (Its result inferred first when not declared.)
                    if self.funcs[f.0 as usize].ret.is_none()
                        && self.funcs[f.0 as usize].type_params.is_empty()
                    {
                        // (While declaring signatures: later, see
                        // `late_sigs`.)
                        if let Some(waits) = &mut self.typeof_waits {
                            waits.push(f);
                            return Ty::Error;
                        }
                        self.ensure_checked(f, Some(name.span));
                    }
                    // (A rest parameter kept, as for the function's value.)
                    let rest = self.func_shape(f).rest;
                    let (params, _) = self.value_params(f);
                    let info = &self.funcs[f.0 as usize];
                    match info.ret {
                        Some(r) if info.type_params.is_empty() => Ty::func_rest(params, r, rest),
                        _ => {
                            self.error(
                                codes::NEEDS_RETURN_TYPE,
                                format!("`typeof {}` needs a non-generic function with a declared return type", name.name),
                                name.span,
                            );
                            Ty::Error
                        }
                    }
                }
                Some(Binding::Class(c)) => self.class_typeof(c, name.span),
                Some(Binding::Enum(e)) => self.enum_object_type(e, name.span),
                // (Of its functions, once their signatures are declared.)
                Some(Binding::Namespace(_)) if self.typeof_waits.is_some() => {
                    self.typeof_later = true;
                    Ty::Error
                }
                Some(b @ Binding::Namespace(_)) => self.namespace_type(b, name),
                other => {
                    if let Some(t) = other.is_none().then(|| self.typeof_global(name)).flatten() {
                        return t;
                    }
                    if let Some(t) = self.typeof_property(&name.name, other.is_none()) {
                        return t;
                    }
                    // (A function declared after the one whose signature is
                    // being declared, maybe of another module: resolved once
                    // all are, see `late_sigs`.)
                    if other.is_none() && self.typeof_waits.is_some() {
                        self.typeof_later = true;
                        return Ty::Error;
                    }
                    self.error(
                        codes::NOT_IMPLEMENTED,
                        format!(
                            "`typeof {}` is only supported for variables, functions and classes",
                            name.name
                        ),
                        name.span,
                    );
                    Ty::Error
                }
            },
            ast::TypeExpr::TypeOfGeneric { name, args, span } => {
                let tys: Vec<Ty> = args.iter().map(|a| self.resolve_type(a)).collect();
                match self.module_get(&name.name) {
                    Some(Binding::Class(c)) if !self.classes[c].type_params.is_empty() => {
                        match self.instantiate_class(c, tys, *span) {
                            Some(inst) => self.class_typeof(inst, *span),
                            None => Ty::Error,
                        }
                    }
                    Some(Binding::Func(f)) if !self.funcs[f.0 as usize].type_params.is_empty() => {
                        match self.instantiate_fn(f, tys, *span) {
                            Some(inst) => {
                                if self.funcs[inst.0 as usize].ret.is_none() {
                                    self.ensure_checked(inst, Some(*span));
                                }
                                let info = &self.funcs[inst.0 as usize];
                                let ret = info.ret.unwrap_or(Ty::Error);
                                let params = info.params.clone();
                                Ty::func_rest(params, ret, self.func_shape(inst).rest)
                            }
                            None => Ty::Error,
                        }
                    }
                    _ => {
                        self.error(
                            codes::TYPE_MISMATCH,
                            format!(
                                "`typeof {}<...>` requires a generic class or function",
                                name.name
                            ),
                            *span,
                        );
                        Ty::Error
                    }
                }
            }
            ast::TypeExpr::Index {
                object,
                index,
                span,
            } => {
                let obj = self.resolve_type(object);
                if obj == Ty::Error {
                    return Ty::Error;
                }
                self.resolve_index_type(obj, index, *span)
            }
            ast::TypeExpr::Conditional {
                check,
                extends,
                then,
                else_,
                ..
            } => {
                let c = self.resolve_type(check);
                // Distributes over unions when the checked type is a type
                // parameter.
                let param = match &**check {
                    ast::TypeExpr::Named(id) if self.type_param(&id.name).is_some() => {
                        Some(id.name.clone())
                    }
                    _ => None,
                };
                if let (Some(p), TyKind::Union(members)) = (&param, c.kind()) {
                    let mut out = Vec::new();
                    for &m in members {
                        let env = vec![(p.clone(), m)];
                        let r = self.with_type_env(&env, |this| {
                            this.eval_conditional_branch(m, extends, then, else_)
                        });
                        if r != Ty::Never {
                            out.push(r);
                        }
                    }
                    return if out.is_empty() {
                        Ty::Never
                    } else {
                        Ty::union(out)
                    };
                }
                if c == Ty::Error {
                    return Ty::Error;
                }
                self.eval_conditional_branch(c, extends, then, else_)
            }
            ast::TypeExpr::TemplateLiteral { types, .. } => {
                for ty in types {
                    let t = self.resolve_type(ty);
                    if t == Ty::Error {
                        return Ty::Error;
                    }
                }
                Ty::Str
            }
            ast::TypeExpr::Mapped {
                param,
                keys,
                as_name,
                value,
                optional,
                span,
            } => {
                // Homomorphic over an array (`{ [P in keyof T]: F<T[P]> }` with
                // `T = U[]`): an array of `F<U>`, as in TypeScript (`[]`
                // stays `[]`).
                // (Over a tuple: a tuple.)
                let mut source = None;
                if let (ast::TypeExpr::KeyOf(inner, _), None) = (&**keys, as_name) {
                    let t = self.resolve_type(inner);
                    source = Some(t);
                    if t == Ty::array(Ty::Never) || t == Ty::Error {
                        return t;
                    }
                    if t.elem().is_some() {
                        let env = vec![(param.name.clone(), Ty::F64)];
                        let v = self.with_type_env(&env, |this| this.resolve_type(value));
                        if v == Ty::Error {
                            return Ty::Error;
                        }
                        let v = match optional {
                            Some(true) => Ty::union([v, Ty::Undefined]),
                            Some(false) => v.non_null(),
                            _ => v,
                        };
                        return Ty::array(v);
                    }
                }
                let Some(names) = self.key_names(keys) else {
                    // (`[K in string]`, `[K in `on${string}`]`: an index
                    // signature.)
                    let k = self.resolve_type(keys);
                    // (An `any` has any key, and so any name made of one.)
                    let of_any = self.is_key_of_any(keys);
                    let named = |m: &Ty| {
                        *m == Ty::Str
                            || m.is_numeric()
                            || m.literals().is_some()
                            || self.is_symbol(*m)
                    };
                    if (as_name.is_none() || of_any) && k.members().iter().all(named) {
                        let env = vec![(param.name.clone(), k)];
                        let resolve =
                            |c: &mut Self| c.with_type_env(&env, |c| c.resolve_type(value));
                        let v = match of_any {
                            true => self.speculate(resolve).0,
                            false => resolve(self),
                        };
                        return match v {
                            // (A recursive one, as `DeepPartial<any>`.)
                            Ty::Error if of_any => Ty::Any,
                            Ty::Error => v,
                            _ if *optional == Some(false) => Ty::dict(v.non_null()),
                            _ if *optional == Some(true) => Ty::dict(Ty::union([v, Ty::Undefined])),
                            _ => Ty::dict(v),
                        };
                    }
                    if k == Ty::Error {
                        return k;
                    }
                    self.error(
                        codes::NOT_IMPLEMENTED,
                        "the keys of a mapped type must be `keyof T` or string literals",
                        *span,
                    );
                    return Ty::Error;
                };
                let mut fields = Vec::new();
                for n in names {
                    self.mapped_keys.push((param.name.clone(), n.clone()));
                    let key = Ty::lit(crate::hir::Lit::Str(n.as_str().into()));
                    let env = vec![(param.name.clone(), key)];
                    let target_keys = if let Some(remap) = as_name {
                        let res = self.with_type_env(&env, |this| this.key_names(remap));
                        match res {
                            Some(ks) => ks,
                            None => {
                                self.mapped_keys.pop();
                                self.error(
                                    codes::NOT_IMPLEMENTED,
                                    "remapped key in mapped type must evaluate to literal string key(s) or `never`",
                                    remap.span(),
                                );
                                return Ty::Error;
                            }
                        }
                    } else {
                        vec![n.clone()]
                    };
                    if target_keys.is_empty() {
                        self.mapped_keys.pop();
                        continue;
                    }
                    let t = self.with_type_env(&env, |this| this.resolve_type(value));
                    self.mapped_keys.pop();
                    let t = match optional {
                        Some(true) if t != Ty::Error => Ty::union([t, Ty::Undefined]),
                        Some(false) => t.non_null(),
                        _ => t,
                    };
                    for k in target_keys {
                        fields.push((k, t));
                    }
                }
                // (Of an index signature too.)
                let index = match (source, as_name) {
                    (Some(t), None) => self.index_type(t),
                    _ => None,
                };
                if index.is_some() {
                    let env = vec![(param.name.clone(), Ty::Str)];
                    let v = self.with_type_env(&env, |this| this.resolve_type(value));
                    return match v {
                        Ty::Error => v,
                        _ if *optional == Some(false) => self.indexed_object(fields, v.non_null()),
                        _ => self.indexed_object(fields, v),
                    };
                }
                match source {
                    Some(t) => t.object_like(fields),
                    None => Ty::object(fields),
                }
            }
            _ => unreachable!("not a type operator"),
        }
    }

    /// Resolves `obj[index]`, distributing over union object types and
    /// supporting numeric indices on arrays/tuples/strings and string keys on
    /// dictionaries/objects.
    fn resolve_index_type(&mut self, obj: Ty, index: &ast::TypeExpr, span: Span) -> Ty {
        // `O[keyof O]` of a union of object types: the types of all of
        // their properties (what `Object.values` gives, as TypeScript's
        // `{ [k: string]: T }` overload infers), not only of the common
        // ones.
        if let (TyKind::Union(members), ast::TypeExpr::KeyOf(of, _)) = (obj.kind(), index) {
            if self.resolve_type(of) == obj {
                let mut out = Vec::new();
                for m in members {
                    match self.fields_of(*m) {
                        Some(fs) if m.elem().is_none() && m.dict_value().is_none() => {
                            out.extend(fs.into_iter().map(|f| f.1))
                        }
                        _ => {
                            out.clear();
                            break;
                        }
                    }
                }
                if !out.is_empty() {
                    return Ty::union(out);
                }
            }
        }
        if let TyKind::Union(members) = obj.kind() {
            let mut out = Vec::new();
            for m in members {
                let t = self.resolve_index_type(*m, index, span);
                if t == Ty::Error {
                    return Ty::Error;
                }
                if t != Ty::Never {
                    out.push(t);
                }
            }
            return if out.is_empty() {
                Ty::Never
            } else {
                Ty::union(out)
            };
        }
        // `any[K]` is `any` (as TypeScript).
        if obj == Ty::Any {
            return Ty::Any;
        }
        if let Some(elems) = tuple_elems(obj) {
            if let Some(names) = self.key_names(index) {
                let mut tys = Vec::new();
                for n in names {
                    match n.parse::<usize>().ok().and_then(|i| elems.get(i).copied()) {
                        Some(t) => tys.push(t),
                        None => {
                            self.error(
                                codes::NO_PROPERTY,
                                format!("type `{obj}` has no property `{n}`"),
                                span,
                            );
                            return Ty::Error;
                        }
                    }
                }
                return if tys.is_empty() {
                    Ty::Never
                } else {
                    Ty::union(tys)
                };
            }
            let idx = self.resolve_type(index);
            if idx.is_numeric() {
                return if elems.is_empty() {
                    Ty::Never
                } else {
                    Ty::union(elems)
                };
            }
        }
        if let Some(e) = obj.elem() {
            let idx = self.resolve_type(index);
            if idx.is_numeric() {
                return e;
            }
        }
        if obj == Ty::Str {
            let idx = self.resolve_type(index);
            if idx.is_numeric() {
                return Ty::Str;
            }
        }
        if let Some(v) = obj.dict_value() {
            if self.key_names(index).is_some() || self.resolve_type(index) == Ty::Str {
                return v;
            }
        }
        // (By a string or number, or `keyof` of a type with an index
        // signature: any of its properties.)
        if self.index_type(obj).is_some() {
            let of_keys = matches!(index, ast::TypeExpr::KeyOf(..));
            let key = self.resolve_type(index);
            if of_keys || key == Ty::Str || key == Ty::F64 {
                return self.index_value(obj);
            }
        }
        // (Also a type parameter bound to string literals: `Tokens[K]`.)
        let names = self.key_names(index).or_else(|| {
            let idx = self.resolve_type(index);
            let mut out = Vec::new();
            for m in idx.members() {
                match m.literals() {
                    Some((base, ls)) if base == Ty::Str => {
                        for l in ls {
                            match l {
                                Lit::Str(s) => out.push(s),
                                _ => return None,
                            }
                        }
                    }
                    _ => return None,
                }
            }
            (!out.is_empty()).then_some(out)
        });
        if let Some(names) = names {
            // (In a mapped type: of a property of that type.)
            if !self.mapped_keys.is_empty() {
                for n in &names {
                    self.note_method_property(obj, n);
                }
            }
            if let Some(c) = self.class_index(obj) {
                if self.is_unresolved(c) {
                    return self.early_index_type(c, &names, span);
                }
            }
            let Some(fields) = self.fields_of(obj) else {
                // (`string["length"]`, `T[]["push"]`: of a built-in value.)
                let members: Option<Vec<Ty>> = names
                    .iter()
                    .map(|n| self.value_member_type(obj, n))
                    .collect();
                if let Some(members) = members {
                    return Ty::union(members);
                }
                self.error(
                    codes::TYPE_MISMATCH,
                    format!("`{obj}` has no properties"),
                    span,
                );
                return Ty::Error;
            };
            let mut tys = Vec::new();
            let index = self.index_type(obj);
            for n in names {
                let field = fields.iter().find(|f| f.0 == n).map(|f| f.1);
                let field = field.or_else(|| self.property_of(obj, &n, span));
                let field = field.or(index).or_else(|| self.value_member_type(obj, &n));
                match field.or(index) {
                    Some(t) => tys.push(t),
                    // (No type says what a generic one is.)
                    None if self.has_generic_method(obj, &n) => tys.push(Ty::Any),
                    None => {
                        if let Some(t) = self.early_property(obj, &n) {
                            tys.push(t);
                            continue;
                        }
                        self.error(
                            codes::NO_PROPERTY,
                            format!("type `{obj}` has no property `{n}`"),
                            span,
                        );
                        return Ty::Error;
                    }
                }
            }
            return if tys.is_empty() {
                Ty::Never
            } else {
                Ty::union(tys)
            };
        }
        let idx = self.resolve_type(index);
        // (A value read by a key of any type.)
        if idx == Ty::Any {
            return Ty::Any;
        }
        self.error(
            codes::NOT_IMPLEMENTED,
            format!("indexing type `{obj}` with `{idx}` is not supported"),
            span,
        );
        Ty::Error
    }

    /// `a extends b` in a conditional type.
    pub(crate) fn extends_ty(&mut self, a: Ty, b: Ty) -> bool {
        if a == b || b == Ty::Unknown || a == Ty::Never || a == Ty::Error {
            return true;
        }
        if b == Ty::AnyObject {
            return self.is_non_primitive(a);
        }
        if b == Ty::AnyFunction {
            return self.is_function(a);
        }
        if let TyKind::Union(members) = a.kind() {
            return members.iter().all(|m| self.extends_ty(*m, b));
        }
        if let TyKind::Union(members) = b.kind() {
            if members.contains(&a) {
                return true;
            }
            return members.iter().any(|m| self.extends_ty(a, *m));
        }
        if let (Some(x), Some(y)) = (self.class_index(a), self.class_index(b)) {
            return self.is_subclass(x, y) || self.is_instance_view(a, b);
        }
        // A literal extends its base type, and a union of literals that has
        // it (one type, `"a" | "b"`).
        if a.lit_within(b) {
            return true;
        }
        // Arrays and tuples by their elements (`number[] extends readonly
        // unknown[]`).
        if let Some(be) = b.elem() {
            if let Some(ae) = a.elem() {
                return self.extends_ty(ae, be);
            }
            if let Some(ts) = tuple_elems(a) {
                return ts.into_iter().all(|t| self.extends_ty(t, be));
            }
        }
        if let (Some(av), Some(bv)) = (a.dict_value(), b.dict_value()) {
            return bv == Ty::Any || self.extends_ty(av, bv);
        }
        // Iteration protocols (`Iterable<T>`, `AsyncIterable<T>`): anything
        // iterable whose elements extend `T`.
        if let Some((p, be)) = self.protocol_elem(b, Span::default()) {
            if let Some(ae) = self.protocol_value_elem(a, p, Span::default()) {
                return self.extends_ty(ae, be);
            }
        }
        if b.is_structural() {
            if let Some(c) = self.resolved_class_index(a) {
                let m = self.members_of(b).unwrap_or_default();
                return self.class_mismatch(c, &m).is_none();
            }
            return matches!(self.structural_mismatch(a, b), Some(None));
        }
        self.function_extends(a, b)
    }

    /// Evaluates one branch of `checked extends extends_te ? then : else_`,
    /// binding any `infer U` variables inside `extends_te`.
    fn eval_conditional_branch(
        &mut self,
        checked: Ty,
        extends: &ast::TypeExpr,
        then: &ast::TypeExpr,
        else_: &ast::TypeExpr,
    ) -> Ty {
        let mut infer_decls: Vec<(String, Option<ast::TypeExpr>)> = Vec::new();
        collect_infer_vars(extends, &mut infer_decls);
        if infer_decls.is_empty() {
            let e = self.resolve_type(extends);
            if e == Ty::Error {
                return Ty::Error;
            }
            // As in tsc: everything extends `any` and `unknown`; `any`
            // checked against anything else takes both branches.
            if e == Ty::Any || e == Ty::Unknown {
                return self.resolve_type(then);
            }
            if checked == Ty::Any {
                let t = self.resolve_type(then);
                let f = self.resolve_type(else_);
                if t == Ty::Error || f == Ty::Error {
                    return Ty::Error;
                }
                return Ty::union([t, f]);
            }
            return if self.extends_ty(checked, e) {
                self.resolve_type(then)
            } else {
                self.resolve_type(else_)
            };
        }
        let mut bindings: HashMap<String, Ty> = HashMap::default();
        let matched = self.match_infer(extends, checked, &mut bindings);
        if matched && infer_decls.iter().all(|(n, _)| bindings.contains_key(n)) {
            let env: Vec<(String, Ty)> = infer_decls
                .iter()
                .map(|(n, _)| (n.clone(), bindings[n]))
                .collect();
            let constraints_ok = self.with_type_env(&env, |this| {
                for (name, constraint) in &infer_decls {
                    if let Some(c) = constraint {
                        let bound = this.resolve_type(c);
                        if !this.extends_ty(bindings[name], bound) {
                            return false;
                        }
                    }
                }
                true
            });
            if constraints_ok {
                return self.with_type_env(&env, |this| this.resolve_type(then));
            }
        }
        self.resolve_type(else_)
    }

    /// `T` of the `ArrayLike<T>` that `ty` is: the type of its elements, or
    /// of its properties named by an index.
    pub(crate) fn array_like_elem(&mut self, ty: Ty) -> Option<Ty> {
        if let Some(elem) = ty.elem() {
            return Some(elem);
        }
        if ty.lit_within(Ty::Str) || ty == Ty::Str {
            return Some(Ty::Str);
        }
        if let Some(elems) = tuple_elems(ty) {
            return Some(Ty::union(elems));
        }
        let class = self.class_index(ty).and_then(|c| self.classes[c].index);
        if class.is_some() {
            return class;
        }
        let members = self.members_of(ty)?;
        members.property("length")?;
        if members.index.is_some() {
            return members.index;
        }
        let is_index = |name: &str| crate::diagnostics::names::array_index(name).is_some();
        let named = members.fields.iter().filter(|f| is_index(&f.0));
        let types: Vec<Ty> = named.map(|f| f.1).collect();
        (!types.is_empty()).then(|| Ty::union(types))
    }

    /// Matches the template literal type of `quasis` around `types` against
    /// `text`: each type takes what is before the next quasi (one character
    /// before an empty one), the last the rest.
    fn match_template(
        &mut self,
        quasis: &[String],
        types: &[ast::TypeExpr],
        text: &str,
        bindings: &mut crate::diagnostics::map::HashMap<String, Ty>,
    ) -> bool {
        // (A type that is one string, `${D}`: part of the quasis.)
        let mut parts = vec![quasis.first().cloned().unwrap_or_default()];
        let mut holes: Vec<(&ast::TypeExpr, Option<Ty>)> = Vec::new();
        for (i, te) in types.iter().enumerate() {
            let quasi = quasis.get(i + 1).cloned().unwrap_or_default();
            let ty = match te {
                ast::TypeExpr::Infer { constraint, .. } => {
                    constraint.as_ref().map(|c| self.resolve_type(c))
                }
                _ => {
                    let ty = self.resolve_type(te);
                    if let Some((_, [Lit::Str(s)])) =
                        ty.literals().as_ref().map(|l| (l.0, &l.1[..]))
                    {
                        let last = parts.last_mut().expect("a part");
                        last.push_str(s);
                        last.push_str(&quasi);
                        continue;
                    }
                    Some(ty)
                }
            };
            holes.push((te, ty));
            parts.push(quasi);
        }
        let Some(mut rest) = text.strip_prefix(parts[0].as_str()) else {
            return false;
        };
        let count = holes.len();
        for (i, (te, bound)) in holes.into_iter().enumerate() {
            let next = &parts[i + 1];
            let end = if i + 1 == count {
                match rest.strip_suffix(next.as_str()) {
                    Some(taken) => taken.len(),
                    None => return false,
                }
            } else if next.is_empty() {
                match rest.chars().next() {
                    Some(c) => c.len_utf8(),
                    None => return false,
                }
            } else {
                match rest.find(next.as_str()) {
                    Some(at) => at,
                    None => return false,
                }
            };
            let taken = &rest[..end];
            rest = &rest[end + next.len()..];
            // (`${infer N extends number}`: the number written.)
            let number = || {
                let n: f64 = taken.parse().ok()?;
                (number_text(n) == taken).then(|| Ty::lit(Lit::num(n)))
            };
            let found = match bound {
                Some(t) if t.is_numeric() => number(),
                Some(Ty::Bool) => match taken {
                    "true" | "false" => Some(Ty::lit(Lit::Bool(taken == "true"))),
                    _ => None,
                },
                _ => Some(Ty::lit(Lit::Str(taken.to_string()))),
            };
            let Some(found) = found else {
                return false;
            };
            if matches!(te, ast::TypeExpr::Infer { .. }) {
                self.match_infer(te, found, bindings);
            } else if bound.is_some_and(|b| !self.extends_ty(found, b)) {
                return false;
            }
        }
        true
    }

    /// Structurally matches `pattern` (containing `TypeExpr::Infer`) against
    /// concrete type `ty`, populating `bindings`.
    fn match_infer(
        &mut self,
        pattern: &ast::TypeExpr,
        ty: Ty,
        bindings: &mut crate::diagnostics::map::HashMap<String, Ty>,
    ) -> bool {
        match pattern {
            ast::TypeExpr::Infer { name, .. } => {
                match bindings.get(&name.name).copied() {
                    Some(prev) => {
                        if prev != ty {
                            bindings.insert(name.name.clone(), Ty::union([prev, ty]));
                        }
                    }
                    None => {
                        bindings.insert(name.name.clone(), ty);
                    }
                }
                true
            }
            ast::TypeExpr::TemplateLiteral { quasis, types, .. } => {
                let Some((_, lits)) = ty.literals() else {
                    return false;
                };
                let [Lit::Str(text)] = &lits[..] else {
                    return false;
                };
                self.match_template(quasis, types, text, bindings)
            }
            ast::TypeExpr::Array(el, _) | ast::TypeExpr::ReadonlyArray(el, _) => {
                // (A tuple is one of the union of its elements; a `readonly`
                // array no `(infer U)[]`.)
                let fixed = ty.is_readonly_array() && matches!(pattern, ast::TypeExpr::Array(..));
                let elem = (ty.elem()).or_else(|| Some(Ty::union(tuple_elems(ty)?)));
                match elem.filter(|_| !fixed) {
                    Some(elem) => self.match_infer(el, elem, bindings),
                    None => false,
                }
            }
            ast::TypeExpr::Tuple(elems, _) => {
                let Some(ts) = tuple_elems(ty) else {
                    return false;
                };
                // Support `[infer Head, ...infer Tail]` and `[...infer Init,
                // infer Last]`.
                let rest_pos = elems
                    .iter()
                    .position(|e| matches!(e, ast::TupleElem::Rest(_)));
                match rest_pos {
                    None => {
                        if ts.len() != elems.len() {
                            return false;
                        }
                        for (el, t) in elems.iter().zip(ts) {
                            let inner_ty = match el {
                                ast::TupleElem::Optional(_) => t.non_null(),
                                _ => t,
                            };
                            if !self.match_infer(el.ty(), inner_ty, bindings) {
                                return false;
                            }
                        }
                        true
                    }
                    Some(rp) => {
                        let suffix_len = elems.len() - rp - 1;
                        if ts.len() < rp + suffix_len {
                            return false;
                        }
                        for i in 0..rp {
                            if !self.match_infer(elems[i].ty(), ts[i], bindings) {
                                return false;
                            }
                        }
                        let rest_end = ts.len() - suffix_len;
                        for j in 0..suffix_len {
                            if !self.match_infer(elems[rp + 1 + j].ty(), ts[rest_end + j], bindings)
                            {
                                return false;
                            }
                        }
                        let rest_slice = &ts[rp..rest_end];
                        let rest_pat = elems[rp].ty();
                        if matches!(rest_pat, ast::TypeExpr::Infer { .. }) {
                            if rest_slice.is_empty() {
                                self.match_infer(rest_pat, Ty::array(Ty::Never), bindings)
                            } else {
                                self.match_infer(
                                    rest_pat,
                                    tuple_type(rest_slice.to_vec()),
                                    bindings,
                                )
                            }
                        } else if let ast::TypeExpr::Array(el, _) = rest_pat {
                            if rest_slice.is_empty() {
                                true
                            } else {
                                let common = rest_slice
                                    .iter()
                                    .copied()
                                    .reduce(common_type)
                                    .unwrap_or(Ty::Never);
                                self.match_infer(el, common, bindings)
                            }
                        } else {
                            true
                        }
                    }
                }
            }
            ast::TypeExpr::Func {
                params, rest, ret, ..
            } => {
                let Some((ps, r)) = ty.signature() else {
                    return false;
                };
                if !self.match_infer(ret, r, bindings) {
                    return false;
                }
                if *rest && params.len() == 1 {
                    if let Some(p0) = params.first() {
                        // `(...args: never[]) => R` matches any parameters
                        // (parameters are contravariant).
                        if matches!(p0, ast::TypeExpr::Array(el, _) if matches!(el.as_ref(), ast::TypeExpr::Named(id) if id.name == "never"))
                        {
                            return true;
                        }
                        let p_ty = if ps.is_empty() {
                            Ty::array(Ty::Never)
                        } else {
                            self.arguments_type(ps, 0)
                        };
                        return self.match_infer(p0, p_ty, bindings);
                    }
                }
                if ps.len() < params.len() && !*rest {
                    return false;
                }
                for (p, &t) in params.iter().zip(ps) {
                    if !self.match_infer(p, t, bindings) {
                        return false;
                    }
                }
                true
            }
            ast::TypeExpr::Ctor {
                params, rest, ret, ..
            } => {
                let Some(c) = self.ctor_sig_of(ty) else {
                    return false;
                };
                if !self.match_infer(ret, c.ret, bindings) {
                    return false;
                }
                if *rest && params.len() == 1 {
                    if let Some(p0) = params.first() {
                        let p_ty = if c.params.is_empty() {
                            Ty::array(Ty::Never)
                        } else {
                            tuple_type(c.params)
                        };
                        return self.match_infer(p0, p_ty, bindings);
                    }
                }
                for (p, t) in params.iter().zip(c.params) {
                    if !self.match_infer(p, t, bindings) {
                        return false;
                    }
                }
                true
            }
            ast::TypeExpr::Generic { name, args, .. } => {
                if self.is_builtin_type(name, "Array") && args.len() == 1 {
                    return ty
                        .elem()
                        .is_some_and(|el| self.match_infer(&args[0], el, bindings));
                }
                let array_like = self.prelude_get("ArrayLike");
                if array_like.is_some() && self.module_get(&name.name) == array_like {
                    return self
                        .array_like_elem(ty)
                        .is_some_and(|el| self.match_infer(&args[0], el, bindings));
                }
                if self.is_builtin_type(name, "Record") && args.len() == 2 {
                    return ty
                        .dict_value()
                        .is_some_and(|v| self.match_infer(&args[1], v, bindings));
                }
                if let Some(c) = self.class_index(ty) {
                    let tpl = self.classes[c].template;
                    let targs = self.classes[c].type_args.clone();
                    if let Some(t) = tpl {
                        let base_name = self.classes[t].name.clone();
                        if base_name == name.name && targs.len() >= args.len() {
                            return args
                                .iter()
                                .zip(targs.iter().map(|(_, t)| *t))
                                .all(|(pat, actual)| self.match_infer(pat, actual, bindings));
                        }
                    }
                }
                if let Some(p) = (args.len() == 1)
                    .then(|| self.protocol_template(&name.name))
                    .flatten()
                {
                    if let Some(e) = self.protocol_value_elem(ty, p, Span::default()) {
                        return self.match_infer(&args[0], e, bindings);
                    }
                }
                if let TyKind::Interface(uid) = ty.kind() {
                    let i = uid.0 as usize;
                    if i < self.ifaces.len() {
                        let tpl = self.ifaces[i].template;
                        let targs = self.ifaces[i].type_args.clone();
                        if let Some(t) = tpl {
                            let base_name = self.ifaces[t].name.clone();
                            if base_name == name.name && targs.len() >= args.len() {
                                return args
                                    .iter()
                                    .zip(targs.iter().map(|(_, t)| *t))
                                    .all(|(pat, actual)| self.match_infer(pat, actual, bindings));
                            }
                        }
                    }
                }
                false
            }
            ast::TypeExpr::Object(members, _) => {
                let Some(fields) = self.fields_of(ty) else {
                    return false;
                };
                for m in members {
                    match m {
                        ast::MemberSig::Property { name, ty: pty, .. } => {
                            let Some((_, actual)) = fields.iter().find(|(n, _)| n == &name.name)
                            else {
                                return false;
                            };
                            if !self.match_infer(pty, *actual, bindings) {
                                return false;
                            }
                        }
                        // (`T extends { [k: string]: infer V }`: the values of
                        // all of them.)
                        ast::MemberSig::Index(vt) => {
                            let values = self.index_value(ty);
                            if !self.match_infer(vt, values, bindings) {
                                return false;
                            }
                        }
                        _ => return false,
                    }
                }
                true
            }
            ast::TypeExpr::Union(parts, _) => {
                // Match against the first union branch that succeeds (e.g.
                // `T extends (infer U) | null`).
                let members = ty.members();
                let mut infer_part = None;
                let mut concrete_parts = Vec::new();
                for p in parts {
                    let mut tmp = Vec::new();
                    collect_infer_vars(p, &mut tmp);
                    if !tmp.is_empty() && infer_part.is_none() {
                        infer_part = Some(p);
                    } else {
                        concrete_parts.push(self.resolve_type(p));
                    }
                }
                if let Some(ip) = infer_part {
                    let remaining: Vec<Ty> = members
                        .into_iter()
                        .filter(|m| !concrete_parts.contains(m))
                        .collect();
                    if remaining.is_empty() {
                        return false;
                    }
                    return self.match_infer(ip, Ty::union(remaining), bindings);
                }
                parts.iter().any(|p| self.match_infer(p, ty, bindings))
            }
            _ => {
                let resolved = self.resolve_type(pattern);
                resolved != Ty::Error && self.extends_ty(ty, resolved)
            }
        }
    }

    /// A union of object types told apart by a property declared with
    /// literal types (`{ tag: "path"; d: string } | { tag: "circle"; r:
    /// number }`): the property and each member with its values, those
    /// with one value first (the last member is then known when the others
    /// are not, see `discriminate`).
    #[allow(clippy::type_complexity)]
    pub(crate) fn discriminated_members(
        &mut self,
        ty: Ty,
    ) -> Option<(String, Vec<(Ty, Vec<Const>)>)> {
        let TyKind::Union(members) = ty.kind() else {
            return None;
        };
        if members
            .iter()
            .any(|m| !m.is_structural() && self.class_index(*m).is_none())
        {
            return None;
        }
        let mut names: Vec<String> = self
            .discriminants
            .keys()
            .filter(|(t, _)| *t == members[0])
            .map(|(_, n)| n.clone())
            .collect();
        let fields = self.fields_of(members[0]).unwrap_or_default();
        names.extend(fields.into_iter().map(|f| f.0));
        names.sort();
        names.dedup();
        'names: for name in names {
            let mut split: Vec<(Ty, Vec<Const>)> = Vec::new();
            for &m in members {
                let Some(values) = self.discriminant(m, &name) else {
                    continue 'names;
                };
                if split
                    .iter()
                    .any(|(_, vs)| vs.iter().any(|v| values.contains(v)))
                {
                    continue 'names;
                }
                split.push((m, values));
            }
            split.sort_by_key(|(_, vs)| vs.len() > 1);
            self.note_tag(members, &name);
            return Some((name, split));
        }
        None
    }

    /// `x.name === v1 || x.name === v2 ...`.
    pub(crate) fn discriminant_test(x: &ast::Expr, name: &str, values: &[Const]) -> ast::Expr {
        let span = x.span;
        let e = |kind| ast::Expr { kind, span };
        values
            .iter()
            .map(|v| {
                let lit = match v {
                    Const::Str(s) => ast::ExprKind::Str(s.clone()),
                    Const::Bool(b) => ast::ExprKind::Bool(*b),
                    Const::Null => ast::ExprKind::Null,
                    Const::Undefined => ast::ExprKind::Ident(ast::Ident {
                        name: "undefined".into(),
                        span,
                    }),
                    Const::F64(n) => ast::ExprKind::Number {
                        value: *n,
                        is_int: n.fract() == 0.0,
                    },
                    Const::F32(n) => ast::ExprKind::Number {
                        value: *n as f64,
                        is_int: n.fract() == 0.0,
                    },
                    Const::I32(n) => ast::ExprKind::Number {
                        value: *n as f64,
                        is_int: true,
                    },
                    Const::I64(n) => ast::ExprKind::Number {
                        value: *n as f64,
                        is_int: true,
                    },
                    Const::U8(n) => ast::ExprKind::Number {
                        value: *n as f64,
                        is_int: true,
                    },
                };
                e(ast::ExprKind::Binary {
                    op: ast::BinaryOp::Eq,
                    lhs: Box::new(crate::types::destructure::member(x, name, span)),
                    rhs: Box::new(e(lit)),
                })
            })
            .reduce(|a, b| {
                e(ast::ExprKind::Logical {
                    op: ast::LogicalOp::Or,
                    lhs: Box::new(a),
                    rhs: Box::new(b),
                })
            })
            .unwrap_or_else(|| e(ast::ExprKind::Bool(false)))
    }

    /// The members of the union `ty` whose property `name` may equal
    /// `value` (`equal`) or may differ from it (`!equal`); `None` when
    /// nothing is known.
    pub(crate) fn discriminate(
        &mut self,
        ty: Ty,
        name: &str,
        value: &Const,
        equal: bool,
    ) -> Option<Ty> {
        let TyKind::Union(members) = ty.kind() else {
            return None;
        };
        let mut kept = Vec::new();
        let mut known = false;
        for m in members {
            let keep = match self.discriminant(*m, name) {
                None => true,
                Some(values) => {
                    known = true;
                    if equal {
                        values.contains(value)
                    } else {
                        !(values.len() == 1 && values[0] == *value)
                    }
                }
            };
            if keep {
                kept.push(*m);
            }
        }
        if known && kept.is_empty() && !equal {
            // (Every member excluded: `never`, as in TypeScript.)
            return Some(Ty::Never);
        }
        let some = known && kept.len() < members.len() && !kept.is_empty();
        if some {
            self.note_tag(members, name);
        }
        some.then(|| Ty::union(kept))
    }

    /// Records that property `name` tells the objects of `members` apart.
    pub(crate) fn note_tag(&mut self, members: &[Ty], name: &str) {
        for m in members {
            let Some(class) = self.class_index(*m) else {
                continue;
            };
            match self.tags.get_mut(name) {
                Some(of) => {
                    of.insert(class);
                }
                None => {
                    self.tags
                        .insert(name.to_string(), [class].into_iter().collect());
                }
            }
        }
    }

    /// `ty` where `ty.name !== value`: `discriminate` for a union, `never`
    /// for a lone member whose `name` is just `value`.
    pub(crate) fn discriminate_out(&mut self, ty: Ty, name: &str, value: &Const) -> Option<Ty> {
        if ty == Ty::Never {
            return Some(Ty::Never);
        }
        if ty.is_union() {
            return self.discriminate(ty, name, value, false);
        }
        match self.discriminant(ty, name) {
            Some(values) if values.len() == 1 && values[0] == *value => Some(Ty::Never),
            _ => None,
        }
    }

    /// `{ name: T1 | T2 | ... }` for a union of interfaces and object types
    /// that all have property `name` (a field or a getter), `Ti` its types.
    pub(crate) fn union_prop_view(&mut self, ty: Ty, name: &str) -> Option<Ty> {
        let members = ty.members();
        if members.len() < 2 {
            return None;
        }
        let mut tys = Vec::new();
        for m in members {
            if !m.is_structural() || m.elem().is_some() || m.dict_value().is_some() {
                return None;
            }
            let ms = self.members_of(m)?;
            tys.push(ms.property(name)?);
        }
        Some(Ty::object(vec![(name.to_string(), Ty::union(tys))]))
    }

    /// The common fields of the members of a union of objects (classes or
    /// structural types), as an object type, for reading them.
    pub(crate) fn union_common(&mut self, ty: Ty) -> Option<Ty> {
        let TyKind::Union(members) = ty.kind() else {
            return None;
        };
        let mut common: Option<Vec<(String, Ty)>> = None;
        for m in members {
            if !(m.is_structural() || self.class_index(*m).is_some()) {
                return None;
            }
            let fields = self.fields_of(*m)?;
            // (Fields of literal types of one base, e.g. the discriminants
            // `done: true` and `done: false`, are read as their union.)
            common = Some(match common {
                None => fields,
                Some(c) => c
                    .into_iter()
                    .filter_map(|(n, t)| {
                        let (_, t2) = fields.iter().find(|(n2, _)| *n2 == n)?;
                        if t == *t2 {
                            Some((n, t))
                        } else if t.widened() == t2.widened() {
                            Some((n, Ty::union([t, *t2])))
                        } else {
                            None
                        }
                    })
                    .collect(),
            });
        }
        let common = common?;
        (!common.is_empty()).then(|| Ty::object(common))
    }

    /// Whether `name` is the builtin type `builtin`: spelled so with no
    /// declaration in scope (a module binding or a type parameter)
    /// shadowing it, or the compiler's `#prelude.` reference to it.
    pub(crate) fn is_builtin_type(&self, name: &ast::Ident, builtin: &str) -> bool {
        if let Some(rest) = name.name.strip_prefix(ast::PRELUDE_REF) {
            return rest == builtin;
        }
        name.name == builtin
            && self.module_get(&name.name).is_none()
            && self.type_param(&name.name).is_none()
    }

    /// The type of the values of the own properties of a `t`: as in
    /// TypeScript, `any` for one that is declared (an interface, a class),
    /// whose objects may have others.
    fn value_of(&mut self, t: Ty) -> Ty {
        if t == Ty::Error {
            return t;
        }
        if t.is_union() {
            let members = t.members().into_iter().filter(|m| !m.is_nullish());
            let values: Vec<Ty> = members.map(|m| self.value_of(m)).collect();
            return match values.contains(&Ty::Any) {
                true => Ty::Any,
                false => Ty::union(values),
            };
        }
        if let Some(elem) = t.elem().or_else(|| t.dict_value()).or(self.index_type(t)) {
            return elem;
        }
        if let Some(elems) = tuple_elems(t) {
            return Ty::union(elems);
        }
        if t.widened() == Ty::Str {
            return Ty::Str;
        }
        match t.kind() {
            // (An optional property that is not there is not listed.)
            TyKind::Object(fields, kind) => {
                Ty::union(
                    fields
                        .iter()
                        .enumerate()
                        .map(|(i, f)| match kind.is_optional(i) {
                            true if f.1 != Ty::Undefined => f.1.without(Ty::Undefined),
                            _ => f.1,
                        }),
                )
            }
            _ => Ty::Any,
        }
    }

    /// Built-in generic types; `None` when `name` is not one of them (or is
    /// shadowed by a declaration).
    pub(crate) fn builtin_generic(
        &mut self,
        name: &ast::Ident,
        args: &[ast::TypeExpr],
    ) -> Option<Ty> {
        // (`Array` is also a value: only a type of that name shadows it.)
        let shadowed = match self.type_get(&name.name) {
            Some(Binding::Class(_) | Binding::Interface(_) | Binding::Alias(_)) => true,
            Some(_) => name.name != "Array",
            None => false,
        };
        if shadowed || self.type_param(&name.name).is_some() {
            return None;
        }
        let span = name.span;
        let one = |this: &mut Self| -> Option<Ty> {
            if args.len() != 1 {
                this.error(
                    codes::ARG_COUNT,
                    format!("`{}` takes 1 type argument", name.name),
                    span,
                );
                return Some(Ty::Error);
            }
            None
        };
        let map_fields = |this: &mut Self, f: &dyn Fn(Ty) -> Ty| -> Ty {
            let t = this.resolve_type(&args[0]);
            if t == Ty::Error {
                return Ty::Error;
            }
            // (`object` has no known properties: `{}`, as in TypeScript, and
            // `any` whatever one asks for.)
            if t == Ty::AnyObject {
                return Ty::object(Vec::new());
            }
            if t == Ty::Any {
                return Ty::dict(Ty::Any);
            }
            if let Some(value) = t.dict_value() {
                return Ty::dict(f(value));
            }
            // (Over a union, of each member, as TypeScript's homomorphic
            // mapped types: `Partial<A | B>` is `Partial<A> | Partial<B>`;
            // `null` / `undefined` stay.)
            if t.is_union() {
                let mut out = Vec::new();
                for m in t.members() {
                    if m.is_nullish() {
                        out.push(m);
                        continue;
                    }
                    if let Some(value) = m.dict_value() {
                        out.push(Ty::dict(f(value)));
                        continue;
                    }
                    match this.properties_of(m, span) {
                        Some(fields) => out.push(
                            m.object_like(fields.into_iter().map(|(n, ft)| (n, f(ft))).collect()),
                        ),
                        None => {
                            out.clear();
                            break;
                        }
                    }
                }
                if !out.is_empty() {
                    return Ty::union(out);
                }
            }
            let index = this.index_type(t);
            match this.properties_of(t, span) {
                Some(fields) => {
                    let fields = fields.into_iter().map(|(n, ft)| (n, f(ft))).collect();
                    match index {
                        Some(index) => this.indexed_object(fields, f(index)),
                        None => t.object_like(fields),
                    }
                }
                None => {
                    this.error(
                        codes::TYPE_MISMATCH,
                        format!("`{t}` is not an object type"),
                        span,
                    );
                    Ty::Error
                }
            }
        };
        Some(match name.name.as_str() {
            // `Array<T>` is `T[]` (a type apart from the value `Array`).
            "Array" => {
                if let Some(e) = one(self) {
                    return Some(e);
                }
                let t = self.resolve_type(&args[0]);
                if t == Ty::Error {
                    return Some(t);
                }
                Ty::array(t)
            }
            "Partial" => {
                if let Some(e) = one(self) {
                    return Some(e);
                }
                map_fields(self, &|t| {
                    if t == Ty::Error {
                        t
                    } else {
                        Ty::union([t, Ty::Undefined])
                    }
                })
            }
            "Required" => {
                if let Some(e) = one(self) {
                    return Some(e);
                }
                map_fields(self, &|t| t.non_null())
            }
            "Readonly" => {
                if let Some(e) = one(self) {
                    return Some(e);
                }
                let t = self.resolve_type(&args[0]);
                // (Assigning to its properties is not refused.)
                if t.elem().is_some() || t == Ty::Error || self.fields_of(t).is_some() {
                    return Some(t);
                }
                map_fields(self, &|t| t)
            }
            // What `Object.values` gives of an object.
            "__ValueOf" => {
                let t = self.resolve_type(&args[0]);
                self.value_of(t)
            }
            "NonNullable" => {
                if let Some(e) = one(self) {
                    return Some(e);
                }
                self.resolve_type(&args[0]).non_null()
            }
            "ReturnType" | "Parameters" => {
                if let Some(e) = one(self) {
                    return Some(e);
                }
                let t = self.resolve_type(&args[0]);
                if t == Ty::Any {
                    return Some(of_any(&name.name));
                }
                // (A function with properties: its function, the hidden
                // `#call` member.)
                let sig = t.signature().or_else(|| {
                    let m = self.members_of(t)?;
                    let f = m.fields.iter().find(|f| f.0 == ast::CALL_MEMBER)?;
                    f.1.signature()
                });
                match sig {
                    Some((p, r)) if name.name == "ReturnType" => {
                        let _ = p;
                        r
                    }
                    Some((p, _)) => self.arguments_type(p, 0),
                    None => {
                        self.error(
                            codes::TYPE_MISMATCH,
                            format!("`{t}` is not a function type"),
                            span,
                        );
                        Ty::Error
                    }
                }
            }
            "InstanceType" | "ConstructorParameters" => {
                if args.len() != 1 {
                    self.error(
                        codes::ARG_COUNT,
                        format!("`{}` takes 1 type argument", name.name),
                        span,
                    );
                    return Some(Ty::Error);
                }
                let t = self.resolve_type(&args[0]);
                match t {
                    Ty::Error => return Some(Ty::Error),
                    Ty::Any => return Some(of_any(&name.name)),
                    _ => {}
                }
                match self.ctor_sig_of(t) {
                    Some(c) if name.name == "InstanceType" => c.ret,
                    Some(c) => tuple_type(c.params),
                    None => {
                        self.error(
                            codes::TYPE_MISMATCH,
                            format!("`{t}` is not a constructor type"),
                            span,
                        );
                        Ty::Error
                    }
                }
            }
            // `NoInfer<T>` is `T`; inference skips it (see `unify_te`).
            "NoInfer" => {
                if let Some(e) = one(self) {
                    return Some(e);
                }
                self.resolve_type(&args[0])
            }
            "Uppercase" | "Lowercase" | "Capitalize" | "Uncapitalize" => {
                if let Some(e) = one(self) {
                    return Some(e);
                }
                let t = self.resolve_type(&args[0]);
                if t == Ty::Error {
                    Ty::Error
                } else {
                    Ty::Str
                }
            }
            "Pick" | "Omit" => {
                if args.len() != 2 {
                    self.error(
                        codes::ARG_COUNT,
                        format!("`{}` takes 2 type arguments", name.name),
                        span,
                    );
                    return Some(Ty::Error);
                }
                let t = self.resolve_type(&args[0]);
                let Some(keys) = self.key_names(&args[1]) else {
                    self.error(
                        codes::NOT_IMPLEMENTED,
                        "the keys must be string literal types",
                        span,
                    );
                    return Some(Ty::Error);
                };
                let pick = name.name == "Pick";
                if t == Ty::Any {
                    return Some(match pick {
                        true => Ty::object(keys.into_iter().map(|k| (k, Ty::Any)).collect()),
                        false => Ty::dict(Ty::Any),
                    });
                }
                if let Some(value) = t.dict_value() {
                    return Some(match pick {
                        true => Ty::object(keys.into_iter().map(|k| (k, value)).collect()),
                        false => t,
                    });
                }
                let Some(fields) = self.properties_of(t, span) else {
                    if t != Ty::Error {
                        self.error(
                            codes::TYPE_MISMATCH,
                            format!("`{t}` is not an object type"),
                            span,
                        );
                    }
                    return Some(Ty::Error);
                };
                if pick {
                    for k in &keys {
                        if !fields.iter().any(|f| &f.0 == k) {
                            self.error(
                                codes::NO_PROPERTY,
                                format!("type `{t}` has no property `{k}`"),
                                span,
                            );
                            return Some(Ty::Error);
                        }
                    }
                }
                Ty::object(
                    fields
                        .into_iter()
                        .filter(|(n, _)| keys.contains(n) == pick)
                        .collect(),
                )
            }
            "Exclude" | "Extract" => {
                if args.len() != 2 {
                    self.error(
                        codes::ARG_COUNT,
                        format!("`{}` takes 2 type arguments", name.name),
                        span,
                    );
                    return Some(Ty::Error);
                }
                let t = self.resolve_type(&args[0]);
                let u = self.resolve_type(&args[1]);
                // (`any extends U ? any : never`: both branches, as in
                // TypeScript.)
                if t == Ty::Any {
                    return Some(Ty::Any);
                }
                // (A union of literals of one base is one type: each literal
                // on its own, `Exclude<"a" | "b" | "c", "c">`.)
                let members: Vec<Ty> = t
                    .members()
                    .into_iter()
                    .flat_map(|m| match m.literals() {
                        Some((_, values)) if values.len() > 1 => {
                            values.into_iter().map(Ty::lit).collect()
                        }
                        _ => vec![m],
                    })
                    .collect();
                let keep_extending = name.name == "Extract";
                let kept: Vec<Ty> = members
                    .into_iter()
                    .filter(|m| self.extends_ty(*m, u) == keep_extending)
                    .collect();
                if kept.is_empty() {
                    Ty::Never
                } else {
                    Ty::union(kept)
                }
            }
            _ => return None,
        })
    }
}

/// Whether type expression `te` contains `typeof x`.
pub(crate) fn has_typeof(te: &ast::TypeExpr) -> bool {
    any_typeof(te, &mut |_| true)
}

/// The variables (`x` of `typeof x` and `typeof x.y`) type expression `te`
/// names.
pub(crate) fn typeof_names<'a>(te: &'a ast::TypeExpr, out: &mut dyn FnMut(&'a str)) {
    any_typeof(te, &mut |name| {
        let head = name.name.split('.').next().unwrap_or(&name.name);
        out(head);
        false
    });
}

/// Whether `f` holds for the name of a `typeof x` in type expression `te`.
fn any_typeof<'a>(te: &'a ast::TypeExpr, f: &mut dyn FnMut(&'a ast::Ident) -> bool) -> bool {
    use ast::TypeExpr as T;
    match te {
        T::TypeOf(name) => f(name),
        T::TypeOfGeneric { name, args, .. } => f(name) || args.iter().any(|a| any_typeof(a, f)),
        T::Named(_) | T::Literal(..) | T::Internal(..) => false,
        T::Array(e, _) | T::ReadonlyArray(e, _) | T::KeyOf(e, _) => any_typeof(e, f),
        T::Generic { args, .. } | T::Union(args, _) | T::Intersection(args, _) => {
            args.iter().any(|a| any_typeof(a, f))
        }
        T::Tuple(elems, _) => elems.iter().any(|e| any_typeof(e.ty(), f)),
        T::Object(members, _) => members.iter().any(|m| match m {
            ast::MemberSig::Property { ty, .. } | ast::MemberSig::Index(ty) => any_typeof(ty, f),
            ast::MemberSig::Method { params, ret, .. }
            | ast::MemberSig::Ctor { params, ret, .. } => {
                let mut types = params.iter().filter_map(|p| p.ty.as_ref());
                any_typeof(ret, f) || types.any(|t| any_typeof(t, f))
            }
        }),
        T::Func { params, ret, .. } | T::Ctor { params, ret, .. } => {
            any_typeof(ret, f) || params.iter().any(|p| any_typeof(p, f))
        }
        T::Index { object, index, .. } => any_typeof(object, f) || any_typeof(index, f),
        T::Conditional {
            check,
            extends,
            then,
            else_,
            ..
        } => [check, extends, then, else_]
            .iter()
            .any(|x| any_typeof(x, f)),
        T::Mapped {
            keys,
            as_name,
            value,
            ..
        } => [Some(keys), as_name.as_ref(), Some(value)]
            .into_iter()
            .flatten()
            .any(|x| any_typeof(x, f)),
        T::TemplateLiteral { types, .. } => types.iter().any(|t| any_typeof(t, f)),
        T::Infer { constraint, .. } => constraint.as_deref().is_some_and(|c| any_typeof(c, f)),
        T::Predicate(p) => p.ty.as_ref().is_some_and(|t| any_typeof(t, f)),
    }
}

fn collect_infer_vars(te: &ast::TypeExpr, out: &mut Vec<(String, Option<ast::TypeExpr>)>) {
    match te {
        ast::TypeExpr::Infer {
            name, constraint, ..
        } => {
            if !out.iter().any(|(n, _)| n == &name.name) {
                out.push((name.name.clone(), constraint.as_deref().cloned()));
            }
        }
        ast::TypeExpr::Array(e, _)
        | ast::TypeExpr::ReadonlyArray(e, _)
        | ast::TypeExpr::KeyOf(e, _) => collect_infer_vars(e, out),
        ast::TypeExpr::Generic { args, .. }
        | ast::TypeExpr::Union(args, _)
        | ast::TypeExpr::Intersection(args, _) => {
            for a in args {
                collect_infer_vars(a, out);
            }
        }
        ast::TypeExpr::Tuple(elems, _) => {
            for e in elems {
                collect_infer_vars(e.ty(), out);
            }
        }
        ast::TypeExpr::Object(members, _) => {
            for m in members {
                match m {
                    ast::MemberSig::Property { ty, .. } | ast::MemberSig::Index(ty) => {
                        collect_infer_vars(ty, out)
                    }
                    ast::MemberSig::Method { params, ret, .. }
                    | ast::MemberSig::Ctor { params, ret, .. } => {
                        for p in params {
                            if let Some(t) = &p.ty {
                                collect_infer_vars(t, out);
                            }
                        }
                        collect_infer_vars(ret, out);
                    }
                }
            }
        }
        ast::TypeExpr::Func { params, ret, .. } | ast::TypeExpr::Ctor { params, ret, .. } => {
            for p in params {
                collect_infer_vars(p, out);
            }
            collect_infer_vars(ret, out);
        }
        ast::TypeExpr::Index { object, index, .. } => {
            collect_infer_vars(object, out);
            collect_infer_vars(index, out);
        }
        ast::TypeExpr::Conditional {
            check,
            extends,
            then,
            else_,
            ..
        } => {
            collect_infer_vars(check, out);
            collect_infer_vars(extends, out);
            collect_infer_vars(then, out);
            collect_infer_vars(else_, out);
        }
        ast::TypeExpr::Mapped {
            keys,
            as_name,
            value,
            ..
        } => {
            collect_infer_vars(keys, out);
            if let Some(a) = as_name {
                collect_infer_vars(a, out);
            }
            collect_infer_vars(value, out);
        }
        ast::TypeExpr::TemplateLiteral { types, .. } => {
            for t in types {
                collect_infer_vars(t, out);
            }
        }
        ast::TypeExpr::Predicate(p) => {
            if let Some(t) = &p.ty {
                collect_infer_vars(t, out);
            }
        }
        ast::TypeExpr::Named(_)
        | ast::TypeExpr::Literal(..)
        | ast::TypeExpr::TypeOf(_)
        | ast::TypeExpr::TypeOfGeneric { .. }
        | ast::TypeExpr::Internal(..) => {}
    }
}

/// What the utility type `name` of functions and classes gives of `any`, as in
/// TypeScript: any arguments, or any result.
fn of_any(name: &str) -> Ty {
    match name {
        "Parameters" | "ConstructorParameters" => Ty::array(Ty::Unknown),
        _ => Ty::Any,
    }
}
