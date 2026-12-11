//! Generators (M7.9) and async functions (M6.1), checked once (C7b).
//!
//! The body is checked like any other, with hidden variables declared
//! first: the state `#s`, the catch state `#h` and error `#err`, and `#g`
//! (the running `Generator<T>`, a parameter of each step) or `#self` (the
//! step closure of an async function, called again when an awaited promise
//! settles). `await p` becomes [`hir::ExprKind::Await`] with the code that
//! subscribes to `p` (`#awN.onSettled(#self)`) and reads its value
//! (`#awN.unwrap()`); `yield v` becomes [`hir::ExprKind::Yield`] storing
//! `v` in `#g.value`. [`crate::resumable::lower`] then splits the checked
//! body into the states of a step closure:
//!
//! ```text
//! function g(...): Generator<T> {         async function f(...): Promise<T> {
//!   return new Generator<T>(step);          #p = new Promise<T>();
//! }                                         #self = step; #self(); return #p;
//!                                         }
//! ```

use std::collections::HashMap;

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, FuncId, LocalId, Ty};
use tsl_syntax::ast;

pub(crate) use crate::resumable::Mode;
use crate::{
    closure,
    destructure::{e, ident, member, name_expr},
    expr::error_expr,
    resumable::Glue,
    Binding, CheckState, Checker, FnCtx, FuncInfo, FuncSource, RetMode,
};

const PROMISE: &str = "#p";
const SELF: &str = "#self";
const GEN: &str = "#g";
const STEP: &str = "#step";

/// The hidden variables of a generator or async function being checked
/// (see the module documentation).
#[derive(Clone, Copy)]
pub(crate) struct Resumable {
    pub mode: Mode,
    pub state: LocalId,
    pub handler: LocalId,
    pub error: LocalId,
    pub error_ty: Ty,
    /// `#g` or `#self`.
    pub hook: LocalId,
}

/// `object.method(args)`
fn call(object: &ast::Expr, method: &str, args: Vec<ast::Expr>, span: Span) -> ast::Expr {
    e(
        ast::ExprKind::Call {
            optional: false,
            callee: Box::new(member(object, method, span)),
            type_args: Vec::new(),
            args,
        },
        span,
    )
}
fn stmt(kind: ast::StmtKind, span: Span) -> ast::Stmt {
    ast::Stmt { kind, span }
}

fn expr_stmt(x: ast::Expr) -> ast::Stmt {
    let span = x.span;
    stmt(ast::StmtKind::Expr(x), span)
}

fn assign(target: ast::Expr, value: ast::Expr, span: Span) -> ast::Stmt {
    expr_stmt(e(
        ast::ExprKind::Assign {
            op: None,
            target: Box::new(target),
            value: Box::new(value),
        },
        span,
    ))
}

fn not(x: ast::Expr) -> ast::Expr {
    let span = x.span;
    e(
        ast::ExprKind::Unary {
            op: ast::UnaryOp::Not,
            expr: Box::new(x),
        },
        span,
    )
}

fn block(stmts: Vec<ast::Stmt>, span: Span) -> ast::Stmt {
    stmt(ast::StmtKind::Block(ast::Block { stmts, span }), span)
}

/// The names bound by a pattern.
pub(crate) fn pattern_names(p: &ast::Pattern, out: &mut Vec<ast::Ident>) {
    match p {
        ast::Pattern::Target(t) => {
            if let ast::ExprKind::Ident(id) = &t.kind {
                out.push(id.clone());
            }
        }
        ast::Pattern::Array { elems, rest, .. } => {
            for el in elems.iter().flatten() {
                pattern_names(&el.pattern, out);
            }
            if let Some(r) = rest {
                pattern_names(r, out);
            }
        }
        ast::Pattern::Object { props, rest, .. } => {
            for (_, el) in props {
                pattern_names(&el.pattern, out);
            }
            if let Some(r) = rest {
                pattern_names(r, out);
            }
        }
    }
}

impl Checker<'_> {
    /// The element type of a `Generator<T>` instance type.
    pub(crate) fn generator_elem(&self, ty: Ty) -> Option<Ty> {
        let c = self.class_index(ty)?;
        let Some(Binding::Class(template)) = self.module_scope.get("Generator").copied() else {
            return None;
        };
        (self.classes[c].template == Some(template))
            .then(|| self.classes[c].type_args.first().map(|a| a.1))
            .flatten()
    }

    /// The type of the values `for...of` over a value of type `ty` gives:
    /// array and tuple elements, the characters of a string, the values
    /// of a generator, an object with `[Symbol.iterator]()` or an iterator
    /// with `next()`.
    pub(crate) fn iter_elem(&mut self, ty: Ty, span: Span) -> Option<Ty> {
        if let Some(t) = ty.elem().or_else(|| crate::typeops::tuple_union(ty)) {
            return Some(t);
        }
        if ty == Ty::Str {
            return Some(Ty::Str);
        }
        if let Some(t) = self.generator_elem(ty) {
            return Some(t);
        }
        let c = self.class_index(ty)?;
        if let Some(m) = self.classes[c].method("@@iterator") {
            let ret = self.method_ret(m.func, span);
            if ret == ty {
                return None;
            }
            return self.iter_elem(ret, span);
        }
        let next = self.classes[c].method("next")?.func;
        let result = self.method_ret(next, span);
        let fields = self.fields_of(result)?;
        fields.into_iter().find(|f| f.0 == "value").map(|f| f.1)
    }

    /// A hidden variable of the function being checked, in the current
    /// scope.
    fn hidden(&mut self, ctx: &mut FnCtx, name: &str, ty: Ty) -> LocalId {
        let local = ctx.add_local(name, ty);
        ctx.scopes.last_mut().expect("scope").insert(
            name.to_string(),
            Binding::Local {
                id: local,
                mutable: true,
            },
        );
        local
    }

    /// Declares the hidden variables of a generator of type `gen` yielding
    /// `elem`, or of an async function, before its body is checked.
    pub(crate) fn begin_resumable(&mut self, ctx: &mut FnCtx, mode: Mode, elem: Ty, gen: Ty) {
        let error_ty = self
            .error_class()
            .map(|c| self.classes[c].ty)
            .unwrap_or(Ty::Error);
        let state = self.hidden(ctx, "#s", Ty::I32);
        let handler = self.hidden(ctx, "#h", Ty::I32);
        let error = self.hidden(ctx, "#err", error_ty);
        let hook = match mode {
            Mode::Gen => {
                ctx.yield_ty = Some(elem);
                self.hidden(ctx, GEN, gen)
            }
            Mode::Async => self.hidden(ctx, SELF, Ty::func(Vec::new(), Ty::Void)),
        };
        ctx.resumable = Some(Resumable {
            mode,
            state,
            handler,
            error,
            error_ty,
            hook,
        });
    }

    /// The outer function of `f`, a function checked after
    /// [`Self::begin_resumable`] (its locals are still in `ctx`), with its
    /// step closure registered as a new function (see `resumable`). `f.ret`
    /// is its `Generator<elem>` / `Promise<elem>` type. `None` when the
    /// prelude's classes are missing.
    pub(crate) fn end_resumable(
        &mut self,
        ctx: &mut FnCtx,
        elem: Ty,
        mut f: hir::Function,
    ) -> Option<hir::Function> {
        let r = ctx.resumable.expect("a generator or async function");
        let span = f.span;
        let ret = f.ret;
        let t = ast::TypeExpr::Internal(elem.to_raw(), span);
        let mut prologue = Vec::new();
        let mut epilogue = Vec::new();
        let (mut fulfill, mut fail, mut gen) = (None, None, None);
        let before = self.diags.len();
        let (step_ty, step_var) = match r.mode {
            // Top-level `await`: the rest of the module runs when the
            // promise settles; errors are thrown out of the microtask.
            Mode::Async if ctx.is_init => {
                let step_ty = Ty::func(Vec::new(), Ty::Void);
                let step_var = self.hidden(ctx, STEP, step_ty);
                let start = e(
                    ast::ExprKind::Call {
                        optional: false,
                        callee: Box::new(name_expr(SELF, span)),
                        type_args: Vec::new(),
                        args: Vec::new(),
                    },
                    span,
                );
                self.check_stmts(
                    ctx,
                    &[
                        assign(name_expr(SELF, span), name_expr(STEP, span), span),
                        expr_stmt(start),
                    ],
                    &mut epilogue,
                );
                (step_ty, step_var)
            }
            Mode::Async => {
                self.hidden(ctx, PROMISE, ret);
                let promise = name_expr(PROMISE, span);
                let new = e(
                    ast::ExprKind::New {
                        class: ident("Promise", span),
                        type_args: vec![t],
                        args: Vec::new(),
                    },
                    span,
                );
                self.check_stmts(ctx, &[assign(promise.clone(), new, span)], &mut prologue);
                fulfill = Some(if elem == Ty::Undefined {
                    let v = name_expr("undefined", span);
                    (
                        None,
                        self.check_expr(ctx, &call(&promise, "fulfill", vec![v], span), None),
                    )
                } else {
                    let rv = self.hidden(ctx, "#rv", elem);
                    let v = name_expr("#rv", span);
                    let x = self.check_expr(ctx, &call(&promise, "fulfill", vec![v], span), None);
                    (Some(rv), x)
                });
                let x = self.hidden(ctx, "#x", r.error_ty);
                let reason = name_expr("#x", span);
                fail = Some((
                    x,
                    self.check_expr(ctx, &call(&promise, "fail", vec![reason], span), None),
                ));
                let step_ty = Ty::func(Vec::new(), Ty::Void);
                let step_var = self.hidden(ctx, STEP, step_ty);
                let start = e(
                    ast::ExprKind::Call {
                        optional: false,
                        callee: Box::new(name_expr(SELF, span)),
                        type_args: Vec::new(),
                        args: Vec::new(),
                    },
                    span,
                );
                self.check_stmts(
                    ctx,
                    &[
                        assign(name_expr(SELF, span), name_expr(STEP, span), span),
                        expr_stmt(start),
                    ],
                    &mut epilogue,
                );
                let p = self.check_expr(ctx, &promise, None);
                epilogue.push(hir::Stmt::Return(Some(p)));
                (step_ty, step_var)
            }
            Mode::Gen => {
                gen = Some(r.hook);
                let step_ty = Ty::func(vec![ret], Ty::Bool);
                let step_var = self.hidden(ctx, STEP, step_ty);
                let new = e(
                    ast::ExprKind::New {
                        class: ident("Generator", span),
                        type_args: vec![t],
                        args: vec![name_expr(STEP, span)],
                    },
                    span,
                );
                let new = self.check_expr(ctx, &new, None);
                epilogue.push(hir::Stmt::Return(Some(new)));
                (step_ty, step_var)
            }
        };
        if self.has_errors_since(before) {
            return None;
        }
        let glue = Glue {
            mode: r.mode,
            span,
            state: r.state,
            handler: r.handler,
            error: r.error,
            error_ty: r.error_ty,
            fulfill,
            fail,
            gen,
            prologue,
            epilogue,
            step_var,
            step_ty,
            dispatch: self.new_label(),
        };
        f.locals = std::mem::take(&mut ctx.locals);
        let step_id = FuncId(self.funcs.len() as u32);
        let (outer, step) = crate::resumable::lower(f, &glue, step_id);
        self.funcs.push(FuncInfo {
            name: step.name.clone(),
            source: FuncSource::Abstract,
            params: gen.map(|_| vec![ret]).unwrap_or_default(),
            ret: Some(step.ret),
            state: CheckState::Done,
            hir: Some(step),
            exported: false,
            this_class: None,
            class_scope: ctx.class_scope,
            type_params: Vec::new(),
            type_args: Vec::new(),
        });
        Some(outer)
    }

    pub(crate) fn has_errors_since(&self, start: usize) -> bool {
        self.diags
            .iter()
            .skip(start)
            .any(|d| d.severity == tsl_diagnostics::Severity::Error)
    }

    /// Checks a generator or async function (see the module
    /// documentation).
    pub(crate) fn check_resumable(
        &mut self,
        id: FuncId,
        source: FuncSource,
        mode: Mode,
    ) -> hir::Function {
        let module = self.module;
        let (fparams, fbody, fname, fspan) = match source {
            FuncSource::Function(i) => {
                let ast::Item::Function(f) = &module.items[i] else {
                    unreachable!("function item")
                };
                (&f.params, &f.body, &f.name, f.span)
            }
            FuncSource::Method { class, method } => {
                let ast::Item::Class(c) = &module.items[self.classes[class].item] else {
                    unreachable!("class item")
                };
                let m = &c.methods[method];
                (
                    &m.params,
                    m.body.as_ref().expect("concrete method"),
                    &m.name,
                    m.span,
                )
            }
            _ => unreachable!("resumable function"),
        };
        let (this_class, class_scope) = {
            let info = &self.funcs[id.0 as usize];
            (info.this_class, info.class_scope)
        };
        self.check_param_order(fparams);
        // An async function without a return type: its `Promise<T>` is
        // inferred from its `return`s.
        let infer = mode == Mode::Async && self.funcs[id.0 as usize].ret.is_none();
        let declared = self.funcs[id.0 as usize].ret.unwrap_or(Ty::Error);
        let span = fspan;
        let elem = match mode {
            Mode::Gen => self.generator_elem(declared),
            Mode::Async if infer => Some(Ty::Error),
            Mode::Async => self.promise_elem(declared),
        };
        let Some(elem) = elem else {
            // The prelude's class is missing or the type is wrong: already
            // reported.
            return self.empty_function(id, declared, span);
        };
        let mut ret_mode = if infer {
            RetMode::Infer(None)
        } else if mode == Mode::Gen || elem == Ty::Undefined {
            RetMode::Known(Ty::Void)
        } else {
            RetMode::Known(elem)
        };
        let param_tys = self.funcs[id.0 as usize].params.clone();
        let before = self.diags.len();
        let (mut ctx, params, body, elem) = loop {
            let mut ctx = self.method_ctx(this_class, class_scope, ret_mode);
            ctx.boxed_names = closure::boxed_names(fparams, &fbody.stmts);
            let mut params: Vec<LocalId> = if this_class.is_some() {
                vec![LocalId(0)]
            } else {
                Vec::new()
            };
            for (p, &ty) in fparams.iter().zip(&param_tys) {
                let local = ctx.add_local(&p.name.name, ty);
                params.push(local);
                self.declare_local(
                    &mut ctx,
                    &p.name,
                    Binding::Local {
                        id: local,
                        mutable: true,
                    },
                );
            }
            ctx.scopes.push(HashMap::new());
            ctx.var_scope = ctx.scopes.len() - 1;
            self.begin_resumable(&mut ctx, mode, elem, declared);
            let mut body = Vec::new();
            self.param_patterns(&mut ctx, fparams, &mut body);
            self.check_stmts(&mut ctx, &fbody.stmts, &mut body);
            match self.finish_ret(&ctx, &mut body, &fname.name, fname.span) {
                Ok(t) if infer => {
                    break (
                        ctx,
                        params,
                        body,
                        if t == Ty::Void { Ty::Undefined } else { t },
                    )
                }
                Ok(_) => break (ctx, params, body, elem),
                Err(t) => {
                    self.drop_diags(before, Some(fspan));
                    ret_mode = RetMode::Known(t);
                }
            }
        };
        if infer && self.rec_guess.remove(&id) {
            // As in TypeScript (TS7023): the result type would depend on
            // itself.
            self.drop_diags(before, Some(fspan));
            self.error(
                codes::NEEDS_RETURN_TYPE,
                format!(
                    "async function `{}` needs an explicit return type: it calls itself",
                    fname.name
                ),
                fname.span,
            );
            self.funcs[id.0 as usize].ret = Some(Ty::Error);
            return self.empty_function(id, Ty::Error, span);
        }
        let ret = if infer {
            let ret = self.promise_of(elem, span);
            self.funcs[id.0 as usize].ret = Some(ret);
            ret
        } else {
            declared
        };
        if ret == Ty::Error || self.has_errors_since(before) {
            return self.empty_function(id, ret, span);
        }
        let f = hir::Function {
            name: self.funcs[id.0 as usize].name.clone(),
            params,
            ret,
            locals: Vec::new(),
            body,
            span,
            captures: None,
        };
        match self.end_resumable(&mut ctx, elem, f) {
            Some(f) => f,
            None => self.empty_function(id, ret, span),
        }
    }

    /// `yield v` / `yield* xs`: `undefined` (values passed to `next(v)` are
    /// not supported).
    pub(crate) fn check_yield(
        &mut self,
        ctx: &mut FnCtx,
        arg: Option<&ast::Expr>,
        delegate: bool,
        span: Span,
    ) -> hir::Expr {
        let (Some(elem), Some(_)) = (ctx.yield_ty, ctx.resumable) else {
            self.error(
                codes::NOT_IMPLEMENTED,
                "`yield` is only allowed in generator functions (not in nested functions)",
                span,
            );
            return error_expr(span);
        };
        let undefined = hir::Expr {
            kind: hir::ExprKind::Const(hir::Const::Undefined),
            ty: Ty::Undefined,
            span,
        };
        match (arg, delegate) {
            // yield* xs: for (const #y of xs) yield #y;
            (Some(a), true) => {
                let x = self.check_expr(ctx, a, None);
                let inner = self.generator_elem(x.ty).or(x.ty.elem());
                match inner {
                    Some(t) if t == elem => {}
                    _ if x.ty == Ty::Error => return error_expr(span),
                    _ => {
                        self.error(
                            codes::TYPE_MISMATCH,
                            format!(
                                "`yield*` needs an array or generator of `{elem}`, found `{}`",
                                x.ty
                            ),
                            a.span,
                        );
                        return error_expr(span);
                    }
                }
                let mut stmts = Vec::new();
                ctx.scopes.push(HashMap::new());
                let xs = self.bind_temp(ctx, x, &mut stmts);
                self.temps += 1;
                let y = ident(&format!("#y{}", self.temps), span);
                let each = stmt(
                    ast::StmtKind::ForOf {
                        kind: ast::LetKind::Const,
                        name: y.clone(),
                        iterable: xs,
                        body: Box::new(expr_stmt(e(
                            ast::ExprKind::Yield {
                                arg: Some(Box::new(name_expr(&y.name, span))),
                                delegate: false,
                            },
                            span,
                        ))),
                    },
                    span,
                );
                self.check_stmt(ctx, &each, &mut stmts);
                ctx.scopes.pop();
                hir::Expr {
                    kind: hir::ExprKind::Seq {
                        stmts,
                        value: Box::new(undefined),
                    },
                    ty: Ty::Undefined,
                    span,
                }
            }
            (Some(a), false) => {
                let v = self.check_expr_coerce(ctx, a, elem);
                self.temps += 1;
                let name = format!("#yv{}", self.temps);
                let temp = self.hidden(ctx, &name, elem);
                let target = member(&name_expr(GEN, span), "value", span);
                let store = e(
                    ast::ExprKind::Assign {
                        op: None,
                        target: Box::new(target),
                        value: Box::new(name_expr(&name, span)),
                    },
                    span,
                );
                let store = self.check_expr(ctx, &store, None);
                hir::Expr {
                    kind: hir::ExprKind::Yield {
                        temp: Some(temp),
                        value: Some(Box::new(v)),
                        store: Some(Box::new(store)),
                    },
                    ty: Ty::Undefined,
                    span,
                }
            }
            (None, _) => {
                if elem != Ty::Void {
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!("`yield` needs a value of type `{elem}`"),
                        span,
                    );
                }
                hir::Expr {
                    kind: hir::ExprKind::Yield {
                        temp: None,
                        value: None,
                        store: None,
                    },
                    ty: Ty::Undefined,
                    span,
                }
            }
        }
    }

    /// `await x`: suspends until the promise `x` is settled (a value that
    /// is not a promise is the result as it is).
    pub(crate) fn check_await(&mut self, ctx: &mut FnCtx, x: &ast::Expr, span: Span) -> hir::Expr {
        if !ctx.resumable.is_some_and(|r| r.mode == Mode::Async) {
            self.error(
                codes::NOT_IMPLEMENTED,
                "`await` is only allowed in `async` functions and at the top level (not in \
                 nested functions)",
                span,
            );
            return self.check_expr(ctx, x, None);
        }
        let v = self.check_expr(ctx, x, None);
        let Some(t) = self.promise_elem(v.ty) else {
            return v;
        };
        self.temps += 1;
        let name = format!("#aw{}", self.temps);
        let temp = self.hidden(ctx, &name, v.ty);
        let promise = name_expr(&name, span);
        let subscribe = call(&promise, "onSettled", vec![name_expr(SELF, span)], span);
        let subscribe = self.check_expr(ctx, &subscribe, None);
        let result = self.check_expr(ctx, &call(&promise, "unwrap", Vec::new(), span), None);
        hir::Expr {
            kind: hir::ExprKind::Await {
                temp,
                operand: Box::new(v),
                subscribe: Box::new(subscribe),
                result: Box::new(result),
            },
            ty: t,
            span,
        }
    }

    fn empty_function(&mut self, id: FuncId, ret: Ty, span: Span) -> hir::Function {
        let n = self.funcs[id.0 as usize].params.len();
        let locals: Vec<hir::Local> = self.funcs[id.0 as usize]
            .params
            .iter()
            .enumerate()
            .map(|(i, &ty)| hir::Local {
                name: format!("<arg{i}>"),
                ty,
                boxed: false,
            })
            .collect();
        hir::Function {
            name: self.funcs[id.0 as usize].name.clone(),
            params: (0..n as u32).map(LocalId).collect(),
            ret,
            locals,
            body: vec![hir::Stmt::Return(Some(error_expr(span)))],
            span,
            captures: None,
        }
    }

    /// Whether function `id` is a generator or async function: its module
    /// item index.
    pub(crate) fn resumable_item(&self, id: FuncId) -> Option<(FuncSource, Mode)> {
        let source = self.funcs[id.0 as usize].source;
        let (generator, is_async) = match source {
            FuncSource::Function(i) => match &self.module.items[i] {
                ast::Item::Function(f) => (f.generator, f.is_async),
                _ => return None,
            },
            FuncSource::Method { class, method } => {
                let m = &self.class_decl(class).methods[method];
                (m.generator, m.is_async)
            }
            _ => return None,
        };
        match (generator, is_async) {
            (true, _) => Some((source, Mode::Gen)),
            (_, true) => Some((source, Mode::Async)),
            _ => None,
        }
    }

    /// `for (kind name of iter) body` over an iterator: a generator, or
    /// an object with `next()` returning `{ value, done }`:
    /// `for (let #r = iter.next(); !#r.done; #r = iter.next()) { const name =
    /// #r.value; body }`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn iterate(
        &mut self,
        iter: ast::Expr,
        generator: bool,
        kind: ast::LetKind,
        name: &ast::Ident,
        body: &ast::Stmt,
        span: Span,
    ) -> ast::Stmt {
        if generator {
            return stmt(
                ast::StmtKind::ForOf {
                    kind,
                    name: name.clone(),
                    iterable: iter,
                    body: Box::new(body.clone()),
                },
                span,
            );
        }
        self.temps += 1;
        let r = format!("#r{}", self.temps);
        let next = call(&iter, "next", Vec::new(), span);
        let first = stmt(
            ast::StmtKind::Let {
                kind: ast::LetKind::Let,
                name: ident(&r, span),
                ty: None,
                init: Some(next.clone()),
            },
            span,
        );
        let value = stmt(
            ast::StmtKind::Let {
                kind,
                name: name.clone(),
                ty: None,
                init: Some(member(&name_expr(&r, span), "value", span)),
            },
            span,
        );
        stmt(
            ast::StmtKind::For {
                init: Some(Box::new(first)),
                cond: Some(not(member(&name_expr(&r, span), "done", span))),
                update: Some(e(
                    ast::ExprKind::Assign {
                        op: None,
                        target: Box::new(name_expr(&r, span)),
                        value: Box::new(next),
                    },
                    span,
                )),
                body: Box::new(block(vec![value, body.clone()], span)),
            },
            span,
        )
    }

    /// The value type of a `Promise<T>` instance type.
    /// The type `Promise<elem>`.
    pub(crate) fn promise_of(&mut self, elem: Ty, span: Span) -> Ty {
        self.resolve_type(&ast::TypeExpr::Generic {
            name: ident("Promise", span),
            args: vec![ast::TypeExpr::Internal(elem.to_raw(), span)],
            span,
        })
    }

    pub(crate) fn promise_elem(&self, ty: Ty) -> Option<Ty> {
        let c = self.class_index(ty)?;
        let Some(Binding::Class(template)) = self.module_scope.get("Promise").copied() else {
            return None;
        };
        (self.classes[c].template == Some(template))
            .then(|| self.classes[c].type_args.first().map(|a| a.1))
            .flatten()
    }

    /// A call of an async host function `f(args)`:
    /// `(#p = new Promise<T>(), f(args, (v) => #p.fulfill(v),
    /// (m) => #p.fail(new Error(m))), #p)`.
    pub(crate) fn async_host_call(
        &mut self,
        ctx: &mut FnCtx,
        host: hir::HostFnId,
        name: &str,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let sig = self.hosts[host.0 as usize].clone();
        let value = if sig.ret == Ty::Void {
            Ty::Undefined
        } else {
            sig.ret
        };
        let t = ast::TypeExpr::Internal(value.to_raw(), span);
        let mut stmts = Vec::new();
        let promise = e(
            ast::ExprKind::New {
                class: ident("Promise", span),
                type_args: vec![t.clone()],
                args: Vec::new(),
            },
            span,
        );
        let promise = self.check_expr(ctx, &promise, None);
        if promise.ty == Ty::Error {
            return error_expr(span);
        }
        let p = self.bind_temp(ctx, promise, &mut stmts);
        let mut all = self.check_args(ctx, name, &sig.params, args, span);
        let callback = |ty: ast::TypeExpr, body: ast::Expr| {
            e(
                ast::ExprKind::Lambda(Box::new(ast::Lambda {
                    name: None,
                    params: vec![ast::Param {
                        name: ident("#v", span),
                        ty: Some(ty),
                        optional: false,
                        default: None,
                        rest: false,
                        pattern: None,
                        span,
                    }],
                    ret: Some(ast::TypeExpr::Named(ident("void", span))),
                    body: ast::LambdaBody::Expr(Box::new(body)),
                    is_arrow: true,
                    is_async: false,
                    span,
                })),
                span,
            )
        };
        let fulfill = callback(t, call(&p, "fulfill", vec![name_expr("#v", span)], span));
        let error = e(
            ast::ExprKind::New {
                class: ident("Error", span),
                type_args: Vec::new(),
                args: vec![name_expr("#v", span)],
            },
            span,
        );
        let fail = callback(
            ast::TypeExpr::Named(ident("string", span)),
            call(&p, "fail", vec![error], span),
        );
        for cb in [fulfill, fail] {
            let x = self.check_expr(ctx, &cb, None);
            all.push(x);
        }
        stmts.push(hir::Stmt::Expr(hir::Expr {
            kind: hir::ExprKind::CallHost { host, args: all },
            ty: Ty::Void,
            span,
        }));
        let result = self.check_expr(ctx, &p, None);
        let ty = result.ty;
        hir::Expr {
            kind: hir::ExprKind::Seq {
                stmts,
                value: Box::new(result),
            },
            ty,
            span,
        }
    }

    /// Marks `id` checked with `f` as its code.
    pub(crate) fn finish_generator(&mut self, id: FuncId, f: hir::Function) {
        let info = &mut self.funcs[id.0 as usize];
        info.state = CheckState::Done;
        info.hir = Some(f);
    }
}
