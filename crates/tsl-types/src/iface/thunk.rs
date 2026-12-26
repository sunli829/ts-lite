//! Functions synthesized as entries of itables.

use tsl_diagnostics::{names::setter, Span};
use tsl_hir as hir;
use tsl_hir::{ExprKind, Place, Ty};

use crate::{
    hir_build::mk,
    synth::{return_call, Params},
    Checker,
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
    /// Synthesizes (and caches) the itable entry for class method `method`
    /// taking fewer parameters than interface parameters `params`: it takes
    /// them all and calls the method with the leading ones.
    pub(super) fn fewer_params_thunk(
        &mut self,
        class: usize,
        method: hir::FuncId,
        params: &[Ty],
        ret: Ty,
    ) -> hir::FuncId {
        let key = (method, params.to_vec(), ret);
        if let Some(&id) = self.fewer_params_thunks.get(&key) {
            return id;
        }
        let entry = Params::method(class, self.classes[class].ty, params);
        let n_used = self.funcs[method.0 as usize].params.len();
        let mut args = vec![entry.this()];
        args.extend((0..n_used).map(|i| entry.arg(i)));
        let call = ExprKind::Call { func: method, args };
        let body = return_call(mk(call, ret, Span::default()), ret);
        let name = format!("{}#fewer", self.funcs[method.0 as usize].name);
        let id = self.build_func(name, entry, ret, body, &[]);
        self.fewer_params_thunks.insert(key, id);
        id
    }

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
    /// `field_idx` of `class`, of function type `field_ty`, as interface
    /// property type `want`: the value converted (a function adapter). A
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
            } else if self.by_name_fits_deep(field_ty, want) {
                // (`number | undefined` for `number`: as `as` converts.)
                self.as_cast(v, field_ty, Span::default())
            } else {
                self.fn_downcast(&v, field_ty, Span::default())?
            };
            (Ty::Void, write_field(place, value))
        } else {
            let load = mk(ExprKind::Load(place), field_ty, Span::default());
            let value = self.coerce(load, want);
            (want, vec![hir::Stmt::Return(Some(value))])
        };
        let name = format!("{}.{kind}#{prop}", self.classes[class].name);
        let id = self.build_func(name, entry, ret, body, &[]);
        self.opt_method_thunks.insert(key, id);
        Some(id)
    }

    /// The itable entry of interface setter `set#prop` for a class with
    /// only a getter of `prop` (or a function field a write cannot convert
    /// to): it throws a `TypeError`.
    pub(super) fn no_setter_thunk(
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
            crate::prelude::PreludeFn::NoSetter,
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
    /// have: writes it by name, into the object's dynamic area (design doc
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
            let fty = ret_ty.non_null();
            let closure = ExprKind::Closure {
                func: self.bound_adapter(class, &m, fty, span),
                captures: vec![entry.this()],
            };
            self.coerce(mk(closure, fty, span), ret_ty)
        } else if !(self.castable(ret_ty) && self.cast_ifaces_known(ret_ty)) {
            // (Of a type an `any` value cannot be checked against now: as
            // if absent.)
            mk(ExprKind::Const(hir::Const::Undefined), ret_ty, span)
        } else {
            // Read by name: the object's dynamic area may have it (a spread
            // of an `object` value, `Object.assign`; design doc 11.17),
            // `undefined` when it does not.
            let args = vec![entry.this(), Self::str_const(prop, span)];
            let read = self.any_prim(hir::InstPrim::ReflectProp, args, span);
            self.as_cast(read, ret_ty, span)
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
