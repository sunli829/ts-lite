//! Default parameter values and rest parameters (M7.2).
//!
//! A function keeps its full parameter list, so calls that pass every
//! argument cost nothing extra. A call that leaves out arguments with
//! defaults calls a *filler* instead: a function taking the given
//! arguments that computes the omitted ones in the callee's scope (they may
//! refer to the parameters before them) and then calls the function; it is
//! straight-line code and is usually inlined. A rest parameter is an array
//! parameter: the call packs the remaining arguments into an array, or
//! passes the array of a single spread argument as it is.

use tsl_diagnostics::{codes, Diagnostic, Span};
use tsl_hir::{self as hir, ExprKind, FuncId, LocalId, Place, Ty};
use tsl_syntax::ast;

use crate::{Binding, CheckState, Checker, FnCtx, FuncInfo, FuncSource, RetMode};

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

/// Whether parameter `i` has a default value AND is followed by a required
/// parameter (so callers trigger its default by passing `undefined`).
pub(crate) fn has_required_after(params: &[ast::Param], i: usize) -> bool {
    params[i].default.is_some()
        && params[i + 1..]
            .iter()
            .any(|q| q.default.is_none() && !q.optional && !q.rest)
}

/// Whether `e` can be checked twice without effects on the program (a
/// variable or a chain of property reads).
pub(crate) fn simple_operand(e: &ast::Expr) -> bool {
    match &e.kind {
        ast::ExprKind::Ident(_)
        | ast::ExprKind::Number { .. }
        | ast::ExprKind::Str(_)
        | ast::ExprKind::Bool(_)
        | ast::ExprKind::Null => true,
        ast::ExprKind::Member { object, .. } => simple_operand(object),
        ast::ExprKind::Index { object, index, .. } => {
            simple_operand(object) && simple_operand(index)
        }
        ast::ExprKind::Chain(x) => simple_operand(x),
        ast::ExprKind::Logical { lhs, rhs, .. } => simple_operand(lhs) && simple_operand(rhs),
        ast::ExprKind::Cond { cond, then, else_ } => {
            simple_operand(cond) && simple_operand(then) && simple_operand(else_)
        }
        ast::ExprKind::As { expr, .. }
        | ast::ExprKind::Satisfies { expr, .. }
        | ast::ExprKind::ConstAssert(expr)
        | ast::ExprKind::NonNull(expr)
        | ast::ExprKind::Unary { expr, .. } => simple_operand(expr),
        ast::ExprKind::Binary { lhs, rhs, .. } => simple_operand(lhs) && simple_operand(rhs),
        ast::ExprKind::Template { exprs, .. } => exprs.iter().all(simple_operand),
        // (Calls of simple operands: no closures to create twice.)
        ast::ExprKind::Call {
            callee,
            args,
            optional: false,
            ..
        } => simple_operand(callee) && args.iter().all(simple_operand),
        _ => false,
    }
}

impl Checker<'_> {
    /// The types of a parameter list: declared, or for a parameter without
    /// a type annotation, that of its default value (which may refer to
    /// the parameters before it).
    pub(crate) fn param_list_types(&mut self, params: &[ast::Param]) -> Vec<Ty> {
        let mut tys = Vec::new();
        for (i, p) in params.iter().enumerate() {
            let ty = match &p.ty {
                Some(t) => {
                    let ty = self.param_type_of(p, t);
                    if ty == Ty::Void {
                        self.error(
                            codes::TYPE_MISMATCH,
                            "a parameter cannot have type `void`",
                            p.span,
                        );
                    }
                    if p.rest
                        && ty != Ty::Error
                        && ty.elem().is_none()
                        && crate::typeops::tuple_elems(ty).is_none()
                    {
                        self.error(
                            codes::TYPE_MISMATCH,
                            format!(
                                "a rest parameter must have an array or tuple type, not `{ty}`"
                            ),
                            p.span,
                        );
                    }
                    ty
                }
                None => self.declared_param_type(p, &params[..i], &tys),
            };
            let ty = if has_required_after(params, i) && ty != Ty::Error {
                Ty::union([ty, Ty::Undefined])
            } else {
                ty
            };
            tys.push(ty);
        }
        tys
    }

    /// The type of a parameter without a type annotation: that of its
    /// default value, checked with the parameters before it in scope.
    pub(crate) fn declared_param_type(
        &mut self,
        p: &ast::Param,
        before: &[ast::Param],
        tys: &[Ty],
    ) -> Ty {
        let Some(d) = &p.default else {
            self.implicit_any(p);
            return Ty::Error;
        };
        let mut ctx = self.method_ctx(None, None, RetMode::Known(Ty::Void));
        for (q, &t) in before.iter().zip(tys) {
            let local = ctx.add_local(&q.name.name, t);
            self.declare_local(
                &mut ctx,
                &q.name,
                Binding::Local {
                    id: local,
                    mutable: true,
                },
            );
        }
        let (e, diags) = self.speculate(|c| c.check_expr(&mut ctx, d, None));
        if diags.has_errors() || e.ty == Ty::Error {
            self.diags.push(
                Diagnostic::error(
                    codes::IMPLICIT_ANY,
                    format!("parameter `{}` needs a type annotation", p.name.name),
                )
                .with_span(p.span)
                .with_help("its type cannot be inferred from the default value alone"),
            );
            return Ty::Error;
        }
        e.ty
    }

    /// The declared parameters of a function (empty if it has none in the
    /// source, like abstract method stubs).
    pub(crate) fn param_decls(&self, func: FuncId) -> Vec<ast::Param> {
        let module = self.module;
        match self.funcs[func.0 as usize].source {
            FuncSource::Function(i) => match &module.items[i] {
                ast::Item::Function(f) => f.params.clone(),
                _ => Vec::new(),
            },
            FuncSource::Method { class, method } => {
                self.class_decl(class).methods[method].params.clone()
            }
            FuncSource::Ctor { class } => {
                // A class without a constructor takes its base's arguments.
                let mut c = Some(class);
                while let Some(k) = c {
                    if let Some(ctor) = &self.class_decl(k).ctor {
                        return ctor.params.iter().map(|p| p.param.clone()).collect();
                    }
                    c = self.classes[k].parent;
                }
                Vec::new()
            }
            FuncSource::Abstract | FuncSource::Defaults { .. } => Vec::new(),
        }
    }

    /// Required parameters after a parameter with a default value are allowed
    /// (callers pass `undefined` for the defaulted parameter to trigger its
    /// default, just as in TypeScript).
    pub(crate) fn check_param_order(&mut self, _params: &[ast::Param]) {}

    /// The arguments of a call of `func`, and the function to call: `func`,
    /// or the filler of its omitted arguments. `checked` holds arguments
    /// already checked while inferring type arguments (or is empty).
    pub(crate) fn finish_call(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        func: FuncId,
        args: &[ast::Expr],
        checked: Vec<Option<hir::Expr>>,
        span: Span,
    ) -> (FuncId, Vec<hir::Expr>) {
        self.finish_call_inner(ctx, name, func, None, args, checked, span)
    }

    /// Like [`Self::finish_call`], when argument 0 has already been checked
    /// to `first` and `rest` corresponds to parameters `1..`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn finish_call_with_first(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        func: FuncId,
        first: hir::Expr,
        rest: &[ast::Expr],
        checked_rest: Vec<Option<hir::Expr>>,
        span: Span,
    ) -> (FuncId, Vec<hir::Expr>) {
        self.finish_call_inner(ctx, name, func, Some(first), rest, checked_rest, span)
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_call_inner(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        func: FuncId,
        first: Option<hir::Expr>,
        args: &[ast::Expr],
        checked: Vec<Option<hir::Expr>>,
        span: Span,
    ) -> (FuncId, Vec<hir::Expr>) {
        let params = self.funcs[func.0 as usize].params.clone();
        let decls = self.param_decls(func);
        // (A version for a number of rest arguments has one parameter per
        // argument; see `restspec`.)
        let decls = if decls.len() == params.len() && !self.rest_arity.contains_key(&func) {
            decls
        } else {
            Vec::new()
        };
        let rest = decls.last().is_some_and(|p| p.rest);
        let fixed = if rest { params.len() - 1 } else { params.len() };
        let mut checked = if checked.len() == args.len() {
            checked
        } else {
            vec![None; args.len()]
        };
        let mut out = Vec::new();
        let offset = if let Some(f0) = first {
            if !params.is_empty() {
                out.push(self.coerce(f0, params[0]));
            }
            1
        } else {
            0
        };
        let rest_fixed = fixed.saturating_sub(offset);
        let mut maybe_last = false;
        for (i, a) in args.iter().enumerate().take(rest_fixed) {
            if let ast::ExprKind::Spread(_) = a.kind {
                self.error(
                    codes::NOT_IMPLEMENTED,
                    "spread arguments are only implemented for rest parameters",
                    a.span,
                );
                out.push(crate::expr::error_expr(a.span));
                continue;
            }
            let pt = params[i + offset];
            // The last argument, for a parameter with a default value, may
            // be `undefined` (as TypeScript allows): a filler gives it the
            // default then.
            let defaulted = i + 1 == args.len()
                && decls.get(i + offset).is_some_and(|p| p.default.is_some())
                && !pt.is_nullable()
                && pt != Ty::Error;
            if defaulted {
                let ty = match &checked[i] {
                    Some(e) => Some(e.ty),
                    None if simple_operand(a) => {
                        let (e, _) = self.speculate(|c| c.check_expr(ctx, a, Some(pt)));
                        Some(e.ty)
                    }
                    None => None,
                };
                if ty.is_some_and(|t| t.is_nullable() && t.members().contains(&Ty::Undefined)) {
                    let wide = Ty::union([pt, Ty::Undefined]);
                    let e = match checked[i].take() {
                        Some(e) => self.coerce(e, wide),
                        None => self.check_expr_coerce(ctx, a, wide),
                    };
                    out.push(e);
                    maybe_last = true;
                    continue;
                }
            }
            let e = match checked[i].take() {
                Some(e) => self.coerce(e, pt),
                None => self.check_expr_coerce(ctx, a, pt),
            };
            out.push(e);
        }
        let total_args = args.len() + offset;
        let given = total_args.min(fixed);
        let mut callee = func;
        let mut count_ok = rest || total_args <= fixed;
        if maybe_last {
            callee = self.filler(func, given, func, true);
        } else if given < fixed {
            let missing = &decls.get(given..fixed).unwrap_or(&[]);
            if !missing.is_empty()
                && missing.iter().all(|p| p.default.is_some() || p.optional)
                && missing.iter().any(|p| p.default.is_some())
            {
                callee = self.default_filler(func, given, func);
            } else if params[given..fixed]
                .iter()
                .all(|t| t.is_nullable() || t.is_dynamic())
            {
                for &t in &params[given..fixed] {
                    out.push(mk(ExprKind::Const(hir::Const::Undefined), t, span));
                }
            } else {
                count_ok = false;
            }
        }
        if !count_ok {
            let min = decls
                .iter()
                .rposition(|p| p.default.is_none() && !p.optional && !p.rest)
                .map_or(0, |i| i + 1);
            let expected_min = min.saturating_sub(offset);
            let expected_fixed = fixed.saturating_sub(offset);
            let expected = if rest {
                format!("at least {expected_min}")
            } else if expected_min < expected_fixed {
                format!("{expected_min} to {expected_fixed}")
            } else {
                format!("{expected_fixed}")
            };
            self.error(
                codes::ARG_COUNT,
                format!(
                    "`{name}` takes {expected} argument{} but {} {} given",
                    if expected == "1" { "" } else { "s" },
                    args.len(),
                    if args.len() == 1 { "was" } else { "were" }
                ),
                span,
            );
        }
        if !rest {
            for (i, a) in args.iter().enumerate().skip(rest_fixed) {
                if checked[i].take().is_none() {
                    self.check_expr(ctx, a, None);
                }
            }
            return (callee, out);
        }
        // The rest parameter.
        let tail = args.get(rest_fixed..).unwrap_or(&[]);
        let checked = checked.split_off(rest_fixed.min(checked.len()));
        let array = self.rest_array_checked(ctx, tail, checked, params[fixed], span);
        out.push(array);
        (callee, out)
    }

    /// The array passed to a rest parameter of type `array_ty` for
    /// arguments `tail`.
    pub(crate) fn rest_array(
        &mut self,
        ctx: &mut FnCtx,
        tail: &[ast::Expr],
        array_ty: Ty,
        span: Span,
    ) -> hir::Expr {
        self.rest_array_checked(ctx, tail, vec![None; tail.len()], array_ty, span)
    }

    /// [`Self::rest_array`] with some arguments already checked.
    fn rest_array_checked(
        &mut self,
        ctx: &mut FnCtx,
        tail: &[ast::Expr],
        mut checked: Vec<Option<hir::Expr>>,
        array_ty: Ty,
        span: Span,
    ) -> hir::Expr {
        checked.resize_with(tail.len(), || None);
        // Tuple rest parameter: `function f(...args: [number, string])`.
        if let Some(elems) = crate::typeops::tuple_elems(array_ty) {
            if !elems.is_empty() {
                if let [ast::Expr {
                    kind: ast::ExprKind::Spread(inner),
                    ..
                }] = tail
                {
                    return self.check_expr_coerce(ctx, inner, array_ty);
                }
                let arr = ast::Expr {
                    kind: ast::ExprKind::Array(tail.to_vec()),
                    span,
                };
                return self.check_expr_coerce(ctx, &arr, array_ty);
            }
        }
        let elem = array_ty.elem().unwrap_or(Ty::Error);
        match tail {
            [ast::Expr {
                kind: ast::ExprKind::Spread(inner),
                ..
            }] if !self.spread_copies(ctx, inner, array_ty) => {
                self.check_expr_coerce(ctx, inner, array_ty)
            }
            _ if tail
                .iter()
                .any(|a| matches!(a.kind, ast::ExprKind::Spread(_))) =>
            {
                self.spread_array(ctx, tail, Some(array_ty), span)
            }
            _ => {
                let mut items = Vec::new();
                for (k, a) in tail.iter().enumerate() {
                    let e = match checked[k].take() {
                        Some(e) => self.coerce(e, elem),
                        None => self.check_expr_coerce(ctx, a, elem),
                    };
                    items.push(e);
                }
                mk(ExprKind::ArrayLit(items), array_ty, span)
            }
        }
    }

    /// Whether `...inner` passed to a rest parameter of type `array_ty`
    /// is copied element by element: its array does not convert to
    /// `array_ty` but its elements do (`f(...xs)` with `xs: (1 | 2)[]` and
    /// `...n: number[]`; a spread makes a new array, as in TypeScript).
    pub(crate) fn spread_copies(
        &mut self,
        ctx: &mut FnCtx,
        inner: &ast::Expr,
        array_ty: Ty,
    ) -> bool {
        let Some(elem) = array_ty.elem() else {
            return false;
        };
        let (t, _) = self.speculate(|c| c.check_expr(ctx, inner, None).ty);
        match t.elem() {
            Some(e) => !self.can_coerce_to(t, array_ty) && self.can_coerce_to(e, elem),
            // (Another iterable, `...bytes` of a `Uint8Array`, `...set`:
            // its elements, as in JavaScript.)
            None if t != Ty::Error && !t.is_dynamic() && t != Ty::Str => {
                let (e, d) = self.speculate(|c| c.iter_elem(t, inner.span));
                !d.has_errors() && e.is_some_and(|e| self.can_coerce_to(e, elem))
            }
            None => false,
        }
    }

    /// The number of arguments given to filler `f`, if it is one.
    pub(crate) fn filler_given(&self, f: FuncId) -> Option<usize> {
        match self.funcs[f.0 as usize].source {
            FuncSource::Defaults { provided, .. } => Some(provided),
            _ => None,
        }
    }

    /// Whether function `f` declares how to fill in its arguments after
    /// the first `given` (defaults or optional, at least one default).
    pub(crate) fn fills(&self, f: FuncId, given: usize) -> bool {
        let params = &self.funcs[f.0 as usize].params;
        let decls = self.param_decls(f);
        if decls.len() != params.len() {
            return false;
        }
        let fixed = decls.len() - decls.last().is_some_and(|p| p.rest) as usize;
        let missing = decls.get(given..fixed).unwrap_or(&[]);
        !missing.is_empty()
            && missing.iter().all(|p| p.default.is_some() || p.optional)
            && missing.iter().any(|p| p.default.is_some())
    }

    /// The filler that calls `target` with its first `given` arguments
    /// (and its rest parameter, if it has one), computing the others from
    /// the default values declared by `from`.
    pub(crate) fn default_filler(&mut self, target: FuncId, given: usize, from: FuncId) -> FuncId {
        self.filler(target, given, from, false)
    }

    /// [`Self::default_filler`]; with `maybe`, argument `given - 1` may be
    /// `undefined`, which gives that parameter its default value.
    fn filler(&mut self, target: FuncId, given: usize, from: FuncId, maybe: bool) -> FuncId {
        let key = (target, given, from);
        let known = if maybe {
            self.maybe_fillers.get(&key)
        } else {
            self.default_fillers.get(&key)
        };
        if let Some(&f) = known {
            return f;
        }
        if self.funcs[target.0 as usize].ret.is_none() {
            self.ensure_checked(target, None);
        }
        let info = &self.funcs[target.0 as usize];
        let decls = self.param_decls(target);
        let rest = decls.last().is_some_and(|p| p.rest);
        let mut params = info.params[..given].to_vec();
        if maybe {
            params[given - 1] = Ty::union([params[given - 1], Ty::Undefined]);
        }
        if rest {
            params.push(*info.params.last().expect("rest parameter"));
        }
        let id = FuncId(self.funcs.len() as u32);
        let filler = FuncInfo {
            name: format!("{}#{given}{}", info.name, if maybe { "?" } else { "" }),
            source: FuncSource::Defaults {
                target,
                provided: given,
                from,
            },
            params,
            ret: Some(info.ret.unwrap_or(Ty::Error)),
            state: CheckState::Pending,
            hir: None,
            exported: false,
            this_class: info.this_class,
            class_scope: info.class_scope,
            type_params: Vec::new(),
            type_args: info.type_args.clone(),
        };
        self.funcs.push(filler);
        if maybe {
            self.maybe_fillers.insert(key, id);
        } else {
            self.default_fillers.insert(key, id);
        }
        id
    }

    /// The body of filler `id` (see [`Checker::default_filler`]).
    pub(crate) fn check_defaults(
        &mut self,
        id: FuncId,
        target: FuncId,
        given: usize,
        from: FuncId,
    ) -> hir::Function {
        let info = &self.funcs[id.0 as usize];
        let (this_class, class_scope, ret, name) = (
            info.this_class,
            info.class_scope,
            info.ret.unwrap_or(Ty::Error),
            info.name.clone(),
        );
        let tys = self.funcs[target.0 as usize].params.clone();
        let decls = self.param_decls(from);
        let rest = decls.last().is_some_and(|p| p.rest);
        let fixed = if rest { tys.len() - 1 } else { tys.len() };
        let mut ctx = self.method_ctx(this_class, class_scope, RetMode::Known(ret));
        let mut params: Vec<LocalId> = if this_class.is_some() {
            vec![LocalId(0)]
        } else {
            Vec::new()
        };
        let mut args: Vec<hir::Expr> = Vec::new();
        if let Some(c) = this_class {
            args.push(mk(
                ExprKind::Load(Place::Local(LocalId(0))),
                self.classes[c].ty,
                Span::default(),
            ));
        }
        let declare = |this: &mut Self, ctx: &mut FnCtx, p: &ast::Param, ty: Ty| {
            let local = ctx.add_local(&p.name.name, ty);
            this.declare_local(
                ctx,
                &p.name,
                Binding::Local {
                    id: local,
                    mutable: true,
                },
            );
            local
        };
        let maybe = self.maybe_fillers.get(&(target, given, from)) == Some(&id);
        let mut body = Vec::new();
        for i in 0..given {
            if maybe && i == given - 1 {
                // `p = raw === undefined ? <default> : raw`.
                let span = decls[i].span;
                let raw_ty = Ty::union([tys[i], Ty::Undefined]);
                let raw = ctx.add_local("#raw", raw_ty);
                params.push(raw);
                let load = mk(ExprKind::Load(Place::Local(raw)), raw_ty, span);
                let test = self.null_compare(load.clone(), hir::TypeTest::Undefined, true, span);
                let default = match &decls[i].default {
                    Some(d) => self.check_expr_coerce(&mut ctx, d, tys[i]),
                    None => crate::expr::error_expr(span),
                };
                let value = self.narrow_expr(load, tys[i]);
                let init = mk(
                    ExprKind::Cond {
                        cond: Box::new(test),
                        then: Box::new(default),
                        else_: Box::new(value),
                    },
                    tys[i],
                    span,
                );
                let local = declare(self, &mut ctx, &decls[i], tys[i]);
                body.push(hir::Stmt::Let { local, init });
                args.push(mk(ExprKind::Load(Place::Local(local)), tys[i], span));
                continue;
            }
            let local = declare(self, &mut ctx, &decls[i], tys[i]);
            params.push(local);
            args.push(mk(
                ExprKind::Load(Place::Local(local)),
                tys[i],
                decls[i].span,
            ));
        }
        let rest_local = rest.then(|| {
            let local = declare(self, &mut ctx, &decls[fixed], tys[fixed]);
            params.push(local);
            local
        });
        for i in given..fixed {
            let init = match &decls[i].default {
                Some(d) => self.check_expr_coerce(&mut ctx, d, tys[i]),
                None => mk(
                    ExprKind::Const(hir::Const::Undefined),
                    tys[i],
                    decls[i].span,
                ),
            };
            let local = declare(self, &mut ctx, &decls[i], tys[i]);
            body.push(hir::Stmt::Let { local, init });
            args.push(mk(
                ExprKind::Load(Place::Local(local)),
                tys[i],
                decls[i].span,
            ));
        }
        if let Some(local) = rest_local {
            args.push(mk(
                ExprKind::Load(Place::Local(local)),
                tys[fixed],
                decls[fixed].span,
            ));
        }
        let call = mk(ExprKind::Call { func: target, args }, ret, Span::default());
        if ret == Ty::Void {
            body.push(hir::Stmt::Expr(call));
            body.push(hir::Stmt::Return(None));
        } else {
            body.push(hir::Stmt::Return(Some(call)));
        }
        hir::Function {
            name,
            params,
            ret,
            locals: ctx.locals,
            body,
            span: Span::default(),
            captures: None,
        }
    }
}
