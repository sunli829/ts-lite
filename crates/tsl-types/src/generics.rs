//! Generics, by monomorphization: every distinct list of type arguments of
//! a generic function, class, interface or type alias creates a separate
//! instance whose declaration is checked with the type parameters bound
//! to the arguments. HIR never contains type parameters.

use tsl_diagnostics::{
    codes,
    map::{HashMap, HashSet},
    names::{getter, method_field},
    Diagnostic, Span,
};
use tsl_hir::{self as hir, ExprKind, FuncId, Lit, Ty, TyKind};
use tsl_syntax::ast;

use crate::{
    class::{ClassInfo, ResolveState},
    hir_build::error_expr,
    iface::IfaceInfo,
    Binding, CheckState, Checker, FnCtx, FuncInfo, FuncSource,
};

/// A generic declaration being called: its type parameters and
/// parameters, and the bindings of the type parameters around it (those of
/// a generic class instance, for its methods).
pub(crate) struct GenericSig<'d> {
    pub type_params: &'d [ast::TypeParam],
    pub params: &'d [ast::Param],
    pub ret: Option<&'d ast::TypeExpr>,
    pub outer: Vec<(String, Ty)>,
    /// The namespace the signature is declared in (its types resolve
    /// there).
    pub ns: String,
}

pub(crate) fn type_list(tys: &[Ty]) -> String {
    tys.iter()
        .map(|t| t.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// `name`, of a class or function, as its functions and stack traces show
/// it: long types in brackets are left out (`Promise<…>`): an object type
/// of a hundred properties would be in the name of each of its functions.
pub(crate) fn shown_name(name: String) -> String {
    const LONG: usize = 80;
    if name.len() <= LONG {
        return name;
    }
    let mut out = String::new();
    let mut open: Vec<usize> = Vec::new();
    let mut before = '\0';
    for c in name.chars() {
        let arrow = before == '=' && c == '>';
        before = c;
        out.push(c);
        match c {
            '{' | '<' | '(' | '[' => open.push(out.len()),
            '}' | '>' | ')' | ']' if !arrow => {
                if let Some(from) = open.pop() {
                    if open.is_empty() && out.len() - from > LONG / 2 {
                        out.truncate(from);
                        out.push('…');
                        out.push(c);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

impl Checker<'_> {
    /// Looks up a type parameter binding.
    pub(crate) fn type_param(&self, name: &str) -> Option<Ty> {
        self.type_env
            .iter()
            .rev()
            .find_map(|env| env.get(name).copied())
    }

    /// Runs `f` with type parameters bound.
    pub(crate) fn with_type_env<R>(
        &mut self,
        env: &[(String, Ty)],
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        if env.is_empty() {
            return f(self);
        }
        self.type_env.push(env.iter().cloned().collect());
        let r = f(self);
        self.type_env.pop();
        r
    }

    /// Resolves explicit type arguments and checks their number and
    /// constraints.
    pub(crate) fn type_arguments(
        &mut self,
        params: &[ast::TypeParam],
        args: &[Ty],
        what: &str,
        span: Span,
    ) -> Option<Vec<(String, Ty)>> {
        let required = params.iter().filter(|p| p.default.is_none()).count();
        if args.len() < required || args.len() > params.len() {
            let expected = if required == params.len() {
                format!("{}", params.len())
            } else {
                format!("{required} to {}", params.len())
            };
            self.error(
                codes::ARG_COUNT,
                format!(
                    "`{what}` takes {expected} type argument{} but {} {} given",
                    if params.len() == 1 { "" } else { "s" },
                    args.len(),
                    if args.len() == 1 { "was" } else { "were" }
                ),
                span,
            );
            return None;
        }
        if args.contains(&Ty::Error) {
            return None;
        }
        // Missing trailing arguments take their defaults, which may refer
        // to the parameters before them.
        let mut env: Vec<(String, Ty)> = Vec::new();
        for (i, p) in params.iter().enumerate() {
            let t = match args.get(i) {
                Some(&t) => t,
                None => {
                    let d = p.default.as_ref().expect("a default");
                    self.with_type_env(&env, |this| this.resolve_type(d))
                }
            };
            env.push((p.name.name.clone(), t));
        }
        let args: Vec<Ty> = env.iter().map(|(_, t)| *t).collect();
        let args = &args[..];
        if args.contains(&Ty::Error) {
            return None;
        }
        for (p, &t) in params.iter().zip(args) {
            let Some(c) = &p.constraint else {
                continue;
            };
            let bound = self.with_type_env(&env, |this| this.resolve_type(c));
            if !self.satisfies(t, bound) {
                self.error(
                    codes::TYPE_MISMATCH,
                    format!(
                        "type `{t}` does not satisfy the constraint `{bound}` of `{}`",
                        p.name.name
                    ),
                    span,
                );
                return None;
            }
        }
        Some(env)
    }

    /// Whether a type argument satisfies a constraint.
    fn satisfies(&mut self, t: Ty, bound: Ty) -> bool {
        // `T extends object`: objects, arrays and functions.
        if bound == Ty::AnyObject {
            return t == Ty::AnyObject || self.is_non_primitive(t);
        }
        // (`T extends readonly unknown[] | []`: any member; `unknown[]`
        // takes every array and tuple.)
        if bound.is_union() && !t.is_union() {
            return bound.members().into_iter().any(|b| self.satisfies(t, b));
        }
        if bound.elem().is_some_and(|e| e == Ty::Unknown)
            && (t.elem().is_some() || crate::typeops::tuple_elems(t).is_some())
        {
            return true;
        }
        // A tuple for an array of a supertype of its elements (`["a", "c"]
        // as const` for `readonly (keyof T)[]`).
        if let (Some(be), Some(elems)) = (bound.elem(), crate::typeops::tuple_elems(t)) {
            if !elems.is_empty() {
                return elems.into_iter().all(|e| self.satisfies(e, be));
            }
        }
        if let Some((p, be)) = self.protocol_elem(bound, Span::default()) {
            if let Some(te) = self.protocol_value_elem(t, p, Span::default()) {
                return self.extends_ty(te, be);
            }
        }
        t == bound
            || t.within(bound)
            || bound == Ty::Error
            || t.widens_to(bound)
            || self.upcasts_to(t, bound)
            || self.structural_mismatch(t, bound) == Some(None)
    }

    /// Maximum generic monomorphization chain/nesting depth before reporting
    /// infinite generic instantiation recursion (`TSL2023`).
    pub(crate) const MAX_INST_DEPTH: u32 = 64;

    /// Runs `f` with instances nested `depth` deep.
    pub(crate) fn at_inst_depth<R>(&mut self, depth: u32, f: impl FnOnce(&mut Self) -> R) -> R {
        let outer = std::mem::replace(&mut self.inst_depth, depth);
        let r = f(self);
        self.inst_depth = outer;
        r
    }

    pub(crate) fn check_inst_depth(&mut self, template_name: &str, span: Span) -> bool {
        if self.inst_depth >= Self::MAX_INST_DEPTH {
            self.diags.push(
                Diagnostic::error(
                    codes::GENERIC_RECURSION,
                    format!(
                        "generic instantiation recursion limit ({}) reached while instantiating `{template_name}`",
                        Self::MAX_INST_DEPTH
                    ),
                )
                .with_span(span)
                .with_help(
                    "ts-lite monomorphizes generics at compile time; avoid recursive generic instantiations that construct infinitely growing type arguments",
                ),
            );
            return false;
        }
        true
    }

    // ----- functions -----

    /// Instantiates a generic function.
    pub(crate) fn instantiate_fn(
        &mut self,
        template: FuncId,
        args: Vec<Ty>,
        span: Span,
    ) -> Option<FuncId> {
        let FuncSource::Function(item) = self.funcs[template.0 as usize].source else {
            unreachable!("generic functions are top-level functions")
        };
        let module = self.module;
        let ast::Item::Function(decl) = &module.items[item] else {
            unreachable!()
        };
        let decl_ns = self.item_ns(item);
        let args = self.with_ns(decl_ns.clone(), |this| {
            this.with_defaults(&decl.type_params, args, &[])
        });
        if let Some(&f) = self.fn_instances.get(&(template, args.clone())) {
            return Some(f);
        }
        if !self.check_inst_depth(&decl.name.name, span) {
            return None;
        }
        let env = self.with_ns(decl_ns.clone(), |this| {
            this.type_arguments(&decl.type_params, &args, &decl.name.name, span)
        })?;
        let next_depth = self.inst_depth + 1;
        let (params, ret, pred) = self.at_inst_depth(next_depth, |this| {
            this.with_ns(decl_ns, |this| {
                this.with_type_env(&env, |this| {
                    let params: Vec<Ty> = this.param_list_types(&decl.params);
                    let ret = decl.ret.as_ref().map(|t| this.resolve_type(t));
                    let pred = this.resolve_predicate(&decl.params, decl.ret.as_ref());
                    (params, ret, pred)
                })
            })
        });
        let id = FuncId(self.funcs.len() as u32);
        if let Some(p) = pred {
            self.predicates.insert(id, p);
        }
        self.funcs.push(FuncInfo {
            name: shown_name(format!(
                "{}<{}>",
                self.funcs[template.0 as usize].name,
                type_list(&args)
            )),
            source: FuncSource::Function(item),
            params,
            ret,
            state: CheckState::Pending,
            hir: None,
            exported: false,
            this_class: None,
            class_scope: None,
            type_params: Vec::new(),
            type_args: env,
        });
        self.fn_instances.insert((template, args), id);
        self.func_inst_depth.insert(id, next_depth);
        self.record_site(id, span);
        Some(id)
    }

    /// The type arguments of a call of a generic declaration `sig`:
    /// explicit, or inferred from the arguments (lambdas are checked after
    /// the other arguments, with the types inferred so far). Also returns
    /// the arguments checked while inferring (empty when explicit).
    pub(crate) fn infer_call(
        &mut self,
        ctx: &mut FnCtx,
        sig: &GenericSig<'_>,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> Option<(Vec<Ty>, Vec<Option<hir::Expr>>)> {
        self.infer_call_inner(ctx, sig, None, type_args, args, span)
    }

    /// Like [`Self::infer_call`], when parameter 0 has already been checked
    /// to `first_ty` and `rest` corresponds to parameters `1..`.
    pub(crate) fn infer_call_with_first(
        &mut self,
        ctx: &mut FnCtx,
        sig: &GenericSig<'_>,
        first_ty: Ty,
        type_args: &[ast::TypeExpr],
        rest: &[ast::Expr],
        span: Span,
    ) -> Option<(Vec<Ty>, Vec<Option<hir::Expr>>)> {
        self.infer_call_inner(ctx, sig, Some(first_ty), type_args, rest, span)
    }

    fn infer_call_inner(
        &mut self,
        ctx: &mut FnCtx,
        sig: &GenericSig<'_>,
        first_ty: Option<Ty>,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> Option<(Vec<Ty>, Vec<Option<hir::Expr>>)> {
        let mut expected_full = None;
        let expected = match self.call_expected {
            Some((s, t)) if s == span => {
                self.call_expected = None;
                expected_full = Some(t).filter(|t| !matches!(*t, Ty::Error | Ty::Void));
                // (Without `null` / `undefined` an optional parameter adds:
                // `xs.map(...)` for `entries?: [K, V][] | null`.)
                let t = if t.is_union() && t.non_null() != Ty::Never {
                    t.non_null()
                } else {
                    t
                };
                Some(t).filter(|t| !matches!(*t, Ty::Error | Ty::Void))
            }
            _ => None,
        };
        // With a receiver (`xs.reduce<number>(..)` for `<T, U>(this: readonly
        // T[], ..)`), the type arguments are those of the type parameters
        // it does not give, as a method's own.
        if let (false, Some(ft), Some(p0)) = (
            type_args.is_empty(),
            first_ty,
            self.arg_type_expr(sig.params, 0),
        ) {
            let vars: HashSet<String> = sig
                .type_params
                .iter()
                .map(|p| p.name.name.clone())
                .collect();
            let mut bindings = HashMap::default();
            self.with_ns(sig.ns.clone(), |this| {
                this.unify_te(p0, ft, &vars, &mut bindings)
            });
            let own: Vec<usize> = (0..sig.type_params.len())
                .filter(|&i| !bindings.contains_key(&sig.type_params[i].name.name))
                .collect();
            if type_args.len() > own.len() {
                return None;
            }
            let mut tys = Vec::new();
            let mut explicit = type_args.iter();
            for (i, p) in sig.type_params.iter().enumerate() {
                let t = if own.contains(&i) {
                    {
                        let t = explicit.next()?;
                        self.resolve_type(t)
                    }
                } else {
                    *bindings.get(&p.name.name)?
                };
                tys.push(t);
            }
            return Some((tys, Vec::new()));
        }
        if !type_args.is_empty() {
            let tys = type_args.iter().map(|t| self.resolve_type(t)).collect();
            return Some((tys, Vec::new()));
        }
        let param_names: Vec<String> = sig
            .type_params
            .iter()
            .map(|p| p.name.name.clone())
            .collect();
        let mut bindings = HashMap::default();
        let vars: HashSet<String> = param_names.iter().cloned().collect();
        let offset = if let Some(ft) = first_ty {
            if let Some(p0) = self.arg_type_expr(sig.params, 0) {
                self.with_ns(sig.ns.clone(), |this| {
                    this.unify_te(p0, ft, &vars, &mut bindings)
                });
            }
            1
        } else {
            0
        };
        // (The type parameters the receiver gives, `T` of `this: readonly
        // T[]`: fixed, as a class's would be, so the arguments are checked
        // against them: `modes.includes("dark")` keeps the literal.)
        // A type predicate lambda (`(x): x is string => ...`) for a predicate
        // function type (`(value: T) => value is S`): `S` is its type.
        for (i, a) in args.iter().enumerate() {
            let (ast::ExprKind::Lambda(lam), Some(ast::TypeExpr::Func { ret, .. })) =
                (&a.kind, self.arg_type_expr(sig.params, i + offset))
            else {
                continue;
            };
            // (Or a lambda TypeScript infers a predicate for, `(r) => r.name
            // === "demo"`: of the type of its parameter there.)
            if let (
                None,
                ast::TypeExpr::Predicate(want),
                Some(ast::TypeExpr::Func { params, .. }),
            ) = (&lam.ret, &**ret, self.arg_type_expr(sig.params, i + offset))
            {
                let Some(ast::TypeExpr::Named(id)) = &want.ty else {
                    continue;
                };
                if !vars.contains(&id.name) || bindings.contains_key(&id.name) {
                    continue;
                }
                let env: Vec<(String, Ty)> =
                    bindings.iter().map(|(k, v)| (k.clone(), *v)).collect();
                let pts: Vec<Ty> = params
                    .iter()
                    .map(|p| {
                        if mentions_unbound(p, &vars, &bindings) {
                            return Ty::Error;
                        }
                        self.with_ns(sig.ns.clone(), |this| {
                            this.with_type_env(&sig.outer, |this| {
                                this.with_type_env(&env, |this| this.resolve_type(p))
                            })
                        })
                    })
                    .collect();
                // (Of the first parameter, `value is S`: a function type's
                // parameters are not named here.)
                if let Some((0, t)) = self.inferred_predicate(ctx, lam, &pts) {
                    bindings.insert(id.name.clone(), t);
                }
                continue;
            }
            let (Some(ast::TypeExpr::Predicate(have)), ast::TypeExpr::Predicate(want)) =
                (&lam.ret, &**ret)
            else {
                continue;
            };
            if let (Some(h), Some(ast::TypeExpr::Named(id))) = (&have.ty, &want.ty) {
                if vars.contains(&id.name) && !bindings.contains_key(&id.name) {
                    let t = self.resolve_type(h);
                    if t != Ty::Error {
                        bindings.insert(id.name.clone(), t);
                    }
                }
            }
        }
        let mut fixed = bindings.clone();
        // Type parameters with a primitive constraint (`T extends string`)
        // are inferred from the arguments' literal types (a union of them),
        // as in TypeScript: probed first, then fixed for the arguments.
        let constraints: HashMap<String, Ty> = sig
            .type_params
            .iter()
            .filter(|p| !fixed.contains_key(&p.name.name))
            .filter_map(|p| {
                let c = p.constraint.as_ref()?;
                if mentions_unbound(c, &vars, &HashMap::default()) {
                    return None;
                }
                let t = self.with_ns(sig.ns.clone(), |this| {
                    this.with_type_env(&sig.outer, |this| this.resolve_type(c))
                });
                t.members()
                    .iter()
                    .all(|m| m.is_literal() || matches!(*m, Ty::Str | Ty::F64 | Ty::Bool))
                    .then(|| (p.name.name.clone(), t))
            })
            .collect();
        let lit_vars: HashSet<String> = constraints.keys().cloned().collect();
        if !lit_vars.is_empty() {
            let mut found = HashMap::default();
            for (i, a) in args.iter().enumerate() {
                let Some(te) = self.arg_type_expr(sig.params, i + offset) else {
                    continue;
                };
                if matches!(a.kind, ast::ExprKind::Spread(_) | ast::ExprKind::Lambda(_))
                    || !mentions_unbound(te, &lit_vars, &HashMap::default())
                {
                    continue;
                }
                let ns = sig.ns.clone();
                self.speculate(|c| {
                    c.infer_literals = true;
                    let e = c.check_expr(ctx, a, None);
                    c.infer_literals = false;
                    c.with_ns(ns, |c| c.unify_te(te, e.ty, &lit_vars, &mut found));
                });
            }
            for (k, t) in found {
                // (Only literals within the constraint: others are reported
                // as usual.)
                if t != Ty::Error
                    && t.members().iter().all(|m| m.is_literal() || m.is_nullish())
                    && self.extends_ty(t, constraints[&k])
                {
                    bindings.insert(k.clone(), t);
                    fixed.insert(k, t);
                }
            }
        }
        let mut checked: Vec<Option<hir::Expr>> = vec![None; args.len()];
        let mut fn_retry: Vec<usize> = Vec::new();
        // A rest parameter whose type is a type parameter (`...args: T`
        // with `T extends unknown[]`): a tuple of the arguments' types, as in
        // TypeScript; `finish_call` builds it.
        let mut rest_tuple_from = usize::MAX;
        if let Some(ast::TypeExpr::Named(id)) = sig
            .params
            .last()
            .filter(|p| p.rest)
            .and_then(|p| p.ty.as_ref())
        {
            let start = (sig.params.len() - 1).saturating_sub(offset);
            let tail = args.get(start..).unwrap_or(&[]);
            if vars.contains(&id.name)
                && !tail
                    .iter()
                    .any(|x| matches!(x.kind, ast::ExprKind::Spread(_)))
            {
                let (elems, _) = self.speculate(|c| -> Vec<Ty> {
                    tail.iter()
                        .map(|a| match &a.kind {
                            // `[]` is `never[]`, as in TypeScript.
                            ast::ExprKind::Array(items) if items.is_empty() => Ty::array(Ty::Never),
                            _ => c.check_expr(ctx, a, None).ty,
                        })
                        .collect()
                });
                if !elems.contains(&Ty::Error) {
                    bindings.insert(id.name.clone(), crate::typeops::tuple_type(elems));
                    rest_tuple_from = start;
                }
            }
        }
        // Lambdas and generic functions passed as values are checked after
        // the other arguments, with the parameter types inferred so far.
        // So are object literals for parameters whose types use them, to be
        // checked against those types once the type parameters are known.
        let deferred = |this: &mut Self, ctx: &mut FnCtx, a: &ast::Expr, i: usize| match &a.kind {
            ast::ExprKind::Lambda(_) => true,
            ast::ExprKind::Ident(id) => matches!(
                this.resolve_name(ctx, &id.name),
                Some(Binding::Func(f)) if !this.funcs[f.0 as usize].type_params.is_empty()
            ),
            ast::ExprKind::Object(_) => this
                .arg_type_expr(sig.params, i + offset)
                .is_some_and(|te| mentions_unbound(te, &vars, &HashMap::default())),
            // (An empty array: typed by the type parameters the others or
            // the expected type give, `Promise.resolve([])` for
            // `Promise<number[]>`; only with an expected type.)
            ast::ExprKind::Array(items) if items.is_empty() && expected.is_some() => this
                .arg_type_expr(sig.params, i + offset)
                .is_some_and(|te| mentions_unbound(te, &vars, &HashMap::default())),
            _ => false,
        };
        for (i, a) in args.iter().enumerate() {
            if i >= rest_tuple_from || deferred(self, ctx, a, i) {
                continue;
            }
            if let ast::ExprKind::Spread(inner) = &a.kind {
                // The array for a rest parameter: matched against its type
                // (checked again when the call is built).
                let (e, _) = self.speculate(|c| c.check_expr(ctx, inner, None));
                if let Some(te) = sig
                    .params
                    .last()
                    .filter(|p| p.rest)
                    .and_then(|p| p.ty.as_ref())
                {
                    self.with_ns(sig.ns.clone(), |this| {
                        this.unify_te(te, e.ty, &vars, &mut bindings)
                    });
                }
                continue;
            }
            let param_te = self.arg_type_expr(sig.params, i + offset);
            // An array literal for a type parameter whose constraint has a
            // tuple type (`T extends readonly unknown[] | []`): a tuple of
            // the elements' types, as in TypeScript; `finish_call` builds it.
            if let (Some(ast::TypeExpr::Named(id)), ast::ExprKind::Array(items)) =
                (param_te, &a.kind)
            {
                let tuple_bound = sig.type_params.iter().any(|p| {
                    p.name.name == id.name
                        && !bindings.contains_key(&id.name)
                        && p.constraint.as_ref().is_some_and(has_tuple)
                });
                if tuple_bound
                    && !items
                        .iter()
                        .any(|x| matches!(x.kind, ast::ExprKind::Spread(_)))
                {
                    let (elems, _) = self.speculate(|c| -> Vec<Ty> {
                        items
                            .iter()
                            .map(|item| c.check_expr(ctx, item, None).ty)
                            .collect()
                    });
                    if !elems.contains(&Ty::Error) {
                        bindings.insert(id.name.clone(), crate::typeops::tuple_type(elems));
                        continue;
                    }
                }
            }
            // An array literal passed to a generic tuple parameter (`swap(["x",
            // 1])`): probe each element against the tuple's element type
            // expressions and leave `checked[i] = None` so `finish_call` builds
            // the concrete tuple.
            if let (Some(ast::TypeExpr::Tuple(elems, _)), ast::ExprKind::Array(items)) =
                (param_te, &a.kind)
            {
                if items.len() <= elems.len()
                    && !items
                        .iter()
                        .any(|x| matches!(x.kind, ast::ExprKind::Spread(_)))
                    && elems.iter().all(|e| !matches!(e, ast::TupleElem::Rest(_)))
                    && mentions_unbound(param_te.unwrap(), &vars, &HashMap::default())
                {
                    self.speculate(|c| {
                        for (item, el) in items.iter().zip(elems) {
                            let ty = c.check_expr(ctx, item, None).ty;
                            c.with_ns(sig.ns.clone(), |c| {
                                c.unify_te(el.ty(), ty, &vars, &mut bindings)
                            });
                        }
                    });
                    continue;
                }
            }
            // A call or an array literal for a parameter whose type has a
            // tuple in it (`fromEntries(groups.map((g) => [g.id, g.label]))`
            // for `[string, V][]`): its type without the tuple's context
            // (`string[][]`) infers the type parameters, and it is checked
            // against the parameter type once known (`finish_call`), which
            // gives its arrays the tuple's shape, as TypeScript's contextual
            // typing does.
            if let Some(te) = param_te.filter(|te| {
                mentions_unbound(te, &vars, &HashMap::default())
                    && deep_tuple(te)
                    && matches!(a.kind, ast::ExprKind::Call { .. } | ast::ExprKind::Array(_))
            }) {
                // (A callback's array literal is the tuple: `[g.id, g.label]`
                // is `[string, string]`, not `string[]`.)
                self.tuple_ret_hint = tuple_len(te);
                let (e, diags) = self.speculate(|c| c.check_expr(ctx, a, None));
                self.tuple_ret_hint = None;
                if !diags.has_errors() && e.ty != Ty::Error {
                    self.with_ns(sig.ns.clone(), |this| {
                        this.unify_te(te, e.ty, &vars, &mut bindings)
                    });
                    continue;
                }
            }
            let e = match param_te {
                // A parameter that does not use the type parameters is
                // checked against its declared type, as usual.
                Some(te) if !mentions_unbound(te, &vars, &HashMap::default()) => {
                    let t = self.with_ns(sig.ns.clone(), |this| {
                        this.with_type_env(&sig.outer, |this| this.resolve_type(te))
                    });
                    let t = match sig.params.get(i + offset) {
                        Some(p) if !p.rest => self.maybe_undefined(ctx, p, t, a, None).unwrap_or(t),
                        _ => t,
                    };
                    self.check_expr_coerce(ctx, a, t)
                }
                Some(te) if !fixed.is_empty() && !mentions_unbound(te, &vars, &fixed) => {
                    let mut env = sig.outer.clone();
                    env.extend(fixed.iter().map(|(k, &v)| (k.clone(), v)));
                    let t = self.with_ns(sig.ns.clone(), |this| {
                        this.with_type_env(&env, |this| this.resolve_type(te))
                    });
                    // (`x?: T` also takes `undefined`.)
                    let optional = sig.params.get(i + offset).is_some_and(|p| p.optional);
                    let t = if optional {
                        Ty::union([t, Ty::Undefined])
                    } else {
                        t
                    };
                    self.check_expr_coerce(ctx, a, t)
                }
                _ => {
                    // (A function by name may take fewer parameters than
                    // the parameter type has once known: adapted below.)
                    if matches!(a.kind, ast::ExprKind::Ident(_)) {
                        fn_retry.push(i);
                    }
                    // A literal for a type parameter constrained to
                    // literals (`token<K extends keyof Tokens>(name: K)`):
                    // checked against the constraint, so `K` is the
                    // literal's type, as in TypeScript.
                    let literal_bound = match (param_te, &a.kind) {
                        (Some(ast::TypeExpr::Named(id)), ast::ExprKind::Str(_)) => sig
                            .type_params
                            .iter()
                            .find(|p| p.name.name == id.name)
                            .and_then(|p| p.constraint.as_ref())
                            .filter(|c| !mentions_unbound(c, &vars, &HashMap::default()))
                            .map(|c| {
                                self.with_ns(sig.ns.clone(), |this| {
                                    this.with_type_env(&sig.outer, |this| this.resolve_type(c))
                                })
                            })
                            .filter(|t| t.members().iter().all(|m| m.is_literal())),
                        _ => None,
                    };
                    // An array literal for a type parameter constrained to an
                    // array of literals (`K extends readonly (keyof T)[]` in
                    // `split(props, ["label", "hint"])`): its elements keep
                    // their literal types, as in TypeScript.
                    // (So does one for `K[]` with `K extends keyof T`.)
                    fn param_of(te: Option<&ast::TypeExpr>) -> Option<(&ast::Ident, bool)> {
                        match te {
                            Some(ast::TypeExpr::Named(id)) => Some((id, false)),
                            Some(
                                ast::TypeExpr::Array(e, _) | ast::TypeExpr::ReadonlyArray(e, _),
                            ) => match &**e {
                                ast::TypeExpr::Named(id) => Some((id, true)),
                                _ => None,
                            },
                            _ => None,
                        }
                    }
                    let mut keyof_unbound = false;
                    let literal_array = match (param_of(param_te), &a.kind) {
                        (Some((id, elem_param)), ast::ExprKind::Array(_)) => sig
                            .type_params
                            .iter()
                            .find(|p| p.name.name == id.name)
                            .and_then(|p| p.constraint.as_ref())
                            .filter(|c| {
                                // (`keyof T` with `T` still unknown, from an
                                // object literal checked later: keys.)
                                let keyof =
                                    |t: &ast::TypeExpr| matches!(t, ast::TypeExpr::KeyOf(..));
                                let syntactic = match c {
                                    ast::TypeExpr::Array(e, _)
                                    | ast::TypeExpr::ReadonlyArray(e, _) => !elem_param && keyof(e),
                                    t => elem_param && keyof(t),
                                };
                                if syntactic && mentions_unbound(c, &vars, &bindings) {
                                    keyof_unbound = true;
                                }
                                keyof_unbound || !mentions_unbound(c, &vars, &bindings)
                            })
                            .filter(|_| !keyof_unbound)
                            .map(|c| {
                                let mut env = sig.outer.clone();
                                env.extend(bindings.iter().map(|(k, &v)| (k.clone(), v)));
                                self.with_ns(sig.ns.clone(), |this| {
                                    this.with_type_env(&env, |this| this.resolve_type(c))
                                })
                            })
                            .is_some_and(|t| {
                                let lits = |t: Ty| {
                                    let m = t.members();
                                    !m.is_empty() && m.iter().all(|m| m.is_literal())
                                };
                                if elem_param {
                                    lits(t)
                                } else {
                                    t.elem().is_some_and(lits)
                                }
                            }),
                        _ => false,
                    } || keyof_unbound;
                    if literal_array {
                        self.infer_literals = true;
                        let e = self.check_expr(ctx, a, None);
                        self.infer_literals = false;
                        e
                    } else {
                        match literal_bound {
                            Some(bound) => {
                                let (e, diags) =
                                    self.speculate(|c| c.check_expr(ctx, a, Some(bound)));
                                let ok = !diags
                                    .iter()
                                    .any(|d| d.severity == tsl_diagnostics::Severity::Error);
                                if ok && e.ty.is_literal() {
                                    self.check_expr(ctx, a, Some(bound))
                                } else {
                                    self.check_expr(ctx, a, None)
                                }
                            }
                            None => self.check_expr(ctx, a, None),
                        }
                    }
                }
            };
            let mut e = e;
            if let Some(p) = param_te {
                self.with_ns(sig.ns.clone(), |this| {
                    this.unify_te(p, e.ty, &vars, &mut bindings)
                });
                // A function with fewer parameters than the callback type
                // (`xs.map(show)`): adapted once the types are known.
                // (also a namespace member `N.f`, as its qualified name).
                let named = match &a.kind {
                    ast::ExprKind::Member { .. } => self.ns_rewrite(ctx, a),
                    _ => None,
                };
                if let ast::ExprKind::Ident(id) = &named.as_ref().unwrap_or(a).kind {
                    let fewer = |t: Ty, n: usize| t.signature().is_some_and(|(ps, _)| ps.len() < n);
                    if let Some((ps, Some(r))) = self.with_ns(sig.ns.clone(), |this| {
                        this.partial_signature(p, &vars, &bindings, &sig.outer)
                    }) {
                        if fewer(e.ty, ps.len()) {
                            e = self.fewer_params(ctx, id, e, Some(Ty::func(ps, r)));
                        }
                    }
                }
            }
            checked[i] = Some(e);
        }
        // The type parameters the expected type of the call gives (matched
        // against the return type): used for those the lambdas' parameter
        // and return types still need, so that `const xs: Animal[] =
        // dogs.map((d) => d)` makes `U` `Animal` (each returned `Dog` is
        // converted; a `Dog[]` would not convert to `Animal[]`).
        let mut contextual = HashMap::default();
        // (The same from the expected type with its `null` / `undefined`:
        // a lambda's result in that context may be them, as `component(()
        // => render())` for a nullable `R` where `render` returns `T |
        // null`; without them the contextual check fails and the lambda is
        // checked twice more, each nested call again, exponentially.)
        let mut contextual_full = HashMap::default();
        if let (Some(ret), Some(expected)) = (sig.ret, expected) {
            let expected = self.expected_like(ret, expected);
            // (With the type parameters of a generic method's class.)
            let outer = sig.outer.clone();
            self.with_ns(sig.ns.clone(), |this| {
                this.with_type_env(&outer, |this| {
                    this.unify_te(ret, expected, &vars, &mut contextual);
                    if let Some(full) = expected_full.filter(|&f| f != expected) {
                        this.unify_te(ret, full, &vars, &mut contextual_full);
                    }
                })
            });
        }
        let mut retry = Vec::new();
        // The lambdas of `retry` as their trial checked them, when it
        // reported no error, with its warnings.
        let mut tried: HashMap<usize, (hir::Expr, tsl_diagnostics::Diagnostics)> =
            HashMap::default();
        let mut obj_retry: Vec<usize> = Vec::new();
        // (The type parameters the lambdas' results give, below.)
        let bound_before: HashSet<String> = bindings.keys().cloned().collect();
        for (i, a) in args.iter().enumerate() {
            if i >= rest_tuple_from || !deferred(self, ctx, a, i) {
                continue;
            }
            if let (ast::ExprKind::Array(items), Some(te)) =
                (&a.kind, self.arg_type_expr(sig.params, i + offset))
            {
                if items.is_empty() {
                    let mut env = sig.outer.clone();
                    env.extend(bindings.iter().map(|(k, &v)| (k.clone(), v)));
                    for (k, &v) in &contextual {
                        if v != Ty::Error && !env.iter().any(|(n, _)| n == k) {
                            env.push((k.clone(), v));
                        }
                    }
                    let bound: HashMap<String, Ty> = env.iter().cloned().collect();
                    // (Still unbound: `never[]`, as in TypeScript.)
                    let e = if mentions_unbound(te, &vars, &bound) {
                        self.check_expr(ctx, a, Some(Ty::array(Ty::Never)))
                    } else {
                        let t = self.with_ns(sig.ns.clone(), |this| {
                            this.with_type_env(&env, |this| this.resolve_type(te))
                        });
                        self.check_expr(ctx, a, Some(t))
                    };
                    self.with_ns(sig.ns.clone(), |this| {
                        this.unify_te(te, e.ty, &vars, &mut bindings)
                    });
                    checked[i] = Some(e);
                    continue;
                }
            }
            if let (ast::ExprKind::Object(_), Some(te)) =
                (&a.kind, self.arg_type_expr(sig.params, i + offset))
            {
                // Against the parameter type once its type parameters are
                // known (contextually typed, as in TypeScript), inferring
                // those it gives first.
                if mentions_unbound(te, &vars, &bindings) {
                    // (Matched while the literal's type exists: one with
                    // getters or methods is registered only for the check.)
                    let ns = sig.ns.clone();
                    self.speculate(|c| {
                        let mut e = c.check_expr(ctx, a, None);
                        // (A property that needs the parameter type, e.g. an
                        // IIFE returning `[]`, makes the literal an error
                        // without it: inferred from the others.)
                        if let (Ty::Error, ast::ExprKind::Object(props)) = (e.ty, &a.kind) {
                            let kept: Vec<(ast::Ident, ast::Expr)> = props
                                .iter()
                                .filter(|(k, v)| {
                                    k.name == "..." || c.check_expr(ctx, v, None).ty != Ty::Error
                                })
                                .cloned()
                                .collect();
                            if kept.len() < props.len() {
                                let reduced = ast::Expr {
                                    kind: ast::ExprKind::Object(kept),
                                    ..a.clone()
                                };
                                e = c.check_expr(ctx, &reduced, None);
                            }
                        }
                        c.with_ns(ns, |this| this.unify_te(te, e.ty, &vars, &mut bindings));
                    });
                }
                let e = if mentions_unbound(te, &vars, &bindings) {
                    // (Checked again once the type arguments are known;
                    // meanwhile with the others their defaults or
                    // constraints, `(_, i) => ...` given parameter types.)
                    obj_retry.push(i);
                    let mut env = sig.outer.clone();
                    env.extend(bindings.iter().map(|(k, &v)| (k.clone(), v)));
                    for (name, p) in param_names.iter().zip(sig.type_params) {
                        if env.iter().any(|(k, _)| k == name) {
                            continue;
                        }
                        let t = self.with_ns(sig.ns.clone(), |this| match &p.default {
                            Some(d) => this.with_type_env(&env, |this| this.resolve_type(d)),
                            None => this.uninferred(&env, p),
                        });
                        env.push((name.clone(), t));
                    }
                    let t = self.with_ns(sig.ns.clone(), |this| {
                        this.with_type_env(&env, |this| this.resolve_type(te))
                    });
                    let (e, d) = self.speculate(|c| c.check_expr_coerce(ctx, a, t));
                    if t != Ty::Error && !d.has_errors() {
                        e
                    } else {
                        self.check_expr(ctx, a, None)
                    }
                } else {
                    let mut env = sig.outer.clone();
                    env.extend(bindings.iter().map(|(k, &v)| (k.clone(), v)));
                    let t = self.with_ns(sig.ns.clone(), |this| {
                        this.with_type_env(&env, |this| this.resolve_type(te))
                    });
                    self.check_expr_coerce(ctx, a, t)
                };
                self.with_ns(sig.ns.clone(), |this| {
                    this.unify_te(te, e.ty, &vars, &mut bindings)
                });
                checked[i] = Some(e);
                continue;
            }
            let mut with_context = bindings.clone();
            for (k, &v) in &contextual {
                if v != Ty::Error {
                    let v = match contextual_full.get(k) {
                        Some(&f) if f.non_null() == v => f,
                        _ => v,
                    };
                    with_context.entry(k.clone()).or_insert(v);
                }
            }
            let param_te = self.arg_type_expr(sig.params, i + offset);
            let plain = param_te.and_then(|t| {
                self.with_ns(sig.ns.clone(), |this| {
                    this.partial_signature(t, &vars, &bindings, &sig.outer)
                })
            });
            let in_context = param_te.and_then(|t| {
                self.with_ns(sig.ns.clone(), |this| {
                    this.partial_signature(t, &vars, &with_context, &sig.outer)
                })
            });
            // A lambda checked with the contextual types when they fit it
            // (otherwise the mismatch is reported where the result is
            // used, as without them).
            if let (ast::ExprKind::Lambda(lam), Some((ps, r))) = (&a.kind, in_context.clone()) {
                if in_context != plain {
                    let (e, diags) = self.speculate(|c| c.check_lambda_with(ctx, lam, Some(ps), r));
                    count_outcome("lambda in context", &diags);
                    // (Warnings do not make it unfit: they are the kept
                    // lambda's.)
                    if !diags.has_errors() {
                        self.diags.extend(diags);
                        if let Some(p) = param_te {
                            self.with_ns(sig.ns.clone(), |this| {
                                this.unify_te(p, e.ty, &vars, &mut bindings)
                            });
                        }
                        checked[i] = Some(e);
                        continue;
                    }
                }
            }
            let unbound = param_te.is_some_and(|t| mentions_unbound(t, &vars, &bindings));
            let e = match (&a.kind, plain) {
                // Parameter types not all known yet: checked for inference
                // only, and again once the type arguments are known.
                (ast::ExprKind::Lambda(lam), Some((ps, r))) if unbound => {
                    retry.push(i);
                    let (e, d) = self.speculate(|c| c.check_lambda_with(ctx, lam, Some(ps), r));
                    count_outcome("lambda trial", &d);
                    if !d.has_errors() {
                        tried.insert(i, (e.clone(), d));
                    }
                    e
                }
                (ast::ExprKind::Lambda(lam), Some((ps, r))) => {
                    self.check_lambda_with(ctx, lam, Some(ps), r)
                }
                // No context yet: checked for inference only, and again
                // once the type arguments are known.
                (ast::ExprKind::Lambda(lam), None) => {
                    retry.push(i);
                    let (e, d) = self.speculate(|c| c.check_lambda_with(ctx, lam, None, None));
                    count_outcome("lambda trial without context", &d);
                    if !d.has_errors() {
                        tried.insert(i, (e.clone(), d));
                    }
                    e
                }
                // A generic function: instantiated for the known parameter
                // types (an unknown return type does not constrain it).
                (_, expected) => {
                    let t = expected.map(|(ps, r)| Ty::func(ps, r.unwrap_or(Ty::Error)));
                    self.check_expr(ctx, a, t)
                }
            };
            if let Some(p) = self.arg_type_expr(sig.params, i + offset) {
                self.with_ns(sig.ns.clone(), |this| {
                    this.unify_te(p, e.ty, &vars, &mut bindings)
                });
            }
            checked[i] = Some(e);
        }
        // A type parameter inferred as an object literal's type where the
        // expected type gives a named type it converts to (`const hs: Hop[] =
        // Array.from(..., () => ({ ... }))`): the named type, so that the
        // literals are created as it.
        // (Also one inferred from any argument as `null` / `undefined` or
        // literals where the expected type is wider, but one the receiver
        // gives: `Promise.resolve(null)` for a `Promise<T | null>`, which
        // TypeScript accepts as a subtype.)
        let narrow = |t: Ty| t.members().iter().all(|m| m.is_nullish() || m.is_literal());
        for (k, &c) in &contextual {
            let Some(&b) = bindings.get(k) else {
                continue;
            };
            let anon = |t: Ty| {
                t.elem().unwrap_or(t).is_structural()
                    && t.elem().unwrap_or(t) != c.elem().unwrap_or(c)
            };
            let widen = if bound_before.contains(k) {
                narrow(b) && !fixed.contains_key(k)
            } else {
                (anon(b) && !b.is_union()) || narrow(b)
            };
            if b != c && c != Ty::Error && !c.is_dynamic() && widen && self.can_coerce_to(b, c) {
                bindings.insert(k.clone(), c);
            }
        }
        // Type parameters not inferred from the arguments: from the
        // expected type of the call, matched against the return type.
        if let (Some(ret), Some(expected)) = (sig.ret, expected) {
            let expected = self.expected_like(ret, expected);
            if param_names.iter().any(|n| !bindings.contains_key(n)) {
                let mut from_ret = HashMap::default();
                // (With the type parameters of a generic method's class.)
                let outer = sig.outer.clone();
                self.with_ns(sig.ns.clone(), |this| {
                    this.with_type_env(&outer, |this| {
                        this.unify_te(ret, expected, &vars, &mut from_ret)
                    })
                });
                for (k, v) in from_ret {
                    bindings.entry(k).or_insert(v);
                }
            }
        }
        let mut tys = Vec::new();
        for (name, p) in param_names.iter().zip(sig.type_params) {
            match bindings.get(name) {
                Some(&t) => tys.push(t),
                None if p.default.is_some() => {
                    let mut env = sig.outer.clone();
                    env.extend(param_names.iter().cloned().zip(tys.iter().copied()));
                    let d = p.default.as_ref().expect("a default");
                    let t = self.with_ns(sig.ns.clone(), |this| {
                        this.with_type_env(&env, |this| this.resolve_type(d))
                    });
                    tys.push(t);
                }
                None => {
                    // No inference candidates: the constraint, or
                    // `unknown` (as in TypeScript).
                    let mut env = sig.outer.clone();
                    env.extend(param_names.iter().cloned().zip(tys.iter().copied()));
                    tys.push(self.with_ns(sig.ns.clone(), |this| this.uninferred(&env, p)));
                }
            }
        }
        // (An inferred `void` is `undefined`, the value a function without
        // a result gives: `then(f, () => {})`.)
        // (Only for lambdas checked again below: not when a function value
        // or a lambda declaring its result gives `void`, a function giving
        // nothing being no function giving `undefined`.)
        let fixed_fn = args.iter().zip(&checked).any(|(a, c)| match &a.kind {
            ast::ExprKind::Lambda(l) => l.ret.is_some(),
            _ => c.as_ref().is_some_and(|e| e.ty.signature().is_some()),
        });
        if type_args.is_empty() && !retry.is_empty() && !fixed_fn {
            for t in &mut tys {
                if *t == Ty::Void {
                    *t = Ty::Undefined;
                }
            }
        }
        // The lambdas checked without context: checked with the parameter
        // types now known (e.g. `mount(() => ...)` for `(props: P) => R`,
        // `P` its constraint).
        let full: HashMap<String, Ty> = param_names
            .iter()
            .cloned()
            .zip(tys.iter().copied())
            .collect();
        // Object literals checked while their parameter type still had type
        // parameters (`Bar({ value: "end" })`, `T` its default): checked
        // again with the parameter type now known, when they fit it.
        for i in obj_retry {
            let Some(te) = self.arg_type_expr(sig.params, i + offset) else {
                continue;
            };
            let mut env = sig.outer.clone();
            env.extend(full.iter().map(|(k, &v)| (k.clone(), v)));
            let want = self.with_ns(sig.ns.clone(), |this| {
                this.with_type_env(&env, |this| this.resolve_type(te))
            });
            if want == Ty::Error || checked[i].as_ref().is_some_and(|e| e.ty == want) {
                continue;
            }
            let (e, d) = self.speculate(|c| c.check_expr_coerce(ctx, &args[i], want));
            if !d.has_errors() {
                checked[i] = Some(e);
            }
        }
        for i in fn_retry {
            let (ast::ExprKind::Ident(id), Some(e)) = (&args[i].kind, checked[i].clone()) else {
                continue;
            };
            if e.ty.signature().is_none() {
                continue;
            }
            let mut env = sig.outer.clone();
            env.extend(full.iter().map(|(k, &v)| (k.clone(), v)));
            let want = self.arg_type_expr(sig.params, i + offset).map(|t| {
                self.with_ns(sig.ns.clone(), |this| {
                    this.with_type_env(&env, |this| this.resolve_type(t))
                })
            });
            checked[i] = Some(self.fewer_params(ctx, id, e, want));
        }
        for i in retry {
            let ast::ExprKind::Lambda(lam) = &args[i].kind else {
                continue;
            };
            let mut env = sig.outer.clone();
            env.extend(full.iter().map(|(k, &v)| (k.clone(), v)));
            let sig_now = self
                .arg_type_expr(sig.params, i + offset)
                .map(|t| {
                    self.with_ns(sig.ns.clone(), |this| {
                        this.with_type_env(&env, |this| this.resolve_type(t))
                    })
                })
                .and_then(|t| t.non_null().signature())
                .map(|(ps, r)| (ps, Some(r)));
            // The trial for inference when it had the signature now known,
            // and no error to report: checking again would give the same
            // function (an instance of the lambda each time, and of the
            // lambdas in it, the nested ones as many times as they nest).
            if let (Some((e, warnings)), Some((ps, Some(r)))) = (tried.remove(&i), &sig_now) {
                let same =
                    e.ty.signature()
                        .is_some_and(|(eps, er)| eps == *ps && er == *r);
                tsl_diagnostics::timing::add(
                    if same {
                        "lambda retry: reused"
                    } else {
                        "lambda retry: other signature"
                    },
                    std::time::Duration::ZERO,
                );
                if same {
                    self.diags.extend(warnings);
                    if lam.ret.is_none() && *r == Ty::Void {
                        self.contextual_void.insert(lam.span);
                    }
                    checked[i] = Some(e);
                    continue;
                }
            }
            checked[i] = Some(match sig_now {
                Some((ps, r)) => self.check_lambda_with(ctx, lam, Some(ps), r),
                None => self.check_lambda_with(ctx, lam, None, None),
            });
        }
        Some((tys, checked))
    }

    /// The arguments of a call of an instance with parameter types
    /// `params`: those checked while inferring, converted, or else checked
    /// now.
    pub(crate) fn instance_args(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        params: &[Ty],
        args: &[ast::Expr],
        checked: Vec<Option<hir::Expr>>,
        span: Span,
    ) -> Vec<hir::Expr> {
        if checked.is_empty() {
            return self.check_args(ctx, name, params, args, span);
        }
        let optional_tail = args.len() < params.len()
            && params[args.len()..]
                .iter()
                .all(|t| t.is_nullable() || t.is_dynamic());
        if params.len() != args.len() && !optional_tail {
            self.error(
                codes::ARG_COUNT,
                format!(
                    "`{name}` takes {} arguments but {} were given",
                    params.len(),
                    args.len()
                ),
                span,
            );
        }
        let mut out: Vec<hir::Expr> = checked
            .into_iter()
            .enumerate()
            .map(|(i, e)| {
                let e = e.expect("checked argument");
                match params.get(i) {
                    Some(&t) => self.coerce(e, t),
                    None => e,
                }
            })
            .collect();
        if optional_tail {
            for &t in &params[args.len()..] {
                out.push(hir::Expr {
                    kind: ExprKind::Const(hir::Const::Undefined),
                    ty: t,
                    span,
                });
            }
        }
        out
    }

    /// `args` completed with the defaults of the missing trailing type
    /// parameters (unchanged when there are none, or on errors, which
    /// [`Checker::type_arguments`] reports).
    pub(crate) fn with_defaults(
        &mut self,
        params: &[ast::TypeParam],
        args: Vec<Ty>,
        outer: &[(String, Ty)],
    ) -> Vec<Ty> {
        if args.len() >= params.len() || args.contains(&Ty::Error) {
            return args;
        }
        let mut env: Vec<(String, Ty)> = outer.to_vec();
        let mut out = args.clone();
        for (i, p) in params.iter().enumerate() {
            let t = match args.get(i) {
                Some(&t) => t,
                None => match &p.default {
                    Some(d) => self.with_type_env(&env, |this| this.resolve_type(d)),
                    None => return args,
                },
            };
            if i >= args.len() {
                out.push(t);
            }
            env.push((p.name.name.clone(), t));
        }
        out
    }

    /// Calls a generic function: type arguments are explicit or inferred
    /// from the arguments.
    pub(crate) fn generic_call(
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
        let ast::Item::Function(decl) = &module.items[item] else {
            unreachable!()
        };
        if !decl.overloads.is_empty() {
            return self.generic_fn_overload_call(ctx, template, type_args, args, span);
        }
        let sig = GenericSig {
            type_params: &decl.type_params,
            params: &decl.params,
            ret: decl.ret.as_ref(),
            outer: Vec::new(),
            ns: self.item_ns(item),
        };
        let Some((tys, checked)) = self.infer_call(ctx, &sig, type_args, args, span) else {
            return error_expr(span);
        };
        let Some(func) = self.instantiate_fn(template, tys, span) else {
            return self.failed_call(ctx, args, span);
        };
        if self.funcs[func.0 as usize].ret.is_none() {
            self.ensure_checked(func, Some(span));
        }
        let ret = self.funcs[func.0 as usize].ret.unwrap_or(Ty::Error);
        let (callee, hargs) = self.finish_call(ctx, &decl.name.name, func, args, checked, span);
        hir::Expr {
            kind: ExprKind::Call {
                func: callee,
                args: hargs,
            },
            ty: ret,
            span,
        }
    }

    /// Generic function `template` used as a value: an instance for the
    /// explicit type arguments, or for those inferred from the expected
    /// function type (or the defaults).
    pub(crate) fn generic_value(
        &mut self,
        template: FuncId,
        type_args: &[ast::TypeExpr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let FuncSource::Function(item) = self.funcs[template.0 as usize].source else {
            unreachable!()
        };
        let module = self.module;
        let ast::Item::Function(decl) = &module.items[item] else {
            unreachable!()
        };
        let tys: Vec<Ty> = if !type_args.is_empty() {
            type_args.iter().map(|t| self.resolve_type(t)).collect()
        } else {
            let vars: HashSet<String> = decl
                .type_params
                .iter()
                .map(|p| p.name.name.clone())
                .collect();
            let mut bindings = HashMap::default();
            if let Some((ps, r)) = expected.and_then(|t| t.signature()) {
                for (p, t) in decl.params.iter().zip(ps) {
                    if let Some(te) = &p.ty {
                        self.unify_te(te, t, &vars, &mut bindings);
                    }
                }
                if let Some(te) = &decl.ret {
                    self.unify_te(te, r, &vars, &mut bindings);
                }
            }
            let mut tys = Vec::new();
            for p in &decl.type_params {
                match bindings.get(&p.name.name) {
                    Some(&t) => tys.push(t),
                    None if p.default.is_some() => break,
                    None => {
                        self.diags.push(
                            Diagnostic::error(
                                codes::CANNOT_INFER,
                                format!(
                                    "cannot infer the type argument `{}` of `{}`",
                                    p.name.name, decl.name.name
                                ),
                            )
                            .with_span(span)
                            .with_help(format!(
                                "write the type arguments explicitly: `{}<...>`, or give the \
                                 value a function type",
                                decl.name.name
                            )),
                        );
                        return error_expr(span);
                    }
                }
            }
            tys
        };
        let Some(func) = self.instantiate_fn(template, tys, span) else {
            return error_expr(span);
        };
        if self.funcs[func.0 as usize].ret.is_none() {
            self.ensure_checked(func, Some(span));
        }
        self.function_value(Binding::Func(func), span)
    }

    /// The parameter types (and return type, if known) of a function type
    /// annotation whose parameters are all bound.
    fn partial_signature(
        &mut self,
        te: &ast::TypeExpr,
        vars: &HashSet<String>,
        bindings: &HashMap<String, Ty>,
        outer: &[(String, Ty)],
    ) -> Option<(Vec<Ty>, Option<Ty>)> {
        let ast::TypeExpr::Func { params, ret, .. } = te else {
            return None;
        };
        let mut env: Vec<(String, Ty)> = outer.to_vec();
        env.extend(bindings.iter().map(|(k, v)| (k.clone(), *v)));
        let mut ps = Vec::new();
        for p in params {
            if mentions_unbound(p, vars, bindings) {
                return None;
            }
            ps.push(self.with_type_env(&env, |this| this.resolve_type(p)));
        }
        let r = if mentions_unbound(ret, vars, bindings) {
            None
        } else {
            Some(self.with_type_env(&env, |this| this.resolve_type(ret)))
        };
        Some((ps, r))
    }

    /// What the expected type of a call, `expected`, says of its return type
    /// `ret`: the members of a union that are of its shape (`T[] |
    /// Promise<T[]>` for a call that gives a `U[]`: `T[]`).
    fn expected_like(&mut self, ret: &ast::TypeExpr, expected: Ty) -> Ty {
        if !expected.is_union() {
            return expected;
        }
        let promise = |name: &str| name.strip_prefix(ast::PRELUDE_REF).unwrap_or(name) == "Promise";
        let like: Vec<Ty> = match ret {
            ast::TypeExpr::Array(..) | ast::TypeExpr::ReadonlyArray(..) => (expected.members())
                .into_iter()
                .filter(|m| m.elem().is_some() || crate::typeops::tuple_elems(*m).is_some())
                .collect(),
            ast::TypeExpr::Generic { name, args, .. } if args.len() == 1 && promise(&name.name) => {
                (expected.members())
                    .into_iter()
                    .filter(|m| self.promise_elem(*m).is_some())
                    .collect()
            }
            _ => return expected,
        };
        if like.is_empty() {
            expected
        } else {
            Ty::union(like)
        }
    }

    /// Binds type variables of `te` by matching it against `ty`.
    pub(crate) fn unify_te(
        &mut self,
        te: &ast::TypeExpr,
        ty: Ty,
        vars: &HashSet<String>,
        bindings: &mut HashMap<String, Ty>,
    ) {
        if ty == Ty::Error {
            return;
        }
        // `NoInfer<T>` (the built-in one): no candidates from here.
        if let ast::TypeExpr::Generic { name, args, .. } = te {
            if name.name == "NoInfer"
                && args.len() == 1
                && self.module_get(&name.name).is_none()
                && self.type_param(&name.name).is_none()
            {
                return;
            }
        }
        match te {
            ast::TypeExpr::Named(id) if vars.contains(&id.name) => {
                // `null` / `undefined` candidates join the others (as in
                // TypeScript: `first(xs, null)` is `T | null`).
                // So do literal candidates of one base (`"small"` and
                // `"large"`: their union, as in TypeScript).
                let literals = |t: Ty| {
                    let m = t.non_null().members();
                    !m.is_empty() && m.iter().all(|m| m.is_literal())
                };
                let b = bindings.entry(id.name.clone()).or_insert(ty);
                if *b != ty
                    && (b.is_nullish()
                        || ty.is_nullish()
                        || (literals(*b)
                            && literals(ty)
                            && b.non_null().widened() == ty.non_null().widened()))
                {
                    *b = Ty::union([*b, ty]);
                } else if literals(*b) && ty.non_null() == b.non_null().widened() {
                    // (A literal candidate and one of its base: the base, as
                    // in TypeScript: `options: [0, 8], value: n` is `number`.)
                    *b = if b.non_null() == *b {
                        ty
                    } else {
                        Ty::union([ty, b.nullish_part()])
                    };
                }
            }
            ast::TypeExpr::Array(e, _) | ast::TypeExpr::ReadonlyArray(e, _) => {
                // (A tuple for an array: the union of its elements, as in
                // TypeScript: `each(["a", "b"] as const)` for `readonly
                // T[]` has `T` = `"a" | "b"`.)
                // (A union of arrays and tuples: the union of all their
                // elements, `["a", "b"] | ["c", "d"]`.)
                let one = |t: Ty| {
                    t.elem().or_else(|| {
                        crate::typeops::tuple_elems(t)
                            .filter(|es| !es.is_empty())
                            .map(Ty::union)
                    })
                };
                let el = one(ty).or_else(|| {
                    let ms = ty.members();
                    let els: Option<Vec<Ty>> = (ty.is_union() && ms.len() > 1)
                        .then(|| ms.iter().map(|&m| one(m)).collect())
                        .flatten();
                    els.map(Ty::union)
                });
                if let Some(el) = el {
                    self.unify_te(e, el, vars, bindings);
                }
            }
            ast::TypeExpr::Union(parts, _) => {
                // E.g. `T | null | undefined` unified against `number | null |
                // undefined`: strip concrete union members and unify the
                // remainder with the type-var part.
                let mut var_parts = Vec::new();
                let mut concrete = Vec::new();
                for p in parts {
                    if mentions_unbound(p, vars, &HashMap::default()) {
                        var_parts.push(p);
                    } else {
                        concrete.push(self.resolve_type(p));
                    }
                }
                let rem: Vec<Ty> = ty
                    .members()
                    .into_iter()
                    .filter(|m| !concrete.contains(m))
                    .collect();
                if var_parts.len() == 1 {
                    if !rem.is_empty() {
                        self.unify_te(var_parts[0], Ty::union(rem), vars, bindings);
                    }
                } else if var_parts.len() > 1 {
                    // `T | (() => T)`: members of the shape of a part that is
                    // not the bare type parameter (functions, arrays) go to
                    // it, the others to the bare one (as in TypeScript, which
                    // infers from the other parts first).
                    let bare: Vec<&&ast::TypeExpr> = var_parts
                        .iter()
                        .filter(
                            |p| matches!(p, ast::TypeExpr::Named(id) if vars.contains(&id.name)),
                        )
                        .collect();
                    // (Without a bare one, `keyof T | ((d: T) => string)`:
                    // the shaped members only.)
                    let mut rest = Vec::new();
                    for m in rem {
                        // (A function with properties, `Signal<T>`, is of a
                        // function's shape: its `#call` member.)
                        let callable = m.signature().is_some()
                            || self.members_of(m).is_some_and(|ms| {
                                ms.fields
                                    .iter()
                                    .any(|f| f.0 == ast::CALL_MEMBER && f.1.signature().is_some())
                            });
                        let shaped = var_parts.iter().find(|p| match p {
                            ast::TypeExpr::Func { .. } => callable,
                            ast::TypeExpr::Array(..) | ast::TypeExpr::ReadonlyArray(..) => {
                                m.elem().is_some()
                            }
                            // (`T | Promise<T>` for a `Promise<X>`: `X`.)
                            ast::TypeExpr::Generic { name, args, .. } if args.len() == 1 => {
                                name.name
                                    .strip_prefix(ast::PRELUDE_REF)
                                    .unwrap_or(&name.name)
                                    == "Promise"
                                    && self.promise_elem(m).is_some()
                            }
                            _ => false,
                        });
                        // (Or an iteration protocol's, `Iterable<T>`, for
                        // anything iterable: a string.)
                        let shaped = shaped.copied().or_else(|| {
                            var_parts.iter().copied().find(|p| match p {
                                ast::TypeExpr::Generic { name, args, .. } if args.len() == 1 => {
                                    self.protocol_template(&name.name).is_some_and(|pr| {
                                        self.protocol_value_elem(m, pr, name.span).is_some()
                                    })
                                }
                                _ => false,
                            })
                        });
                        match shaped {
                            Some(p) => self.unify_te(p, m, vars, bindings),
                            None => rest.push(m),
                        }
                    }
                    if let ([bare], false) = (&bare[..], rest.is_empty()) {
                        self.unify_te(bare, Ty::union(rest), vars, bindings);
                    }
                }
            }
            ast::TypeExpr::Tuple(elems, _) => {
                // (An array for a tuple: each element its element type, for
                // an argument checked again against the tuple, see
                // `deep_tuple`.)
                if let (Some(el), None) = (ty.elem(), crate::typeops::tuple_elems(ty)) {
                    for e in elems {
                        match e {
                            ast::TupleElem::Required(inner) => {
                                self.unify_te(inner, el, vars, bindings)
                            }
                            ast::TupleElem::Optional(inner) => {
                                self.unify_te(inner, el.non_null(), vars, bindings)
                            }
                            ast::TupleElem::Rest(_) => {}
                        }
                    }
                    return;
                }
                if let Some(ts) = crate::typeops::tuple_elems(ty) {
                    if ts.len() == elems.len()
                        && elems.iter().all(|e| !matches!(e, ast::TupleElem::Rest(_)))
                    {
                        for (e, t) in elems.iter().zip(ts) {
                            match e {
                                ast::TupleElem::Required(inner) => {
                                    self.unify_te(inner, t, vars, bindings);
                                }
                                ast::TupleElem::Optional(inner) => {
                                    self.unify_te(inner, t.non_null(), vars, bindings);
                                }
                                ast::TupleElem::Rest(_) => unreachable!(),
                            }
                        }
                    }
                }
            }
            ast::TypeExpr::Generic { name, args, .. }
                if self.is_builtin_type(name, "Array") && args.len() == 1 =>
            {
                // (A union of arrays and tuples: the union of all their
                // elements, `["a", "b"] | ["c", "d"]`.)
                let one = |t: Ty| {
                    t.elem().or_else(|| {
                        crate::typeops::tuple_elems(t)
                            .filter(|es| !es.is_empty())
                            .map(Ty::union)
                    })
                };
                let el = one(ty).or_else(|| {
                    let ms = ty.members();
                    let els: Option<Vec<Ty>> = (ty.is_union() && ms.len() > 1)
                        .then(|| ms.iter().map(|&m| one(m)).collect())
                        .flatten();
                    els.map(Ty::union)
                });
                if let Some(el) = el {
                    self.unify_te(&args[0], el, vars, bindings);
                }
            }
            ast::TypeExpr::Generic { name, args, .. }
                if self.is_builtin_type(name, "Record") && args.len() == 2 =>
            {
                if let Some(val) = ty.dict_value() {
                    self.unify_te(&args[1], val, vars, bindings);
                } else if let TyKind::Object(fields) = ty.kind() {
                    // An object type: its keys (as literals, as in
                    // TypeScript: `tokens({ a: 1 })` for `Record<K, V>`
                    // has `K` = `"a"`) and its values.
                    if !fields.is_empty() {
                        let keys = Ty::literal(
                            Ty::Str,
                            fields.iter().map(|f| Lit::Str(f.0.clone())).collect(),
                        );
                        self.unify_te(&args[0], keys, vars, bindings);
                        for (_, t) in fields {
                            self.unify_te(&args[1], t, vars, bindings);
                        }
                    }
                }
            }
            ast::TypeExpr::Func { params, ret, .. } => {
                // (A function with properties, `Signal<T>`: its function.)
                let sig = ty.signature().or_else(|| {
                    let m = self.members_of(ty)?;
                    let f = m.fields.iter().find(|f| f.0 == ast::CALL_MEMBER)?;
                    f.1.signature()
                });
                if let Some((ps, r)) = sig {
                    for (p, t) in params.iter().zip(ps) {
                        self.unify_te(p, t, vars, bindings);
                    }
                    self.unify_te(ret, r, vars, bindings);
                }
            }
            ast::TypeExpr::Ctor { params, ret, .. } => {
                if let Some(c) = self.ctor_sig_of(ty) {
                    for (p, t) in params.iter().zip(c.params) {
                        self.unify_te(p, t, vars, bindings);
                    }
                    self.unify_te(ret, c.ret, vars, bindings);
                }
            }
            ast::TypeExpr::Generic { name, args, .. } => {
                // (An iteration protocol, `Iterable<T>`: the element type of
                // anything iterable, a string's characters included.)
                let protocol = match args.as_slice() {
                    [_] if self.instance_args_of(&name.name, ty).is_none() => {
                        self.protocol_template(&name.name)
                    }
                    _ => None,
                };
                if let Some(p) = protocol {
                    if let Some(e) = self.protocol_value_elem(ty, p, name.span) {
                        self.unify_te(&args[0], e, vars, bindings);
                    }
                } else if let Some(inst_args) = self.instance_args_of(&name.name, ty) {
                    for (a, t) in args.iter().zip(inst_args) {
                        self.unify_te(a, t, vars, bindings);
                    }
                } else if let Some(Binding::Interface(i)) = self.module_get(&name.name) {
                    self.unify_iface_props(i, args, ty, vars, bindings);
                } else if let Some(Binding::Alias(item)) = self.module_get(&name.name) {
                    // A generic alias (`Live<T>` = `T | (() => T)`): its
                    // body unified with its own parameters, whose types
                    // are then unified with the arguments.
                    let module = self.module;
                    if let ast::Item::TypeAlias {
                        ty: body,
                        type_params,
                        ..
                    } = &module.items[item]
                    {
                        if type_params.len() == args.len() && !type_params.is_empty() {
                            let inner_vars: HashSet<String> =
                                type_params.iter().map(|p| p.name.name.clone()).collect();
                            let mut inner = HashMap::default();
                            self.unify_te(body, ty, &inner_vars, &mut inner);
                            for (p, a) in type_params.iter().zip(args) {
                                if let Some(&t) = inner.get(&p.name.name) {
                                    self.unify_te(a, t, vars, bindings);
                                }
                            }
                        }
                    }
                }
            }
            ast::TypeExpr::Object(members, _) => {
                // (Also a class: an object literal with getters or methods.)
                let m = self
                    .members_of(ty)
                    .or_else(|| self.class_members(ty).map(std::rc::Rc::new));
                if let Some(m) = m {
                    for sig in members {
                        match sig {
                            ast::MemberSig::Property { name, ty: pt, .. } => {
                                // (A property read through a getter too, see
                                // `accessor_names`.)
                                if let Some(t) = prop_read_type(&m, &name.name) {
                                    self.unify_te(pt, t, vars, bindings);
                                }
                            }
                            ast::MemberSig::Ctor { params, ret, .. } => {
                                if let Some(c) = &m.ctor {
                                    for (p, &t) in params.iter().zip(&c.params) {
                                        if let Some(pt) = &p.ty {
                                            self.unify_te(pt, t, vars, bindings);
                                        }
                                    }
                                    self.unify_te(ret, c.ret, vars, bindings);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// A type argument with no inference candidates: its constraint, or
    /// `unknown` (as in TypeScript).
    fn uninferred(&mut self, env: &[(String, Ty)], p: &ast::TypeParam) -> Ty {
        match &p.constraint {
            Some(c) => {
                let env = env.to_vec();
                self.with_type_env(&env, |this| this.resolve_type(c))
            }
            None => Ty::Unknown,
        }
    }

    /// Unifies the generic interface `Template<args>` against `ty`, which
    /// is not one of its instances (an object literal's type), through the
    /// properties the interface declares: their types give its type
    /// arguments, which are unified with `args`.
    fn unify_iface_props(
        &mut self,
        template: usize,
        args: &[ast::TypeExpr],
        ty: Ty,
        vars: &HashSet<String>,
        bindings: &mut HashMap<String, Ty>,
    ) {
        if self.ifaces[template].type_params.is_empty() || self.ifaces[template].template.is_some()
        {
            return;
        }
        let Some(m) = self
            .members_of(ty)
            .or_else(|| self.class_members(ty).map(std::rc::Rc::new))
        else {
            return;
        };
        let info = &self.ifaces[template];
        let params: HashSet<String> = info
            .type_params
            .iter()
            .map(|p| p.name.name.clone())
            .collect();
        let names: Vec<String> = info
            .type_params
            .iter()
            .map(|p| p.name.name.clone())
            .collect();
        let sigs = info.sigs.clone();
        let ns = self.iface_ns(template);
        let mut inner = HashMap::default();
        self.with_ns(ns, |this| {
            for sig in &sigs {
                if let ast::MemberSig::Property {
                    name,
                    ty: pt,
                    optional,
                    ..
                } = sig
                {
                    if let Some(ft) = prop_read_type(&m, &name.name) {
                        // (`undefined` for an optional property is no
                        // candidate.)
                        let t = if *optional {
                            Ty::union(ft.members().into_iter().filter(|t| *t != Ty::Undefined))
                        } else {
                            ft
                        };
                        if t != Ty::Never {
                            this.unify_te(pt, t, &params, &mut inner);
                        }
                    }
                }
            }
        });
        for (a, n) in args.iter().zip(&names) {
            if let Some(&t) = inner.get(n) {
                self.unify_te(a, t, vars, bindings);
            }
        }
    }

    /// If `ty` is an instance of the generic class or interface `name`,
    /// its type arguments.
    fn instance_args_of(&self, name: &str, ty: Ty) -> Option<Vec<Ty>> {
        let template = match self.module_get(name)? {
            Binding::Class(c) => c,
            Binding::Interface(i) => {
                let info = &self.ifaces[self.iface_index(ty)?];
                if info.template != Some(i) {
                    return None;
                }
                return Some(info.type_args.iter().map(|(_, t)| *t).collect());
            }
            _ => return None,
        };
        let idx = self.class_index(ty)?;
        let info = &self.classes[idx];
        if info.template != Some(template) {
            return None;
        }
        Some(info.type_args.iter().map(|(_, t)| *t).collect())
    }

    // ----- classes -----

    /// Instantiates a generic class.
    pub(crate) fn instantiate_class(
        &mut self,
        template: usize,
        args: Vec<Ty>,
        span: Span,
    ) -> Option<usize> {
        let decl = self.class_decl(template);
        let args = void_as_undefined(self.with_defaults(&decl.type_params, args, &[]));
        if let Some(&c) = self.class_instances.get(&(template, args.clone())) {
            return Some(c);
        }
        if !self.check_inst_depth(&decl.name.name, span) {
            return None;
        }
        let env = self.type_arguments(&decl.type_params, &args, &decl.name.name, span)?;
        let name = format!("{}<{}>", decl.name.name, type_list(&args));
        let idx = self.classes.len();
        self.classes.push(ClassInfo {
            ty: Ty::new_class(&name),
            name: shown_name(name),
            item: self.classes[template].item,
            parent: None,
            fields: Vec::new(),
            methods: Vec::new(),
            vtable: Vec::new(),
            statics: HashMap::default(),
            ctor: FuncId(u32::MAX),
            ctor_access: ast::Access::Public,
            is_abstract: decl.is_abstract,
            state: ResolveState::Pending,
            anonymous: false,
            kind: hir::ClassKind::Plain,
            type_params: Vec::new(),
            type_args: env,
            template: Some(template),
            generic_methods: Vec::new(),
            late_slots: Vec::new(),
            operators: Vec::new(),
        });
        self.class_instances.insert((template, args), idx);
        let next_depth = self.inst_depth + 1;
        self.class_inst_depth.insert(idx, next_depth);
        self.at_inst_depth(next_depth, |this| {
            this.resolve_class(idx);
            this.check_class_initializers(idx);
            this.check_class_implements(idx);
        });
        Some(idx)
    }

    /// `new C(args)` for a generic class without explicit type arguments:
    /// infers them from the constructor parameters.
    pub(crate) fn infer_class_args(
        &mut self,
        ctx: &mut FnCtx,
        template: usize,
        args: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> Option<Vec<Ty>> {
        let decl = self.class_decl(template);
        let Some(ctor) = &decl.ctor else {
            self.diags.push(
                Diagnostic::error(
                    codes::CANNOT_INFER,
                    format!("cannot infer the type arguments of `{}`", decl.name.name),
                )
                .with_span(span)
                .with_help(format!(
                    "write them explicitly: `new {}<...>(...)`",
                    decl.name.name
                )),
            );
            return None;
        };
        let vars: HashSet<String> = decl
            .type_params
            .iter()
            .map(|p| p.name.name.clone())
            .collect();
        let mut bindings = HashMap::default();
        // When the constructor has overloads, prefer inferring from the first
        // overload matching the argument count before falling back to the
        // implementation parameters.
        let infer_params: Vec<Option<ast::TypeExpr>> = if !ctor.overloads.is_empty() {
            ctor.overloads
                .iter()
                .find(|o| {
                    let has_rest = o.params.last().is_some_and(|p| p.rest);
                    let fixed = if has_rest {
                        o.params.len().saturating_sub(1)
                    } else {
                        o.params.len()
                    };
                    let req = o
                        .params
                        .iter()
                        .take(fixed)
                        .filter(|p| !p.optional && p.default.is_none())
                        .count();
                    args.len() >= req && (has_rest || args.len() <= fixed)
                })
                .map(|o| o.params.iter().map(|p| p.ty.clone()).collect())
                .unwrap_or_else(|| ctor.params.iter().map(|p| p.param.ty.clone()).collect())
        } else {
            ctor.params.iter().map(|p| p.param.ty.clone()).collect()
        };
        for (a, p_ty) in args.iter().zip(&infer_params) {
            if matches!(a.kind, ast::ExprKind::Lambda(_)) {
                continue;
            }
            // Checked again later with the instance's parameter types.
            // (A callback's array literal for a parameter with a tuple in
            // it is the tuple: `new Map(xs.map((x) => [x.id, x]))`.)
            self.tuple_ret_hint = p_ty.as_ref().filter(|t| deep_tuple(t)).and_then(tuple_len);
            let (e, _) = self.speculate(|c| c.check_expr(ctx, a, None));
            self.tuple_ret_hint = None;
            if let Some(t) = p_ty {
                self.unify_te(t, e.ty, &vars, &mut bindings);
            }
        }
        // The others from an expected instance of the class (`const m:
        // Map<string, number> = new Map()`), as in TypeScript.
        if let Some(exp) = expected {
            let inst = exp.members().into_iter().find_map(|m| {
                let c = self.class_index(m)?;
                (self.classes[c].template == Some(template))
                    .then(|| self.classes[c].type_args.clone())
            });
            for (name, t) in inst.unwrap_or_default() {
                bindings.entry(name).or_insert(t);
            }
        }
        let mut tys = Vec::new();
        for p in &decl.type_params {
            match bindings.get(&p.name.name) {
                Some(&t) => tys.push(t),
                None if p.default.is_some() => {
                    let env: Vec<(String, Ty)> = decl
                        .type_params
                        .iter()
                        .map(|q| q.name.name.clone())
                        .zip(tys.iter().copied())
                        .collect();
                    let d = p.default.as_ref().expect("a default");
                    let t = self.with_type_env(&env, |this| this.resolve_type(d));
                    tys.push(t);
                }
                None => {
                    let env: Vec<(String, Ty)> = decl
                        .type_params
                        .iter()
                        .map(|q| q.name.name.clone())
                        .zip(tys.iter().copied())
                        .collect();
                    tys.push(self.uninferred(&env, p));
                }
            }
        }
        Some(tys)
    }

    /// Runs `f` for its result alone: the diagnostics it adds are returned
    /// instead of reported. Other checker state it changes stays (see
    /// [`Checker::probe`] for a check whose effects are all undone).
    pub(crate) fn speculate<R>(
        &mut self,
        f: impl FnOnce(&mut Self) -> R,
    ) -> (R, tsl_diagnostics::Diagnostics) {
        let saved = std::mem::take(&mut self.diags);
        self.spec_depth += 1;
        let r = f(self);
        self.spec_depth -= 1;
        // (Function bodies checked meanwhile keep their diagnostics: see
        // `body_diags`.)
        (r, std::mem::replace(&mut self.diags, saved))
    }

    // ----- interfaces and aliases -----

    pub(crate) fn instantiate_iface(
        &mut self,
        template: usize,
        args: Vec<Ty>,
        span: Span,
    ) -> Option<Ty> {
        let params = self.ifaces[template].type_params.clone();
        let args = void_as_undefined(self.with_defaults(&params, args, &[]));
        let base = self.ifaces[template].name.clone();
        if let Some(&t) = self.iface_instances.get(&(template, args.clone())) {
            return Some(t);
        }
        if !self.check_inst_depth(&base, span) {
            return None;
        }
        let env = self.type_arguments(&params, &args, &base, span)?;
        let name = format!("{base}<{}>", type_list(&args));
        let ty = Ty::new_interface(&name);
        let idx = self.ifaces.len();
        self.ifaces.push(IfaceInfo {
            name,
            ty,
            sigs: self.ifaces[template].sigs.clone(),
            extends: self.ifaces[template].extends.clone(),
            members: Default::default(),
            state: ResolveState::Pending,
            type_params: Vec::new(),
            type_args: env,
            template: Some(template),
            generic_instances: Vec::new(),
            class_base: None,
            index: None,
            index_ty: None,
        });
        self.iface_instances.insert((template, args), ty);
        self.at_inst_depth(self.inst_depth + 1, |this| this.resolve_interface(idx));
        Some(ty)
    }

    pub(crate) fn instantiate_alias(
        &mut self,
        item: usize,
        args: Vec<Ty>,
        span: Span,
    ) -> Option<Ty> {
        let module = self.module;
        let ast::Item::TypeAlias {
            name,
            type_params,
            ty,
            ..
        } = &module.items[item]
        else {
            unreachable!()
        };
        // (Defaults and the body are resolved where the alias is declared.)
        let decl_ns = self.item_ns(item);
        let mut args = self.with_ns(decl_ns.clone(), |this| {
            this.with_defaults(type_params, args, &[])
        });
        if name.name == "IteratorResult" {
            for a in &mut args {
                if *a == Ty::Void {
                    *a = Ty::Undefined;
                }
            }
        }
        if let Some(&t) = self.alias_instances.get(&(item, args.clone())) {
            return Some(t);
        }
        let key = (item, args.clone());
        if self.resolving_generic_aliases.contains(&key) && recursive_shape(ty) {
            // A union that refers to itself with the same arguments
            // (`type S<T> = T | S<T>[]`): a recursive type, defined once
            // the body is resolved.
            let shown = args.iter().map(|a| a.to_string()).collect::<Vec<_>>();
            let display = format!("{}<{}>", name.name, shown.join(", "));
            return Some(
                *self
                    .recursive_generic_unions
                    .entry(key)
                    .or_insert_with(|| Ty::reserve_recursive(&display)),
            );
        }
        if self.resolving_generic_aliases.contains(&key) {
            self.error(
                codes::GENERIC_RECURSION,
                format!("type alias `{}` circularly references itself", name.name),
                span,
            );
            return Some(Ty::Error);
        }
        if !self.check_inst_depth(&name.name, span) {
            return Some(Ty::Error);
        }
        let env = self.type_arguments(type_params, &args, &name.name, span)?;
        self.resolving_generic_aliases.push(key);
        let t = self.at_inst_depth(self.inst_depth + 1, |this| {
            this.with_ns(decl_ns, |this| {
                this.with_type_env(&env, |this| this.resolve_type(ty))
            })
        });
        self.resolving_generic_aliases.pop();
        let t = match self.recursive_generic_unions.get(&(item, args.clone())) {
            Some(_) if t == Ty::Error => t,
            Some(&r) if r.define_recursive(t) => r,
            Some(_) => {
                self.error(
                    codes::UNKNOWN_TYPE,
                    format!("type alias `{}` refers to itself", name.name),
                    span,
                );
                Ty::Error
            }
            None => t,
        };
        self.alias_instances.insert((item, args), t);
        Some(t)
    }

    /// Resolves `Name<Args>`.
    pub(crate) fn resolve_generic(
        &mut self,
        name: &ast::Ident,
        args: &[ast::TypeExpr],
        span: Span,
    ) -> Ty {
        let tys: Vec<Ty> = args.iter().map(|a| self.resolve_type(a)).collect();
        let result = match self.type_get(&name.name) {
            Some(Binding::Class(c)) if !self.classes[c].type_params.is_empty() => self
                .instantiate_class(c, tys, span)
                .map(|i| self.classes[i].ty),
            Some(Binding::Interface(i)) if !self.ifaces[i].type_params.is_empty() => {
                self.instantiate_iface(i, tys, span)
            }
            Some(Binding::Alias(item)) => {
                let module = self.module;
                match &module.items[item] {
                    ast::Item::TypeAlias { type_params, .. } if !type_params.is_empty() => {
                        self.instantiate_alias(item, tys, span)
                    }
                    _ => {
                        self.not_generic(name, span);
                        None
                    }
                }
            }
            Some(Binding::Class(_) | Binding::Interface(_)) => {
                self.not_generic(name, span);
                None
            }
            None if self.is_builtin_type(name, "Record") => match tys.as_slice() {
                // Literal keys: an object type with those properties.
                [k, v] if k.members().iter().all(|m| m.is_literal()) => {
                    let mut fields: Vec<(String, Ty)> = Vec::new();
                    for m in k.members() {
                        for l in m.literals().map(|(_, ls)| ls).unwrap_or_default() {
                            let key = match l {
                                hir::Lit::Str(s) => s,
                                hir::Lit::Num(bits) => f64::from_bits(bits).to_string(),
                                hir::Lit::Bool(b) => b.to_string(),
                            };
                            fields.push((key, *v));
                        }
                    }
                    Some(Ty::object(fields))
                }
                [k, v]
                    if *k == Ty::Str
                        || k.is_numeric()
                        || (k.is_union()
                            && k.members().iter().all(|m| *m == Ty::Str || m.is_numeric())) =>
                {
                    Some(Ty::dict(*v))
                }
                [Ty::Error, _] | [_, Ty::Error] => None,
                [_, _] => {
                    self.error(
                        codes::NOT_IMPLEMENTED,
                        "dictionary keys other than `string` or `number` are not implemented yet",
                        span,
                    );
                    None
                }
                _ => {
                    self.error(
                        codes::TYPE_MISMATCH,
                        "`Record` takes a key type and a value type",
                        span,
                    );
                    None
                }
            },
            _ => {
                self.error(
                    codes::UNKNOWN_TYPE,
                    format!("cannot find generic type `{}`", name.name),
                    span,
                );
                None
            }
        };
        result.unwrap_or(Ty::Error)
    }

    fn not_generic(&mut self, name: &ast::Ident, span: Span) {
        self.error(
            codes::TYPE_MISMATCH,
            format!("`{}` is not generic", name.name),
            span,
        );
    }

    pub(crate) fn needs_type_args(&mut self, name: &ast::Ident) -> Ty {
        self.error(
            codes::CANNOT_INFER,
            format!("generic type `{}` needs type arguments", name.name),
            name.span,
        );
        Ty::Error
    }
}

/// The declared type of argument `i` of a call: that of parameter `i`, or
/// for the arguments of a rest parameter, its element type (a spread
/// argument has the rest parameter's own type).
impl Checker<'_> {
    pub(crate) fn arg_type_expr<'p>(
        &self,
        params: &'p [ast::Param],
        i: usize,
    ) -> Option<&'p ast::TypeExpr> {
        match params.last() {
            Some(last) if last.rest && i + 1 >= params.len() => match last.ty.as_ref()? {
                ast::TypeExpr::Array(e, _) | ast::TypeExpr::ReadonlyArray(e, _) => Some(e),
                ast::TypeExpr::Generic { name, args, .. }
                    if self.is_builtin_type(name, "Array") && args.len() == 1 =>
                {
                    Some(&args[0])
                }
                other => Some(other),
            },
            _ => params.get(i).and_then(|p| p.ty.as_ref()),
        }
    }
}

/// Whether a type expression mentions a type variable that is not bound.
fn mentions_unbound(
    te: &ast::TypeExpr,
    vars: &HashSet<String>,
    bindings: &HashMap<String, Ty>,
) -> bool {
    match te {
        ast::TypeExpr::Named(id) => vars.contains(&id.name) && !bindings.contains_key(&id.name),
        ast::TypeExpr::Array(e, _) | ast::TypeExpr::ReadonlyArray(e, _) => {
            mentions_unbound(e, vars, bindings)
        }
        ast::TypeExpr::Generic { args, .. }
        | ast::TypeExpr::Union(args, _)
        | ast::TypeExpr::Intersection(args, _) => {
            args.iter().any(|a| mentions_unbound(a, vars, bindings))
        }
        ast::TypeExpr::Object(members, _) => members.iter().any(|m| match m {
            ast::MemberSig::Property { ty, .. } => mentions_unbound(ty, vars, bindings),
            ast::MemberSig::Method { params, ret, .. }
            | ast::MemberSig::Ctor { params, ret, .. } => {
                mentions_unbound(ret, vars, bindings)
                    || params.iter().any(|p| {
                        p.ty.as_ref()
                            .is_some_and(|t| mentions_unbound(t, vars, bindings))
                    })
            }
        }),
        ast::TypeExpr::Func { params, ret, .. } | ast::TypeExpr::Ctor { params, ret, .. } => {
            mentions_unbound(ret, vars, bindings)
                || params.iter().any(|p| mentions_unbound(p, vars, bindings))
        }
        ast::TypeExpr::Literal(..)
        | ast::TypeExpr::TypeOf(_)
        | ast::TypeExpr::TypeOfGeneric { .. }
        | ast::TypeExpr::Internal(..) => false,
        ast::TypeExpr::Tuple(xs, _) => xs.iter().any(|x| mentions_unbound(x.ty(), vars, bindings)),
        ast::TypeExpr::KeyOf(x, _) => mentions_unbound(x, vars, bindings),
        ast::TypeExpr::Index { object, index, .. } => {
            mentions_unbound(object, vars, bindings) || mentions_unbound(index, vars, bindings)
        }
        ast::TypeExpr::Conditional {
            check,
            extends,
            then,
            else_,
            ..
        } => [check, extends, then, else_]
            .iter()
            .any(|x| mentions_unbound(x, vars, bindings)),
        ast::TypeExpr::Mapped {
            keys,
            as_name,
            value,
            ..
        } => {
            mentions_unbound(keys, vars, bindings)
                || as_name
                    .as_deref()
                    .is_some_and(|a| mentions_unbound(a, vars, bindings))
                || mentions_unbound(value, vars, bindings)
        }
        ast::TypeExpr::TemplateLiteral { types, .. } => {
            types.iter().any(|t| mentions_unbound(t, vars, bindings))
        }
        ast::TypeExpr::Infer { constraint, .. } => constraint
            .as_deref()
            .is_some_and(|c| mentions_unbound(c, vars, bindings)),
        ast::TypeExpr::Predicate(p) => {
            p.ty.as_ref()
                .is_some_and(|t| mentions_unbound(t, vars, bindings))
        }
    }
}

/// Whether type expression `te` has a tuple type in it (`[string, V][]`).
fn deep_tuple(te: &ast::TypeExpr) -> bool {
    match te {
        ast::TypeExpr::Tuple(..) => true,
        ast::TypeExpr::Union(members, _) => members.iter().any(deep_tuple),
        ast::TypeExpr::Array(e, _) | ast::TypeExpr::ReadonlyArray(e, _) => deep_tuple(e),
        ast::TypeExpr::Generic { args, .. } => args.iter().any(deep_tuple),
        _ => false,
    }
}

/// The length of the first tuple type in `te` (see `deep_tuple`), when it
/// has no rest or optional elements.
fn tuple_len(te: &ast::TypeExpr) -> Option<usize> {
    match te {
        ast::TypeExpr::Tuple(elems, _) => elems
            .iter()
            .all(|e| matches!(e, ast::TupleElem::Required(_)))
            .then_some(elems.len()),
        ast::TypeExpr::Union(members, _) => members.iter().find_map(tuple_len),
        ast::TypeExpr::Array(e, _) | ast::TypeExpr::ReadonlyArray(e, _) => tuple_len(e),
        ast::TypeExpr::Generic { args, .. } => args.iter().find_map(tuple_len),
        _ => None,
    }
}

/// Whether a constraint has a tuple type (at the top or as a member of a
/// union): a type parameter with it is inferred as a tuple from an array
/// literal.
fn has_tuple(te: &ast::TypeExpr) -> bool {
    match te {
        ast::TypeExpr::Tuple(..) => true,
        ast::TypeExpr::Union(members, _) => members.iter().any(has_tuple),
        _ => false,
    }
}

/// Type arguments of a class or interface instance: `void` is stored as
/// `undefined` (`Promise<void>`, `Box<void>`: fields and parameters hold
/// values, and the only value of `void` is `undefined`).
fn void_as_undefined(mut args: Vec<Ty>) -> Vec<Ty> {
    for a in &mut args {
        if *a == Ty::Void {
            *a = Ty::Undefined;
        }
    }
    args
}

/// Whether a generic alias body may refer to itself: a union, or an array
/// of a union (`type A<T> = readonly (T | A<T>)[]`).
fn recursive_shape(ty: &ast::TypeExpr) -> bool {
    match ty {
        ast::TypeExpr::Union(..) => true,
        ast::TypeExpr::Array(e, _) | ast::TypeExpr::ReadonlyArray(e, _) => {
            matches!(**e, ast::TypeExpr::Union(..))
        }
        _ => false,
    }
}

/// The type property `name` of a type with members `m` is read as: a
/// field, or the result of its getter (a getter method, see
/// `accessor_names`, or an object literal's `get name() { ... }`).
fn prop_read_type(m: &crate::iface::Members, name: &str) -> Option<Ty> {
    let g = getter(name);
    let lit_getter = method_field(&getter(name));
    m.fields
        .iter()
        .find(|f| f.0 == name)
        .map(|f| f.1)
        .or_else(|| m.methods.iter().find(|x| x.0 == g).map(|x| x.2))
        .or_else(|| {
            m.fields
                .iter()
                .find(|f| f.0 == lit_getter)
                .and_then(|f| f.1.signature())
                .map(|(_, r)| r)
        })
}

/// Counts how a trial check of a lambda went (`TSL_TIMINGS`).
fn count_outcome(what: &'static str, d: &tsl_diagnostics::Diagnostics) {
    if !tsl_diagnostics::timing::enabled() {
        return;
    }
    let errors = d
        .iter()
        .any(|x| x.severity == tsl_diagnostics::Severity::Error);
    let name = match (errors, d.is_empty(), what) {
        (true, _, "lambda in context") => "lambda in context: errors",
        (false, false, "lambda in context") => "lambda in context: warnings only",
        (_, true, "lambda in context") => "lambda in context: kept",
        (true, _, "lambda trial") => "lambda trial: errors",
        (false, false, "lambda trial") => "lambda trial: warnings only",
        (_, true, "lambda trial") => "lambda trial: clean",
        (true, _, _) => "lambda trial without context: errors",
        (false, false, _) => "lambda trial without context: warnings only",
        (_, true, _) => "lambda trial without context: clean",
    };
    tsl_diagnostics::timing::add(name, std::time::Duration::ZERO);
    if let Some(first) = d.iter().next() {
        let key: &'static str =
            Box::leak(format!("{what}: first diagnostic {}", first.code).into_boxed_str());
        tsl_diagnostics::timing::add(key, std::time::Duration::ZERO);
    }
}
