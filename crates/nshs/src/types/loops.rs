//! Loops, and jumps out of them.

use super::{flow::Pass, generator, prelude, Binding, Checker, FnCtx, Label};
use crate::{
    diagnostics::{
        codes,
        map::HashMap,
        names::{is_hidden_field, MemberName},
        Span,
    },
    hir,
    hir::{ExprKind, LabelId, Ty},
    syntax::{
        ast,
        visit::{self, VisitMut},
    },
    types::hir_build::{mk, seq},
};

/// Ends the name of the variable that is the key of a `for...in` where it
/// is an index.
pub(crate) const OWN_KEY: &str = "#own";

/// Makes the indices `x[name]` of a loop's body `x[own]`.
struct OwnKeyUses<'a> {
    name: &'a str,
    own: String,
    /// Whether the body declares another `name`.
    declared: bool,
    found: bool,
}

impl OwnKeyUses<'_> {
    fn declare(&mut self, name: &ast::Ident) {
        self.declared |= name.name == self.name;
    }
}

impl VisitMut for OwnKeyUses<'_> {
    fn visit_expr(&mut self, e: &mut ast::Expr) {
        if let ast::ExprKind::Index { index, .. } = &mut e.kind {
            if let ast::ExprKind::Ident(k) = &mut index.kind {
                if k.name == self.name {
                    k.name.clone_from(&self.own);
                    self.found = true;
                }
            }
        }
        visit::walk_expr(self, e);
    }

    fn visit_stmt(&mut self, s: &mut ast::Stmt) {
        use ast::StmtKind as S;
        match &s.kind {
            S::Let { name, .. }
            | S::Using { name, .. }
            | S::ForIn { name, .. }
            | S::ForOf { name, .. } => self.declare(name),
            _ => {}
        }
        visit::walk_stmt(self, s);
    }

    fn visit_param(&mut self, p: &mut ast::Param) {
        self.declare(&p.name);
        visit::walk_param(self, p);
    }

    fn visit_pattern(&mut self, p: &mut ast::Pattern) {
        p.each_name(&mut |name| self.declare(name));
        visit::walk_pattern(self, p);
    }
}

/// Whether a loop's condition assigns nothing itself.
fn assigns_nothing(cond: &ast::Expr) -> bool {
    let stmt = ast::Stmt {
        kind: ast::StmtKind::Expr(cond.clone()),
        span: cond.span,
    };
    let (names, properties) = crate::types::narrow::assigned_paths(&[stmt]);
    names.is_empty() && properties.is_empty()
}

impl<'a> Checker<'a> {
    /// The type of the elements of a value of the union type `ty`, all of
    /// whose members have some, when an array holds them as an `any[]` does.
    fn union_elem(&mut self, ty: Ty, span: Span) -> Option<Ty> {
        if !ty.is_union() || ty.elem().is_some() {
            return None;
        }
        let elems = (ty.members().into_iter())
            .map(|m| match m {
                Ty::Str => Some(Ty::Str),
                m => m.elem().or_else(|| self.iter_elem(m, span)),
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Ty::union(elems)).filter(|e| e.is_reference())
    }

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
        let ends_at_start = assigns_nothing(c);
        let checked = self.check_repeated(ctx, stmt, |this, ctx| {
            let (t, f) = this.cond_facts(ctx, c);
            let cond = this.check_cond(ctx, c);
            let ends = this.ends(ctx, &cond, &f);
            this.apply_facts(ctx, &t);
            let label = this.push_loop(ctx, labels.clone());
            let body = this.check_body(ctx, body);
            ctx.labels.retain(|l| l.id != label);
            Pass {
                again: this.end_of_body(ctx, label, &body),
                ends,
                ends_at_start,
                left: this.left_by_break(ctx, label),
                value: hir::Stmt::Loop {
                    label,
                    pre_cond: Some(cond),
                    body,
                    update: None,
                    post_cond: None,
                },
            }
        });
        out.push(checked);
    }

    /// Checks `do body while (c)`.
    pub(super) fn check_do_while(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        body: &ast::Stmt,
        c: &ast::Expr,
        labels: Vec<String>,
        out: &mut Vec<hir::Stmt>,
    ) {
        let checked = self.check_repeated(ctx, stmt, |this, ctx| {
            let label = this.push_loop(ctx, labels.clone());
            let body = this.check_body(ctx, body);
            ctx.labels.retain(|l| l.id != label);
            let end = this.end_of_body(ctx, label, &body);
            let completes = end.is_some();
            if let Some(end) = end {
                ctx.narrow = end;
            }
            let (t, f) = this.cond_facts(ctx, c);
            let cond = this.check_cond(ctx, c);
            let ends = this.ends(ctx, &cond, &f).filter(|_| completes);
            this.apply_facts(ctx, &t);
            Pass {
                again: completes.then(|| ctx.narrow.clone()),
                ends,
                ends_at_start: false,
                left: this.left_by_break(ctx, label),
                value: hir::Stmt::Loop {
                    label,
                    pre_cond: None,
                    body,
                    update: None,
                    post_cond: Some(Box::new(cond)),
                },
            }
        });
        out.push(checked);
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
        let inits = match init.as_deref() {
            // Several declarations (`let i = 0, j = 1`).
            Some(ast::Stmt {
                kind: ast::StmtKind::Block(b),
                ..
            }) => &b.stmts[..],
            Some(init) => std::slice::from_ref(init),
            None => &[],
        };
        // (`for (let m; (m = next()) !== null; )`.)
        for s in inits {
            self.probe_evolving(ctx, s, std::slice::from_ref(stmt));
        }
        ctx.scopes.push(HashMap::default());
        let mut stmts = Vec::new();
        for s in inits {
            self.check_stmt(ctx, s, &mut stmts);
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
        let ends_at_start = cond.as_ref().is_none_or(assigns_nothing);
        let checked = self.check_repeated(ctx, stmt, |this, ctx| {
            let facts = cond.as_ref().map(|c| this.cond_facts(ctx, c));
            let cond = cond.as_ref().map(|c| this.check_cond(ctx, c));
            let ends = match (&cond, &facts) {
                (Some(cond), Some((_, f))) => this.ends(ctx, cond, f),
                _ => None,
            };
            if let Some((t, _)) = &facts {
                this.apply_facts(ctx, t);
            }
            let label = this.push_loop(ctx, labels.clone());
            let body = this.check_body(ctx, body);
            ctx.labels.retain(|l| l.id != label);
            let end = this.end_of_body(ctx, label, &body);
            let completes = end.is_some();
            if let Some(end) = end {
                ctx.narrow = end;
            }
            let update = update.as_ref().map(|u| this.check_expr(ctx, u, None));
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
                        stmts: rebox.clone(),
                        value: Box::new(value),
                    },
                })
            };
            Pass {
                again: completes.then(|| ctx.narrow.clone()),
                ends,
                ends_at_start,
                left: this.left_by_break(ctx, label),
                value: hir::Stmt::Loop {
                    label,
                    pre_cond: cond,
                    body,
                    update: update.map(Box::new),
                    post_cond: None,
                },
            }
        });
        ctx.scopes.pop();
        stmts.push(checked);
        out.push(hir::Stmt::Block(stmts));
    }

    /// The own enumerable keys of `object`, found at run time.
    fn keys_by_name(&mut self, ctx: &mut FnCtx, object: &ast::Expr) -> hir::Expr {
        let value = self.check_expr(ctx, object, None);
        let args = vec![self.coerce(value, Ty::Any)];
        let op = hir::Intrinsic::AnyKeys;
        mk(
            ExprKind::Intrinsic { op, args },
            Ty::array(Ty::Str),
            object.span,
        )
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
        // (An enum's object has the names of its numbers too, which its type
        // does not say.)
        let is_enum = matches!(&object.kind, ast::ExprKind::Ident(id)
            if matches!(self.lookup(ctx, &id.name), Some(Binding::Enum(_))));
        // (The `name` of an error is one of its own once it is set.)
        let error = |c| self.known_error(c).is_some();
        if is_enum || self.class_index(t).is_some_and(error) {
            let ident = |name: &str| ast::Ident {
                name: name.into(),
                span,
            };
            let callee = e(ast::ExprKind::Member {
                object: Box::new(e(ast::ExprKind::Ident(ident("Object")))),
                property: ident("keys"),
                optional: false,
            });
            let keys = e(ast::ExprKind::Call {
                optional: false,
                callee: Box::new(callee),
                type_args: Vec::new(),
                args: vec![object.clone()],
            });
            self.check_for_of(ctx, stmt, kind, name, &keys, body, false, labels, out);
            return;
        }
        let by_name = t.dict_value().is_some() || self.index_type(t).is_some();
        let keys: Option<Vec<String>> = if by_name || t == Ty::Error {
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
                    .filter(|f| !self.is_internal(f))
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
            // In source order for object literals.
            let methods = self.interface_methods(t);
            self.static_fields(t).map(|mut keys| {
                keys.extend(methods);
                self.in_source_order(t, &mut keys, |n| n);
                keys
            })
        };
        let keys = keys.map(|mut keys| {
            keys.retain(|k| !crate::diagnostics::names::is_symbol(k));
            keys
        });
        // Over an object with known fields: the names it has, in its order.
        // `o[k]` in the body is one of those fields (as `O[Extract<keyof O,
        // string>]` in tsc): there the name is of the type of their names.
        let known = keys
            .as_ref()
            .filter(|k| !k.is_empty() && *kind == ast::LetKind::Const);
        let mut own_body = None;
        if let Some(known) = known {
            let mut uses = OwnKeyUses {
                name: &name.name,
                own: format!("{}{OWN_KEY}", name.name),
                declared: false,
                found: false,
            };
            let mut body = body.clone();
            uses.visit_stmt(&mut body);
            if uses.found && !uses.declared {
                let lits = known.iter().cloned().map(hir::Lit::Str).collect();
                let of = ast::TypeExpr::Internal(Ty::literal(Ty::Str, lits).to_raw(), span);
                let bind = ast::StmtKind::Let {
                    kind: ast::LetKind::Const,
                    name: ast::Ident {
                        name: uses.own,
                        span,
                    },
                    ty: None,
                    init: Some(e(ast::ExprKind::As {
                        expr: Box::new(e(ast::ExprKind::Ident(name.clone()))),
                        ty: of,
                    })),
                };
                let bind = ast::Stmt { kind: bind, span };
                let block = ast::Block {
                    span: body.span,
                    stmts: vec![bind, body].into(),
                };
                own_body = Some(ast::Stmt {
                    span: block.span,
                    kind: ast::StmtKind::Block(block),
                });
            }
        }
        let body = own_body.as_ref().unwrap_or(body);
        let iterable = match keys {
            Some(_) => {
                let keys = self.keys_by_name(ctx, object);
                self.bind_temp(ctx, keys, out)
            }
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
                let value = t.dict_value().expect("a dictionary type");
                let by_name = self.entry_fn(prelude::PreludeFn::EntryKeys, value, span);
                let dict = Box::new(obj_hir);
                let keys_hir = mk(
                    ExprKind::DictKeys { dict, by_name },
                    Ty::array(Ty::Str),
                    span,
                );
                self.bind_temp(ctx, keys_hir, out)
            }
            // Over an `any` value: its own enumerable keys at run time
            // (`reflect.fieldNames`), as tsc / node do for any object.
            // (Not run.)
            None if t == Ty::Never => {
                let value = self.check_expr(ctx, object, None);
                out.push(hir::Stmt::Expr(value));
                return;
            }
            None if matches!(t, Ty::Any) => {
                let keys = self.keys_by_name(ctx, object);
                self.bind_temp(ctx, keys, out)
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
                // (Over others, a dictionary or an array among them: as `any`.)
                if t == Ty::Error || !t.members().iter().all(|m| m.is_reference()) {
                    if t != Ty::Error {
                        self.error(
                            codes::NOT_IMPLEMENTED,
                            format!("`for...in` over `{t}` is not implemented yet"),
                            span,
                        );
                    }
                    return;
                }
                let keys = self.keys_by_name(ctx, object);
                self.bind_temp(ctx, keys, out)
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
        let it = self.tuple_as_array(ctx, it);
        let it = self.union_arrays_as_array(it);
        let it = self.as_one_array(it);
        let it = match self.union_values(ctx, it, false, stmt.span) {
            Ok(values) | Err(values) => values,
        };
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
                let closes = self.closing(iter.ty);
                let iter = self.bind_temp(ctx, iter, out);
                let lowered = self.iterate(iter, gen, closes, *kind, name, body, labels, span);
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
            let closes = self.closing(it.ty);
            let iter = self.bind_temp(ctx, it, out);
            let lowered = self.iterate(iter, false, closes, *kind, name, body, labels, span);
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
        if it.ty == Ty::Any {
            let span = it.span;
            self.perf(
                codes::PERF_ANY_ACCESS,
                "`for...of` over an `any` value".into(),
                span,
                "give the value a type",
            );
            let values = crate::types::prelude::PreludeFn::AnyValues;
            let it = self.call_prelude_fn_hir(values, &[Ty::Any], vec![it], span);
            self.check_for_of_generator(ctx, stmt, it, kind, name, body, labels, out);
            return;
        }
        // (One of several kinds of arrays, strings, sets...)
        let it = match self.union_elem(it.ty, it.span) {
            Some(elem) => {
                let span = it.span;
                let any = self.coerce(it, Ty::Any);
                let elems = self.call_prelude_fn_hir(
                    crate::types::prelude::PreludeFn::AnyElems,
                    &[],
                    vec![any],
                    span,
                );
                seq(Vec::new(), elems, Ty::array(elem), span)
            }
            None => it,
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
        out.push(self.for_of(ctx, labels, *kind, name, it, elem_ty, body, stmt));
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
        let it = match self.union_values(ctx, it, true, span) {
            Ok(values) | Err(values) => values,
        };
        let it = match it.ty {
            Ty::Any => {
                let elems = crate::types::prelude::PreludeFn::AnyAsyncElems;
                self.call_prelude_fn_hir(elems, &[Ty::Any], vec![it], iterable.span)
            }
            _ => it,
        };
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
                let closes = self.closing(iter.ty);
                let iter = self.bind_temp(ctx, iter, out);
                let lowered =
                    self.iterate_next(iter, true, closes, *kind, name, body, labels, span);
                self.check_stmt(ctx, &lowered, out);
                return;
            }
        }
        // `AsyncGenerator` or an async iterator with `next():
        // Promise<IteratorResult<...>>`.
        if self.async_iterator_elem(it.ty, iterable.span).is_some() {
            let closes = self.closing(it.ty);
            let iter = self.bind_temp(ctx, it, out);
            let lowered = self.iterate_next(iter, true, closes, *kind, name, body, labels, span);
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
        let loop_stmt = ast::Stmt {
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
        let loop_stmt = generator::labeled(loop_stmt, labels);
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
        stmt: &ast::Stmt,
    ) -> hir::Stmt {
        let span = stmt.span;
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
            crate::types::expr::member::checked_elem(mk(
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
        let (label, stmts) = self.check_repeated(ctx, stmt, |this, ctx| {
            let ends = Some(ctx.narrow.clone());
            let label = this.push_loop(ctx, labels.clone());
            ctx.scopes.push(HashMap::default());
            let var = ctx.add_local(&name.name, elem_ty);
            if it.ty.is_match() {
                ctx.narrow
                    .insert(crate::types::narrow::NKey::Assumed(var), Ty::Str);
            }
            this.declare_local(
                ctx,
                name,
                Binding::Local {
                    id: var,
                    mutable: kind != ast::LetKind::Const,
                },
            );
            let mut stmts = vec![hir::Stmt::Let {
                local: var,
                init: element.clone(),
            }];
            stmts.extend(this.check_body(ctx, body));
            ctx.scopes.pop();
            ctx.labels.retain(|l| l.id != label);
            Pass {
                again: this.end_of_body(ctx, label, &stmts),
                ends,
                ends_at_start: true,
                left: this.left_by_break(ctx, label),
                value: (label, stmts),
            }
        });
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
                update: Some(Box::new(update)),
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
