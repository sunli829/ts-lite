//! Functions: parameters, bodies, and the generic ones.

use oxc_ast::ast as o;
use tsl_diagnostics::{codes, Span};

use super::{names::access, IntoOxcSpan, Lowerer};
use crate::ast::*;

/// Whether the rest parameter `name` is used in `body` only as `for (... of
/// name)` (at least once) and `name.length`, at the top function level (not
/// in a nested function), and is never assigned or shadowed (see
/// [`FnDecl::rest_unrollable`]).
pub(super) fn rest_unrollable(name: &str, body: &o::FunctionBody<'_>) -> bool {
    use oxc_ast_visit::Visit;
    struct Uses<'n> {
        name: &'n str,
        refs: usize,
        ok: usize,
        loops: usize,
        bad: bool,
        depth: usize,
    }
    impl<'a> Visit<'a> for Uses<'_> {
        fn visit_identifier_reference(&mut self, it: &o::IdentifierReference<'a>) {
            if it.name == self.name {
                self.refs += 1;
                if self.depth > 0 {
                    self.bad = true;
                }
            }
        }
        fn visit_binding_identifier(&mut self, it: &o::BindingIdentifier<'a>) {
            if it.name == self.name {
                self.bad = true;
            }
        }
        fn visit_simple_assignment_target(&mut self, it: &o::SimpleAssignmentTarget<'a>) {
            if let o::SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = it {
                if id.name == self.name {
                    self.bad = true;
                }
            }
            oxc_ast_visit::walk::walk_simple_assignment_target(self, it);
        }
        fn visit_for_of_statement(&mut self, it: &o::ForOfStatement<'a>) {
            if let o::Expression::Identifier(id) = &it.right {
                if id.name == self.name {
                    if it.r#await {
                        self.bad = true;
                    }
                    self.ok += 1;
                    self.loops += 1;
                }
            }
            oxc_ast_visit::walk::walk_for_of_statement(self, it);
        }
        fn visit_static_member_expression(&mut self, it: &o::StaticMemberExpression<'a>) {
            if let o::Expression::Identifier(id) = &it.object {
                if id.name == self.name && it.property.name == "length" {
                    self.ok += 1;
                }
            }
            oxc_ast_visit::walk::walk_static_member_expression(self, it);
        }
        // Nested functions and arrow functions (the top body is walked
        // directly).
        fn visit_function_body(&mut self, it: &o::FunctionBody<'a>) {
            self.depth += 1;
            oxc_ast_visit::walk::walk_function_body(self, it);
            self.depth -= 1;
        }
        fn visit_class(&mut self, it: &o::Class<'a>) {
            self.depth += 1;
            oxc_ast_visit::walk::walk_class(self, it);
            self.depth -= 1;
        }
    }
    let mut u = Uses {
        name,
        refs: 0,
        ok: 0,
        loops: 0,
        bad: false,
        depth: 0,
    };
    oxc_ast_visit::walk::walk_function_body(&mut u, body);
    !u.bad && u.loops > 0 && u.refs == u.ok
}

impl Lowerer {
    pub(super) fn function(&mut self, f: &o::Function<'_>, exported: bool) -> Option<FnDecl> {
        self.function_named(f, exported, None)
    }

    pub(super) fn function_named(
        &mut self,
        f: &o::Function<'_>,
        exported: bool,
        override_name: Option<Ident>,
    ) -> Option<FnDecl> {
        let type_params = self.type_params(f.type_parameters.as_deref())?;
        let name = match (&f.id, override_name) {
            (Some(id), _) => self.ident(id.name.as_str(), id.span),
            (None, Some(name)) => name,
            (None, None) => {
                self.not_implemented("anonymous function declarations", f.span);
                return None;
            }
        };
        let Some(body) = &f.body else {
            // An overload signature: kept for the implementation that
            // follows (or, if ambient, for `flush_ambient_fns`).
            let ambient = self.is_ambient(f.declare);
            if (f.r#async || f.generator) && !ambient {
                self.not_implemented("`async` or generator overload signatures", f.span);
                return None;
            }
            let mut params = self.params(&f.params)?;
            if let Some(this) = self.this_param(f)? {
                params.insert(0, this);
            }
            if let Some(p) = params.iter().find(|p| p.default.is_some()) {
                self.not_implemented(
                    "default parameters in overload signatures",
                    p.span.into_oxc(),
                );
                return None;
            }
            let Some(ret) = &f.return_type else {
                self.unsupported(
                    codes::IMPLICIT_ANY,
                    "an overload signature needs a return type",
                    "write the return type, e.g. `: void`",
                    f.span,
                );
                return None;
            };
            let ret = self.type_expr(&ret.type_annotation)?;
            let sig = OverloadSig {
                type_params,
                params,
                ret,
                span: self.span(f.span),
            };
            if ambient {
                self.ambient_fns.push((name, exported, sig));
            } else {
                self.overloads.push((name.name, sig));
            }
            return None;
        };
        let overloads: Vec<OverloadSig> = {
            let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.overloads)
                .into_iter()
                .partition(|(n, _)| *n == name.name);
            self.overloads = rest;
            mine.into_iter().map(|(_, s)| s).collect()
        };
        if !overloads.is_empty() && f.generator {
            self.not_implemented("overloads of generator functions", f.span);
            return None;
        }
        let mut params = self.params(&f.params)?;
        let this = self.this_param(f)?;
        let has_this = this.is_some();
        if let Some(this) = this {
            params.insert(0, this);
        }
        let ret = f
            .return_type
            .as_ref()
            .and_then(|t| self.type_expr(&t.type_annotation));
        let ret = self.resumable_ret(ret, f.generator, f.r#async, f.span)?;
        let rest_unrollable = !f.generator
            && !f.r#async
            && params.last().is_some_and(|p| {
                p.rest && p.pattern.is_none() && rest_unrollable(&p.name.name, body)
            });
        let body = self.body_with_this(body, has_this);
        Some(FnDecl {
            name,
            type_params,
            params,
            ret,
            overloads,
            body,
            exported,
            generator: f.generator,
            is_async: f.r#async,
            rest_unrollable,
            native: None,
            proto: None,
            span: self.span(f.span),
        })
    }

    /// The return type of a generator (`Generator<T, TReturn, TNext>`, also
    /// written `Iterable<T>`, `Iterator<T>` or `IterableIterator<T>`), async
    /// generator (`AsyncGenerator<T, TReturn, TNext>`, etc.), or async
    /// function (`Promise<T>`).
    pub(super) fn resumable_ret(
        &mut self,
        ret: Option<TypeExpr>,
        generator: bool,
        is_async: bool,
        span: oxc_span::Span,
    ) -> Option<Option<TypeExpr>> {
        let mut ret = ret;
        if generator && is_async {
            ret = match ret {
                Some(TypeExpr::Generic { name, args, span })
                    if matches!(
                        name.name.as_str(),
                        "AsyncGenerator"
                            | "AsyncIterable"
                            | "AsyncIterator"
                            | "AsyncIterableIterator"
                    ) && !args.is_empty()
                        && args.len() <= 3 =>
                {
                    Some(TypeExpr::Generic {
                        name: Ident::prelude("AsyncGenerator", name.span),
                        args,
                        span,
                    })
                }
                _ => {
                    self.unsupported(
                        codes::IMPLICIT_ANY,
                        "an `async` generator function needs a return type annotation",
                        "write the type of the values it yields, e.g. `: AsyncGenerator<number>`",
                        span,
                    );
                    return None;
                }
            };
            return Some(ret);
        }
        if generator {
            // `Generator<T>`, `Iterable<T>`, `Iterator<T>` or
            // `IterableIterator<T>`: all are `Generator<T, ...>`.
            ret = match ret {
                Some(TypeExpr::Generic { name, args, span })
                    if matches!(
                        name.name.as_str(),
                        "Generator" | "Iterable" | "Iterator" | "IterableIterator"
                    ) && !args.is_empty()
                        && args.len() <= 3 =>
                {
                    Some(TypeExpr::Generic {
                        name: Ident::prelude("Generator", name.span),
                        args,
                        span,
                    })
                }
                _ => {
                    self.unsupported(
                        codes::IMPLICIT_ANY,
                        "a generator function needs a return type annotation",
                        "write the type of the values it yields, e.g. `: Generator<number>`",
                        span,
                    );
                    return None;
                }
            };
            return Some(ret);
        }
        // Without a return type, an async function's result type is
        // inferred (`Promise<T>`, see the checker).
        if is_async
            && ret.is_some()
            && !matches!(&ret, Some(TypeExpr::Generic { name, args, .. })
                if name.name == "Promise" && args.len() == 1)
        {
            self.unsupported(
                codes::IMPLICIT_ANY,
                "an `async` function needs a return type annotation",
                "write the type of its result, e.g. `: Promise<number>` or `: Promise<void>`",
                span,
            );
            return None;
        }
        Some(ret)
    }

    pub(super) fn params(&mut self, params: &o::FormalParameters<'_>) -> Option<Vec<Param>> {
        let with_props = self.params_with_properties(params, false)?;
        Some(with_props.into_iter().map(|p| p.param).collect())
    }

    /// Parameters, optionally allowing parameter properties
    /// (`public x: number` in constructors).
    pub(super) fn params_with_properties(
        &mut self,
        params: &o::FormalParameters<'_>,
        allow_properties: bool,
    ) -> Option<Vec<CtorParam>> {
        let mut out = Vec::new();
        for p in &params.items {
            if !p.decorators.is_empty() {
                self.unsupported(
                    codes::DECORATOR,
                    "decorators are not supported",
                    "call a wrapper function explicitly instead",
                    p.span,
                );
                return None;
            }
            let default = match &p.initializer {
                Some(e) => Some(self.expr(e)?),
                None => None,
            };
            let property = if p.accessibility.is_some() || p.readonly {
                if !allow_properties {
                    self.not_implemented("parameter properties outside constructors", p.span);
                    return None;
                }
                Some((access(p.accessibility), p.readonly))
            } else {
                None
            };
            let (name, pattern) = match &p.pattern {
                o::BindingPattern::BindingIdentifier(id) => {
                    if id.name.as_str() == "arguments" {
                        self.arguments(id.span);
                    }
                    (self.ident(id.name.as_str(), id.span), None)
                }
                other => {
                    if property.is_some() {
                        self.not_implemented("destructuring parameter properties", p.span);
                        return None;
                    }
                    let pattern = self.binding_pattern(other)?;
                    (
                        self.ident(&format!("#param{}", out.len()), p.span),
                        Some(pattern),
                    )
                }
            };
            let ty = p
                .type_annotation
                .as_ref()
                .and_then(|t| self.type_expr(&t.type_annotation));
            out.push(CtorParam {
                param: Param {
                    name,
                    ty,
                    optional: p.optional,
                    default,
                    rest: false,
                    pattern,
                    span: self.span(p.span),
                },
                property,
            });
        }
        if let Some(rest) = &params.rest {
            let (name, pattern) = match &rest.rest.argument {
                o::BindingPattern::BindingIdentifier(id) => {
                    if id.name.as_str() == "arguments" {
                        self.arguments(id.span);
                    }
                    (self.ident(id.name.as_str(), id.span), None)
                }
                other => {
                    let pattern = self.binding_pattern(other)?;
                    (
                        self.ident(&format!("#rest{}", out.len()), rest.span),
                        Some(pattern),
                    )
                }
            };
            let ty = rest
                .type_annotation
                .as_ref()
                .and_then(|t| self.type_expr(&t.type_annotation));
            out.push(CtorParam {
                param: Param {
                    name,
                    ty,
                    optional: false,
                    default: None,
                    rest: true,
                    pattern,
                    span: self.span(rest.span),
                },
                property: None,
            });
        }
        Some(out)
    }

    /// Type parameters of a declaration (an empty list for none).
    pub(super) fn type_params(
        &mut self,
        decl: Option<&o::TSTypeParameterDeclaration<'_>>,
    ) -> Option<Vec<TypeParam>> {
        let Some(decl) = decl else {
            return Some(Vec::new());
        };
        let mut out = Vec::new();
        for p in &decl.params {
            // `in`, `out`, `in out` variance annotations and `const` type
            // parameters are accepted (generics are monomorphized).
            let constraint = match &p.constraint {
                Some(c) => Some(self.type_expr(c)?),
                None => None,
            };
            let default = match &p.default {
                Some(d) => Some(self.type_expr(d)?),
                None => None,
            };
            out.push(TypeParam {
                name: self.ident(p.name.name.as_str(), p.name.span),
                constraint,
                default,
            });
        }
        Some(out)
    }

    pub(super) fn type_args(
        &mut self,
        args: Option<&o::TSTypeParameterInstantiation<'_>>,
    ) -> Option<Vec<TypeExpr>> {
        let Some(args) = args else {
            return Some(Vec::new());
        };
        let mut out = Vec::new();
        for a in &args.params {
            out.push(self.type_expr(a)?);
        }
        Some(out)
    }

    /// `const name = <T>(...) => ...` or `const name = function<T>(...) { ...
    /// }`.
    pub(super) fn has_generic_fn_binding(&self, d: &o::VariableDeclaration<'_>) -> bool {
        if self.ambient_generic_fn_type(d).is_some() {
            return true;
        }
        let [decl] = d.declarations.as_slice() else {
            return false;
        };
        if d.kind != o::VariableDeclarationKind::Const || decl.type_annotation.is_some() {
            return false;
        }
        if !matches!(decl.id, o::BindingPattern::BindingIdentifier(_)) {
            return false;
        }
        match decl.init.as_ref().map(|e| e.without_parentheses()) {
            Some(o::Expression::ArrowFunctionExpression(a)) => a.type_parameters.is_some(),
            Some(o::Expression::FunctionExpression(f)) => {
                f.type_parameters.is_some() && f.this_param.is_none()
            }
            _ => false,
        }
    }

    pub(super) fn lower_generic_fn_binding(
        &mut self,
        d: &o::VariableDeclaration<'_>,
        exported: bool,
    ) -> Option<FnDecl> {
        if let Some((id, f)) = self.ambient_generic_fn_type(d) {
            let name = self.ident(id.name.as_str(), id.span);
            let type_params = self.type_params(f.type_parameters.as_deref())?;
            let params = self.params(&f.params)?;
            let ret = self.type_expr(&f.return_type.type_annotation)?;
            let sig = OverloadSig {
                type_params,
                params,
                ret,
                span: self.span(f.span),
            };
            self.ambient_fns.push((name, exported, sig));
            return None;
        }
        let [decl] = d.declarations.as_slice() else {
            return None;
        };
        let o::BindingPattern::BindingIdentifier(id) = &decl.id else {
            return None;
        };
        let name = self.ident(id.name.as_str(), id.span);
        match decl.init.as_ref()?.without_parentheses() {
            o::Expression::ArrowFunctionExpression(a) => {
                self.lower_generic_arrow(name, a, exported)
            }
            o::Expression::FunctionExpression(f) => self.lower_generic_fn_expr(name, f, exported),
            _ => None,
        }
    }

    pub(super) fn lower_generic_arrow(
        &mut self,
        name: Ident,
        a: &o::ArrowFunctionExpression<'_>,
        exported: bool,
    ) -> Option<FnDecl> {
        let type_params = self.type_params(a.type_parameters.as_deref())?;
        let params = self.params(&a.params)?;
        let ret = match &a.return_type {
            Some(t) => Some(self.type_expr(&t.type_annotation)?),
            None => None,
        };
        let ret = self.resumable_ret(ret, false, a.r#async, a.span)?;
        let body = match &a.body {
            o::ArrowFunctionBody::FunctionBody(b) => self.function_body(b),
            other => {
                let expr = self.expr(other.to_expression())?;
                let es = expr.span;
                Block {
                    stmts: vec![Stmt {
                        kind: StmtKind::Return(Some(expr)),
                        span: es,
                    }]
                    .into(),
                    span: es,
                }
            }
        };
        Some(FnDecl {
            name,
            type_params,
            params,
            ret,
            overloads: Vec::new(),
            body,
            exported,
            generator: false,
            is_async: a.r#async,
            rest_unrollable: false,
            native: None,
            proto: None,
            span: self.span(a.span),
        })
    }

    pub(super) fn lower_generic_fn_expr(
        &mut self,
        name: Ident,
        f: &o::Function<'_>,
        exported: bool,
    ) -> Option<FnDecl> {
        let type_params = self.type_params(f.type_parameters.as_deref())?;
        let params = self.params(&f.params)?;
        let ret = match &f.return_type {
            Some(t) => Some(self.type_expr(&t.type_annotation)?),
            None => None,
        };
        let ret = self.resumable_ret(ret, f.generator, f.r#async, f.span)?;
        let Some(body) = &f.body else {
            self.not_implemented("function expressions without a body", f.span);
            return None;
        };
        Some(FnDecl {
            name,
            type_params,
            params,
            ret,
            overloads: Vec::new(),
            body: self.function_body(body),
            exported,
            generator: f.generator,
            is_async: f.r#async,
            rest_unrollable: false,
            native: None,
            proto: None,
            span: self.span(f.span),
        })
    }

    /// Hoists a local generic function / generic arrow function into
    /// `self.hoisted` and returns a `LocalGenericFn` statement binding it.
    pub(super) fn local_generic_fn(&mut self, mut decl: FnDecl) -> StmtKind {
        self.local_count += 1;
        let name = decl.name.clone();
        let qualified = if self.ns.is_empty() {
            format!("#gfn#{}#{}", self.local_count, name.name)
        } else {
            format!("{}.#gfn#{}#{}", self.ns, self.local_count, name.name)
        };
        decl.name.name = qualified.clone();
        decl.exported = false;
        self.hoisted.push(Item::Function(decl));
        StmtKind::LocalGenericFn { name, qualified }
    }

    /// The body of a function with its own `this` (not an arrow function).
    pub(super) fn function_body(&mut self, body: &o::FunctionBody<'_>) -> Block {
        self.body_with_this(body, false)
    }

    /// The body of an arrow function (the `this` of the enclosing code).
    fn arrow_body(&mut self, body: &o::FunctionBody<'_>) -> Block {
        self.body_with_this(body, self.this_param)
    }

    pub(super) fn body_with_this(&mut self, body: &o::FunctionBody<'_>, this_param: bool) -> Block {
        let mut stmts = Vec::new();
        let saved = self.local_ns.take();
        let saved_this = std::mem::replace(&mut self.this_param, this_param);
        for s in &body.statements {
            self.stmt_into(s, &mut stmts);
        }
        self.this_param = saved_this;
        self.local_ns = saved;
        Block {
            stmts: stmts.into(),
            span: self.span(body.span),
        }
    }

    /// Lowers an arrow function.
    pub(super) fn lower_arrow(
        &mut self,
        a: &o::ArrowFunctionExpression<'_>,
        span: Span,
    ) -> Option<ExprKind> {
        if a.type_parameters.is_some() {
            self.not_implemented("generic arrow functions", a.span);
            return None;
        }
        let ret = match &a.return_type {
            Some(t) => Some(self.type_expr(&t.type_annotation)?),
            None => None,
        };
        if a.r#async {
            self.resumable_ret(ret.clone(), false, true, a.span)?;
        }
        let params = self.params(&a.params)?;
        let body = match &a.body {
            o::ArrowFunctionBody::FunctionBody(b) => LambdaBody::Block(self.arrow_body(b)),
            other => LambdaBody::Expr(Box::new(self.expr(other.to_expression())?)),
        };
        Some(ExprKind::Lambda(Box::new(Lambda {
            name: None,
            params,
            ret,
            body,
            is_arrow: true,
            is_async: a.r#async,
            is_generator: false,
            span,
        })))
    }

    /// Lowers a function expression.
    pub(super) fn lower_function_expr(
        &mut self,
        f: &o::Function<'_>,
        span: Span,
    ) -> Option<ExprKind> {
        if f.type_parameters.is_some() {
            self.not_implemented("generic function expressions", f.span);
            return None;
        }
        let params = self.params(&f.params)?;
        let mut ret = match &f.return_type {
            Some(t) => Some(self.type_expr(&t.type_annotation)?),
            None => None,
        };
        let Some(body) = &f.body else {
            self.not_implemented("function expressions without a body", f.span);
            return None;
        };
        if (f.r#async || f.generator) && ret.is_some() {
            ret = self.resumable_ret(ret, f.generator, f.r#async, f.span)?;
        }
        Some(ExprKind::Lambda(Box::new(Lambda {
            name: f
                .id
                .as_ref()
                .map(|id| self.ident(id.name.as_str(), id.span)),
            params,
            ret,
            body: LambdaBody::Block(self.function_body(body)),
            is_arrow: false,
            is_async: f.r#async,
            is_generator: f.generator,
            span,
        })))
    }

    pub(super) fn arguments(&mut self, s: oxc_span::Span) {
        self.unsupported(
            codes::ARGUMENTS,
            "`arguments` is not supported",
            "use a rest parameter such as `...args: number[]`",
            s,
        );
    }
}
