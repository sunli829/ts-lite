//! Closures: arrow functions, function expressions, nested function
//! declarations, function values and captured variables.
//!
//! A closure captures each outer variable it uses. Variables that are
//! assigned anywhere and referenced from a nested function are *boxed*
//! (stored in a heap box that the closures share); all others are copied
//! into the closure when it is created. Which names are boxed is decided
//! by a conservative syntactic analysis of the function body.

use std::collections::{HashMap, HashSet};

use tsl_diagnostics::{codes, Diagnostic, Span};
use tsl_hir::{self as hir, ExprKind, FuncId, LocalId, Place, Ty};
use tsl_syntax::ast;

use crate::{Binding, CheckState, Checker, FnCtx, FuncInfo, FuncSource, RetMode};

#[derive(Debug, Clone, Copy)]
pub(crate) enum CaptureSource {
    /// A local of the enclosing function.
    Local(LocalId),
    /// A capture of the enclosing closure.
    Capture(u32),
}

#[derive(Debug, Clone)]
pub(crate) struct CaptureInfo {
    pub name: String,
    pub source: CaptureSource,
    pub ty: Ty,
    pub boxed: bool,
    pub mutable: bool,
}

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

fn error_expr(span: Span) -> hir::Expr {
    mk(ExprKind::Const(hir::Const::Bool(false)), Ty::Error, span)
}

/// Names that must be boxed in a function: assigned somewhere and
/// referenced from a nested function.
///
/// Parameters are covered as well: they are boxed when their name is
/// assigned in the body and referenced from a nested function.
pub(crate) fn boxed_names(_params: &[ast::Param], body: &[ast::Stmt]) -> HashSet<String> {
    let mut w = Walker::default();
    w.stmts(body);
    w.nested.intersection(&w.assigned).cloned().collect()
}

pub(crate) fn boxed_names_expr(e: &ast::Expr) -> HashSet<String> {
    let mut w = Walker::default();
    w.expr(e);
    w.nested.intersection(&w.assigned).cloned().collect()
}

#[derive(Default)]
struct Walker {
    depth: usize,
    nested: HashSet<String>,
    assigned: HashSet<String>,
}

impl Walker {
    fn stmts(&mut self, stmts: &[ast::Stmt]) {
        for s in stmts {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: &ast::Stmt) {
        use ast::StmtKind as S;
        match &s.kind {
            S::Let { init, .. } => {
                if let Some(e) = init {
                    self.expr(e);
                }
            }
            S::Expr(e) => self.expr(e),
            S::Return(e) => {
                if let Some(e) = e {
                    self.expr(e);
                }
            }
            S::If { cond, then, else_ } => {
                self.expr(cond);
                self.stmt(then);
                if let Some(e) = else_ {
                    self.stmt(e);
                }
            }
            S::While { cond, body } | S::DoWhile { body, cond } => {
                self.expr(cond);
                self.stmt(body);
            }
            S::For {
                init,
                cond,
                update,
                body,
            } => {
                if let Some(i) = init {
                    self.stmt(i);
                }
                if let Some(c) = cond {
                    self.expr(c);
                }
                if let Some(u) = update {
                    self.expr(u);
                }
                self.stmt(body);
            }
            S::Block(b) => self.stmts(&b.stmts),
            S::Labeled { body, .. } => self.stmt(body),
            S::ForOf { iterable, body, .. } => {
                self.expr(iterable);
                self.stmt(body);
            }
            S::ForIn { object, body, .. } => {
                self.expr(object);
                self.stmt(body);
            }
            S::LetPattern { init, pattern, .. } => {
                self.expr(init);
                self.pattern(pattern, false);
            }
            S::Switch { disc, cases } => {
                self.expr(disc);
                for c in cases {
                    if let Some(t) = &c.test {
                        self.expr(t);
                    }
                    self.stmts(&c.body);
                }
            }
            S::Function(f) => {
                self.depth += 1;
                self.stmts(&f.body.stmts);
                self.depth -= 1;
            }
            S::Throw(e) => self.expr(e),
            S::Try {
                body,
                catch,
                finally,
            } => {
                self.stmts(&body.stmts);
                if let Some(c) = catch {
                    self.stmts(&c.body.stmts);
                }
                if let Some(b) = finally {
                    self.stmts(&b.stmts);
                }
            }
            S::Break(_) | S::Continue(_) | S::Empty | S::LocalClass { .. } => {}
        }
    }

    /// The defaults of a pattern, and (in assignments) its targets.
    fn pattern(&mut self, p: &ast::Pattern, assigns: bool) {
        match p {
            ast::Pattern::Target(t) => {
                if assigns {
                    self.target(t);
                    self.expr(t);
                }
            }
            ast::Pattern::Array { elems, rest, .. } => {
                for el in elems.iter().flatten() {
                    if let Some(d) = &el.default {
                        self.expr(d);
                    }
                    self.pattern(&el.pattern, assigns);
                }
                if let Some(r) = rest {
                    self.pattern(r, assigns);
                }
            }
            ast::Pattern::Object { props, rest, .. } => {
                for (_, el) in props {
                    if let Some(d) = &el.default {
                        self.expr(d);
                    }
                    self.pattern(&el.pattern, assigns);
                }
                if let Some(r) = rest {
                    self.pattern(r, assigns);
                }
            }
        }
    }

    fn target(&mut self, t: &ast::Expr) {
        if let ast::ExprKind::Ident(id) = &t.kind {
            self.assigned.insert(id.name.clone());
            if self.depth > 0 {
                self.nested.insert(id.name.clone());
            }
        } else {
            self.expr(t);
        }
    }

    fn expr(&mut self, e: &ast::Expr) {
        use ast::ExprKind as E;
        match &e.kind {
            E::Ident(id) => {
                if self.depth > 0 {
                    self.nested.insert(id.name.clone());
                }
            }
            E::Assign { target, value, .. } => {
                self.target(target);
                self.expr(value);
            }
            E::Update { target, .. } => self.target(target),
            E::Lambda(l) => {
                self.depth += 1;
                match &l.body {
                    ast::LambdaBody::Expr(x) => self.expr(x),
                    ast::LambdaBody::Block(b) => self.stmts(&b.stmts),
                }
                self.depth -= 1;
            }
            E::Template { exprs, .. } => exprs.iter().for_each(|x| self.expr(x)),
            E::Unary { expr, .. } => self.expr(expr),
            E::Binary { lhs, rhs, .. } | E::Logical { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            E::Call { callee, args, .. } => {
                self.expr(callee);
                args.iter().for_each(|x| self.expr(x));
            }
            E::Cond { cond, then, else_ } => {
                self.expr(cond);
                self.expr(then);
                self.expr(else_);
            }
            E::Member { object, .. } => self.expr(object),
            E::Index { object, index, .. } => {
                self.expr(object);
                self.expr(index);
            }
            E::Array(items) => items.iter().for_each(|x| self.expr(x)),
            E::Object(props) => props.iter().for_each(|(_, x)| self.expr(x)),
            E::New { args, .. } => args.iter().for_each(|x| self.expr(x)),
            E::InstanceOf { expr, .. } => self.expr(expr),
            E::NonNull(x)
            | E::Chain(x)
            | E::As { expr: x, .. }
            | E::Satisfies { expr: x, .. }
            | E::Instantiation { expr: x, .. }
            | E::Spread(x) => self.expr(x),
            E::Comma(items) => items.iter().for_each(|x| self.expr(x)),
            E::Await(x) => self.expr(x),
            E::BigInt(_) => {}
            E::Yield { arg, .. } => {
                if let Some(a) = arg {
                    self.expr(a);
                }
            }
            E::AssignPattern { pattern, value } => {
                self.expr(value);
                self.pattern(pattern, true);
            }
            E::Number { .. } | E::Bool(_) | E::Str(_) | E::This | E::Super | E::Null => {}
        }
    }
}

impl Checker<'_> {
    /// Resolves a name, capturing it from enclosing functions when the
    /// current function is a closure.
    pub(crate) fn resolve_name(&mut self, ctx: &mut FnCtx, name: &str) -> Option<Binding> {
        for scope in ctx.scopes.iter().rev() {
            if let Some(b) = scope.get(name) {
                return Some(*b);
            }
        }
        if let Some((n, _)) = &ctx.self_name {
            if n == name {
                return Some(Binding::SelfFn);
            }
        }
        if ctx.is_lambda {
            if let Some(i) = self.capture(ctx, name) {
                return Some(Binding::Captured(i));
            }
        }
        self.module_get(name)
    }

    /// Captures `name` from the enclosing functions, if it is a local there.
    pub(crate) fn capture(&mut self, ctx: &mut FnCtx, name: &str) -> Option<u32> {
        if let Some(i) = ctx.captures.iter().position(|c| c.name == name) {
            return Some(i as u32);
        }
        if !ctx.is_lambda || (name == "this" && !ctx.lexical_this) {
            return None;
        }
        let level = self.outer.len().checked_sub(1)?;
        let (source, ty, boxed, mutable) = self.capture_from(level, name)?;
        ctx.captures.push(CaptureInfo {
            name: name.to_string(),
            source,
            ty,
            boxed,
            mutable,
        });
        Some(ctx.captures.len() as u32 - 1)
    }

    fn capture_from(
        &mut self,
        level: usize,
        name: &str,
    ) -> Option<(CaptureSource, Ty, bool, bool)> {
        let c = &self.outer[level];
        if name == "this" {
            if !c.is_lambda {
                let class = c.this_class?;
                return Some((
                    CaptureSource::Local(LocalId(0)),
                    self.classes[class].ty,
                    false,
                    false,
                ));
            }
            if !c.lexical_this {
                return None;
            }
        } else {
            for scope in c.scopes.iter().rev() {
                if let Some(Binding::Local { id, mutable }) = scope.get(name) {
                    let l = &c.locals[id.0 as usize];
                    return Some((CaptureSource::Local(*id), l.ty, l.boxed, *mutable));
                }
                if scope.contains_key(name) {
                    return None;
                }
            }
            if let Some((n, ty)) = &c.self_name {
                if n == name {
                    let ty = ty.unwrap_or(Ty::Error);
                    return Some((CaptureSource::Local(LocalId(0)), ty, false, false));
                }
            }
            if !c.is_lambda {
                return None;
            }
        }
        if let Some(i) = c.captures.iter().position(|x| x.name == name) {
            let x = &c.captures[i];
            return Some((CaptureSource::Capture(i as u32), x.ty, x.boxed, x.mutable));
        }
        if level == 0 {
            return None;
        }
        let (src, ty, boxed, mutable) = self.capture_from(level - 1, name)?;
        let c = &mut self.outer[level];
        c.captures.push(CaptureInfo {
            name: name.to_string(),
            source: src,
            ty,
            boxed,
            mutable,
        });
        Some((
            CaptureSource::Capture(c.captures.len() as u32 - 1),
            ty,
            boxed,
            mutable,
        ))
    }

    /// Reads a captured variable.
    pub(crate) fn read_capture(&self, ctx: &FnCtx, index: u32, span: Span) -> hir::Expr {
        let c = &ctx.captures[index as usize];
        let place = if c.boxed {
            Place::CaptureBox(index)
        } else {
            Place::Capture(index)
        };
        mk(ExprKind::Load(place), c.ty, span)
    }

    /// The place of a captured variable for assignment.
    pub(crate) fn capture_place(
        &mut self,
        ctx: &FnCtx,
        index: u32,
        id: &ast::Ident,
    ) -> Option<(Place, Ty)> {
        let c = &ctx.captures[index as usize];
        if !c.mutable {
            self.error(
                codes::ASSIGN_CONST,
                format!("cannot assign to `{}` because it is a constant", id.name),
                id.span,
            );
            return None;
        }
        if !c.boxed {
            self.error(
                codes::INVALID_TARGET,
                format!("cannot assign to captured variable `{}`", id.name),
                id.span,
            );
            return None;
        }
        Some((Place::CaptureBox(index), c.ty))
    }

    /// Checks an arrow function or function expression.
    pub(crate) fn check_lambda(
        &mut self,
        ctx: &mut FnCtx,
        lam: &ast::Lambda,
        expected: Option<Ty>,
    ) -> hir::Expr {
        // `F | null` (an optional parameter) types the lambda as `F`.
        match expected.and_then(|t| t.non_null().signature()) {
            Some((ps, r)) => self.check_lambda_with(ctx, lam, Some(ps), Some(r)),
            None => self.check_lambda_with(ctx, lam, None, None),
        }
    }

    /// Checks a lambda with expected parameter types and, optionally, an
    /// expected return type.
    pub(crate) fn check_lambda_with(
        &mut self,
        ctx: &mut FnCtx,
        lam: &ast::Lambda,
        expected_params: Option<Vec<Ty>>,
        expected_ret: Option<Ty>,
    ) -> hir::Expr {
        // A lambda may declare fewer parameters than its type has (as in
        // `xs.map((x) => ...)`): the others are unused.
        if let Some(ps) = &expected_params {
            if ps.len() > lam.params.len() && !lam.params.iter().any(|p| p.rest) {
                let mut padded = lam.clone();
                for i in lam.params.len()..ps.len() {
                    padded.params.push(ast::Param {
                        name: ast::Ident {
                            name: format!("#unused{i}"),
                            span: lam.span,
                        },
                        ty: None,
                        optional: false,
                        default: None,
                        rest: false,
                        pattern: None,
                        span: lam.span,
                    });
                }
                return self.check_lambda_with(ctx, &padded, expected_params, expected_ret);
            }
        }
        let span = lam.span;
        let mut params = Vec::new();
        if let Some(p) = lam.params.iter().find(|p| p.rest || p.default.is_some()) {
            self.error(
                codes::NOT_IMPLEMENTED,
                "rest and default parameters of arrow functions are not implemented yet",
                p.span,
            );
        }
        for (i, p) in lam.params.iter().enumerate() {
            let ty = match &p.ty {
                Some(t) => self.param_type_of(p, t),
                None => match expected_params.as_ref().and_then(|ps| ps.get(i)) {
                    Some(&t) => t,
                    None => {
                        self.implicit_any(p);
                        Ty::Error
                    }
                },
            };
            params.push(ty);
        }
        let ret = match &lam.ret {
            Some(t) => Some(self.resolve_type(t)),
            None => expected_ret.filter(|_| {
                expected_params
                    .as_ref()
                    .is_some_and(|ps| ps.len() == params.len())
            }),
        };
        let (body_stmts, body_expr): (Vec<ast::Stmt>, Option<&ast::Expr>) = match &lam.body {
            ast::LambdaBody::Block(b) => (b.stmts.clone(), None),
            ast::LambdaBody::Expr(e) => (Vec::new(), Some(e)),
        };
        let boxed = match body_expr {
            Some(e) => boxed_names_expr(e),
            None => boxed_names(&lam.params, &body_stmts),
        };
        let self_name = lam
            .name
            .as_ref()
            .map(|n| (n.name.clone(), ret.map(|r| Ty::func(params.clone(), r))));
        self.check_closure_body(
            ctx,
            ClosureSpec {
                name: lam
                    .name
                    .as_ref()
                    .map(|n| n.name.clone())
                    .unwrap_or("<lambda>".into()),
                params: &lam.params,
                param_tys: params,
                ret,
                stmts: &body_stmts,
                expr: body_expr,
                boxed,
                self_name,
                lexical_this: lam.is_arrow,
                span,
            },
        )
    }

    /// A nested function declaration: `const name = function name(...)`.
    pub(crate) fn check_nested_fn(
        &mut self,
        ctx: &mut FnCtx,
        f: &ast::FnDecl,
        out: &mut Vec<hir::Stmt>,
    ) {
        let mut params = Vec::new();
        if let Some(o) = f.overloads.first() {
            self.error(
                codes::NOT_IMPLEMENTED,
                "overload signatures of nested functions are not implemented yet",
                o.span,
            );
        }
        if let Some(p) = f.params.iter().find(|p| p.rest || p.default.is_some()) {
            self.error(
                codes::NOT_IMPLEMENTED,
                "rest and default parameters of nested functions are not implemented yet",
                p.span,
            );
        }
        for p in &f.params {
            params.push(match &p.ty {
                Some(t) => self.param_type_of(p, t),
                None => {
                    self.implicit_any(p);
                    Ty::Error
                }
            });
        }
        let ret = f.ret.as_ref().map(|t| self.resolve_type(t));
        let boxed = boxed_names(&f.params, &f.body.stmts);
        let closure = self.check_closure_body(
            ctx,
            ClosureSpec {
                name: f.name.name.clone(),
                params: &f.params,
                param_tys: params.clone(),
                ret,
                stmts: &f.body.stmts,
                expr: None,
                boxed,
                self_name: Some((f.name.name.clone(), ret.map(|r| Ty::func(params, r)))),
                lexical_this: false,
                span: f.span,
            },
        );
        let local = ctx.add_local(&f.name.name, closure.ty);
        self.declare_local(
            ctx,
            &f.name,
            Binding::Local {
                id: local,
                mutable: false,
            },
        );
        out.push(hir::Stmt::Let {
            local,
            init: closure,
        });
    }

    fn check_closure_body(&mut self, ctx: &mut FnCtx, spec: ClosureSpec<'_>) -> hir::Expr {
        let mut ret_mode = match spec.ret {
            Some(t) => RetMode::Known(t),
            None => RetMode::Infer(None),
        };
        let before = self.diags.len();
        let (child, params, body, ret) = loop {
            let mut child = FnCtx::new(ret_mode, false, self.globals.len());
            child.boxed_names = spec.boxed.clone();
            child.is_lambda = true;
            child.lexical_this = spec.lexical_this;
            child.class_scope = ctx.class_scope;
            child.this_class = if spec.lexical_this {
                ctx.this_class
            } else {
                None
            };
            child.self_name = spec.self_name.clone();
            // Local 0 is the closure object itself; its type is fixed below.
            child.add_local("<closure>", Ty::Error);
            let mut params = vec![LocalId(0)];
            for (p, &ty) in spec.params.iter().zip(&spec.param_tys) {
                let local = child.add_local(&p.name.name, ty);
                params.push(local);
                self.declare_local(
                    &mut child,
                    &p.name,
                    Binding::Local {
                        id: local,
                        mutable: true,
                    },
                );
            }
            child.scopes.push(HashMap::new());

            let parent = std::mem::replace(ctx, child);
            self.outer.push(parent);
            let mut body = Vec::new();
            self.param_patterns(ctx, spec.params, &mut body);
            if let Some(e) = spec.expr {
                // `x => expr` returns the expression.
                let v = match spec.ret {
                    Some(Ty::Void) => {
                        let v = self.check_expr(ctx, e, None);
                        body.push(hir::Stmt::Expr(v));
                        None
                    }
                    Some(t) => Some(self.check_expr_coerce(ctx, e, t)),
                    None => {
                        let v = self.check_expr(ctx, e, None);
                        if v.ty == Ty::Void {
                            body.push(hir::Stmt::Expr(v));
                            None
                        } else {
                            Some(v)
                        }
                    }
                };
                if let Some(v) = &v {
                    ctx.ret = RetMode::Known(v.ty);
                }
                body.push(hir::Stmt::Return(v));
            } else {
                self.check_stmts(ctx, spec.stmts, &mut body);
            }
            let child = std::mem::replace(ctx, self.outer.pop().expect("parent context"));
            match self.finish_ret(&child, &mut body, &spec.name, spec.span) {
                Ok(ret) => break (child, params, body, ret),
                Err(ret) => {
                    // Check again with the widened type.
                    self.drop_diags(before, Some(spec.span));
                    ret_mode = RetMode::Known(ret);
                }
            }
        };
        let fty = Ty::func(spec.param_tys.clone(), ret);
        let mut locals = child.locals;
        locals[0].ty = fty;
        let captures: Vec<hir::Capture> = child
            .captures
            .iter()
            .map(|c| hir::Capture {
                ty: c.ty,
                boxed: c.boxed,
            })
            .collect();
        let func = FuncId(self.funcs.len() as u32);
        self.funcs.push(FuncInfo {
            name: spec.name.clone(),
            source: FuncSource::Abstract,
            params: spec.param_tys.clone(),
            ret: Some(ret),
            state: CheckState::Done,
            hir: Some(hir::Function {
                name: spec.name,
                params,
                ret,
                locals,
                body,
                span: spec.span,
                captures: Some(captures),
            }),
            exported: false,
            this_class: None,
            class_scope: ctx.class_scope,
            type_params: Vec::new(),
            type_args: Vec::new(),
        });
        // Values to store in the closure, evaluated in the enclosing code.
        let mut values = Vec::new();
        for c in &child.captures {
            values.push(match c.source {
                CaptureSource::Local(l) => {
                    if c.boxed {
                        mk(ExprKind::BoxOf(l), c.ty, spec.span)
                    } else {
                        mk(ExprKind::Load(Place::Local(l)), c.ty, spec.span)
                    }
                }
                CaptureSource::Capture(i) => {
                    if c.boxed {
                        mk(ExprKind::CaptureBoxOf(i), c.ty, spec.span)
                    } else {
                        mk(ExprKind::Load(Place::Capture(i)), c.ty, spec.span)
                    }
                }
            });
        }
        mk(
            ExprKind::Closure {
                func,
                captures: values,
            },
            fty,
            spec.span,
        )
    }

    /// A top-level function or host function used as a value: a closure
    /// of a small adapter that forwards its arguments.
    pub(crate) fn function_value(&mut self, target: Binding, span: Span) -> hir::Expr {
        let key = match target {
            Binding::Func(f) => (0u8, f.0),
            Binding::Host(h) if self.hosts[h.0 as usize].kind == hir::HostKind::AsyncFunction => {
                self.error(
                    codes::NOT_IMPLEMENTED,
                    "using an async host function as a value is not supported yet",
                    span,
                );
                return error_expr(span);
            }
            Binding::Host(h) => (1u8, h.0),
            _ => return error_expr(span),
        };
        let (params, ret) = match target {
            Binding::Func(f) => {
                if self.funcs[f.0 as usize].ret.is_none() {
                    self.ensure_checked(f, Some(span));
                }
                let info = &self.funcs[f.0 as usize];
                (info.params.clone(), info.ret.unwrap_or(Ty::Error))
            }
            Binding::Host(h) => {
                let sig = &self.hosts[h.0 as usize];
                (sig.params.clone(), sig.ret)
            }
            _ => unreachable!(),
        };
        let fty = Ty::func(params.clone(), ret);
        if let Some(&w) = self.adapters.get(&key) {
            return mk(
                ExprKind::Closure {
                    func: w,
                    captures: Vec::new(),
                },
                fty,
                span,
            );
        }
        let mut locals = vec![hir::Local {
            name: "<closure>".into(),
            ty: fty,
            boxed: false,
        }];
        let mut args = Vec::new();
        for (i, &ty) in params.iter().enumerate() {
            locals.push(hir::Local {
                name: format!("<arg{i}>"),
                ty,
                boxed: false,
            });
            args.push(mk(
                ExprKind::Load(Place::Local(LocalId(i as u32 + 1))),
                ty,
                span,
            ));
        }
        let call = match target {
            Binding::Func(func) => mk(ExprKind::Call { func, args }, ret, span),
            Binding::Host(host) => mk(ExprKind::CallHost { host, args }, ret, span),
            _ => unreachable!(),
        };
        let body = if ret == Ty::Void {
            vec![hir::Stmt::Expr(call), hir::Stmt::Return(None)]
        } else {
            vec![hir::Stmt::Return(Some(call))]
        };
        let name = format!(
            "<value of {}>",
            match target {
                Binding::Func(f) => self.funcs[f.0 as usize].name.clone(),
                Binding::Host(h) => self.hosts[h.0 as usize].name.clone(),
                _ => unreachable!(),
            }
        );
        let w = FuncId(self.funcs.len() as u32);
        self.funcs.push(FuncInfo {
            name: name.clone(),
            source: FuncSource::Abstract,
            params,
            ret: Some(ret),
            state: CheckState::Done,
            hir: Some(hir::Function {
                name,
                params: (0..locals.len() as u32).map(LocalId).collect(),
                ret,
                locals,
                body,
                span,
                captures: Some(Vec::new()),
            }),
            exported: false,
            this_class: None,
            class_scope: None,
            type_params: Vec::new(),
            type_args: Vec::new(),
        });
        self.adapters.insert(key, w);
        mk(
            ExprKind::Closure {
                func: w,
                captures: Vec::new(),
            },
            fty,
            span,
        )
    }

    /// Calls a value of function type.
    pub(crate) fn call_value(
        &mut self,
        ctx: &mut FnCtx,
        callee: hir::Expr,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if callee.ty.is_dynamic() {
            return self.dyn_call(ctx, callee, None, args, span);
        }
        let Some((params, ret)) = callee.ty.signature() else {
            if callee.ty != Ty::Error {
                self.diags.push(
                    Diagnostic::error(
                        codes::NOT_CALLABLE,
                        format!("a value of type `{}` is not callable", callee.ty),
                    )
                    .with_span(callee.span),
                );
            }
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return error_expr(span);
        };
        let args = self.check_args(ctx, "the function", &params, args, span);
        mk(
            ExprKind::CallClosure {
                callee: Box::new(callee),
                args,
            },
            ret,
            span,
        )
    }
}

struct ClosureSpec<'a> {
    name: String,
    params: &'a [ast::Param],
    param_tys: Vec<Ty>,
    ret: Option<Ty>,
    stmts: &'a [ast::Stmt],
    expr: Option<&'a ast::Expr>,
    boxed: HashSet<String>,
    self_name: Option<(String, Option<Ty>)>,
    lexical_this: bool,
    span: Span,
}
