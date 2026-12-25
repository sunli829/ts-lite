//! Overload resolution for functions, instance methods, static methods, and
//! generic functions/methods.

use tsl_diagnostics::map::{HashMap, HashSet};

use tsl_diagnostics::{codes, Diagnostic, Severity, Span};
use tsl_hir::{self as hir, ExprKind, FuncId, Ty};
use tsl_syntax::ast;

use crate::{
    class::{GenericMethod, MethodInfo},
    expr::{error_expr, mk},
    generics::GenericSig,
    typeops, Checker, FnCtx, FuncSource,
};

/// A resolved non-generic overload signature of a function or method.
#[derive(Clone)]
pub(crate) struct Overload {
    pub params: Vec<Ty>,
    pub has_rest: bool,
    /// The values of parameters of literal types (`kind: "a" | "b"`),
    /// which select the signature for literal arguments.
    pub literals: Vec<Option<Vec<hir::Const>>>,
    pub ret: Ty,
}

/// Non-generic function/method whose overload signatures contain type params.
#[derive(Clone)]
pub(crate) struct GenericOverloads {
    pub outer: Vec<(String, Ty)>,
    pub sigs: Vec<ast::OverloadSig>,
    /// The namespace the signatures are declared in.
    pub ns: String,
}

/// How an overloaded call invokes its implementation.
pub(crate) enum OverloadTarget<'a> {
    /// Top-level function or static method (no receiver).
    Direct,
    /// Instance method on `obj` of `class` (supports virtual dispatch &
    /// fillers).
    Instance {
        obj: hir::Expr,
        class: usize,
        method: &'a MethodInfo,
    },
    /// `super.method(...)` (direct call with `this` as receiver).
    Super { this: hir::Expr },
    /// `new Class(...)` constructor call.
    New { class: hir::ClassId, ty: Ty },
}

/// A function's predicate and overloads, resolved before its `FuncId` is
/// taken (resolving them may instantiate generics, which add functions).
pub(crate) struct PendingSigs {
    predicate: Option<crate::ResolvedPredicate>,
    overloads: Option<PendingOverloads>,
}

enum PendingOverloads {
    Generic(GenericOverloads),
    Plain(Vec<Overload>),
}

impl Checker<'_> {
    /// Resolves the predicate (`params`, `ret`) and the overloads of a
    /// function; `outer` are the type arguments of its class.
    pub(crate) fn pending_sigs(
        &mut self,
        params: &[ast::Param],
        ret: Option<&ast::TypeExpr>,
        overloads: &[ast::OverloadSig],
        outer: Vec<(String, Ty)>,
    ) -> PendingSigs {
        let predicate = self.resolve_predicate(params, ret);
        let overloads = if overloads.is_empty() {
            None
        } else if overloads.iter().any(|o| !o.type_params.is_empty()) {
            Some(PendingOverloads::Generic(GenericOverloads {
                outer,
                sigs: overloads.to_vec(),
                ns: self.ns.clone(),
            }))
        } else {
            Some(PendingOverloads::Plain(self.resolve_overloads(overloads)))
        };
        PendingSigs {
            predicate,
            overloads,
        }
    }

    /// Records `sigs` for the function `id`.
    pub(crate) fn register_sigs(&mut self, id: FuncId, sigs: PendingSigs) {
        if let Some(pred) = sigs.predicate {
            self.predicates.insert(id, pred);
        }
        match sigs.overloads {
            Some(PendingOverloads::Generic(g)) => {
                self.generic_overloads.insert(id, g);
            }
            Some(PendingOverloads::Plain(o)) => {
                self.overloads.insert(id, o);
            }
            None => {}
        }
    }

    /// Resolves non-generic overload signatures in the current `type_env`.
    pub(crate) fn resolve_overloads(&mut self, sigs: &[ast::OverloadSig]) -> Vec<Overload> {
        sigs.iter()
            .map(|o| {
                let mut params = self.param_list_types(&o.params);
                for (p, ty) in o.params.iter().zip(params.iter_mut()) {
                    if p.default.is_some() && *ty != Ty::Error {
                        *ty = Ty::union([*ty, Ty::Undefined]);
                    }
                }
                Overload {
                    params,
                    has_rest: o.params.last().is_some_and(|p| p.rest),
                    literals: o
                        .params
                        .iter()
                        .map(|p| p.ty.as_ref().and_then(typeops::literal_values))
                        .collect(),
                    ret: self.resolve_type(&o.ret),
                }
            })
            .collect()
    }

    /// Checks `args` against a candidate overload's `(params, has_rest)`,
    /// reusing any expressions already checked in `checked`. Returns the
    /// updated `checked` vector (indexed by AST argument position) on success.
    pub(crate) fn check_overload_args(
        &mut self,
        ctx: &mut FnCtx,
        params: &[Ty],
        has_rest: bool,
        args: &[ast::Expr],
        mut checked: Vec<Option<hir::Expr>>,
    ) -> Option<Vec<Option<hir::Expr>>> {
        if checked.len() != args.len() {
            checked = vec![None; args.len()];
        }
        let fixed = if has_rest {
            params.len().saturating_sub(1)
        } else {
            params.len()
        };
        if !has_rest && args.len() > fixed {
            return None;
        }
        if args.len() < fixed
            && !params[args.len()..fixed]
                .iter()
                .all(|t| t.is_nullable() || t.is_dynamic())
        {
            return None;
        }
        let mark = self.diags.len();
        for (i, a) in args.iter().enumerate().take(fixed) {
            if matches!(a.kind, ast::ExprKind::Spread(_)) {
                return None;
            }
            let e = match checked[i].take() {
                Some(e) => self.coerce(e, params[i]),
                None => self.check_expr_coerce(ctx, a, params[i]),
            };
            checked[i] = Some(e);
        }
        if has_rest && args.len() > fixed {
            let rest_ty = params[fixed];
            let tail = &args[fixed..];
            if let Some(tuple_es) = crate::typeops::tuple_elems(rest_ty) {
                if !tuple_es.is_empty() {
                    if tail.len() == 1 {
                        if let ast::ExprKind::Spread(inner) = &tail[0].kind {
                            let _ = self.check_expr_coerce(ctx, inner, rest_ty);
                        } else if tuple_es.len() == 1 {
                            let e = match checked[fixed].take() {
                                Some(e) => self.coerce(e, tuple_es[0]),
                                None => self.check_expr_coerce(ctx, &tail[0], tuple_es[0]),
                            };
                            checked[fixed] = Some(e);
                        } else {
                            return None;
                        }
                    } else if tail.len() == tuple_es.len() {
                        for (offset, (a, &et)) in tail.iter().zip(&tuple_es).enumerate() {
                            if matches!(a.kind, ast::ExprKind::Spread(_)) {
                                return None;
                            }
                            let idx = fixed + offset;
                            let e = match checked[idx].take() {
                                Some(e) => self.coerce(e, et),
                                None => self.check_expr_coerce(ctx, a, et),
                            };
                            checked[idx] = Some(e);
                        }
                    } else {
                        return None;
                    }
                }
            } else {
                let elem_ty = rest_ty.elem().unwrap_or(Ty::Error);
                for (offset, a) in tail.iter().enumerate() {
                    if let ast::ExprKind::Spread(inner) = &a.kind {
                        if !self.spread_copies(ctx, inner, rest_ty) {
                            let _ = self.check_expr_coerce(ctx, inner, rest_ty);
                        }
                    } else {
                        let idx = fixed + offset;
                        let e = match checked[idx].take() {
                            Some(e) => self.coerce(e, elem_ty),
                            None => self.check_expr_coerce(ctx, a, elem_ty),
                        };
                        checked[idx] = Some(e);
                    }
                }
            }
        }
        if self
            .diags
            .iter()
            .skip(mark)
            .any(|d| d.severity == Severity::Error)
        {
            // (The errors are left for the caller: it reports the last
            // overload's with the mismatch.)
            return None;
        }
        Some(checked)
    }

    /// Converts an implementation's return value to the selected overload's
    /// return type, checking at run time when narrowing is required.
    pub(crate) fn convert_overload_ret(
        &mut self,
        call: hir::Expr,
        impl_ret: Ty,
        ov_ret: Ty,
    ) -> hir::Expr {
        if impl_ret == ov_ret || impl_ret == Ty::Error || ov_ret == Ty::Error {
            return call;
        }
        // (An `unknown` result, an interface's overloads' dispatch for
        // `void` and a value: converted as `any` is, the same value.)
        let mut call = call;
        if call.ty == Ty::Unknown && !ov_ret.is_dynamic() {
            call.ty = Ty::Any;
        }
        let mark = self.diags.len();
        let y = self.coerce(call.clone(), ov_ret);
        if !self
            .diags
            .iter()
            .skip(mark)
            .any(|d| d.severity == Severity::Error)
        {
            return y;
        }
        self.diags.truncate(mark);
        self.narrow_checked(call, ov_ret)
    }

    /// Arguments checked against the selected overload signature that do not
    /// convert to the implementation's parameter type (as an object literal
    /// typed by the signature, `{ encoding: string }`, does not convert to
    /// `EncodingOptions`) are checked again from the source against the
    /// implementation's parameter (as in TypeScript, the implementation only
    /// has to be compatible with its overloads). Lambdas keep the signature's
    /// contextual types unless they do not convert (a lambda returning
    /// `boolean` for a signature's `=> boolean` and an implementation's
    /// `=> unknown`: checked again with the implementation's).
    fn recheck_for_impl(
        &mut self,
        id: FuncId,
        args: &[ast::Expr],
        mut checked: Vec<Option<hir::Expr>>,
    ) -> Vec<Option<hir::Expr>> {
        let params = self.funcs[id.0 as usize].params.clone();
        // (Arguments for a rest parameter are its elements.)
        let rest = self.param_decls(id).last().is_some_and(|p| p.rest) && !params.is_empty();
        let fixed = if rest { params.len() - 1 } else { params.len() };
        if checked.len() != args.len() || (!rest && args.len() > params.len()) {
            return checked;
        }
        for (i, a) in args.iter().enumerate() {
            if matches!(a.kind, ast::ExprKind::Spread(_)) {
                continue;
            }
            let Some(e) = &checked[i] else {
                continue;
            };
            let param = if i < fixed {
                params[i]
            } else {
                params[fixed].elem().unwrap_or(Ty::Error)
            };
            let mark = self.diags.len();
            let _ = self.coerce(e.clone(), param);
            let failed = self
                .diags
                .iter()
                .skip(mark)
                .any(|d| d.severity == Severity::Error);
            self.diags.truncate(mark);
            if failed {
                checked[i] = None;
            }
        }
        checked
    }

    /// Emits a call to concrete implementation `id` with `target` and converts
    /// its result to `ov_ret`.
    #[allow(clippy::too_many_arguments)]
    fn emit_concrete_overload(
        &mut self,
        ctx: &mut FnCtx,
        target: OverloadTarget<'_>,
        id: FuncId,
        name: &str,
        args: &[ast::Expr],
        checked: Vec<Option<hir::Expr>>,
        ov_ret: Ty,
        span: Span,
    ) -> hir::Expr {
        if self.funcs[id.0 as usize].ret.is_none() {
            self.ensure_checked(id, Some(span));
        }
        let checked = self.recheck_for_impl(id, args, checked);
        let (callee, rest) = self.finish_call(ctx, name, id, args, checked, span);
        let impl_ret = self.funcs[id.0 as usize].ret.unwrap_or(Ty::Error);
        let call = match target {
            OverloadTarget::Direct => mk(
                ExprKind::Call {
                    func: callee,
                    args: rest,
                },
                impl_ret,
                span,
            ),
            OverloadTarget::Super { this } => {
                let mut all = vec![this];
                all.extend(rest);
                mk(
                    ExprKind::Call {
                        func: callee,
                        args: all,
                    },
                    impl_ret,
                    span,
                )
            }
            OverloadTarget::Instance { obj, class, method } => {
                let mut all = vec![obj];
                all.extend(rest);
                let kind = if let Some(given) = self.filler_given(callee) {
                    if self.is_virtual(class, method.slot) {
                        ExprKind::CallVirtual {
                            slot: self.filler_slot(class, name, given),
                            args: all,
                        }
                    } else {
                        ExprKind::Call {
                            func: callee,
                            args: all,
                        }
                    }
                } else if self.is_virtual(class, method.slot) {
                    ExprKind::CallVirtual {
                        slot: method.slot,
                        args: all,
                    }
                } else {
                    ExprKind::Call {
                        func: self.direct_func(class, method.slot, method.func),
                        args: all,
                    }
                };
                mk(kind, impl_ret, span)
            }
            OverloadTarget::New { class, ty } => {
                return mk(
                    ExprKind::New {
                        class,
                        ctor: callee,
                        args: rest,
                    },
                    ty,
                    span,
                );
            }
        };
        self.convert_overload_ret(call, impl_ret, ov_ret)
    }

    /// A call of a non-generic function or method with non-generic overload
    /// signatures (`self.overloads[&id]`).
    pub(crate) fn overload_call_with(
        &mut self,
        ctx: &mut FnCtx,
        target: OverloadTarget<'_>,
        id: FuncId,
        name: &str,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let sigs = self.overloads[&id].clone();
        let mut last: Vec<Diagnostic> = Vec::new();
        for sig in &sigs {
            let literal_mismatch = args.iter().zip(&sig.literals).any(|(a, lits)| {
                lits.as_ref()
                    .is_some_and(|vs| self.const_of(ctx, a).is_some_and(|c| !vs.contains(&c)))
            });
            if literal_mismatch {
                continue;
            }
            let mark = self.diags.len();
            let Some(checked) =
                self.check_overload_args(ctx, &sig.params, sig.has_rest, args, Vec::new())
            else {
                keep_errors(&mut last, self.diags.split_off(mark));
                continue;
            };
            return self
                .emit_concrete_overload(ctx, target, id, name, args, checked, sig.ret, span);
        }
        for a in args {
            let mark = self.diags.len();
            self.check_expr(ctx, a, None);
            self.diags.truncate(mark);
        }
        let list: Vec<String> = sigs
            .iter()
            .map(|o| {
                let ps: Vec<String> = o.params.iter().map(|t| t.to_string()).collect();
                format!("`{name}({}): {}`", ps.join(", "), o.ret)
            })
            .collect();
        self.diags.push(
            Diagnostic::error(
                codes::TYPE_MISMATCH,
                format!("no overload of `{name}` matches this call"),
            )
            .with_span(span)
            .with_note(format!("the overloads are {}", list.join(", "))),
        );
        for d in last {
            if d.severity == Severity::Error {
                self.diags.push(d);
            }
        }
        error_expr(span)
    }

    /// Calls a nested overloaded function value (`local_overloads`), selecting
    /// the matching overload signature and narrowing the implementation's
    /// return type to that signature's return type.
    pub(crate) fn overload_call_value(
        &mut self,
        ctx: &mut FnCtx,
        callee: hir::Expr,
        sigs: Vec<Overload>,
        name: &str,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let mut last: Vec<Diagnostic> = Vec::new();
        for sig in &sigs {
            let literal_mismatch = args.iter().zip(&sig.literals).any(|(a, lits)| {
                lits.as_ref()
                    .is_some_and(|vs| self.const_of(ctx, a).is_some_and(|c| !vs.contains(&c)))
            });
            if literal_mismatch {
                continue;
            }
            let mark = self.diags.len();
            if self
                .check_overload_args(ctx, &sig.params, sig.has_rest, args, Vec::new())
                .is_none()
            {
                keep_errors(&mut last, self.diags.split_off(mark));
                continue;
            }
            let call = self.call_value(ctx, callee, args, span);
            let impl_ret = call.ty;
            return self.convert_overload_ret(call, impl_ret, sig.ret);
        }
        for a in args {
            let mark = self.diags.len();
            self.check_expr(ctx, a, None);
            self.diags.truncate(mark);
        }
        let list: Vec<String> = sigs
            .iter()
            .map(|o| {
                let ps: Vec<String> = o.params.iter().map(|t| t.to_string()).collect();
                format!("`{name}({}): {}`", ps.join(", "), o.ret)
            })
            .collect();
        self.diags.push(
            Diagnostic::error(
                codes::TYPE_MISMATCH,
                format!("no overload of `{name}` matches this call"),
            )
            .with_span(span)
            .with_note(format!("the overloads are {}", list.join(", "))),
        );
        for d in last {
            if d.severity == Severity::Error {
                self.diags.push(d);
            }
        }
        error_expr(span)
    }

    /// Matches a call against AST overload signatures where one or more
    /// signatures (or the implementation) may be generic: the first of
    /// `overloads` matching a call with `args` (after a receiver of type
    /// `first`, checked already, for parameter 0), with its type arguments,
    /// return type and the checked arguments; `ns` is the namespace the
    /// signatures are declared in.
    #[allow(clippy::type_complexity, clippy::too_many_arguments)]
    pub(crate) fn match_generic_overload(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        overloads: &[ast::OverloadSig],
        outer: &[(String, Ty)],
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
        first: Option<Ty>,
        ns: &str,
    ) -> Option<(Vec<(String, Ty)>, Ty, Vec<Option<hir::Expr>>)> {
        let saved_expected = self.call_expected;
        // (The errors of the last overload tried, reported with the
        // mismatch, as TypeScript does.)
        let mut last: Vec<Diagnostic> = Vec::new();
        // (The errors every overload tried gave: an argument's own, `<If
        // when={c}>{<V bad={1} />}</If>`, reported alone.)
        let mut common: Option<Vec<Diagnostic>> = None;
        for ov in overloads {
            // Check explicit type argument arity against this overload.
            if !type_args.is_empty() {
                let req = ov
                    .type_params
                    .iter()
                    .filter(|p| p.default.is_none())
                    .count();
                // (With a receiver, the type parameters it gives take none;
                // see `infer_call_inner`.)
                if (type_args.len() < req && first.is_none())
                    || type_args.len() > ov.type_params.len()
                {
                    continue;
                }
            }
            // Quick literal-type mismatch check.
            let literal_mismatch = args.iter().zip(&ov.params).any(|(a, p)| {
                p.ty.as_ref()
                    .and_then(typeops::literal_values)
                    .is_some_and(|vs| self.const_of(ctx, a).is_some_and(|c| !vs.contains(&c)))
            });
            if literal_mismatch {
                continue;
            }
            let mark = self.diags.len();
            self.call_expected = saved_expected;
            let (ov_env, pre_checked) = if !ov.type_params.is_empty() {
                let ov_sig = GenericSig {
                    type_params: &ov.type_params,
                    params: &ov.params,
                    ret: Some(&ov.ret),
                    outer: outer.to_vec(),
                    ns: ns.to_string(),
                };
                let inferred = match first {
                    Some(t) => self.infer_call_with_first(ctx, &ov_sig, t, type_args, args, span),
                    None => self.infer_call(ctx, &ov_sig, type_args, args, span),
                };
                let Some((ov_tys, checked)) = inferred else {
                    let found = self.diags.split_off(mark);
                    intersect_errors(&mut common, &found);
                    keep_errors(&mut last, found);
                    continue;
                };
                let Some(env) = self.type_arguments(&ov.type_params, &ov_tys, name, span) else {
                    let found = self.diags.split_off(mark);
                    intersect_errors(&mut common, &found);
                    keep_errors(&mut last, found);
                    continue;
                };
                (env, checked)
            } else {
                (Vec::new(), vec![None; args.len()])
            };
            if self
                .diags
                .iter()
                .skip(mark)
                .any(|d| d.severity == Severity::Error)
            {
                let found = self.diags.split_off(mark);
                intersect_errors(&mut common, &found);
                keep_errors(&mut last, found);
                continue;
            }
            let mut full_env = outer.to_vec();
            full_env.extend(ov_env.iter().cloned());
            // (The signature's types are resolved where it is declared.)
            let (ov_params, ov_ret) = self.with_ns(ns.to_string(), |this| {
                this.with_type_env(&full_env, |this| {
                    let ps = this.param_list_types(&ov.params);
                    let ret = this.resolve_type(&ov.ret);
                    (ps, ret)
                })
            });
            let ov_has_rest = ov.params.last().is_some_and(|p| p.rest);
            let ov_params = match first {
                Some(t) => match ov_params.split_first() {
                    Some((&p0, rest)) if self.can_coerce_to(t, p0) => rest.to_vec(),
                    _ => {
                        let found = self.diags.split_off(mark);
                        intersect_errors(&mut common, &found);
                        keep_errors(&mut last, found);
                        continue;
                    }
                },
                None => ov_params,
            };
            let Some(checked) =
                self.check_overload_args(ctx, &ov_params, ov_has_rest, args, pre_checked)
            else {
                let found = self.diags.split_off(mark);
                intersect_errors(&mut common, &found);
                keep_errors(&mut last, found);
                continue;
            };
            if self
                .diags
                .iter()
                .skip(mark)
                .any(|d| d.severity == Severity::Error)
            {
                let found = self.diags.split_off(mark);
                intersect_errors(&mut common, &found);
                keep_errors(&mut last, found);
                continue;
            }
            return Some((ov_env, ov_ret, checked));
        }
        self.call_expected = saved_expected;
        if let Some(c) = common.filter(|c| !c.is_empty()) {
            for d in c {
                self.diags.push(d);
            }
            return None;
        }
        for a in args {
            let mark = self.diags.len();
            self.check_expr(ctx, a, None);
            self.diags.truncate(mark);
        }
        self.diags.push(
            Diagnostic::error(
                codes::TYPE_MISMATCH,
                format!("no overload of `{name}` matches this call"),
            )
            .with_span(span),
        );
        for d in last {
            if d.severity == Severity::Error {
                self.diags.push(d);
            }
        }
        None
    }

    /// Computes type arguments for a generic implementation after an overload
    /// signature has matched.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn infer_impl_type_args(
        &mut self,
        impl_type_params: &[ast::TypeParam],
        impl_params: &[ast::Param],
        impl_ret: Option<&ast::TypeExpr>,
        outer: &[(String, Ty)],
        ov_env: &[(String, Ty)],
        ov_ret: Ty,
        checked: &[Option<hir::Expr>],
    ) -> Vec<Ty> {
        let vars: HashSet<String> = impl_type_params
            .iter()
            .map(|p| p.name.name.clone())
            .collect();
        let mut bindings: HashMap<String, Ty> = HashMap::default();
        for (n, t) in ov_env {
            if vars.contains(n) {
                bindings.insert(n.clone(), *t);
            }
        }
        for (i, p) in impl_params.iter().enumerate() {
            let Some(te) = &p.ty else {
                continue;
            };
            if p.rest {
                if let Some(Some(e)) = checked.get(i) {
                    self.unify_te(te, Ty::array(e.ty), &vars, &mut bindings);
                }
            } else if let Some(Some(e)) = checked.get(i) {
                self.unify_te(te, e.ty, &vars, &mut bindings);
            }
        }
        if let Some(ret_te) = impl_ret {
            self.unify_te(ret_te, ov_ret, &vars, &mut bindings);
        }
        let mut env = outer.to_vec();
        let mut out = Vec::with_capacity(impl_type_params.len());
        for p in impl_type_params {
            let t = if let Some(&t) = bindings.get(&p.name.name) {
                t
            } else if let Some(d) = &p.default {
                self.with_type_env(&env, |this| this.resolve_type(d))
            } else {
                Ty::Unknown
            };
            env.push((p.name.name.clone(), t));
            out.push(t);
        }
        out
    }

    /// Calls a concrete (non-generic) function or method whose overload
    /// signatures contain type parameters (`self.generic_overloads[&id]`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn concrete_generic_overload_call(
        &mut self,
        ctx: &mut FnCtx,
        target: OverloadTarget<'_>,
        id: FuncId,
        name: &str,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let GenericOverloads { outer, sigs, ns } = self.generic_overloads[&id].clone();
        let Some((_ov_env, ov_ret, checked)) =
            self.match_generic_overload(ctx, name, &sigs, &outer, type_args, args, span, None, &ns)
        else {
            return error_expr(span);
        };
        self.emit_concrete_overload(ctx, target, id, name, args, checked, ov_ret, span)
    }

    /// Calls a generic top-level function that has overload signatures.
    pub(crate) fn generic_fn_overload_call(
        &mut self,
        ctx: &mut FnCtx,
        template: FuncId,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let FuncSource::Function(item) = self.funcs[template.0 as usize].source else {
            unreachable!()
        };
        let module = self.module;
        let decl = match &module.items[item] {
            ast::Item::Function(d) => d,
            _ => unreachable!(),
        };
        let ns = self.item_ns(item);
        let Some((ov_env, ov_ret, checked)) = self.match_generic_overload(
            ctx,
            &decl.name.name,
            &decl.overloads,
            &[],
            type_args,
            args,
            span,
            None,
            &ns,
        ) else {
            return error_expr(span);
        };
        let impl_tys = self.infer_impl_type_args(
            &decl.type_params,
            &decl.params,
            decl.ret.as_ref(),
            &[],
            &ov_env,
            ov_ret,
            &checked,
        );
        let Some(func) = self.instantiate_fn(template, impl_tys, span) else {
            return error_expr(span);
        };
        self.emit_concrete_overload(
            ctx,
            OverloadTarget::Direct,
            func,
            &decl.name.name,
            args,
            checked,
            ov_ret,
            span,
        )
    }

    /// Calls a generic instance method with overload signatures.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn generic_method_overload_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        class: usize,
        g: GenericMethod,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let decl = self.class_decl(g.owner);
        let m = &decl.methods[g.mi];
        self.check_access(ctx, g.access, g.owner, &m.name.name, span);
        let outer = self.classes[g.owner].type_args.clone();
        let ns = self.class_ns(g.owner);
        let Some((ov_env, ov_ret, checked)) = self.match_generic_overload(
            ctx,
            &m.name.name,
            &m.overloads,
            &outer,
            type_args,
            args,
            span,
            None,
            &ns,
        ) else {
            return error_expr(span);
        };
        let impl_tys = self.infer_impl_type_args(
            &m.type_params,
            &m.params,
            m.ret.as_ref(),
            &outer,
            &ov_env,
            ov_ret,
            &checked,
        );
        if self
            .instantiate_method(g.owner, g.mi, impl_tys.clone(), span)
            .is_none()
        {
            return error_expr(span);
        }
        let slot = self.generic_slot(class, &g.name, &impl_tys);
        let Some(&func) = self.classes[class].vtable.get(slot as usize) else {
            return error_expr(span);
        };
        let impl_ret = self.method_ret(func, span);
        let (callee, rest) = self.finish_call(ctx, &g.name, func, args, checked, span);
        let mut all = vec![obj];
        all.extend(rest);
        let kind = if callee != func {
            ExprKind::Call {
                func: callee,
                args: all,
            }
        } else if self.is_virtual(class, slot) {
            ExprKind::CallVirtual { slot, args: all }
        } else {
            ExprKind::Call {
                func: self.direct_func(class, slot, func),
                args: all,
            }
        };
        let call = mk(kind, impl_ret, span);
        self.convert_overload_ret(call, impl_ret, ov_ret)
    }

    /// Calls a generic static or `super` method with overload signatures.
    pub(crate) fn generic_direct_overload_call(
        &mut self,
        ctx: &mut FnCtx,
        this: Option<hir::Expr>,
        g: GenericMethod,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let decl = self.class_decl(g.owner);
        let m = &decl.methods[g.mi];
        self.check_access(ctx, g.access, g.owner, &m.name.name, span);
        let outer = self.classes[g.owner].type_args.clone();
        let ns = self.class_ns(g.owner);
        let Some((ov_env, ov_ret, checked)) = self.match_generic_overload(
            ctx,
            &m.name.name,
            &m.overloads,
            &outer,
            type_args,
            args,
            span,
            None,
            &ns,
        ) else {
            return error_expr(span);
        };
        let impl_tys = self.infer_impl_type_args(
            &m.type_params,
            &m.params,
            m.ret.as_ref(),
            &outer,
            &ov_env,
            ov_ret,
            &checked,
        );
        let Some(func) = self.instantiate_method(g.owner, g.mi, impl_tys, span) else {
            return error_expr(span);
        };
        let target = match this {
            Some(this) => OverloadTarget::Super { this },
            None => OverloadTarget::Direct,
        };
        self.emit_concrete_overload(ctx, target, func, &g.name, args, checked, ov_ret, span)
    }
}

/// Keeps `found` as the errors of the last overload tried that had any.
/// Keeps in `common` the errors of `found` it has (all of them for the
/// first overload tried).
pub(crate) fn intersect_errors(common: &mut Option<Vec<Diagnostic>>, found: &[Diagnostic]) {
    let errors = found.iter().filter(|d| d.severity == Severity::Error);
    match common {
        None => *common = Some(errors.cloned().collect()),
        Some(c) => {
            let errors: Vec<&Diagnostic> = errors.collect();
            c.retain(|d| {
                errors
                    .iter()
                    .any(|e| e.span == d.span && e.message == d.message)
            });
        }
    }
}

pub(crate) fn keep_errors(last: &mut Vec<Diagnostic>, found: Vec<Diagnostic>) {
    if found.iter().any(|d| d.severity == Severity::Error) {
        *last = found;
    }
}
