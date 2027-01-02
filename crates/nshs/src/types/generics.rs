//! Generics, by monomorphization: every distinct list of type arguments of
//! a generic function, class, interface or type alias creates a separate
//! instance whose declaration is checked with the type parameters bound
//! to the arguments. HIR never contains type parameters.

use crate::{
    diagnostics::{
        codes,
        map::{HashMap, HashSet},
        names::{getter, method_field, MemberName},
        Diagnostic, Span,
    },
    hir::{self as hir, ExprKind, FuncId, Lit, Ty, TyKind},
    syntax::ast,
    types::{
        class::{ClassInfo, ResolveState},
        closure::Context,
        hir_build::error_expr,
        iface::IfaceInfo,
        Binding, CheckState, Checker, FnCtx, FuncInfo, FuncSource,
    },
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
    let mut open = Vec::new();
    let mut before = '\0';
    for c in name.chars() {
        let arrow = before == '=' && c == '>';
        before = c;
        out.push(c);
        match c {
            '{' => open.push((out.len(), '}')),
            '<' => open.push((out.len(), '>')),
            '(' => open.push((out.len(), ')')),
            '[' => open.push((out.len(), ']')),
            '}' | '>' | ')' | ']' if !arrow => {
                if let Some((from, _)) = open.pop() {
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
    // A shortened type can end before its closing bracket. Elide the
    // group as usual so a symbol key in it cannot hide the method name
    // that follows (see `diagnostics::names::own_part`).
    if let Some(&(from, close)) = open.first().filter(|_| name.ends_with("...")) {
        out.truncate(from);
        out.push('…');
        out.push(close);
    }
    out
}

/// The members of a function: its call signature.
fn function_members(ty: Ty) -> Option<crate::types::iface::Members> {
    ty.signature()?;
    Some(crate::types::iface::Members {
        fields: vec![(ast::CALL_MEMBER.to_string(), ty, true)],
        ..Default::default()
    })
}

impl Checker<'_> {
    /// Looks up a type parameter binding.
    pub(crate) fn type_param(&self, name: &str) -> Option<Ty> {
        self.type_env
            .iter()
            .rev()
            .find_map(|env| env.get(name).copied())
            .or_else(|| self.typeof_params.get(name).copied())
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

    /// `args`, with the constraints of `params` for those no value has: in a
    /// call that does not run (of what is an array, where it is none).
    pub(crate) fn possible_args(&mut self, params: &[ast::TypeParam], args: Vec<Ty>) -> Vec<Ty> {
        if !args.contains(&Ty::Never) {
            return args;
        }
        let mut env: Vec<(String, Ty)> = Vec::new();
        for (p, mut t) in params.iter().zip(args) {
            if let (Ty::Never, Some(c)) = (t, &p.constraint) {
                let bound = self.with_type_env(&env, |this| this.resolve_type(c));
                if bound != Ty::Error && !self.satisfies(t, bound) {
                    t = bound;
                }
            }
            env.push((p.name.name.clone(), t));
        }
        env.into_iter().map(|(_, t)| t).collect()
    }

    /// Whether a type argument satisfies a constraint.
    fn satisfies(&mut self, t: Ty, bound: Ty) -> bool {
        // (A class named in a type alias: its base and members.)
        if let Some(class) = self.class_index(t) {
            if self.classes[class].state == crate::types::class::ResolveState::Pending {
                self.resolve_class(class);
            }
        }
        // (As in TypeScript, whatever the constraint.)
        if t == Ty::Any {
            return true;
        }
        // `T extends object`: objects, arrays and functions.
        if matches!(bound, Ty::AnyObject | Ty::AnyFunction) {
            return self.is_any_of(t, bound);
        }
        if bound.is_dynamic() {
            return true;
        }
        if self.is_empty_object(bound) {
            return !t.is_nullable() && t != Ty::Void;
        }
        // (A recursive alias in a union: its members.)
        let (t, bound) = (t.flat(), bound.flat());
        if t.is_union() && !t.within(bound) {
            return t.members().into_iter().all(|m| self.satisfies(m, bound));
        }
        // (`T extends readonly unknown[] | []`: any member; `unknown[]`
        // takes every array and tuple.)
        if bound.is_union() && !t.is_union() {
            return bound.members().into_iter().any(|b| self.satisfies(t, b));
        }
        if bound.elem().is_some_and(Ty::is_dynamic)
            && (t.elem().is_some() || crate::types::typeops::tuple_elems(t).is_some())
        {
            return true;
        }
        // (`T extends Record<string, any>`: any object, also one of an
        // interface or a class, as in TypeScript.)
        if bound.dict_value() == Some(Ty::Any) && self.is_non_primitive(t) {
            return true;
        }
        if let (Some(value), Some(of)) = (bound.dict_value(), t.dict_value()) {
            return of == value || value.is_dynamic() || self.satisfies(of, value);
        }
        // An object for a dictionary: each of its properties (`{ a: [string] }`
        // for `Record<string, unknown[]>`).
        if let (Some(value), None) = (bound.dict_value(), t.dict_value()) {
            if t.is_structural() {
                if let Some(fields) = self.fields_of(t) {
                    return (fields.into_iter()).all(|(_, f)| {
                        f == value || value.is_dynamic() || self.satisfies(f, value)
                    });
                }
            }
        }
        // A tuple for an array of a supertype of its elements (`["a", "c"]
        // as const` for `readonly (keyof T)[]`).
        if let (Some(be), Some(elems)) = (bound.elem(), crate::types::typeops::tuple_elems(t)) {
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
            // (An interface that extends the class.)
            || self.extends_class(t, bound)
            // (Nothing is converted to the constraint, so a property may be
            // stored otherwise: `dir: boolean` for `dir?: boolean`.)
            || self.structural_mismatch(t, bound) == Some(None)
            || ((t.is_structural() || self.class_index(t).is_some())
                && bound.is_structural()
                && self.can_coerce_to(t, bound))
            || self.function_extends(t, bound)
    }

    /// Maximum generic monomorphization chain/nesting depth before reporting
    /// infinite generic instantiation recursion (`NSHS2023`).
    pub(crate) const MAX_INST_DEPTH: u32 = 64;

    /// Runs `f` with instances nested `depth` deep.
    pub(crate) fn at_inst_depth<R>(&mut self, depth: u32, f: impl FnOnce(&mut Self) -> R) -> R {
        let outer = std::mem::replace(&mut self.inst_depth, depth);
        let r = f(self);
        self.inst_depth = outer;
        r
    }

    /// Runs `f`, which makes what is called of class `class` for objects not
    /// known to be of it. `None` when the class is there for such calls
    /// alone (see [`Checker::grown`]).
    pub(crate) fn for_unknown<R>(
        &mut self,
        class: usize,
        f: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        let depth = self.class_inst_depth.get(&class).copied().unwrap_or(0);
        (!self.grown(class)).then(|| self.at_inst_depth(depth + Self::MAX_INST_DEPTH / 6, f))
    }

    /// Whether `class` was made for calls on objects of unknown classes that
    /// such calls gave themselves, several times over: there would be no end
    /// of the instances of a class with a method `zip<U>(): Box<[T, U]>`.
    pub(crate) fn grown(&self, class: usize) -> bool {
        (self.class_inst_depth.get(&class)).is_some_and(|&d| d >= Self::MAX_INST_DEPTH / 2)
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
                    "nshs monomorphizes generics at compile time; avoid recursive generic instantiations that construct infinitely growing type arguments",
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
            let args = this.with_defaults(&decl.type_params, args, &[]);
            this.possible_args(&decl.type_params, args)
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

    /// Infers from a generic function given with its own arguments
    /// (`component(Segmented, props)` for `<P, R>(c: (props: P) => R, props:
    /// P)`): the types of its parameters as in the call `Segmented(props)`.
    /// (TypeScript infers so for the JSX element the call stands for.)
    fn infer_applied(
        &mut self,
        ctx: &mut FnCtx,
        sig: &GenericSig<'_>,
        args: &[ast::Expr],
        vars: &HashSet<String>,
        bindings: &mut HashMap<String, Ty>,
        span: Span,
    ) {
        fn variable<'t>(te: &'t ast::TypeExpr, vars: &HashSet<String>) -> Option<&'t String> {
            match te {
                ast::TypeExpr::Named(id) if vars.contains(&id.name) => Some(&id.name),
                _ => None,
            }
        }
        for (i, a) in args.iter().enumerate() {
            let (Some(ast::TypeExpr::Func { params, .. }), ast::ExprKind::Ident(id)) =
                (self.arg_type_expr(sig.params, i), &a.kind)
            else {
                continue;
            };
            let given: Option<Vec<(&String, ast::Expr)>> = params
                .iter()
                .map(|p| {
                    let name = variable(p, vars).filter(|n| !bindings.contains_key(*n))?;
                    let of = |j: &usize| {
                        let te = self.arg_type_expr(sig.params, *j);
                        te.and_then(|te| variable(te, vars)) == Some(name)
                    };
                    let j = (0..args.len()).find(of)?;
                    Some((name, args[j].clone()))
                })
                .collect();
            let Some(given) = given.filter(|g| !g.is_empty()) else {
                continue;
            };
            let Some(Binding::Func(func)) = self.resolve_name(ctx, &id.name) else {
                continue;
            };
            let FuncSource::Function(item) = self.funcs[func.0 as usize].source else {
                continue;
            };
            let module = self.module;
            let ast::Item::Function(decl) = &module.items[item] else {
                continue;
            };
            if decl.type_params.is_empty() || !decl.overloads.is_empty() {
                continue;
            }
            let applied = GenericSig {
                type_params: &decl.type_params,
                params: &decl.params,
                ret: decl.ret.as_ref(),
                outer: Vec::new(),
                ns: self.item_ns(item),
            };
            let (names, own): (Vec<&String>, Vec<ast::Expr>) = given.into_iter().unzip();
            let (instance, _) = self.speculate(|c| {
                let (tys, _) = c.infer_call(ctx, &applied, &[], &own, span)?;
                c.instantiate_fn(func, tys, span)
            });
            let Some(instance) = instance else { continue };
            let types = &self.funcs[instance.0 as usize].params;
            for (name, &ty) in names.into_iter().zip(types) {
                bindings.entry(name.clone()).or_insert(ty);
            }
        }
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

    /// The type `te` of `sig` is with the type arguments `bindings`.
    fn type_with(
        &mut self,
        sig: &GenericSig<'_>,
        bindings: &HashMap<String, Ty>,
        te: &ast::TypeExpr,
    ) -> Ty {
        let env: Vec<(String, Ty)> = bindings.iter().map(|(k, v)| (k.clone(), *v)).collect();
        self.with_ns(sig.ns.clone(), |this| {
            this.with_type_env(&sig.outer, |this| {
                this.with_type_env(&env, |this| this.resolve_type(te))
            })
        })
    }

    /// The type predicate of function `f` when it is given a value of type
    /// `tested`, which a generic one's type arguments are inferred from
    /// (`xs.filter(isPresent)`).
    fn predicate_of(
        &mut self,
        ctx: &mut FnCtx,
        f: &ast::Expr,
        tested: Option<Ty>,
        span: Span,
    ) -> Option<crate::types::ResolvedPredicate> {
        let Some(tested) = tested else {
            return self.resolve_call_predicate(ctx, f, &[], &[], span);
        };
        let id = ctx.add_local("#tested", tested);
        let mut scope = HashMap::default();
        scope.insert("#tested".to_string(), Binding::Local { id, mutable: false });
        ctx.scopes.push(scope);
        let arg = crate::types::destructure::name_expr("#tested", span);
        let found = self.resolve_call_predicate(ctx, f, &[], &[arg], span);
        ctx.scopes.pop();
        found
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
        // (`xs.every(Number.isFinite)`: a function of a namespace by its
        // name, as one of the module is.)
        let mut named: Vec<ast::Expr> = Vec::new();
        for (i, a) in args.iter().enumerate() {
            if !matches!(a.kind, ast::ExprKind::Member { .. }) {
                continue;
            }
            if let Some(name) = self.ns_rewrite(ctx, a) {
                if named.is_empty() {
                    named = args.to_vec();
                }
                named[i] = name;
            }
        }
        let args = if named.is_empty() { args } else { &named };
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
        // (Those of the code around a local function are known.)
        let implicit = sig.type_params.iter().filter(|p| p.implicit);
        let mut bindings: HashMap<String, Ty> = implicit
            .filter_map(|p| Some((p.name.name.clone(), self.type_param(&p.name.name)?)))
            .collect();
        let vars: HashSet<String> = param_names
            .iter()
            .filter(|n| !bindings.contains_key(*n))
            .cloned()
            .collect();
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
            let Some(ast::TypeExpr::Func { ret, .. }) = self.arg_type_expr(sig.params, i + offset)
            else {
                continue;
            };
            // (A function with a predicate, by its name: `xs.filter(isText)`.)
            // (A local generic one is a method of an object, see
            // `ast::CALL_METHOD`.)
            let named = match &a.kind {
                ast::ExprKind::Ident(_) => true,
                ast::ExprKind::Member { property, .. } => property.name == ast::CALL_METHOD,
                _ => false,
            };
            if let (
                true,
                ast::TypeExpr::Predicate(want),
                Some(ast::TypeExpr::Func { params, .. }),
            ) = (named, &**ret, self.arg_type_expr(sig.params, i + offset))
            {
                let tested = (params.first())
                    .filter(|p| !mentions_unbound(p, &vars, &bindings))
                    .map(|p| self.type_with(sig, &bindings, p));
                let have = self.predicate_of(ctx, a, tested, span);
                if let (Some(ast::TypeExpr::Named(id)), Some(t)) =
                    (&want.ty, have.and_then(|p| p.target))
                {
                    if vars.contains(&id.name) && !bindings.contains_key(&id.name) {
                        bindings.insert(id.name.clone(), t);
                    }
                }
                continue;
            }
            let ast::ExprKind::Lambda(lam) = &a.kind else {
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
                let pts: Vec<Ty> = params
                    .iter()
                    .map(|p| match mentions_unbound(p, &vars, &bindings) {
                        true => Ty::Error,
                        false => self.type_with(sig, &bindings, p),
                    })
                    .collect();
                // (Of the first parameter, `value is S`: a function type's
                // parameters are not named here.)
                if let Some((0, t)) = self.inferred_predicate(ctx, lam, &pts) {
                    bindings.insert(id.name.clone(), t);
                } else if self.of_overloads && !pts.contains(&Ty::Error) {
                    // (No predicate: another overload is for it, which may
                    // take any result, not only a boolean.)
                    self.error(
                        codes::TYPE_MISMATCH,
                        "a type predicate (`x is T`) is expected here",
                        a.span,
                    );
                    return None;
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
                    .all(|m| {
                        m.is_literal()
                            || matches!(*m, Ty::Str | Ty::F64 | Ty::Bool)
                            || self.is_symbol(*m)
                    })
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
                    let mut e = c.check_expr(ctx, a, None);
                    // (Functions whose parameters need the type argument give
                    // nothing yet: inferred from the other properties.)
                    if let (Ty::Error, Some(rest)) = (e.ty, without_untyped_functions(a)) {
                        e = c.check_expr(ctx, &rest, None);
                    }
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
        if first_ty.is_none() {
            self.infer_applied(ctx, sig, args, &vars, &mut bindings, span);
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
                    bindings.insert(id.name.clone(), crate::types::typeops::tuple_type(elems));
                    rest_tuple_from = start;
                }
            }
        }
        // One whose type the others decide (`...args: Events[K]`): checked
        // once it is known.
        let decided = |t: &ast::TypeExpr| match t {
            ast::TypeExpr::Index { .. } => true,
            ast::TypeExpr::Generic { name, .. } => {
                matches!(name.name.as_str(), "Parameters" | "ConstructorParameters")
            }
            _ => false,
        };
        if let Some(p) = sig.params.last().filter(|p| p.rest) {
            if p.ty.as_ref().is_some_and(decided) {
                rest_tuple_from = (sig.params.len() - 1).saturating_sub(offset);
            }
        }
        // Lambdas and generic functions passed as values are checked after
        // the other arguments, with the parameter types inferred so far.
        // So are object literals for parameters whose types use them, to be
        // checked against those types once the type parameters are known.
        let untyped = |e: &ast::Expr| match &e.kind {
            ast::ExprKind::Lambda(l) => l.params.iter().any(|p| p.ty.is_none()),
            _ => false,
        };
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
            // `Promise<number[]>`.)
            // (Or one of lambdas, whose parameters they give: `[(x) => x + 1]`
            // for `((x: T) => T)[]`.)
            ast::ExprKind::Array(items) if items.is_empty() || items.iter().any(untyped) => this
                .arg_type_expr(sig.params, i + offset)
                .is_some_and(|te| mentions_unbound(te, &vars, &HashMap::default())),
            _ => false,
        };
        // The arguments of a function that declares its parameters, for an
        // array literal next to it: `run((n: number, s: string) => ..., [1,
        // "a"])` for `f: (...args: A) => R` and `args: A`.
        let has_list = |a: &ast::Expr| matches!(&a.kind, ast::ExprKind::Array(l) if !l.is_empty());
        for (i, a) in args.iter().enumerate() {
            let (ast::ExprKind::Lambda(l), true) = (&a.kind, args.iter().any(has_list)) else {
                continue;
            };
            let Some(ast::TypeExpr::Func {
                params, rest: true, ..
            }) = self.arg_type_expr(sig.params, i + offset)
            else {
                continue;
            };
            let [ast::TypeExpr::Named(id)] = params.as_slice() else {
                continue;
            };
            let declared: Option<Vec<&ast::TypeExpr>> = (l.params.iter())
                .map(|p| {
                    let plain = !p.rest && !p.optional && p.default.is_none();
                    p.ty.as_ref().filter(|_| plain)
                })
                .collect();
            if let (Some(types), true) = (declared, vars.contains(&id.name)) {
                let types: Vec<Ty> = types.into_iter().map(|t| self.resolve_type(t)).collect();
                if !types.is_empty() && !types.contains(&Ty::Error) {
                    let list = crate::types::typeops::tuple_type(types);
                    bindings.entry(id.name.clone()).or_insert(list);
                }
            }
        }
        // Generic functions that are objects: as those `deferred`.
        let mut generic_values: HashMap<usize, hir::Expr> = HashMap::default();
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
                        bindings.insert(id.name.clone(), crate::types::typeops::tuple_type(elems));
                        continue;
                    }
                }
            }
            // (`Promise.all(ids)` of a `Set`, or an `any` value: TypeScript's
            // library has a signature for any iterable, here its elements in
            // an array.)
            if let Some(ast::TypeExpr::Named(id)) = param_te {
                let listed = sig.type_params.iter().any(|p| {
                    p.name.name == id.name
                        && !bindings.contains_key(&id.name)
                        && p.constraint.as_ref().is_some_and(has_tuple)
                        && self.in_prelude(p.name.span)
                });
                if listed {
                    let ty = self.speculate(|c| c.check_expr(ctx, a, None).ty).0;
                    let array =
                        ty.elem().is_some() || crate::types::typeops::tuple_elems(ty).is_some();
                    let iterable = !array && !ty.is_union() && {
                        ty == Ty::Any || self.iter_elem(ty, a.span).is_some()
                    };
                    if iterable {
                        let spread = |kind| ast::Expr { kind, span: a.span };
                        let elements = spread(ast::ExprKind::Spread(Box::new(a.clone())));
                        let list = spread(ast::ExprKind::Array(vec![elements]));
                        let e = self.check_expr(ctx, &list, None);
                        bindings.insert(id.name.clone(), e.ty);
                        checked[i] = Some(e);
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
            // Infer by position where the parameter asks for tuples. A
            // callback can know the tuple's shape before we know its element
            // types; `finish_call` checks the argument against the latter.
            if let Some(te) = param_te.filter(|te| {
                mentions_unbound(te, &vars, &HashMap::default())
                    && deep_tuple(te)
                    && matches!(a.kind, ast::ExprKind::Call { .. } | ast::ExprKind::Array(_))
            }) {
                let ns = Some(sig.ns.clone());
                if self.unify_tuples(ctx, te, a, ns, &vars, &mut bindings) {
                    continue;
                }
                let hint = tuple_hint(te, a.span);
                let (e, diags) = self.speculate(|c| c.check_tuple_result(ctx, a, None, hint));
                if !diags.has_errors() && e.ty != Ty::Error {
                    self.with_ns(sig.ns.clone(), |this| {
                        this.unify_te(te, e.ty, &vars, &mut bindings)
                    });
                    continue;
                }
            }
            // An array literal for a tuple known from the arguments before
            // (`apply(f, [1, "a"])`, `f: (...args: A) => R` and `Readonly<A>`).
            if let Some(te) = param_te.filter(|te| {
                matches!(a.kind, ast::ExprKind::Array(_))
                    && mentions_unbound(te, &vars, &HashMap::default())
                    && !mentions_unbound(te, &vars, &bindings)
            }) {
                let mut env = sig.outer.clone();
                env.extend(bindings.iter().map(|(k, &v)| (k.clone(), v)));
                let t = self.with_ns(sig.ns.clone(), |this| {
                    this.with_type_env(&env, |this| this.resolve_type(te))
                });
                let fits = t.is_tuple()
                    && !(self.speculate(|c| c.check_expr_coerce(ctx, a, t)).1).has_errors();
                if fits {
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
                        // (`x?: T` also takes `undefined`.)
                        Some(p) if p.optional && t != Ty::Error => Ty::union([t, Ty::Undefined]),
                        Some(p) if !p.rest => self.maybe_undefined(ctx, p, t, a, None).unwrap_or(t),
                        _ => t,
                    };
                    let converts = self.converts_declared(te, t, &sig.outer, span);
                    self.converting(converts, |c| c.check_expr_coerce(ctx, a, t))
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
                            .filter(|c| !mentions_unbound(c, &vars, &bindings))
                            .map(|c| {
                                // (`K extends keyof T`, `T` known from the
                                // arguments before.)
                                let mut env = sig.outer.clone();
                                env.extend(bindings.iter().map(|(k, &v)| (k.clone(), v)));
                                self.with_ns(sig.ns.clone(), |this| {
                                    this.with_type_env(&env, |this| this.resolve_type(c))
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
                    // (`(keyof T)[]`: keys.)
                    let mut keyof_unbound = false;
                    if let (
                        Some(ast::TypeExpr::Array(e, _) | ast::TypeExpr::ReadonlyArray(e, _)),
                        ast::ExprKind::Array(_),
                    ) = (param_te, &a.kind)
                    {
                        keyof_unbound = matches!(**e, ast::TypeExpr::KeyOf(..));
                    }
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
                    // (A literal for a union that has literals, `((item: T)
                    // => K) | "index"`: of its own type. So is one for a
                    // `K extends keyof T` whose keys are any `string`, a
                    // class's, or that is given before the `T`.)
                    let literal_member = match (param_te, &a.kind) {
                        (Some(ast::TypeExpr::Union(members, _)), ast::ExprKind::Str(_)) => members
                            .iter()
                            .any(|m| matches!(m, ast::TypeExpr::Literal(..))),
                        (Some(ast::TypeExpr::KeyOf(..)), ast::ExprKind::Str(_)) => true,
                        (Some(ast::TypeExpr::Named(id)), ast::ExprKind::Str(_)) => {
                            literal_bound.is_none()
                                && (sig.type_params.iter())
                                    .filter(|p| p.name.name == id.name)
                                    .any(|p| matches!(p.constraint, Some(ast::TypeExpr::KeyOf(..))))
                        }
                        _ => false,
                    };
                    if literal_array || literal_member {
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
                                    .any(|d| d.severity == crate::diagnostics::Severity::Error);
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
            let mut e = self.storable(e);
            let is_function = matches!(param_te, Some(ast::TypeExpr::Func { .. }));
            let generic =
                self.is_generic_function_type(e.ty) || self.generic_function(e.ty).is_some();
            if is_function && generic {
                generic_values.insert(i, e);
                continue;
            }
            if let Some(p) = param_te {
                self.with_ns(sig.ns.clone(), |this| {
                    this.unify_te(p, e.ty, &vars, &mut bindings)
                });
                // A function with fewer parameters than the callback type
                // (`xs.map(show)`): adapted once the types are known.
                if e.ty.signature().is_some() && !matches!(a.kind, ast::ExprKind::Lambda(_)) {
                    let context = self.with_ns(sig.ns.clone(), |this| {
                        this.partial_signature(p, &vars, &bindings, &sig.outer)
                    });
                    if let Some(t) = context.and_then(|c| c.function()) {
                        e = self.as_callback(e, Some(t));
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
        let mut tried: HashMap<usize, (hir::Expr, crate::diagnostics::Diagnostics)> =
            HashMap::default();
        let mut obj_retry: Vec<usize> = Vec::new();
        // (The type parameters the lambdas' results give, below.)
        let bound_before: HashSet<String> = bindings.keys().cloned().collect();
        for (i, a) in args.iter().enumerate() {
            let generic_value = generic_values.remove(&i);
            if i >= rest_tuple_from || generic_value.is_none() && !deferred(self, ctx, a, i) {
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
            if let (ast::ExprKind::Object(_) | ast::ExprKind::Array(_), Some(te)) =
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
            if let (ast::ExprKind::Lambda(lam), Some(context)) = (&a.kind, in_context.clone()) {
                if in_context != plain {
                    let uses = self.any_uses.clone();
                    let (e, diags) = self.speculate(|c| c.check_lambda_in(ctx, lam, Some(context)));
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
                    self.any_uses = uses;
                }
            }
            let unbound = param_te.is_some_and(|t| mentions_unbound(t, &vars, &bindings));
            let e = match (&a.kind, plain) {
                (ast::ExprKind::Lambda(lam), Some(context)) if !unbound => {
                    self.check_lambda_in(ctx, lam, Some(context))
                }
                // Checked for inference only, and again once the type
                // arguments are known.
                (ast::ExprKind::Lambda(lam), context) => {
                    retry.push(i);
                    let trial = if context.is_some() {
                        "lambda trial"
                    } else {
                        "lambda trial without context"
                    };
                    let saved = self.tuple_ret_hint;
                    self.tuple_ret_hint = saved
                        .filter(|h| h.span == span && lam.ret.is_none())
                        .and_then(|h| h.callback(sig.ret?, param_te?, lam));
                    let (e, d) = self.speculate(|c| c.check_lambda_in(ctx, lam, context));
                    self.tuple_ret_hint = saved;
                    count_outcome(trial, &d);
                    if !d.has_errors() {
                        tried.insert(i, (e.clone(), d));
                    }
                    self.note_own_type(a.span, e.ty);
                    e
                }
                // A generic function: instantiated for the known parameter
                // types (an unknown return type does not constrain it).
                (_, expected) => {
                    let t = expected
                        .map(|c| Ty::func_rest(c.params, c.ret.unwrap_or(Ty::Error), c.rest));
                    match generic_value {
                        Some(e) => self.function_of(e.clone(), t).unwrap_or(e),
                        None => self.check_expr(ctx, a, t),
                    }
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
        // (Or one that only array and object literals give, which are made for
        // this call: `Promise.resolve([1])` for a `Promise<(number |
        // string)[]>`. They are checked again, as that type.)
        let made = |c: &Self, k: &String| {
            let vars: HashSet<String> = HashSet::from_iter([k.clone()]);
            let mut of = (args.iter().enumerate()).filter(|(i, _)| {
                let te = c.arg_type_expr(sig.params, i + offset);
                te.is_some_and(|te| mentions_unbound(te, &vars, &HashMap::default()))
            });
            let literal = |a: &ast::Expr| {
                matches!(a.kind, ast::ExprKind::Array(_) | ast::ExprKind::Object(_))
            };
            let of: Vec<usize> = of.by_ref().map(|(i, _)| i).collect();
            (!of.is_empty() && of.iter().all(|&i| literal(&args[i]))).then_some(of)
        };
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
            let made = made(self, k).filter(|_| !fixed.contains_key(k));
            let widen = widen || made.is_some();
            if b == c || c == Ty::Error || c.is_dynamic() || !widen {
                continue;
            }
            let fits = self.can_coerce_to(b, c)
                || made.as_ref().is_some_and(|made| {
                    let mut with = bindings.clone();
                    with.insert(k.clone(), c);
                    made.iter().all(|&i| {
                        let te = self.arg_type_expr(sig.params, i + offset);
                        te.filter(|te| !mentions_unbound(te, &vars, &with))
                            .is_some_and(|te| {
                                let t = self.type_with(sig, &with, te);
                                let check = |c: &mut Self| c.check_expr_coerce(ctx, &args[i], t);
                                !self.speculate(check).1.has_errors()
                            })
                    })
                });
            if fits {
                bindings.insert(k.clone(), c);
                for i in made.into_iter().flatten() {
                    checked[i] = None;
                }
            }
        }
        // `T | R` with `R` what a lambda gives, an empty array or an object
        // with one: `never[]` in TypeScript, which the arrays of `T` absorb.
        // Here `R` is `T` when the lambda gives one, whose array is then made
        // as `T`'s (`items().catch(() => [])`).
        for &i in &retry {
            let (ast::ExprKind::Lambda(lam), Some(ast::TypeExpr::Func { ret: gives, .. })) =
                (&args[i].kind, self.arg_type_expr(sig.params, i + offset))
            else {
                continue;
            };
            let (ast::TypeExpr::Named(r), None) = (&**gives, &lam.ret) else {
                continue;
            };
            let found = bindings.get(&r.name).copied();
            if !vars.contains(&r.name) || found.is_some_and(|t| !self.has_open_array(t)) {
                continue;
            }
            let Some(others) = sig.ret.and_then(|t| joined_with(t, &r.name)) else {
                continue;
            };
            if others.iter().any(|t| mentions_unbound(t, &vars, &bindings)) {
                continue;
            }
            let types: Vec<Ty> = (others.iter())
                .map(|t| self.type_with(sig, &bindings, t))
                .collect();
            let other = Ty::union(types);
            if other == Ty::Error || other.is_dynamic() {
                continue;
            }
            let promise = found.is_some_and(|t| self.promise_elem(t).is_some());
            let other = match lam.is_async || promise {
                true => self.promise_of(other, span),
                false => other,
            };
            let mut with = bindings.clone();
            with.insert(r.name.clone(), other);
            let context = self.arg_type_expr(sig.params, i + offset).and_then(|t| {
                self.with_ns(sig.ns.clone(), |this| {
                    this.partial_signature(t, &vars, &with, &sig.outer)
                })
            });
            let (e, d) = self.speculate(|c| c.check_lambda_in(ctx, lam, context));
            if !d.has_errors() && e.ty != Ty::Error {
                bindings = with;
                tried.insert(i, (e, d));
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
                // (Not for one that the arguments give by its default, when
                // that is no such type: `Array.from(map) as [string,
                // string][]` of other values.)
                for (i, p) in sig.type_params.iter().enumerate() {
                    let given = |c: &mut Self, d| {
                        let known = |p: &&ast::TypeParam| bindings.contains_key(&p.name.name);
                        let known: Vec<_> = sig.type_params[..i].iter().filter(known).collect();
                        let known: Vec<ast::TypeParam> = known.into_iter().cloned().collect();
                        if !mentions(d, &known) {
                            return None;
                        }
                        let mut env = sig.outer.clone();
                        env.extend(bindings.iter().map(|(k, &v)| (k.clone(), v)));
                        Some(c.with_ns(sig.ns.clone(), |c| {
                            c.with_type_env(&env, |c| c.resolve_type(d))
                        }))
                    };
                    let (Some(&v), Some(d)) = (from_ret.get(&p.name.name), &p.default) else {
                        continue;
                    };
                    let given = given(self, d);
                    if given.is_some_and(|g| !g.is_dynamic() && !self.can_coerce_to(g, v)) {
                        from_ret.remove(&p.name.name);
                    }
                }
                for (k, v) in from_ret {
                    // (`JSON.parse(text)` gives `any`: of the type expected
                    // only here.)
                    let own = (sig.type_params.iter())
                        .find(|p| p.name.name == k && self.in_prelude(p.name.span))
                        .and_then(|p| p.default.as_ref());
                    if matches!(own, Some(ast::TypeExpr::Named(id)) if id.name == "any") {
                        self.note_any_use(span, Ty::Any, v);
                    }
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
            let (ast::ExprKind::Ident(_), Some(e)) = (&args[i].kind, checked[i].clone()) else {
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
            checked[i] = Some(self.as_callback(e, want));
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
                .and_then(|t| {
                    let sig = crate::types::signature::Signature::of(t.non_null())?;
                    Some(Context {
                        params: sig.params,
                        rest: sig.rest,
                        ret: Some(sig.ret),
                    })
                });
            // The trial for inference when it had the signature now known,
            // and no error to report: checking again would give the same
            // function (an instance of the lambda each time, and of the
            // lambdas in it, the nested ones as many times as they nest).
            let context = sig_now.as_ref();
            let sig = context.and_then(|c| Some((&c.params, c.ret?)));
            if let (Some((e, warnings)), Some((ps, r))) = (tried.remove(&i), sig) {
                let same =
                    e.ty.signature()
                        .is_some_and(|(eps, er)| eps == *ps && er == r);
                crate::diagnostics::timing::add(
                    if same {
                        "lambda retry: reused"
                    } else {
                        "lambda retry: other signature"
                    },
                    std::time::Duration::ZERO,
                );
                if same {
                    self.diags.extend(warnings);
                    if lam.ret.is_none() && r == Ty::Void {
                        self.contextual_void.insert(lam.span);
                    }
                    checked[i] = Some(e);
                    continue;
                }
            }
            checked[i] = Some(self.check_lambda_in(ctx, lam, sig_now));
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
            .map(|(i, e)| match (e, params.get(i)) {
                (Some(e), Some(&t)) => self.coerce(e, t),
                (Some(e), None) => e,
                // (Left for when the type parameters are known.)
                (None, Some(&t)) => self.check_expr_coerce(ctx, &args[i], t),
                (None, None) => self.check_expr(ctx, &args[i], None),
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
        let Some((mut tys, checked)) = self.infer_call(ctx, &sig, type_args, args, span) else {
            return error_expr(span);
        };
        if let ([o], [arg], true) = (&mut tys[..], args, type_args.is_empty()) {
            *o = self.with_optional(ctx, sig.ret, arg, *o);
        }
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

    /// The declaration of function `template`.
    pub(crate) fn function_generic(&self, template: FuncId) -> Option<&ast::FnDecl> {
        let FuncSource::Function(item) = self.funcs[template.0 as usize].source else {
            return None;
        };
        match &self.module.items[item] {
            ast::Item::Function(decl) => Some(decl),
            _ => None,
        }
    }

    /// The namespace function `f` is declared in.
    pub(crate) fn function_ns(&self, f: FuncId) -> String {
        match self.funcs[f.0 as usize].source {
            FuncSource::Function(item) => self.item_ns(item),
            _ => String::new(),
        }
    }

    /// The type parameters in scope and what they are.
    pub(crate) fn type_params_in_scope(&self) -> Vec<(String, Ty)> {
        let mut out: Vec<(String, Ty)> = Vec::new();
        for env in self.type_env.iter().rev() {
            for (name, ty) in env {
                if !out.iter().any(|p| p.0 == *name) {
                    out.push((name.clone(), *ty));
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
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
        if expected.is_some_and(|t| self.is_generic_function_type(t.non_null())) {
            return self.named_function_value(template, span);
        }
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
                for (p, &t) in decl.params.iter().zip(ps) {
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
                    // (As an `any`: `any`, or what its constraint is.)
                    None if matches!(expected, Some(Ty::Any | Ty::Unknown)) => {
                        if p.constraint.is_none() {
                            tys.push(Ty::Any);
                            continue;
                        }
                        let env: Vec<(String, Ty)> = (decl.type_params.iter())
                            .zip(&tys)
                            .map(|(p, &t)| (p.name.name.clone(), t))
                            .collect();
                        let ns = self.item_ns(item);
                        let t = self.with_ns(ns, |this| this.uninferred(&env, p));
                        tys.push(t);
                    }
                    // (As `typeof f`.)
                    None => match self.typeof_generic_instance(template, span) {
                        Some(f) => {
                            let value = self.function_value(Binding::Func(f), span);
                            self.any_instances.insert(value.ty);
                            return value;
                        }
                        None => return error_expr(span),
                    },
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

    /// Generic class `template` used as a value without type arguments
    /// (`const C = Box`): its instance for its type parameters' constraints
    /// (or `any`).
    pub(crate) fn typeof_class_instance(&mut self, template: usize, span: Span) -> Option<usize> {
        let mut env: Vec<(String, Ty)> = Vec::new();
        for p in &self.class_decl(template).type_params {
            let e = env.clone();
            let t = self.with_ns(self.class_ns(template), |this| {
                this.with_type_env(&e, |this| match (&p.default, &p.constraint) {
                    (Some(t), _) | (None, Some(t)) => this.resolve_type(t),
                    (None, None) => Ty::Any,
                })
            });
            env.push((p.name.name.clone(), t));
        }
        let args = env.into_iter().map(|(_, t)| t).collect();
        self.instantiate_class(template, args, span)
    }

    /// The type arguments of a generic function or method used as a value
    /// where `expected` is: those a function type gives, else as when they
    /// cannot be inferred.
    pub(crate) fn value_type_args(&mut self, sig: &GenericSig, expected: Option<Ty>) -> Vec<Ty> {
        let vars = (sig.type_params.iter())
            .map(|p| p.name.name.clone())
            .collect();
        let mut bindings = HashMap::default();
        let mut env = sig.outer.clone();
        self.with_ns(sig.ns.clone(), |this| {
            if let Some((params, ret)) = expected.and_then(|t| t.non_null().signature()) {
                this.with_type_env(&sig.outer, |this| {
                    let given =
                        (sig.params.iter().map(|p| p.ty.as_ref())).zip(params.iter().copied());
                    for (te, t) in given.chain([(sig.ret, ret)]) {
                        if let Some(te) = te {
                            this.unify_te(te, t, &vars, &mut bindings);
                        }
                    }
                });
            }
            let mut tys = Vec::new();
            for p in sig.type_params {
                let t = match (bindings.get(&p.name.name), &p.default) {
                    (Some(&t), _) => t,
                    (None, Some(d)) => this.with_type_env(&env, |this| this.resolve_type(d)),
                    (None, None) => this.uninferred(&env, p),
                };
                env.push((p.name.name.clone(), t));
                tys.push(t);
            }
            tys
        })
    }

    /// The parameters (type, whether it may be left out) of `sig`, a method of
    /// built-in values with the parameter `this`, for `recv` and as the
    /// function type expected has them (else of the constraints of its type
    /// parameters).
    pub(crate) fn proto_value_signature(
        &mut self,
        sig: &GenericSig,
        recv: Ty,
        expected: Option<Ty>,
    ) -> Option<Vec<(Ty, bool)>> {
        let (this, params) = sig.params.split_first()?;
        let vars = (sig.type_params.iter())
            .map(|p| p.name.name.clone())
            .collect();
        let mut bindings = HashMap::default();
        self.with_ns(sig.ns.clone(), |c| {
            c.unify_te(this.ty.as_ref()?, recv, &vars, &mut bindings);
            if let Some((given, ret)) = expected.and_then(|t| t.non_null().signature()) {
                let given = params
                    .iter()
                    .map(|p| p.ty.as_ref())
                    .zip(given.iter().copied());
                for (te, t) in given.chain([(sig.ret, ret)]) {
                    if let Some(te) = te {
                        c.unify_te(te, t, &vars, &mut bindings);
                    }
                }
            }
            let mut env = Vec::new();
            for p in sig.type_params {
                let t = match (bindings.get(&p.name.name), &p.default) {
                    (Some(&t), _) => t,
                    (None, Some(d)) => c.with_type_env(&env, |c| c.resolve_type(d)),
                    // (As what a call without types infers.)
                    (None, None) if p.constraint.is_none() => Ty::Any,
                    (None, None) => c.uninferred(&env, p),
                };
                env.push((p.name.name.clone(), t));
            }
            c.with_type_env(&env, |c| {
                let mut tys = Vec::new();
                for p in params {
                    tys.push((
                        c.resolve_type(p.ty.as_ref()?),
                        p.optional || p.default.is_some(),
                    ));
                }
                Some(tys)
            })
        })
    }

    /// The parameter types (and return type, if known) of a function type
    /// annotation whose parameters are all bound.
    fn partial_signature(
        &mut self,
        te: &ast::TypeExpr,
        vars: &HashSet<String>,
        bindings: &HashMap<String, Ty>,
        outer: &[(String, Ty)],
    ) -> Option<Context> {
        let (params, ret, rest) = match te {
            ast::TypeExpr::Func {
                params, ret, rest, ..
            } => (params, ret, *rest),
            // (`((item: T) => K) | "index"`: a function is of its only
            // function type.)
            ast::TypeExpr::Union(members, _) => {
                let mut funcs = members.iter().filter_map(|m| match m {
                    ast::TypeExpr::Func {
                        params, ret, rest, ..
                    } => Some((params, ret, *rest)),
                    _ => None,
                });
                let only = funcs.next()?;
                if funcs.next().is_some() {
                    return None;
                }
                only
            }
            // (Of generic functions: for any type arguments.)
            ast::TypeExpr::Object(..) if !mentions_unbound(te, vars, bindings) => {
                let mut env: Vec<(String, Ty)> = outer.to_vec();
                env.extend(bindings.iter().map(|(k, v)| (k.clone(), *v)));
                let ty = self.with_type_env(&env, |this| this.resolve_type(te));
                let context = self.generic_context(ty)?;
                let (params, ret) = context.signature()?;
                return Some(Context {
                    params: params.to_vec(),
                    rest: context.has_rest(),
                    ret: Some(ret),
                });
            }
            _ => return None,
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
        let rest = rest && !self.spread_rest_tuple(params, &mut ps, &env);
        let r = if mentions_unbound(ret, vars, bindings) {
            None
        } else {
            Some(self.with_type_env(&env, |this| this.resolve_type(ret)))
        };
        Some(Context {
            params: ps,
            rest,
            ret: r,
        })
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
                .filter(|m| m.elem().is_some() || crate::types::typeops::tuple_elems(*m).is_some())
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
        // (What may be missing, an `Options<T> | undefined` passed on as an
        // `options?: Options<T>`, tells nothing more about an object type.)
        let object = match te {
            ast::TypeExpr::Generic { name, .. } => {
                !matches!(self.type_get(&name.name), Some(Binding::Alias(_)))
            }
            ast::TypeExpr::Named(_) | ast::TypeExpr::Union(..) => false,
            _ => ty.is_union(),
        };
        let ty = if object && ty.is_nullable() && !ty.is_nullish() {
            ty.non_null()
        } else {
            ty
        };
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
                        crate::types::typeops::tuple_elems(t)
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
            // (`T[] & { note?: string }`: from the array.)
            ast::TypeExpr::Intersection(parts, _) if ty.elem().is_some() => {
                for p in parts {
                    if matches!(
                        p,
                        ast::TypeExpr::Array(..) | ast::TypeExpr::ReadonlyArray(..)
                    ) {
                        self.unify_te(p, ty, vars, bindings);
                    }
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
                                    || self.instance_args_of(&name.name, m).is_some()
                            }
                            // (`T | Pair<K, T>` for one of its instances.)
                            ast::TypeExpr::Generic { name, .. } => {
                                self.instance_args_of(&name.name, m).is_some()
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
                    match &bare[..] {
                        [bare] if !rest.is_empty() => {
                            self.unify_te(bare, Ty::union(rest), vars, bindings);
                        }
                        // (Without a bare one, `readonly T[] | Rows<T>`: an
                        // object goes to the parts it may be of.)
                        [] => {
                            for m in rest {
                                for p in &var_parts {
                                    if matches!(
                                        p,
                                        ast::TypeExpr::Generic { .. } | ast::TypeExpr::Object(..)
                                    ) {
                                        self.unify_te(p, m, vars, bindings);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            ast::TypeExpr::Tuple(elems, _) => {
                // (An array for a tuple: each element its element type, for
                // an argument checked again against the tuple, see
                // `deep_tuple`.)
                if let (Some(el), None) = (ty.elem(), crate::types::typeops::tuple_elems(ty)) {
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
                if let Some(ts) = crate::types::typeops::tuple_elems(ty) {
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
                        crate::types::typeops::tuple_elems(t)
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
                } else if let TyKind::Object(fields, _) = ty.kind() {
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
                            self.unify_te(&args[1], *t, vars, bindings);
                        }
                    }
                }
            }
            ast::TypeExpr::Func {
                params, ret, rest, ..
            } => {
                // (A function with properties, `Signal<T>`: its function.)
                let sig = crate::types::signature::Signature::of(ty).or_else(|| {
                    let m = self.members_of(ty)?;
                    let f = m.fields.iter().find(|f| f.0 == ast::CALL_MEMBER)?;
                    crate::types::signature::Signature::of(f.1)
                });
                if let Some(sig) = sig {
                    let fixed = params.len() - *rest as usize;
                    for (p, &t) in params[..fixed].iter().zip(&sig.params) {
                        self.unify_te(p, t, vars, bindings);
                    }
                    if let (true, Some(p)) = (*rest, params.last()) {
                        if let Some(t) = rest_type(self, &sig, fixed) {
                            self.unify_te(p, t, vars, bindings);
                        }
                    }
                    self.unify_te(ret, sig.ret, vars, bindings);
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
                } else if let Some(Binding::Interface(i)) = self.type_get(&name.name) {
                    for m in ty.members() {
                        self.unify_iface_props(i, args, m, vars, bindings);
                    }
                } else if let Some(Binding::Alias(item)) = self.type_get(&name.name) {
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
                        // (Not the type inside itself again.)
                        let seen = self.unifying_aliases.contains(&(item, ty));
                        if !seen && type_params.len() == args.len() && !type_params.is_empty() {
                            self.unifying_aliases.push((item, ty));
                            let inner_vars: HashSet<String> =
                                type_params.iter().map(|p| p.name.name.clone()).collect();
                            let mut inner = HashMap::default();
                            self.unify_te(body, ty, &inner_vars, &mut inner);
                            self.unifying_aliases.pop();
                            for (p, a) in type_params.iter().zip(args) {
                                if let Some(&t) = inner.get(&p.name.name) {
                                    self.unify_te(a, t, vars, bindings);
                                }
                            }
                        }
                    }
                }
            }
            // (Objects of several types, `{ value: "a" } | { value: "b" }`
            // of an array's: each.)
            ast::TypeExpr::Object(..) if ty.is_union() => {
                for m in ty.members() {
                    self.unify_te(te, m, vars, bindings);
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
                                // `crate::types::prescan`.)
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
                            ast::MemberSig::Method { .. } => {
                                self.unify_method_sig(sig, &m, vars, bindings);
                            }
                            ast::MemberSig::Index(vt) => {
                                self.unify_index_sig(vt, members, &m, vars, bindings);
                            }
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

    /// Unifies index signature `[key: string]: vt` of an interface or object
    /// type of `sigs` with the properties of `m` it covers.
    fn unify_index_sig(
        &mut self,
        vt: &ast::TypeExpr,
        sigs: &[ast::MemberSig],
        m: &crate::types::iface::Members,
        vars: &HashSet<String>,
        bindings: &mut HashMap<String, Ty>,
    ) {
        let declared = |n: &str| {
            sigs.iter().any(|s| match s {
                ast::MemberSig::Property { name, .. } | ast::MemberSig::Method { name, .. } => {
                    name.name == n
                }
                _ => false,
            })
        };
        let others = (m.fields.iter())
            .filter(|f| !declared(&f.0))
            .map(|f| f.1)
            .chain(m.index);
        for t in others.collect::<Vec<_>>() {
            self.unify_te(vt, t, vars, bindings);
        }
    }

    /// Unifies method `sig` of an interface or object type (nothing for its
    /// other members, or a generic method) with the method of its name among
    /// `m`: `at(index: number): T` with a class's `at(i: number): string`.
    fn unify_method_sig(
        &mut self,
        sig: &ast::MemberSig,
        m: &crate::types::iface::Members,
        vars: &HashSet<String>,
        bindings: &mut HashMap<String, Ty>,
    ) {
        let ast::MemberSig::Method {
            name,
            type_params,
            params,
            ret,
        } = sig
        else {
            return;
        };
        if !type_params.is_empty() {
            return;
        }
        let have = m
            .methods
            .iter()
            .find(|x| x.0 == name.name)
            .map(|x| (&x.1[..], x.2))
            .or_else(|| prop_read_type(m, &name.name)?.signature());
        let Some((ps, r)) = have else {
            return;
        };
        for (p, &t) in params.iter().zip(ps) {
            if let Some(pt) = &p.ty {
                self.unify_te(pt, t, vars, bindings);
            }
        }
        self.unify_te(ret, r, vars, bindings);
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
            .or_else(|| function_members(ty).map(std::rc::Rc::new))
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
            for sig in sigs.iter() {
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
                } else if let ast::MemberSig::Index(vt) = sig {
                    this.unify_index_sig(vt, &sigs, &m, &params, &mut inner);
                } else {
                    this.unify_method_sig(sig, &m, &params, &mut inner);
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
    pub(crate) fn instance_args_of(&self, name: &str, ty: Ty) -> Option<Vec<Ty>> {
        let template = match self.type_get(name)? {
            Binding::Class(c) => c,
            Binding::Interface(i) => {
                let info = &self.ifaces[self.iface_index(ty)?];
                if info.template != Some(i) {
                    return None;
                }
                return Some(info.type_args.iter().map(|(_, t)| *t).collect());
            }
            // (An object type that refers to itself, see `recursive_object`.)
            Binding::Alias(item) => {
                let idx = self.iface_index(ty)?;
                let mut keys = self.recursive_aliases.iter();
                let of = keys.find(|((i, _), k)| *i == item && **k == idx)?;
                return Some(of.0 .1.clone());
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
        let name = Ty::instance_name(&decl.name.name, &args);
        let idx = self.classes.len();
        self.classes.push(ClassInfo {
            ty: Ty::new_class(&name),
            name: shown_name(name),
            item: self.classes[template].item,
            parent: None,
            fields: Default::default(),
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
            index: None,
        });
        self.class_instances.insert((template, args), idx);
        let next_depth = self.inst_depth + 1;
        self.class_inst_depth.insert(idx, next_depth);
        self.at_inst_depth(next_depth, |this| {
            this.resolve_class(idx);
            if this.has_captured_fields(idx) {
                this.bind_instance_captures(idx, template);
            } else {
                this.check_class_initializers(idx);
                if this.declared {
                    this.settle_setters(Some(idx));
                    this.settle_defaults(Some(idx));
                }
            }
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
        let vars: HashSet<String> = decl
            .type_params
            .iter()
            .filter(|p| !p.implicit)
            .map(|p| p.name.name.clone())
            .collect();
        let mut bindings = HashMap::default();
        match &decl.ctor {
            Some(ctor) => self.infer_from_ctor(ctx, ctor, args, &vars, &mut bindings),
            // The constructor of its base: what it is an instance of.
            None => self.infer_from_base(ctx, decl, args, &vars, &mut bindings, span),
        }
        // The others from an expected instance of the class (`const m:
        // Map<string, number> = new Map()`), as in TypeScript.
        if let Some(exp) = expected {
            let inst = exp.members().into_iter().find_map(|m| {
                let c = self.class_index(m)?;
                (self.classes[c].template == Some(template))
                    .then(|| self.classes[c].type_args.clone())
            });
            let inst = match inst {
                Some(args) => args,
                None => self.infer_from_members(template, exp, &vars),
            };
            // (Also where the arguments alone give other types, but are of
            // the expected ones: `new Set(["a"])` for a `Set<"a" | "b">`.)
            // (Values of type `any` stay of that, whatever is expected.)
            let mut with = bindings.clone();
            for (name, t) in inst {
                let any = (bindings.get(&name))
                    .is_some_and(|&b| b.is_dynamic() || crate::types::builtin_args::holds_any(b));
                if t != Ty::Error && !t.is_dynamic() && !any {
                    with.insert(name, t);
                } else {
                    with.entry(name).or_insert(t);
                }
            }
            let differs = bindings.iter().any(|(k, t)| with[k] != *t);
            if differs && !self.ctor_takes(ctx, template, args, &vars, &with) {
                for (name, t) in with {
                    bindings.entry(name).or_insert(t);
                }
            } else {
                bindings = with;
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
                    // (`new Map()` is a `Map<any, any>`, as in TypeScript.)
                    let untyped = ["Map", "Set", "WeakMap"]
                        .iter()
                        .any(|n| self.prelude_get(n) == Some(Binding::Class(template)));
                    tys.push(match untyped && p.constraint.is_none() {
                        true => Ty::Any,
                        false => self.uninferred(&env, p),
                    });
                }
            }
        }
        Some(tys)
    }

    /// Whether the constructor of class `template` takes `args` when its type
    /// parameters `vars` are `bindings`.
    fn ctor_takes(
        &mut self,
        ctx: &mut FnCtx,
        template: usize,
        args: &[ast::Expr],
        vars: &HashSet<String>,
        bindings: &HashMap<String, Ty>,
    ) -> bool {
        let Some(ctor) = &self.class_decl(template).ctor else {
            return false;
        };
        let env: Vec<(String, Ty)> = bindings.iter().map(|(k, &t)| (k.clone(), t)).collect();
        let params = ctor_params(ctor, args.len());
        args.len() <= params.len()
            && args.iter().zip(params).all(|(a, te)| {
                let Some(te) = te.filter(|te| !mentions_unbound(te, vars, bindings)) else {
                    return false;
                };
                let t = self.with_ns(self.class_ns(template), |c| {
                    c.with_type_env(&env, |c| c.resolve_type(&te))
                });
                let (_, d) = self.speculate(|c| c.check_expr_coerce(ctx, a, t));
                !d.has_errors()
            })
    }

    /// Whether `t` is the type an empty array gets where nothing says what
    /// is in it, or an object or promise with one.
    fn has_open_array(&self, t: Ty) -> bool {
        if let Some(t) = self.promise_elem(t) {
            return self.has_open_array(t);
        }
        match t.kind() {
            TyKind::Object(fields, _) => fields.iter().any(|f| self.has_open_array(f.1)),
            _ => t.elem().is_some_and(|e| matches!(e, Ty::Any | Ty::Never)),
        }
    }

    /// The type parameters `vars` of class `template` that make its methods
    /// those of `expected`, an interface or object type (`const s:
    /// ReadonlySet<number> = new Set()`).
    fn infer_from_members(
        &mut self,
        template: usize,
        expected: Ty,
        vars: &HashSet<String>,
    ) -> Vec<(String, Ty)> {
        let types: Vec<Ty> = (expected.members().into_iter())
            .filter(|t| t.is_structural())
            .collect();
        let [ty] = types[..] else {
            return Vec::new();
        };
        let Some(m) = self.members_of(ty) else {
            return Vec::new();
        };
        let decl = self.class_decl(template);
        let mut found = HashMap::default();
        self.with_ns(self.class_ns(template), |this| {
            for method in decl.methods.iter().filter(|m| !m.is_static) {
                if let Some(ret) = &method.ret {
                    let sig = ast::MemberSig::Method {
                        name: method.name.clone(),
                        type_params: method.type_params.clone(),
                        params: method.params.clone(),
                        ret: ret.clone(),
                    };
                    this.unify_method_sig(&sig, &m, vars, &mut found);
                }
            }
        });
        found.into_iter().collect()
    }

    /// Infers type parameters `vars` of a class from the arguments of its
    /// constructor.
    fn infer_from_ctor(
        &mut self,
        ctx: &mut FnCtx,
        ctor: &ast::CtorDecl,
        args: &[ast::Expr],
        vars: &HashSet<String>,
        bindings: &mut HashMap<String, Ty>,
    ) {
        let infer_params = ctor_params(ctor, args.len());
        for (a, p_ty) in args.iter().zip(&infer_params) {
            if matches!(a.kind, ast::ExprKind::Lambda(_)) {
                continue;
            }
            if let Some(t) = p_ty {
                if self.unify_tuples(ctx, t, a, None, vars, bindings) {
                    continue;
                }
            }
            // Checked again later with the instance's parameter types.
            let hint = p_ty.as_ref().and_then(|t| tuple_hint(t, a.span));
            let (e, _) = self.speculate(|c| c.check_tuple_result(ctx, a, None, hint));
            if let Some(t) = p_ty {
                self.unify_te(t, e.ty, vars, bindings);
            }
        }
    }

    /// [`Checker::infer_from_ctor`] of class `decl` without a constructor:
    /// from the type arguments of its base class.
    fn infer_from_base(
        &mut self,
        ctx: &mut FnCtx,
        decl: &ast::ClassDecl,
        args: &[ast::Expr],
        vars: &HashSet<String>,
        bindings: &mut HashMap<String, Ty>,
        span: Span,
    ) {
        let Some((base, base_args)) = &decl.extends else {
            return;
        };
        let Some(Binding::Class(base)) = self.module_get(&base.name) else {
            return;
        };
        if base_args.is_empty() {
            return;
        }
        let found = self.infer_class_args(ctx, base, args, None, span);
        for (te, ty) in base_args.iter().zip(found.unwrap_or_default()) {
            self.unify_te(te, ty, vars, bindings);
        }
    }

    /// Infers from `a`, a literal of array literals for a parameter whose
    /// type is an array of tuples (`[["a", 1], ["b", 2]]` for `[K, V][]`):
    /// from the items in each place of the tuples. Whether it is one.
    fn unify_tuples(
        &mut self,
        ctx: &mut FnCtx,
        te: &ast::TypeExpr,
        a: &ast::Expr,
        ns: Option<String>,
        vars: &HashSet<String>,
        bindings: &mut HashMap<String, Ty>,
    ) -> bool {
        let (Some(elems), ast::ExprKind::Array(rows)) = (row_tuple(te), &a.kind) else {
            return false;
        };
        let plain = |items: &[ast::Expr]| {
            (items.iter()).all(|x| !matches!(x.kind, ast::ExprKind::Spread(_)))
        };
        let row = |r: &ast::Expr| match &r.kind {
            ast::ExprKind::Array(items) if items.len() == elems.len() && plain(items) => {
                Some(items.clone())
            }
            _ => None,
        };
        let rows: Option<Vec<Vec<ast::Expr>>> = rows.iter().map(row).collect();
        let Some(mut rows) = rows.filter(|r| !r.is_empty()) else {
            return false;
        };
        for el in elems.iter().rev() {
            let column = rows.iter_mut().filter_map(Vec::pop).collect();
            let column = ast::Expr {
                kind: ast::ExprKind::Array(column),
                span: a.span,
            };
            let (e, _) = self.speculate(|c| c.check_expr(ctx, &column, None));
            let Some(ty) = e.ty.elem() else { continue };
            match &ns {
                Some(ns) => self.with_ns(ns.clone(), |c| c.unify_te(el.ty(), ty, vars, bindings)),
                None => self.unify_te(el.ty(), ty, vars, bindings),
            }
        }
        true
    }

    /// Runs `f` for its result alone: the diagnostics it adds are returned
    /// instead of reported. Other checker state it changes stays (see
    /// [`Checker::probe`] for a check whose effects are all undone).
    pub(crate) fn speculate<R>(
        &mut self,
        f: impl FnOnce(&mut Self) -> R,
    ) -> (R, crate::diagnostics::Diagnostics) {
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
        let name = Ty::instance_name(&base, &args);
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
            let display = Ty::instance_name(&name.name, &args);
            return Some(
                *self
                    .recursive_generic_unions
                    .entry(key)
                    .or_insert_with(|| Ty::reserve_recursive(&display)),
            );
        }
        if self.resolving_generic_aliases.contains(&key) {
            let named = type_params.iter().map(|p| p.name.name.clone());
            let shown = Ty::instance_name(&name.name, &args);
            let env = named.zip(args.iter().copied()).collect();
            if let Some(t) = self.recursive_object(item, &shown, env) {
                return Some(t);
            }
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
        let (t, waits) = self.noting_waits(|this| {
            this.at_inst_depth(this.inst_depth + 1, |this| {
                this.with_ns(decl_ns, |this| {
                    this.with_type_env(&env, |this| this.resolve_type(ty))
                })
            })
        });
        self.resolving_generic_aliases.pop();
        if waits {
            return Some(t);
        }
        if let Some(&idx) = self.recursive_aliases.get(&(item, args.clone())) {
            let t = self.ifaces[idx].ty;
            self.alias_instances.insert((item, args), t);
            self.resolve_interface(idx);
            return Some(t);
        }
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
            // (`` `${A}-${B}` ``: a string, that is one of so many.)
            None if self.is_builtin_type(name, "Record")
                && matches!(tys.as_slice(), [Ty::Str, _])
                && matches!(
                    args[0],
                    ast::TypeExpr::TemplateLiteral { .. } | ast::TypeExpr::Named(_)
                )
                && self.key_names(&args[0]).is_some() =>
            {
                let keys = self.key_names(&args[0]).unwrap_or_default();
                Some(Ty::object(
                    keys.into_iter().map(|k| (k, tys[1])).collect::<Vec<_>>(),
                ))
            }
            None if self.is_builtin_type(name, "Record") => match tys.as_slice() {
                [Ty::Never, _] => Some(Ty::object(Vec::new())),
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
                    if (k.members().iter())
                        .all(|m| *m == Ty::Str || m.is_numeric() || self.is_symbol(*m)) =>
                {
                    Some(Ty::dict(*v))
                }
                [Ty::Error, _] | [_, Ty::Error] => None,
                [_, _] => {
                    self.error(
                        codes::NOT_IMPLEMENTED,
                        "dictionary keys other than `string`, `number` or `symbol` are not implemented yet",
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

/// Whether a type expression mentions one of the type parameters `of`.
pub(crate) fn mentions(te: &ast::TypeExpr, of: &[ast::TypeParam]) -> bool {
    mentions_names(te, of.iter().map(|p| &p.name.name))
}

/// Whether a type expression mentions one of the type parameters `names`.
pub(crate) fn mentions_names<'n>(
    te: &ast::TypeExpr,
    names: impl Iterator<Item = &'n String>,
) -> bool {
    mentions_unbound(te, &names.cloned().collect(), &HashMap::default())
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
            ast::MemberSig::Property { ty, .. } | ast::MemberSig::Index(ty) => {
                mentions_unbound(ty, vars, bindings)
            }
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

/// The other members of the union in `te`, or in its type arguments, that
/// type parameter `name` is a member of (also as `Awaited<name>`).
fn joined_with<'t>(te: &'t ast::TypeExpr, name: &str) -> Option<Vec<&'t ast::TypeExpr>> {
    fn is(te: &ast::TypeExpr, name: &str) -> bool {
        match te {
            ast::TypeExpr::Named(id) => id.name == name,
            ast::TypeExpr::Generic { name: g, args, .. } => {
                g.name.strip_prefix(ast::PRELUDE_REF).unwrap_or(&g.name) == "Awaited"
                    && args.len() == 1
                    && is(&args[0], name)
            }
            _ => false,
        }
    }
    match te {
        ast::TypeExpr::Union(members, _) if members.iter().any(|m| is(m, name)) => {
            Some(members.iter().filter(|m| !is(m, name)).collect())
        }
        ast::TypeExpr::Generic { args, .. } => args.iter().find_map(|a| joined_with(a, name)),
        _ => None,
    }
}

/// The types of the parameters of `ctor` that a call with `n` arguments
/// infers from.
fn ctor_params(ctor: &ast::CtorDecl, n: usize) -> Vec<Option<ast::TypeExpr>> {
    // When the constructor has overloads, prefer inferring from the first
    // overload matching the argument count before falling back to the
    // implementation parameters.
    if !ctor.overloads.is_empty() {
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
                n >= req && (has_rest || n <= fixed)
            })
            .map(|o| o.params.iter().map(|p| p.ty.clone()).collect())
            .unwrap_or_else(|| ctor.params.iter().map(|p| p.param.ty.clone()).collect())
    } else {
        ctor.params.iter().map(|p| p.param.ty.clone()).collect()
    }
}

/// Object literal `a` without its properties (also in the objects in it)
/// that are functions with parameters without a type. `None` when it has
/// none.
fn without_untyped_functions(a: &ast::Expr) -> Option<ast::Expr> {
    let ast::ExprKind::Object(props) = &a.kind else {
        return None;
    };
    let mut changed = false;
    let mut kept = Vec::new();
    for (k, v) in props {
        let untyped = match &v.kind {
            ast::ExprKind::Lambda(l) => {
                k.name.getter_of().is_none() && l.params.iter().any(|p| p.ty.is_none())
            }
            _ => false,
        };
        if untyped {
            changed = true;
            continue;
        }
        let inner = without_untyped_functions(v);
        changed |= inner.is_some();
        kept.push((k.clone(), inner.unwrap_or_else(|| v.clone())));
    }
    changed.then(|| ast::Expr {
        kind: ast::ExprKind::Object(kept),
        ..a.clone()
    })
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

/// The elements of the tuples `te` is an array of (also one of several
/// types).
fn row_tuple(te: &ast::TypeExpr) -> Option<&[ast::TupleElem]> {
    let row = match te {
        ast::TypeExpr::Union(members, _) => return members.iter().find_map(row_tuple),
        ast::TypeExpr::Array(e, _) | ast::TypeExpr::ReadonlyArray(e, _) => &**e,
        ast::TypeExpr::Generic { args, .. } if args.len() == 1 => &args[0],
        _ => return None,
    };
    match row {
        ast::TypeExpr::Tuple(elems, _)
            if !(elems.iter()).any(|e| matches!(e, ast::TupleElem::Rest(_))) =>
        {
            Some(elems)
        }
        _ => None,
    }
}

/// A fixed tuple, possibly under arrays, whose elements are still unknown.
/// Only the expression at `span` gets this context, not e.g. a callback
/// checked while evaluating its receiver.
#[derive(Clone, Copy)]
pub(super) struct TupleHint {
    pub(super) span: Span,
    pub(super) len: usize,
    pub(super) depth: usize,
}

fn tuple_hint(te: &ast::TypeExpr, span: Span) -> Option<TupleHint> {
    use ast::TypeExpr as T;
    let mut hint = match te {
        T::Tuple(elems, _) => {
            return elems
                .iter()
                .all(|e| matches!(e, ast::TupleElem::Required(_)))
                .then_some(TupleHint {
                    span,
                    len: elems.len(),
                    depth: 0,
                });
        }
        T::Union(members, _) => return members.iter().find_map(|t| tuple_hint(t, span)),
        T::Array(e, _) | T::ReadonlyArray(e, _) => tuple_hint(e, span)?,
        T::Generic { args, .. } => args.iter().find_map(|t| tuple_hint(t, span))?,
        _ => return None,
    };
    hint.depth += 1;
    Some(hint)
}

impl TupleHint {
    /// For a call returning `U[]` in a context `[K, V][]`, a callback
    /// returning `U` gives a tuple; one returning `U[]` gives rows of them.
    fn callback(
        mut self,
        result: &ast::TypeExpr,
        param: &ast::TypeExpr,
        lam: &ast::Lambda,
    ) -> Option<Self> {
        use ast::TypeExpr as T;
        fn element(t: &ast::TypeExpr) -> Option<(&str, usize)> {
            match t {
                T::Named(id) => Some((&id.name, 0)),
                T::Array(e, _) | T::ReadonlyArray(e, _) => {
                    let (name, depth) = element(e)?;
                    Some((name, depth + 1))
                }
                T::Generic { args, .. } if args.len() == 1 => {
                    let (name, depth) = element(&args[0])?;
                    Some((name, depth + 1))
                }
                _ => None,
            }
        }
        let T::Func { ret, .. } = param else {
            return None;
        };
        let (name, depth) = element(result)?;
        let of = |t: &ast::TypeExpr| {
            let (var, n) = element(t)?;
            (var == name).then_some(n)
        };
        let nested = match &**ret {
            T::Union(parts, _) => parts.iter().filter_map(of).max()?,
            t => of(t)?,
        };
        self.depth = self.depth.checked_sub(depth)? + nested;
        let body = match &lam.body {
            ast::LambdaBody::Expr(e) => e.as_ref(),
            ast::LambdaBody::Block(b) => match &b.stmts.last()?.kind {
                ast::StmtKind::Return(Some(e)) => e,
                _ => return None,
            },
        };
        self.span = match &body.kind {
            ast::ExprKind::Comma(items) => items.last()?.span,
            _ => body.span,
        };
        Some(self)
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
        // (Also in an inferred union, `Awaited<R> | Awaited<E>`.)
        if a.has_member(Ty::Void) {
            let members = a.members().into_iter();
            *a = Ty::union(members.map(|m| if m == Ty::Void { Ty::Undefined } else { m }));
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
        ast::TypeExpr::Func { .. } | ast::TypeExpr::Tuple(..) => true,
        _ => false,
    }
}

/// The type property `name` of a type with members `m` is read as: a
/// field, or the result of its getter (a getter method, see
/// `crate::types::prescan`, or an object literal's `get name() { ... }`).
fn prop_read_type(m: &crate::types::iface::Members, name: &str) -> Option<Ty> {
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

/// Counts how a trial check of a lambda went (`NSHS_TIMINGS`).
fn count_outcome(what: &'static str, d: &crate::diagnostics::Diagnostics) {
    if !crate::diagnostics::timing::enabled() {
        return;
    }
    let errors = d
        .iter()
        .any(|x| x.severity == crate::diagnostics::Severity::Error);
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
    crate::diagnostics::timing::add(name, std::time::Duration::ZERO);
    if let Some(first) = d.iter().next() {
        let key: &'static str =
            Box::leak(format!("{what}: first diagnostic {}", first.code).into_boxed_str());
        crate::diagnostics::timing::add(key, std::time::Duration::ZERO);
    }
}

/// The type of a rest parameter that takes the parameters of `sig` from the
/// one at `from` on: a tuple, or the array of its own rest parameter. `None`
/// for some of both, which no type here is.
fn rest_type(c: &Checker<'_>, sig: &crate::types::signature::Signature, from: usize) -> Option<Ty> {
    let tail = sig.params.get(from..).unwrap_or(&[]);
    match (sig.rest, tail) {
        (true, [all]) => Some(*all),
        (true, [_, ..]) => None,
        _ => Some(c.arguments_type(&sig.params, from)),
    }
}
