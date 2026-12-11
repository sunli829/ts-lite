//! Moves `await`s out of expressions (M6.1).
//!
//! The async rewrite (see `generator`) suspends only at statements of the
//! forms `await p;`, `x = await p;`, `const x = await p;` and
//! `return await p;`. Before checking, every other `await` is moved into a
//! statement `const #avN = await p;` placed before the statement that used
//! it, which then reads `#avN`. Loop conditions with `await` become
//! `while (true) { ...; if (!cond) break; ... }`. Awaits are therefore
//! evaluated before the rest of their statement; an `await` in a branch
//! that may not run (`a && await b`, `c ? await x : y`) is not supported.

use tsl_diagnostics::Span;
use tsl_syntax::ast;

/// The direct subexpressions of `e`, in evaluation order (not looking into
/// functions).
fn children(e: &ast::Expr) -> Vec<&ast::Expr> {
    use ast::ExprKind as E;
    match &e.kind {
        E::AssignPattern { value, .. } => vec![value],
        E::Comma(xs) | E::Array(xs) | E::Template { exprs: xs, .. } => xs.iter().collect(),
        E::Spread(x)
        | E::Await(x)
        | E::NonNull(x)
        | E::Chain(x)
        | E::Instantiation { expr: x, .. }
        | E::As { expr: x, .. }
        | E::Satisfies { expr: x, .. }
        | E::Unary { expr: x, .. }
        | E::Update { target: x, .. }
        | E::Member { object: x, .. }
        | E::InstanceOf { expr: x, .. } => vec![x],
        E::Yield { arg, .. } => arg.iter().map(|x| &**x).collect(),
        E::Binary { lhs, rhs, .. } | E::Logical { lhs, rhs, .. } => vec![lhs, rhs],
        E::Assign { target, value, .. } => vec![target, value],
        E::Call { callee, args, .. } => std::iter::once(&**callee).chain(args).collect(),
        E::Cond { cond, then, else_ } => vec![cond, then, else_],
        E::Index { object, index, .. } => vec![object, index],
        E::Object(props) => props.iter().map(|(_, v)| v).collect(),
        E::New { args, .. } => args.iter().collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn children_mut(e: &mut ast::Expr) -> Vec<&mut ast::Expr> {
    use ast::ExprKind as E;
    match &mut e.kind {
        E::AssignPattern { value, .. } => vec![value],
        E::Comma(xs) | E::Array(xs) | E::Template { exprs: xs, .. } => xs.iter_mut().collect(),
        E::Spread(x)
        | E::Await(x)
        | E::NonNull(x)
        | E::Chain(x)
        | E::Instantiation { expr: x, .. }
        | E::As { expr: x, .. }
        | E::Satisfies { expr: x, .. }
        | E::Unary { expr: x, .. }
        | E::Update { target: x, .. }
        | E::Member { object: x, .. }
        | E::InstanceOf { expr: x, .. } => vec![x],
        E::Yield { arg, .. } => arg.iter_mut().map(|x| &mut **x).collect(),
        E::Binary { lhs, rhs, .. } | E::Logical { lhs, rhs, .. } => vec![lhs, rhs],
        E::Assign { target, value, .. } => vec![target, value],
        E::Call { callee, args, .. } => std::iter::once(&mut **callee).chain(args).collect(),
        E::Cond { cond, then, else_ } => vec![cond, then, else_],
        E::Index { object, index, .. } => vec![object, index],
        E::Object(props) => props.iter_mut().map(|(_, v)| v).collect(),
        E::New { args, .. } => args.iter_mut().collect(),
        _ => Vec::new(),
    }
}

fn has_await(e: &ast::Expr) -> bool {
    matches!(e.kind, ast::ExprKind::Await(_)) || children(e).into_iter().any(has_await)
}

pub(crate) struct Lifter {
    count: usize,
    pub errors: Vec<(String, Span)>,
    /// The `await`s already reported as unsupported.
    pub reported: Vec<Span>,
}

fn await_spans(e: &ast::Expr, out: &mut Vec<Span>) {
    if matches!(e.kind, ast::ExprKind::Await(_)) {
        out.push(e.span);
    }
    for c in children(e) {
        await_spans(c, out);
    }
}

impl Lifter {
    pub(crate) fn new() -> Self {
        Self {
            count: 0,
            errors: Vec::new(),
            reported: Vec::new(),
        }
    }

    /// Replaces the `await`s in `e` by temporaries declared in `out`.
    fn expr(&mut self, e: &mut ast::Expr, out: &mut Vec<ast::Stmt>) {
        use ast::ExprKind as E;
        match &mut e.kind {
            E::Lambda(_) => return,
            E::Logical { lhs, rhs, .. } => {
                self.expr(lhs, out);
                if has_await(rhs) {
                    self.unsupported_in("`await` on the right of `&&`, `||` or `??`", rhs);
                }
                return;
            }
            E::Cond { cond, then, else_ } => {
                self.expr(cond, out);
                for b in [then, else_] {
                    if has_await(b) {
                        self.unsupported_in("`await` in a branch of `?:`", b);
                    }
                }
                return;
            }
            _ => {}
        }
        for c in children_mut(e) {
            self.expr(c, out);
        }
        if matches!(e.kind, E::Await(_)) {
            self.count += 1;
            let name = format!("#av{}", self.count);
            let span = e.span;
            let value = std::mem::replace(
                e,
                ast::Expr {
                    kind: E::Ident(ast::Ident {
                        name: name.clone(),
                        span,
                    }),
                    span,
                },
            );
            out.push(ast::Stmt {
                kind: ast::StmtKind::Let {
                    kind: ast::LetKind::Const,
                    name: ast::Ident { name, span },
                    ty: None,
                    init: Some(value),
                },
                span,
            });
        }
    }

    fn unsupported_in(&mut self, what: &str, e: &ast::Expr) {
        await_spans(e, &mut self.reported);
        self.unsupported(what, e.span);
    }

    fn unsupported(&mut self, what: &str, span: Span) {
        self.errors
            .push((format!("{what} is not supported yet"), span));
    }

    pub(crate) fn block(&mut self, stmts: &[ast::Stmt]) -> Vec<ast::Stmt> {
        let mut out = Vec::new();
        // Function declarations (hoisted first) become named function
        // expressions: the state machine has no function declarations.
        let order =
            crate::closure::hoist_order(stmts).unwrap_or_else(|| (0..stmts.len()).collect());
        for i in order {
            let s = &stmts[i];
            match &s.kind {
                ast::StmtKind::Function(f) if f.type_params.is_empty() => {
                    let lam = ast::Lambda {
                        name: Some(f.name.clone()),
                        params: f.params.clone(),
                        ret: f.ret.clone(),
                        body: ast::LambdaBody::Block(f.body.clone()),
                        is_arrow: false,
                        is_async: f.is_async,
                        span: f.span,
                    };
                    out.push(ast::Stmt {
                        kind: ast::StmtKind::Let {
                            kind: ast::LetKind::Const,
                            name: f.name.clone(),
                            ty: None,
                            init: Some(ast::Expr {
                                kind: ast::ExprKind::Lambda(Box::new(lam)),
                                span: f.span,
                            }),
                        },
                        span: s.span,
                    });
                }
                _ => self.stmt(s, &mut out),
            }
        }
        out
    }

    fn boxed(&mut self, s: &ast::Stmt) -> Box<ast::Stmt> {
        let mut out = Vec::new();
        self.stmt(s, &mut out);
        Box::new(match out.len() {
            1 => out.pop().expect("one statement"),
            _ => ast::Stmt {
                kind: ast::StmtKind::Block(ast::Block {
                    stmts: out,
                    span: s.span,
                }),
                span: s.span,
            },
        })
    }

    /// Lifts the awaits of `s`, appending the result to `out`.
    fn stmt(&mut self, s: &ast::Stmt, out: &mut Vec<ast::Stmt>) {
        use ast::StmtKind as S;
        let span = s.span;
        // Already a suspension point: lift only inside the operand.
        if crate::generator::await_slot(s) {
            let mut s = s.clone();
            let operand = match &mut s.kind {
                S::Expr(ast::Expr {
                    kind: ast::ExprKind::Assign { value, .. },
                    ..
                }) if matches!(value.kind, ast::ExprKind::Await(_)) => value,
                S::Expr(x) | S::Let { init: Some(x), .. } | S::Return(Some(x)) => x,
                _ => unreachable!("await slot"),
            };
            if let ast::ExprKind::Await(inner) = &mut operand.kind {
                self.expr(inner, out);
            }
            out.push(s);
            return;
        }
        let mut s = s.clone();
        match &mut s.kind {
            S::Expr(x) | S::Return(Some(x)) | S::Throw(x) => self.expr(x, out),
            S::Let { init: Some(x), .. } | S::LetPattern { init: x, .. } => self.expr(x, out),
            S::If { cond, then, else_ } => {
                self.expr(cond, out);
                *then = self.boxed(then);
                if let Some(x) = else_ {
                    *x = self.boxed(x);
                }
            }
            S::While { cond, body } => {
                let mut pre = Vec::new();
                self.expr(cond, &mut pre);
                *body = self.boxed(body);
                if !pre.is_empty() {
                    // while (true) { pre; if (!cond) break; body }
                    pre.push(ast::Stmt {
                        kind: S::If {
                            cond: ast::Expr {
                                kind: ast::ExprKind::Unary {
                                    op: ast::UnaryOp::Not,
                                    expr: Box::new(cond.clone()),
                                },
                                span: cond.span,
                            },
                            then: Box::new(ast::Stmt {
                                kind: S::Break(None),
                                span,
                            }),
                            else_: None,
                        },
                        span,
                    });
                    pre.push((**body).clone());
                    *cond = ast::Expr {
                        kind: ast::ExprKind::Bool(true),
                        span: cond.span,
                    };
                    **body = ast::Stmt {
                        kind: S::Block(ast::Block { stmts: pre, span }),
                        span,
                    };
                }
            }
            S::DoWhile { body, cond } => {
                if has_await(cond) {
                    self.unsupported_in("`await` in the condition of `do...while`", cond);
                }
                *body = self.boxed(body);
            }
            S::For {
                init,
                cond,
                update,
                body,
            } => {
                if let Some(i) = init {
                    let mut pre = Vec::new();
                    self.stmt(i, &mut pre);
                    if pre.len() > 1 {
                        // The awaits of the initializer run before the loop.
                        let last = pre.pop().expect("initializer");
                        out.extend(pre);
                        **i = last;
                    }
                }
                for x in cond.iter().chain(update.iter()) {
                    if has_await(x) {
                        await_spans(x, &mut self.reported);
                        self.unsupported("`await` in the condition or update of `for`", x.span);
                    }
                }
                *body = self.boxed(body);
            }
            S::ForOf {
                iterable: x, body, ..
            }
            | S::ForIn {
                object: x, body, ..
            } => {
                self.expr(x, out);
                *body = self.boxed(body);
            }
            S::Block(b) => b.stmts = self.block(&b.stmts),
            S::Labeled { body, .. } => {
                // Statements lifted out of the loop go before the label.
                let mut inner = Vec::new();
                self.stmt(body, &mut inner);
                let last = inner.pop().expect("labeled statement");
                out.extend(inner);
                **body = last;
            }
            S::Try {
                body,
                catch,
                finally,
            } => {
                body.stmts = self.block(&body.stmts);
                if let Some(c) = catch {
                    c.body.stmts = self.block(&c.body.stmts);
                }
                if let Some(f) = finally {
                    f.stmts = self.block(&f.stmts);
                }
            }
            S::Switch { disc, cases } => {
                self.expr(disc, out);
                for c in cases {
                    if let Some(t) = c.test.as_ref().filter(|t| has_await(t)) {
                        self.unsupported_in("`await` in a `case` value", t);
                    }
                    c.body = self.block(&c.body);
                }
            }
            _ => {}
        }
        out.push(s);
    }
}
