//! Statements.

use super::{
    closure, evolve, generator, layout::object_literal_init, narrow, typeops, Binding, Checker,
    FnCtx, Label, RetMode,
};
use crate::{
    diagnostics::{codes, map::HashMap, names::LOCAL_NS, Diagnostic, Span},
    hir,
    hir::{ExprKind, LabelId, LocalId, Ty},
    syntax::ast,
    types::{
        hir_build::{error_expr, mk},
        prelude::PreludeFn,
    },
};

/// Whether a `switch` clause body cannot fall through to the next one.
fn ends_clause(stmts: &[hir::Stmt], label: LabelId) -> bool {
    match stmts.last() {
        Some(hir::Stmt::Break(l)) if *l == label => true,
        Some(hir::Stmt::Block(b)) => ends_clause(b, label) || terminates(stmts),
        _ => terminates(stmts),
    }
}

/// Whether control never continues after `stmts`: they terminate, or
/// jump with `break` / `continue` (for narrowing after an `if`).
pub(super) fn leaves(stmts: &[hir::Stmt]) -> bool {
    terminates(stmts)
        || stmts.iter().any(|s| match s {
            hir::Stmt::Break(_) | hir::Stmt::Continue(_) => true,
            hir::Stmt::Block(b) => leaves(b),
            hir::Stmt::If { then, else_, .. } => leaves(then) && leaves(else_),
            _ => false,
        })
}

/// Whether control never falls off the end of `stmts`.
/// Whether `body` ends on every path without a `return`.
pub(crate) fn only_throws(body: &[hir::Stmt]) -> bool {
    fn returns(s: &hir::Stmt) -> bool {
        let mut within = crate::types::hirwalk::stmt_parts(s).0;
        matches!(s, hir::Stmt::Return(_)) || within.any(returns)
    }
    terminates(body) && !body.iter().any(returns)
}

fn terminates(stmts: &[hir::Stmt]) -> bool {
    stmts.iter().any(stmt_terminates)
}

fn stmt_terminates(s: &hir::Stmt) -> bool {
    match s {
        hir::Stmt::Return(_) => true,
        hir::Stmt::Block(b) => terminates(b),
        hir::Stmt::Labeled { label, body } => terminates(body) && !breaks_to(body, *label),
        hir::Stmt::If { then, else_, .. } => terminates(then) && terminates(else_),
        hir::Stmt::Loop {
            label,
            pre_cond,
            body,
            ..
        } => {
            let infinite = match pre_cond {
                None => true,
                Some(c) => matches!(c.kind, hir::ExprKind::Const(hir::Const::Bool(true))),
            };
            infinite && !breaks_to(body, *label)
        }
        hir::Stmt::Expr(e) => e.ty == Ty::Never && !matches!(e.kind, hir::ExprKind::Impossible(_)),
        hir::Stmt::Throw(_) | hir::Stmt::Exhausted => true,
        hir::Stmt::Try {
            body,
            catch,
            finally,
        } => {
            finally.as_ref().is_some_and(|f| terminates(f))
                || (terminates(body) && catch.as_ref().is_none_or(|(_, c)| terminates(c)))
        }
        _ => false,
    }
}

fn breaks_to(stmts: &[hir::Stmt], label: LabelId) -> bool {
    stmts.iter().any(|s| match s {
        hir::Stmt::Break(l) => *l == label,
        hir::Stmt::Block(b) | hir::Stmt::Labeled { body: b, .. } => breaks_to(b, label),
        hir::Stmt::If { then, else_, .. } => breaks_to(then, label) || breaks_to(else_, label),
        hir::Stmt::Loop { body, .. } => breaks_to(body, label),
        hir::Stmt::Try {
            body,
            catch,
            finally,
        } => {
            breaks_to(body, label)
                || (catch.as_ref()).is_some_and(|(_, c)| breaks_to(c, label))
                || (finally.as_ref()).is_some_and(|f| breaks_to(f, label))
        }
        _ => false,
    })
}

/// The value of a variable declared without one: zero, `false`, or
/// `undefined` (for references it is never read before an assignment).
pub(crate) fn zero_value(t: Ty, span: Span) -> hir::Expr {
    let c = match t {
        Ty::I32 => hir::Const::I32(0),
        Ty::I64 => hir::Const::I64(0),
        Ty::U8 => hir::Const::U8(0),
        Ty::F32 => hir::Const::F32(0.0),
        Ty::F64 => hir::Const::F64(0.0),
        Ty::Bool => hir::Const::Bool(false),
        _ => hir::Const::Undefined,
    };
    hir::Expr {
        kind: ExprKind::Const(c),
        ty: t,
        span,
    }
}

/// Whether `v` is (or has as a conditional's branch) an object literal
/// whose properties are not those of object type `t`, required ones
/// included.
fn other_literal(v: &ast::Expr, t: Ty) -> bool {
    match &v.kind {
        ast::ExprKind::Cond { then, else_, .. } => {
            other_literal(then, t) || other_literal(else_, t)
        }
        ast::ExprKind::Object(props) => {
            let hir::TyKind::Object(fields, _) = t.kind() else {
                return false;
            };
            props
                .iter()
                .any(|(k, _)| !fields.iter().any(|f| f.0 == k.name))
                || fields.iter().any(|(n, ft)| {
                    !ft.has_member(Ty::Undefined) && !props.iter().any(|(k, _)| k.name == *n)
                })
        }
        _ => false,
    }
}

/// Whether `v` is an object literal, or one is a branch of it.
fn has_object_literal(v: &ast::Expr) -> bool {
    match &v.kind {
        ast::ExprKind::Cond { then, else_, .. } => {
            has_object_literal(then) || has_object_literal(else_)
        }
        ast::ExprKind::Object(_) => true,
        _ => false,
    }
}

/// Whether a property of object type `t` is of a literal type.
fn has_literal_types(t: Ty) -> bool {
    let hir::TyKind::Object(fields, _) = t.kind() else {
        return false;
    };
    fields
        .iter()
        .any(|f| f.1.members().iter().any(|m| m.is_literal()))
}

/// What holds in a clause of a `switch` that the cases `entries` enter, whose
/// facts are `of`: for what each says something of, one of the types.
fn entered_facts(of: &[narrow::Facts], entries: &[usize]) -> narrow::Facts {
    let last = |facts: &narrow::Facts, key: &narrow::NKey| {
        (facts.iter().rev().find(|(k, _)| k == key)).map(|(_, t)| *t)
    };
    let mut out = narrow::Facts::new();
    for (key, _) in entries.first().map_or(&[][..], |&k| &of[k][..]) {
        let types: Option<Vec<Ty>> = entries.iter().map(|&k| last(&of[k], key)).collect();
        if let Some(types) = types.filter(|_| out.iter().all(|(k, _)| k != key)) {
            let types: Vec<Ty> = types.into_iter().filter(|t| *t != Ty::Never).collect();
            let ty = match types.is_empty() {
                true => Ty::Never,
                false => Ty::union(types),
            };
            out.push((key.clone(), ty));
        }
    }
    out
}

impl<'a> Checker<'a> {
    /// Checks `using x = init` / `await using x = init` followed by `rest` in
    /// the same block: binds `const x = init`, then checks `try { rest }
    /// finally { dispose(x) }`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn check_using_chain(
        &mut self,
        ctx: &mut FnCtx,
        name: &ast::Ident,
        ty: Option<&ast::TypeExpr>,
        init: &ast::Expr,
        is_async: bool,
        span: Span,
        rest: &[ast::Stmt],
        out: &mut Vec<hir::Stmt>,
    ) {
        let decl = ast::Stmt {
            kind: ast::StmtKind::Let {
                kind: ast::LetKind::Const,
                name: name.clone(),
                ty: ty.cloned(),
                init: Some(init.clone()),
            },
            span,
        };
        self.check_stmt(ctx, &decl, out);
        let finally = self.build_dispose_block(ctx, name, is_async, span);
        let try_stmt = ast::Stmt {
            kind: ast::StmtKind::Try {
                body: ast::Block {
                    stmts: rest.to_vec().into(),
                    span,
                },
                catch: None,
                finally: Some(finally),
            },
            span,
        };
        self.check_stmt(ctx, &try_stmt, out);
    }

    fn type_has_method(&mut self, ty: Ty, name: &str) -> bool {
        if let Some(c) = self.class_index(ty) {
            return self.classes[c].method(name).is_some() || self.classes[c].field(name).is_some();
        }
        if ty.is_structural() {
            if let Some(m) = self.members_of(ty) {
                return m.methods.iter().any(|x| x.0 == name)
                    || m.fields.iter().any(|x| x.0 == name);
            }
        }
        false
    }

    pub(super) fn build_dispose_block(
        &mut self,
        ctx: &mut FnCtx,
        name: &ast::Ident,
        is_async: bool,
        span: Span,
    ) -> ast::Block {
        let res_ty = match self.resolve_name(ctx, &name.name) {
            Some(Binding::Local { id, .. }) => ctx.locals[id.0 as usize].ty,
            Some(Binding::Global { id, .. }) => self.globals[id.0 as usize].ty.unwrap_or(Ty::Error),
            _ => Ty::Error,
        };
        if res_ty == Ty::Error || res_ty == Ty::Null || res_ty == Ty::Undefined {
            return ast::Block {
                stmts: Vec::new().into(),
                span,
            };
        }
        let non_null = res_ty.non_null();
        let (method_name, do_await) = if is_async {
            if self.type_has_method(non_null, "@@asyncDispose") {
                ("@@asyncDispose", true)
            } else if self.type_has_method(non_null, "@@dispose") {
                ("@@dispose", false)
            } else {
                self.error(
                    codes::TYPE_MISMATCH,
                    format!(
                        "`await using` requires `[Symbol.asyncDispose]()` or `[Symbol.dispose]()`, \
                         not `{res_ty}`"
                    ),
                    span,
                );
                return ast::Block {
                    stmts: Vec::new().into(),
                    span,
                };
            }
        } else if self.type_has_method(non_null, "@@dispose") {
            ("@@dispose", false)
        } else {
            self.error(
                codes::TYPE_MISMATCH,
                format!("`using` requires `[Symbol.dispose]()`, not `{res_ty}`"),
                span,
            );
            return ast::Block {
                stmts: Vec::new().into(),
                span,
            };
        };
        let ex = |kind| ast::Expr { kind, span };
        let var_ref = ex(ast::ExprKind::Ident(name.clone()));
        let call = ex(ast::ExprKind::Call {
            optional: false,
            callee: Box::new(ex(ast::ExprKind::Member {
                object: Box::new(var_ref.clone()),
                property: ast::Ident {
                    name: method_name.into(),
                    span,
                },
                optional: false,
            })),
            type_args: Vec::new(),
            args: Vec::new(),
        });
        let dispose_expr = if do_await {
            ex(ast::ExprKind::Await(Box::new(call)))
        } else {
            call
        };
        let dispose_stmt = ast::Stmt {
            kind: ast::StmtKind::Expr(dispose_expr),
            span,
        };
        let stmts = if res_ty.is_nullable() {
            let not_null = ex(ast::ExprKind::Binary {
                op: ast::BinaryOp::LooseNe,
                lhs: Box::new(var_ref),
                rhs: Box::new(ex(ast::ExprKind::Null)),
            });
            vec![ast::Stmt {
                kind: ast::StmtKind::If {
                    cond: not_null,
                    then: Box::new(dispose_stmt),
                    else_: None,
                },
                span,
            }]
        } else {
            vec![dispose_stmt]
        };
        ast::Block {
            stmts: stmts.into(),
            span,
        }
    }

    /// For `switch (typeof x)` and `switch (true)`: what holds in each clause
    /// entered from its own case (in `default`: from no case), and last what
    /// does when no case matches.
    fn case_facts(
        &mut self,
        ctx: &mut FnCtx,
        disc: &ast::Expr,
        cases: &[ast::SwitchCase],
    ) -> Option<Vec<narrow::Facts>> {
        let by_type = match &disc.kind {
            ast::ExprKind::Unary {
                op: ast::UnaryOp::TypeOf,
                ..
            } => true,
            ast::ExprKind::Ident(id) if self.aliased_typeof(ctx, &id.name).is_some() => true,
            ast::ExprKind::Bool(true) => false,
            _ => return None,
        };
        let saved = (ctx.narrow.clone(), ctx.fresh.clone());
        let mut rest = narrow::Facts::new();
        let mut out = vec![narrow::Facts::new(); cases.len() + 1];
        for (k, case) in cases.iter().enumerate() {
            let Some(test) = &case.test else { continue };
            let cond = match by_type {
                true => ast::Expr {
                    kind: ast::ExprKind::Binary {
                        op: ast::BinaryOp::Eq,
                        lhs: Box::new(disc.clone()),
                        rhs: Box::new(test.clone()),
                    },
                    span: test.span,
                },
                false => test.clone(),
            };
            let (yes, no) = self.cond_facts(ctx, &cond);
            out[k] = rest.iter().cloned().chain(yes).collect();
            self.apply_facts(ctx, &no);
            rest.extend(no);
        }
        (ctx.narrow, ctx.fresh) = saved;
        for (case, facts) in cases.iter().zip(&mut out) {
            if case.test.is_none() {
                *facts = rest.clone();
            }
        }
        *out.last_mut().expect("the last") = rest;
        Some(out)
    }

    /// `switch`: the discriminant is evaluated once and compared with the
    /// case values in order (`===`) to find where to enter; clause `k` then
    /// runs when the entry is at or before it, so control falls through
    /// until a `break`, which leaves the labeled block.
    fn check_switch(
        &mut self,
        ctx: &mut FnCtx,
        disc: &ast::Expr,
        cases: &[ast::SwitchCase],
        names: Vec<String>,
        span: Span,
        out: &mut Vec<hir::Stmt>,
    ) {
        let label = self.new_label();
        for name in names {
            ctx.labels.push(Label {
                name: Some(name),
                id: label,
                is_loop: false,
                is_switch: false,
            });
        }
        ctx.labels.push(Label {
            name: None,
            id: label,
            is_loop: false,
            is_switch: true,
        });
        ctx.scopes.push(HashMap::default());
        let mut body = Vec::new();
        let d = self.check_expr(ctx, disc, None);
        let d_local = ctx.add_local("#switch", d.ty);
        let n = cases.len();
        let entry = cases.iter().position(|c| c.test.is_none()).unwrap_or(n);
        let i_local = ctx.add_local("#case", Ty::I32);
        for (name, id) in [("#switch", d_local), ("#case", i_local)] {
            ctx.scopes
                .last_mut()
                .expect("scope")
                .insert(name.to_string(), Binding::Local { id, mutable: true });
        }
        body.push(hir::Stmt::Let {
            local: d_local,
            init: d,
        });
        body.push(hir::Stmt::Let {
            local: i_local,
            init: hir::Expr {
                kind: ExprKind::Const(hir::Const::I32(entry as i32)),
                ty: Ty::I32,
                span,
            },
        });
        let e = |kind| ast::Expr { kind, span };
        let ident = |n: &str| {
            e(ast::ExprKind::Ident(ast::Ident {
                name: n.to_string(),
                span,
            }))
        };
        let number = |k: usize| {
            e(ast::ExprKind::Number {
                value: k as f64,
                is_int: true,
            })
        };
        let set_case = |k: usize| ast::Stmt {
            kind: ast::StmtKind::Expr(e(ast::ExprKind::Assign {
                op: None,
                target: Box::new(ident("#case")),
                value: Box::new(number(k)),
            })),
            span,
        };
        // if (#switch === c0) #case = 0; else if (#switch === c1) ...
        let mut chain: Option<ast::Stmt> = None;
        for (k, c) in cases.iter().enumerate().rev() {
            let Some(test) = &c.test else { continue };
            chain = Some(ast::Stmt {
                kind: ast::StmtKind::If {
                    cond: e(ast::ExprKind::Binary {
                        op: ast::BinaryOp::Eq,
                        lhs: Box::new(ident("#switch")),
                        rhs: Box::new(test.clone()),
                    }),
                    then: Box::new(set_case(k)),
                    else_: chain.map(Box::new),
                },
                span,
            });
        }
        if let Some(chain) = chain {
            self.check_stmt(ctx, &chain, &mut body);
        }
        // `switch (x.kind)` on a discriminated union: clause k is entered
        // from one of the cases 0..=k, so `x` is narrowed to the members
        // matching them (not when a `default` is among them).
        // (`switch (kind)` of a `kind` destructured from one, too.)
        let part = self.part_source(ctx, disc);
        let disc_path = match &part.as_ref().unwrap_or(disc).kind {
            ast::ExprKind::Member {
                object,
                property,
                optional: false,
            } => self
                .path_of(ctx, object)
                .filter(|(_, t)| t.is_union())
                .map(|(key, ty)| (key, ty, property.name.clone())),
            _ => None,
        };
        // `switch (x)` where `x` has literal types (`"up" | "down"`), or is
        // a `string` or `number`: in the same way, `x` is narrowed to the
        // values of the cases (as `x === "up"` narrows it).
        let lit_path = match disc_path {
            Some(_) => None,
            None => self.path_of(ctx, disc).filter(|(_, t)| {
                t.members()
                    .iter()
                    .any(|m| m.is_literal() || matches!(*m, Ty::Str | Ty::F64))
            }),
        };
        let lit_of = |c: &hir::Const| match c {
            hir::Const::Str(s) => Some(hir::Lit::Str(s.clone())),
            hir::Const::F64(x) => Some(hir::Lit::num(*x)),
            hir::Const::Bool(b) => Some(hir::Lit::Bool(*b)),
            _ => None,
        };
        // (The `default` clause is entered with the values no case has:
        // the members left, `never` when the cases cover them all, as in
        // TypeScript.)
        let tests: Vec<Option<hir::Const>> = cases
            .iter()
            .filter_map(|c| c.test.as_ref())
            .map(|t| self.const_of(ctx, t))
            .collect();
        let all_tests: Option<Vec<hir::Const>> = tests.into_iter().collect();
        let or_never = |t: Ty| if t.members().is_empty() { Ty::Never } else { t };
        let disc_rest = disc_path.as_ref().and_then(|(_, ty, prop)| {
            let mut rem = *ty;
            for v in all_tests.as_ref()? {
                rem = self.discriminate_out(rem, prop, v).unwrap_or(rem);
            }
            Some(rem)
        });
        let lit_rest = lit_path.as_ref().and_then(|(_, ty)| {
            let lits: Vec<hir::Lit> = all_tests
                .as_ref()?
                .iter()
                .map(lit_of)
                .collect::<Option<_>>()?;
            Some(narrow::without_lits(*ty, &lits))
        });
        // `switch (typeof x)` and `switch (true)`: what the conditions
        // `typeof x === "..."` say.
        let by_condition = self.case_facts(ctx, disc, cases);
        let mut entries: Vec<usize> = Vec::new();
        // (Each case entering a clause: `None` for `default`.)
        let mut entered: Vec<Option<Option<hir::Const>>> = Vec::new();
        // if (#case <= k) { clause k }
        for (k, c) in cases.iter().enumerate() {
            entered.push(c.test.as_ref().map(|t| self.const_of(ctx, t)));
            entries.push(k);
            let narrowing = disc_path.as_ref().and_then(|(key, ty, prop)| {
                let mut members = Vec::new();
                for v in &entered {
                    let Some(v) = v else {
                        members.push(disc_rest?);
                        continue;
                    };
                    let t = self.discriminate(*ty, prop, v.as_ref()?, true)?;
                    members.push(t);
                }
                let members: Vec<Ty> = members.into_iter().filter(|t| *t != Ty::Never).collect();
                Some((key.clone(), or_never(Ty::union(members))))
            });
            let narrowing = narrowing.or_else(|| {
                let (key, ty) = lit_path.as_ref()?;
                let mut members = Vec::new();
                for v in &entered {
                    let Some(v) = v else {
                        members.push(lit_rest?);
                        continue;
                    };
                    let l = lit_of(v.as_ref()?)?;
                    if ty
                        .members()
                        .iter()
                        .any(|m| Ty::lit(l.clone()).lit_within(*m))
                    {
                        members.push(Ty::lit(l));
                    }
                }
                let members: Vec<Ty> = members.into_iter().filter(|t| *t != Ty::Never).collect();
                Some((key.clone(), or_never(Ty::union(members))))
            });
            let narrowing =
                narrowing.map_or_else(Vec::new, |(key, t)| self.clause_facts(ctx, key, t));
            let narrowing = match &by_condition {
                Some(facts) => entered_facts(facts, &entries),
                None => narrowing,
            };
            let saved: Vec<_> = (narrowing.into_iter())
                .map(|(key, t)| (key.clone(), t, ctx.narrow.insert(key, t)))
                .collect();
            let clause = ast::Stmt {
                kind: ast::StmtKind::If {
                    cond: e(ast::ExprKind::Binary {
                        op: ast::BinaryOp::Le,
                        lhs: Box::new(ident("#case")),
                        rhs: Box::new(number(k)),
                    }),
                    then: Box::new(ast::Stmt {
                        kind: ast::StmtKind::Block(ast::Block {
                            stmts: c.body.clone().into(),
                            span,
                        }),
                        span,
                    }),
                    else_: None,
                },
                span,
            };
            // With a `default`, the entry is always at or before the last
            // clause, which therefore always runs.
            let clause = match clause.kind {
                ast::StmtKind::If { then, .. } if entry < n && k == n - 1 => *then,
                _ => clause,
            };
            self.check_stmt(ctx, &clause, &mut body);
            // A clause that cannot fall through: the next one is entered
            // only from its own case.
            let then = match body.last() {
                Some(hir::Stmt::If { then, .. }) => Some(&then[..]),
                Some(hir::Stmt::Block(b)) => Some(&b[..]),
                _ => None,
            };
            if then.is_some_and(|t| ends_clause(t, label)) {
                entered.clear();
                entries.clear();
            }
            // (Where the clause was not entered, what was known before it.)
            let always = entry < n && k == n - 1;
            for (key, within, old) in saved.into_iter().rev() {
                let now = ctx.narrow.remove(&key);
                let after = match (now, old) {
                    (Some(now), old) if now == within => old,
                    (now, _) if always => now,
                    (Some(now), Some(old)) => Some(Ty::union([now, old])),
                    _ => None,
                };
                if let Some(t) = after {
                    ctx.narrow.insert(key, t);
                }
            }
        }
        // Cases for every member of a discriminated union, without a
        // `default`: as in TypeScript, the end of the switch is not reached
        // unless a clause leaves it (for the types; a value outside its type
        // continues after the switch, as in JavaScript).
        if entry == n {
            let tests: Vec<Option<hir::Const>> = cases
                .iter()
                .map(|c| c.test.as_ref().and_then(|t| self.const_of(ctx, t)))
                .collect();
            let exhaustive = match (&disc_path, &lit_path) {
                (Some((_, ty, prop)), _) => ty.members().iter().all(|m| {
                    self.discriminant(*m, prop)
                        .is_some_and(|vs| vs.iter().all(|v| tests.contains(&Some(v.clone()))))
                }),
                // (Or the discriminant's type, `switch (phase())`.)
                (None, lit) => {
                    let ty = match lit {
                        Some((_, ty)) => *ty,
                        None => ctx.locals[d_local.0 as usize].ty,
                    };
                    let lits: Vec<hir::Lit> = tests.iter().flatten().filter_map(lit_of).collect();
                    ty.members().iter().all(|m| {
                        m.literals()
                            .is_some_and(|(_, vs)| vs.iter().all(|v| lits.contains(v)))
                    })
                }
            };
            let none_left = (by_condition.as_ref().and_then(|facts| facts.last()))
                .is_some_and(|rest| rest.iter().any(|(_, t)| *t == Ty::Never));
            if exhaustive || none_left {
                body.push(hir::Stmt::Exhausted);
            }
        }
        ctx.scopes.pop();
        ctx.labels.retain(|l| l.id != label);
        self.after_labeled(ctx, label, &body);
        out.push(hir::Stmt::Labeled { label, body });
    }

    pub(super) fn needs_type_or_value(&mut self, name: &ast::Ident) {
        self.error(
            codes::CANNOT_INFER,
            format!("`{}` needs a type annotation or a value", name.name),
            name.span,
        );
    }

    /// Declares the local of a `let`, `const` or `var` (in the function's
    /// scope).
    pub(crate) fn declare_let(
        &mut self,
        ctx: &mut FnCtx,
        kind: ast::LetKind,
        name: &ast::Ident,
        local: LocalId,
    ) {
        let binding = Binding::Local {
            id: local,
            mutable: kind != ast::LetKind::Const,
        };
        if kind == ast::LetKind::Var {
            ctx.var_locals.insert(local);
            let scope = ctx.var_scope.min(ctx.scopes.len() - 1);
            ctx.scopes[scope].insert(name.name.clone(), binding);
        } else {
            self.declare_local(ctx, name, binding);
        }
    }

    /// `e` as the value of a variable, a property or an element: that of a
    /// `void` call is `undefined`.
    pub(crate) fn storable(&mut self, e: hir::Expr) -> hir::Expr {
        if e.ty == Ty::Void {
            self.coerce(e, Ty::Undefined)
        } else {
            e
        }
    }

    fn check_block(&mut self, ctx: &mut FnCtx, stmts: &[ast::Stmt]) -> Vec<hir::Stmt> {
        ctx.scopes.push(HashMap::default());
        let mut out = Vec::new();
        self.check_stmts(ctx, stmts, &mut out);
        ctx.scopes.pop();
        out
    }

    /// Checks a statement used as the body of `if` / loops.
    pub(super) fn check_body(&mut self, ctx: &mut FnCtx, stmt: &ast::Stmt) -> Vec<hir::Stmt> {
        match &stmt.kind {
            ast::StmtKind::Block(b) => self.check_block(ctx, &b.stmts),
            _ => self.check_block(ctx, std::slice::from_ref(stmt)),
        }
    }

    pub(crate) fn check_stmt(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        out: &mut Vec<hir::Stmt>,
    ) {
        let labels = std::mem::take(&mut ctx.pending_labels);
        // A loop body may run after code later in the loop; a `catch` or
        // `finally` after any part of the `try`.
        if matches!(
            stmt.kind,
            ast::StmtKind::While { .. }
                | ast::StmtKind::DoWhile { .. }
                | ast::StmtKind::For { .. }
                | ast::StmtKind::ForOf { .. }
                | ast::StmtKind::ForIn { .. }
                | ast::StmtKind::Try { .. }
        ) {
            ctx.effects += 1;
        }
        match &stmt.kind {
            ast::StmtKind::Let {
                kind,
                name,
                ty,
                init,
            } => {
                // (The object of a local class's static members.)
                if let Some(ast::TypeExpr::Named(class)) = ty {
                    if class.name.starts_with(LOCAL_NS) {
                        self.note_local_type(ctx, class);
                    }
                }
                self.check_let_stmt(ctx, stmt, kind, name, ty, init, out);
            }
            ast::StmtKind::Using {
                name,
                ty,
                init,
                is_async,
            } => {
                self.check_using_chain(
                    ctx,
                    name,
                    ty.as_ref(),
                    init,
                    *is_async,
                    stmt.span,
                    &[],
                    out,
                );
            }
            ast::StmtKind::Expr(ast::Expr {
                kind: ast::ExprKind::Call { callee, args, .. },
                span,
            }) if matches!(callee.kind, ast::ExprKind::Super) => {
                self.super_call(ctx, args, *span, out);
            }
            // (`a && f()`: its value is of no use, whatever `f` gives.)
            ast::StmtKind::Expr(ast::Expr {
                kind: ast::ExprKind::Logical { op, lhs, rhs },
                span,
            }) if *op != ast::LogicalOp::Coalesce => {
                let then = ast::Stmt {
                    kind: ast::StmtKind::Expr((**rhs).clone()),
                    span: rhs.span,
                };
                match op {
                    ast::LogicalOp::And => self.check_if(ctx, lhs, &then, None, out),
                    _ => {
                        let not = ast::Expr {
                            kind: ast::ExprKind::Unary {
                                op: ast::UnaryOp::Not,
                                expr: lhs.clone(),
                            },
                            span: *span,
                        };
                        self.check_if(ctx, &not, &then, None, out);
                    }
                }
            }
            ast::StmtKind::Expr(e) => {
                let checked = self.check_expr(ctx, e, None);
                out.push(hir::Stmt::Expr(checked));
                if let ast::ExprKind::Call {
                    callee,
                    type_args,
                    args,
                    ..
                } = &e.kind
                {
                    self.apply_assertion_call(ctx, callee, type_args, args, e.span);
                }
            }
            ast::StmtKind::Return(value) => self.check_return(ctx, value.as_ref(), stmt.span, out),
            ast::StmtKind::If {
                cond: c,
                then,
                else_,
            } => {
                self.check_if(ctx, c, then, else_.as_deref(), out);
            }
            ast::StmtKind::While { cond: c, body } => {
                self.check_while(ctx, stmt, c, body, labels, out);
            }
            ast::StmtKind::DoWhile { body, cond } => {
                self.check_do_while(ctx, stmt, body, cond, labels, out);
            }
            ast::StmtKind::For {
                init,
                cond,
                update,
                body,
            } => {
                self.check_for(ctx, stmt, init, cond, update, body, labels, out);
            }
            ast::StmtKind::LetPattern {
                kind,
                pattern,
                ty,
                init,
            } => self.check_let_pattern(ctx, *kind, pattern, ty.as_ref(), init, out),
            ast::StmtKind::LocalClass { qualified, .. } => {
                if let Some(&Binding::Class(c)) = self.module_scope.get(qualified) {
                    self.bind_class_captures(ctx, c);
                }
            }
            ast::StmtKind::LocalGenericFn { name, qualified } => {
                if let Some(b) = self.module_scope.get(qualified).copied() {
                    self.declare_local(ctx, name, b);
                    if let Binding::Func(f) = b {
                        let params = self.funcs[f.0 as usize].type_params.clone();
                        self.note_typeof_params(ctx, &params);
                    }
                }
            }
            ast::StmtKind::LocalType { name, .. } => self.note_local_type(ctx, name),
            ast::StmtKind::Switch { disc, cases } => {
                self.check_switch(ctx, disc, cases, labels, stmt.span, out);
            }
            ast::StmtKind::ForIn {
                kind,
                name,
                object,
                body,
            } => {
                self.check_for_in(ctx, stmt, kind, name, object, body, labels, out);
            }
            ast::StmtKind::Break(label) => match self.find_label(ctx, label.as_ref(), false) {
                Some(id) => {
                    self.note_jump(ctx, id, false);
                    out.push(hir::Stmt::Break(id));
                }
                None => self.bad_jump(label.as_ref(), "break", stmt.span),
            },
            ast::StmtKind::Continue(label) => match self.find_label(ctx, label.as_ref(), true) {
                Some(id) => {
                    self.note_jump(ctx, id, true);
                    out.push(hir::Stmt::Continue(id));
                }
                None => self.bad_jump(label.as_ref(), "continue", stmt.span),
            },
            ast::StmtKind::Block(b) => {
                let stmts = self.check_block(ctx, &b.stmts);
                out.push(hir::Stmt::Block(stmts));
            }
            ast::StmtKind::Labeled { label, body } => {
                self.check_labeled(ctx, label, body, labels, out);
            }
            ast::StmtKind::ForOf {
                kind,
                name,
                iterable,
                body,
                is_await,
            } => {
                self.check_for_of(
                    ctx, stmt, kind, name, iterable, body, *is_await, labels, out,
                );
            }
            ast::StmtKind::Function(f) => self.check_nested_fn(ctx, f, out),
            ast::StmtKind::Throw(e) => {
                let x = self.check_expr(ctx, e, None);
                let is_error = match (self.error_class(), self.class_index(x.ty)) {
                    (Some(err), Some(c)) => self.is_subclass(c, err),
                    (None, _) => true,
                    _ => x.ty == Ty::Error,
                };
                // (What is thrown is an `Error`: one that holds any other
                // value, which `catch` gives.)
                let thrown = match is_error {
                    true => x,
                    false => self.call_prelude_fn_hir(PreludeFn::Thrown, &[], vec![x], e.span),
                };
                out.push(hir::Stmt::Throw(thrown));
            }
            ast::StmtKind::Try {
                body,
                catch,
                finally,
            } => {
                self.check_try(ctx, stmt, body, catch, finally, out);
            }
            ast::StmtKind::Empty => {}
        }
    }

    /// Checks `let` / `const` / `var name: T = init`.
    #[allow(clippy::too_many_arguments)]
    fn check_let_stmt(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        kind: &ast::LetKind,
        name: &ast::Ident,
        ty: &Option<ast::TypeExpr>,
        init: &Option<ast::Expr>,
        out: &mut Vec<hir::Stmt>,
    ) {
        let mut declared = ty.as_ref().map(|t| self.resolve_type_in(ctx, t));
        let evolving = evolve::evolving_decl(stmt);
        if let Some(at) = evolving {
            declared = self.evolving_type(ctx, at, init.is_none());
        }
        // A second `var` of the same name assigns.
        if *kind == ast::LetKind::Var {
            let existing = ctx.scopes[ctx.var_scope].get(&name.name).copied();
            if let Some(Binding::Local { id, .. }) = existing {
                if ctx.var_locals.contains(&id) {
                    if let Some(init) = init {
                        let t = ctx.locals[id.0 as usize].ty;
                        let value = self.check_expr_coerce(ctx, init, t);
                        self.forget_local(ctx, id);
                        ctx.narrow
                            .remove(&narrow::NKey::Unassigned(evolve::Slot::Local(id)));
                        out.push(hir::Stmt::Expr(hir::Expr {
                            kind: ExprKind::Assign {
                                place: hir::Place::Local(id),
                                value: Box::new(value),
                            },
                            ty: t,
                            span: stmt.span,
                        }));
                    }
                    return;
                }
            }
        }
        let Some(init) = init else {
            // `let x: T;`: may not be read until assigned.
            let Some(t) = declared else {
                self.needs_type_or_value(name);
                return;
            };
            // (`let x!: T;`: `undefined` until assigned, read as `T`, as in
            // TypeScript.)
            // (So is a `var` without a type.)
            let definite = matches!(ty, Some(ast::TypeExpr::Generic { name: d, .. })
                if d.name == ast::DEFINITE_TYPE)
                || (*kind == ast::LetKind::Var && ty.is_none());
            let local = ctx.add_local(&name.name, t);
            ctx.note_written(local, ty.as_ref(), t);
            if let (Some(at), true) = (evolving, ctx.probing) {
                ctx.evolving.push((evolve::Slot::Local(local), at));
            }
            // (A type with `undefined` starts as `undefined`, as in
            // TypeScript: `let x: string | undefined; x ?? d`.)
            // (Nor are `any` and `unknown` ones checked: they start so too.)
            if !t.has_member(Ty::Undefined) && !t.is_dynamic() && !definite {
                ctx.narrow.insert(
                    narrow::NKey::Unassigned(evolve::Slot::Local(local)),
                    Ty::Never,
                );
            }
            self.declare_let(ctx, *kind, name, local);
            out.push(hir::Stmt::Let {
                local,
                init: self.missing_value(t, name.span),
            });
            return;
        };
        // A closure in the initializer refers to the variable
        // (`const t = setInterval(() => clearInterval(t))`): it is
        // declared (boxed) first, then assigned.
        if closure::refers_in_closure(&name.name, init) {
            if let Some(t) = declared.or_else(|| self.self_referring_type(ctx, name, init)) {
                let local = ctx.add_local(&name.name, t);
                ctx.note_written(local, ty.as_ref(), t);
                self.declare_let(ctx, *kind, name, local);
                out.push(hir::Stmt::Let {
                    local,
                    init: self.missing_value(t, name.span),
                });
                let value = self.check_expr_coerce(ctx, init, t);
                out.push(hir::Stmt::Expr(hir::Expr {
                    kind: ExprKind::Assign {
                        place: hir::Place::Local(local),
                        value: Box::new(value),
                    },
                    ty: t,
                    span: stmt.span,
                }));
                return;
            }
        }
        // An object literal constant created in the layout of the interface
        // it is used as (see `literal_layouts`).
        let literal = (*kind == ast::LetKind::Const && ty.is_none())
            .then(|| object_literal_init(init))
            .flatten();
        let mut init = init;
        if let (Some(lit), None) = (literal, declared) {
            if let Some(t) = self.layout_hint(stmt.span) {
                declared = Some(t);
                init = lit;
            }
        }
        let mut init_ty = None;
        let value = match declared {
            Some(t) => {
                let e = self.check_expr_for(ctx, init, t);
                init_ty = Some(e.ty);
                self.coerce_value(ctx, e, t)
            }
            None => {
                // (Not for temporaries, e.g. of destructuring.)
                self.keep_literals = *kind == ast::LetKind::Const && !name.name.starts_with('#');
                let e = self.check_expr(ctx, init, None);

                self.storable(e)
            }
        };
        let local = ctx.add_local(&name.name, value.ty);
        ctx.note_written(local, ty.as_ref(), value.ty);
        if let Some(lit) = literal {
            ctx.literal_locals.insert(local, stmt.span);
            self.note_literal_spreads(stmt.span, Some(lit));
        }
        if let (Some(at), true) = (evolving, ctx.probing) {
            ctx.evolving.push((evolve::Slot::Local(local), at));
        }
        if let Some(it) = init_ty {
            // `let x: T | null = new T()` narrows `x` to `T` (if closures
            // assign it, it may have changed by any call).
            if let Some(n) = self.declared_narrowing(it, value.ty) {
                let key = match ctx.assigned.by_closure(&name.name) {
                    true => narrow::NKey::Assumed(local),
                    false => narrow::NKey::Local(local),
                };
                ctx.narrow.insert(key, n);
            }
        }
        if *kind == ast::LetKind::Const {
            if let Some(c) = self.const_of(ctx, init) {
                ctx.const_locals.insert(local, c);
            }
            if matches!(
                init.kind,
                ast::ExprKind::Logical { .. }
                    | ast::ExprKind::Binary { .. }
                    | ast::ExprKind::Unary {
                        op: ast::UnaryOp::Not | ast::UnaryOp::TypeOf,
                        ..
                    }
                    | ast::ExprKind::InstanceOf { .. }
                    | ast::ExprKind::Chain(..)
            ) {
                ctx.cond_aliases.insert(local, init.clone());
            }
            if let ast::ExprKind::Lambda(lam) = &init.kind {
                if let Some(pred) = self.resolve_predicate(&lam.params, lam.ret.as_ref()) {
                    ctx.local_predicates.insert(local, pred);
                }
            }
        }
        self.declare_let(ctx, *kind, name, local);
        out.push(hir::Stmt::Let { local, init: value });
    }

    /// Checks `if (c) then else else_`, merging the narrowing of both branches.
    fn check_if(
        &mut self,
        ctx: &mut FnCtx,
        c: &ast::Expr,
        then: &ast::Stmt,
        else_: Option<&ast::Stmt>,
        out: &mut Vec<hir::Stmt>,
    ) {
        let (t, f) = self.cond_facts(ctx, c);
        let cond = self.check_cond(ctx, c);
        // `if (__isType<U>(x))` (a constant in each instance of a generic
        // body): only the branch taken is checked, as each instance's other
        // branch may not type-check (`v.value` of an untyped `Promise`).
        let is_type_call = matches!(&c.kind, ast::ExprKind::Call { callee, .. }
            if matches!(&callee.kind, ast::ExprKind::Ident(id) if id.name == "__isType"));
        let known = match &cond.kind {
            hir::ExprKind::Seq { value, .. } if is_type_call => match value.kind {
                hir::ExprKind::Const(hir::Const::Bool(b)) => Some(b),
                _ => None,
            },
            _ => None,
        };
        if let Some(b) = known {
            let taken = if b { Some(then) } else { else_ };
            let body = match taken {
                Some(s) => self.check_body(ctx, s),
                None => Vec::new(),
            };
            // (Inline: the branch's locals are resolved already.)
            out.push(hir::Stmt::Expr(cond));
            out.extend(body);
            return;
        }
        let saved = ctx.narrow.clone();
        self.apply_facts(ctx, &t);
        let then = self.check_body(ctx, then);
        let then_state = (!leaves(&then)).then(|| ctx.narrow.clone());
        ctx.narrow = saved;
        self.apply_facts(ctx, &f);
        let else_ = match else_ {
            Some(e) => self.check_body(ctx, e),
            None => Vec::new(),
        };
        let else_state = (!leaves(&else_)).then(|| ctx.narrow.clone());
        ctx.narrow = self.meet(then_state, else_state).unwrap_or_default();
        // (What one branch found may have changed in the other.)
        ctx.effects += 1;
        out.push(hir::Stmt::If { cond, then, else_ });
    }

    /// Checks `label: body` (a labeled loop or a labeled block).
    fn check_labeled(
        &mut self,
        ctx: &mut FnCtx,
        label: &ast::Ident,
        body: &ast::Stmt,
        labels: Vec<String>,
        out: &mut Vec<hir::Stmt>,
    ) {
        let is_loop = matches!(
            body.kind,
            ast::StmtKind::While { .. }
                | ast::StmtKind::DoWhile { .. }
                | ast::StmtKind::For { .. }
                | ast::StmtKind::ForOf { .. }
                | ast::StmtKind::ForIn { .. }
                | ast::StmtKind::Labeled { .. }
        );
        if is_loop {
            let mut labels = labels;
            labels.push(label.name.clone());
            ctx.pending_labels = labels;
            self.check_stmt(ctx, body, out);
        } else {
            let id = self.new_label();
            ctx.labels.push(Label {
                name: Some(label.name.clone()),
                id,
                is_loop: false,
                is_switch: false,
            });
            let body = self.check_body(ctx, body);
            ctx.labels.pop();
            self.after_labeled(ctx, id, &body);
            out.push(hir::Stmt::Labeled { label: id, body });
        }
    }

    /// Checks `try body catch finally`.
    fn check_try(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        body: &ast::Block,
        catch: &Option<ast::CatchClause>,
        finally: &Option<ast::Block>,
        out: &mut Vec<hir::Stmt>,
    ) {
        self.forget_assigned(ctx, std::slice::from_ref(stmt));
        let entry = ctx.narrow.clone();
        let body = self.check_block(ctx, &body.stmts);
        let body_state = (!leaves(&body)).then(|| ctx.narrow.clone());
        ctx.narrow = entry.clone();
        let catch = catch
            .as_ref()
            .map(|ast::CatchClause { param, body: block }| {
                ctx.scopes.push(HashMap::default());
                let mut stmts = Vec::new();
                let local = (param.as_ref())
                    .map(|(name, ty)| self.catch_variable(ctx, name, ty.as_ref(), &mut stmts));
                stmts.extend(self.check_block(ctx, &block.stmts));
                ctx.scopes.pop();
                (local, stmts)
            });
        let catch_state = match &catch {
            Some((_, stmts)) => (!leaves(stmts)).then(|| ctx.narrow.clone()),
            None => None,
        };
        let completes = self.meet(body_state, catch_state);
        ctx.narrow = entry;
        let checked = finally.as_ref().map(|b| self.check_block(ctx, &b.stmts));
        match (completes, finally) {
            (Some(state), Some(block)) => self.after_finally(ctx, state, block),
            (Some(state), None) => ctx.narrow = state,
            (None, _) => {}
        }
        ctx.effects += 1;
        let finally = checked;
        out.push(hir::Stmt::Try {
            body,
            catch,
            finally,
        });
    }

    /// Declares the variable of a `catch` clause, `any` unless it is declared
    /// `unknown` (in the prelude, where only errors are thrown, an `Error`):
    /// `out` sets it to what was thrown. The variable the error is caught in.
    fn catch_variable(
        &mut self,
        ctx: &mut FnCtx,
        name: &ast::Ident,
        ty: Option<&ast::TypeExpr>,
        out: &mut Vec<hir::Stmt>,
    ) -> hir::LocalId {
        let err_ty = (self.error_class()).map_or(Ty::Error, |c| self.classes[c].ty);
        let undeclared = match self.in_prelude(name.span) {
            true => err_ty,
            false => Ty::Any,
        };
        let declared = ty.map_or(undeclared, |t| self.resolve_type(t));
        let caught = ctx.add_local(&name.name, err_ty);
        let mut id = caught;
        if matches!(declared, Ty::Any | Ty::Unknown) {
            id = ctx.add_local(&name.name, declared);
            let error = mk(ExprKind::Load(hir::Place::Local(caught)), err_ty, name.span);
            let value = self.call_prelude_fn_hir(PreludeFn::Caught, &[], vec![error], name.span);
            let init = self.coerce(value, declared);
            out.push(hir::Stmt::Let { local: id, init });
        } else if declared != err_ty && declared != Ty::Error {
            self.error(
                codes::TYPE_MISMATCH,
                "a catch variable is of type `any` or `unknown`",
                ty.map_or(name.span, ast::TypeExpr::span),
            );
        }
        self.declare_local(ctx, name, Binding::Local { id, mutable: true });
        caught
    }

    /// The built-in `Error` class.
    pub(crate) fn error_class(&self) -> Option<usize> {
        match self.prelude_get("Error").as_ref() {
            Some(Binding::Class(c)) => Some(*c),
            _ => None,
        }
    }

    pub(super) fn error_classes(&self) -> Option<hir::ErrorClasses> {
        let class = |name: &str| match self.prelude_get(name).as_ref() {
            Some(Binding::Class(c)) => Some(hir::ClassId(*c as u32)),
            _ => None,
        };
        Some(hir::ErrorClasses {
            error: class("Error")?,
            type_error: class("TypeError")?,
            range_error: class("RangeError")?,
            syntax_error: class("SyntaxError")?,
        })
    }

    /// Drops narrowing facts about paths assigned in `stmts` (before a
    /// loop, whose body may run again after the assignments).
    pub(super) fn forget_assigned(&mut self, ctx: &mut FnCtx, stmts: &[ast::Stmt]) {
        let (locals, fields) = narrow::assigned_paths(stmts);
        let mut ids = Vec::new();
        let mut globals = Vec::new();
        for name in &locals {
            match self.lookup(ctx, name) {
                Some(Binding::Local { id, .. }) => ids.push(id),
                Some(Binding::Global { id, .. }) => globals.push(id),
                // (Of `declare global`.)
                None => self.forget_field(ctx, name),
                _ => {}
            }
        }
        for id in ids {
            self.forget_local(ctx, id);
        }
        for g in globals {
            self.forget_global(ctx, g);
        }
        for f in &fields {
            if f == narrow::ANY_ELEMENT {
                self.forget_elements(ctx);
            } else {
                self.forget_field(ctx, f);
            }
        }
    }

    /// `super(args)` as a statement of a derived class constructor.
    fn super_call(
        &mut self,
        ctx: &mut FnCtx,
        args: &[ast::Expr],
        span: Span,
        out: &mut Vec<hir::Stmt>,
    ) {
        let top_level = ctx.in_ctor && ctx.scopes.len() == ctx.ctor_body_depth;
        let parent = ctx.this_class.and_then(|c| self.classes[c].parent);
        let (Some(parent), true, Some(setup)) = (parent, top_level, ctx.pending_setup.take())
        else {
            let msg = if ctx.in_ctor && parent.is_some() && top_level {
                "`super(...)` is called more than once"
            } else {
                "`super(...)` can only be called at the top level of a derived class constructor"
            };
            self.error(codes::SUPER, msg, span);
            return;
        };
        let parent_ctor = self.classes[parent].ctor;
        let this_expr = hir::Expr {
            kind: hir::ExprKind::Load(hir::Place::Local(LocalId(0))),
            ty: self.classes[parent].ty,
            span,
        };
        if self.overloads.contains_key(&parent_ctor) {
            let call = self.overload_call_with(
                ctx,
                crate::types::overload::OverloadTarget::Super { this: this_expr },
                parent_ctor,
                "super",
                args,
                span,
            );
            out.push(hir::Stmt::Expr(call));
            out.extend(setup);
            return;
        }
        let (func, given) = self.finish_call(ctx, "super", parent_ctor, args, Vec::new(), span);
        let mut hargs = vec![this_expr];
        hargs.extend(given);
        out.push(hir::Stmt::Expr(hir::Expr {
            kind: hir::ExprKind::Call { func, args: hargs },
            ty: Ty::Void,
            span,
        }));
        out.extend(setup);
    }

    /// With an inferred return type: a `return` of type `t` where `prev`
    /// was inferred so far.
    pub(super) fn widen_ret(&mut self, ctx: &mut FnCtx, prev: Ty, t: Ty) {
        // (Object types with different properties: one, see
        // `normalized_objects`.)
        let new =
            typeops::normalized_objects(prev, t).unwrap_or_else(|| typeops::common_type(prev, t));
        if new != prev {
            ctx.ret = RetMode::Infer(Some(new));
            ctx.ret_widened = true;
        }
    }

    /// The return type after checking a body: `Ok` when the body is done,
    /// `Err` with the type to check it again with, when an inferred type
    /// was widened (returns of different types, or a path that returns
    /// nothing: `T | undefined`, as in TypeScript). A known type that
    /// includes `undefined` may be left without a `return`.
    pub(super) fn finish_ret(
        &mut self,
        ctx: &FnCtx,
        body: &mut Vec<hir::Stmt>,
        name: &str,
        span: Span,
    ) -> Result<Ty, Ty> {
        if let (RetMode::Infer(None), Some(at)) = (&ctx.ret, ctx.ret_empty_array) {
            // Only `return []`: nothing gives its element type.
            self.diags.push(
                Diagnostic::error(
                    codes::CANNOT_INFER,
                    "cannot infer the element type of an empty array",
                )
                .with_span(at)
                .with_help("add a return type annotation"),
            );
            return Ok(Ty::Error);
        }
        let (ret, inferred) = match ctx.ret {
            RetMode::Known(t) => (t, false),
            RetMode::Infer(t) => (t.unwrap_or(Ty::Void), true),
        };
        let open = !matches!(ret, Ty::Void | Ty::Error | Ty::Never) && !terminates(body);
        if inferred && (ctx.ret_widened || open) {
            return Err(if open {
                typeops::common_type(ret, Ty::Undefined)
            } else {
                ret
            });
        }
        if open {
            if ret == Ty::Unknown || ret == Ty::Any || ret.has_member(Ty::Undefined) {
                let u = hir::Expr {
                    kind: ExprKind::Const(hir::Const::Undefined),
                    ty: Ty::Undefined,
                    span,
                };
                body.push(hir::Stmt::Return(Some(self.coerce(u, ret))));
            } else {
                self.error(
                    codes::MISSING_RETURN,
                    format!("function `{name}` must return a value of type `{ret}` on every path"),
                    span,
                );
            }
        }
        Ok(ret)
    }

    /// The value `v` a lambda returns as a `boolean`. (Of an `any`, whether
    /// it is true, as what calls it asks: `(x) => x.count`.)
    pub(crate) fn check_condition_result(&mut self, ctx: &mut FnCtx, v: &ast::Expr) -> hir::Expr {
        let e = self.check_expr_for(ctx, v, Ty::Bool);
        self.note_any_use(v.span, e.ty, Ty::Bool);
        if !e.ty.is_dynamic() {
            return self.coerce(e, Ty::Bool);
        }
        let span = e.span;
        self.call_prelude_fn_hir(PreludeFn::AsCondition, &[], vec![e], span)
    }

    fn check_return(
        &mut self,
        ctx: &mut FnCtx,
        value: Option<&ast::Expr>,
        span: Span,
        out: &mut Vec<hir::Stmt>,
    ) {
        if ctx.is_init {
            self.error(codes::BAD_JUMP, "`return` outside of a function", span);
            return;
        }
        let mode = ctx.resumable.map(|r| r.mode);
        let is_async = matches!(
            mode,
            Some(generator::Mode::Async | generator::Mode::AsyncGen)
        );
        if let Some(v) = value.filter(|_| is_async) {
            let (t, _) = self.speculate(|c| c.check_expr(ctx, v, None).ty);
            let mut kinds = t.members().into_iter();
            if t.is_dynamic() || kinds.any(|m| self.promise_elem(m).is_some()) {
                let given = mode == Some(generator::Mode::Async);
                if given && self.return_promise(ctx, v, span, out) {
                    return;
                }
                // (Of another type: awaited, and what it gives converted. An
                // async generator awaits what it returns.)
                let awaited = ast::Expr {
                    kind: ast::ExprKind::Await(Box::new(v.clone())),
                    span: v.span,
                };
                return self.check_returned(ctx, Some(&awaited), span, out);
            }
        }
        self.forget_given(ctx, span, out);
        self.check_returned(ctx, value, span, out);
    }

    /// `return value`, no promise in an async function.
    fn check_returned(
        &mut self,
        ctx: &mut FnCtx,
        value: Option<&ast::Expr>,
        span: Span,
        out: &mut Vec<hir::Stmt>,
    ) {
        match (&ctx.ret, value) {
            (RetMode::Known(Ty::Void), Some(v)) => {
                let e = self.check_expr(ctx, v, None);
                // (`undefined` too, as TypeScript allows: `return void f()`.)
                // (`any` too: it is assignable to everything.)
                if !matches!(
                    e.ty,
                    Ty::Void | Ty::Undefined | Ty::Error | Ty::Never | Ty::Any
                ) && !ctx.void_from_context
                {
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!(
                            "this function returns `void`, but a `{}` is returned here",
                            e.ty
                        ),
                        v.span,
                    );
                }
                out.push(hir::Stmt::Expr(e));
                out.push(hir::Stmt::Return(None));
            }
            (RetMode::Known(t), Some(v)) => {
                let t = *t;
                let e = match ctx.is_lambda && t == Ty::Bool {
                    true => self.check_condition_result(ctx, v),
                    false => self.check_expr_coerce(ctx, v, t),
                };
                out.push(hir::Stmt::Return(Some(e)));
            }
            // (`return;` gives `undefined`, which `unknown` and `any` take,
            // as in TypeScript: a callback typed `(k) => unknown`.)
            (RetMode::Known(t), None)
                if t.has_member(Ty::Undefined) || matches!(*t, Ty::Unknown | Ty::Any) =>
            {
                let t = *t;
                let u = hir::Expr {
                    kind: ExprKind::Const(hir::Const::Undefined),
                    ty: Ty::Undefined,
                    span,
                };
                out.push(hir::Stmt::Return(Some(self.coerce(u, t))));
            }
            (RetMode::Known(t), None) => {
                if !matches!(*t, Ty::Void | Ty::Error) {
                    let t = *t;
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!("a value of type `{t}` must be returned"),
                        span,
                    );
                }
                out.push(hir::Stmt::Return(None));
            }
            (RetMode::Infer(prev), Some(v)) => {
                let e = match *prev {
                    Some(Ty::Void) => {
                        // `return;` before: `T | undefined`.
                        let e = self.check_expr(ctx, v, None);
                        if !matches!(e.ty, Ty::Void | Ty::Error) {
                            self.widen_ret(ctx, Ty::Undefined, e.ty);
                        }
                        e
                    }
                    Some(t) => {
                        // (An object type returned before says nothing of
                        // an object literal of other properties returned
                        // now, also as a branch of a conditional.)
                        let other = other_literal(v, t);
                        // (One whose literal types may differ, `{ tone:
                        // "muted" as const }` after `{ tone: "primary" as
                        // const }`, is of its own type: checked with `t`
                        // first, functions in it would be checked twice.)
                        let own = other || has_literal_types(t) && has_object_literal(v);
                        // (`o.name ?? "none"` of an `any` value is one too.)
                        let either = matches!(
                            v.kind,
                            ast::ExprKind::Logical { .. } | ast::ExprKind::Cond { .. }
                        );
                        let any = either
                            && t != Ty::Any
                            && self.speculate(|c| c.check_expr(ctx, v, None).ty).0 == Ty::Any;
                        let before = self.diags.len();
                        let mut e = if own || any {
                            self.check_expr(ctx, v, None)
                        } else {
                            self.check_expr_for(ctx, v, t)
                        };
                        // (One of the same properties whose values are of
                        // other types: its own type.)
                        if !own && !any && self.has_errors_since(before) && has_object_literal(v) {
                            let (own, d) = self.speculate(|c| c.check_expr(ctx, v, None));
                            if !d.has_errors() && own.ty != Ty::Error {
                                self.diags.truncate(before);
                                self.diags.extend(d);
                                e = own;
                            }
                        }
                        let mark = self.diags.len();
                        let y = self.coerce(e.clone(), t);
                        // (Such a literal widens the type even when it
                        // would convert: its other properties are read.)
                        let widens = other
                            && e.ty != t
                            && typeops::normalized_objects(t, e.ty).is_some_and(|n| n != t)
                            || e.ty == Ty::Any && t != Ty::Any;
                        if (self.diags.len() == mark || e.ty == Ty::Void) && !widens {
                            y
                        } else {
                            // Another type: the return type is the
                            // common type (checked again, see
                            // `finish_ret`).
                            self.diags.truncate(mark);
                            self.widen_ret(ctx, t, e.ty);
                            e
                        }
                    }
                    None if matches!(&v.kind, ast::ExprKind::Array(items) if items.is_empty()) => {
                        // `return []` first: typed by the other returns
                        // (checked again with their type, see
                        // `finish_ret`; `never[]` in TypeScript, which
                        // the other array types absorb).
                        ctx.ret_empty_array.get_or_insert(v.span);
                        ctx.ret_widened = true;
                        out.push(hir::Stmt::Return(Some(error_expr(v.span))));
                        return;
                    }
                    None => {
                        // (As in TypeScript, a union of literals returned is
                        // the return type: `b ? "a" : "b"`; one literal
                        // widens.)
                        self.keep_literal_unions = true;
                        let e = self.check_expr(ctx, v, None);
                        ctx.ret = RetMode::Infer(Some(e.ty));
                        e
                    }
                };
                if e.ty == Ty::Void {
                    out.push(hir::Stmt::Expr(e));
                    out.push(hir::Stmt::Return(None));
                } else {
                    out.push(hir::Stmt::Return(Some(e)));
                }
            }
            (RetMode::Infer(prev), None) => {
                match *prev {
                    None => ctx.ret = RetMode::Infer(Some(Ty::Void)),
                    Some(Ty::Void | Ty::Error) => {}
                    Some(t) => self.widen_ret(ctx, t, Ty::Undefined),
                }
                out.push(hir::Stmt::Return(None));
            }
        }
    }
}
