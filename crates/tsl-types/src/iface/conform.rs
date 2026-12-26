//! Whether a type may be used as an interface or object type.

use tsl_diagnostics::{
    codes,
    map::HashSet,
    names::{getter, MemberName},
    Diagnostic, Span,
};
use tsl_hir as hir;
use tsl_hir::{ExprKind, Ty};

use super::Members;
use crate::{prof, Binding, Checker};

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
        .any(|f| f.0 == name || f.0.method_of() == Some(name))
        || m.methods
            .iter()
            .any(|x| x.0 == name || x.0.accessor_of() == Some(name))
}

/// A member of an interface, by its index.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Slot {
    Field(usize),
    Method(usize),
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

/// Whether `t` is a function type, or one with `null` / `undefined`.
pub(crate) fn fn_like(t: Ty) -> bool {
    let fns: Vec<Ty> = t
        .members()
        .into_iter()
        .filter(|m| !m.is_nullish())
        .collect();
    !fns.is_empty() && fns.iter().all(|m| m.signature().is_some())
}

impl Checker<'_> {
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
        !d.has_errors() && y.ty == to && crate::expr::coerce::same_value(&x, &y)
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

    pub(super) fn has_member_named(&self, class: usize, name: &str) -> bool {
        self.classes[class]
            .methods
            .iter()
            .any(|m| m.name == name || m.name.accessor_of() == Some(name))
    }

    /// Why class `class` does not structurally match `members`, if it
    /// does not.
    pub(crate) fn class_mismatch(&mut self, class: usize, members: &Members) -> Option<String> {
        self.class_mismatch_of(class, members, None)
    }

    /// [`Checker::class_mismatch`], with only the fields and methods `only`
    /// of `members` (all of them when `None`).
    pub(super) fn class_mismatch_of(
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
            if let Some(prop) = name.getter_of() {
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
            if let Some(prop) = name.setter_of() {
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
                if self.classes[class].method(&getter(prop)).is_some() {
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
                        let params_ok =
                            fps.len() <= params.len() && self.params_accept(&fps, params);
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
                            || (name.is_getter()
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
                    if name.is_setter()
                        && m.1.len() == 1
                        && params.len() == 1
                        && fn_like(m.1[0])
                        && fn_like(params[0]) => {}
                Some(_) => return Some(format!("method `{name}` has a different signature")),
                None => {
                    // A function-valued property for a method (`{ set: (v:
                    // T) => void }` as `{ set(v: T): void }`), as TypeScript
                    // allows; see `class_mismatch`.
                    let getter = getter(name);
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
                            && self.params_accept(&fps, params);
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

    /// Whether a value of type `from` may be used where `to` (an
    /// interface-like type) is expected; the reason when it may not.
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
                    let Some(p) = n.getter_of() else {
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
                    let (p, t) = match (n.getter_of(), n.setter_of()) {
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
                        .find(|m| m.0 == getter(p))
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
                if let Some(prop) = name.accessor_of() {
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

    /// Whether property type `t`, which cannot be checked at run time, is
    /// one of functions, or of values and one function type (`boolean | (()
    /// => boolean)`): read by name from an object that may hold another
    /// type of value, it is adapted (see `hir::Iface::field_adapters`).
    pub(super) fn read_by_adapter(&self, t: Ty) -> bool {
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
}
