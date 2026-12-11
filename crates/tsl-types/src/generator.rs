//! Generators (M7.9).
//!
//! `function* g(...): Generator<T> { ... }` is checked twice. The first
//! pass checks the body as written (with `yield` allowed as a statement) to
//! report errors and learn the types of its variables. The second pass
//! checks a rewrite of the body:
//!
//! ```text
//! function g(...): Generator<T> {
//!   let <variables live across a yield>;   // hoisted, boxed
//!   let #s = 0;                             // the state
//!   return new Generator<T>((#g: Generator<T>): boolean => {
//!     #dispatch: while (true) {
//!       if (#s === 0) { ... } else if (#s === 1) { ... } ... else return false;
//!     }
//!   });
//! }
//! ```
//!
//! Statements that contain a `yield` are split into states (blocks ending
//! in a jump: `#s = k; continue #dispatch;`); `yield v` stores `v` in
//! `#g.value`, sets the next state and returns `true`. Statements without
//! a `yield` stay as they are (jumps out of them are rewritten). The
//! prelude's `Generator<T>` calls the closure on each step.

use std::collections::HashMap;

use tsl_diagnostics::{codes, Severity, Span};
use tsl_hir::{self as hir, FuncId, LocalId, Ty};
use tsl_syntax::ast;

use crate::{
    closure,
    destructure::{e, ident, member, name_expr, number},
    expr::error_expr,
    Binding, CheckState, Checker, FnCtx, FuncSource, RetMode,
};

/// Variables declared before a rewritten body, with their types.
pub(crate) type Hoisted = Vec<(String, Ty)>;

const DISPATCH: &str = "#dispatch";
pub(crate) const STATE: &str = "#s";
const GEN: &str = "#g";
const PROMISE: &str = "#p";
const SELF: &str = "#self";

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
const HANDLER: &str = "#h";
const ERROR: &str = "#err";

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

fn int(n: i64, span: Span) -> ast::Expr {
    if n < 0 {
        e(
            ast::ExprKind::Unary {
                op: ast::UnaryOp::Neg,
                expr: Box::new(number((-n) as usize, span)),
            },
            span,
        )
    } else {
        number(n as usize, span)
    }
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

/// Generator or async function.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Gen,
    Async,
}

fn is_await(x: &ast::Expr) -> bool {
    matches!(x.kind, ast::ExprKind::Await(_))
}

/// The statement forms that may suspend an async function: `await p;`,
/// `x = await p;`, `let x = await p;` and `return await p;`.
pub(crate) fn await_slot(s: &ast::Stmt) -> bool {
    use ast::StmtKind as S;
    match &s.kind {
        S::Expr(x) => {
            is_await(x)
                || matches!(&x.kind, ast::ExprKind::Assign { op: None, value, .. } if is_await(value))
        }
        S::Let { init: Some(x), .. } | S::Return(Some(x)) => is_await(x),
        _ => false,
    }
}

/// Whether a statement contains a suspension point (`yield`, or `await`
/// in an async function), not looking into nested functions.
fn has_suspend(mode: Mode, s: &ast::Stmt) -> bool {
    use ast::StmtKind as S;
    let any = |b: &[ast::Stmt]| b.iter().any(|x| has_suspend(mode, x));
    match &s.kind {
        S::Expr(x) if mode == Mode::Gen => matches!(x.kind, ast::ExprKind::Yield { .. }),
        _ if mode == Mode::Async && await_slot(s) => true,
        S::If { then, else_, .. } => {
            has_suspend(mode, then) || else_.as_deref().is_some_and(|x| has_suspend(mode, x))
        }
        S::While { body, .. }
        | S::DoWhile { body, .. }
        | S::ForIn { body, .. }
        | S::ForOf { body, .. }
        | S::Labeled { body, .. } => has_suspend(mode, body),
        S::For { init, body, .. } => {
            init.as_deref().is_some_and(|x| has_suspend(mode, x)) || has_suspend(mode, body)
        }
        S::Block(b) => any(&b.stmts),
        S::Try {
            body,
            catch,
            finally,
        } => {
            any(&body.stmts)
                || catch.as_ref().is_some_and(|c| any(&c.body.stmts))
                || finally.as_ref().is_some_and(|f| any(&f.stmts))
        }
        S::Switch { cases, .. } => cases.iter().any(|c| any(&c.body)),
        _ => false,
    }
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

/// A loop (or labeled statement) that was split into states.
struct Target {
    labels: Vec<String>,
    brk: usize,
    /// `None` for a labeled block.
    cont: Option<usize>,
    /// The catch state in effect there (-1: none).
    handler: i64,
}

/// The rewrite of a generator body into states.
struct Rewrite<'r> {
    states: Vec<Vec<ast::Stmt>>,
    cur: usize,
    targets: Vec<Target>,
    /// Hoisted variables: name and type.
    hoisted: Vec<(String, Ty)>,
    /// Types of the variables of the first pass, by name (`None` when a
    /// name has several types).
    var_types: &'r HashMap<String, Option<Ty>>,
    /// Types of the iterables of `for...of` and `yield*`, by span.
    iter_types: &'r HashMap<Span, Ty>,
    /// The element type of a `Generator<T>` class instance.
    gen_elem: &'r dyn Fn(Ty) -> Option<Ty>,
    errors: Vec<(String, Span)>,
    temps: usize,
    params: &'r [String],
    /// The catch state of the enclosing split `try` (-1: none), kept in
    /// `#h` at run time.
    handler: i64,
    /// Whether a `try` was split (the dispatch loop then catches).
    uses_try: bool,
    /// The type of caught errors.
    error_ty: Ty,
    mode: Mode,
    /// Types of `await` operands, by span.
    await_types: &'r HashMap<Span, Ty>,
    /// The value type of a `Promise<T>` class instance.
    promise_elem: &'r dyn Fn(Ty) -> Option<Ty>,
    /// An async function returning `Promise<void>`.
    void_result: bool,
}

impl Rewrite<'_> {
    fn new_state(&mut self) -> usize {
        self.states.push(Vec::new());
        self.states.len() - 1
    }

    fn emit(&mut self, s: ast::Stmt) {
        self.states[self.cur].push(s);
    }

    /// `#s = k; continue #dispatch;`
    fn goto(k: usize, span: Span) -> ast::Stmt {
        block(
            vec![
                assign(name_expr(STATE, span), int(k as i64, span), span),
                stmt(ast::StmtKind::Continue(Some(ident(DISPATCH, span))), span),
            ],
            span,
        )
    }

    /// The end of the function: `#s = -1; return false;` in a generator;
    /// `#p.fulfill(value); #s = -1; return;` in an async function.
    fn finish(&self, value: Option<ast::Expr>, span: Span) -> ast::Stmt {
        let mut stmts = Vec::new();
        if self.mode == Mode::Async {
            let value = match value {
                Some(v) => Some(v),
                None if self.void_result => Some(name_expr("undefined", span)),
                None => None,
            };
            if let Some(v) = value {
                stmts.push(expr_stmt(call(
                    &name_expr(PROMISE, span),
                    "fulfill",
                    vec![v],
                    span,
                )));
            }
        } else if let Some(v) = value {
            stmts.push(expr_stmt(v));
        }
        stmts.push(assign(name_expr(STATE, span), int(-1, span), span));
        stmts.push(stmt(
            ast::StmtKind::Return(match self.mode {
                Mode::Gen => Some(e(ast::ExprKind::Bool(false), span)),
                Mode::Async => None,
            }),
            span,
        ));
        block(stmts, span)
    }

    /// Suspends until the promise `operand` is settled (when it is a
    /// promise); returns the expression reading its value afterwards.
    fn await_value(&mut self, operand: &ast::Expr, span: Span) -> ast::Expr {
        let Some(&ty) = self.await_types.get(&operand.span) else {
            return operand.clone();
        };
        if (self.promise_elem)(ty).is_none() {
            return operand.clone();
        }
        self.temps += 1;
        let aw = format!("#aw{}", self.temps);
        self.hoist(&ident(&aw, span), Some(ty));
        self.emit(assign(name_expr(&aw, span), operand.clone(), span));
        let next = self.new_state();
        self.emit(assign(name_expr(STATE, span), int(next as i64, span), span));
        self.emit(expr_stmt(call(
            &name_expr(&aw, span),
            "onSettled",
            vec![name_expr(SELF, span)],
            span,
        )));
        self.emit(stmt(ast::StmtKind::Return(None), span));
        self.cur = next;
        call(&name_expr(&aw, span), "unwrap", Vec::new(), span)
    }

    fn hoist(&mut self, name: &ast::Ident, ty: Option<Ty>) {
        if self.params.contains(&name.name) {
            self.errors.push((
                format!(
                    "`{}` redeclares a parameter; rename it (generators hoist their variables)",
                    name.name
                ),
                name.span,
            ));
            return;
        }
        let ty = match ty {
            Some(t) => t,
            None => match self.var_types.get(&name.name) {
                Some(Some(t)) => *t,
                Some(None) => {
                    self.errors.push((
                        format!(
                            "`{}` is declared with different types in this generator; rename one \
                             (generators hoist their variables)",
                            name.name
                        ),
                        name.span,
                    ));
                    return;
                }
                None => Ty::Error,
            },
        };
        match self.hoisted.iter().find(|h| h.0 == name.name) {
            Some((_, t)) if *t != ty => self.errors.push((
                format!(
                    "`{}` is declared with different types in this generator; rename one",
                    name.name
                ),
                name.span,
            )),
            Some(_) => {}
            None => self.hoisted.push((name.name.clone(), ty)),
        }
    }

    fn unsupported(&mut self, what: &str, span: Span) {
        let msg = match self.mode {
            Mode::Gen => format!("{what} containing `yield` is not supported in generators yet"),
            Mode::Async => {
                format!("{what} containing `await` is not supported in async functions yet")
            }
        };
        self.errors.push((msg, span));
    }

    fn seq(&mut self, stmts: &[ast::Stmt]) {
        for s in stmts {
            self.stmt(s, Vec::new());
        }
    }

    /// Rewrites `s` into the current state (and new ones); `labels` are
    /// the labels written before it.
    fn stmt(&mut self, s: &ast::Stmt, labels: Vec<String>) {
        use ast::StmtKind as S;
        let span = s.span;
        match &s.kind {
            // Declarations become assignments to hoisted variables.
            S::Let { name, init, .. } if !(self.mode == Mode::Async && await_slot(s)) => {
                self.hoist(name, None);
                if let Some(init) = init {
                    self.emit(assign(name_expr(&name.name, span), init.clone(), span));
                }
            }
            S::LetPattern { pattern, init, .. } => {
                let mut names = Vec::new();
                pattern_names(pattern, &mut names);
                for n in &names {
                    self.hoist(n, None);
                }
                self.emit(expr_stmt(e(
                    ast::ExprKind::AssignPattern {
                        pattern: Box::new(pattern.clone()),
                        value: Box::new(init.clone()),
                    },
                    span,
                )));
            }
            S::Function(f) => self.errors.push((
                "function declarations inside generators are not supported; use a function \
                 outside it or an arrow function"
                    .into(),
                f.name.span,
            )),
            _ if self.mode == Mode::Async && await_slot(s) => {
                let await_of = |x: &ast::Expr| match &x.kind {
                    ast::ExprKind::Await(o) => (**o).clone(),
                    _ => unreachable!("await"),
                };
                match &s.kind {
                    S::Expr(x) if is_await(x) => {
                        let v = self.await_value(&await_of(x), span);
                        self.emit(expr_stmt(v));
                    }
                    S::Expr(ast::Expr {
                        kind: ast::ExprKind::Assign { target, value, .. },
                        ..
                    }) => {
                        let v = self.await_value(&await_of(value), span);
                        self.emit(assign((**target).clone(), v, span));
                    }
                    S::Let {
                        name,
                        init: Some(x),
                        ..
                    } => {
                        self.hoist(name, None);
                        let v = self.await_value(&await_of(x), span);
                        self.emit(assign(name_expr(&name.name, span), v, span));
                    }
                    S::Return(Some(x)) => {
                        let v = self.await_value(&await_of(x), span);
                        let f = self.finish(Some(v), span);
                        self.emit(f);
                        self.cur = self.new_state();
                    }
                    _ => unreachable!("await slot"),
                }
            }
            S::Expr(x) if matches!(x.kind, ast::ExprKind::Yield { .. }) => {
                let ast::ExprKind::Yield { arg, delegate } = &x.kind else {
                    unreachable!()
                };
                if *delegate {
                    // `yield* xs` is `for (const v of xs) yield v;`
                    let arg = arg.as_deref().expect("yield* has an operand");
                    self.temps += 1;
                    let v = format!("#y{}", self.temps);
                    let each = stmt(
                        ast::StmtKind::ForOf {
                            kind: ast::LetKind::Const,
                            name: ident(&v, span),
                            iterable: arg.clone(),
                            body: Box::new(expr_stmt(e(
                                ast::ExprKind::Yield {
                                    arg: Some(Box::new(name_expr(&v, span))),
                                    delegate: false,
                                },
                                span,
                            ))),
                        },
                        span,
                    );
                    self.stmt(&each, labels);
                    return;
                }
                if let Some(a) = arg {
                    self.emit(assign(
                        member(&name_expr(GEN, span), "value", span),
                        (**a).clone(),
                        span,
                    ));
                }
                let next = self.new_state();
                self.emit(assign(name_expr(STATE, span), int(next as i64, span), span));
                self.emit(stmt(
                    ast::StmtKind::Return(Some(e(ast::ExprKind::Bool(true), span))),
                    span,
                ));
                self.cur = next;
            }
            _ if !has_suspend(self.mode, s) => {
                let r = self.jumps(s, 0, &[]);
                self.emit(r);
            }
            S::Block(b) => self.seq(&b.stmts),
            S::Labeled { label, body } => {
                let mut labels = labels;
                labels.push(label.name.clone());
                if matches!(
                    body.kind,
                    S::While { .. } | S::DoWhile { .. } | S::For { .. } | S::ForOf { .. }
                ) {
                    self.stmt(body, labels);
                } else {
                    let end = self.new_state();
                    self.targets.push(Target {
                        labels,
                        brk: end,
                        cont: None,
                        handler: self.handler,
                    });
                    self.stmt(body, Vec::new());
                    self.targets.pop();
                    self.emit(Self::goto(end, span));
                    self.cur = end;
                }
            }
            S::If { cond, then, else_ } => {
                let (t, f, end) = (self.new_state(), self.new_state(), self.new_state());
                self.emit(stmt(
                    S::If {
                        cond: cond.clone(),
                        then: Box::new(Self::goto(t, span)),
                        else_: Some(Box::new(Self::goto(f, span))),
                    },
                    span,
                ));
                self.cur = t;
                self.stmt(then, Vec::new());
                self.emit(Self::goto(end, span));
                self.cur = f;
                if let Some(x) = else_ {
                    self.stmt(x, Vec::new());
                }
                self.emit(Self::goto(end, span));
                self.cur = end;
            }
            S::While { cond, body } => {
                let (head, end) = (self.new_state(), self.new_state());
                self.emit(Self::goto(head, span));
                self.cur = head;
                self.emit(stmt(
                    S::If {
                        cond: not(cond.clone()),
                        then: Box::new(Self::goto(end, span)),
                        else_: None,
                    },
                    span,
                ));
                self.loop_body(body, labels, end, head);
                self.emit(Self::goto(head, span));
                self.cur = end;
            }
            S::DoWhile { body, cond } => {
                let (start, test, end) = (self.new_state(), self.new_state(), self.new_state());
                self.emit(Self::goto(start, span));
                self.cur = start;
                self.loop_body(body, labels, end, test);
                self.emit(Self::goto(test, span));
                self.cur = test;
                self.emit(stmt(
                    S::If {
                        cond: cond.clone(),
                        then: Box::new(Self::goto(start, span)),
                        else_: None,
                    },
                    span,
                ));
                self.emit(Self::goto(end, span));
                self.cur = end;
            }
            S::For {
                init,
                cond,
                update,
                body,
            } => {
                if let Some(i) = init {
                    self.stmt(i, Vec::new());
                }
                let (head, next, end) = (self.new_state(), self.new_state(), self.new_state());
                self.emit(Self::goto(head, span));
                self.cur = head;
                if let Some(c) = cond {
                    self.emit(stmt(
                        S::If {
                            cond: not(c.clone()),
                            then: Box::new(Self::goto(end, span)),
                            else_: None,
                        },
                        span,
                    ));
                }
                self.loop_body(body, labels, end, next);
                self.emit(Self::goto(next, span));
                self.cur = next;
                if let Some(u) = update {
                    self.emit(expr_stmt(u.clone()));
                }
                self.emit(Self::goto(head, span));
                self.cur = end;
            }
            S::ForOf {
                name,
                iterable,
                body,
                ..
            } => {
                let Some(&it_ty) = self.iter_types.get(&iterable.span) else {
                    // Not recorded by the first pass (which reported its
                    // errors): never drop the loop silently.
                    self.unsupported("`for...of` over this value", span);
                    return;
                };
                self.temps += 1;
                let it = format!("#it{}", self.temps);
                let it_id = ident(&it, span);
                self.hoist(&it_id, Some(it_ty));
                self.emit(assign(name_expr(&it, span), iterable.clone(), span));
                let elem = if let Some(t) = (self.gen_elem)(it_ty) {
                    self.hoist(name, Some(t));
                    // while (#it.advance()) { x = #it.value; body }
                    let advance = e(
                        ast::ExprKind::Call {
                            optional: false,
                            callee: Box::new(member(&name_expr(&it, span), "advance", span)),
                            type_args: Vec::new(),
                            args: Vec::new(),
                        },
                        span,
                    );
                    (advance, member(&name_expr(&it, span), "value", span), None)
                } else if let Some(t) = it_ty.elem() {
                    self.hoist(name, Some(t));
                    let i = format!("#i{}", self.temps);
                    self.hoist(&ident(&i, span), Some(Ty::I32));
                    self.emit(assign(name_expr(&i, span), number(0, span), span));
                    let cond = e(
                        ast::ExprKind::Binary {
                            op: ast::BinaryOp::Lt,
                            lhs: Box::new(name_expr(&i, span)),
                            rhs: Box::new(member(&name_expr(&it, span), "length", span)),
                        },
                        span,
                    );
                    let read = e(
                        ast::ExprKind::Index {
                            object: Box::new(name_expr(&it, span)),
                            index: Box::new(name_expr(&i, span)),
                            optional: false,
                        },
                        span,
                    );
                    let incr = expr_stmt(e(
                        ast::ExprKind::Update {
                            op: ast::UpdateOp::Inc,
                            prefix: false,
                            target: Box::new(name_expr(&i, span)),
                        },
                        span,
                    ));
                    (cond, read, Some(incr))
                } else {
                    self.unsupported("`for...of` over this type", span);
                    return;
                };
                let (cond, read, incr) = elem;
                let mut stmts = vec![assign(name_expr(&name.name, span), read, span)];
                stmts.extend(incr);
                stmts.push((**body).clone());
                let lowered = stmt(
                    S::While {
                        cond,
                        body: Box::new(block(stmts, span)),
                    },
                    span,
                );
                self.stmt(&lowered, labels);
            }
            S::Return(x) => {
                let f = self.finish(x.clone(), span);
                self.emit(f);
                self.cur = self.new_state();
            }
            // try { A } catch (e) { B }: A runs with `#h` = the catch
            // state, to which the dispatch loop sends caught errors.
            S::Try {
                body,
                catch,
                finally,
            } => {
                let (Some(c), None) = (catch, finally) else {
                    self.unsupported("`try` with `finally`", span);
                    return;
                };
                let (cs, end) = (self.new_state(), self.new_state());
                let outer = self.handler;
                self.uses_try = true;
                self.emit(assign(name_expr(HANDLER, span), int(cs as i64, span), span));
                self.handler = cs as i64;
                self.seq(&body.stmts);
                self.handler = outer;
                self.emit(assign(name_expr(HANDLER, span), int(outer, span), span));
                self.emit(Self::goto(end, span));
                self.cur = cs;
                self.emit(assign(name_expr(HANDLER, span), int(outer, span), span));
                if let Some((name, _)) = &c.param {
                    self.hoist(name, Some(self.error_ty));
                    self.emit(assign(
                        name_expr(&name.name, span),
                        name_expr(ERROR, span),
                        span,
                    ));
                }
                self.seq(&c.body.stmts);
                self.emit(Self::goto(end, span));
                self.cur = end;
            }
            S::Switch { .. } => self.unsupported("`switch`", span),
            S::ForIn { .. } => self.unsupported("`for...in`", span),
            _ => self.unsupported("this statement", span),
        }
    }

    fn loop_body(&mut self, body: &ast::Stmt, labels: Vec<String>, brk: usize, cont: usize) {
        self.targets.push(Target {
            labels,
            brk,
            cont: Some(cont),
            handler: self.handler,
        });
        self.stmt(body, Vec::new());
        self.targets.pop();
    }

    /// The jump for `break` / `continue` (with an optional label) that
    /// leaves a statement kept as it is; `None` when it stays inside.
    /// A jump to state `k` whose catch state is `handler`.
    fn jump(&self, k: usize, handler: i64, span: Span) -> ast::Stmt {
        if handler == self.handler {
            return Self::goto(k, span);
        }
        block(
            vec![
                assign(name_expr(HANDLER, span), int(handler, span), span),
                Self::goto(k, span),
            ],
            span,
        )
    }

    fn jump_target(&self, label: Option<&str>, is_break: bool) -> Option<(usize, i64)> {
        let t = match label {
            Some(l) => self
                .targets
                .iter()
                .rev()
                .find(|t| t.labels.iter().any(|x| x == l))?,
            None => self
                .targets
                .iter()
                .rev()
                .find(|t| t.cont.is_some() || !is_break)?,
        };
        if is_break {
            Some((t.brk, t.handler))
        } else {
            t.cont.map(|c| (c, t.handler))
        }
    }

    /// Rewrites, in a statement without `yield`, the jumps that leave it
    /// (to split loops, or `return`). `depth` counts the enclosing loops
    /// (and switches, for `break`) inside it; `labels` are its own labels.
    fn jumps(&self, s: &ast::Stmt, depth: usize, labels: &[String]) -> ast::Stmt {
        use ast::StmtKind as S;
        let span = s.span;
        let sub = |x: &ast::Stmt, d: usize| Box::new(self.jumps(x, d, labels));
        let kind = match &s.kind {
            S::Break(l) | S::Continue(l) => {
                let is_break = matches!(s.kind, S::Break(_));
                let inner = match l {
                    Some(l) => labels.contains(&l.name),
                    None => depth > 0,
                };
                if inner {
                    return s.clone();
                }
                return match self.jump_target(l.as_ref().map(|x| x.name.as_str()), is_break) {
                    Some((k, h)) => self.jump(k, h, span),
                    None => s.clone(),
                };
            }
            S::Return(x) => return self.finish(x.clone(), span),
            S::If { cond, then, else_ } => S::If {
                cond: cond.clone(),
                then: sub(then, depth),
                else_: else_.as_ref().map(|x| sub(x, depth)),
            },
            S::While { cond, body } => S::While {
                cond: cond.clone(),
                body: sub(body, depth + 1),
            },
            S::DoWhile { body, cond } => S::DoWhile {
                body: sub(body, depth + 1),
                cond: cond.clone(),
            },
            S::For {
                init,
                cond,
                update,
                body,
            } => S::For {
                init: init.clone(),
                cond: cond.clone(),
                update: update.clone(),
                body: sub(body, depth + 1),
            },
            S::ForOf {
                kind,
                name,
                iterable,
                body,
            } => S::ForOf {
                kind: *kind,
                name: name.clone(),
                iterable: iterable.clone(),
                body: sub(body, depth + 1),
            },
            S::ForIn {
                kind,
                name,
                object,
                body,
            } => S::ForIn {
                kind: *kind,
                name: name.clone(),
                object: object.clone(),
                body: sub(body, depth + 1),
            },
            S::Block(b) => S::Block(ast::Block {
                stmts: b
                    .stmts
                    .iter()
                    .map(|x| self.jumps(x, depth, labels))
                    .collect(),
                span: b.span,
            }),
            S::Labeled { label, body } => {
                let mut inner = labels.to_vec();
                inner.push(label.name.clone());
                S::Labeled {
                    label: label.clone(),
                    body: Box::new(self.jumps(body, depth, &inner)),
                }
            }
            S::Try {
                body,
                catch,
                finally,
            } => S::Try {
                body: ast::Block {
                    stmts: body
                        .stmts
                        .iter()
                        .map(|x| self.jumps(x, depth, labels))
                        .collect(),
                    span: body.span,
                },
                catch: catch.as_ref().map(|c| ast::CatchClause {
                    param: c.param.clone(),
                    body: ast::Block {
                        stmts: c
                            .body
                            .stmts
                            .iter()
                            .map(|x| self.jumps(x, depth, labels))
                            .collect(),
                        span: c.body.span,
                    },
                }),
                finally: finally.as_ref().map(|f| ast::Block {
                    stmts: f
                        .stmts
                        .iter()
                        .map(|x| self.jumps(x, depth, labels))
                        .collect(),
                    span: f.span,
                }),
            },
            // `break` in a switch leaves the switch; `continue` does not.
            S::Switch { disc, cases } => {
                let cases = cases
                    .iter()
                    .map(|c| ast::SwitchCase {
                        test: c.test.clone(),
                        body: c
                            .body
                            .iter()
                            .map(|x| self.jumps_in_switch(x, depth, labels))
                            .collect(),
                    })
                    .collect();
                S::Switch {
                    disc: disc.clone(),
                    cases,
                }
            }
            _ => return s.clone(),
        };
        stmt(kind, span)
    }

    /// Like `jumps`, for a statement directly in a `switch` clause: an
    /// unlabeled `break` stays inside.
    fn jumps_in_switch(&self, s: &ast::Stmt, depth: usize, labels: &[String]) -> ast::Stmt {
        if matches!(s.kind, ast::StmtKind::Break(None)) {
            return s.clone();
        }
        // A `break` nested in blocks / ifs of the clause also leaves the
        // switch; treat the clause as one more loop level for `break`
        // only when it is not a `continue`.
        self.jumps_switch_body(s, depth, labels)
    }

    fn jumps_switch_body(&self, s: &ast::Stmt, depth: usize, labels: &[String]) -> ast::Stmt {
        use ast::StmtKind as S;
        match &s.kind {
            S::Break(None) => s.clone(),
            S::Block(b) => stmt(
                S::Block(ast::Block {
                    stmts: b
                        .stmts
                        .iter()
                        .map(|x| self.jumps_switch_body(x, depth, labels))
                        .collect(),
                    span: b.span,
                }),
                s.span,
            ),
            S::If { cond, then, else_ } => stmt(
                S::If {
                    cond: cond.clone(),
                    then: Box::new(self.jumps_switch_body(then, depth, labels)),
                    else_: else_
                        .as_ref()
                        .map(|x| Box::new(self.jumps_switch_body(x, depth, labels))),
                },
                s.span,
            ),
            _ => self.jumps(s, depth, labels),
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

    /// `yield v` / `yield* xs` as a statement (first pass).
    pub(crate) fn check_yield(
        &mut self,
        ctx: &mut FnCtx,
        arg: Option<&ast::Expr>,
        delegate: bool,
        span: Span,
    ) -> hir::Expr {
        let Some(elem) = ctx.yield_ty else {
            self.error(
                codes::NOT_IMPLEMENTED,
                "`yield` is only allowed in generator functions (not in nested functions)",
                span,
            );
            return error_expr(span);
        };
        match (arg, delegate) {
            (Some(a), true) => {
                let x = self.check_expr(ctx, a, None);
                self.gen_iter_types.insert(a.span, x.ty);
                let inner = self.generator_elem(x.ty).or(x.ty.elem());
                match inner {
                    Some(t) if t == elem => {}
                    _ if x.ty == Ty::Error => {}
                    _ => self.error(
                        codes::TYPE_MISMATCH,
                        format!(
                            "`yield*` needs an array or generator of `{elem}`, found `{}`",
                            x.ty
                        ),
                        a.span,
                    ),
                }
            }
            (Some(a), false) => {
                self.check_expr_coerce(ctx, a, elem);
            }
            (None, _) => {
                if elem != Ty::Void {
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!("`yield` needs a value of type `{elem}`"),
                        span,
                    );
                }
            }
        }
        error_expr(span)
    }

    /// Checks a generator function (see the module documentation).
    /// Checks a generator or async function (see the module
    /// documentation).
    pub(crate) fn check_resumable(
        &mut self,
        id: FuncId,
        source: FuncSource,
        mode: Mode,
    ) -> hir::Function {
        let module = self.module;
        let (fparams, fret, fbody, fname, fspan) = match source {
            FuncSource::Function(i) => {
                let ast::Item::Function(f) = &module.items[i] else {
                    unreachable!("function item")
                };
                (&f.params, &f.ret, &f.body, &f.name, f.span)
            }
            FuncSource::Method { class, method } => {
                let ast::Item::Class(c) = &module.items[self.classes[class].item] else {
                    unreachable!("class item")
                };
                let m = &c.methods[method];
                (
                    &m.params,
                    &m.ret,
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
        // An async function without a return type: its `Promise<T>` is
        // inferred by the first pass.
        let infer = mode == Mode::Async && self.funcs[id.0 as usize].ret.is_none();
        let mut ret = self.funcs[id.0 as usize].ret.unwrap_or(Ty::Error);
        let span = fspan;
        let start = self.diags.len();
        let elem = match mode {
            Mode::Gen => self.generator_elem(ret),
            Mode::Async if infer => Some(Ty::Error),
            Mode::Async => self.promise_elem(ret),
        };
        let Some(elem) = elem else {
            // The prelude's `Generator` is missing or the type is wrong:
            // already reported.
            return self.empty_function(id, ret, span);
        };
        let params = self.funcs[id.0 as usize].params.clone();
        // In an async function, `await`s inside expressions are moved out
        // first (see `await_lift`).
        let stmts: Vec<ast::Stmt> = match mode {
            Mode::Gen => fbody.stmts.clone(),
            Mode::Async => {
                let mut lifter = crate::await_lift::Lifter::new();
                let lifted = lifter.block(&fbody.stmts);
                for (msg, at) in lifter.errors {
                    self.error(codes::NOT_IMPLEMENTED, msg, at);
                }
                self.await_reported = lifter.reported;
                lifted
            }
        };

        // First pass: the body as written.
        let mut elem = elem;
        let mut void_result = mode == Mode::Async && elem == Ty::Undefined;
        let pass1_ret = if mode == Mode::Gen || void_result {
            Ty::Void
        } else {
            elem
        };
        let pass1_mode = if infer {
            RetMode::Infer(None)
        } else {
            RetMode::Known(pass1_ret)
        };
        let mut ctx = self.method_ctx(this_class, class_scope, pass1_mode);
        match mode {
            Mode::Gen => ctx.yield_ty = Some(elem),
            Mode::Async => ctx.in_async = true,
        }
        ctx.boxed_names = closure::boxed_names(fparams, &stmts);
        for (p, &ty) in fparams.iter().zip(&params) {
            let local = ctx.add_local(&p.name.name, ty);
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
        let mut scratch = Vec::new();
        self.param_patterns(&mut ctx, fparams, &mut scratch);
        self.check_stmts(&mut ctx, &stmts, &mut scratch);
        if infer {
            let t = match self.finish_ret(&ctx, &mut scratch, &fname.name, fname.span) {
                Ok(t) | Err(t) => t,
            };
            elem = if t == Ty::Void { Ty::Undefined } else { t };
            void_result = elem == Ty::Undefined;
            ret = self.promise_of(elem, span);
            self.funcs[id.0 as usize].ret = Some(ret);
            if ret == Ty::Error {
                return self.empty_function(id, ret, span);
            }
        } else if pass1_ret != Ty::Void && !crate::terminates(&scratch) {
            self.error(
                codes::MISSING_RETURN,
                format!(
                    "function `{}` must return a value of type `{pass1_ret}` on every path",
                    fname.name
                ),
                fname.span,
            );
        }
        let mut var_types: HashMap<String, Option<Ty>> = HashMap::new();
        for l in &ctx.locals {
            if (l.name.starts_with('#') && !l.name.starts_with("#av")) || l.name.starts_with('<') {
                continue;
            }
            var_types
                .entry(l.name.clone())
                .and_modify(|t| {
                    if *t != Some(l.ty) {
                        *t = None;
                    }
                })
                .or_insert(Some(l.ty));
        }

        // The rewrite.
        let param_names: Vec<String> = fparams.iter().map(|p| p.name.name.clone()).collect();
        let Some((body, hoisted)) = self.resumable_body(
            mode,
            &stmts,
            &var_types,
            &param_names,
            (elem, ret, void_result),
            fret.clone(),
            start,
            span,
        ) else {
            return self.empty_function(id, ret, span);
        };

        // Second pass: the rewrite.
        let mut ctx = self.method_ctx(this_class, class_scope, RetMode::Known(ret));
        ctx.boxed_names = closure::boxed_names(fparams, &body);
        for n in hoisted
            .iter()
            .map(|h| h.0.clone())
            .chain([STATE.to_string()])
        {
            ctx.boxed_names.insert(n);
        }
        let mut locals: Vec<LocalId> = if this_class.is_some() {
            vec![LocalId(0)]
        } else {
            Vec::new()
        };
        for (p, &ty) in fparams.iter().zip(&params) {
            let local = ctx.add_local(&p.name.name, ty);
            locals.push(local);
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
        let mut out = Vec::new();
        self.param_patterns(&mut ctx, fparams, &mut out);
        for (name, ty) in hoisted
            .iter()
            .cloned()
            .chain([(STATE.to_string(), Ty::I32)])
        {
            let local = ctx.add_local(&name, ty);
            ctx.scopes.last_mut().expect("scope").insert(
                name.clone(),
                Binding::Local {
                    id: local,
                    mutable: true,
                },
            );
            out.push(hir::Stmt::Let {
                local,
                init: crate::zero_value(ty, span),
            });
        }
        let before = self.diags.len();
        self.check_stmts(&mut ctx, &body, &mut out);
        let first = self
            .diags
            .iter()
            .skip(before)
            .find(|d| d.severity == Severity::Error)
            .map(|d| d.message.clone());
        if let Some(first) = first {
            self.diags.truncate(before);
            self.error(
                codes::NOT_IMPLEMENTED,
                format!(
                    "this {} could not be compiled ({first})",
                    match mode {
                        Mode::Gen => "generator",
                        Mode::Async => "async function",
                    }
                ),
                fname.span,
            );
        }
        let name = self.funcs[id.0 as usize].name.clone();
        hir::Function {
            name,
            params: locals,
            ret,
            locals: ctx.locals,
            body: out,
            span,
            captures: None,
        }
    }

    /// The rewrite of a generator or async function body `stmts` into a
    /// state machine (see the module documentation): the new body and the
    /// variables to declare before it (`None` after errors since `start`).
    /// `types` is the element / result type, the function's return type
    /// and whether the async function returns nothing.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn resumable_body(
        &mut self,
        mode: Mode,
        stmts: &[ast::Stmt],
        var_types: &HashMap<String, Option<Ty>>,
        param_names: &[String],
        types: (Ty, Ty, bool),
        fret: Option<ast::TypeExpr>,
        start: usize,
        span: Span,
    ) -> Option<(Vec<ast::Stmt>, Hoisted)> {
        let (elem, ret, void_result) = types;
        let error_ty = self
            .error_class()
            .map(|c| self.classes[c].ty)
            .unwrap_or(Ty::Error);
        let iter_types = std::mem::take(&mut self.gen_iter_types);
        let await_types = std::mem::take(&mut self.await_types);
        let gen_elem = |t: Ty| self.generator_elem(t);
        let promise_elem = |t: Ty| self.promise_elem(t);
        let mut rw = Rewrite {
            states: vec![Vec::new()],
            cur: 0,
            targets: Vec::new(),
            hoisted: Vec::new(),
            var_types,
            iter_types: &iter_types,
            gen_elem: &gen_elem,
            errors: Vec::new(),
            temps: 0,
            params: param_names,
            handler: -1,
            uses_try: false,
            error_ty,
            mode,
            await_types: &await_types,
            promise_elem: &promise_elem,
            void_result,
        };
        rw.seq(stmts);
        let end = rw.finish(None, span);
        rw.emit(end);
        let uses_try = rw.uses_try;
        let (states, mut hoisted, errors) = (rw.states, rw.hoisted, rw.errors);
        if uses_try {
            hoisted.push((HANDLER.to_string(), Ty::I32));
            hoisted.push((ERROR.to_string(), error_ty));
        }
        for (msg, at) in errors {
            self.error(codes::NOT_IMPLEMENTED, msg, at);
        }
        let failed = self
            .diags
            .iter()
            .skip(start)
            .any(|d| d.severity == Severity::Error);
        if failed || hoisted.iter().any(|h| h.1 == Ty::Error) {
            return None;
        }

        // if (#s === 0) { ... } else if ... else return false;
        let mut chain = stmt(
            ast::StmtKind::Return((mode == Mode::Gen).then(|| e(ast::ExprKind::Bool(false), span))),
            span,
        );
        for (k, body) in states.into_iter().enumerate().rev() {
            chain = stmt(
                ast::StmtKind::If {
                    cond: e(
                        ast::ExprKind::Binary {
                            op: ast::BinaryOp::Eq,
                            lhs: Box::new(name_expr(STATE, span)),
                            rhs: Box::new(int(k as i64, span)),
                        },
                        span,
                    ),
                    then: Box::new(block(body, span)),
                    else_: Some(Box::new(chain)),
                },
                span,
            );
        }
        // With split `try`s: errors go to the catch state in `#h`.
        if uses_try {
            let caught = "#e";
            let route = vec![
                stmt(
                    ast::StmtKind::If {
                        cond: e(
                            ast::ExprKind::Binary {
                                op: ast::BinaryOp::Lt,
                                lhs: Box::new(name_expr(HANDLER, span)),
                                rhs: Box::new(number(0, span)),
                            },
                            span,
                        ),
                        then: Box::new(stmt(ast::StmtKind::Throw(name_expr(caught, span)), span)),
                        else_: None,
                    },
                    span,
                ),
                assign(name_expr(ERROR, span), name_expr(caught, span), span),
                assign(name_expr(STATE, span), name_expr(HANDLER, span), span),
            ];
            chain = stmt(
                ast::StmtKind::Try {
                    body: ast::Block {
                        stmts: vec![chain],
                        span,
                    },
                    catch: Some(ast::CatchClause {
                        param: Some((ident(caught, span), None)),
                        body: ast::Block { stmts: route, span },
                    }),
                    finally: None,
                },
                span,
            );
        }
        let dispatch = stmt(
            ast::StmtKind::Labeled {
                label: ident(DISPATCH, span),
                body: Box::new(stmt(
                    ast::StmtKind::While {
                        cond: e(ast::ExprKind::Bool(true), span),
                        body: Box::new(chain),
                    },
                    span,
                )),
            },
            span,
        );
        let ret_ty = fret.clone().unwrap_or_else(|| ast::TypeExpr::Generic {
            name: ident("Promise", span),
            args: vec![ast::TypeExpr::Internal(elem.to_raw(), span)],
            span,
        });
        let ast::TypeExpr::Generic { args, .. } = &ret_ty else {
            unreachable!("Generator<T> / Promise<T>")
        };
        let body = match mode {
            Mode::Gen => {
                let step = e(
                    ast::ExprKind::Lambda(Box::new(ast::Lambda {
                        name: None,
                        params: vec![ast::Param {
                            name: ident(GEN, span),
                            ty: Some(ret_ty.clone()),
                            optional: false,
                            default: None,
                            rest: false,
                            pattern: None,
                            span,
                        }],
                        ret: Some(ast::TypeExpr::Named(ident("boolean", span))),
                        body: ast::LambdaBody::Block(ast::Block {
                            stmts: vec![dispatch],
                            span,
                        }),
                        is_arrow: true,
                        is_async: false,
                        span,
                    })),
                    span,
                );
                vec![stmt(
                    ast::StmtKind::Return(Some(e(
                        ast::ExprKind::New {
                            class: ident("Generator", span),
                            type_args: args.clone(),
                            args: vec![step],
                        },
                        span,
                    ))),
                    span,
                )]
            }
            Mode::Async => {
                // #self = () => { try { dispatch } catch (#x) { #s = -1;
                // #p.fail(#x); } };
                let failed = "#x";
                let guarded = stmt(
                    ast::StmtKind::Try {
                        body: ast::Block {
                            stmts: vec![dispatch],
                            span,
                        },
                        catch: Some(ast::CatchClause {
                            param: Some((ident(failed, span), None)),
                            body: ast::Block {
                                stmts: vec![
                                    assign(name_expr(STATE, span), int(-1, span), span),
                                    expr_stmt(call(
                                        &name_expr(PROMISE, span),
                                        "fail",
                                        vec![name_expr(failed, span)],
                                        span,
                                    )),
                                ],
                                span,
                            },
                        }),
                        finally: None,
                    },
                    span,
                );
                let step = e(
                    ast::ExprKind::Lambda(Box::new(ast::Lambda {
                        name: None,
                        params: Vec::new(),
                        ret: Some(ast::TypeExpr::Named(ident("void", span))),
                        body: ast::LambdaBody::Block(ast::Block {
                            stmts: vec![guarded],
                            span,
                        }),
                        is_arrow: true,
                        is_async: false,
                        span,
                    })),
                    span,
                );
                hoisted.push((PROMISE.to_string(), ret));
                hoisted.push((SELF.to_string(), Ty::func(Vec::new(), Ty::Void)));
                vec![
                    assign(
                        name_expr(PROMISE, span),
                        e(
                            ast::ExprKind::New {
                                class: ident("Promise", span),
                                type_args: args.clone(),
                                args: Vec::new(),
                            },
                            span,
                        ),
                        span,
                    ),
                    assign(name_expr(SELF, span), step, span),
                    expr_stmt(e(
                        ast::ExprKind::Call {
                            optional: false,
                            callee: Box::new(name_expr(SELF, span)),
                            type_args: Vec::new(),
                            args: Vec::new(),
                        },
                        span,
                    )),
                    stmt(ast::StmtKind::Return(Some(name_expr(PROMISE, span))), span),
                ]
            }
        };
        Some((body, hoisted))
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

    /// `await x` (first pass of an async function).
    pub(crate) fn check_await(&mut self, ctx: &mut FnCtx, x: &ast::Expr, span: Span) -> hir::Expr {
        let in_slot = std::mem::take(&mut ctx.await_slot);
        if !ctx.in_async {
            self.error(
                codes::NOT_IMPLEMENTED,
                "`await` is only allowed in `async` functions (not at the top level or in \
                 nested functions)",
                span,
            );
        } else if !in_slot && !self.await_reported.contains(&span) {
            self.error(
                codes::NOT_IMPLEMENTED,
                "`await` is only supported as `await p;`, `x = await p;`, `const x = await p;` \
                 or `return await p;`",
                span,
            );
        }
        let v = self.check_expr(ctx, x, None);
        self.await_types.insert(x.span, v.ty);
        match self.promise_elem(v.ty) {
            Some(t) => hir::Expr {
                kind: hir::ExprKind::Seq {
                    stmts: vec![hir::Stmt::Expr(v)],
                    value: Box::new(crate::zero_value(t, span)),
                },
                ty: t,
                span,
            },
            None => v,
        }
    }

    /// Marks `id` checked with `f` as its code.
    pub(crate) fn finish_generator(&mut self, id: FuncId, f: hir::Function) {
        let info = &mut self.funcs[id.0 as usize];
        info.state = CheckState::Done;
        info.hir = Some(f);
    }
}
