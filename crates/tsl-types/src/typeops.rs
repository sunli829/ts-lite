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

use tsl_diagnostics::{codes, Span};
use tsl_hir::{Const, FuncId, Lit, Ty, TyKind};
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

/// The fields of a tuple type `[A, B]` as an object type (`[]` is `never[]`).
pub(crate) fn tuple_type(elems: Vec<Ty>) -> Ty {
    if elems.is_empty() {
        return Ty::array(Ty::Never);
    }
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
    let (TyKind::Object(fa), TyKind::Object(fb)) = (a.kind(), b.kind()) else {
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

/// The element types of a tuple type (an object type whose fields are
/// exactly `"0"` .. `"n-1"`, or `never[]` for the empty tuple `[]`).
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
        let mut fields: Vec<(String, Ty)> =
            m.fields.iter().map(|(n, t, _)| (n.clone(), *t)).collect();
        if m.ctor.is_none() {
            for (n, _, ret) in &m.methods {
                if let Some(prop) = n.strip_prefix("get#") {
                    if !fields.iter().any(|(f, _)| f == prop) {
                        fields.push((prop.to_string(), *ret));
                    }
                }
            }
        }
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

    /// The literal keys named by a key type expression: `"a" | "b"`,
    /// `keyof T`, template literal types, `Exclude`/`Extract`, or conditionals.
    pub(crate) fn key_names(&mut self, te: &ast::TypeExpr) -> Option<Vec<String>> {
        if let ast::TypeExpr::KeyOf(inner, _) = te {
            let t = self.resolve_type(inner);
            return Some(self.fields_of(t)?.into_iter().map(|f| f.0).collect());
        }
        if let ast::TypeExpr::Named(id) = te {
            if id.name == "never" {
                return Some(Vec::new());
            }
            if let Some((_, k)) = self.mapped_keys.iter().rev().find(|(p, _)| *p == id.name) {
                return Some(vec![k.clone()]);
            }
            // An alias of a literal union.
            if let Some(Binding::Alias(item)) = self.module_get(&id.name) {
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
                    Const::F64(n) if n.fract() == 0.0 => Some((n as i64).to_string()),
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
                    tsl_hir::Lit::Str(s) => s.to_string(),
                    tsl_hir::Lit::Num(bits) => {
                        let n = f64::from_bits(bits);
                        if n.fract() != 0.0 {
                            return None;
                        }
                        (n as i64).to_string()
                    }
                    tsl_hir::Lit::Bool(_) => return None,
                });
            }
        }
        Some(out)
    }

    /// The instance of generic function `f` for its type parameters'
    /// constraints (or `unknown`), for `typeof f`.
    fn typeof_generic_instance(&mut self, f: FuncId, span: Span) -> Option<FuncId> {
        let crate::FuncSource::Function(item) = self.funcs[f.0 as usize].source else {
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
                None => Ty::Unknown,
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
    fn typeof_property(&mut self, name: &str, missing: bool) -> Option<Ty> {
        let (head, member) = name.rsplit_once('.')?;
        let value_ty = |this: &mut Self, b: Option<Binding>| match b {
            Some(Binding::Global { id, .. }) => this.globals[id.0 as usize]
                .ty
                .or_else(|| this.global_type_on_demand(id, false)),
            _ => None,
        };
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
        let obj = obj?;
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
                tuple_type(fixed)
            }
            ast::TypeExpr::KeyOf(inner, _) => {
                let t = self.resolve_type(inner);
                // The property names of an object type or interface of
                // properties (as in TypeScript); `string` otherwise.
                let props_only = t.is_structural()
                    && self.members_of(t).is_some_and(|m| {
                        m.ctor.is_none()
                            && m.generic.is_empty()
                            && m.methods
                                .iter()
                                .all(|f| f.0.starts_with("get#") || f.0.starts_with("set#"))
                    });
                match self.fields_of(t) {
                    Some(fields) if props_only && !fields.is_empty() => {
                        Ty::literal(Ty::Str, fields.into_iter().map(|f| Lit::Str(f.0)).collect())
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
                    // parameters' constraints (or `unknown`).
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
                    let decls = self.param_decls(f);
                    let info = &self.funcs[f.0 as usize];
                    let rest =
                        decls.len() == info.params.len() && decls.last().is_some_and(|p| p.rest);
                    match info.ret {
                        Some(r) if info.type_params.is_empty() => {
                            Ty::func_rest(info.params.clone(), r, rest)
                        }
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
                // (A function declared after the one whose signature is
                // being declared: resolved once all are, see `late_sigs`.)
                None if self.typeof_waits.is_some()
                    && self.module.items.iter().any(
                        |it| matches!(it, ast::Item::Function(f) if f.name.name == name.name),
                    ) =>
                {
                    self.typeof_later = true;
                    Ty::Error
                }
                other => {
                    if let Some(t) = self.typeof_property(&name.name, other.is_none()) {
                        return t;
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
                                Ty::func(info.params.clone(), info.ret.unwrap_or(Ty::Error))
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
                    for m in members {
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
                if let (ast::TypeExpr::KeyOf(inner, _), None) = (&**keys, as_name) {
                    let t = self.resolve_type(inner);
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
                Ty::object(fields)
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
                    match self.fields_of(m) {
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
                let t = self.resolve_index_type(m, index, span);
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
            let Some(fields) = self.fields_of(obj) else {
                self.error(
                    codes::TYPE_MISMATCH,
                    format!("`{obj}` has no properties"),
                    span,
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
        // A literal extends its base type.
        if a != a.widened() && a.widened() == b {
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
        false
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
        let mut bindings: tsl_diagnostics::map::HashMap<String, Ty> =
            tsl_diagnostics::map::HashMap::default();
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

    /// Structurally matches `pattern` (containing `TypeExpr::Infer`) against
    /// concrete type `ty`, populating `bindings`.
    fn match_infer(
        &mut self,
        pattern: &ast::TypeExpr,
        ty: Ty,
        bindings: &mut tsl_diagnostics::map::HashMap<String, Ty>,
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
            ast::TypeExpr::Array(el, _) | ast::TypeExpr::ReadonlyArray(el, _) => {
                if let Some(arr_el) = ty.elem() {
                    self.match_infer(el, arr_el, bindings)
                } else {
                    false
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
                            tuple_type(ps)
                        };
                        return self.match_infer(p0, p_ty, bindings);
                    }
                }
                if ps.len() < params.len() && !*rest {
                    return false;
                }
                for (p, t) in params.iter().zip(ps) {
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
        names.sort();
        'names: for name in names {
            let mut split: Vec<(Ty, Vec<Const>)> = Vec::new();
            for &m in &members {
                let Some(values) = self.discriminants.get(&(m, name.clone())) else {
                    continue 'names;
                };
                if split
                    .iter()
                    .any(|(_, vs)| vs.iter().any(|v| values.contains(v)))
                {
                    continue 'names;
                }
                split.push((m, values.clone()));
            }
            split.sort_by_key(|(_, vs)| vs.len() > 1);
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
                    lhs: Box::new(crate::destructure::member(x, name, span)),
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
        if known && kept.is_empty() && !equal {
            // (Every member excluded: `never`, as in TypeScript.)
            return Some(Ty::Never);
        }
        (known && kept.len() < members.len() && !kept.is_empty()).then(|| Ty::union(kept))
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
        match self.discriminants.get(&(ty, name.to_string())) {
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
        let getter = crate::accessor::getter(name);
        let mut tys = Vec::new();
        for m in members {
            if !m.is_structural() || m.elem().is_some() || m.dict_value().is_some() {
                return None;
            }
            let ms = self.members_of(m)?;
            let t = ms
                .fields
                .iter()
                .find(|f| f.0 == name)
                .map(|f| f.1)
                .or_else(|| ms.methods.iter().find(|x| x.0 == getter).map(|x| x.2))?;
            tys.push(t);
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
            if !(m.is_structural() || self.class_index(m).is_some()) {
                return None;
            }
            let fields = self.fields_of(m)?;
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

    /// Built-in generic types; `None` when `name` is not one of them (or is
    /// shadowed by a declaration).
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

    pub(crate) fn builtin_generic(
        &mut self,
        name: &ast::Ident,
        args: &[ast::TypeExpr],
    ) -> Option<Ty> {
        // (`Array` is also a value: only a type of that name shadows it.)
        let shadowed = match self.module_get(&name.name) {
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
            // (`object` has no known properties: `{}`, as in TypeScript.)
            if t == Ty::AnyObject {
                return Ty::object(Vec::new());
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
                    match this.fields_of(m) {
                        Some(fields) => out.push(Ty::object(
                            fields.into_iter().map(|(n, ft)| (n, f(ft))).collect(),
                        )),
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
    match te {
        ast::TypeExpr::TypeOf(_) | ast::TypeExpr::TypeOfGeneric { .. } => true,
        ast::TypeExpr::Named(_) | ast::TypeExpr::Literal(..) | ast::TypeExpr::Internal(..) => false,
        ast::TypeExpr::Array(e, _)
        | ast::TypeExpr::ReadonlyArray(e, _)
        | ast::TypeExpr::KeyOf(e, _) => has_typeof(e),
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
        ast::TypeExpr::Mapped {
            keys,
            as_name,
            value,
            ..
        } => has_typeof(keys) || as_name.as_deref().is_some_and(has_typeof) || has_typeof(value),
        ast::TypeExpr::TemplateLiteral { types, .. } => types.iter().any(has_typeof),
        ast::TypeExpr::Infer { constraint, .. } => constraint.as_deref().is_some_and(has_typeof),
        ast::TypeExpr::Predicate(p) => p.ty.as_ref().is_some_and(has_typeof),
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
                    ast::MemberSig::Property { ty, .. } => collect_infer_vars(ty, out),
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
