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

use tsl_diagnostics::codes;
use tsl_hir::{Const, Ty, TyKind};
use tsl_syntax::ast;

use crate::{Binding, Checker};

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

/// The fields of a tuple type `[A, B]` as an object type.
pub(crate) fn tuple_type(elems: Vec<Ty>) -> Ty {
    Ty::object(
        elems
            .into_iter()
            .enumerate()
            .map(|(i, t)| (i.to_string(), t))
            .collect(),
    )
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

/// The element type of a tuple read as an array: the common type of its
/// elements.
pub(crate) fn tuple_union(ty: Ty) -> Option<Ty> {
    tuple_elems(ty)?.into_iter().reduce(common_type)
}

/// The element types of a tuple type (an object type whose fields are
/// exactly `"0"` .. `"n-1"`).
pub(crate) fn tuple_elems(ty: Ty) -> Option<Vec<Ty>> {
    let TyKind::Object(fields) = ty.kind() else {
        return None;
    };
    let n = fields.len();
    if n == 0 {
        return None;
    }
    let mut out = vec![Ty::Error; n];
    for (name, t) in fields {
        let i: usize = name.parse().ok()?;
        if i >= n || name != i.to_string() {
            return None;
        }
        out[i] = t;
    }
    Some(out)
}

impl Checker<'_> {
    /// Records the literal values of the properties of `ty` (an object
    /// type, interface or class) declared with literal types.
    pub(crate) fn record_discriminants<'t>(
        &mut self,
        ty: Ty,
        props: impl Iterator<Item = (&'t str, &'t ast::TypeExpr)>,
    ) {
        for (name, te) in props {
            if let Some(values) = literal_values(te) {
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

    /// The fields of a structural type or class: name, type.
    pub(crate) fn fields_of(&mut self, ty: Ty) -> Option<Vec<(String, Ty)>> {
        if let Some(c) = self.class_index(ty) {
            self.resolve_class(c);
            return Some(
                self.classes[c]
                    .fields
                    .iter()
                    .filter(|f| !f.name.starts_with('#'))
                    .map(|f| (f.name.clone(), f.ty))
                    .collect(),
            );
        }
        let m = self.members_of(ty)?;
        let mut fields: Vec<(String, Ty)> = m.fields.into_iter().map(|(n, t, _)| (n, t)).collect();
        // Object literals of this type: their properties' source order.
        if let Some(&c) = self.shape_classes.get(&ty) {
            let order = &self.classes[c].fields;
            fields.sort_by_key(|(n, _)| {
                order
                    .iter()
                    .position(|f| &f.name == n)
                    .unwrap_or(usize::MAX)
            });
        }
        Some(fields)
    }

    /// The literal keys named by a key type expression: `"a" | "b"`, or
    /// `keyof T`.
    fn key_names(&mut self, te: &ast::TypeExpr) -> Option<Vec<String>> {
        if let ast::TypeExpr::KeyOf(inner, _) = te {
            let t = self.resolve_type(inner);
            return Some(self.fields_of(t)?.into_iter().map(|f| f.0).collect());
        }
        if let ast::TypeExpr::Named(id) = te {
            if let Some((_, k)) = self.mapped_keys.iter().rev().find(|(p, _)| *p == id.name) {
                return Some(vec![k.clone()]);
            }
            // An alias of a literal union.
            if let Some(Binding::Alias(item)) = self.module_get(&id.name) {
                let module = self.module;
                if let ast::Item::TypeAlias { ty, .. } = &module.items[item] {
                    return self.key_names(ty);
                }
            }
        }
        if let ast::TypeExpr::Generic { name, args, .. } = te {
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
        let values = literal_values(te)?;
        values
            .into_iter()
            .map(|v| match v {
                Const::Str(s) => Some(s),
                Const::F64(n) if n.fract() == 0.0 => Some((n as i64).to_string()),
                _ => None,
            })
            .collect()
    }

    /// Resolves the type forms added in M7.7.
    pub(crate) fn resolve_type_op(&mut self, t: &ast::TypeExpr) -> Ty {
        match t {
            ast::TypeExpr::Literal(l, _) => match l {
                ast::LitType::Str(_) => Ty::Str,
                ast::LitType::Num(_) => Ty::F64,
                ast::LitType::Bool(_) => Ty::Bool,
            },
            ast::TypeExpr::Tuple(elems, _) => {
                let mut fixed: Vec<Ty> = Vec::new();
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
                            fixed.push(Ty::union([ty, Ty::Undefined]));
                        }
                        ast::TupleElem::Rest(e) => {
                            let ty = self.resolve_type(e);
                            if ty == Ty::Error {
                                return Ty::Error;
                            }
                            if let Some(inner) = tuple_elems(ty) {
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
                    let common = fixed
                        .into_iter()
                        .chain(rest_elems)
                        .reduce(common_type)
                        .unwrap_or(Ty::Error);
                    return Ty::array(common);
                }
                if fixed.is_empty() {
                    self.error(
                        codes::NOT_IMPLEMENTED,
                        "empty tuple types are not supported",
                        t.span(),
                    );
                    return Ty::Error;
                }
                tuple_type(fixed)
            }
            ast::TypeExpr::Intersection(parts, span) => {
                let mut fields: Vec<(String, Ty)> = Vec::new();
                let mut discs = Vec::new();
                for p in parts {
                    let ty = self.resolve_type(p);
                    if ty == Ty::Error {
                        return Ty::Error;
                    }
                    let members = if ty.is_structural() {
                        self.members_of(ty)
                    } else {
                        None
                    };
                    let Some(m) = members.filter(|m| m.methods.is_empty() && m.generic.is_empty())
                    else {
                        self.error(
                            codes::NOT_IMPLEMENTED,
                            format!(
                                "intersections are only supported between object types without \
                                 methods, not `{ty}`"
                            ),
                            *span,
                        );
                        return Ty::Error;
                    };
                    for (n, ft, _) in m.fields {
                        match fields.iter().find(|f| f.0 == n) {
                            Some((_, old)) if *old != ft => {
                                self.error(
                                    codes::TYPE_MISMATCH,
                                    format!(
                                        "property `{n}` has different types in this intersection"
                                    ),
                                    *span,
                                );
                                return Ty::Error;
                            }
                            Some(_) => {}
                            None => fields.push((n, ft)),
                        }
                    }
                    discs.extend(self.discriminants_of(ty).unwrap_or_default());
                }
                let result = Ty::object(fields);
                for (k, v) in discs {
                    self.discriminant_entry(result, &k, v);
                }
                result
            }
            ast::TypeExpr::KeyOf(inner, _) => {
                self.resolve_type(inner);
                Ty::Str
            }
            ast::TypeExpr::TypeOf(name) if self.typeof_locals.contains_key(&name.name) => {
                self.typeof_locals[&name.name]
            }
            ast::TypeExpr::TypeOf(name) => match self.module_get(&name.name) {
                Some(Binding::Global { id, .. }) => match self.globals[id.0 as usize]
                    .ty
                    .or_else(|| self.global_type_on_demand(id))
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
                    let info = &self.funcs[f.0 as usize];
                    match info.ret {
                        Some(r) if info.type_params.is_empty() => Ty::func(info.params.clone(), r),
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
                _ => {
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
            ast::TypeExpr::Index {
                object,
                index,
                span,
            } => {
                let obj = self.resolve_type(object);
                if obj == Ty::Error {
                    return Ty::Error;
                }
                if let Some(names) = self.key_names(index) {
                    let Some(fields) = self.fields_of(obj) else {
                        self.error(
                            codes::TYPE_MISMATCH,
                            format!("`{obj}` has no properties"),
                            *span,
                        );
                        return Ty::Error;
                    };
                    let mut tys = Vec::new();
                    for n in names {
                        match fields.iter().find(|f| f.0 == n) {
                            Some((_, t)) => tys.push(*t),
                            None => {
                                self.error(
                                    codes::NO_PROPERTY,
                                    format!("type `{obj}` has no property `{n}`"),
                                    *span,
                                );
                                return Ty::Error;
                            }
                        }
                    }
                    return Ty::union(tys);
                }
                let idx = self.resolve_type(index);
                if let (Some(e), true) = (obj.elem(), idx.is_numeric()) {
                    return e;
                }
                if let (Some(elems), true) = (tuple_elems(obj), idx.is_numeric()) {
                    return Ty::union(elems);
                }
                if let (Some(v), Ty::Str) = (obj.dict_value(), idx) {
                    return v;
                }
                self.error(
                    codes::NOT_IMPLEMENTED,
                    format!("indexing type `{obj}` with `{idx}` is not supported"),
                    *span,
                );
                Ty::Error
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
                    for m in members {
                        let env = vec![(p.clone(), m)];
                        let r = self.with_type_env(&env, |this| {
                            let e = this.resolve_type(extends);
                            if this.extends_ty(m, e) {
                                this.resolve_type(then)
                            } else {
                                this.resolve_type(else_)
                            }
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
                let e = self.resolve_type(extends);
                if c == Ty::Error || e == Ty::Error {
                    return Ty::Error;
                }
                if self.extends_ty(c, e) {
                    self.resolve_type(then)
                } else {
                    self.resolve_type(else_)
                }
            }
            ast::TypeExpr::Mapped {
                param,
                keys,
                value,
                optional,
                span,
            } => {
                let Some(names) = self.key_names(keys) else {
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
                    let env = vec![(param.name.clone(), Ty::Str)];
                    let t = self.with_type_env(&env, |this| this.resolve_type(value));
                    self.mapped_keys.pop();
                    let t = match optional {
                        Some(true) if t != Ty::Error => Ty::union([t, Ty::Undefined]),
                        Some(false) => t.non_null(),
                        _ => t,
                    };
                    fields.push((n, t));
                }
                Ty::object(fields)
            }
            _ => unreachable!("not a type operator"),
        }
    }

    /// `a extends b` in a conditional type.
    pub(crate) fn extends_ty(&mut self, a: Ty, b: Ty) -> bool {
        if a == b || b == Ty::Any || b == Ty::Unknown || a == Ty::Never || a == Ty::Error {
            return true;
        }
        if let TyKind::Union(members) = a.kind() {
            return members.into_iter().all(|m| self.extends_ty(m, b));
        }
        if let TyKind::Union(members) = b.kind() {
            if members.contains(&a) {
                return true;
            }
            return members.into_iter().any(|m| self.extends_ty(a, m));
        }
        if let (Some(x), Some(y)) = (self.class_index(a), self.class_index(b)) {
            return self.is_subclass(x, y);
        }
        if b.is_structural() {
            if let Some(c) = self.class_index(a) {
                let m = self.members_of(b).unwrap_or_default();
                return self.class_mismatch(c, &m).is_none();
            }
            return matches!(self.structural_mismatch(a, b), Some(None));
        }
        false
    }

    fn discriminants_of(&self, ty: Ty) -> Option<Vec<(String, Vec<Const>)>> {
        let v: Vec<(String, Vec<Const>)> = self
            .discriminants
            .iter()
            .filter(|((t, _), _)| *t == ty)
            .map(|((_, n), v)| (n.clone(), v.clone()))
            .collect();
        (!v.is_empty()).then_some(v)
    }

    fn discriminant_entry(&mut self, ty: Ty, name: &str, values: Vec<Const>) {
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
        for m in &members {
            let keep = match self.discriminants.get(&(*m, name.to_string())) {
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
        (known && kept.len() < members.len() && !kept.is_empty()).then(|| Ty::union(kept))
    }

    /// The common fields of the members of a union of objects (classes or
    /// structural types), as an object type, for reading them.
    pub(crate) fn union_common(&mut self, ty: Ty) -> Option<Ty> {
        let TyKind::Union(members) = ty.kind() else {
            return None;
        };
        let mut common: Option<Vec<(String, Ty)>> = None;
        for m in members {
            if !(m.is_structural() || self.class_index(m).is_some()) {
                return None;
            }
            let fields = self.fields_of(m)?;
            common = Some(match common {
                None => fields,
                Some(c) => c
                    .into_iter()
                    .filter(|(n, t)| fields.iter().any(|(n2, t2)| n == n2 && t == t2))
                    .collect(),
            });
        }
        let common = common?;
        (!common.is_empty()).then(|| Ty::object(common))
    }

    /// Built-in generic types; `None` when `name` is not one of them (or is
    /// shadowed by a declaration).
    pub(crate) fn builtin_generic(
        &mut self,
        name: &ast::Ident,
        args: &[ast::TypeExpr],
    ) -> Option<Ty> {
        if self.module_get(&name.name).is_some() || self.type_param(&name.name).is_some() {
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
            match this.fields_of(t) {
                Some(fields) => Ty::object(fields.into_iter().map(|(n, ft)| (n, f(ft))).collect()),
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
                if t.elem().is_some() || t == Ty::Error {
                    return Some(t);
                }
                map_fields(self, &|t| t)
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
                match t.signature() {
                    Some((p, r)) if name.name == "ReturnType" => {
                        let _ = p;
                        r
                    }
                    Some((p, _)) => tuple_type(p),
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
                if t == Ty::Error {
                    return Some(Ty::Error);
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
                let Some(fields) = self.fields_of(t) else {
                    if t != Ty::Error {
                        self.error(
                            codes::TYPE_MISMATCH,
                            format!("`{t}` is not an object type"),
                            span,
                        );
                    }
                    return Some(Ty::Error);
                };
                let pick = name.name == "Pick";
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
                let members = match t.kind() {
                    TyKind::Union(m) => m,
                    _ => vec![t],
                };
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
    match te {
        ast::TypeExpr::TypeOf(_) => true,
        ast::TypeExpr::Named(_) | ast::TypeExpr::Literal(..) | ast::TypeExpr::Internal(..) => false,
        ast::TypeExpr::Array(e, _) | ast::TypeExpr::KeyOf(e, _) => has_typeof(e),
        ast::TypeExpr::Generic { args, .. }
        | ast::TypeExpr::Union(args, _)
        | ast::TypeExpr::Intersection(args, _) => args.iter().any(has_typeof),
        ast::TypeExpr::Tuple(elems, _) => elems.iter().any(|e| has_typeof(e.ty())),
        ast::TypeExpr::Object(members, _) => members.iter().any(|m| match m {
            ast::MemberSig::Property { ty, .. } => has_typeof(ty),
            ast::MemberSig::Method { params, ret, .. }
            | ast::MemberSig::Ctor { params, ret, .. } => {
                has_typeof(ret) || params.iter().any(|p| p.ty.as_ref().is_some_and(has_typeof))
            }
        }),
        ast::TypeExpr::Func { params, ret, .. } | ast::TypeExpr::Ctor { params, ret, .. } => {
            has_typeof(ret) || params.iter().any(has_typeof)
        }
        ast::TypeExpr::Index { object, index, .. } => has_typeof(object) || has_typeof(index),
        ast::TypeExpr::Conditional {
            check,
            extends,
            then,
            else_,
            ..
        } => [check, extends, then, else_].iter().any(|x| has_typeof(x)),
        ast::TypeExpr::Mapped { keys, value, .. } => has_typeof(keys) || has_typeof(value),
    }
}
