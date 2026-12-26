//! Functions made of others, to be used as ones of another type.

use tsl_diagnostics::{names::MemberName, Span};
use tsl_hir as hir;
use tsl_hir::{Const, ExprKind, Place, Ty};
use tsl_syntax::ast;

use crate::{
    hir_build::{mk, seq},
    synth::{return_call, return_call_as, Params},
    Binding, Checker, FnCtx,
};

impl Checker<'_> {
    /// Whether values of type `t` can be called (functions, functions with
    /// properties).
    pub(super) fn callable_ty(&mut self, t: Ty) -> bool {
        if t.signature().is_some() {
            return true;
        }
        if let Some(class) = self.class_index(t) {
            return self.classes[class].field(ast::CALL_MEMBER).is_some();
        }
        self.members_of(t)
            .is_some_and(|m| m.fields.iter().any(|f| f.0 == ast::CALL_MEMBER))
    }

    /// [`Self::adapt_fewer_params`] with unions: a function for the one
    /// function member of union `target`, or a union `x` with one function
    /// member (`boolean | (() => boolean)` for `boolean | (() => boolean |
    /// undefined)`): the function adapted when the value is one, the
    /// other members as they are.
    fn adapt_union_function(
        &mut self,
        ctx: &mut FnCtx,
        x: hir::Expr,
        target: Ty,
    ) -> Result<hir::Expr, hir::Expr> {
        let fns = |t: Ty| -> Vec<Ty> {
            t.members()
                .into_iter()
                .filter(|m| m.signature().is_some())
                .collect()
        };
        let (fx, ft) = (fns(x.ty), fns(target));
        // A function with properties (`Signal<boolean>` for `boolean | (()
        // => boolean | undefined)`): its function, as the union's function.
        if let ([], [g]) = (&fx[..], &ft[..]) {
            if !x.ty.is_union() && !self.can_coerce_to(x.ty, target) {
                if let Some(f) = self.call_member(x.clone()) {
                    let g = *g;
                    let a = match self.adapt_fewer_params(ctx, f, g) {
                        Ok(a) | Err(a) => a,
                    };
                    return Ok(self.coerce(a, target));
                }
            }
            return Err(x);
        }
        let ([f], [g]) = (&fx[..], &ft[..]) else {
            return Err(x);
        };
        let (f, g) = (*f, *g);
        if f == g {
            return Err(x);
        }
        if !x.ty.is_union() {
            return match self.adapt_fewer_params(ctx, x, g) {
                Ok(a) => Ok(self.coerce(a, target)),
                Err(x) => Err(x),
            };
        }
        let (_, direct) = self.speculate(|c| c.coerce(x.clone(), target));
        if !direct.has_errors() {
            return Err(x);
        }
        let rest = Ty::union(x.ty.members().into_iter().filter(|m| *m != f));
        if !self.can_coerce_to(rest, target) {
            return Err(x);
        }
        let span = x.span;
        let mut stmts = Vec::new();
        let tmp = self.bind_temp(ctx, x, &mut stmts);
        let load = self.check_expr(ctx, &tmp, None);
        let test = self.null_compare(load.clone(), hir::TypeTest::Function, true, span);
        let fv = self.narrow_expr(load.clone(), f);
        let then = match self.adapt_fewer_params(ctx, fv, g) {
            Ok(a) => self.coerce(a, target),
            Err(fv) => self.coerce(fv, target),
        };
        let r = self.narrow_expr(load, rest);
        let else_ = self.coerce(r, target);
        Ok(seq(
            stmts,
            mk(
                ExprKind::Cond {
                    cond: Box::new(test),
                    then: Box::new(then),
                    else_: Box::new(else_),
                },
                target,
                span,
            ),
            target,
            span,
        ))
    }

    /// A function value (maybe `undefined`) taking fewer parameters than
    /// the function type `target` expects (`onPress={props.onPress}` with
    /// `() => void` for `(e: PressEvent) => void`): a function taking them
    /// all and passing on the first ones (`undefined` stays `undefined`),
    /// as JavaScript allows.
    pub(super) fn adapt_fewer_params(
        &mut self,
        ctx: &mut FnCtx,
        x: hir::Expr,
        target: Ty,
    ) -> Result<hir::Expr, hir::Expr> {
        if target.non_null().is_union() || x.ty.non_null().is_union() {
            return self.adapt_union_function(ctx, x, target);
        }
        // A function with properties (a `Signal<string>` for `() =>
        // unknown`): its function adapted.
        let x = if x.ty.signature().is_none()
            && !x.ty.is_nullable()
            && target.non_null().signature().is_some()
        {
            match self.call_member(x.clone()) {
                Some(f) if f.ty.signature().is_some() && f.ty != target.non_null() => {
                    let (_, d) = self.speculate(|c| c.coerce(x.clone(), target));
                    if d.has_errors() {
                        f
                    } else {
                        return Err(x);
                    }
                }
                _ => x,
            }
        } else {
            x
        };
        let Some((want, want_ret)) = target.non_null().signature() else {
            return Err(x);
        };
        let Some((have, have_ret)) = x.ty.non_null().signature() else {
            return Err(x);
        };
        let nullable = x.ty.is_nullable();
        // A result converting to the expected one with another
        // representation (`boolean` for `boolean | undefined`): returned
        // converted.
        let converts = have_ret != want_ret
            && want_ret != Ty::Void
            && have_ret != Ty::Void
            && !self.same_repr_subtype(have_ret, want_ret)
            && self.can_coerce_to(have_ret, want_ret);
        // Parameters expected as `any` taking another type (`(n: number) =>
        // void` for `(v: any) => void`, as TypeScript allows): converted
        // (checked at run time).
        let from_any = have.len() <= want.len()
            && have.iter().zip(&want).any(|(h, w)| h != w)
            && have.iter().zip(&want).all(|(h, w)| h == w || *w == Ty::Any);
        // (With a result converted, parameters taking the expected ones
        // converted too: `(e: { locationX: number }) => boolean` for `(e:
        // Ev) => boolean | undefined`.)
        // (Fewer parameters taking wider types, `clearTimeout(id?: number)`
        // for `(value: number, key: number, set: Set<number>) => void`: the
        // arguments converted, as when called directly.)
        let contra = (converts || have.len() < want.len())
            && have.len() <= want.len()
            && have
                .iter()
                .zip(&want)
                .all(|(h, w)| h == w || self.can_coerce_to(*w, *h));
        if have.len() > want.len()
            || (have.len() == want.len() && !converts && !from_any)
            || x.ty.non_null().has_rest()
            || target.non_null().has_rest()
            || (have[..] != want[..have.len()] && !from_any && !contra)
            || !(have_ret == want_ret || want_ret == Ty::Void || converts)
            || (nullable && !target.is_nullable())
            || x.ty.non_null().is_union()
            || target.non_null().is_union()
        {
            return Err(x);
        }
        let span = x.span;
        let mut stmts = Vec::new();
        let tmp = self.bind_temp(ctx, x, &mut stmts);
        let ex = |kind| ast::Expr { kind, span };
        let arg = |i: usize| ast::Ident {
            name: format!("#arg{i}"),
            span,
        };
        let callee = if nullable {
            ex(ast::ExprKind::NonNull(Box::new(tmp.clone())))
        } else {
            tmp.clone()
        };
        let call = ex(ast::ExprKind::Call {
            optional: false,
            callee: Box::new(callee),
            type_args: Vec::new(),
            args: (0..have.len())
                .map(|i| ex(ast::ExprKind::Ident(arg(i))))
                .collect(),
        });
        let body = if want_ret == Ty::Void && have_ret != Ty::Void {
            ast::LambdaBody::Block(ast::Block {
                stmts: vec![ast::Stmt {
                    kind: ast::StmtKind::Expr(call),
                    span,
                }]
                .into(),
                span,
            })
        } else {
            ast::LambdaBody::Expr(Box::new(call))
        };
        let lam = ex(ast::ExprKind::Lambda(Box::new(ast::Lambda {
            name: None,
            params: (0..want.len())
                .map(|i| ast::Param {
                    name: arg(i),
                    ty: None,
                    optional: false,
                    default: None,
                    rest: false,
                    pattern: None,
                    span,
                })
                .collect(),
            ret: None,
            body,
            is_arrow: true,
            is_async: false,
            is_generator: false,
            span,
        })));
        let adapter = if nullable {
            let undef = ex(ast::ExprKind::Ident(ast::Ident {
                name: "undefined".into(),
                span,
            }));
            ex(ast::ExprKind::Cond {
                cond: Box::new(ex(ast::ExprKind::Binary {
                    op: ast::BinaryOp::Eq,
                    lhs: Box::new(tmp),
                    rhs: Box::new(undef.clone()),
                })),
                then: Box::new(undef),
                else_: Box::new(lam),
            })
        } else {
            lam
        };
        let value = self.check_expr(ctx, &adapter, Some(target));
        let value = self.coerce(value, target);
        let ty = value.ty;
        Ok(seq(stmts, value, ty, span))
    }

    /// Method `name` of `obj` as a function value: a closure calling it on
    /// `obj` (evaluated once), as `obj.name.bind(obj)`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn bound_iface_method(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        name: &ast::Ident,
        params: Vec<Ty>,
        ret: Ty,
        rest: bool,
        span: Span,
    ) -> hir::Expr {
        let mut stmts = Vec::new();
        let tmp = self.bind_temp(ctx, obj, &mut stmts);
        let ex = |kind| ast::Expr { kind, span };
        let arg = |i: usize| ast::Ident {
            name: format!("#arg{i}"),
            span,
        };
        let n = params.len();
        let call = ex(ast::ExprKind::Call {
            optional: false,
            callee: Box::new(ex(ast::ExprKind::Member {
                object: Box::new(tmp),
                property: name.clone(),
                optional: false,
            })),
            type_args: Vec::new(),
            args: (0..n)
                .map(|i| {
                    let a = ex(ast::ExprKind::Ident(arg(i)));
                    if rest && i + 1 == n {
                        ex(ast::ExprKind::Spread(Box::new(a)))
                    } else {
                        a
                    }
                })
                .collect(),
        });
        let lam = ast::Lambda {
            name: None,
            params: (0..n)
                .map(|i| ast::Param {
                    name: arg(i),
                    ty: None,
                    optional: false,
                    default: None,
                    rest: rest && i + 1 == n,
                    pattern: None,
                    span,
                })
                .collect(),
            ret: None,
            body: ast::LambdaBody::Expr(Box::new(call)),
            is_arrow: true,
            is_async: false,
            is_generator: false,
            span,
        };
        let value = self.check_lambda_with(ctx, &lam, Some(params), Some(ret));
        let ty = value.ty;
        seq(stmts, value, ty, span)
    }

    /// A function with fewer parameters than the expected function type
    /// (`xs.filter(isOdd)`, as TypeScript allows): `f` (a function or a
    /// `const`) becomes `(a0, .., am) => f(a0, .., an)`.
    pub(crate) fn fewer_params(
        &mut self,
        ctx: &mut FnCtx,
        id: &ast::Ident,
        x: hir::Expr,
        expected: Option<Ty>,
    ) -> hir::Expr {
        let Some((want, want_ret)) = expected.and_then(|t| t.non_null().signature()) else {
            return x;
        };
        let Some((have, have_ret)) = x.ty.signature() else {
            return x;
        };
        let immutable = matches!(
            self.resolve_name(ctx, &id.name),
            Some(
                Binding::Func(_)
                    | Binding::Local { mutable: false, .. }
                    | Binding::Global { mutable: false, .. }
            )
        );
        let n = have.len().min(want.len());
        // Extra parameters are allowed when they take `undefined` (as
        // `resolve` of a `Promise<void>` passed to `setTimeout`).
        let extra_ok = have[n..]
            .iter()
            .all(|t| *t == Ty::Void || t.has_member(Ty::Undefined));
        if have.len() == want.len() || have[..n] != want[..n] || !extra_ok {
            return x;
        }
        let span = id.span;
        // A variable is read once, into a constant.
        let mut stmts = Vec::new();
        let callee = if immutable {
            ast::Expr {
                kind: ast::ExprKind::Ident(id.clone()),
                span,
            }
        } else {
            self.bind_temp(ctx, x, &mut stmts)
        };
        let arg = |i: usize| ast::Ident {
            name: format!("#arg{i}"),
            span,
        };
        let call = ast::Expr {
            kind: ast::ExprKind::Call {
                optional: false,
                callee: Box::new(callee),
                type_args: Vec::new(),
                args: (0..have.len())
                    .map(|i| ast::Expr {
                        kind: ast::ExprKind::Ident(if i < n {
                            arg(i)
                        } else {
                            ast::Ident {
                                name: "undefined".into(),
                                span,
                            }
                        }),
                        span,
                    })
                    .collect(),
            },
            span,
        };
        // A `void` callback ignores the function's result.
        let body = if want_ret == Ty::Void && have_ret != Ty::Void {
            ast::LambdaBody::Block(ast::Block {
                stmts: vec![ast::Stmt {
                    kind: ast::StmtKind::Expr(call),
                    span,
                }]
                .into(),
                span,
            })
        } else {
            ast::LambdaBody::Expr(Box::new(call))
        };
        let lam = ast::Lambda {
            name: None,
            params: (0..want.len())
                .map(|i| ast::Param {
                    name: arg(i),
                    ty: None,
                    optional: false,
                    default: None,
                    rest: false,
                    pattern: None,
                    span,
                })
                .collect(),
            ret: None,
            body,
            is_arrow: true,
            is_async: false,
            is_generator: false,
            span,
        };
        let value = self.check_lambda_with(ctx, &lam, Some(want), Some(want_ret));
        if stmts.is_empty() {
            return value;
        }
        let ty = value.ty;
        seq(stmts, value, ty, span)
    }

    /// A function without a rest parameter where one with a rest parameter
    /// is expected (`setTimeout(resolve, 10)` for `(...args: unknown[]) =>
    /// void`): a function taking the rest and passing its first elements
    /// (`undefined` when missing), as JavaScript calls it.
    pub(super) fn rest_adapter(
        &mut self,
        ctx: &mut FnCtx,
        id: &ast::Ident,
        x: hir::Expr,
        expected: Option<Ty>,
    ) -> hir::Expr {
        let Some(want_ty) = expected.map(|t| t.non_null()).filter(|t| t.has_rest()) else {
            return x;
        };
        let (Some((want, want_ret)), Some((have, have_ret))) =
            (want_ty.signature(), x.ty.signature())
        else {
            return x;
        };
        if x.ty.has_rest() || want.is_empty() {
            return x;
        }
        let fixed = want.len() - 1;
        let elem = want[fixed].elem().unwrap_or(Ty::Unknown);
        let maybe = Ty::union([elem, Ty::Undefined]);
        // (Rest arguments of unknown types, `(...args: any[]) => void`:
        // passed with `as`, checked at run time where the function takes a
        // narrower type, `setTimeout(resolve, ms)`.)
        let checked = |t: Ty| elem.is_dynamic() && !(t == Ty::Unknown || maybe.within(t));
        let fits = have.len() >= fixed
            && have[..fixed] == want[..fixed]
            && have[fixed..]
                .iter()
                .all(|&t| t == Ty::Unknown || maybe.within(t) || t == maybe || elem.is_dynamic());
        if !fits || !(want_ret == Ty::Void || have_ret == want_ret) {
            return x;
        }
        let span = id.span;
        let immutable = matches!(
            self.resolve_name(ctx, &id.name),
            Some(
                Binding::Func(_)
                    | Binding::Local { mutable: false, .. }
                    | Binding::Global { mutable: false, .. }
            )
        );
        let mut stmts = Vec::new();
        let callee = if immutable {
            ast::Expr {
                kind: ast::ExprKind::Ident(id.clone()),
                span,
            }
        } else {
            self.bind_temp(ctx, x, &mut stmts)
        };
        let e = |kind| ast::Expr { kind, span };
        let ident = |name: String| ast::Ident { name, span };
        let args: Vec<ast::Expr> = (0..have.len())
            .map(|i| {
                if i < fixed {
                    e(ast::ExprKind::Ident(ident(format!("#arg{i}"))))
                } else {
                    // `#rest.at(k)`
                    let at = e(ast::ExprKind::Call {
                        optional: false,
                        callee: Box::new(e(ast::ExprKind::Member {
                            object: Box::new(e(ast::ExprKind::Ident(ident("#rest".into())))),
                            property: ident("at".into()),
                            optional: false,
                        })),
                        type_args: Vec::new(),
                        args: vec![e(ast::ExprKind::Number {
                            value: (i - fixed) as f64,
                            is_int: true,
                        })],
                    });
                    if checked(have[i]) {
                        e(ast::ExprKind::As {
                            expr: Box::new(at),
                            ty: ast::TypeExpr::Internal(have[i].to_raw(), span),
                        })
                    } else {
                        at
                    }
                }
            })
            .collect();
        let call = e(ast::ExprKind::Call {
            optional: false,
            callee: Box::new(callee),
            type_args: Vec::new(),
            args,
        });
        let body = if want_ret == Ty::Void && have_ret != Ty::Void {
            ast::LambdaBody::Block(ast::Block {
                stmts: vec![ast::Stmt {
                    kind: ast::StmtKind::Expr(call),
                    span,
                }]
                .into(),
                span,
            })
        } else {
            ast::LambdaBody::Expr(Box::new(call))
        };
        let param = |name: String, rest: bool| ast::Param {
            name: ident(name),
            ty: None,
            optional: false,
            default: None,
            rest,
            pattern: None,
            span,
        };
        let mut params: Vec<ast::Param> = (0..fixed)
            .map(|i| param(format!("#arg{i}"), false))
            .collect();
        params.push(param("#rest".into(), true));
        let lam = ast::Lambda {
            name: None,
            params,
            ret: None,
            body,
            is_arrow: true,
            is_async: false,
            is_generator: false,
            span,
        };
        let value = self.check_lambda_with(ctx, &lam, Some(want), Some(want_ret));
        if stmts.is_empty() {
            return value;
        }
        let ty = value.ty;
        seq(stmts, value, ty, span)
    }

    /// A function as one whose result is a wider type of another
    /// representation (`() => number` as `() => number | null`, `(): void`
    /// as `() => (() => void) | undefined`, as TypeScript allows): a
    /// function calling it and converting what it returns (`undefined` for
    /// a `void` one). (Also its own function when `x` is the same function,
    /// for a function with properties.)
    pub(super) fn widened_return_adapter(
        &mut self,
        x: &hir::Expr,
        target: Ty,
    ) -> Option<hir::Expr> {
        let (hp, hr) = x.ty.signature()?;
        let (wp, wr) = target.signature()?;
        if hp.len() > wp.len()
            || x.ty.has_rest()
            || target.has_rest()
            || !self.params_accept(&hp, &wp)
        {
            return None;
        }
        if hr == wr {
            return None;
        }
        let void = hr == Ty::Void || hr == Ty::Undefined;
        if void && !wr.has_member(Ty::Undefined) && !matches!(wr, Ty::Unknown | Ty::Any) {
            return None;
        }
        let params = Params::closure(target, x.span);
        let call = params.call_captured(x.ty, params.args_as(&hp));
        let body = if void {
            let undefined = ExprKind::Const(Const::Undefined);
            let undefined = mk(undefined, Ty::Undefined, x.span);
            let (r, d) = self.speculate(|c| c.coerce(undefined, wr));
            if d.has_errors() {
                return None;
            }
            vec![hir::Stmt::Expr(call), hir::Stmt::Return(Some(r))]
        } else {
            let (r, d) = self.speculate(|c| c.coerce(call, wr));
            if d.has_errors() || r.ty != wr {
                return None;
            }
            vec![hir::Stmt::Return(Some(r))]
        };
        Some(self.build_closure("<wider result>", params, x.clone(), body))
    }

    /// The dictionary type of `t`: itself, or its one dictionary member
    /// (`Record<string, V> | null`) with no other object types.
    pub(crate) fn dict_member(t: Ty) -> Option<Ty> {
        let dicts: Vec<Ty> = t
            .members()
            .into_iter()
            .filter(|m| m.dict_value().is_some())
            .collect();
        match dicts[..] {
            [d] if !t.members().iter().any(|m| m.is_structural()) => Some(d),
            _ => None,
        }
    }

    /// `x`, of an object type whose properties all convert to `dict`'s
    /// value type, as a new dictionary of them (by a synthesized function
    /// `<dictionary of>(o)`).
    pub(super) fn dict_copy(&mut self, x: &hir::Expr, dict: Ty) -> Option<hir::Expr> {
        let v = dict.dict_value()?;
        let from = x.ty;
        let members = self.members_of(from)?;
        if members.methods.iter().any(|m| !m.0.is_getter()) {
            return None;
        }
        let fields = self.fields_of(from)?;
        if !fields.iter().all(|(_, t)| self.can_coerce_to(*t, v)) {
            return None;
        }
        let span = x.span;
        let params = Params::function(&[from], span);
        let mut entries = Vec::new();
        for (n, _) in &fields {
            let name = ast::Ident {
                name: n.clone(),
                span,
            };
            let read = self.iface_field_read(params.arg(0), &name, span)?;
            let (r, d) = self.speculate(|c| c.coerce(read, v));
            if d.has_errors() {
                return None;
            }
            entries.push((n.clone(), r));
        }
        let copy = mk(ExprKind::DictNew(entries), dict, span);
        let body = vec![hir::Stmt::Return(Some(copy))];
        let func = self.build_func("<dictionary of>".into(), params, dict, body, &[]);
        let args = vec![x.clone()];
        Some(mk(ExprKind::Call { func, args }, dict, span))
    }

    /// `x`, a function, as one of type `target` taking more parameters
    /// (see `coerce`): a closure calling it with the first arguments.
    pub(super) fn fewer_params_adapter(&mut self, x: &hir::Expr, target: Ty) -> Option<hir::Expr> {
        let (hp, hr) = x.ty.signature()?;
        let (wp, wr) = target.signature()?;
        if hp.len() >= wp.len()
            || x.ty.has_rest()
            || target.has_rest()
            || !(hr == wr || wr == Ty::Void || self.same_repr_subtype(hr, wr))
            || !self.params_accept(&hp, &wp)
        {
            return None;
        }
        let params = Params::closure(target, x.span);
        let call = params.call_captured(x.ty, params.args_as(&hp));
        let body = return_call_as(call, wr);
        Some(self.build_closure("<fewer parameters>", params, x.clone(), body))
    }

    /// The function converting an `any` value to `target`, a function type
    /// or a union with one function member whose other members `any`
    /// converts to: a function value becomes a closure of the type calling
    /// it at run time (its arguments as `any`, its result checked); other
    /// values convert to the other members (a `TypeError` when none fits).
    pub(crate) fn any_to_callable(&mut self, target: Ty) -> Option<hir::FuncId> {
        if let Some(&f) = self.any_casts.get(&target) {
            return Some(f);
        }
        let members = target.flat().members();
        let (fns, rest): (Vec<Ty>, Vec<Ty>) = members
            .into_iter()
            .partition(|m| m.signature().is_some() && !m.is_structural());
        let [fty] = fns[..] else {
            return None;
        };
        if fty.has_rest() {
            return None;
        }
        let rest = Ty::union(rest);
        if rest != Ty::Never && !(self.castable(rest) || rest.non_null().is_structural()) {
            return None;
        }
        let span = Span::default();
        let name = format!("<any as {target}>");
        // Reserved first: the result of the function type may be `target`.
        let id = self.push_synth_func(crate::synth::SynthFunc {
            name: name.clone(),
            params: vec![Ty::Any],
            ret: Some(target),
            hir: None,
            this_class: None,
            class_scope: None,
        });
        self.any_casts.insert(target, id);
        let opened_before = self.opened_ifaces.len();
        let value = || mk(ExprKind::Load(Place::Local(hir::LocalId(0))), Ty::Any, span);
        let adapter = self.any_fn_adapter(value(), fty);
        // (A function made as one of the type is itself.)
        let same = seq(Vec::new(), value(), fty, span);
        let adapter = mk(
            ExprKind::Cond {
                cond: Box::new(mk(
                    ExprKind::TypeTest {
                        expr: Box::new(value()),
                        test: hir::TypeTest::FnType(fty),
                    },
                    Ty::Bool,
                    span,
                )),
                then: Box::new(same),
                else_: Box::new(adapter),
            },
            fty,
            span,
        );
        let result = if rest == Ty::Never {
            adapter
        } else {
            let other = self.cast_dynamic(value(), rest);
            // (Wrapped: a conversion that only retypes keeps the cast's own
            // type.)
            let ty = other.ty;
            let other = seq(Vec::new(), other, ty, span);
            let other = self.coerce(other, target);
            let adapter = self.coerce(adapter, target);
            mk(
                ExprKind::Cond {
                    cond: Box::new(mk(
                        ExprKind::TypeTest {
                            expr: Box::new(value()),
                            test: hir::TypeTest::Function,
                        },
                        Ty::Bool,
                        span,
                    )),
                    then: Box::new(adapter),
                    else_: Box::new(other),
                },
                target,
                span,
            )
        };
        self.funcs[id.0 as usize].hir = Some(hir::Function {
            name,
            params: vec![hir::LocalId(0)],
            ret: target,
            locals: vec![hir::Local {
                name: "<value>".into(),
                ty: Ty::Any,
                boxed: false,
            }],
            body: vec![hir::Stmt::Return(Some(result))],
            span,
            captures: None,
        });
        let opened: Vec<Ty> =
            self.opened_ifaces[opened_before.min(self.opened_ifaces.len())..].to_vec();
        self.sticky_opened.extend(opened);
        Some(id)
    }

    /// A function taking its arguments as `...args: any[]` (an overload
    /// implementation, `readdir(...args: any[]): Promise<any>`) as one
    /// taking fixed parameters (`(path: string, options?: O) =>
    /// Promise<unknown>`): a function passing them as the rest, its result
    /// converted.
    pub(super) fn spread_rest_any_adapter(
        &mut self,
        x: &hir::Expr,
        target: Ty,
    ) -> Option<hir::Expr> {
        let (hp, _) = x.ty.signature()?;
        let (wp, wr) = target.signature()?;
        let rest_ty = *hp.last()?;
        let elem = rest_ty.elem().filter(|e| e.is_dynamic())?;
        let fixed = hp.len() - 1;
        if !x.ty.has_rest()
            || target.has_rest()
            || wp.len() < fixed
            || !self.params_accept(&hp, &wp[..fixed])
        {
            return None;
        }
        let params = Params::closure(target, x.span);
        let mut args = params.args_as(&hp[..fixed]);
        let mut items = Vec::new();
        for i in fixed..wp.len() {
            let (y, d) = self.speculate(|c| c.coerce(params.arg(i), elem));
            if d.has_errors() {
                return None;
            }
            items.push(y);
        }
        args.push(mk(ExprKind::ArrayLit(items), rest_ty, x.span));
        let mut call = params.call_captured(x.ty, args);
        if wr != Ty::Void {
            let (r, d) = self.speculate(|c| c.coerce(call, wr));
            if d.has_errors() {
                return None;
            }
            call = r;
        }
        let body = return_call(call, wr);
        Some(self.build_closure("<into rest any parameters>", params, x.clone(), body))
    }

    /// `x`, a function, as one of type `target` taking its last parameters
    /// as `...args: any[]` (`setTimeout`'s callback, as TypeScript allows):
    /// a closure calling it with the arguments, each checked and converted
    /// to its parameter's type (`undefined` for those not passed).
    pub(super) fn rest_any_adapter(&mut self, x: &hir::Expr, target: Ty) -> Option<hir::Expr> {
        let (hp, hr) = x.ty.signature()?;
        let (wp, wr) = target.signature()?;
        let rest_ty = *wp.last()?;
        let fixed = wp.len() - 1;
        if !target.has_rest()
            || x.ty.has_rest()
            || !rest_ty.elem().is_some_and(|e| e.is_dynamic())
            || hp.len() < fixed
            || !(hr == wr || wr == Ty::Void || wr.is_dynamic() || self.same_repr_subtype(hr, wr))
            || !self.params_accept(&hp, &wp[..fixed])
        {
            return None;
        }
        let elem = rest_ty.elem().expect("an array type");
        let span = x.span;
        let params = Params::closure(target, span);
        let mut args = params.args_as(&hp[..fixed]);
        for (i, &h) in hp[fixed..].iter().enumerate() {
            let index = mk(ExprKind::Const(Const::F64(i as f64)), Ty::F64, span);
            let item = Place::Elem {
                array: Box::new(params.arg(fixed)),
                index: Box::new(index),
            };
            let item = mk(ExprKind::Load(item), elem, span);
            args.push(if h.is_dynamic() {
                self.coerce(item, h)
            } else {
                let (y, d) = self.speculate(|c| c.cast_dynamic(item, h));
                if d.has_errors() {
                    return None;
                }
                y
            });
        }
        let call = params.call_captured(x.ty, args);
        // (A result as `unknown` / `any`: converted; `void` as `undefined`.)
        let body = if wr == Ty::Void || hr == wr || self.same_repr_subtype(hr, wr) {
            return_call_as(call, wr)
        } else if hr == Ty::Void {
            let undefined = ExprKind::Const(Const::Undefined);
            let undefined = self.coerce(mk(undefined, Ty::Undefined, span), wr);
            vec![hir::Stmt::Expr(call), hir::Stmt::Return(Some(undefined))]
        } else {
            vec![hir::Stmt::Return(Some(self.coerce(call, wr)))]
        };
        Some(self.build_closure("<rest any parameters>", params, x.clone(), body))
    }

    /// The function converting a value of `from`, a function type and
    /// `null` / `undefined`, to `target`, another function type (adapted,
    /// see `coerce`) and those: `None` when `from` is not such a union or
    /// the function does not convert.
    pub(super) fn optional_callback_adapter(
        &mut self,
        from: Ty,
        target: Ty,
    ) -> Option<hir::FuncId> {
        if !from.is_union() || target.is_dynamic() || from == target {
            return None;
        }
        let members = from.members();
        let (fns, rest): (Vec<Ty>, Vec<Ty>) = members.iter().partition(|m| m.signature().is_some());
        let [f] = fns[..] else {
            return None;
        };
        let targets = target.members();
        if targets.contains(&f)
            || !rest.iter().all(|m| m.is_nullish() && targets.contains(m))
            || !targets.iter().any(|m| m.signature().is_some())
        {
            return None;
        }
        let span = Span::default();
        let params = Params::function(&[from], span);
        let value = |ty| params.arg_as(0, ty);
        let (then, diags) = self.speculate(|c| c.coerce(value(f), target));
        if diags.has_errors() {
            return None;
        }
        let nullish = Ty::union(rest);
        let other = seq(Vec::new(), value(from), from, span);
        let other = self.narrow_expr(other, nullish);
        let other = self.coerce(other, target);
        let body = mk(
            ExprKind::Cond {
                cond: Box::new(mk(
                    ExprKind::TypeTest {
                        expr: Box::new(value(from)),
                        test: hir::TypeTest::Function,
                    },
                    Ty::Bool,
                    span,
                )),
                then: Box::new(then),
                else_: Box::new(other),
            },
            target,
            span,
        );
        let name = format!("<{from} as {target}>");
        let body = vec![hir::Stmt::Return(Some(body))];
        Some(self.build_func(name, params, target, body, &[]))
    }

    /// A closure of function type `fty` calling `f` (an `any` value) at
    /// run time: its arguments as `any`, its result converted to the
    /// type's.
    fn any_fn_adapter(&mut self, f: hir::Expr, fty: Ty) -> hir::Expr {
        let (_, ret) = fty.signature().expect("a function type");
        let params = Params::closure(fty, f.span);
        let mut args = vec![params.captured(Ty::Any)];
        args.extend(params.args());
        let call = self.any_prim(hir::InstPrim::ReflectApply, args, f.span);
        let body = if ret == Ty::Void || ret == Ty::Undefined {
            vec![hir::Stmt::Expr(call), hir::Stmt::Return(None)]
        } else {
            let result = if ret == Ty::Any || ret == Ty::Unknown {
                self.coerce(call, ret)
            } else {
                self.cast_dynamic(call, ret)
            };
            vec![hir::Stmt::Return(Some(result))]
        };
        self.build_closure(&format!("<any as {fty}>"), params, f, body)
    }

    /// `x`, a function with `any` (or `unknown`) parameters or result, as
    /// one of type `target` (`(e: any) => void` as `(e: KeyEvent) => void`,
    /// as TypeScript allows): a closure calling it with its arguments as
    /// `any`, its `any` result checked and converted to `target`'s.
    pub(super) fn dynamic_params_adapter(
        &mut self,
        x: &hir::Expr,
        target: Ty,
    ) -> Option<hir::Expr> {
        let (hp, hr) = x.ty.signature()?;
        let (wp, wr) = target.signature()?;
        let dynamic_param = |w: Ty, h: Ty| h.is_dynamic() && w != h;
        let dynamic_ret = hr.is_dynamic() && wr != hr && wr != Ty::Void;
        if hp.len() > wp.len()
            || x.ty.has_rest()
            || target.has_rest()
            || !(wp.iter().zip(&hp).any(|(&w, &h)| dynamic_param(w, h)) || dynamic_ret)
            || !(hr == wr || wr == Ty::Void || hr.is_dynamic() || self.same_repr_subtype(hr, wr))
            || !wp
                .iter()
                .zip(&hp)
                .all(|(&w, &h)| w == h || h.is_dynamic() || self.same_repr_subtype(w, h))
        {
            return None;
        }
        let params = Params::closure(target, x.span);
        let mut args = Vec::new();
        for (i, &h) in hp.iter().enumerate() {
            args.push(if h.is_dynamic() {
                self.coerce(params.arg(i), h)
            } else {
                params.arg_as(i, h)
            });
        }
        let call = params.call_captured(x.ty, args);
        let body = if wr != Ty::Void && hr.is_dynamic() && hr != wr {
            vec![hir::Stmt::Return(Some(self.cast_dynamic(call, wr)))]
        } else {
            return_call_as(call, wr)
        };
        Some(self.build_closure("<any parameters>", params, x.clone(), body))
    }

    /// A function as one returning a narrower type (`item as () => User`
    /// for `() => Row`, `User` a member of `Row`), with the same parameters
    /// or subtypes of them with the same representation: a function calling
    /// it whose result is checked at run time (the narrowing `as` of the
    /// result, a `TypeError` when it is not of the type).
    pub(crate) fn fn_downcast(
        &mut self,
        x: &hir::Expr,
        target: Ty,
        span: Span,
    ) -> Option<hir::Expr> {
        let (hp, hr) = x.ty.signature()?;
        let (wp, wr) = target.signature()?;
        if hp.len() != wp.len()
            || x.ty.has_rest() != target.has_rest()
            || hr == wr
            || !self.params_accept(&hp, &wp)
        {
            return None;
        }
        let params = Params::closure(target, span);
        let call = params.call_captured(x.ty, params.args_as(&hp));
        let (y, d) = self.speculate(|c| c.narrow_checked(call, wr));
        let checked = match &y.kind {
            ExprKind::UnboxValue(inner) => matches!(inner.kind, ExprKind::NonNull(_)),
            kind => matches!(kind, ExprKind::CheckedCast(_) | ExprKind::NonNull(_)),
        };
        if d.has_errors() || y.ty != wr || !checked {
            return None;
        }
        let body = return_call(y, wr);
        Some(self.build_closure("<as>", params, x.clone(), body))
    }
}
