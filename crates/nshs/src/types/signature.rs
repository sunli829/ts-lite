//! Functions called with another signature than their own.
//!
//! A function used where another function type is expected, a method
//! overriding one with another signature, and a method standing for an
//! interface's: each is called by a function built here, taking the
//! arguments as the caller passes them. It converts them to the parameters'
//! types, leaves out those the function does not take, passes `undefined`
//! (or the default values) for those not given, and converts the result.

use crate::{
    diagnostics::{map::HashSet, Span},
    hir::{self as hir, ExprKind, FuncId, Ty},
    types::{
        class::MethodInfo,
        defaults::Given,
        hir_build::mk,
        iface::conform::gives_iterator,
        prelude::{PreludeClass, PreludeFn},
        synth::{return_call, Params},
        Checker,
    },
};

/// How many parameters a function has before its rest parameter, and
/// whether it has one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Shape {
    pub fixed: usize,
    pub rest: bool,
}

impl Shape {
    pub fn new(params: usize, rest: bool) -> Shape {
        let fixed = params - rest as usize;
        Shape { fixed, rest }
    }
}

/// A function type or a method's signature: its last parameter is the array
/// of the rest arguments when `rest`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Signature {
    pub params: Vec<Ty>,
    pub rest: bool,
    pub ret: Ty,
}

impl Signature {
    pub fn of(fty: Ty) -> Option<Signature> {
        let (params, ret) = fty.signature()?;
        Some(Signature {
            params: params.to_vec(),
            rest: fty.has_rest(),
            ret,
        })
    }

    fn shape(&self) -> Shape {
        Shape::new(self.params.len(), self.rest)
    }
}

/// What the parameters of a function called take.
pub(crate) struct Callee<'a> {
    pub params: &'a [Ty],
    pub rest: bool,
    /// The parameters with default values.
    pub defaults: Vec<bool>,
    /// Whether its parameters may be of narrower types than the arguments,
    /// as TypeScript allows of methods: these are checked.
    pub bivariant: bool,
}

/// What an adapter of a function type is made for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum AdapterSite {
    /// Any function of the type.
    Any,
    /// The closures of one function.
    Function(FuncId),
    /// What is read at a place in the source.
    Place(Span),
}

/// What a caller passes.
#[derive(Clone, Copy)]
pub(crate) struct Passed {
    pub shape: Shape,
    /// The arguments given, when not all (see [`Given::maybe`]).
    pub given: Option<Given>,
}

pub(crate) fn may_be_undefined(t: Ty) -> bool {
    t.has_member(Ty::Undefined) || t.is_dynamic()
}

pub(crate) fn accepts_undefined(t: Ty) -> bool {
    t.is_nullable() || t.is_dynamic()
}

/// Whether one of the arguments of `f`, a method or a closure, is a callback.
fn takes_callback(f: &hir::Function) -> bool {
    let is_callback = |t: Ty| {
        let mut members = t.members().into_iter();
        members.any(|m| m.signature().is_some() && !m.is_structural())
    };
    let given = f.params.iter().skip(1);
    given
        .into_iter()
        .any(|p| is_callback(f.locals[p.0 as usize].ty))
}

impl Checker<'_> {
    /// Whether the last parameter of `f` is a rest parameter.
    pub(crate) fn func_shape(&self, f: FuncId) -> Shape {
        let params = self.funcs[f.0 as usize].params.len();
        let rest = match self.declared_shape(f) {
            // (Of a function built here.)
            (0, _) => self.rest_methods.contains(&f),
            (declared, rest) => declared == params && rest,
        };
        Shape::new(params, rest)
    }

    /// The signature of method or function `f`, checked if its result is
    /// inferred.
    pub(crate) fn func_signature(&mut self, f: FuncId) -> Signature {
        if self.funcs[f.0 as usize].ret.is_none() {
            self.ensure_checked(f, None);
        }
        let info = &self.funcs[f.0 as usize];
        Signature {
            params: info.params.clone(),
            rest: self.func_shape(f).rest,
            ret: info.ret.unwrap_or(Ty::Error),
        }
    }

    /// The type of a function value of parameters `params`, the last a rest
    /// parameter with `rest`: one that is a tuple is its elements one by one
    /// (see `spread_rest_tuple`). Also that tuple.
    pub(crate) fn value_type(mut params: Vec<Ty>, ret: Ty, rest: bool) -> (Ty, Option<Ty>) {
        let tuple = params
            .last()
            .copied()
            .filter(|t| rest && t.elem().is_none());
        match tuple.and_then(crate::types::typeops::tuple_elems) {
            Some(elems) => {
                params.pop();
                params.extend(elems);
                (Ty::func(params, ret), tuple)
            }
            None => (Ty::func_rest(params, ret, rest), None),
        }
    }

    /// The arguments `args` of such a function as those of the one it calls:
    /// its last ones in the `tuple`.
    pub(crate) fn with_tuple(
        &mut self,
        mut args: Vec<hir::Expr>,
        tuple: Option<Ty>,
        span: Span,
    ) -> Vec<hir::Expr> {
        if let Some((tuple, elems)) =
            tuple.and_then(|t| Some((t, crate::types::typeops::tuple_elems(t)?)))
        {
            let last = args.split_off(args.len() - elems.len());
            let values = last.into_iter().enumerate();
            let values = values.map(|(i, a)| (i.to_string(), a)).collect();
            let mut made = self.shape_object(tuple, values, &[""; 0], span);
            if let Some(n) = tuple.tuple_required().filter(|n| *n < elems.len()) {
                made = self.without_missing(made, n);
            }
            args.push(made);
        }
        args
    }

    /// The parameters of `f` with default values.
    pub(crate) fn defaulted(&self, f: FuncId) -> Vec<bool> {
        let decls = self.param_decls(f);
        decls.iter().map(|p| p.default.is_some()).collect()
    }

    /// The signature of `f` used as a value, and what its calls pass: a
    /// parameter with a default value takes `undefined`.
    pub(crate) fn value_params(&mut self, f: FuncId) -> (Vec<Ty>, Given) {
        let shape = self.func_shape(f);
        let mut given = Given::first(shape.fixed);
        let defaulted = self.defaulted(f);
        let defaulted = defaulted.iter().take(shape.fixed.min(64)).enumerate();
        for (i, _) in defaulted.filter(|(_, d)| **d) {
            given.set_maybe(i);
        }
        let params = self.given_params(f, Some(given));
        let decls = self.owned_params(f);
        if decls.len() == params.len() {
            self.note_required(
                &params,
                crate::syntax::ast::required_params(&decls),
                shape.rest,
            );
        }
        (params, given)
    }

    /// `f`, or what calls it for the arguments `given`.
    pub(crate) fn given_callee(&mut self, f: FuncId, given: Given) -> FuncId {
        if given == Given::first(self.func_shape(f).fixed) {
            f
        } else {
            self.filler(f, given, f)
        }
    }

    /// The arguments of `callee` out of those `params` of a function called
    /// with `passed`, and which of them are given. `None` when they do not
    /// fit.
    pub(crate) fn passed_args(
        &mut self,
        params: &Params,
        passed: Passed,
        callee: &Callee,
    ) -> Option<(Given, Vec<hir::Expr>)> {
        let own = Shape::new(callee.params.len(), callee.rest);
        let from = passed.shape;
        let count = passed.given.map_or(from.fixed, |g| g.count);
        let has_default = |i: usize| callee.defaults.get(i) == Some(&true);
        let mut given = Given::first(0);
        let mut args = Vec::new();
        for (i, &ty) in callee.params[..own.fixed].iter().enumerate() {
            let arg = if i < count {
                params.arg(i)
            } else if from.rest {
                self.rest_item(params.arg(count), i - count)
            } else {
                break;
            };
            let may_lack = passed.given.is_some_and(|g| g.maybe(i)) && !accepts_undefined(ty);
            let ty = if may_lack || has_default(i) && may_be_undefined(arg.ty) {
                given.set_maybe(i);
                Ty::union([ty, Ty::Undefined])
            } else {
                ty
            };
            args.push(self.pass_as(arg, ty, callee.bivariant || i >= count)?);
        }
        given.count = args.len();
        let omitted = given.count..own.fixed;
        let optional = |i: usize| accepts_undefined(callee.params[i]) && !has_default(i);
        if omitted.clone().all(optional) {
            args.extend(callee.params[omitted].iter().map(|&t| {
                let undefined = ExprKind::Const(hir::Const::Undefined);
                mk(undefined, t, Span::default())
            }));
            given.count = own.fixed;
        }
        if own.rest {
            let array = callee.params[own.fixed];
            args.push(self.passed_rest(params, count, from.rest, own.fixed, array)?);
        }
        Some((given, args))
    }

    /// The rest arguments, an `array`, of a function with `fixed` parameters
    /// before them, out of those `params` of a function called with `count`
    /// arguments and, when `more`, the array of the rest.
    fn passed_rest(
        &mut self,
        params: &Params,
        count: usize,
        more: bool,
        fixed: usize,
        array: Ty,
    ) -> Option<hir::Expr> {
        let elem = array.elem()?;
        let mut items = Vec::new();
        // (How many of them are not optional, up to the last that is not.)
        let mut least = 0;
        for i in fixed..count {
            let arg = params.arg(i);
            if !accepts_undefined(arg.ty) {
                least = i + 1 - fixed;
            }
            items.push(self.pass_as(arg, elem, false)?);
        }
        let optional = items.len() > least;
        let span = Span::default();
        let first = mk(ExprKind::ArrayLit(items), array, span);
        if !more && optional {
            let args = vec![
                first,
                mk(
                    ExprKind::Const(hir::Const::F64(least as f64)),
                    Ty::F64,
                    span,
                ),
            ];
            return Some(self.call_prelude_fn_hir(PreludeFn::RestGiven, &[elem], args, span));
        }
        if !more {
            return Some(first);
        }
        let mut rest = params.arg(count);
        let from = rest.ty.elem()?;
        if fixed > count {
            let skipped = mk(
                ExprKind::Const(hir::Const::F64((fixed - count) as f64)),
                Ty::F64,
                span,
            );
            let args = vec![rest, skipped];
            rest = self.call_prelude_fn_hir(PreludeFn::RestFrom, &[from], args, span);
        }
        // (`...any[]` as `...string[]`: each checked.)
        if from == Ty::Any && !elem.is_dynamic() {
            rest = self.coerce(rest, Ty::Any);
        }
        let rest = self.pass_as(rest, array, false)?;
        if fixed >= count {
            return Some(rest);
        }
        Some(self.call_prelude_fn_hir(PreludeFn::RestWith, &[elem], vec![first, rest], span))
    }

    /// Element `i` of `rest`, `undefined` when it has none.
    fn rest_item(&mut self, rest: hir::Expr, i: usize) -> hir::Expr {
        let span = rest.span;
        let elem = rest.ty.elem().unwrap_or(Ty::Error);
        let index = mk(ExprKind::Const(hir::Const::F64(i as f64)), Ty::F64, span);
        let args = vec![rest, index];
        self.call_prelude_fn_hir(PreludeFn::RestItem, &[elem], args, span)
    }

    /// `arg`, passed to a parameter of type `ty`: converted, or, when it may
    /// be of another type (`checked`, or an `any`), checked at run time.
    pub(crate) fn pass_as(
        &mut self,
        mut arg: hir::Expr,
        ty: Ty,
        checked: bool,
    ) -> Option<hir::Expr> {
        if arg.ty == ty || self.same_repr_subtype(arg.ty, ty) {
            arg.ty = ty;
            return Some(arg);
        }
        if arg.ty.is_dynamic() && !ty.is_dynamic() && (checked || arg.ty == Ty::Any) {
            let (y, d) = self.speculate(|c| c.cast_dynamic(arg, ty));
            return (!d.has_errors()).then_some(y);
        }
        let (y, d) = self.speculate(|c| c.coerce(arg.clone(), ty));
        if !d.has_errors() {
            return Some(y);
        }
        let narrower = checked && !arg.ty.is_dynamic() && self.can_coerce_to(ty, arg.ty);
        if !narrower {
            return None;
        }
        let span = arg.span;
        let (y, d) = self.speculate(|c| c.as_cast(arg, ty, span));
        (!d.has_errors()).then_some(y)
    }

    /// The body of a function returning the result of `call` as a `ret`.
    pub(crate) fn return_converted(&mut self, call: hir::Expr, ret: Ty) -> Option<Vec<hir::Stmt>> {
        if ret == Ty::Void || call.ty == ret {
            return Some(return_call(call, ret));
        }
        if ret == Ty::Never || call.ty == Ty::Never {
            // (It returning is an error, as the end of the function is.)
            return Some(vec![hir::Stmt::Expr(call)]);
        }
        let span = call.span;
        if matches!(call.ty, Ty::Void | Ty::Undefined) {
            if !may_be_undefined(ret) {
                return None;
            }
            let undefined = mk(ExprKind::Const(hir::Const::Undefined), Ty::Undefined, span);
            // (`object` is dynamic, and has no `undefined`.)
            let (value, d) = self.speculate(|c| c.coerce(undefined, ret));
            return (!d.has_errors())
                .then(|| vec![hir::Stmt::Expr(call), hir::Stmt::Return(Some(value))]);
        }
        let (value, d) = self.speculate(|c| c.convert_result(call, ret));
        (!d.has_errors() && value.ty == ret).then(|| return_call(value, ret))
    }

    /// [`Checker::return_converted`], for the iterator method of an iterable
    /// if `iterates`: then `call` may give a generator that returns something
    /// where one that returns nothing is expected.
    fn iterator_result(
        &mut self,
        call: hir::Expr,
        ret: Ty,
        iterates: bool,
    ) -> Option<Vec<hir::Stmt>> {
        self.iterates = iterates;
        let body = self.return_converted(call, ret);
        self.iterates = false;
        body
    }

    /// Whether a result of type `from` may be a `to`, checked at run time.
    pub(crate) fn result_narrows(&mut self, from: Ty, to: Ty) -> bool {
        let result = mk(
            ExprKind::Load(hir::Place::Local(hir::LocalId(u32::MAX))),
            from,
            Span::default(),
        );
        let (y, d) = self.speculate(|c| c.narrowed_result(result, to));
        !d.has_errors() && y.ty == to
    }

    /// The result of `call`, of a method with a wider one than the interface
    /// it is called through (`Checker::narrowed_ifaces`), as a `ret`.
    pub(crate) fn narrowed_result(&mut self, call: hir::Expr, ret: Ty) -> hir::Expr {
        let span = call.span;
        self.as_cast(call, ret, span)
    }

    /// For a generator type, what makes one of an iterator written by hand
    /// (the `[Symbol.iterator]()` of a class may give one, that of the
    /// prelude's `Iterable` gives a generator), the type of its values, and
    /// the iterator's.
    pub(crate) fn iterated(&mut self, generator: Ty) -> Option<(PreludeFn, Ty, Ty)> {
        let (iterated, elem, protocol) = match self.generator_elem(generator) {
            Some(elem) => (PreludeFn::Iterated, elem, "Iterator"),
            None => {
                let elem = self.async_generator_elem(generator)?;
                (PreludeFn::AsyncIterated, elem, "AsyncIterator")
            }
        };
        let protocol = self.resolve_type(&crate::syntax::ast::TypeExpr::Generic {
            name: crate::types::namespace::prelude_ident(protocol, Span::default()),
            args: vec![crate::syntax::ast::TypeExpr::Internal(
                elem.to_raw(),
                Span::default(),
            )],
            span: Span::default(),
        });
        Some((iterated, elem, protocol))
    }

    /// `call`, whose result is used as a `ret`, converted to it.
    /// (Promises too, which convert nowhere else: an `async` method returns
    /// one of whatever its body does.)
    pub(crate) fn convert_result(&mut self, mut call: hir::Expr, ret: Ty) -> hir::Expr {
        let iterates = std::mem::take(&mut self.iterates);
        let span = call.span;
        if self.same_repr_subtype(call.ty, ret) {
            call.ty = ret;
            return call;
        }
        if call.ty.is_dynamic() && ret == Ty::Bool {
            return self.call_prelude_fn_hir(PreludeFn::AsCondition, &[], vec![call], span);
        }
        if call.ty.is_dynamic() && !ret.is_dynamic() {
            return self.cast_dynamic(call, ret);
        }
        if let Some((iterated, elem, protocol)) = self.iterated(ret) {
            if self.generator_elem(call.ty).is_none()
                && self.async_generator_elem(call.ty).is_none()
            {
                // (`next: () => i < n ? { value: i++, done: false } : { value:
                // undefined as any, done: true }`: of a result that is not one
                // of the two an iterator gives, read as it is.)
                let fits = !self
                    .speculate(|c| c.coerce(call.clone(), protocol))
                    .1
                    .has_errors();
                let (iterated, protocol) = match !fits && self.has_method(call.ty, "next") {
                    true if iterated == PreludeFn::Iterated => (PreludeFn::IteratedByName, Ty::Any),
                    true => (PreludeFn::AsyncIteratedByName, Ty::Any),
                    false => (iterated, protocol),
                };
                let it = self.coerce(call, protocol);
                return self.call_prelude_fn_hir(iterated, &[elem], vec![it], span);
            }
            if iterates {
                // (`Generator<string, number>`: the iterator of an `Iterable`
                // has no use for what it returns.)
                let (same, d) = self.speculate(|c| c.coerce(call.clone(), ret));
                if !d.has_errors() {
                    self.diags.extend(d);
                    return same;
                }
                let (it, d) = self.speculate(|c| c.coerce(call.clone(), protocol));
                if !d.has_errors() {
                    self.diags.extend(d);
                    return self.call_prelude_fn_hir(iterated, &[elem], vec![it], span);
                }
            }
        }
        let (from, to) = match (self.promise_elem(call.ty), self.promise_elem(ret)) {
            (Some(from), Some(to)) if !from.is_dynamic() && !to.is_dynamic() => (from, to),
            _ => return self.coerce(call, ret),
        };
        let fty = Ty::func(vec![from], to);
        let params = Params::closure(fty, span);
        let value = if to == Ty::Undefined {
            mk(ExprKind::Const(hir::Const::Undefined), to, span)
        } else {
            self.coerce(params.arg(0), to)
        };
        let name = "<promised value>".to_string();
        let convert = ExprKind::Closure {
            func: self.build_func(name, params, to, return_call(value, to), &[]),
            captures: Vec::new(),
        };
        let args = vec![call, mk(convert, fty, span)];
        self.call_prelude_static_hir(PreludeClass::Promise, "converted", &[from, to], args, span)
    }

    /// Whether function type `a` extends function type `b`, as TypeScript's
    /// `extends` has it: `(...args: never[]) => unknown` is any function.
    pub(crate) fn function_extends(&mut self, a: Ty, b: Ty) -> bool {
        let a = self.function_type(a).unwrap_or(a);
        let (Some(have), Some(want)) = (Signature::of(a), Signature::of(b)) else {
            return false;
        };
        let rest = |s: &Signature| match s.rest {
            true => s.params.last().and_then(|t| t.elem()),
            false => None,
        };
        let (own, given) = (have.shape(), want.shape());
        let more = rest(&want);
        let passed = |this: &mut Self, i: usize, param: Ty| match want.params[..given.fixed]
            .get(i)
            .copied()
            .or(more)
        {
            Some(arg) => arg == Ty::Any || this.extends_ty(arg, param),
            None => accepts_undefined(param),
        };
        let fixed = have.params[..own.fixed].iter().enumerate();
        let mut fits = fixed.fold(true, |fits, (i, &p)| fits && passed(self, i, p));
        if let Some(elem) = rest(&have) {
            let last = given.fixed + want.rest as usize;
            fits = fits && (own.fixed..last).all(|i| passed(self, i, elem));
        }
        fits && (want.ret == Ty::Void || want.ret == Ty::Any || self.extends_ty(have.ret, want.ret))
    }

    /// Whether calls made with signature `want` can be passed on to a method
    /// of signature `have`: that of a class, or any without default values.
    /// Its result may be narrower when `narrow`: checked at run time. Both are
    /// of iterator methods when `iterates`.
    pub(crate) fn signature_converts(
        &mut self,
        have: &Signature,
        want: &Signature,
        method: Option<(usize, &MethodInfo)>,
        [narrow, iterates]: [bool; 2],
    ) -> bool {
        let params = Params::function(&want.params, Span::default());
        let Some((given, _)) = self.method_args(&params, have, want, method.map(|m| m.1)) else {
            return false;
        };
        let complete = match method {
            Some((class, m)) => self.method_callee(class, m, given).is_some(),
            None => given == Given::first(have.shape().fixed),
        };
        // (Any expression of the result's type.)
        let result = mk(
            ExprKind::Load(hir::Place::Local(hir::LocalId(u32::MAX))),
            have.ret,
            Span::default(),
        );
        complete
            && (self.iterator_result(result, want.ret, iterates).is_some()
                || narrow && self.result_narrows(have.ret, want.ret))
    }

    pub(super) fn method_args(
        &mut self,
        params: &Params,
        have: &Signature,
        want: &Signature,
        method: Option<&MethodInfo>,
    ) -> Option<(Given, Vec<hir::Expr>)> {
        let callee = Callee {
            params: &have.params,
            rest: have.rest,
            defaults: method.map_or(Vec::new(), |m| self.defaulted(m.func)),
            bivariant: true,
        };
        let passed = Passed {
            shape: want.shape(),
            given: None,
        };
        self.passed_args(params, passed, &callee)
    }

    /// Method `m` of `class`, for calls made with signature `want`, for
    /// which it stands (`Checker::signature_fits`): itself when it takes
    /// and returns the same representations, or a function calling it.
    pub(crate) fn method_thunk(
        &mut self,
        class: usize,
        m: &MethodInfo,
        want: &Signature,
    ) -> FuncId {
        let mut have = self.func_signature(m.func);
        let given_ret = have.ret;
        have.ret = self.method_ret_of(class, m, given_ret);
        let same = have.shape() == want.shape()
            && self.params_accept(&have.params, &want.params)
            && (have.ret == want.ret
                || self.same_repr_subtype(have.ret, want.ret)
                || self.retypes_to(have.ret, want.ret));
        if same {
            return m.func;
        }
        let key = (class, m.func, want.clone());
        if let Some(&id) = self.method_thunks.get(&key) {
            return id;
        }
        let params = Params::method(class, self.classes[class].ty, &want.params);
        let (given, mut args) = self
            .method_args(&params, &have, want, Some(m))
            .expect("a method that fits");
        args.insert(0, params.this());
        let func = self
            .method_callee(class, m, given)
            .expect("the default values of a method that fits");
        let call = mk(ExprKind::Call { func, args }, given_ret, Span::default());
        let call = self.narrow_expr(call, have.ret);
        let iterates = gives_iterator(&m.name);
        let mut body = match self.iterator_result(call.clone(), want.ret, iterates) {
            Some(body) => body,
            None => return_call(self.narrowed_result(call, want.ret), want.ret),
        };
        if !want.params.is_empty() {
            let without = self.without_key(m, &params.arg(0), want.ret);
            body.splice(0..0, without);
        }
        let name = format!("{}#as", self.funcs[m.func.0 as usize].name);
        let id = self.build_func(name, params, want.ret, body, &[]);
        self.method_thunks.insert(key, id);
        id
    }

    /// What calls method `m` of the objects of other instances used as those
    /// of `class` (see `views`), for calls made with signature `want`.
    pub(crate) fn viewed_method(
        &mut self,
        class: usize,
        m: &MethodInfo,
        want: &Signature,
    ) -> Option<FuncId> {
        let have = self.func_signature(m.func);
        let params = Params::method(class, self.classes[class].ty, &want.params);
        let (given, mut args) = self.method_args(&params, &have, want, Some(m))?;
        if self.method_callee(class, m, given)? != m.func {
            return None;
        }
        args.insert(0, params.this());
        let slot = m.slot;
        let call = ExprKind::CallVirtual { slot, args };
        let call = mk(call, have.ret, Span::default());
        let body = self.iterator_result(call, want.ret, gives_iterator(&m.name))?;
        let name = format!("{}#view", self.funcs[m.func.0 as usize].name);
        let id = self.build_func(name, params, want.ret, body, &[]);
        // (Its `this` is not of the class: a use of a view.)
        self.funcs[id.0 as usize].this_class = None;
        Some(id)
    }

    /// Builds what calls through `any` call for the functions taking
    /// callbacks ([`hir::Program::any_entries`]): closures, and the methods
    /// of the names called. Whether there are new ones.
    pub(crate) fn build_any_entries(&mut self) -> bool {
        let before = self.any_entries.len();
        let mut methods: HashSet<FuncId> = HashSet::default();
        if self.any_called_by_key || !self.any_called.is_empty() {
            for (i, c) in self.classes.iter().enumerate() {
                let named = c.methods.iter().filter(|m| self.called_on_any(&m.name));
                let slots = named.map(|m| m.slot);
                let generic = self.any_methods.get(&i).into_iter().flatten().map(|m| m.1);
                methods.extend(
                    (slots.chain(generic)).filter_map(|s| c.vtable.get(s as usize).copied()),
                );
            }
        }
        let known: HashSet<FuncId> = self.any_entries.iter().map(|e| e.0).collect();
        let mut of: Vec<FuncId> = methods.into_iter().filter(|f| !known.contains(f)).collect();
        of.sort_by_key(|f| f.0);
        // (A method of no name called gets none: what a callback for it is
        // given would be open to any code.)
        let checked = std::mem::replace(&mut self.any_entries_of, self.funcs.len());
        for i in checked..self.any_entries_of {
            let hir = self.funcs[i].hir.as_ref();
            if hir.is_some_and(|f| f.captures.is_some() && takes_callback(f)) {
                self.uncalled_closures.push(FuncId(i as u32));
            }
        }
        for f in std::mem::take(&mut self.uncalled_closures) {
            let hir = self.funcs[f.0 as usize].hir.as_ref().expect("a body");
            let ty = hir.locals[hir.params[0].0 as usize].ty;
            match self.closures_as_any.contains(&f) || self.is_called_dynamically(ty) {
                true => of.push(f),
                false => self.uncalled_closures.push(f),
            }
        }
        for f in of {
            if let Some(entry) = self.any_entry(f) {
                self.any_entries.push((f, entry));
            }
        }
        self.any_entries.len() > before
    }

    /// Whether a function of type `ty` may be called through `any`: one it
    /// is used as is that of a value used as `any`.
    fn is_called_dynamically(&mut self, ty: Ty) -> bool {
        let (mut called, from) = match self.called_as.get(&ty) {
            Some(&(called, seen)) => (called, seen),
            None => (false, 0),
        };
        let functions = self.functions_as_any.len();
        for i in from..functions {
            called = called || self.may_be_function(ty, self.functions_as_any[i]);
        }
        self.called_as.insert(ty, (called, functions));
        called
    }

    /// The function calling `f`, a closure's or a method taking callbacks,
    /// with arguments of `any`.
    fn any_entry(&mut self, f: FuncId) -> Option<FuncId> {
        let info = &self.funcs[f.0 as usize];
        let hir = info.hir.as_ref()?;
        let tys: Vec<Ty> = (hir.params.iter())
            .map(|p| hir.locals[p.0 as usize].ty)
            .collect();
        let (closure, ret, span) = (hir.captures.is_some(), hir.ret, hir.span);
        let (&this, given) = tys.split_first()?;
        if !(closure || info.this_class.is_some()) || !takes_callback(hir) {
            return None;
        }
        let name = format!("<any {}>", info.name);
        if self.rest_methods.contains(&f) || closure && this.has_rest() {
            return None;
        }
        let mut own = vec![this];
        own.resize(tys.len(), Ty::Any);
        let params = Params::function(&own, span);
        let mut args = vec![params.arg(0)];
        for (i, &ty) in given.iter().enumerate() {
            let arg = params.arg(i + 1);
            let (arg, d) = self.speculate(|c| c.coerce(arg, ty));
            if d.has_errors() || arg.ty != ty {
                return None;
            }
            args.push(arg);
        }
        let call = if closure {
            let callee = Box::new(args.remove(0));
            ExprKind::CallClosure { callee, args }
        } else {
            ExprKind::Call { func: f, args }
        };
        let body = return_call(mk(call, ret, span), ret);
        Some(self.build_func(name, params, ret, body, &[]))
    }

    /// `x`, an argument, as the callback type `want` when it is a function
    /// with fewer parameters.
    pub(crate) fn as_callback(&mut self, x: hir::Expr, want: Option<Ty>) -> hir::Expr {
        let params = |t: Ty| t.signature().map_or(0, |(params, _)| params.len());
        match want.map(|t| t.non_null()) {
            Some(want) if params(x.ty) < params(want) => self.fn_adapter(&x, want).unwrap_or(x),
            _ => x,
        }
    }

    /// `x`, a function, as one of type `target`, another function type
    /// TypeScript assigns it to: a closure calling it (see the module).
    pub(crate) fn fn_adapter(&mut self, x: &hir::Expr, target: Ty) -> Option<hir::Expr> {
        // (One adapter for each function known here, whose calls of it can
        // be resolved when compiled.)
        let site = match &x.kind {
            ExprKind::Closure { func, .. } => AdapterSite::Function(*func),
            ExprKind::Load(_) => AdapterSite::Place(x.span),
            _ => AdapterSite::Any,
        };
        let key = (x.ty, target, site);
        let func = match self.fn_adapters.get(&key) {
            Some((func, opened)) => {
                let (func, opened) = (*func, opened.clone());
                self.open_ifaces_of(&opened);
                func
            }
            None => {
                let (have, want) = (Signature::of(x.ty)?, Signature::of(target)?);
                // (A type naming itself in its parameters or result.)
                if self.fn_adapter_trials.contains(&key) {
                    return None;
                }
                self.fn_adapter_trials.push(key);
                let before = self.opened_ifaces.len();
                let func = self.build_fn_adapter(x.ty, target, &have, &want, x.span);
                self.fn_adapter_trials.pop();
                let func = func?;
                let opened = self.opened_ifaces[before..].to_vec();
                self.fn_adapters.insert(key, (func, opened));
                func
            }
        };
        let captures = vec![x.clone()];
        Some(mk(ExprKind::Closure { func, captures }, target, x.span))
    }

    fn build_fn_adapter(
        &mut self,
        from: Ty,
        target: Ty,
        have: &Signature,
        want: &Signature,
        span: Span,
    ) -> Option<FuncId> {
        let params = Params::closure(target, span);
        let callee = Callee {
            params: &have.params,
            rest: have.rest,
            defaults: Vec::new(),
            bivariant: false,
        };
        let passed = Passed {
            shape: want.shape(),
            given: None,
        };
        let (given, args) = self.passed_args(&params, passed, &callee)?;
        if given.count < have.shape().fixed {
            return None;
        }
        let call = params.call_captured(from, args);
        let body = self.return_converted(call, want.ret)?;
        let name = format!("<{from} as {target}>");
        let func = self.build_func(name, params, want.ret, body, &[from]);
        self.note_adapter(func);
        Some(func)
    }
}
