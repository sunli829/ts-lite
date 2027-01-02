//! Functions synthesized as entries of itables.

use crate::{
    diagnostics::{names::setter, Span},
    hir,
    hir::{ExprKind, Place, Ty},
    types::{
        hir_build::mk,
        iface::conform::takes_all,
        signature::Signature,
        synth::{return_call, Params},
        Checker,
    },
};

/// The body of a getter of the field at `place`, of type `ty`.
fn read_field(place: Place, ty: Ty) -> Vec<hir::Stmt> {
    let read = mk(ExprKind::Load(place), ty, Span::default());
    vec![hir::Stmt::Return(Some(read))]
}

/// The body of a setter of the field at `place`, of `value`'s type.
fn write_field(place: Place, value: hir::Expr) -> Vec<hir::Stmt> {
    let ty = value.ty;
    let value = Box::new(value);
    let write = mk(ExprKind::Assign { place, value }, ty, Span::default());
    vec![hir::Stmt::Expr(write), hir::Stmt::Return(None)]
}

impl Checker<'_> {
    /// The parameters of a getter or a setter (of a value of type `ty`) of
    /// field `field` of `class`, and the field.
    fn field_accessor(
        &self,
        class: usize,
        field: usize,
        ty: Ty,
        is_setter: bool,
    ) -> (Params, Place) {
        let written = if is_setter { &[ty][..] } else { &[] };
        let params = Params::method(class, self.classes[class].ty, written);
        let place = Place::Field {
            object: Box::new(params.this()),
            class: hir::ClassId(class as u32),
            field: field as u32,
        };
        (params, place)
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
        let (entry, place) = self.field_accessor(class, field_idx, field_ty, is_setter);
        let (kind, ret, body) = if is_setter {
            ("set", Ty::Void, write_field(place, entry.arg(0)))
        } else {
            ("get", field_ty, read_field(place, field_ty))
        };
        let name = format!("{}.{kind}#{prop}", self.classes[class].name);
        let id = self.build_func(name, entry, ret, body, &[]);
        self.field_accessor_thunks.insert(key, id);
        id
    }

    /// The itable entry reading (or, `is_setter`, writing) field
    /// `field_idx` of `class`, of type `field_ty`, as interface property
    /// type `want`: the value converted at the property boundary. A
    /// written function whose result is wider than the field's has it
    /// narrowed as `as` does (`undefined` passes); `None` when a written
    /// value cannot be converted.
    pub(super) fn converting_field_thunk(
        &mut self,
        class: usize,
        prop: &str,
        field_idx: usize,
        field_ty: Ty,
        want: Ty,
        is_setter: bool,
    ) -> Option<hir::FuncId> {
        let kind = if is_setter { "cset" } else { "cget" };
        let key = (class, format!("{kind}#{prop}"), want);
        if let Some(&id) = self.opt_method_thunks.get(&key) {
            return Some(id);
        }
        let (entry, place) = self.field_accessor(class, field_idx, want, is_setter);
        let (ret, body) = if is_setter {
            let v = entry.arg(0);
            let value = if self.fn_field_converts(want, field_ty) {
                self.coerce(v, field_ty)
            } else if takes_all(want) || self.by_name_fits_deep(field_ty, want) {
                // Check a wider value before writing the narrower field.
                self.as_cast(v, field_ty, Span::default())
            } else if field_ty.within(want) {
                // (`false` for a field of type `true`: written, as in
                // JavaScript.)
                hir::Expr { ty: field_ty, ..v }
            } else if self.matched_field_retypes(field_ty, want) {
                // (An interface for a class of it, also in arrays: as an
                // `any` is.)
                let v = self.coerce(v, Ty::Any);
                self.as_cast(v, field_ty, Span::default())
            } else {
                self.fn_downcast(&v, field_ty, Span::default())?
            };
            (Ty::Void, write_field(place, value))
        } else {
            let load = mk(ExprKind::Load(place), field_ty, Span::default());
            // (Matched so, see `matched_field_retypes`.)
            let saved = std::mem::replace(&mut self.absent_ok, true);
            // (With a narrower result, `Checker::narrowed_ifaces`.)
            let (value, d) = self.speculate(|c| c.coerce(load.clone(), want));
            let value = if d.has_errors() {
                self.as_cast(load, want, Span::default())
            } else {
                value
            };
            self.absent_ok = saved;
            (want, vec![hir::Stmt::Return(Some(value))])
        };
        let name = format!("{}.{kind}#{prop}", self.classes[class].name);
        let id = self.build_func(name, entry, ret, body, &[]);
        self.opt_method_thunks.insert(key, id);
        Some(id)
    }

    /// The itable entry of interface method `name` of signature `want` for a
    /// class with a field or an accessor `name` whose value is a function
    /// (`Checker::function_member`): it calls that.
    pub(super) fn function_member_thunk(
        &mut self,
        class: usize,
        name: &str,
        want: &Signature,
    ) -> hir::FuncId {
        let key = (class, name.to_string(), want.clone());
        if let Some(&id) = self.function_member_thunks.get(&key) {
            return id;
        }
        let span = Span::default();
        let have = self.function_member(class, name).expect("a function");
        let params = Params::method(class, self.classes[class].ty, &want.params);
        let field = self.classes[class].field(name).map(|(i, f)| (i, f.ty));
        let function = match field {
            Some((i, ty)) => {
                let (_, place) = self.field_accessor(class, i, ty, false);
                mk(ExprKind::Load(place), ty, span)
            }
            None => {
                let get = self.classes[class].getter(name);
                let func = get.expect("an accessor").func;
                let ty = self.method_ret(func, span);
                let args = vec![params.this()];
                mk(ExprKind::Call { func, args }, ty, span)
            }
        };
        let args = self.method_args(&params, &have, want, None);
        let (_, args) = args.expect("a function that fits");
        let callee = Box::new(function);
        let call = mk(ExprKind::CallClosure { callee, args }, have.ret, span);
        let body = match self.return_converted(call.clone(), want.ret) {
            Some(body) => body,
            None => return_call(self.narrowed_result(call, want.ret), want.ret),
        };
        let fname = format!("{}.{name}", self.classes[class].name);
        let id = self.build_func(fname, params, want.ret, body, &[]);
        self.function_member_thunks.insert(key, id);
        id
    }

    /// The itable entry of interface setter `set#prop` for a class with
    /// only a getter of `prop` (or a function field a write cannot convert
    /// to): it throws a `TypeError`.
    pub(crate) fn no_setter_thunk(
        &mut self,
        class: usize,
        prop: &str,
        params: &[Ty],
    ) -> hir::FuncId {
        let key = (class, setter(prop), Ty::Void);
        if let Some(&id) = self.opt_method_thunks.get(&key) {
            return id;
        }
        // (As JavaScript names it: `x of #<C>`, literals' classes `Object`.)
        let cname = &self.classes[class].name;
        let cname = cname.rsplit('.').next().unwrap_or(cname);
        let cname = if cname.starts_with('#') || cname.is_empty() {
            "Object"
        } else {
            cname
        };
        let what = format!("{prop} of #<{cname}>");
        let fail = self.call_prelude_fn_hir(
            crate::types::prelude::PreludeFn::NoSetter,
            &[],
            vec![Self::str_const(&what, Span::default())],
            Span::default(),
        );
        let name = format!("{}.noset#{prop}", self.classes[class].name);
        let entry = Params::method(class, self.classes[class].ty, params);
        let body = vec![hir::Stmt::Expr(fail)];
        let id = self.build_func(name, entry, Ty::Void, body, &[]);
        self.opt_method_thunks.insert(key, id);
        id
    }

    /// A setter thunk for an optional property `prop` the class does not
    /// have, or one that checks what is written (`Checker::is_tag`): writes it
    /// by name, into the object's dynamic area (design doc
    /// 11.17). One for every class (its receiver is not used as a class).
    pub(super) fn dyn_setter_thunk(&mut self, class: usize, prop: &str, param: Ty) -> hir::FuncId {
        let key = (usize::MAX, setter(prop), param);
        if let Some(&id) = self.opt_method_thunks.get(&key) {
            return id;
        }
        let span = Span::default();
        let entry = Params::method(class, self.classes[class].ty, &[param]);
        let args = vec![entry.this(), Self::str_const(prop, span), entry.arg(0)];
        let write = self.any_prim(hir::InstPrim::ReflectSet, args, span);
        let body = vec![hir::Stmt::Expr(write)];
        let id = self.build_func(format!("dynset#{prop}"), entry, Ty::Void, body, &[]);
        self.opt_method_thunks.insert(key, id);
        id
    }

    /// Synthesizes (and caches) a getter thunk for an optional interface method
    /// `f?(...): R` on `class`: returns a bound closure if `class` implements
    /// method `f`, or `undefined` if omitted.
    pub(super) fn opt_method_getter_thunk(
        &mut self,
        class: usize,
        prop: &str,
        ret_ty: Ty,
    ) -> hir::FuncId {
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
        let span = Span::default();
        let entry = Params::method(class, self.classes[class].ty, &[]);
        let value = if let Some(m) = self.classes[class].method(prop).cloned() {
            let bound = self.bound_method(entry.this(), class, m.as_ref(), span);
            let (value, d) = self.speculate(|c| c.coerce(bound, ret_ty));
            match Signature::of(ret_ty.non_null()) {
                // (It fits as methods do, whose parameters may be of narrower
                // types: these are checked.)
                Some(want) if d.has_errors() => {
                    let func = self.method_thunk(class, &m, &want);
                    let params = Params::closure(ret_ty.non_null(), span);
                    let mut args = vec![params.captured(entry.this().ty)];
                    args.extend(params.args());
                    let call = mk(ExprKind::Call { func, args }, want.ret, span);
                    let body = return_call(call, want.ret);
                    let name = format!("<bound {prop}>");
                    let bound = self.build_closure(&name, params, entry.this(), body);
                    self.coerce(bound, ret_ty)
                }
                _ => value,
            }
        } else {
            // Read by name: the object's dynamic area may have it (a spread
            // of an `object` value, `Object.assign`; design doc 11.17),
            // `undefined` when it does not.
            let args = vec![entry.this(), Self::str_const(prop, span)];
            let read = self.any_prim(hir::InstPrim::ReflectProp, args, span);
            let (value, d) = self.speculate(|c| c.as_cast(read.clone(), ret_ty, span));
            if d.has_errors() {
                // (Of a type no value can be checked against: a `TypeError`
                // when it is there.)
                let absent = self.as_cast(read, Ty::Undefined, span);
                self.coerce(absent, ret_ty)
            } else {
                value
            }
        };
        let name = if omitted {
            format!("opt#{prop}")
        } else {
            format!("{}.opt#{prop}", self.classes[class].name)
        };
        let body = vec![hir::Stmt::Return(Some(value))];
        let id = self.build_func(name, entry, ret_ty, body, &[]);
        self.opt_method_thunks.insert(key, id);
        id
    }
}
