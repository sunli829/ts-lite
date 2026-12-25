//! Versions of functions with a rest parameter for a number of arguments.
//!
//! A call `f(a, b, c)` of `function f(...xs: T[])` normally puts the
//! arguments into a new array. When the rest parameter is only iterated
//! with `for (... of xs)` and read as `xs.length` (`FnDecl::rest_unrollable`),
//! the call instead goes to a version of `f` with one parameter per
//! argument, where each such loop is unrolled into one copy of its body per
//! argument and `xs.length` is the number of arguments. The version is
//! small enough to be inlined for few arguments, so `Math.max(a, b)` costs
//! two comparisons instead of an allocation and a loop.
//!
//! The version has the same type as `f` (the arguments are checked against
//! the element type and the return type is `f`'s), so it is invisible to
//! type checking.

use tsl_diagnostics::{Severity, Span};
use tsl_hir::{self as hir, FuncId};
use tsl_syntax::ast;

use crate::{CheckState, Checker, FnCtx, FuncInfo, FuncSource};

/// The most rest arguments a version is made for.
const MAX_REST_ARGS: usize = 8;

impl Checker<'_> {
    /// The version of `id` for the arguments `args`, if there can be one.
    pub(crate) fn rest_spec_for(&mut self, id: FuncId, args: &[ast::Expr]) -> Option<FuncId> {
        let spread = args
            .iter()
            .any(|a| matches!(a.kind, ast::ExprKind::Spread(_)));
        self.rest_spec_n(id, args.len(), spread)
    }

    /// [`Self::rest_spec_for`] a call with `n_args` arguments (`spread`:
    /// some is a spread).
    pub(crate) fn rest_spec_n(
        &mut self,
        id: FuncId,
        n_args: usize,
        spread: bool,
    ) -> Option<FuncId> {
        let info = &self.funcs[id.0 as usize];
        let FuncSource::Function(item) = info.source else {
            return None;
        };
        // Generic templates are not called; their instances are.
        if !info.type_params.is_empty() || info.this_class.is_some() {
            return None;
        }
        let ast::Item::Function(decl) = &self.module.items[item] else {
            return None;
        };
        if !decl.rest_unrollable {
            return None;
        }
        let fixed = decl.params.len() - 1;
        if decl.params[..fixed]
            .iter()
            .any(|p| p.optional || p.default.is_some())
            || spread
            || n_args < fixed
            || n_args - fixed > MAX_REST_ARGS
        {
            return None;
        }
        let n = n_args - fixed;
        if let Some(&spec) = self.rest_specs.get(&(id, n)) {
            // A version being checked calls itself: use `id`.
            return spec.filter(|s| self.funcs[s.0 as usize].state == CheckState::Done);
        }
        // The version needs `id`'s return type.
        self.ensure_checked(id, None);
        let info = &self.funcs[id.0 as usize];
        let (Some(ret), CheckState::Done) = (info.ret, info.state) else {
            return None;
        };
        let elem = match info.params.last().map(|t| t.kind()) {
            Some(hir::TyKind::Array(e)) => e,
            _ => return None,
        };
        let mut params = info.params[..fixed].to_vec();
        params.extend(std::iter::repeat_n(elem, n));
        let spec = FuncId(self.funcs.len() as u32);
        let span = decl.span;
        self.funcs.push(FuncInfo {
            name: info.name.clone(),
            source: info.source,
            params,
            ret: Some(ret),
            state: CheckState::Pending,
            hir: None,
            exported: false,
            this_class: None,
            class_scope: info.class_scope,
            type_params: Vec::new(),
            type_args: info.type_args.clone(),
        });
        self.rest_arity.insert(spec, n);
        self.rest_specs.insert((id, n), Some(spec));
        // `id`'s body has been checked already: drop the diagnostics of
        // checking it again (but not those of other functions checked on
        // the way), and do without the version if it has errors.
        let before = self.diags.len();
        self.ensure_checked(spec, None);
        let inside = |s: Option<Span>| {
            s.is_some_and(|s| s.file == span.file && s.start >= span.start && s.end <= span.end)
        };
        let failed = self
            .diags
            .iter()
            .skip(before)
            .any(|d| d.severity == Severity::Error && inside(d.span));
        self.drop_diags(before, Some(span));
        if failed || self.funcs[spec.0 as usize].state != CheckState::Done {
            self.rest_specs.insert((id, n), None);
            return None;
        }
        Some(spec)
    }

    /// In a version for `n` rest arguments: `for (kind name of xs) body`
    /// unrolled, where `labels` are the loop's own labels.
    pub(crate) fn unroll_rest_loop(
        &mut self,
        n: usize,
        kind: ast::LetKind,
        name: &ast::Ident,
        body: &ast::Stmt,
        labels: &[String],
        span: Span,
    ) -> ast::Stmt {
        self.temps += 1;
        let t = self.temps;
        let ident = |name: String| ast::Ident { name, span };
        let out = format!("#unroll{t}");
        let copies = (0..n)
            .map(|k| {
                let next = format!("#unroll{t}_{k}");
                let jumps = Jumps {
                    labels,
                    out: &out,
                    next: &next,
                };
                let bind = ast::Stmt {
                    kind: ast::StmtKind::Let {
                        kind,
                        name: name.clone(),
                        ty: None,
                        init: Some(ast::Expr {
                            kind: ast::ExprKind::Ident(ident(format!("#rest{k}"))),
                            span: name.span,
                        }),
                    },
                    span,
                };
                labeled(
                    ident(next.clone()),
                    vec![bind, jumps.stmt(body, true, true)],
                    span,
                )
            })
            .collect();
        labeled(ident(out), copies, span)
    }

    /// `xs.length` in a version for a number of rest arguments, where `xs`
    /// is the rest parameter.
    pub(crate) fn rest_length(ctx: &FnCtx, object: &ast::Expr, property: &str) -> Option<usize> {
        let (name, n) = ctx.rest_spec.as_ref()?;
        match &object.kind {
            ast::ExprKind::Ident(x) if x.name == *name && property == "length" => Some(*n),
            _ => None,
        }
    }
}

fn labeled(label: ast::Ident, stmts: Vec<ast::Stmt>, span: Span) -> ast::Stmt {
    ast::Stmt {
        kind: ast::StmtKind::Labeled {
            label,
            body: Box::new(ast::Stmt {
                kind: ast::StmtKind::Block(ast::Block {
                    stmts: stmts.into(),
                    span,
                }),
                span,
            }),
        },
        span,
    }
}

/// Rewrites the jumps out of one copy of an unrolled loop's body: `break`
/// leaves the whole loop (`out`) and `continue` goes on with the next copy
/// (leaves the copy, `next`).
struct Jumps<'a> {
    /// The loop's own labels.
    labels: &'a [String],
    out: &'a str,
    next: &'a str,
}

impl Jumps<'_> {
    /// `brk` / `cont`: whether an unlabeled `break` / `continue` here
    /// refers to the unrolled loop (not to a loop or `switch` inside it).
    fn stmt(&self, s: &ast::Stmt, brk: bool, cont: bool) -> ast::Stmt {
        use ast::StmtKind as K;
        let span = s.span;
        let to = |label: &str| {
            K::Break(Some(ast::Ident {
                name: label.to_string(),
                span,
            }))
        };
        let ours = |l: &Option<ast::Ident>, unlabeled: bool| match l {
            Some(l) => self.labels.contains(&l.name),
            None => unlabeled,
        };
        let boxed = |b: &ast::Stmt, brk, cont| Box::new(self.stmt(b, brk, cont));
        let block = |b: &ast::Block, brk, cont| ast::Block {
            stmts: b
                .stmts
                .iter()
                .map(|s| self.stmt(s, brk, cont))
                .collect::<Vec<_>>()
                .into(),
            span: b.span,
        };
        let kind = match &s.kind {
            K::Break(l) if ours(l, brk) => to(self.out),
            K::Continue(l) if ours(l, cont) => to(self.next),
            K::If { cond, then, else_ } => K::If {
                cond: cond.clone(),
                then: boxed(then, brk, cont),
                else_: else_.as_ref().map(|e| boxed(e, brk, cont)),
            },
            K::While { cond, body } => K::While {
                cond: cond.clone(),
                body: boxed(body, false, false),
            },
            K::DoWhile { body, cond } => K::DoWhile {
                body: boxed(body, false, false),
                cond: cond.clone(),
            },
            K::For {
                init,
                cond,
                update,
                body,
            } => K::For {
                init: init.clone(),
                cond: cond.clone(),
                update: update.clone(),
                body: boxed(body, false, false),
            },
            K::ForIn {
                kind,
                name,
                object,
                body,
            } => K::ForIn {
                kind: *kind,
                name: name.clone(),
                object: object.clone(),
                body: boxed(body, false, false),
            },
            K::ForOf {
                kind,
                name,
                iterable,
                body,
                is_await,
            } => K::ForOf {
                kind: *kind,
                name: name.clone(),
                iterable: iterable.clone(),
                body: boxed(body, false, false),
                is_await: *is_await,
            },
            K::Block(b) => K::Block(block(b, brk, cont)),
            K::Labeled { label, body } => K::Labeled {
                label: label.clone(),
                body: boxed(body, brk, cont),
            },
            K::Try {
                body,
                catch,
                finally,
            } => K::Try {
                body: block(body, brk, cont),
                catch: catch.as_ref().map(|c| ast::CatchClause {
                    param: c.param.clone(),
                    body: block(&c.body, brk, cont),
                }),
                finally: finally.as_ref().map(|f| block(f, brk, cont)),
            },
            K::Switch { disc, cases } => K::Switch {
                disc: disc.clone(),
                cases: cases
                    .iter()
                    .map(|c| ast::SwitchCase {
                        test: c.test.clone(),
                        body: c.body.iter().map(|s| self.stmt(s, false, cont)).collect(),
                    })
                    .collect(),
            },
            other => other.clone(),
        };
        ast::Stmt { kind, span }
    }
}
