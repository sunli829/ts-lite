//! `as`, and values read by name at run time (design doc 11.17).

use tsl_diagnostics::{
    codes,
    names::{getter, method_field, MemberName},
    Diagnostic, Span,
};
use tsl_hir as hir;
use tsl_hir::{ExprKind, Ty};

use super::coerce::{literal_narrowing, same_value};
use crate::{hir_build::error_expr, Checker};

impl Checker<'_> {
    /// Opens (see `implicit_open`) the object types in `t`, the target of
    /// a conversion of an `any` value: in it, as array elements,
    /// dictionary values and union members, and in their properties.
    pub(super) fn open_dynamic_target(&mut self, t: Ty, seen: &mut Vec<Ty>) {
        for m in t.flat().members() {
            if m.is_nullish() || m.signature().is_some() || seen.contains(&m) {
                continue;
            }
            seen.push(m);
            if let Some(e) = m.elem() {
                self.open_dynamic_target(e, seen);
            } else if let Some(es) = m.tuple_fields() {
                for x in es {
                    self.open_dynamic_target(x, seen);
                }
            } else if let Some(v) = m.dict_value() {
                self.open_dynamic_target(v, seen);
            } else if m.is_structural() {
                if !self.opened_ifaces.contains(&m) {
                    self.opened_ifaces.push(m);
                }
                let members = self.members_of(m).unwrap_or_default();
                for f in &members.fields {
                    self.open_dynamic_target(f.1, seen);
                }
                for g in members.methods.iter().filter(|g| g.0.is_getter()) {
                    self.open_dynamic_target(g.2, seen);
                }
            }
        }
    }

    /// `x as T` emits no instructions (design doc 11.14): it is accepted only
    /// when the implicit conversion to `T` keeps the value as it is
    /// (identity, a literal to its base, a class upcast, an object to an
    /// interface, a reference into a union of references). Downcasts are
    /// written as narrowing; conversions as calls (`i32(x)`).
    pub(crate) fn as_cast(&mut self, x: hir::Expr, target: Ty, span: Span) -> hir::Expr {
        if x.ty == Ty::Error || target == Ty::Error {
            return error_expr(span);
        }
        if x.ty == target {
            return x;
        }
        let from = x.ty;
        // To literal types of the value's (`m[2] as "class" | "interface"`,
        // `Object.keys(o) as K[]`): the same representation, the values
        // are not checked (as in TypeScript).
        if literal_narrowing(from, target) {
            let mut x = x;
            x.ty = target;
            return x;
        }
        let mark = self.diags.len();
        let y = self.coerce(x.clone(), target);
        let converted = self.has_errors_since(mark);
        self.diags.truncate(mark);
        if !converted && same_value(&x, &y) {
            return y;
        }
        // A class instance as an object type with optional properties the
        // class does not declare (`err as { code?: string }`): they are
        // read from the object's dynamic area (design doc 11.17).
        if let Some(missing) = self.open_conversion(from, target) {
            let mut list = missing
                .iter()
                .take(4)
                .map(|n| format!("`{n}`"))
                .collect::<Vec<_>>()
                .join(", ");
            if missing.len() > 4 {
                list.push_str(&format!(" and {} more", missing.len() - 4));
            }
            if from.class().is_some() {
                self.perf(
                    codes::PERF_DYN_PROP,
                    format!(
                        "`{from}` does not declare {list} of `{target}`; read by name from the object at run time"
                    ),
                    span,
                    "declare the properties in the class, or narrow to a class that has them",
                );
            } else {
                self.perf(
                    codes::PERF_OPEN_IFACE,
                    format!(
                        "an object without {list} used as `{target}`: its properties are read by name at run time"
                    ),
                    span,
                    "build the object with all of its properties",
                );
            }
            if !self.opened_ifaces.contains(&target) {
                self.opened_ifaces.push(target);
            }
            let mut x = x;
            x.ty = target;
            return x;
        }
        // A downcast (`height as number` for `number | string | undefined`,
        // `data as string` for `unknown`, `animal as Dog`): checked at run
        // time, a `TypeError` when the value is not of the type (TypeScript
        // does not check).
        let downcast = from.is_dynamic()
            || target.members().iter().all(|&t| {
                from.members().iter().any(|&m| {
                    t == m
                        || t.lit_within(m)
                        || self.same_repr_subtype(t, m)
                        || self.upcasts_to(t, m)
                })
            });
        if downcast && !target.is_dynamic() {
            let (y, d) = self.speculate(|c| c.narrow_checked(x.clone(), target));
            let checked = |e: &hir::Expr| match &e.kind {
                ExprKind::CheckedCast(_) | ExprKind::NonNull(_) => true,
                ExprKind::UnboxValue(inner) => matches!(inner.kind, ExprKind::NonNull(_)),
                _ => false,
            };
            if !d.has_errors() && y.ty == target && checked(&y) {
                return y;
            }
        }
        if let Some(w) = self.fn_downcast(&x, target, span) {
            return w;
        }
        // `unknown` or `any` as a function type (`ctx.get(key) as () => T`):
        // as `any` is converted, through an adapter checking what it
        // returns (a value of `unknown` is one of `any`).
        if from.is_dynamic() && target.members().iter().any(|t| t.signature().is_some()) {
            let mut a = x.clone();
            a.ty = Ty::Any;
            let (y, d) = self.speculate(|c| c.coerce(a, target));
            if !d.has_errors() && y.ty == target {
                return y;
            }
        }
        // An object type as one with properties of narrower types (`items as
        // Item<"bold" | "italic">[]` for `Item<"bold" | "italic" | "link">[]`):
        // the target read by name, its properties checked when read.
        if let Some(opened) = self.struct_narrowing(from, target) {
            self.perf(
                codes::PERF_OPEN_IFACE,
                format!(
                    "`{from}` used as `{target}`: its properties are read by name at run time, checked when read"
                ),
                span,
                "build the objects with the narrower types",
            );
            for t in opened {
                if !self.opened_ifaces.contains(&t) {
                    self.opened_ifaces.push(t);
                }
            }
            let mut x = x;
            x.ty = target;
            return x;
        }
        // A union of object types as an object type some of its members
        // convert to (`row as { title: string }` for `{ week: number } |
        // { title: string; detail: string }`, as TypeScript allows): the
        // target read by name, its properties checked when read
        // (`undefined` for a member without them).
        if self.union_open(from, target) {
            self.perf(
                codes::PERF_OPEN_IFACE,
                format!("`{from}` used as `{target}`: its properties are read by name at run time"),
                span,
                "narrow the value first (`in`, a discriminant)",
            );
            if !self.opened_ifaces.contains(&target) {
                self.opened_ifaces.push(target);
            }
            let mut x = x;
            x.ty = target;
            return x;
        }
        let mut diag = Diagnostic::error(
            codes::TYPE_MISMATCH,
            format!("cannot convert `{from}` to `{target}` with `as`"),
        )
        .with_span(span)
        .with_note("`as` never converts the value: it changes the static type, or narrows to a type checked at run time (a union member, a subclass)");
        if !converted {
            diag = diag.with_help(format!(
                "the conversion changes the value's representation; write it out instead of `as` (e.g. `{target}(x)` for numbers), or assign to a `{target}` variable"
            ));
        } else if from.is_numeric() && target.is_numeric() {
            diag = diag.with_help(format!("convert numbers explicitly, e.g. `{target}(x)`"));
        } else if from.is_dynamic() || self.may_overlap(from, target.non_null()) {
            diag = diag.with_help("narrow the value instead, e.g. with `instanceof` or `typeof`");
        }
        self.diags.push(diag);
        error_expr(span)
    }

    /// Object type (or array of such, or with `null` / `undefined`)
    /// `target` when it has properties of object type `from` with narrower
    /// types (of their values, checked when read; object types and arrays
    /// of them likewise), or optional ones `from` lacks (`undefined`); the
    /// object types read by name. (`from` may have other properties.)
    fn struct_narrowing(&mut self, from: Ty, target: Ty) -> Option<Vec<Ty>> {
        let mut out = Vec::new();
        self.struct_narrowing_in(from, target, &mut out, &mut Vec::new())?;
        (!out.is_empty()).then_some(out)
    }

    fn struct_narrowing_in(
        &mut self,
        from: Ty,
        target: Ty,
        out: &mut Vec<Ty>,
        seen: &mut Vec<(Ty, Ty)>,
    ) -> Option<()> {
        if from == target {
            return Some(());
        }
        // (`null` / `undefined` pass through.)
        let (f, t) = (from.non_null(), target.non_null());
        if (f != from || t != target) && f != Ty::Never && t != Ty::Never {
            return self.struct_narrowing_in(f, t, out, seen);
        }
        if let (Some(f), Some(t)) = (from.elem(), target.elem()) {
            if from.is_readonly_array() && !target.is_readonly_array() {
                return None;
            }
            return self.struct_narrowing_in(f, t, out, seen);
        }
        if from.is_union() || target.is_union() || !from.is_structural() || !target.is_structural()
        {
            return None;
        }
        if from.elem().is_some()
            || target.elem().is_some()
            || from.tuple_array().is_some()
            || target.tuple_array().is_some()
        {
            return None;
        }
        if seen.contains(&(from, target)) {
            return Some(());
        }
        let have = self.members_of(from)?;
        let want = self.members_of(target)?;
        if want.ctor.is_some() || !want.generic.is_empty() {
            return None;
        }
        // (Properties, and accessors: the names of a class's somewhere.)
        let mut pairs = Vec::new();
        for (n, u, _) in &want.fields {
            match have.fields.iter().find(|f| f.0 == *n) {
                Some(f) => pairs.push((*u, f.1)),
                // (Lacking an optional one: read as `undefined`.)
                None if u.has_member(Ty::Undefined) && self.castable(*u) => {}
                None => return None,
            }
        }
        for (n, ps, r) in &want.methods {
            let m = have.methods.iter().find(|m| m.0 == *n)?;
            if n.is_getter() && ps.is_empty() && m.1.is_empty() {
                pairs.push((*r, m.2));
            } else if !(n.is_setter() && ps.len() == 1 && m.1.len() == 1 && *r == m.2) {
                return None;
            }
        }
        seen.push((from, target));
        let fits = pairs.into_iter().all(|(u, t)| {
            if u == t {
                return true;
            }
            // (A narrower union: `string | undefined` of `string | null |
            // undefined`.)
            let within = u.members().iter().all(|m| {
                t.members()
                    .iter()
                    .any(|n| m == n || m.lit_within(*n) || literal_narrowing(*n, *m))
            });
            if (within || u.lit_within(t) || literal_narrowing(t, u)) && self.castable(u) {
                return true;
            }
            self.struct_narrowing_in(t, u, out, seen).is_some()
        });
        seen.pop();
        if !fits {
            return None;
        }
        if !out.contains(&target) {
            out.push(target);
        }
        Some(())
    }

    /// A value of object type `from` used where object type or interface
    /// `target` is expected, `target` having optional properties `from`
    /// lacks (`{ stiffness: number }` for `{ stiffness?: number; mass?:
    /// number }`, as TypeScript allows): the value as it is, the missing
    /// properties read by name at run time (P2005, design doc 11.17).
    /// Properties holding such objects are checked the same way. `None`
    /// (and nothing reported) when it does not fit.
    pub(crate) fn implicit_open(
        &mut self,
        e: hir::Expr,
        target: Ty,
    ) -> Result<hir::Expr, hir::Expr> {
        crate::prof("implicit_open", || self.implicit_open_(e, target))
    }

    fn implicit_open_(&mut self, e: hir::Expr, target: Ty) -> Result<hir::Expr, hir::Expr> {
        if self.no_implicit_open {
            return Err(e);
        }
        let mut missing = Vec::new();
        let mut opened = Vec::new();
        if !self.open_fit(e.ty, target, &mut missing, &mut opened, 0) || opened.is_empty() {
            return Err(e);
        }
        let mut list = missing
            .iter()
            .take(4)
            .map(|n| format!("`{n}`"))
            .collect::<Vec<_>>()
            .join(", ");
        if missing.len() > 4 {
            list.push_str(&format!(" and {} more", missing.len() - 4));
        }
        let what = if missing.is_empty() {
            format!("an object of type `{}`", e.ty)
        } else {
            format!("an object without {list}")
        };
        self.perf(
            codes::PERF_OPEN_IFACE,
            format!("{what} used as `{target}`: its properties are read by name at run time"),
            e.span,
            "build the object with all of its properties",
        );
        for t in opened {
            if !self.opened_ifaces.contains(&t) {
                self.opened_ifaces.push(t);
            }
        }
        let mut e = e;
        e.ty = target;
        Ok(e)
    }

    /// Whether a value of type `from` can be used as `target` as it is,
    /// reading properties of object types it lacks by name (see
    /// `implicit_open`): those properties go to `missing`, the target
    /// types read that way to `opened`.
    pub(super) fn open_fit(
        &mut self,
        from: Ty,
        target: Ty,
        missing: &mut Vec<String>,
        opened: &mut Vec<Ty>,
        depth: u32,
    ) -> bool {
        if from == target || self.same_repr_subtype(from, target) {
            return true;
        }
        if depth > 16 {
            return false;
        }
        // (A union with a recursive alias among its members, `Item | null`
        // in `Item`'s definition: as the union of their members.)
        let (ff, tf) = (from.flat(), target.flat());
        if ff != from || tf != target {
            return self.open_fit(ff, tf, missing, opened, depth);
        }
        // `S | undefined` for `T | null | undefined`: `S` for `T`.
        if from.is_nullable() && target.is_nullable() && depth > 0 {
            let covered = from
                .members()
                .iter()
                .filter(|m| m.is_nullish())
                .all(|m| target.members().contains(m));
            if covered && from.non_null() != from {
                return self.open_fit(from.non_null(), target, missing, opened, depth);
            }
        }
        // A property of an object type for a dictionary (`nodes: { a:
        // string }` for `nodes?: Record<string, string> | null`): read by
        // name, so copied into a dictionary when read.
        if depth > 0 && matches!(from.kind_ref(), hir::TyKind::Object(_)) {
            if let Some(v) = Self::dict_member(target).and_then(|d| d.dict_value()) {
                let methods = self.members_of(from).map(|m| m.methods.clone());
                // (Accessor pairs too: a name used for an accessor anywhere is
                // one on every object type.)
                return methods.is_some_and(|ms| ms.iter().all(|m| m.0.is_accessor()))
                    && self
                        .fields_of(from)
                        .is_some_and(|fs| fs.iter().all(|(_, t)| self.can_coerce_to(*t, v)));
            }
        }
        // Arrays of such objects (`J[]` for `DocNode[]`), their elements
        // read as the target's (written ones checked, as for any array
        // used as one of a supertype's); a `readonly` one passed as such.
        // (A tuple of them too, and of `string | T[]` the array type.)
        if depth > 0 || target.is_readonly_array() {
            let from_arr = from.tuple_array().unwrap_or(from);
            let tn = target.non_null();
            let tarr = match tn
                .members()
                .into_iter()
                .filter(|m| m.elem().is_some())
                .collect::<Vec<_>>()[..]
            {
                [t] if tn.is_union() && from_arr.elem().is_some() => t,
                _ => tn,
            };
            if let (Some(a), Some(b)) = (from_arr.elem(), tarr.elem()) {
                if tarr.is_union() {
                    return false;
                }
                let same_kind = !from_arr.is_readonly_array() || tarr.is_readonly_array();
                return same_kind
                    && a.members().iter().all(|m| m.is_structural())
                    && self.open_fit(a, b, missing, opened, depth + 1);
            }
        }
        // A function of another signature (fewer parameters, a wider
        // result, as TypeScript allows): read by name, so adapted when read.
        if depth > 0 && self.fn_field_converts(from, target) {
            return true;
        }
        // A property's value of another type (`number` for `number |
        // string`): read by name, so converted when read.
        if depth > 0
            && from != Ty::AnyObject
            && from.dict_value().is_none()
            && from.members().iter().all(|m| !m.is_structural())
        {
            return self.can_coerce_to(from, target);
        }
        // (For a union: each member a member of it, or fitting its one
        // object type, `false | { borderWidth: number }` for `ViewStyle |
        // false | null`.)
        // (Or, for a union of object types, `{ translateX: AV } | { rotate:
        // AV }` for `{ translateX: number | AN } | { rotate: ... } | ...`,
        // the one of them it fits.)
        if from.is_union() && target.is_union() {
            let to = target.members();
            return from.members().into_iter().all(|m| {
                if to.contains(&m) || to.iter().any(|t| m.lit_within(*t)) {
                    return true;
                }
                if m.is_nullish() {
                    return false;
                }
                if target.is_nullable() {
                    return self.open_fit(m, target, missing, opened, depth + 1);
                }
                self.open_fit_one(m, &to, missing, opened, depth + 1)
            });
        }
        if from.is_structural() && !target.is_nullable() && target.is_union() {
            let to = target.members();
            if to.iter().all(|t| t.is_structural() && t.elem().is_none()) {
                return self.open_fit_one(from, &to, missing, opened, depth + 1);
            }
        }
        // `S | undefined` (an optional property) holding an `S`.
        if target.is_nullable() && !from.is_nullable() {
            let mut rest: Vec<Ty> = target
                .members()
                .into_iter()
                .filter(|m| !m.is_nullish())
                .collect();
            // (Of `StyleProp<TextStyle>`, `TextStyle | false |
            // RecursiveArray<…>`, the object type, for an object.)
            // (An `object`: the one object type it fits.)
            if rest.len() > 1 && (from == Ty::AnyObject || from.dict_value().is_some()) {
                return self.open_fit_one(from, &rest, missing, opened, depth + 1);
            }
            if rest.len() > 1 && from.is_structural() && from.elem().is_none() {
                rest.retain(|m| {
                    m.is_structural() && m.elem().is_none() && m.tuple_array().is_none()
                });
            }
            // (Of several object types, the one it fits: `{ label }` for
            // `{ type: "separator" } | { label?; … } | null`.)
            return match rest[..] {
                [t] => self.open_fit(from, t, missing, opened, depth + 1),
                [_, _, ..] if from.is_structural() && from.elem().is_none() => {
                    self.open_fit_one(from, &rest, missing, opened, depth + 1)
                }
                _ => false,
            };
        }
        // A union of such values: each member fits.
        if from.is_union() && !target.is_union() {
            return from
                .members()
                .into_iter()
                .all(|m| !m.is_nullish() && self.open_fit(m, target, missing, opened, depth + 1));
        }
        // An `object` for an object type whose properties are all optional
        // (`() => object` for `() => InputStyle`, as TypeScript allows): all
        // of them read by name.
        // (A dictionary too, `{ position: "absolute", ...style }` with
        // `style: Record<string, number>` for `ViewStyle`: as TypeScript,
        // which does not hold its values against optional properties, its
        // entries checked when read.)
        if from.dict_value().is_some() && target.is_structural() && target.elem().is_none() {
            let Some(want) = self.members_of(target) else {
                return false;
            };
            let fits = !want.fields.is_empty()
                && want.methods.iter().all(|m| {
                    m.0.is_setter()
                        || (m.0.is_getter() && m.2.has_member(Ty::Undefined) && self.castable(m.2))
                })
                && want
                    .fields
                    .clone()
                    .iter()
                    .all(|f| f.1.has_member(Ty::Undefined) && self.castable(f.1));
            if !fits {
                return false;
            }
            missing.extend(want.fields.iter().map(|f| f.0.clone()));
            if !opened.contains(&target) {
                opened.push(target);
            }
            return true;
        }
        if from == Ty::AnyObject && target.is_structural() && target.elem().is_none() {
            let Some(want) = self.members_of(target) else {
                return false;
            };
            // (Accessor names are a class's somewhere: `get#n` / `set#n`.)
            let optional = want
                .fields
                .iter()
                .all(|f| f.1.has_member(Ty::Undefined) && self.castable(f.1))
                && want.methods.iter().all(|m| {
                    m.0.is_setter()
                        || (m.0.is_getter() && m.2.has_member(Ty::Undefined) && self.castable(m.2))
                });
            if !optional || want.fields.is_empty() {
                return false;
            }
            missing.extend(want.fields.iter().map(|f| f.0.clone()));
            if !opened.contains(&target) {
                opened.push(target);
            }
            return true;
        }
        // (An interface value too: its object, whatever its class, read by
        // name where the target's itable is missing.)
        // (Or an object literal's class, one with accessors.)
        let anonymous = self
            .class_index(from)
            .is_some_and(|c| self.classes[c].anonymous);
        if !(from.is_structural() || anonymous) || !target.is_structural() {
            return false;
        }
        if self.structural_mismatch(from, target) == Some(None) {
            return true;
        }
        // (Recursive types, `content?: J[]` for `content?: DocNode[]`: fits
        // when the rest does.)
        if self.open_fit_assumed.contains(&(from, target)) {
            return true;
        }
        self.open_fit_assumed.push((from, target));
        let fits = self.open_fit_members(from, target, anonymous, missing, opened, depth);
        self.open_fit_assumed.pop();
        fits
    }

    /// Whether `from` fits exactly one of the object types `to` (see
    /// `open_fit`).
    fn open_fit_one(
        &mut self,
        from: Ty,
        to: &[Ty],
        missing: &mut Vec<String>,
        opened: &mut Vec<Ty>,
        depth: u32,
    ) -> bool {
        let mut found = None;
        for &t in to
            .iter()
            .filter(|t| t.is_structural() && t.elem().is_none())
        {
            let (mut mi, mut op) = (missing.clone(), opened.clone());
            if self.open_fit(from, t, &mut mi, &mut op, depth) {
                if found.is_some() {
                    return false;
                }
                found = Some((mi, op));
            }
        }
        match found {
            Some((mi, op)) => {
                *missing = mi;
                *opened = op;
                true
            }
            None => false,
        }
    }

    /// [`Self::open_fit`] of object types `from` and `target`, by their
    /// members.
    fn open_fit_members(
        &mut self,
        from: Ty,
        target: Ty,
        anonymous: bool,
        missing: &mut Vec<String>,
        opened: &mut Vec<Ty>,
        depth: u32,
    ) -> bool {
        let have = match self.members_of(from) {
            Some(m) => Some(m),
            None if anonymous => self.class_members(from).map(std::rc::Rc::new),
            None => None,
        };
        let (Some(have), Some(want)) = (have, self.members_of(target)) else {
            return false;
        };
        if want.ctor.is_some() || !want.generic.is_empty() {
            return false;
        }
        let mut lacks = Vec::new();
        for (n, u, _) in &want.fields {
            let g = getter(n);
            let have_ty = have
                .fields
                .iter()
                .find(|f| f.0 == *n)
                .map(|f| f.1)
                .or_else(|| have.methods.iter().find(|m| m.0 == g).map(|m| m.2))
                // (An object literal's getter: the function in its hidden
                // field `get#n#fn`.)
                .or_else(|| {
                    let lit = method_field(&g);
                    have.fields
                        .iter()
                        .find(|f| f.0 == lit)
                        .and_then(|f| f.1.signature())
                        .filter(|(ps, _)| ps.is_empty())
                        .map(|(_, r)| r)
                });
            match have_ty {
                Some(t) => {
                    if !self.open_fit(t, *u, missing, opened, depth + 1) {
                        return false;
                    }
                }
                // (`unknown` / `any` hold `undefined` too: `dragValue?:
                // unknown`.)
                None if u.has_member(Ty::Undefined) || matches!(*u, Ty::Unknown | Ty::Any) => {
                    lacks.push(n.clone())
                }
                None => return false,
            }
        }
        for (n, params, ret) in &want.methods {
            if have
                .methods
                .iter()
                .any(|m| m.0 == *n && m.1 == *params && m.2 == *ret)
            {
                continue;
            }
            let Some(prop) = n.accessor_of() else {
                return false;
            };
            let is_getter = n.is_getter();
            let want_ty = if is_getter {
                *ret
            } else {
                match params.first() {
                    Some(&p) => p,
                    None => return false,
                }
            };
            // A property `from` has (as a field or an accessor): its value
            // fits (written values are checked when written).
            let have_ty = have
                .fields
                .iter()
                .find(|f| f.0 == prop)
                .map(|f| f.1)
                .or_else(|| {
                    let g = getter(prop);
                    have.methods.iter().find(|m| m.0 == g).map(|m| m.2)
                });
            if let Some(t) = have_ty {
                if is_getter && !self.open_fit(t, want_ty, missing, opened, depth + 1) {
                    return false;
                }
                continue;
            }
            if !want_ty.has_member(Ty::Undefined) {
                return false;
            }
            if !lacks.iter().any(|l| l == prop) {
                lacks.push(prop.to_string());
            }
        }
        // (Without an itable for `target`, all of its properties are read
        // by name: values of types that can be checked, or functions that
        // `from` holds in fields of fitting types or lacks; see
        // `hir::Iface::field_classes`.)
        // (A property of an object type is a field of its objects' class;
        // a class's own accessor, or an object literal's getter, is not.)
        let from_class = self
            .class_index(from)
            .filter(|&c| !self.classes[c].anonymous);
        let fn_ok = |c: &Self, n: &str, u: Ty| {
            let g = getter(n);
            let accessor = from_class.is_some_and(|k| c.has_accessor(k, n))
                || have.fields.iter().any(|f| f.0 == method_field(&g));
            let have_ty = have
                .fields
                .iter()
                .find(|f| f.0 == n)
                .map(|f| f.1)
                .or_else(|| have.methods.iter().find(|m| m.0 == g).map(|m| m.2));
            crate::iface::conform::fn_like(u)
                && !accessor
                && have_ty.is_none_or(|t| c.fn_field_fits(t, u))
        };
        // (A function of another signature, `fn_field_converts`: its class
        // is not among those holding the property's type, so it is read by
        // name and adapted, `hir::Iface::field_adapters`.)
        let fn_converts = |c: &mut Self, n: &str, u: Ty| {
            let g = getter(n);
            let have_ty = have
                .fields
                .iter()
                .find(|f| f.0 == n)
                .map(|f| f.1)
                .or_else(|| have.methods.iter().find(|m| m.0 == g).map(|m| m.2));
            have_ty.is_some_and(|t| c.fn_field_converts(t, u))
        };
        // (A property `from` lacks reads as `undefined` whatever its type:
        // a value of a type that cannot be checked found there at run time
        // is an error. One that is a function or another value, `boolean |
        // (() => boolean)`, is adapted whatever `from` holds.)
        let lacked = |n: &str| lacks.iter().any(|l| l == n);
        let readable = want.fields.iter().all(|f| {
            self.castable(f.1)
                || fn_ok(self, &f.0, f.1)
                || lacked(&f.0)
                || self.value_or_fn(f.1)
                || fn_converts(self, &f.0, f.1)
        }) && want.methods.iter().all(|m| match m.0.getter_of() {
            Some(p) => {
                self.castable(m.2)
                    || fn_ok(self, p, m.2)
                    || lacked(p)
                    || self.value_or_fn(m.2)
                    || fn_converts(self, p, m.2)
            }
            None => true,
        });
        if !readable {
            return false;
        }
        missing.extend(lacks);
        if !opened.contains(&target) {
            opened.push(target);
        }
        true
    }

    /// Whether `from as target` reads `target` by name: `from` a union of
    /// object types (no `null` / `undefined`), some member converting to
    /// the object type `target`, whose properties can be checked when read.
    fn union_open(&mut self, from: Ty, target: Ty) -> bool {
        if !from.is_union() || from.is_nullable() || !target.is_structural() {
            return false;
        }
        let members = from.members();
        if !members
            .iter()
            .all(|m| m.is_structural() || self.class_index(*m).is_some())
        {
            return false;
        }
        let Some(want) = self.members_of(target) else {
            return false;
        };
        let readable = want.fields.iter().all(|f| self.castable(f.1))
            && want
                .methods
                .iter()
                .all(|m| m.0.is_setter() || (m.0.is_getter() && self.castable(m.2)));
        readable && members.iter().any(|m| self.can_coerce_to(*m, target))
    }

    /// The optional properties of object type `target` that class type
    /// `from` does not declare, when it matches `target` otherwise (as in
    /// TypeScript, where such a class is assignable to `target`); `None`
    /// when it does not match or declares them all.
    fn open_conversion(&mut self, from: Ty, target: Ty) -> Option<Vec<String>> {
        // An object type whose properties the target has (`{} as T`): the
        // target's other properties, required ones included.
        if matches!(from.kind_ref(), tsl_hir::TyKind::Object(_)) && target.is_structural() {
            let have = self.members_of(from)?;
            let want = self.members_of(target)?;
            let fits = have.fields.iter().all(|(n, t, _)| {
                want.fields
                    .iter()
                    .any(|(m, u, _)| m == n && (u == t || self.same_repr_subtype(*u, *t)))
            });
            if !fits {
                return None;
            }
            let missing: Vec<String> = want
                .fields
                .iter()
                .filter(|(n, _, _)| !have.fields.iter().any(|f| f.0 == *n))
                .map(|f| f.0.clone())
                .chain(
                    want.methods
                        .iter()
                        .map(|m| m.0.getter_of().unwrap_or(&m.0).to_string()),
                )
                .collect();
            return (!missing.is_empty()).then_some(missing);
        }
        // A dictionary as an object type of properties of its values' type
        // (`Object.fromEntries(..) as Record<Id, string>`): every property
        // is read by name, from the dictionary.
        if let Some(v) = from.dict_value() {
            if !target.is_structural() {
                return None;
            }
            let want = self.members_of(target)?;
            if !want.methods.is_empty() || want.fields.is_empty() {
                return None;
            }
            let fits = want.fields.iter().all(|(_, u, _)| {
                *u == v || self.same_repr_subtype(v, *u) || self.can_coerce_to(v, *u)
            });
            return fits.then(|| want.fields.iter().map(|f| f.0.clone()).collect());
        }
        let class = self.class_index(from)?;
        if !target.is_structural() || self.classes[class].is_abstract {
            return None;
        }
        let mut rest = (*self.members_of(target)?).clone();
        let mut missing = Vec::new();
        let declares = |c: &Self, n: &str| {
            c.classes[class].field(n).is_some()
                || c.classes[class].method(n).is_some()
                || c.classes[class].method(&getter(n)).is_some()
        };
        rest.fields.retain(|(n, t, _)| {
            let optional = t.has_member(Ty::Undefined) || matches!(*t, Ty::Unknown | Ty::Any);
            if declares(self, n) || !optional {
                return true;
            }
            missing.push(n.clone());
            false
        });
        rest.methods.retain(|(n, _, r)| {
            let Some(prop) = n.accessor_of() else {
                return true;
            };
            if declares(self, prop) || !r.has_member(Ty::Undefined) {
                return true;
            }
            if n.is_getter() && r.non_null().signature().is_none() {
                missing.push(prop.to_string());
                return false;
            }
            true
        });
        if missing.is_empty() || self.class_mismatch(class, &rest).is_some() {
            return None;
        }
        Some(missing)
    }

    /// Whether a value of type `src` may also be a `target` (a checked
    /// `as` can succeed): a union with such a member, a class and one of
    /// its subclasses, or an interface or object type and a class or
    /// another such type.
    fn may_overlap(&self, src: Ty, target: Ty) -> bool {
        if src.is_union() {
            return src
                .members()
                .iter()
                .any(|m| *m == target || self.may_overlap(*m, target));
        }
        match (self.class_index(src), self.class_index(target)) {
            (Some(a), Some(b)) => self.is_subclass(b, a),
            (_, b) if src.is_structural() => b.is_some() || target.is_structural(),
            _ => false,
        }
    }

    /// Whether a function value of type `have` (a field's type) is, as it
    /// is, a value of function type `want` (read by name without a check).
    pub(crate) fn fn_field_fits(&self, have: Ty, want: Ty) -> bool {
        have == want || have == want.non_null() || self.same_repr_subtype(have, want)
    }

    /// Whether an `any` value can be checked and converted to `t`.
    pub(crate) fn castable(&self, t: Ty) -> bool {
        self.castable_in(t, &mut Vec::new())
    }

    /// [`Self::castable`]; `seen` the array types being checked (a
    /// recursive type, `type R = (T | R)[]`, is castable when the rest of
    /// it is: its elements checked against it).
    fn castable_in(&self, t: Ty, seen: &mut Vec<Ty>) -> bool {
        let simple = |t: Ty| {
            t.is_numeric()
                || t == Ty::Bool
                || t == Ty::Str
                || self.class_index(t).is_some()
                || t.is_structural()
        };
        if t.is_nullish() || simple(t) || t.is_literal() {
            return true;
        }
        if let Some(e) = t.elem() {
            if seen.contains(&t) {
                return true;
            }
            seen.push(t);
            let ok = e.is_dynamic() || self.castable_in(e, seen);
            seen.pop();
            return ok;
        }
        if let Some(v) = t.dict_value() {
            if seen.contains(&t) {
                return true;
            }
            seen.push(t);
            let ok = v.is_dynamic() || self.castable_in(v, seen);
            seen.pop();
            return ok;
        }
        // (A union of such types; see `cast_target_of` in `tsl-mir`.)
        // (Of the members of a recursive alias among its members, `Item |
        // null` in `Item`'s definition.)
        let t = t.flat();
        t.is_union()
            && !t.is_dynamic()
            && t.members()
                .into_iter()
                .all(|m| !m.is_union() && self.castable_in(m, seen))
    }
}
