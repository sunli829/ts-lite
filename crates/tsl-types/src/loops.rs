//! Loops, and jumps out of them.

use tsl_diagnostics::{
    codes,
    map::HashMap,
    names::{is_hidden_field, MemberName},
    Span,
};
use tsl_hir as hir;
use tsl_hir::{ExprKind, LabelId, Ty};
use tsl_syntax::ast;

use super::{generator, prelude, Binding, Checker, FnCtx, Label};
use crate::hir_build::{mk, seq};

/// Whether a statement contains a `break` or `continue` (conservatively, at
/// any depth, also in nested loops).
fn contains_jump(s: &ast::Stmt) -> bool {
    use ast::StmtKind as S;
    match &s.kind {
        S::Break(_) | S::Continue(_) => true,
        S::Block(b) => b.stmts.iter().any(contains_jump),
        S::If { then, else_, .. } => {
            contains_jump(then) || else_.as_deref().is_some_and(contains_jump)
        }
        S::While { body, .. }
        | S::DoWhile { body, .. }
        | S::For { body, .. }
        | S::ForOf { body, .. }
        | S::ForIn { body, .. }
        | S::Labeled { body, .. } => contains_jump(body),
        S::Switch { cases, .. } => cases.iter().any(|c| c.body.iter().any(contains_jump)),
        S::Try {
            body,
            catch,
            finally,
        } => {
            body.stmts.iter().any(contains_jump)
                || catch
                    .as_ref()
                    .is_some_and(|c| c.body.stmts.iter().any(contains_jump))
                || finally
                    .as_ref()
                    .is_some_and(|b| b.stmts.iter().any(contains_jump))
        }
        _ => false,
    }
}

/// Whether a loop body contains a `break` (conservatively, at any depth).
fn contains_break(s: &ast::Stmt) -> bool {
    use ast::StmtKind as S;
    match &s.kind {
        S::Break(_) => true,
        S::Block(b) => b.stmts.iter().any(contains_break),
        S::If { then, else_, .. } => {
            contains_break(then) || else_.as_deref().is_some_and(contains_break)
        }
        S::While { body, .. }
        | S::DoWhile { body, .. }
        | S::For { body, .. }
        | S::ForOf { body, .. }
        | S::ForIn { body, .. } => contains_break(body),
        S::Switch { cases, .. } => cases.iter().any(|c| c.body.iter().any(contains_break)),
        S::Labeled { body, .. } => contains_break(body),
        S::Try {
            body,
            catch,
            finally,
        } => {
            body.stmts.iter().any(contains_break)
                || catch
                    .as_ref()
                    .is_some_and(|c| c.body.stmts.iter().any(contains_break))
                || finally
                    .as_ref()
                    .is_some_and(|b| b.stmts.iter().any(contains_break))
        }
        _ => false,
    }
}

impl<'a> Checker<'a> {
    /// Checks `while (c) body`.
    pub(super) fn check_while(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        c: &ast::Expr,
        body: &ast::Stmt,
        labels: Vec<String>,
        out: &mut Vec<hir::Stmt>,
    ) {
        self.forget_assigned(ctx, std::slice::from_ref(stmt));
        let (t, f) = self.cond_facts(ctx, c);
        let cond = self.check_cond(ctx, c);
        let entry = ctx.narrow.clone();
        self.apply_facts(ctx, &t);
        let label = self.push_loop(ctx, labels);
        let body_ast = body;
        let body = self.check_body(ctx, body);
        ctx.labels.retain(|l| l.id != label);
        ctx.narrow = entry;
        if !contains_break(body_ast) {
            self.apply_facts(ctx, &f);
        }
        out.push(hir::Stmt::Loop {
            label,
            pre_cond: Some(cond),
            body,
            update: None,
            post_cond: None,
        });
    }

    /// Checks `for (init; cond; update) body`, giving each iteration its own
    /// copy of boxed loop variables.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_for(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        init: &Option<Box<ast::Stmt>>,
        cond: &Option<ast::Expr>,
        update: &Option<ast::Expr>,
        body: &ast::Stmt,
        labels: Vec<String>,
        out: &mut Vec<hir::Stmt>,
    ) {
        ctx.scopes.push(HashMap::default());
        let mut stmts = Vec::new();
        match init.as_deref() {
            // Several declarations (`let i = 0, j = 1`).
            Some(ast::Stmt {
                kind: ast::StmtKind::Block(b),
                ..
            }) => {
                for s in &b.stmts {
                    self.check_stmt(ctx, s, &mut stmts);
                }
            }
            Some(init) => self.check_stmt(ctx, init, &mut stmts),
            None => {}
        }
        self.forget_assigned(ctx, std::slice::from_ref(stmt));
        let facts = cond.as_ref().map(|c| self.cond_facts(ctx, c));
        let cond = cond.as_ref().map(|c| self.check_cond(ctx, c));
        let entry = ctx.narrow.clone();
        // (After the body: the condition held, for what the body does not
        // assign.)
        if let Some((t, _)) = &facts {
            self.apply_facts(ctx, t);
            self.forget_assigned(ctx, std::slice::from_ref(body));
        }
        let update = update.as_ref().map(|u| self.check_expr(ctx, u, None));
        ctx.narrow = entry.clone();
        if let Some((t, _)) = &facts {
            self.apply_facts(ctx, t);
        }
        // `let` variables of the loop captured by closures (boxed):
        // each iteration has its own, as in JavaScript. Declaring
        // a boxed local again makes a new box, so `let i = i;` runs
        // before the update (after the body and on `continue`).
        let rebox: Vec<hir::Stmt> = stmts
            .iter()
            .filter_map(|s| match s {
                hir::Stmt::Let { local, .. } if ctx.locals[local.0 as usize].boxed => {
                    let ty = ctx.locals[local.0 as usize].ty;
                    Some(hir::Stmt::Let {
                        local: *local,
                        init: hir::Expr {
                            kind: ExprKind::Load(hir::Place::Local(*local)),
                            ty,
                            span: stmt.span,
                        },
                    })
                }
                _ => None,
            })
            .collect();
        let update = if rebox.is_empty() {
            update
        } else {
            let value = update.unwrap_or(hir::Expr {
                kind: ExprKind::Const(hir::Const::Bool(false)),
                ty: Ty::Bool,
                span: stmt.span,
            });
            Some(hir::Expr {
                ty: value.ty,
                span: value.span,
                kind: ExprKind::Seq {
                    stmts: rebox,
                    value: Box::new(value),
                },
            })
        };
        let label = self.push_loop(ctx, labels);
        let body_ast = body;
        let body = self.check_body(ctx, body);
        ctx.labels.retain(|l| l.id != label);
        ctx.scopes.pop();
        ctx.narrow = entry;
        if let Some((_, f)) = &facts {
            if !contains_break(body_ast) {
                self.apply_facts(ctx, f);
            }
        }
        stmts.push(hir::Stmt::Loop {
            label,
            pre_cond: cond,
            body,
            update,
            post_cond: None,
        });
        out.push(hir::Stmt::Block(stmts));
    }

    /// Checks `for (kind name in object) body`: unrolled over the known
    /// fields, or desugared to a `for...of` over the keys.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_for_in(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        kind: &ast::LetKind,
        name: &ast::Ident,
        object: &ast::Expr,
        body: &ast::Stmt,
        labels: Vec<String>,
        out: &mut Vec<hir::Stmt>,
    ) {
        // Iterates over the keys: those of a dictionary, or the
        // field names of an object (known statically).
        let (t, _) = self.speculate(|c| c.check_expr(ctx, object, None).ty);
        let span = object.span;
        let e = |kind| ast::Expr { kind, span };
        let keys: Option<Vec<String>> = if t.dict_value().is_some() || t == Ty::Error {
            None
        } else if let Some(c) = self.class_index(t) {
            // (With an object literal's properties with getters, its
            // `get#x#fn` fields, as in JS.)
            let fields = &self.classes[c].fields;
            let accessor = |n: &str| -> Option<String> {
                let p = n.method_of()?.getter_of()?;
                Some(p.to_string())
            };
            Some(
                fields
                    .iter()
                    .filter_map(|f| {
                        if is_hidden_field(&f.name) {
                            accessor(&f.name)
                        } else {
                            Some(f.name.clone())
                        }
                    })
                    .collect(),
            )
        } else {
            // In source order for object literals (`fields_of`).
            self.fields_of(t)
                .map(|fs| fs.into_iter().map(|f| f.0).collect())
        };
        // `for (const k in o)` over an object variable with known
        // fields: the body once per field, with `k` a literal key,
        // so `o[k]` is a field access (as `O[Extract<keyof O,
        // string>]` in tsc).
        if let (Some(keys), ast::LetKind::Const, ast::ExprKind::Ident(_)) =
            (&keys, kind, &object.kind)
        {
            if labels.is_empty() && !contains_jump(body) {
                let mut stmts = Vec::new();
                for k in keys {
                    ctx.scopes.push(HashMap::default());
                    let bind = ast::Stmt {
                        kind: ast::StmtKind::Let {
                            kind: ast::LetKind::Const,
                            name: name.clone(),
                            ty: None,
                            init: Some(e(ast::ExprKind::Str(k.clone()))),
                        },
                        span: name.span,
                    };
                    self.check_stmt(ctx, &bind, &mut stmts);
                    self.check_stmt(ctx, body, &mut stmts);
                    ctx.scopes.pop();
                }
                out.push(hir::Stmt::Block(stmts));
                return;
            }
        }
        let iterable = match keys {
            Some(keys) => e(ast::ExprKind::Comma(vec![
                object.clone(),
                e(ast::ExprKind::Array(
                    keys.into_iter().map(|k| e(ast::ExprKind::Str(k))).collect(),
                )),
            ])),
            None if t.elem().is_some() => {
                let elem = t.elem().unwrap();
                let obj_hir = self.check_expr(ctx, object, None);
                let keys_hir = self.call_prelude_static_hir(
                    prelude::PreludeClass::Array,
                    "keys",
                    &[elem],
                    vec![obj_hir],
                    span,
                );
                self.bind_temp(ctx, keys_hir, out)
            }
            None if t.dict_value().is_some() => {
                let obj_hir = self.check_expr(ctx, object, None);
                let keys_hir = mk(
                    ExprKind::DictKeys(Box::new(obj_hir)),
                    Ty::array(Ty::Str),
                    span,
                );
                self.bind_temp(ctx, keys_hir, out)
            }
            // Over an `any` value: its own enumerable keys at run time
            // (`reflect.fieldNames`), as tsc / node do for any object.
            None if matches!(t, Ty::Any) => {
                let obj_hir = self.check_expr(ctx, object, None);
                let keys_hir = mk(
                    ExprKind::Intrinsic {
                        op: hir::Intrinsic::AnyKeys,
                        args: vec![obj_hir],
                    },
                    Ty::array(Ty::Str),
                    span,
                );
                self.bind_temp(ctx, keys_hir, out)
            }
            None => {
                // Over a union of object types: over the member it is
                // (`if (o.tag === "path") for (k in o) ... else ...`), see
                // `member_split`.
                if labels.is_empty() {
                    if let Some(split) = self.member_split(ctx, object) {
                        let for_in = ast::Stmt {
                            kind: ast::StmtKind::ForIn {
                                kind: *kind,
                                name: name.clone(),
                                object: object.clone(),
                                body: Box::new(body.clone()),
                            },
                            span: stmt.span,
                        };
                        let saved = ctx.narrow.clone();
                        let mut parts = Vec::new();
                        for (test, facts) in split {
                            self.apply_facts(ctx, &facts);
                            let mut stmts = Vec::new();
                            self.check_stmt(ctx, &for_in, &mut stmts);
                            ctx.narrow = saved.clone();
                            parts.push((test, stmts));
                        }
                        let (_, last) = parts.pop().expect("members");
                        let chain = parts.into_iter().rev().fold(last, |else_, (test, then)| {
                            vec![hir::Stmt::If {
                                cond: test.expect("a member's test"),
                                then,
                                else_,
                            }]
                        });
                        out.push(hir::Stmt::Block(chain));
                        return;
                    }
                }
                if t != Ty::Error {
                    self.error(
                        codes::NOT_IMPLEMENTED,
                        format!("`for...in` over `{t}` is not implemented yet"),
                        span,
                    );
                }
                return;
            }
        };
        let dict_local = match (&object.kind, t.dict_value()) {
            (ast::ExprKind::Ident(id), Some(_)) => match self.lookup(ctx, &id.name) {
                Some(Binding::Local { id, .. }) => Some(hir::Place::Local(id)),
                Some(Binding::Global { id, .. }) => Some(hir::Place::Global(id)),
                _ => None,
            },
            _ => None,
        };
        if let Some(d) = &dict_local {
            ctx.dict_keys.push((d.clone(), name.name.clone()));
        }
        ctx.pending_labels = labels;
        let desugared = ast::Stmt {
            kind: ast::StmtKind::ForOf {
                kind: *kind,
                name: name.clone(),
                iterable,
                body: Box::new(body.clone()),
                is_await: false,
            },
            span: stmt.span,
        };
        self.check_stmt(ctx, &desugared, out);
        if dict_local.is_some() {
            ctx.dict_keys.pop();
        }
    }

    /// Checks `for [await] (kind name of iterable) body`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_for_of(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        kind: &ast::LetKind,
        name: &ast::Ident,
        iterable: &ast::Expr,
        body: &ast::Stmt,
        is_await: bool,
        labels: Vec<String>,
        out: &mut Vec<hir::Stmt>,
    ) {
        self.forget_assigned(ctx, std::slice::from_ref(stmt));
        if is_await {
            self.check_for_await(ctx, stmt, kind, name, iterable, body, labels, out);
            return;
        }
        if let (ast::ExprKind::Ident(x), Some((rest, n))) = (&iterable.kind, &ctx.rest_spec) {
            if x.name == *rest {
                let n = *n;
                let lowered = self.unroll_rest_loop(n, *kind, name, body, &labels, stmt.span);
                self.check_stmt(ctx, &lowered, out);
                return;
            }
        }
        let it = self.check_expr(ctx, iterable, None);
        let it = self.template_strings_as_array(it);
        let it = self.tuple_as_array(ctx, it);
        let it = self.union_arrays_as_array(it);
        // A class or interface with `[Symbol.iterator]()`: iterate
        // over what it returns.
        {
            if self.has_method(it.ty, "@@iterator") && self.generator_elem(it.ty).is_none() {
                let span = stmt.span;
                let tmp = self.bind_temp(ctx, it, out);
                let call = ast::Expr {
                    kind: ast::ExprKind::Call {
                        optional: false,
                        callee: Box::new(ast::Expr {
                            kind: ast::ExprKind::Member {
                                object: Box::new(tmp),
                                property: ast::Ident {
                                    name: "@@iterator".into(),
                                    span,
                                },
                                optional: false,
                            },
                            span,
                        }),
                        type_args: Vec::new(),
                        args: Vec::new(),
                    },
                    span,
                };
                let iter = self.check_expr(ctx, &call, None);
                let gen = self.generator_elem(iter.ty).is_some();
                let iter = self.bind_temp(ctx, iter, out);
                let lowered = self.iterate(iter, gen, *kind, name, body, span);
                ctx.pending_labels = labels;
                self.check_stmt(ctx, &lowered, out);
                return;
            }
        }
        // An iterator with `next()` (not a generator).
        if self.generator_elem(it.ty).is_none()
            && it.ty.elem().is_none()
            && it.ty != Ty::Str
            && self
                .class_index(it.ty)
                .is_some_and(|c| self.classes[c].method("next").is_some())
        {
            let span = stmt.span;
            let iter = self.bind_temp(ctx, it, out);
            let lowered = self.iterate(iter, false, *kind, name, body, span);
            ctx.pending_labels = labels;
            self.check_stmt(ctx, &lowered, out);
            return;
        }
        // A generator: `while (#it.advance()) { const x = #it.value;
        // ... }`
        if self.generator_elem(it.ty).is_some() {
            self.check_for_of_generator(ctx, stmt, it, kind, name, body, labels, out);
            return;
        }
        // `any`: its elements (a string's characters or an array's
        // elements, found at run time) as `any` values.
        let it = match it.ty {
            Ty::Any => {
                let span = it.span;
                self.perf(
                    codes::PERF_ANY_ACCESS,
                    "`for...of` over an `any` value".into(),
                    span,
                    "give the value a type",
                );
                self.call_prelude_fn_hir(crate::prelude::PreludeFn::AnyElems, &[], vec![it], span)
            }
            _ => it,
        };
        // `never` (unreachable code): no elements.
        let it = if it.ty == Ty::Never {
            let span = it.span;
            seq(
                vec![hir::Stmt::Expr(it)],
                mk(ExprKind::ArrayLit(Vec::new()), Ty::array(Ty::Never), span),
                Ty::array(Ty::Never),
                span,
            )
        } else {
            it
        };
        let elem_ty = match it.ty {
            Ty::Error => Ty::Error,
            Ty::Str => Ty::Str,
            t => match t.elem() {
                Some(e) => e,
                None => {
                    self.error(
                        codes::NOT_ITERABLE,
                        format!("a value of type `{t}` cannot be iterated with `for...of`"),
                        iterable.span,
                    );
                    Ty::Error
                }
            },
        };
        out.push(self.for_of(ctx, labels, *kind, name, it, elem_ty, body, stmt.span));
    }

    /// Checks `for await (kind name of iterable) body`: over an async
    /// iterable, an async iterator, or a sync iterable whose elements are
    /// awaited.
    #[allow(clippy::too_many_arguments)]
    fn check_for_await(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        kind: &ast::LetKind,
        name: &ast::Ident,
        iterable: &ast::Expr,
        body: &ast::Stmt,
        labels: Vec<String>,
        out: &mut Vec<hir::Stmt>,
    ) {
        if !ctx
            .resumable
            .is_some_and(|r| matches!(r.mode, generator::Mode::Async | generator::Mode::AsyncGen))
        {
            self.error(
                codes::NOT_IMPLEMENTED,
                "`for await` is only allowed in `async` functions and at the top \
                             level (not in nested functions)",
                stmt.span,
            );
            return;
        }
        let span = stmt.span;
        let it = self.check_expr(ctx, iterable, None);
        let it = self.tuple_as_array(ctx, it);
        if it.ty == Ty::Error {
            return;
        }
        // A class or interface with `[Symbol.asyncIterator]()`
        // (other than `AsyncGenerator`, which is already an async
        // iterator).
        {
            if self.has_method(it.ty, "@@asyncIterator")
                && self.async_generator_args(it.ty).is_none()
            {
                let tmp = self.bind_temp(ctx, it, out);
                let call = ast::Expr {
                    kind: ast::ExprKind::Call {
                        optional: false,
                        callee: Box::new(ast::Expr {
                            kind: ast::ExprKind::Member {
                                object: Box::new(tmp),
                                property: ast::Ident {
                                    name: "@@asyncIterator".into(),
                                    span,
                                },
                                optional: false,
                            },
                            span,
                        }),
                        type_args: Vec::new(),
                        args: Vec::new(),
                    },
                    span,
                };
                let iter = self.check_expr(ctx, &call, None);
                let iter = self.bind_temp(ctx, iter, out);
                let lowered = self.iterate_next(iter, true, *kind, name, body, span);
                ctx.pending_labels = labels;
                self.check_stmt(ctx, &lowered, out);
                return;
            }
        }
        // `AsyncGenerator` or an async iterator with `next():
        // Promise<IteratorResult<...>>`.
        if self.async_iterator_elem(it.ty, iterable.span).is_some() {
            let iter = self.bind_temp(ctx, it, out);
            let lowered = self.iterate_next(iter, true, *kind, name, body, span);
            ctx.pending_labels = labels;
            self.check_stmt(ctx, &lowered, out);
            return;
        }
        // Sync iterable: `for (const #raw of xs) { const name =
        // await #raw; body }`.
        if self.iter_elem(it.ty, iterable.span).is_some() {
            let tmp = self.bind_temp(ctx, it, out);
            self.temps += 1;
            let raw = ast::Ident {
                name: format!("#aw_el{}", self.temps),
                span,
            };
            let bind = ast::Stmt {
                kind: ast::StmtKind::Let {
                    kind: *kind,
                    name: name.clone(),
                    ty: None,
                    init: Some(ast::Expr {
                        kind: ast::ExprKind::Await(Box::new(ast::Expr {
                            kind: ast::ExprKind::Ident(raw.clone()),
                            span,
                        })),
                        span,
                    }),
                },
                span,
            };
            let lowered = ast::Stmt {
                kind: ast::StmtKind::ForOf {
                    kind: ast::LetKind::Const,
                    name: raw,
                    iterable: tmp,
                    body: Box::new(ast::Stmt {
                        kind: ast::StmtKind::Block(ast::Block {
                            stmts: vec![bind, body.clone()].into(),
                            span,
                        }),
                        span,
                    }),
                    is_await: false,
                },
                span,
            };
            ctx.pending_labels = labels;
            self.check_stmt(ctx, &lowered, out);
            return;
        }
        self.error(
            codes::NOT_ITERABLE,
            format!(
                "a value of type `{}` cannot be iterated with `for await...of`",
                it.ty
            ),
            iterable.span,
        );
    }

    /// Checks `for...of` over a generator `it`, lowered to `try { while
    /// (#it.advance()) { const name = #it.value; body } } finally {
    /// #it.__close() }`.
    #[allow(clippy::too_many_arguments)]
    fn check_for_of_generator(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        it: hir::Expr,
        kind: &ast::LetKind,
        name: &ast::Ident,
        body: &ast::Stmt,
        labels: Vec<String>,
        out: &mut Vec<hir::Stmt>,
    ) {
        let span = stmt.span;
        let tmp = self.bind_temp(ctx, it, out);
        let call = |m: &str| ast::Expr {
            kind: ast::ExprKind::Call {
                optional: false,
                callee: Box::new(ast::Expr {
                    kind: ast::ExprKind::Member {
                        object: Box::new(tmp.clone()),
                        property: ast::Ident {
                            name: m.to_string(),
                            span,
                        },
                        optional: false,
                    },
                    span,
                }),
                type_args: Vec::new(),
                args: Vec::new(),
            },
            span,
        };
        let value = ast::Expr {
            kind: ast::ExprKind::Member {
                object: Box::new(tmp.clone()),
                property: ast::Ident {
                    name: "value".into(),
                    span,
                },
                optional: false,
            },
            span,
        };
        let first = ast::Stmt {
            kind: ast::StmtKind::Let {
                kind: *kind,
                name: name.clone(),
                ty: None,
                init: Some(value),
            },
            span,
        };
        let mut loop_stmt = ast::Stmt {
            kind: ast::StmtKind::While {
                cond: call("advance"),
                body: Box::new(ast::Stmt {
                    kind: ast::StmtKind::Block(ast::Block {
                        stmts: vec![first, body.clone()].into(),
                        span,
                    }),
                    span,
                }),
            },
            span,
        };
        for label in labels.into_iter().rev() {
            loop_stmt = ast::Stmt {
                kind: ast::StmtKind::Labeled {
                    label: ast::Ident { name: label, span },
                    body: Box::new(loop_stmt),
                },
                span,
            };
        }
        let lowered = ast::Stmt {
            kind: ast::StmtKind::Try {
                body: ast::Block {
                    stmts: vec![loop_stmt].into(),
                    span,
                },
                catch: None,
                finally: Some(ast::Block {
                    stmts: vec![ast::Stmt {
                        kind: ast::StmtKind::Expr(call("__close")),
                        span,
                    }]
                    .into(),
                    span,
                }),
            },
            span,
        };
        self.check_stmt(ctx, &lowered, out);
    }

    /// Lowers `for (const x of it) body` to an index loop:
    ///
    /// ```text
    /// { let tmp = it; let i: i32 = 0;
    ///   loop (i < length(tmp); i += step) { let x = tmp[i]; body } }
    /// ```
    ///
    /// Strings step by code point.
    #[allow(clippy::too_many_arguments)]
    fn for_of(
        &mut self,
        ctx: &mut FnCtx,
        labels: Vec<String>,
        kind: ast::LetKind,
        name: &ast::Ident,
        it: hir::Expr,
        elem_ty: Ty,
        body: &ast::Stmt,
        span: Span,
    ) -> hir::Stmt {
        use hir::{CmpOp, CompoundOp, Const, ExprKind, Place};
        let mk = |kind: ExprKind, ty: Ty| hir::Expr { kind, ty, span };
        let is_str = it.ty == Ty::Str;
        let it_ty = it.ty;
        let tmp = ctx.add_local("<iterable>", it_ty);
        let idx = ctx.add_local("<index>", Ty::I32);
        let load_tmp = || mk(ExprKind::Load(Place::Local(tmp)), it_ty);
        let load_idx = || mk(ExprKind::Load(Place::Local(idx)), Ty::I32);
        let len = if is_str {
            mk(ExprKind::StrLen(Box::new(load_tmp())), Ty::I32)
        } else {
            mk(ExprKind::ArrayLen(Box::new(load_tmp())), Ty::I32)
        };
        let cond = mk(
            ExprKind::Compare {
                op: CmpOp::Lt,
                lhs: Box::new(load_idx()),
                rhs: Box::new(len),
            },
            Ty::Bool,
        );
        let element = if is_str {
            mk(
                ExprKind::StrCodePointStr {
                    string: Box::new(load_tmp()),
                    index: Box::new(load_idx()),
                },
                Ty::Str,
            )
        } else {
            crate::expr::member::checked_elem(mk(
                ExprKind::Load(Place::Elem {
                    array: Box::new(load_tmp()),
                    index: Box::new(load_idx()),
                }),
                elem_ty,
            ))
        };
        let step = if is_str {
            mk(
                ExprKind::StrCharLen {
                    string: Box::new(load_tmp()),
                    index: Box::new(load_idx()),
                },
                Ty::I32,
            )
        } else {
            mk(ExprKind::Const(Const::I32(1)), Ty::I32)
        };
        let update = mk(
            ExprKind::CompoundAssign {
                place: Place::Local(idx),
                op: CompoundOp::Arith(hir::BinOp::Add),
                value: Box::new(step),
            },
            Ty::I32,
        );
        let label = self.push_loop(ctx, labels);
        ctx.scopes.push(HashMap::default());
        let var = ctx.add_local(&name.name, elem_ty);
        self.declare_local(
            ctx,
            name,
            Binding::Local {
                id: var,
                mutable: kind != ast::LetKind::Const,
            },
        );
        let mut stmts = vec![hir::Stmt::Let {
            local: var,
            init: element,
        }];
        stmts.extend(self.check_body(ctx, body));
        ctx.scopes.pop();
        ctx.labels.retain(|l| l.id != label);
        hir::Stmt::Block(vec![
            hir::Stmt::Let {
                local: tmp,
                init: it,
            },
            hir::Stmt::Let {
                local: idx,
                init: mk(ExprKind::Const(Const::I32(0)), Ty::I32),
            },
            hir::Stmt::Loop {
                label,
                pre_cond: Some(cond),
                body: stmts,
                update: Some(update),
                post_cond: None,
            },
        ])
    }

    /// Pushes the labels of a loop: one unnamed entry plus one per label
    /// written before it. All share the same [`LabelId`].
    pub(super) fn push_loop(&mut self, ctx: &mut FnCtx, names: Vec<String>) -> LabelId {
        let id = self.new_label();
        for name in names {
            ctx.labels.push(Label {
                name: Some(name),
                id,
                is_loop: true,
                is_switch: false,
            });
        }
        ctx.labels.push(Label {
            name: None,
            id,
            is_loop: true,
            is_switch: false,
        });
        id
    }

    pub(super) fn find_label(
        &self,
        ctx: &FnCtx,
        name: Option<&ast::Ident>,
        continue_: bool,
    ) -> Option<LabelId> {
        ctx.labels
            .iter()
            .rev()
            .find(|l| match name {
                Some(n) => l.name.as_deref() == Some(n.name.as_str()) && (!continue_ || l.is_loop),
                None => l.name.is_none() && (l.is_loop || (l.is_switch && !continue_)),
            })
            .map(|l| l.id)
    }

    pub(super) fn bad_jump(&mut self, label: Option<&ast::Ident>, what: &str, span: Span) {
        let msg = match label {
            Some(l) => format!(
                "`{what} {}` does not refer to an enclosing loop or label",
                l.name
            ),
            None => format!("`{what}` outside of a loop"),
        };
        self.error(codes::BAD_JUMP, msg, span);
    }
}
