//! Whether a type may be used as an interface or object type.

use super::{CtorSig, Members};
use crate::{
    diagnostics::{
        codes,
        map::HashSet,
        names::{getter, MemberName, NEW_MEMBER},
        Diagnostic, Span,
    },
    hir,
    hir::{ExprKind, Ty},
    syntax::ast,
    types::{class::MethodInfo, prof, signature::Signature, Binding, Checker},
};

/// Whether an interface field of type `t` may be missing from a class
/// (an optional property, as [`required_names`] has it).
pub(crate) fn optional_field(t: Ty) -> bool {
    t.has_member(Ty::Undefined)
}

/// Any stored value can be read as `unknown` or `any`. Unlike `Ty::within`,
/// this does not imply that the interface and field share a representation.
fn fits_unknown(have: Ty, want: Ty) -> bool {
    takes_all(want) && have.is_value()
}

/// Whether a property of type `t` holds any value.
pub(super) fn takes_all(t: Ty) -> bool {
    matches!(t, Ty::Unknown | Ty::Any)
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
    /// Its getter.
    Get,
    /// Its setter.
    Set,
}

/// Whether `t` is a function type, or one with `null` / `undefined`.
pub(crate) fn fn_like(t: Ty) -> bool {
    let fns = || t.members().into_iter().filter(|m| !m.is_nullish());
    fns().next().is_some() && fns().all(|m| m.signature().is_some())
}

/// Whether the method of an iterable named `name` gives its iterator.
pub(crate) fn gives_iterator(name: &str) -> bool {
    matches!(name, "@@iterator" | "@@asyncIterator")
}

/// What [`Checker::signature_fits`] finds out: whether the first signature
/// stands for the second, of the method of a class when it has default
/// values.
/// The last: also with a narrower result (`Checker::narrowed_ifaces`), and
/// whether they are of iterator methods (`Checker::iterates`).
pub(crate) type FitKey = (
    Signature,
    Signature,
    Option<(usize, hir::FuncId)>,
    [bool; 2],
);

/// The signature of the functions of type `t`.
fn signature_of(t: Ty) -> Option<Signature> {
    Signature::of(t)
}

/// Why something does not match: a message, but where only whether it does is
/// asked.
macro_rules! why {
    ($checker:expr, $($t:tt)*) => {
        if $checker.quiet_mismatch || $checker.trial {
            String::new()
        } else {
            format!($($t)*)
        }
    };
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
        !d.has_errors() && y.ty == to && crate::types::expr::coerce::same_value(&x, &y)
    }

    /// Whether the values of a property of type `have` are ones of `want` as
    /// they are (a class of an interface: properties are covariant). What is
    /// written to one is then checked.
    pub(super) fn field_retypes(&mut self, have: Ty, want: Ty) -> bool {
        if !have.is_reference() || !want.is_reference() {
            return false;
        }
        // (A type with a property of itself.)
        if self.by_name_stack.contains(&(have, want)) {
            return true;
        }
        self.by_name_stack.push((have, want));
        let saved = std::mem::replace(&mut self.no_implicit_open, true);
        let fits = have.members().into_iter().all(|m| {
            self.elem_upcasts(m, want, &mut Vec::new())
                || (self.array_view(m, want)).is_some_and(|(_, opened)| opened.is_empty())
        });
        self.no_implicit_open = saved;
        self.by_name_stack.pop();
        fits
    }

    /// [`Checker::field_retypes`] for a class matched with an interface
    /// already (`Checker::itable_classes`), so with optional properties
    /// absent.
    pub(super) fn matched_field_retypes(&mut self, have: Ty, want: Ty) -> bool {
        let saved = std::mem::replace(&mut self.absent_ok, true);
        let retypes = self.field_retypes(have, want);
        self.absent_ok = saved;
        retypes
    }

    /// Whether a field of class `class`, which matches an interface of
    /// `members`, holds functions of another signature than the
    /// interface's: read by name and adapted (`hir::Iface::field_adapters`),
    /// so the interface has to be open.
    pub(super) fn adapts_fn_field(&mut self, class: usize, members: &Members) -> bool {
        members.fields.iter().any(|(name, want, _)| {
            let have = self.classes[class].field(name).map(|(_, f)| f.ty);
            have.is_some_and(|have| {
                have != *want
                    && fn_like(have)
                    && fn_like(*want)
                    && !have.within(*want)
                    && !self.field_retypes(have, *want)
                    && !by_name_fits(have, *want)
            })
        })
    }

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

    /// Whether class `class` has a method or accessor named `name`.
    pub(crate) fn has_member_named(&self, class: usize, name: &str) -> bool {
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
        self.settle_fields(class);
        if let Some(wc) = &members.ctor {
            if !wc.is_abstract && self.classes[class].method(NEW_MEMBER).is_none() {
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
                    match self.classes[class].field(name).map(|(_, f)| f.seen_ty()) {
                        Some(fty) if self.field_type_fits(fty, *ty, FieldUse::Field) => {}
                        Some(fty) if self.fn_field_narrows(fty, *ty) => {}
                        Some(fty) => {
                            return Some(why!(
                                self,
                                "field `{name}` has type `{fty}`, but `{ty}` is required"
                            ))
                        }
                        // An optional property the class does not have (`{
                        // opacity: 0.5 }` as a `ViewStyle`): read by name, so
                        // `undefined`, or what was written through the
                        // interface (the itable has no field for it, see
                        // `hir::ITable::fields`).
                        None if self.absent_ok
                            && optional_field(*ty)
                            && !self.has_member_named(class, name) => {}
                        // (An accessor of the class: read and written by
                        // name, as the itable has no field for it.)
                        None if self
                            .class_getter_type(class, name)
                            .is_some_and(|t| self.field_type_fits(t, *ty, FieldUse::Get)) => {}
                        // (A method for an optional function property, read by
                        // name too.)
                        None if self.absent_ok
                            && optional_field(*ty)
                            && self.class_method_for(class, name, *ty) => {}
                        None => return Some(why!(self, "field `{name}` is missing")),
                    }
                    continue;
                }
            };
            let (name, params, ret) = &members.methods[i];
            if let Some(m) = self.classes[class].method(name) {
                // (As most do.)
                let func = &self.funcs[m.func.0 as usize];
                if m.owner == class
                    && name != NEW_MEMBER
                    && func.ret == Some(*ret)
                    && func.params == *params
                    && self.func_shape(m.func).rest == members.rest_methods.contains(name)
                {
                    continue;
                }
                let m = m.clone();
                if !self.method_fits(class, &m, &members.implementation_signature(i)) {
                    return Some(why!(self, "method `{name}` has a different signature"));
                }
                continue;
            }
            if let Some(prop) = name.getter_of() {
                if let Some((_, f)) = self.classes[class].field(prop) {
                    let fty = f.ty;
                    // (A function of another signature: converted as it is
                    // read, see `converting_field_thunk`.)
                    if self.field_type_fits(fty, *ret, FieldUse::Get)
                        || self.fn_field_narrows(fty, *ret)
                    {
                        continue;
                    }
                    return Some(why!(
                        self,
                        "field `{prop}` has type `{fty}`, but `{ret}` is required"
                    ));
                }
                // A property whose value is a function, `f: (...) => R`, or an
                // optional method, `f?(...): R`: a method `f` of the class
                // with matching signature, or omitted when optional.
                if let Some(want) = signature_of(ret.non_null()) {
                    if let Some(m) = self.classes[class].method(prop).cloned() {
                        if self.method_fits(class, &m, &want) {
                            continue;
                        }
                        return Some(why!(self, "method `{prop}` has a different signature"));
                    }
                    if ret.is_nullable() {
                        continue;
                    }
                }
                // An optional property it does not have: read by name, from
                // the dynamic area (see `opt_method_getter_thunk`).
                if self.absent_ok && optional_field(*ret) && !self.has_member_named(class, prop) {
                    continue;
                }
                return Some(why!(self, "property `{prop}` is missing"));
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
                    return Some(why!(
                        self,
                        "field `{prop}` has type `{}`, but `{}` is required",
                        fty,
                        params.first().copied().unwrap_or(Ty::Error)
                    ));
                }
                // A getter without a setter (as TypeScript allows): writes
                // through the interface throw a `TypeError`, as in
                // JavaScript's strict mode.
                // (Or a method for a property whose value is a function.)
                if self.has_member_named(class, prop) {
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
                return Some(why!(
                    self,
                    "property `{prop}` is read-only or missing a setter"
                ));
            }
            if name == NEW_MEMBER {
                return Some(
                    "cannot assign an abstract class to a concrete constructor type".into(),
                );
            }
            // A function-valued property for a method (`{ set: (v: T) =>
            // void }` as `{ set(v: T): void }`, as TypeScript allows).
            if let Some(have) = self.function_member(class, name) {
                if self.signature_fits(&have, &members.signature(i), None) {
                    continue;
                }
                return Some(why!(self, "method `{name}` has a different signature"));
            }
            return Some(why!(self, "method `{name}` is missing"));
        }
        for (name, decl, si, _) in &members.generic {
            if let Some(why) = self.generic_mismatch(class, name, (*decl, *si)) {
                return Some(why!(self, "{why}"));
            }
        }
        None
    }

    /// Whether a function property of type `have` is used as one of type
    /// `want` with a narrower result (`Checker::narrowed_ifaces`).
    fn fn_field_narrows(&mut self, have: Ty, want: Ty) -> bool {
        if !self.narrow_results || !fn_like(have) || !fn_like(want) {
            return false;
        }
        self.narrow_results = false;
        let narrows = self.result_narrows(have, want);
        self.narrow_results = true;
        narrows
    }

    /// The type of `class`'s getter `name`.
    pub(crate) fn class_getter_type(&mut self, class: usize, name: &str) -> Option<Ty> {
        let func = self.classes[class].getter(name)?.func;
        Some(self.method_ret(func, Span::default()))
    }

    /// The signature of the function that field or accessor `name` of
    /// `class` always has.
    pub(super) fn function_member(&mut self, class: usize, name: &str) -> Option<Signature> {
        let field = self.classes[class].field(name).map(|(_, f)| f.ty);
        let ty = match field {
            Some(ty) => ty,
            None => self.class_getter_type(class, name)?,
        };
        Signature::of(ty)
    }

    /// Whether method `m` of `class` stands for an interface's of signature
    /// `want`, as TypeScript allows: called as it is, or through a function
    /// converting its arguments and result (`Checker::method_thunk`).
    fn method_fits(&mut self, class: usize, m: &MethodInfo, want: &Signature) -> bool {
        let mut have = self.func_signature(m.func);
        if m.name == NEW_MEMBER {
            if !self.covariant_ctor_ret(have.ret, want.ret) {
                return false;
            }
            have.ret = want.ret;
        }
        have.ret = self.method_ret_of(class, m, have.ret);
        let defaulted = self.defaulted(m.func).contains(&true);
        self.iterates = gives_iterator(&m.name);
        let fits = self.signature_fits(&have, want, defaulted.then_some((class, m)));
        self.iterates = false;
        fits
    }

    /// Whether a method of signature `have` stands for one of signature
    /// `want`: the one of a class, or any without default values.
    pub(super) fn signature_fits(
        &mut self,
        have: &Signature,
        want: &Signature,
        method: Option<(usize, &MethodInfo)>,
    ) -> bool {
        if have == want {
            return true;
        }
        // (Not those of the types in the signatures.)
        let narrow = std::mem::take(&mut self.narrow_results);
        let iterates = std::mem::take(&mut self.iterates);
        let fits = self.signature_fits_(have, want, method, [narrow, iterates]);
        self.narrow_results = narrow;
        fits
    }

    fn signature_fits_(
        &mut self,
        have: &Signature,
        want: &Signature,
        method: Option<(usize, &MethodInfo)>,
        results: [bool; 2],
    ) -> bool {
        let key = (
            have.clone(),
            want.clone(),
            method.map(|(c, m)| (c, m.func)),
            results,
        );
        if let Some(fits) = self.signature_fits.get(&key) {
            // (Matching classes to an interface uses none.)
            let fits = fits.clone();
            if let Some(read) = fits.as_ref().filter(|_| !self.quiet_mismatch) {
                self.open_ifaces_of(read);
            }
            return fits.is_some();
        }
        // (A signature naming the interface or class being matched.)
        if self.fit_trials.contains(&key) {
            return true;
        }
        self.fit_trials.push(key);
        let opened = self.opened_ifaces.len();
        let fits = self.signature_converts(have, want, method, results);
        // (The object types the conversions read by name.)
        let read = self.opened_ifaces[opened..].to_vec();
        if self.quiet_mismatch || !fits {
            self.opened_ifaces.truncate(opened);
        }
        let key = self.fit_trials.pop().expect("the trial");
        // (Inside another trial it may assume a pair to fit.)
        if !fits || self.fit_trials.is_empty() {
            self.signature_fits.insert(key, fits.then_some(read));
        }
        fits
    }

    /// Whether a class field of type `have` is the interface member of type
    /// `want` it is matched with by name.
    fn field_type_fits(&mut self, have: Ty, want: Ty, used: FieldUse) -> bool {
        if have == want || fits_unknown(have, want) {
            return true;
        }
        let key = (have, want, used, self.absent_ok);
        if let Some(&fits) = self.field_fits.as_ref().and_then(|m| m.get(&key)) {
            return fits;
        }
        let fits = match used {
            // (Of another representation, `number` for `number |
            // undefined`: read by name too. So is a function of another
            // signature, and adapted, see `adapts_fn_field`.)
            FieldUse::Field => {
                have.within(want)
                    || self.field_retypes(have, want)
                    || self.absent_ok
                        && (self.by_name_fits_deep(have, want)
                            || self.fn_field_converts(have, want))
            }
            // (A function of another signature: converted as it is read, see
            // `converting_field_thunk`.)
            // (Of a literal type, `true` for `boolean`: read as it is.)
            FieldUse::Get => {
                have.within(want)
                    || self.fn_field_converts(have, want)
                    || self.field_retypes(have, want)
                    || self.absent_ok && self.by_name_fits_deep(have, want)
            }
            // (Of a wider type, `number | undefined` for `number`: a write
            // converts as `as` does, see `converting_field_thunk`. A function
            // field of another signature: a write converts the value, or
            // throws a `TypeError` when it cannot; TypeScript does not check
            // writes. Of a literal type: as for `any`, see
            // `converting_field_thunk`.)
            FieldUse::Set => {
                have.within(want)
                    || self.field_retypes(have, want)
                    || self.absent_ok && self.by_name_fits_deep(have, want)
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

    /// Which of the properties `have` does not fit the index signature of
    /// `want` (those it does not declare are of its type), if one does not.
    fn index_mismatch(&mut self, have: Vec<(String, Ty)>, want: &Members) -> Option<String> {
        let value = want.index?;
        let declared =
            |n: &str| want.property(n).is_some() || want.methods.iter().any(|m| m.0 == n);
        for (name, t) in have {
            let pair = (t, value);
            if declared(&name) || self.index_fits_assumed.contains(&pair) {
                continue;
            }
            self.index_fits_assumed.push(pair);
            let fits = self.can_coerce_to(t, value);
            self.index_fits_assumed.pop();
            if !fits {
                return Some(why!(
                        self,
                    "property `{name}` has type `{t}`, but `{value}` is required by the index signature"
                ));
            }
        }
        None
    }

    /// Why `class` does not match the index signature of `want`, if it does
    /// not.
    fn class_index_mismatch(&mut self, class: usize, want: &Members) -> Option<String> {
        let value = want.index.filter(|v| !v.is_dynamic())?;
        let info = &self.classes[class];
        if self.is_prelude_class(class) {
            let alone = want.fields.is_empty() && want.methods.is_empty();
            return (alone && info.index.is_none())
                .then(|| why!(self, "an index signature of type `{value}` is missing"));
        }
        let public = |f: &&crate::types::class::FieldInfo| !f.name.contains('#');
        let fields = info.fields.iter().filter(public);
        let have = fields.map(|f| (f.name.clone(), f.seen_ty())).collect();
        self.index_mismatch(have, want)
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
            let signature = |c: &CtorSig| Signature {
                params: c.params.clone(),
                rest: c.rest,
                ret: wc.ret,
            };
            if !self.covariant_ctor_ret(hc.ret, wc.ret)
                || !self.signature_fits(&signature(hc), &signature(wc), None)
            {
                return Some("construct signature does not match".into());
            }
        }
        for (name, ty, _) in &want.fields {
            match have.property(name) {
                Some(t) if fits_unknown(t, *ty) || t.within(*ty) => {}
                // (An object type, array or function for `object`: the same
                // reference.)
                Some(t) if self.is_any_of(t, *ty) => {}
                Some(t) if self.field_retypes(t, *ty) => {}
                Some(t) => {
                    return Some(why!(
                        self,
                        "property `{name}` has type `{t}`, but `{ty}` is required"
                    ))
                }
                None if self.has_method_for(have, name, *ty) => {}
                None => return Some(why!(self, "property `{name}` is missing")),
            }
        }
        let others = have.fields.iter().map(|f| (f.0.clone(), f.1));
        let others = others.chain(have.index.map(|t| ("[key: string]".to_string(), t)));
        if let Some(why) = self.index_mismatch(others.collect(), want) {
            return Some(why);
        }
        for (i, (name, params, ret)) in want.methods.iter().enumerate() {
            let k = have.methods.iter().position(|m| &m.0 == name);
            // An accessor's: a field too.
            let property = name.accessor_of().and_then(|p| match k {
                Some(k) => Some((have.methods[k].1.first().copied(), have.methods[k].2)),
                None => {
                    let t = have.fields.iter().find(|f| f.0 == p)?.1;
                    Some((params.first().map(|_| t), t))
                }
            });
            if let Some((have_param, have_ret)) = property {
                // (A function-valued property of another signature
                // converts, see `class_mismatch`.)
                let fits = match (have_param, params.first()) {
                    (None, None) => {
                        have_ret == *ret
                            || fits_unknown(have_ret, *ret)
                            || self.same_repr_subtype(have_ret, *ret)
                            || self.field_retypes(have_ret, *ret)
                            || self.fn_field_converts(have_ret, *ret)
                    }
                    (Some(h), Some(&w)) => {
                        h == w
                            || fits_unknown(h, w)
                            || self.same_repr_subtype(w, h)
                            || self.field_retypes(h, w)
                            || fn_like(h) && fn_like(w)
                    }
                    _ => false,
                };
                if !fits {
                    return Some(why!(self, "method `{name}` has a different signature"));
                }
                continue;
            }
            // (A function property a method of its name stands for.)
            if let Some(p) = name.accessor_of() {
                let ty = if name.is_getter() {
                    Some(*ret)
                } else {
                    params.first().copied()
                };
                if ty.is_some_and(|t| self.has_method_for(have, p, t)) {
                    continue;
                }
                // (Only a getter: a write throws, as in `class_mismatch`.)
                if name.is_setter() && have.property(p).is_some() {
                    continue;
                }
            }
            match k {
                // (Matched above.)
                Some(_) if name == NEW_MEMBER => {}
                Some(k) => {
                    if !self.signature_fits(&have.signature(k), &want.signature(i), None) {
                        return Some(why!(self, "method `{name}` has a different signature"));
                    }
                }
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
                            && self.params_accept(fps, params);
                        if ok {
                            continue;
                        }
                        return Some(why!(self, "method `{name}` has a different signature"));
                    }
                    return Some(why!(self, "method `{name}` is missing"));
                }
            }
        }
        for (name, _, _, n) in &want.generic {
            match have.generic.iter().find(|g| &g.0 == name) {
                Some(g) if g.3 == *n => {}
                Some(_) => {
                    return Some(why!(
                        self,
                        "generic method `{name}` has a different number of type parameters"
                    ))
                }
                None => return Some(why!(self, "generic method `{name}` is missing")),
            }
        }
        None
    }

    /// Whether `class` has a method `name` for a property of the function type
    /// `want`.
    fn class_method_for(&mut self, class: usize, name: &str, want: Ty) -> bool {
        let method = self.classes[class].method(name).cloned();
        method
            .zip(signature_of(want.non_null()))
            .is_some_and(|(m, want)| self.method_fits(class, &m, &want))
    }

    /// Whether `have` has a method `name` for a property of the function
    /// type `want`.
    fn has_method_for(&mut self, have: &Members, name: &str, want: Ty) -> bool {
        let method = have.methods.iter().position(|m| m.0 == name);
        method
            .zip(signature_of(want.non_null()))
            .is_some_and(|(i, want)| self.signature_fits(&have.signature(i), &want, None))
    }

    /// [`Checker::structural_mismatch`] for a conversion: optional
    /// properties of `to` that `from`'s objects lack, or have in another
    /// representation, are read and written by name (their itables have
    /// no field for them, see `hir::ITable::fields`).
    pub(crate) fn conversion_mismatch(&mut self, from: Ty, to: Ty) -> Option<Option<String>> {
        let saved = std::mem::replace(&mut self.absent_ok, true);
        let out = self.structural_mismatch(from, to);
        self.absent_ok = saved;
        if out == Some(None) {
            self.note_iterable_as(from, to);
        }
        out
    }

    /// Whether a value of type `from` may be used where `to` (an
    /// interface-like type) is expected; the reason when it may not.
    pub(crate) fn structural_mismatch(&mut self, from: Ty, to: Ty) -> Option<Option<String>> {
        let mismatch = prof("structural_mismatch", || {
            self.structural_mismatch_(from, to)
        });
        let tuples = from.is_tuple() && to.is_tuple();
        if mismatch == Some(None)
            && tuples
            && from.tuple_array().is_some() != to.tuple_array().is_some()
        {
            return Some(Some("their elements are stored in different ways".into()));
        }
        mismatch
    }

    fn structural_mismatch_(&mut self, from: Ty, to: Ty) -> Option<Option<String>> {
        let want = self.members_of(to)?;
        // (`{}`, whose values are used for nothing, is any object.)
        if want.is_nothing() && from != Ty::AnyObject && self.is_non_primitive(from) {
            return Some(None);
        }
        match (from.is_tuple(), to.is_tuple()) {
            (false, true) => return Some(Some(why!(self, "`{from}` is not a tuple"))),
            // (One stored as an array is an array for its methods.)
            (true, false) => {
                if let Some(array) = from.tuple_array() {
                    return self.builtin_mismatch(array, &want);
                }
            }
            _ => {}
        }
        if let Some(class) = self.class_index(from) {
            let mismatch = self.class_mismatch(class, &want);
            let mismatch = mismatch.or_else(|| self.class_index_mismatch(class, &want));
            if self.absent_ok
                && mismatch.is_none()
                && (!self.classes[class].anonymous || self.adapts_fn_field(class, &want))
            {
                self.partial_uses.insert((class, to));
            }
            return Some(mismatch);
        }
        if let Some(have) = self.members_of(from) {
            // An object type (an object literal's) without optional
            // properties of `to`: they are read by name (as in
            // `class_mismatch`, its objects' itables have no field for them).
            if self.absent_ok && matches!(from.kind(), hir::TyKind::Object(..)) {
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
                        .find(|m| m.0.getter_of() == Some(p))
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
        Some(Some(why!(self, "`{from}` is not an object type")))
    }

    /// Why a value of built-in type `from` (a string or an array, see
    /// [`crate::types::proto::is_builtin_impl`]) does not match `members`, if
    /// it does not (`None` when `from` is no such type). Its methods are the
    /// functions given to its prototype; it has no fields.
    pub(crate) fn builtin_mismatch(
        &mut self,
        from: Ty,
        members: &Members,
    ) -> Option<Option<String>> {
        if !crate::types::proto::is_builtin_impl(from) {
            return None;
        }
        if members.ctor.is_some() {
            return Some(Some(why!(self, "`{from}` is not a constructor")));
        }
        if members.index.is_some() && members.fields.is_empty() && members.methods.is_empty() {
            return Some(Some("an index signature is missing".into()));
        }
        if let Some((name, _, _)) = members.fields.first() {
            return Some(Some(why!(
                self,
                "property `{name}` of `{from}` cannot be read through an interface"
            )));
        }
        if let Some((name, ..)) = members.generic.first() {
            return Some(Some(why!(self, "generic method `{name}` is missing")));
        }
        for (name, params, ret) in &members.methods {
            if self.builtin_entry(from, name, params, *ret).is_some() {
                continue;
            }
            let named = name.accessor_of().unwrap_or(name);
            return Some(Some(if self.has_builtin_method(from, named) {
                why!(self, "method `{named}` has a different signature")
            } else if name.is_accessor() {
                why!(self, "property `{named}` is missing")
            } else {
                why!(self, "method `{name}` is missing")
            }));
        }
        Some(None)
    }

    /// Whether property type `t`, which cannot be checked at run time, is
    /// one of functions, or of values and one function type (`boolean | (()
    /// => boolean)`): read by name from an object that may hold another
    /// type of value, it is adapted (see `hir::Iface::field_adapters`).
    pub(crate) fn read_by_adapter(&self, t: Ty) -> bool {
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
            // (Those of functions' variables: where they are declared.)
            if !self.captures_known(idx) {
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
                let ty = match self.type_get(&i.name) {
                    // (`then` alone: the prelude's is `Promise`.)
                    Some(Binding::Alias(a))
                        if i.name == "PromiseLike"
                            && a < self.module.items.len()
                            && self.prelude_get("PromiseLike") == Some(Binding::Alias(a)) =>
                    {
                        let class = &self.classes[idx];
                        let generic = class.generic_methods.iter().any(|m| m.name == "then");
                        if class.method("then").is_none() && !generic {
                            let name =
                                crate::types::classval::short_class_name(&self.classes[idx].name)
                                    .to_string();
                            self.error(
                                codes::TYPE_MISMATCH,
                                format!(
                                    "class `{name}` does not implement interface `PromiseLike`"
                                ),
                                i.span,
                            );
                        }
                        continue;
                    }
                    Some(Binding::Interface(k)) if self.ifaces[k].type_params.is_empty() => {
                        self.ifaces[k].ty
                    }
                    // A generic interface: its instance, with the class's
                    // type parameters bound.
                    Some(Binding::Interface(k)) => {
                        if args.is_empty()
                            && !crate::types::all_defaulted(&self.ifaces[k].type_params)
                        {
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
                    // Another object type: an alias, `Partial<T>`.
                    _ => {
                        let named = if args.is_empty() {
                            ast::TypeExpr::Named(i.clone())
                        } else {
                            ast::TypeExpr::Generic {
                                name: i.clone(),
                                args: args.clone(),
                                span: i.span,
                            }
                        };
                        let ty = self.with_type_env(&env, |this| this.resolve_type(&named));
                        // (`Record<string, V>`: the members have such values,
                        // as its own index signature says.)
                        if ty == Ty::Error || ty.dict_value().is_some() {
                            continue;
                        }
                        ty
                    }
                };
                let members = self.members_of(ty);
                let members = members.or_else(|| self.class_members(ty).map(std::rc::Rc::new));
                let Some(members) = members else {
                    self.error(
                        codes::NOT_A_CLASS,
                        format!("`{}` is not an interface", i.name),
                        i.span,
                    );
                    continue;
                };
                // (Its optional properties may be left out.)
                let saved = std::mem::replace(&mut self.absent_ok, true);
                let mismatch = self.class_mismatch(idx, &members);
                self.absent_ok = saved;
                if let Some(reason) = mismatch {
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
