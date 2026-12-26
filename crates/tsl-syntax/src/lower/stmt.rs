//! Statements.

use oxc_ast::ast as o;
use oxc_span::GetSpan;
use tsl_diagnostics::{codes, Span};

use super::Lowerer;
use crate::ast::*;

impl Lowerer {
    /// Lowers one statement. Declarations with several declarators expand
    /// to several statements, so the result is pushed into `out`.
    pub(super) fn stmt_into(&mut self, stmt: &o::Statement<'_>, out: &mut Vec<Stmt>) {
        let span = self.span(stmt.span());
        let kind = match stmt {
            o::Statement::VariableDeclaration(d) => {
                if let Some((name, c)) = self.class_binding(d) {
                    match self.local_class(c, Some(name)) {
                        Some(k) => k,
                        None => return,
                    }
                } else if self.has_generic_fn_binding(d) {
                    match self.lower_generic_fn_binding(d, false) {
                        Some(decl) => self.local_generic_fn(decl),
                        None => return,
                    }
                } else {
                    self.var_decl(d, out);
                    return;
                }
            }
            o::Statement::ExpressionStatement(e) => match self.expr(&e.expression) {
                Some(e) => StmtKind::Expr(e),
                None => return,
            },
            o::Statement::ReturnStatement(r) => {
                let value = match &r.argument {
                    Some(e) => match self.expr(e) {
                        Some(e) => Some(e),
                        None => return,
                    },
                    None => None,
                };
                StmtKind::Return(value)
            }
            o::Statement::IfStatement(i) => {
                let (Some(cond), Some(then)) = (self.expr(&i.test), self.stmt_boxed(&i.consequent))
                else {
                    return;
                };
                let else_ = match &i.alternate {
                    Some(a) => match self.stmt_boxed(a) {
                        Some(s) => Some(s),
                        None => return,
                    },
                    None => None,
                };
                StmtKind::If { cond, then, else_ }
            }
            o::Statement::WhileStatement(w) => {
                let (Some(cond), Some(body)) = (self.expr(&w.test), self.stmt_boxed(&w.body))
                else {
                    return;
                };
                StmtKind::While { cond, body }
            }
            o::Statement::DoWhileStatement(w) => {
                let (Some(body), Some(cond)) = (self.stmt_boxed(&w.body), self.expr(&w.test))
                else {
                    return;
                };
                StmtKind::DoWhile { body, cond }
            }
            o::Statement::ForStatement(f) => match self.lower_for(f) {
                Some(k) => k,
                None => return,
            },
            o::Statement::BreakStatement(b) => StmtKind::Break(
                b.label
                    .as_ref()
                    .map(|l| self.ident(l.name.as_str(), l.span)),
            ),
            o::Statement::ContinueStatement(c) => StmtKind::Continue(
                c.label
                    .as_ref()
                    .map(|l| self.ident(l.name.as_str(), l.span)),
            ),
            o::Statement::BlockStatement(b) => {
                let mut stmts = Vec::new();
                for s in &b.body {
                    self.stmt_into(s, &mut stmts);
                }
                StmtKind::Block(Block {
                    stmts: stmts.into(),
                    span: self.span(b.span),
                })
            }
            o::Statement::LabeledStatement(l) => {
                let Some(body) = self.stmt_boxed(&l.body) else {
                    return;
                };
                StmtKind::Labeled {
                    label: self.ident(l.label.name.as_str(), l.label.span),
                    body,
                }
            }
            o::Statement::EmptyStatement(_) => StmtKind::Empty,
            o::Statement::WithStatement(w) => {
                self.unsupported(
                    codes::WITH,
                    "`with` statements are not supported",
                    "`with` is not allowed in strict mode; refer to the object explicitly",
                    w.span,
                );
                return;
            }
            o::Statement::FunctionDeclaration(f)
                if f.this_param.as_ref().is_some_and(|t| {
                    !t.type_annotation
                        .as_ref()
                        .is_some_and(|t| matches!(t.type_annotation, o::TSType::TSVoidKeyword(_)))
                }) =>
            {
                self.not_implemented(
                    "a function with a `this` parameter inside a function",
                    f.span,
                );
                return;
            }
            o::Statement::FunctionDeclaration(f) => match self.function(f, false) {
                Some(f) if !f.type_params.is_empty() => self.local_generic_fn(f),
                Some(f) => StmtKind::Function(f),
                None => return,
            },
            o::Statement::ClassDeclaration(c) => {
                if !c.decorators.is_empty() {
                    self.unsupported(
                        codes::DECORATOR,
                        "decorators are not supported",
                        "call a wrapper function explicitly instead",
                        c.decorators[0].span,
                    );
                    return;
                }
                match self.local_class(c, None) {
                    Some(k) => k,
                    None => return,
                }
            }
            o::Statement::SwitchStatement(s) => match self.lower_switch(s) {
                Some(k) => k,
                None => return,
            },
            o::Statement::ThrowStatement(s) => match self.expr(&s.argument) {
                Some(e) => StmtKind::Throw(e),
                None => return,
            },
            o::Statement::TryStatement(s) => match self.lower_try(s, span, out) {
                Some(k) => k,
                None => return,
            },
            o::Statement::ForOfStatement(s) => match self.lower_for_of(s) {
                Some(k) => k,
                None => return,
            },
            o::Statement::ForInStatement(s) => match self.lower_for_in(s) {
                Some(k) => k,
                None => return,
            },
            // A local type alias: hoisted (see `local_type`).
            o::Statement::TSTypeAliasDeclaration(d) => match self.type_alias(d) {
                Some(item) => self.local_type(item),
                None => return,
            },
            other => {
                self.not_implemented("this statement", other.span());
                return;
            }
        };
        out.push(Stmt { kind, span });
    }

    /// Lowers `for (init; test; update) body`.
    /// `None` after reporting an error.
    fn lower_for(&mut self, f: &o::ForStatement<'_>) -> Option<StmtKind> {
        let init = match &f.init {
            None => None,
            Some(o::ForStatementInit::VariableDeclaration(d)) => {
                let mut init_stmts = Vec::new();
                self.var_decl(d, &mut init_stmts);
                if init_stmts.len() > 1 {
                    // Several declarations: a block of them (its
                    // variables belong to the loop, see `For`).
                    let span = self.span(d.span);
                    Some(Box::new(Stmt {
                        kind: StmtKind::Block(Block {
                            stmts: init_stmts.into(),
                            span,
                        }),
                        span,
                    }))
                } else {
                    {
                        let s = init_stmts.pop()?;
                        Some(Box::new(s))
                    }
                }
            }
            Some(init) => {
                let e = init.to_expression();
                {
                    let e = self.expr(e)?;
                    Some(Box::new(Stmt {
                        span: e.span,
                        kind: StmtKind::Expr(e),
                    }))
                }
            }
        };
        let cond = match &f.test {
            Some(t) => {
                let e = self.expr(t)?;
                Some(e)
            }
            None => None,
        };
        let update = match &f.update {
            Some(t) => {
                let e = self.expr(t)?;
                Some(e)
            }
            None => None,
        };
        let body = self.stmt_boxed(&f.body)?;
        Some(StmtKind::For {
            init,
            cond,
            update,
            body,
        })
    }

    /// Lowers a `switch` statement.
    /// `None` after reporting an error.
    fn lower_switch(&mut self, s: &o::SwitchStatement<'_>) -> Option<StmtKind> {
        let disc = self.expr(&s.discriminant)?;
        let mut cases = Vec::new();
        for c in &s.cases {
            let test = match &c.test {
                Some(t) => {
                    let e = self.expr(t)?;
                    Some(e)
                }
                None => None,
            };
            let mut body = Vec::new();
            for st in &c.consequent {
                self.stmt_into(st, &mut body);
            }
            cases.push(SwitchCase { test, body });
        }
        Some(StmtKind::Switch { disc, cases })
    }

    /// Lowers `try`/`catch`/`finally`; a destructuring catch parameter is
    /// pushed to `out` directly (then `None`). `None` after reporting an error.
    fn lower_try(
        &mut self,
        s: &o::TryStatement<'_>,
        span: Span,
        out: &mut Vec<Stmt>,
    ) -> Option<StmtKind> {
        let body = self.block(&s.block);
        let catch = match &s.handler {
            None => None,
            Some(h) => {
                let param = match &h.param {
                    None => None,
                    Some(p) => {
                        let o::BindingPattern::BindingIdentifier(id) = &p.pattern else {
                            // `catch ({ message })`: the error is
                            // bound to an internal name, then
                            // destructured.
                            let pattern = self.binding_pattern(&p.pattern)?;
                            let name = self.ident("#catch", p.span);
                            let mut body = self.block(&h.body);
                            body.stmts
                                .insert(0, self.destructure_stmt(LetKind::Const, pattern, &name));
                            let finally = s.finalizer.as_ref().map(|f| self.block(f));
                            let kind = StmtKind::Try {
                                body: self.block(&s.block),
                                catch: Some(CatchClause {
                                    param: Some((name, None)),
                                    body,
                                }),
                                finally,
                            };
                            out.push(Stmt { kind, span });
                            return None;
                        };
                        let ty = match &p.type_annotation {
                            Some(t) => {
                                let t = self.type_expr(&t.type_annotation)?;
                                Some(t)
                            }
                            None => None,
                        };
                        Some((self.ident(id.name.as_str(), id.span), ty))
                    }
                };
                Some(CatchClause {
                    param,
                    body: self.block(&h.body),
                })
            }
        };
        let finally = s.finalizer.as_ref().map(|f| self.block(f));
        Some(StmtKind::Try {
            body,
            catch,
            finally,
        })
    }

    /// Lowers `for [await] (left of right) body`, with `using`, destructuring
    /// and assignment targets desugared to a temporary element. `None` after
    /// reporting an error.
    fn lower_for_of(&mut self, s: &o::ForOfStatement<'_>) -> Option<StmtKind> {
        let is_await = s.r#await;
        let (Some(iterable), Some(body)) = (self.expr(&s.right), self.stmt_boxed(&s.body)) else {
            return None;
        };
        Some(match &s.left {
            o::ForStatementLeft::VariableDeclaration(d) => {
                let (kind, using_async) = match d.kind {
                    o::VariableDeclarationKind::Let => (LetKind::Let, None),
                    o::VariableDeclarationKind::Const => (LetKind::Const, None),
                    o::VariableDeclarationKind::Using => (LetKind::Const, Some(false)),
                    o::VariableDeclarationKind::AwaitUsing => (LetKind::Const, Some(true)),
                    _ => {
                        self.not_implemented("this `for...of` declaration", d.span);
                        return None;
                    }
                };
                let [decl] = d.declarations.as_slice() else {
                    self.not_implemented("several declarations in `for...of`", d.span);
                    return None;
                };
                if decl.type_annotation.is_some() {
                    self.not_implemented("a type annotation in `for...of`", decl.span);
                    return None;
                }
                if let Some(is_async_using) = using_async {
                    let o::BindingPattern::BindingIdentifier(id) = &decl.id else {
                        self.not_implemented(
                            "destructuring in `for (using ... of ...)`",
                            decl.span,
                        );
                        return None;
                    };
                    let tmp = self.ident("#using_item", decl.span);
                    let u_stmt = Stmt {
                        kind: StmtKind::Using {
                            name: self.ident(id.name.as_str(), id.span),
                            ty: None,
                            init: Expr {
                                kind: ExprKind::Ident(tmp.clone()),
                                span: self.span(decl.span),
                            },
                            is_async: is_async_using,
                        },
                        span: self.span(decl.span),
                    };
                    let body_span = body.span;
                    StmtKind::ForOf {
                        kind: LetKind::Const,
                        name: tmp,
                        iterable,
                        body: Box::new(Stmt {
                            kind: StmtKind::Block(Block {
                                stmts: vec![u_stmt, *body].into(),
                                span: body_span,
                            }),
                            span: body_span,
                        }),
                        is_await,
                    }
                } else {
                    match &decl.id {
                        o::BindingPattern::BindingIdentifier(id) => StmtKind::ForOf {
                            kind,
                            name: self.ident(id.name.as_str(), id.span),
                            iterable,
                            body,
                            is_await,
                        },
                        other => {
                            let pattern = self.binding_pattern(other)?;
                            let name = self.ident("#elem", decl.span);
                            let first = self.destructure_stmt(kind, pattern, &name);
                            let body_span = body.span;
                            StmtKind::ForOf {
                                kind: LetKind::Const,
                                name,
                                iterable,
                                body: Box::new(Stmt {
                                    kind: StmtKind::Block(Block {
                                        stmts: vec![first, *body].into(),
                                        span: body_span,
                                    }),
                                    span: body_span,
                                }),
                                is_await,
                            }
                        }
                    }
                }
            }
            other => {
                let Some(target) = other.as_assignment_target() else {
                    self.not_implemented("this `for...of` target", s.left.span());
                    return None;
                };
                let pat = self.assign_target(target)?;
                let tmp = self.ident("#elem", s.left.span());
                let val = Expr {
                    kind: ExprKind::Ident(tmp.clone()),
                    span: self.span(s.left.span()),
                };
                let assign_expr = match pat {
                    Pattern::Target(t) => Expr {
                        kind: ExprKind::Assign {
                            op: None,
                            target: Box::new(t),
                            value: Box::new(val),
                        },
                        span: self.span(s.left.span()),
                    },
                    pattern => Expr {
                        kind: ExprKind::AssignPattern {
                            pattern: Box::new(pattern),
                            value: Box::new(val),
                        },
                        span: self.span(s.left.span()),
                    },
                };
                let first = Stmt {
                    kind: StmtKind::Expr(assign_expr),
                    span: self.span(s.left.span()),
                };
                let body_span = body.span;
                StmtKind::ForOf {
                    kind: LetKind::Const,
                    name: tmp,
                    iterable,
                    body: Box::new(Stmt {
                        kind: StmtKind::Block(Block {
                            stmts: vec![first, *body].into(),
                            span: body_span,
                        }),
                        span: body_span,
                    }),
                    is_await,
                }
            }
        })
    }

    /// Lowers `for (left in right) body`, with an assignment target desugared
    /// to a temporary key. `None` after reporting an error.
    fn lower_for_in(&mut self, s: &o::ForInStatement<'_>) -> Option<StmtKind> {
        let (Some(object), Some(body)) = (self.expr(&s.right), self.stmt_boxed(&s.body)) else {
            return None;
        };
        Some(match &s.left {
            o::ForStatementLeft::VariableDeclaration(d) => {
                let kind = match d.kind {
                    o::VariableDeclarationKind::Let => LetKind::Let,
                    o::VariableDeclarationKind::Const => LetKind::Const,
                    o::VariableDeclarationKind::Var => LetKind::Var,
                    _ => {
                        self.not_implemented("this `for...in` declaration", d.span);
                        return None;
                    }
                };
                let [decl] = d.declarations.as_slice() else {
                    self.not_implemented("several declarations in `for...in`", d.span);
                    return None;
                };
                let o::BindingPattern::BindingIdentifier(id) = &decl.id else {
                    self.not_implemented("destructuring in `for...in`", decl.span);
                    return None;
                };
                StmtKind::ForIn {
                    kind,
                    name: self.ident(id.name.as_str(), id.span),
                    object,
                    body,
                }
            }
            other => {
                let Some(target) = other.as_assignment_target() else {
                    self.not_implemented("this `for...in` target", s.left.span());
                    return None;
                };
                let pat = self.assign_target(target)?;
                let tmp = self.ident("#key", s.left.span());
                let val = Expr {
                    kind: ExprKind::Ident(tmp.clone()),
                    span: self.span(s.left.span()),
                };
                let assign_expr = match pat {
                    Pattern::Target(t) => Expr {
                        kind: ExprKind::Assign {
                            op: None,
                            target: Box::new(t),
                            value: Box::new(val),
                        },
                        span: self.span(s.left.span()),
                    },
                    pattern => Expr {
                        kind: ExprKind::AssignPattern {
                            pattern: Box::new(pattern),
                            value: Box::new(val),
                        },
                        span: self.span(s.left.span()),
                    },
                };
                let first = Stmt {
                    kind: StmtKind::Expr(assign_expr),
                    span: self.span(s.left.span()),
                };
                let body_span = body.span;
                StmtKind::ForIn {
                    kind: LetKind::Const,
                    name: tmp,
                    object,
                    body: Box::new(Stmt {
                        kind: StmtKind::Block(Block {
                            stmts: vec![first, *body].into(),
                            span: body_span,
                        }),
                        span: body_span,
                    }),
                }
            }
        })
    }

    fn block(&mut self, b: &o::BlockStatement<'_>) -> Block {
        let mut stmts = Vec::new();
        for s in &b.body {
            self.stmt_into(s, &mut stmts);
        }
        Block {
            stmts: stmts.into(),
            span: self.span(b.span),
        }
    }

    fn stmt_boxed(&mut self, stmt: &o::Statement<'_>) -> Option<Box<Stmt>> {
        let before = self.diags.len();
        let mut out = Vec::new();
        self.stmt_into(stmt, &mut out);
        if self.diags.len() != before && out.is_empty() {
            return None;
        }
        let span = self.span(stmt.span());
        Some(Box::new(match out.len() {
            1 => out.pop().unwrap(),
            _ => Stmt {
                kind: StmtKind::Block(Block {
                    stmts: out.into(),
                    span,
                }),
                span,
            },
        }))
    }

    pub(super) fn var_decl(&mut self, d: &o::VariableDeclaration<'_>, out: &mut Vec<Stmt>) {
        if matches!(
            d.kind,
            o::VariableDeclarationKind::Using | o::VariableDeclarationKind::AwaitUsing
        ) {
            let is_async = d.kind == o::VariableDeclarationKind::AwaitUsing;
            for decl in &d.declarations {
                let o::BindingPattern::BindingIdentifier(id) = &decl.id else {
                    self.not_implemented("destructuring in `using` declarations", decl.span);
                    continue;
                };
                let ty = decl
                    .type_annotation
                    .as_ref()
                    .and_then(|t| self.type_expr(&t.type_annotation));
                let Some(init) = decl.init.as_ref().and_then(|e| self.expr(e)) else {
                    self.not_implemented("`using` declaration without an initializer", decl.span);
                    continue;
                };
                out.push(Stmt {
                    kind: StmtKind::Using {
                        name: self.ident(id.name.as_str(), id.span),
                        ty,
                        init,
                        is_async,
                    },
                    span: self.span(decl.span),
                });
            }
            return;
        }
        let kind = match d.kind {
            o::VariableDeclarationKind::Let => LetKind::Let,
            o::VariableDeclarationKind::Const => LetKind::Const,
            o::VariableDeclarationKind::Var => LetKind::Var,
            _ => unreachable!(),
        };
        for decl in &d.declarations {
            if let (o::BindingPattern::ObjectPattern(op), Some(init)) = (&decl.id, &decl.init) {
                if op
                    .properties
                    .iter()
                    .any(|p| self.static_property_key(&p.key).is_none())
                {
                    self.computed_key_pattern(kind, op, init, out);
                    continue;
                }
            }
            let o::BindingPattern::BindingIdentifier(id) = &decl.id else {
                let Some(pattern) = self.binding_pattern(&decl.id) else {
                    continue;
                };
                let ty = decl
                    .type_annotation
                    .as_ref()
                    .and_then(|t| self.type_expr(&t.type_annotation));
                let Some(init) = decl.init.as_ref().and_then(|e| self.expr(e)) else {
                    if decl.init.is_none() {
                        self.not_implemented("destructuring without a value", decl.span);
                    }
                    continue;
                };
                out.push(Stmt {
                    kind: StmtKind::LetPattern {
                        kind,
                        pattern,
                        ty,
                        init,
                    },
                    span: self.span(decl.span),
                });
                continue;
            };
            if id.name.as_str() == "arguments" {
                self.arguments(id.span);
            }
            let mut ty = decl
                .type_annotation
                .as_ref()
                .and_then(|t| self.type_expr(&t.type_annotation));
            if let (true, Some(t), None, LetKind::Let) = (decl.definite, &ty, &decl.init, kind) {
                // `let x!: T;`
                ty = Some(TypeExpr::Generic {
                    name: self.ident(crate::ast::DEFINITE_TYPE, decl.span),
                    args: vec![t.clone()],
                    span: self.span(decl.span),
                });
            }
            let init = match &decl.init {
                Some(e) => match self.expr(e) {
                    Some(e) => Some(e),
                    None => continue,
                },
                None => None,
            };
            out.push(Stmt {
                kind: StmtKind::Let {
                    kind,
                    name: self.ident(id.name.as_str(), id.span),
                    ty,
                    init,
                },
                span: self.span(decl.span),
            });
        }
    }
}
