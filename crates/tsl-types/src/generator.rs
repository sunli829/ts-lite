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

use tsl_diagnostics::map::HashMap;

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, FuncId, LocalId, Ty};
use tsl_syntax::ast;

pub(crate) use crate::resumable::Mode;
use crate::{
    closure,
    destructure::{e, ident, member, name_expr},
    expr::error_expr,
    namespace::prelude_ident,
    resumable::Glue,
    Binding, CheckState, Checker, FnCtx, FuncSource, RetMode,
};

const PROMISE: &str = "#p";
const SELF: &str = "#self";
const GEN: &str = "#g";
const STEP: &str = "#step";

/// The hidden variables of a generator, async function, or async generator
/// being checked (see the module documentation).
#[derive(Clone, Copy)]
pub(crate) struct Resumable {
    pub mode: Mode,
    pub state: LocalId,
    pub handler: LocalId,
    pub error: LocalId,
    pub error_ty: Ty,
    /// `#g` (`Generator` or `AsyncGenerator`), if any.
    pub gen: Option<LocalId>,
    /// `#self` (the step closure of an async function / async generator), if
    /// any.
    pub self_local: Option<LocalId>,
    /// In a generator / async generator: the type of values it yields.
    pub yield_ty: Ty,
    /// In a generator / async generator: the type of values passed to
    /// `next(v)`.
    pub next_ty: Ty,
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
    stmt(
        ast::StmtKind::Block(ast::Block {
            stmts: stmts.into(),
            span,
        }),
        span,
    )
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
    /// `(TYield, TReturn, TNext)` of a `Generator<...>` instance type.
    pub(crate) fn generator_args(&self, ty: Ty) -> Option<(Ty, Ty, Ty)> {
        let c = self.class_index(ty)?;
        let Some(Binding::Class(template)) = self.prelude_get("Generator") else {
            return None;
        };
        if self.classes[c].template != Some(template) {
            return None;
        }
        let args = &self.classes[c].type_args;
        Some((args.first()?.1, args.get(1)?.1, args.get(2)?.1))
    }

    /// The element type of a `Generator<T, ...>` instance type.
    pub(crate) fn generator_elem(&self, ty: Ty) -> Option<Ty> {
        self.generator_args(ty).map(|a| a.0)
    }

    /// `(TYield, TReturn, TNext)` of an `AsyncGenerator<...>` instance type.
    pub(crate) fn async_generator_args(&self, ty: Ty) -> Option<(Ty, Ty, Ty)> {
        let c = self.class_index(ty)?;
        let Some(Binding::Class(template)) = self.prelude_get("AsyncGenerator") else {
            return None;
        };
        if self.classes[c].template != Some(template) {
            return None;
        }
        let args = &self.classes[c].type_args;
        Some((args.first()?.1, args.get(1)?.1, args.get(2)?.1))
    }

    /// The element type of an `AsyncGenerator<T, ...>` instance type.
    pub(crate) fn async_generator_elem(&self, ty: Ty) -> Option<Ty> {
        self.async_generator_args(ty).map(|a| a.0)
    }

    /// Whether `ty` is an async iterator (a class with `next()` returning
    /// `Promise<IteratorResult<...>>`), and its yielded element type.
    pub(crate) fn async_iterator_elem(&mut self, ty: Ty, span: Span) -> Option<Ty> {
        if let Some(t) = self.async_generator_elem(ty) {
            return Some(t);
        }
        let c = self.resolved_class_index(ty)?;
        let next = self.classes[c].method("next")?.func;
        let ret = self.method_ret(next, span);
        let result = self.promise_elem(ret)?;
        let yielded = self
            .discriminate(result, "done", &hir::Const::Bool(false), true)
            .unwrap_or(result);
        let fields = self.fields_of(yielded)?;
        fields.into_iter().find(|f| f.0 == "value").map(|f| f.1)
    }

    /// The type of the values `for...of` over a value of type `ty` gives:
    /// array and tuple elements, the characters of a string, the values
    /// of a generator, an object with `[Symbol.iterator]()` or an iterator
    /// with `next()`.
    /// The protocol of an iteration-protocol interface instance and its
    /// element type: an interface whose only member is `[Symbol.iterator]()`
    /// (the prelude's `Iterable<T>`) or `[Symbol.asyncIterator]()`
    /// (`AsyncIterable<T>`). Everything iterable with `for...of` (arrays,
    /// strings, generators, classes and interfaces with the method), or
    /// with `for await...of`, satisfies it (as in TypeScript).
    pub(crate) fn protocol_elem(&mut self, b: Ty, span: Span) -> Option<(Protocol, Ty)> {
        if !matches!(b.kind_ref(), tsl_hir::TyKind::Interface(_)) {
            return None;
        }
        let m = self.members_of(b)?;
        if !m.fields.is_empty() || m.methods.len() != 1 || !m.methods[0].1.is_empty() {
            return None;
        }
        let protocol = Protocol::of_method(&m.methods[0].0)?;
        let ret = m.methods[0].2;
        let elem = match protocol {
            Protocol::Sync => self.iter_elem(ret, span),
            Protocol::Async => self.async_iterator_elem(ret, span),
        }?;
        Some((protocol, elem))
    }

    /// The element type of `ty` under `protocol` (`for...of` or
    /// `for await...of`), if it follows it.
    pub(crate) fn protocol_value_elem(
        &mut self,
        ty: Ty,
        protocol: Protocol,
        span: Span,
    ) -> Option<Ty> {
        match protocol {
            Protocol::Sync => self.iter_elem(ty, span),
            Protocol::Async => self.async_iterable_elem(ty, span),
        }
    }

    /// The type of the values `for await...of` over a value of type `ty`
    /// gives through `[Symbol.asyncIterator]()` (or of an async generator).
    fn async_iterable_elem(&mut self, ty: Ty, span: Span) -> Option<Ty> {
        if let Some(t) = self.async_generator_elem(ty) {
            return Some(t);
        }
        let ret = if let Some(c) = self.resolved_class_index(ty) {
            let f = self.classes[c].method("@@asyncIterator")?.func;
            self.method_ret(f, span)
        } else if matches!(ty.kind_ref(), tsl_hir::TyKind::Interface(_)) {
            let m = self.members_of(ty)?;
            m.methods.iter().find(|x| x.0 == "@@asyncIterator")?.2
        } else {
            return None;
        };
        self.async_iterator_elem(ret, span)
    }

    /// For a generic interface template named `name` that is an iteration
    /// protocol (`interface Iterable<T> { [Symbol.iterator](): G<T> }`, or
    /// the same with `[Symbol.asyncIterator]`): its protocol, so that
    /// `Iterable<infer T>` matches any iterable type.
    pub(crate) fn protocol_template(&self, name: &str) -> Option<Protocol> {
        self.ifaces.iter().find_map(|i| {
            if i.name != name
                || i.template.is_some()
                || i.type_params.len() != 1
                || !i.extends.is_empty()
            {
                return None;
            }
            match i.sigs.as_slice() {
                [ast::MemberSig::Method {
                    name: m,
                    params,
                    ret: ast::TypeExpr::Generic { args, .. },
                    ..
                }] if params.is_empty()
                    && matches!(args.as_slice(), [ast::TypeExpr::Named(a)]
                        if a.name == i.type_params[0].name.name) =>
                {
                    Protocol::of_method(&m.name)
                }
                _ => None,
            }
        })
    }

    /// Whether values of class or interface type `ty` have method `name`
    /// (such as `@@iterator`).
    pub(crate) fn has_method(&mut self, ty: Ty, name: &str) -> bool {
        if let Some(c) = self.resolved_class_index(ty) {
            return self.classes[c].method(name).is_some();
        }
        matches!(ty.kind_ref(), tsl_hir::TyKind::Interface(_))
            && self
                .members_of(ty)
                .is_some_and(|m| m.methods.iter().any(|x| x.0 == name))
    }

    pub(crate) fn iter_elem(&mut self, ty: Ty, span: Span) -> Option<Ty> {
        if let Some(t) = ty.elem().or_else(|| crate::typeops::tuple_union(ty)) {
            return Some(t);
        }
        if ty == Ty::Str {
            return Some(Ty::Str);
        }
        if let Some(u) = Self::union_array_elem(ty) {
            let elems: Vec<Ty> = ty.members().iter().filter_map(|m| m.elem()).collect();
            if elems.iter().all(|&e| self.elem_repr_within(e, u)) {
                return Some(u);
            }
        }
        if let Some(t) = self.generator_elem(ty) {
            return Some(t);
        }
        if matches!(ty.kind_ref(), tsl_hir::TyKind::Interface(_)) {
            // An interface: by the return types of its `[Symbol.iterator]()`
            // or `next()`.
            let m = self.members_of(ty)?;
            if let Some(it) = m.methods.iter().find(|x| x.0 == "@@iterator") {
                let ret = it.2;
                return if ret == ty {
                    None
                } else {
                    self.iter_elem(ret, span)
                };
            }
            let result = m.methods.iter().find(|x| x.0 == "next")?.2;
            return self.yielded_value(result);
        }
        let c = self.resolved_class_index(ty)?;
        if let Some(m) = self.classes[c].method("@@iterator") {
            let ret = self.method_ret(m.func, span);
            if ret == ty {
                return None;
            }
            return self.iter_elem(ret, span);
        }
        let next = self.classes[c].method("next")?.func;
        let result = self.method_ret(next, span);
        self.yielded_value(result)
    }

    /// The type of `value` in the not-done members of iterator result type
    /// `result`.
    fn yielded_value(&mut self, result: Ty) -> Option<Ty> {
        let yielded = self
            .discriminate(result, "done", &hir::Const::Bool(false), true)
            .unwrap_or(result);
        let fields = self.fields_of(yielded)?;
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

    /// Declares the hidden variables of a generator, async function, or
    /// async generator before its body is checked.
    pub(crate) fn begin_resumable(
        &mut self,
        ctx: &mut FnCtx,
        mode: Mode,
        yield_ty: Ty,
        next_ty: Ty,
        gen_ty: Ty,
    ) {
        let error_ty = self
            .error_class()
            .map(|c| self.classes[c].ty)
            .unwrap_or(Ty::Error);
        let state = self.hidden(ctx, "#s", Ty::I32);
        let handler = self.hidden(ctx, "#h", Ty::I32);
        let error = self.hidden(ctx, "#err", error_ty);
        let (gen, self_local) = match mode {
            Mode::Gen => {
                ctx.yield_ty = Some(yield_ty);
                (Some(self.hidden(ctx, GEN, gen_ty)), None)
            }
            Mode::Async => {
                let s = self.hidden(ctx, SELF, Ty::func(Vec::new(), Ty::Void));
                (None, Some(s))
            }
            Mode::AsyncGen => {
                ctx.yield_ty = Some(yield_ty);
                let s = self.hidden(ctx, SELF, Ty::func(Vec::new(), Ty::Void));
                (Some(self.hidden(ctx, GEN, gen_ty)), Some(s))
            }
        };
        ctx.resumable = Some(Resumable {
            mode,
            state,
            handler,
            error,
            error_ty,
            gen,
            self_local,
            yield_ty,
            next_ty,
        });
    }

    /// The outer function of `f`, a function checked after
    /// [`Self::begin_resumable`] (its locals are still in `ctx`), with its
    /// step closure registered as a new function (see `resumable`). `f.ret`
    /// is its `Generator<...>` / `Promise<...>` / `AsyncGenerator<...>` type;
    /// `ret_ty` is the `TReturn` (or `Promise` element) type. `None` when
    /// the prelude's classes are missing.
    pub(crate) fn end_resumable(
        &mut self,
        ctx: &mut FnCtx,
        ret_ty: Ty,
        mut f: hir::Function,
    ) -> Option<hir::Function> {
        let r = ctx.resumable.expect("a generator or async function");
        let span = f.span;
        let ret = f.ret;
        let t = ast::TypeExpr::Internal(ret_ty.to_raw(), span);
        let mut prologue = Vec::new();
        let mut epilogue = Vec::new();
        let (mut fulfill, mut fail, mut gen, mut gen_resume, mut promise_local) =
            (None, None, None, None, None);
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
                        callee: Box::new(name_expr(STEP, span)),
                        type_args: Vec::new(),
                        args: Vec::new(),
                    },
                    span,
                );
                self.check_stmts(ctx, &[expr_stmt(start)], &mut epilogue);
                (step_ty, step_var)
            }
            Mode::Async => {
                promise_local = Some(self.hidden(ctx, PROMISE, ret));
                let promise = name_expr(PROMISE, span);
                let new = e(
                    ast::ExprKind::New {
                        class: prelude_ident("Promise", span),
                        type_args: vec![t],
                        args: Vec::new(),
                    },
                    span,
                );
                self.check_stmts(ctx, &[assign(promise.clone(), new, span)], &mut prologue);
                fulfill = Some(if ret_ty == Ty::Undefined {
                    let v = name_expr("undefined", span);
                    (
                        None,
                        self.check_expr(ctx, &call(&promise, "fulfill", vec![v], span), None),
                    )
                } else {
                    let rv = self.hidden(ctx, "#rv", ret_ty);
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
                        callee: Box::new(name_expr(STEP, span)),
                        type_args: Vec::new(),
                        args: Vec::new(),
                    },
                    span,
                );
                self.check_stmts(ctx, &[expr_stmt(start)], &mut epilogue);
                let p = self.check_expr(ctx, &promise, None);
                epilogue.push(hir::Stmt::Return(Some(p)));
                (step_ty, step_var)
            }
            Mode::Gen => {
                let (ty_yield, ty_ret, ty_next) = self.generator_args(ret)?;
                gen = Some(r.gen.expect("generator handle"));
                let g_expr = name_expr(GEN, span);
                let ret_field = member(&g_expr, "ret", span);
                fulfill = Some(if ty_ret == Ty::Undefined {
                    let a = e(
                        ast::ExprKind::Assign {
                            op: None,
                            target: Box::new(ret_field),
                            value: Box::new(name_expr("undefined", span)),
                        },
                        span,
                    );
                    (None, self.check_expr(ctx, &a, None))
                } else {
                    let rv = self.hidden(ctx, "#rv", ty_ret);
                    let a = e(
                        ast::ExprKind::Assign {
                            op: None,
                            target: Box::new(ret_field),
                            value: Box::new(name_expr("#rv", span)),
                        },
                        span,
                    );
                    (Some(rv), self.check_expr(ctx, &a, None))
                });
                let step_ty = Ty::func(vec![ret], Ty::Bool);
                let step_var = self.hidden(ctx, STEP, step_ty);
                let new = e(
                    ast::ExprKind::New {
                        class: prelude_ident("Generator", span),
                        type_args: vec![
                            ast::TypeExpr::Internal(ty_yield.to_raw(), span),
                            ast::TypeExpr::Internal(ty_ret.to_raw(), span),
                            ast::TypeExpr::Internal(ty_next.to_raw(), span),
                        ],
                        args: vec![name_expr(STEP, span)],
                    },
                    span,
                );
                let new = self.check_expr(ctx, &new, None);
                epilogue.push(hir::Stmt::Return(Some(new)));
                // Build `gen.return(v)` / `gen.throw(e)` resume checks.
                let mode_field = member(&g_expr, "mode", span);
                let is_return = self.check_expr(
                    ctx,
                    &e(
                        ast::ExprKind::Binary {
                            op: ast::BinaryOp::Eq,
                            lhs: Box::new(mode_field.clone()),
                            rhs: Box::new(e(
                                ast::ExprKind::Number {
                                    value: 1.0,
                                    is_int: true,
                                },
                                span,
                            )),
                        },
                        span,
                    ),
                    None,
                );
                let is_throw = self.check_expr(
                    ctx,
                    &e(
                        ast::ExprKind::Binary {
                            op: ast::BinaryOp::Eq,
                            lhs: Box::new(mode_field.clone()),
                            rhs: Box::new(e(
                                ast::ExprKind::Number {
                                    value: 2.0,
                                    is_int: true,
                                },
                                span,
                            )),
                        },
                        span,
                    ),
                    None,
                );
                let is_close = self.check_expr(
                    ctx,
                    &e(
                        ast::ExprKind::Binary {
                            op: ast::BinaryOp::Eq,
                            lhs: Box::new(mode_field.clone()),
                            rhs: Box::new(e(
                                ast::ExprKind::Number {
                                    value: 3.0,
                                    is_int: true,
                                },
                                span,
                            )),
                        },
                        span,
                    ),
                    None,
                );
                let clear_mode_expr = self.check_expr(
                    ctx,
                    &e(
                        ast::ExprKind::Assign {
                            op: None,
                            target: Box::new(mode_field),
                            value: Box::new(e(
                                ast::ExprKind::Number {
                                    value: 0.0,
                                    is_int: true,
                                },
                                span,
                            )),
                        },
                        span,
                    ),
                    None,
                );
                let ret_val = if ty_ret == Ty::Undefined {
                    None
                } else {
                    Some(self.check_expr(ctx, &member(&g_expr, "ret", span), None))
                };
                let thrown_val = self.check_expr(
                    ctx,
                    &e(
                        ast::ExprKind::NonNull(Box::new(member(&g_expr, "thrown", span))),
                        span,
                    ),
                    None,
                );
                gen_resume = Some(crate::resumable::GenResume {
                    is_return,
                    is_close,
                    is_throw,
                    clear_mode: hir::Stmt::Expr(clear_mode_expr),
                    ret_val,
                    throw_err: hir::Stmt::Throw(thrown_val),
                });
                (step_ty, step_var)
            }
            Mode::AsyncGen => {
                let (ty_yield, ty_ret, ty_next) = self.async_generator_args(ret)?;
                let g_expr = name_expr(GEN, span);
                let new = e(
                    ast::ExprKind::New {
                        class: prelude_ident("AsyncGenerator", span),
                        type_args: vec![
                            ast::TypeExpr::Internal(ty_yield.to_raw(), span),
                            ast::TypeExpr::Internal(ty_ret.to_raw(), span),
                            ast::TypeExpr::Internal(ty_next.to_raw(), span),
                        ],
                        args: Vec::new(),
                    },
                    span,
                );
                self.check_stmts(ctx, &[assign(g_expr.clone(), new, span)], &mut prologue);
                fulfill = Some(if ty_ret == Ty::Undefined {
                    let v = name_expr("undefined", span);
                    (
                        None,
                        self.check_expr(ctx, &call(&g_expr, "__return", vec![v], span), None),
                    )
                } else {
                    let rv = self.hidden(ctx, "#rv", ty_ret);
                    let v = name_expr("#rv", span);
                    let x = self.check_expr(ctx, &call(&g_expr, "__return", vec![v], span), None);
                    (Some(rv), x)
                });
                let x = self.hidden(ctx, "#x", r.error_ty);
                let reason = name_expr("#x", span);
                fail = Some((
                    x,
                    self.check_expr(ctx, &call(&g_expr, "__fail", vec![reason], span), None),
                ));
                let step_ty = Ty::func(Vec::new(), Ty::Void);
                let step_var = self.hidden(ctx, STEP, step_ty);
                let init = call(&g_expr, "__init", vec![name_expr(STEP, span)], span);
                self.check_stmts(ctx, &[expr_stmt(init)], &mut epilogue);
                let g = self.check_expr(ctx, &g_expr, None);
                epilogue.push(hir::Stmt::Return(Some(g)));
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
            self_local: r.self_local,
            promise: promise_local,
            gen_resume,
            prologue,
            epilogue,
            step_var,
            step_ty,
            dispatch: self.new_label(),
        };
        f.locals = std::mem::take(&mut ctx.locals);
        if crate::resumable::try_lower_sync_async(&mut f, &glue) {
            return Some(f);
        }
        let step_id = FuncId(self.funcs.len() as u32);
        let (outer, step) = crate::resumable::lower(f, &glue, step_id);
        self.push_synth_func(crate::SynthFunc {
            name: step.name.clone(),
            params: gen.map(|_| vec![ret]).unwrap_or_default(),
            ret: Some(step.ret),
            hir: Some(step),
            this_class: None,
            class_scope: ctx.class_scope,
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
        let (yield_ty, ret_ty, next_ty) = match mode {
            Mode::Gen => match self.generator_args(declared) {
                Some(a) => a,
                None => return self.empty_function(id, declared, span),
            },
            Mode::AsyncGen => match self.async_generator_args(declared) {
                Some(a) => a,
                None => return self.empty_function(id, declared, span),
            },
            Mode::Async if infer => (Ty::Error, Ty::Error, Ty::Undefined),
            Mode::Async => match self.promise_elem(declared) {
                Some(t) => (Ty::Error, t, Ty::Undefined),
                None => return self.empty_function(id, declared, span),
            },
        };
        let mut ret_mode = if infer {
            RetMode::Infer(None)
        } else if mode == Mode::Async && ret_ty == Ty::Undefined {
            RetMode::Known(Ty::Void)
        } else {
            RetMode::Known(ret_ty)
        };
        let param_tys = self.funcs[id.0 as usize].params.clone();
        let before = self.diags.len();
        let (mut ctx, params, body, ret_ty) = loop {
            let mut ctx = self.method_ctx(this_class, class_scope, ret_mode);
            ctx.boxed_names = closure::boxed_names(fparams, &fbody.stmts);
            ctx.closure_assigned = closure::closure_assigned(&fbody.stmts);
            ctx.assigned_names = Some(crate::narrow::assigned_paths(&fbody.stmts).0);
            let mut params: Vec<LocalId> = if this_class.is_some() {
                vec![LocalId(0)]
            } else {
                Vec::new()
            };
            let mut inner_defaults: Vec<Option<Ty>> = Vec::with_capacity(fparams.len());
            for (i, (p, &ty)) in fparams.iter().zip(&param_tys).enumerate() {
                if crate::defaults::has_required_after(fparams, i) && ty != Ty::Error {
                    inner_defaults.push(Some(ty.without(Ty::Undefined)));
                    let hidden = ast::Ident {
                        name: format!("#default{i}"),
                        span: p.name.span,
                    };
                    let local = ctx.add_local(&hidden.name, ty);
                    params.push(local);
                    self.declare_local(
                        &mut ctx,
                        &hidden,
                        Binding::Local {
                            id: local,
                            mutable: true,
                        },
                    );
                } else {
                    inner_defaults.push(None);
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
            }
            ctx.scopes.push(HashMap::default());
            ctx.var_scope = ctx.scopes.len() - 1;
            self.begin_resumable(&mut ctx, mode, yield_ty, next_ty, declared);
            let mut body = Vec::new();
            self.param_defaults(&mut ctx, fparams, &inner_defaults, &mut body);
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
                Ok(_) => break (ctx, params, body, ret_ty),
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
            let ret = self.promise_of(ret_ty, span);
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
        match self.end_resumable(&mut ctx, ret_ty, f) {
            Some(f) => f,
            None => self.empty_function(id, ret, span),
        }
    }

    /// The expression evaluated when a `yield` resumes (the value passed to
    /// `next(v)`).
    fn yield_resume(&mut self, ctx: &mut FnCtx, next_ty: Ty, span: Span) -> hir::Expr {
        if next_ty == Ty::Undefined {
            return hir::Expr {
                kind: hir::ExprKind::Const(hir::Const::Undefined),
                ty: Ty::Undefined,
                span,
            };
        }
        self.temps += 1;
        let nv = format!("#nv{}", self.temps);
        let g = name_expr(GEN, span);
        let sent = member(&g, "sent", span);
        let mut ast_stmts = vec![
            stmt(
                ast::StmtKind::Let {
                    kind: ast::LetKind::Const,
                    name: ident(&nv, span),
                    ty: None,
                    init: Some(sent.clone()),
                },
                span,
            ),
            assign(sent, name_expr("undefined", span), span),
        ];
        // (Resumed without a value: `undefined`, as in JavaScript, in the
        // representation of `TNext`; the extension types, which cannot hold
        // it, throw.)
        let holds =
            next_ty.has_member(Ty::Undefined) || next_ty.is_dynamic() || next_ty == Ty::Unknown;
        if !holds && !next_ty.holds_missing() {
            let cond = e(
                ast::ExprKind::Binary {
                    op: ast::BinaryOp::Eq,
                    lhs: Box::new(name_expr(&nv, span)),
                    rhs: Box::new(name_expr("undefined", span)),
                },
                span,
            );
            let err = e(
                ast::ExprKind::New {
                    class: prelude_ident("TypeError", span),
                    type_args: Vec::new(),
                    args: vec![e(
                        ast::ExprKind::Str("generator.next() requires a value".into()),
                        span,
                    )],
                },
                span,
            );
            ast_stmts.push(stmt(
                ast::StmtKind::If {
                    cond,
                    then: Box::new(stmt(ast::StmtKind::Throw(err), span)),
                    else_: None,
                },
                span,
            ));
        }
        let mut stmts = Vec::new();
        ctx.scopes.push(HashMap::default());
        self.check_stmts(ctx, &ast_stmts, &mut stmts);
        let mut val = self.check_expr(ctx, &name_expr(&nv, span), None);
        if !holds {
            val = self.narrow_expr(val, next_ty);
        }
        ctx.scopes.pop();
        let ty = val.ty;
        hir::Expr {
            kind: hir::ExprKind::Seq {
                stmts,
                value: Box::new(val),
            },
            ty,
            span,
        }
    }

    /// `yield* gen` where `gen` is a `Generator` (or `AsyncGenerator` when
    /// `is_async`): yields each value, forwards `next(v)` when the inner
    /// generator accepts values, and evaluates to the inner generator's
    /// return value.
    #[allow(clippy::too_many_arguments)]
    fn yield_star_gen(
        &mut self,
        ctx: &mut FnCtx,
        x: hir::Expr,
        is_async: bool,
        inner_ret: Ty,
        inner_next: Ty,
        outer_next: Ty,
        span: Span,
    ) -> hir::Expr {
        let forward = inner_next != Ty::Undefined;
        let ok_next = outer_next == inner_next
            || outer_next == Ty::Error
            || inner_next == Ty::Error
            || inner_next.is_dynamic()
            || inner_next == Ty::Unknown
            || outer_next.is_dynamic()
            || outer_next.widens_to(inner_next)
            || self.upcasts_to(outer_next, inner_next)
            || (inner_next.is_union()
                && outer_next
                    .members()
                    .into_iter()
                    .all(|m| inner_next.members().contains(&m)))
            || self.structural_mismatch(outer_next, inner_next) == Some(None);
        if forward && !ok_next {
            self.error(
                codes::TYPE_MISMATCH,
                format!(
                    "`yield*` target expects `next()` values of type `{inner_next}`, but this \
                     generator receives `{outer_next}`"
                ),
                x.span,
            );
            return error_expr(span);
        }
        let mut stmts = Vec::new();
        ctx.scopes.push(HashMap::default());
        let xs = self.bind_temp(ctx, x, &mut stmts);
        self.temps += 1;
        let r = format!("#yr{}", self.temps);
        let next_call = |args: Vec<ast::Expr>| {
            let c = call(&xs, "next", args, span);
            if is_async {
                e(ast::ExprKind::Await(Box::new(c)), span)
            } else {
                c
            }
        };
        let first = stmt(
            ast::StmtKind::Let {
                kind: ast::LetKind::Let,
                name: ident(&r, span),
                ty: None,
                init: Some(next_call(Vec::new())),
            },
            span,
        );
        let r_expr = name_expr(&r, span);
        let y_expr = e(
            ast::ExprKind::Yield {
                arg: Some(Box::new(member(&r_expr, "value", span))),
                delegate: false,
            },
            span,
        );
        let loop_body = if forward {
            self.temps += 1;
            let sv = format!("#ys{}", self.temps);
            block(
                vec![
                    stmt(
                        ast::StmtKind::Let {
                            kind: ast::LetKind::Const,
                            name: ident(&sv, span),
                            ty: None,
                            init: Some(y_expr),
                        },
                        span,
                    ),
                    assign(r_expr.clone(), next_call(vec![name_expr(&sv, span)]), span),
                ],
                span,
            )
        } else {
            block(
                vec![
                    expr_stmt(y_expr),
                    assign(r_expr.clone(), next_call(Vec::new()), span),
                ],
                span,
            )
        };
        let loop_stmt = stmt(
            ast::StmtKind::While {
                cond: not(member(&r_expr, "done", span)),
                body: Box::new(loop_body),
            },
            span,
        );
        self.check_stmts(ctx, &[first, loop_stmt], &mut stmts);
        let result = self.check_expr(ctx, &member(&r_expr, "value", span), Some(inner_ret));
        let ty = result.ty;
        ctx.scopes.pop();
        hir::Expr {
            kind: hir::ExprKind::Seq {
                stmts,
                value: Box::new(result),
            },
            ty,
            span,
        }
    }

    /// `yield v` / `yield* xs`.
    pub(crate) fn check_yield(
        &mut self,
        ctx: &mut FnCtx,
        arg: Option<&ast::Expr>,
        delegate: bool,
        span: Span,
    ) -> hir::Expr {
        let Some(r) = ctx
            .resumable
            .filter(|r| matches!(r.mode, Mode::Gen | Mode::AsyncGen))
        else {
            self.error(
                codes::NOT_IMPLEMENTED,
                "`yield` is only allowed in generator functions (not in nested functions)",
                span,
            );
            return error_expr(span);
        };
        let (elem, next_ty) = (r.yield_ty, r.next_ty);
        let undefined = hir::Expr {
            kind: hir::ExprKind::Const(hir::Const::Undefined),
            ty: Ty::Undefined,
            span,
        };
        match (arg, delegate) {
            (Some(a), true) => {
                let x = self.check_expr(ctx, a, None);
                if x.ty == Ty::Error {
                    return error_expr(span);
                }
                if r.mode == Mode::AsyncGen {
                    if let Some((t2, r2, n2)) = self.async_generator_args(x.ty) {
                        if t2 != elem {
                            self.error(
                                codes::TYPE_MISMATCH,
                                format!(
                                    "`yield*` needs an iterable or generator of `{elem}`, found `{}`",
                                    x.ty
                                ),
                                a.span,
                            );
                            return error_expr(span);
                        }
                        return self.yield_star_gen(ctx, x, true, r2, n2, next_ty, span);
                    }
                }
                if let Some((t2, r2, n2)) = self.generator_args(x.ty) {
                    if t2 != elem {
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
                    return self.yield_star_gen(ctx, x, false, r2, n2, next_ty, span);
                }
                let is_async_iter = r.mode == Mode::AsyncGen
                    && (self.async_iterator_elem(x.ty, a.span).is_some()
                        || self
                            .class_index(x.ty)
                            .is_some_and(|c| self.classes[c].method("@@asyncIterator").is_some()));
                let inner = if is_async_iter {
                    if let Some(t) = self.async_iterator_elem(x.ty, a.span) {
                        Some(t)
                    } else if let Some(c) = self.class_index(x.ty) {
                        let m = self.classes[c].method("@@asyncIterator").unwrap().func;
                        let ret = self.method_ret(m, a.span);
                        self.async_iterator_elem(ret, a.span)
                    } else {
                        None
                    }
                } else {
                    self.iter_elem(x.ty, a.span)
                };
                match inner {
                    Some(t) if t == elem => {}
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
                ctx.scopes.push(HashMap::default());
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
                        is_await: is_async_iter,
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
                self.build_yield(ctx, r.mode, elem, next_ty, v, span)
            }
            (None, _) => {
                if !elem.has_member(Ty::Undefined)
                    && !elem.is_dynamic()
                    && elem != Ty::Unknown
                    && elem != Ty::Error
                {
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!("`yield` needs a value of type `{elem}`"),
                        span,
                    );
                    return error_expr(span);
                }
                let v = self.coerce(undefined, elem);
                self.build_yield(ctx, r.mode, elem, next_ty, v, span)
            }
        }
    }

    fn build_yield(
        &mut self,
        ctx: &mut FnCtx,
        mode: Mode,
        elem: Ty,
        next_ty: Ty,
        v: hir::Expr,
        span: Span,
    ) -> hir::Expr {
        self.temps += 1;
        let name = format!("#yv{}", self.temps);
        let temp = self.hidden(ctx, &name, elem);
        let g = name_expr(GEN, span);
        let store_ast = match mode {
            Mode::Gen => e(
                ast::ExprKind::Assign {
                    op: None,
                    target: Box::new(member(&g, "value", span)),
                    value: Box::new(name_expr(&name, span)),
                },
                span,
            ),
            Mode::AsyncGen => call(&g, "__yield", vec![name_expr(&name, span)], span),
            Mode::Async => unreachable!("yield in async function"),
        };
        let store = self.check_expr(ctx, &store_ast, None);
        let resume = self.yield_resume(ctx, next_ty, span);
        hir::Expr {
            kind: hir::ExprKind::Yield {
                temp: Some(temp),
                value: Some(Box::new(v)),
                store: Some(Box::new(store)),
                resume: Box::new(resume),
            },
            ty: next_ty,
            span,
        }
    }

    /// `await x`: suspends until the promise `x` is settled (a value that
    /// is not a promise is the result as it is).
    pub(crate) fn check_await(&mut self, ctx: &mut FnCtx, x: &ast::Expr, span: Span) -> hir::Expr {
        if !ctx
            .resumable
            .is_some_and(|r| matches!(r.mode, Mode::Async | Mode::AsyncGen))
        {
            self.error(
                codes::NOT_IMPLEMENTED,
                "`await` is only allowed in `async` functions and at the top level (not in \
                 nested functions)",
                span,
            );
            return self.check_expr(ctx, x, None);
        }
        let v = self.check_expr(ctx, x, None);
        if v.ty.non_null() != v.ty && self.promise_elem(v.ty.non_null()).is_some() {
            // `await p?.f()` (a promise, `null` or `undefined`): the value
            // when not a promise, as in JavaScript.
            let mut stmts = Vec::new();
            let tmp = self.bind_temp(ctx, v, &mut stmts);
            let e = |kind| ast::Expr { kind, span };
            let cond = e(ast::ExprKind::Cond {
                cond: Box::new(e(ast::ExprKind::Binary {
                    op: ast::BinaryOp::LooseEq,
                    lhs: Box::new(tmp.clone()),
                    rhs: Box::new(e(ast::ExprKind::Null)),
                })),
                then: Box::new(tmp.clone()),
                else_: Box::new(e(ast::ExprKind::Await(Box::new(tmp)))),
            });
            let r = self.check_expr(ctx, &cond, None);
            let ty = r.ty;
            return hir::Expr {
                kind: hir::ExprKind::Seq {
                    stmts,
                    value: Box::new(r),
                },
                ty,
                span,
            };
        }
        // An `unknown` or `any` value (a promise of a type not known
        // statically, or no promise): awaited as `Promise.resolve(v)`, as in
        // JavaScript.
        if v.ty.is_dynamic() {
            let ty = v.ty;
            let mut stmts = Vec::new();
            let tmp = self.bind_temp(ctx, v, &mut stmts);
            let e = |kind| ast::Expr { kind, span };
            let promise = e(ast::ExprKind::Ident(prelude_ident("Promise", span)));
            let resolved = e(ast::ExprKind::Call {
                optional: false,
                callee: Box::new(member(&promise, "resolve", span)),
                type_args: vec![ast::TypeExpr::Internal(ty.to_raw(), span)],
                args: vec![tmp],
            });
            let r = self.check_await(ctx, &resolved, span);
            let ty = r.ty;
            return hir::Expr {
                kind: hir::ExprKind::Seq {
                    stmts,
                    value: Box::new(r),
                },
                ty,
                span,
            };
        }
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
            (true, true) => Some((source, Mode::AsyncGen)),
            (true, false) => Some((source, Mode::Gen)),
            (false, true) => Some((source, Mode::Async)),
            (false, false) => None,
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
                    is_await: false,
                },
                span,
            );
        }
        self.iterate_next(iter, false, kind, name, body, span)
    }

    /// `for await (kind name of iter) body` over an async iterator:
    /// `for (let #r = await iter.next(); !#r.done; #r = await iter.next()) {
    /// const name = #r.value; body }`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn iterate_next(
        &mut self,
        iter: ast::Expr,
        is_async: bool,
        kind: ast::LetKind,
        name: &ast::Ident,
        body: &ast::Stmt,
        span: Span,
    ) -> ast::Stmt {
        self.temps += 1;
        let r = format!("#r{}", self.temps);
        let raw_next = call(&iter, "next", Vec::new(), span);
        let next = if is_async {
            e(ast::ExprKind::Await(Box::new(raw_next)), span)
        } else {
            raw_next
        };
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

    /// The type `Promise<elem>`.
    pub(crate) fn promise_of(&mut self, elem: Ty, span: Span) -> Ty {
        self.resolve_type(&ast::TypeExpr::Generic {
            name: prelude_ident("Promise", span),
            args: vec![ast::TypeExpr::Internal(elem.to_raw(), span)],
            span,
        })
    }

    /// The value type of a `Promise<T>` instance type.
    pub(crate) fn promise_elem(&self, ty: Ty) -> Option<Ty> {
        let c = self.class_index(ty)?;
        let Some(Binding::Class(template)) = self.prelude_get("Promise") else {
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
                class: prelude_ident("Promise", span),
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
                    is_generator: false,
                    span,
                })),
                span,
            )
        };
        let fulfill = callback(t, call(&p, "fulfill", vec![name_expr("#v", span)], span));
        let error = e(
            ast::ExprKind::New {
                class: prelude_ident("Error", span),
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

/// An iteration protocol: `for...of` (`[Symbol.iterator]()`) or
/// `for await...of` (`[Symbol.asyncIterator]()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Protocol {
    Sync,
    Async,
}

impl Protocol {
    fn of_method(name: &str) -> Option<Self> {
        match name {
            "@@iterator" => Some(Self::Sync),
            "@@asyncIterator" => Some(Self::Async),
            _ => None,
        }
    }
}
