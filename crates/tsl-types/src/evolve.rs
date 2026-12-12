//! Evolving arrays: `const a = [];` without a type annotation.
//!
//! As in TypeScript, the element type comes from what is later put into
//! the array: `a.push(x)`, `a.unshift(x)`, `a[i] = x` and `a = [...]`
//! (the common type of all of them, see `typeops::common_type`). The
//! statements from the declaration to the end of its block are checked
//! twice. The first pass (a *probe*, on a copy of the function's state)
//! starts the array as `never[]` and widens its element type at each of
//! these writes; its code and errors inside the probed statements are
//! discarded. The second pass checks the statements again with the
//! learned type as if it had been written as an annotation. One probe
//! covers all evolving arrays declared in the probed statements, including
//! nested blocks; functions inside them run their own probes.
//!
//! Unlike TypeScript, a read sees the final element type even before the
//! later writes (TypeScript narrows the type at each point). An array
//! nothing is put into is an error.

use tsl_diagnostics::Span;
use tsl_hir::{GlobalId, LocalId, Ty};
use tsl_syntax::ast;

use crate::{Binding, Checker, FnCtx};

/// A variable holding an evolving array.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    Local(LocalId),
    Global(GlobalId),
}

/// Whether `stmt` declares an evolving array: `let a = [];` without a
/// type annotation, or an evolving variable: `let x;` (its type is the
/// common type of the values assigned to it). The span identifies it.
pub(crate) fn evolving_decl(stmt: &ast::Stmt) -> Option<Span> {
    match &stmt.kind {
        ast::StmtKind::Let {
            ty: None,
            init: None,
            name,
            ..
        } => Some(name.span),
        ast::StmtKind::Let {
            ty: None,
            init: Some(init),
            ..
        } => match &init.kind {
            ast::ExprKind::Array(items) if items.is_empty() => Some(init.span),
            _ => None,
        },
        _ => None,
    }
}

/// The span covered by `stmts`.
fn range(stmts: &[ast::Stmt]) -> Option<Span> {
    Some(stmts.first()?.span.to(stmts.last()?.span))
}

impl Checker<'_> {
    /// Checks a statement list, probing evolving arrays first.
    pub(crate) fn check_stmts(
        &mut self,
        ctx: &mut FnCtx,
        stmts: &[ast::Stmt],
        out: &mut Vec<crate::hir::Stmt>,
    ) {
        // Function declarations are hoisted.
        let reordered: Vec<ast::Stmt>;
        let stmts = match crate::closure::hoist_order(stmts) {
            Some(order) => {
                reordered = order.into_iter().map(|i| stmts[i].clone()).collect();
                &reordered[..]
            }
            None => stmts,
        };
        for (i, s) in stmts.iter().enumerate() {
            if let ast::StmtKind::Using {
                name,
                ty,
                init,
                is_async,
            } = &s.kind
            {
                self.check_using_chain(
                    ctx,
                    name,
                    ty.as_ref(),
                    init,
                    *is_async,
                    s.span,
                    &stmts[i + 1..],
                    out,
                );
                return;
            }
            if let Some(at) = evolving_decl(s) {
                if !ctx.probing && !ctx.evolved.contains_key(&at) {
                    self.probe(ctx, range(&stmts[i..]), |this, ctx| {
                        let mut scratch = Vec::new();
                        for s in &stmts[i..] {
                            this.check_stmt(ctx, s, &mut scratch);
                        }
                    });
                }
            }
            self.check_stmt(ctx, s, out);
        }
    }

    /// Runs the first pass `check` over the statements in `probed` on a
    /// copy of `ctx`, and records the element types it found in
    /// `ctx.evolved`.
    pub(crate) fn probe(
        &mut self,
        ctx: &mut FnCtx,
        probed: Option<Span>,
        check: impl FnOnce(&mut Self, &mut FnCtx),
    ) {
        let mut copy = ctx.clone();
        copy.probing = true;
        copy.evolving.clear();
        let globals: Vec<(Option<Ty>, bool)> =
            self.globals.iter().map(|g| (g.ty, g.maybe_unset)).collect();
        let (temps, before) = (self.temps, self.diags.len());
        let funcs_before: Vec<(crate::CheckState, Option<Ty>)> =
            self.funcs.iter().map(|f| (f.state, f.ret)).collect();
        check(self, &mut copy);
        // Functions checked during the probe saw its provisional types:
        // they are checked again later (their diagnostics then).
        for (i, (state, ret)) in funcs_before.into_iter().enumerate() {
            if state == crate::CheckState::Pending && self.funcs[i].state != state {
                if let Some(span) = self.funcs[i].hir.as_ref().map(|h| h.span) {
                    self.drop_diags(before, Some(span));
                }
                let f = &mut self.funcs[i];
                f.state = crate::CheckState::Pending;
                f.ret = ret;
                f.hir = None;
            }
        }
        for &(slot, at) in &copy.evolving {
            let ty = match slot {
                Slot::Local(id) => Some(copy.locals[id.0 as usize].ty),
                Slot::Global(id) => self.globals[id.0 as usize].ty,
            };
            if let Some(ty) = ty.filter(|t| *t != Ty::Never && t.elem() != Some(Ty::Never)) {
                ctx.evolved.insert(at, ty);
            }
        }
        for (g, (ty, unset)) in self.globals.iter_mut().zip(globals) {
            g.ty = ty;
            g.maybe_unset = unset;
        }
        self.temps = temps;
        // Errors inside the statements are reported by the second pass.
        self.drop_diags(before, probed);
    }

    /// Drops the diagnostics added since `before` that are inside `range`
    /// (those of a first pass whose code is checked again); others (in
    /// generic instances it created) stay.
    pub(crate) fn drop_diags(&mut self, before: usize, range: Option<Span>) {
        let mut i = 0;
        self.diags.retain(|d| {
            i += 1;
            i <= before
                || match (d.span, range) {
                    (Some(s), Some(r)) => s.file != r.file || s.end <= r.start || s.start >= r.end,
                    _ => true,
                }
        });
    }

    /// The type of an evolving array or variable (`scalar`) identified by
    /// `at`: the learned type, `never[]` / `never` while probing, or `None`
    /// (not evolving).
    pub(crate) fn evolving_type(&mut self, ctx: &mut FnCtx, at: Span, scalar: bool) -> Option<Ty> {
        match ctx.evolved.remove(&at) {
            Some(t) => Some(t),
            None if ctx.probing && scalar => Some(Ty::Never),
            None if ctx.probing => Some(Ty::array(Ty::Never)),
            None => None,
        }
    }

    /// While probing: widens the element type of an evolving array that
    /// `e` puts values into.
    pub(crate) fn evolve(&mut self, ctx: &mut FnCtx, e: &ast::Expr) {
        // The target variable, and the values: elements, or whole arrays
        // (`true`).
        let (target, values): (&ast::Expr, Vec<(&ast::Expr, bool)>) = match &e.kind {
            ast::ExprKind::Call { callee, args, .. } => match &callee.kind {
                ast::ExprKind::Member {
                    object, property, ..
                } if property.name == "push" || property.name == "unshift" => (
                    object,
                    args.iter()
                        .map(|a| match &a.kind {
                            ast::ExprKind::Spread(inner) => (&**inner, true),
                            _ => (a, false),
                        })
                        .collect(),
                ),
                _ => return,
            },
            ast::ExprKind::Assign {
                op: None,
                target,
                value,
            } => match &target.kind {
                ast::ExprKind::Index { object, .. } => (object, vec![(&**value, false)]),
                _ => (target, vec![(&**value, true)]),
            },
            _ => return,
        };
        let ast::ExprKind::Ident(name) = &target.kind else {
            return;
        };
        let slot = match self.lookup(ctx, &name.name) {
            Some(Binding::Local { id, .. }) => Slot::Local(id),
            Some(Binding::Global { id, .. }) => Slot::Global(id),
            _ => return,
        };
        if !ctx.evolving.iter().any(|(s, _)| *s == slot) {
            return;
        }
        let current = match slot {
            Slot::Local(id) => ctx.locals[id.0 as usize].ty,
            Slot::Global(id) => self.globals[id.0 as usize].ty.unwrap_or(Ty::Error),
        };
        let Some(mut elem) = current.elem() else {
            // `let x;`: widened by assignments.
            let mut ty = current;
            for (v, whole) in values {
                if !whole {
                    continue;
                }
                let t = self.check_expr(ctx, v, None).ty;
                if t.is_value() {
                    ty = if ty == Ty::Never {
                        t
                    } else {
                        crate::typeops::common_type(ty, t)
                    };
                }
            }
            if ty != Ty::Error {
                match slot {
                    Slot::Local(id) => ctx.locals[id.0 as usize].ty = ty,
                    Slot::Global(id) => self.globals[id.0 as usize].ty = Some(ty),
                }
            }
            return;
        };
        for (v, whole) in values {
            let t = self.check_expr(ctx, v, None).ty;
            let t = if whole {
                match t.elem().or_else(|| crate::typeops::tuple_union(t)) {
                    Some(x) => x,
                    None => continue,
                }
            } else {
                t
            };
            if t.is_value() {
                elem = crate::typeops::common_type(elem, t);
            }
        }
        if elem == Ty::Error {
            return;
        }
        match slot {
            Slot::Local(id) => ctx.locals[id.0 as usize].ty = Ty::array(elem),
            Slot::Global(id) => self.globals[id.0 as usize].ty = Some(Ty::array(elem)),
        }
    }
}
