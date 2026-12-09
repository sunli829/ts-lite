//! Lowering from the oxc AST to the ts-lite AST.
//!
//! This is where syntax that ts-lite rejects is reported: features that are
//! unsupported by design get `TSL1xxx` codes, features that are planned but
//! not implemented yet get [`codes::NOT_IMPLEMENTED`].

use oxc_ast::ast as o;
use oxc_span::GetSpan;
use tsl_diagnostics::{codes, Diagnostic, Diagnostics, FileId, Span};

use crate::ast::*;

pub(crate) struct Lowerer {
    file: FileId,
    pub(crate) diags: Diagnostics,
}

impl Lowerer {
    pub(crate) fn new(file: FileId) -> Self {
        Self {
            file,
            diags: Diagnostics::new(),
        }
    }

    fn span(&self, s: oxc_span::Span) -> Span {
        Span::new(self.file, s.start, s.end)
    }

    fn not_implemented(&mut self, what: &str, s: oxc_span::Span) {
        self.diags.push(
            Diagnostic::error(
                codes::NOT_IMPLEMENTED,
                format!("{what} is not implemented yet"),
            )
            .with_span(self.span(s)),
        );
    }

    fn unsupported(&mut self, code: &'static str, msg: &str, help: &str, s: oxc_span::Span) {
        self.diags.push(
            Diagnostic::error(code, msg.to_string())
                .with_span(self.span(s))
                .with_help(help.to_string()),
        );
    }

    fn ident(&self, name: &str, s: oxc_span::Span) -> Ident {
        Ident {
            name: name.to_string(),
            span: self.span(s),
        }
    }

    pub(crate) fn module(&mut self, program: &o::Program<'_>) -> Module {
        let mut items = Vec::new();
        for stmt in &program.body {
            self.top_level(stmt, &mut items);
        }
        Module {
            file: self.file,
            items,
        }
    }

    fn top_level(&mut self, stmt: &o::Statement<'_>, items: &mut Vec<Item>) {
        match stmt {
            o::Statement::FunctionDeclaration(f) => {
                if let Some(f) = self.function(f, false) {
                    items.push(Item::Function(f));
                }
            }
            o::Statement::ExportNamedDeclaration(e) => {
                self.not_implemented("`export { ... }` lists", e.span);
            }
            o::Statement::ExportDeclaration(e) => match &e.declaration {
                o::Declaration::FunctionDeclaration(f) => {
                    if let Some(f) = self.function(f, true) {
                        items.push(Item::Function(f));
                    }
                }
                other => self.not_implemented("exporting this declaration", other.span()),
            },
            o::Statement::ImportDeclaration(i) => self.not_implemented("`import`", i.span),
            _ => {
                let mut out = Vec::new();
                self.stmt_into(stmt, &mut out);
                items.extend(out.into_iter().map(Item::Stmt));
            }
        }
    }

    fn function(&mut self, f: &o::Function<'_>, exported: bool) -> Option<FnDecl> {
        if f.generator {
            self.not_implemented("generator functions", f.span);
            return None;
        }
        if f.r#async {
            self.not_implemented("`async` functions", f.span);
            return None;
        }
        if f.type_parameters.is_some() {
            self.not_implemented("generic functions", f.span);
            return None;
        }
        if f.this_param.is_some() {
            self.not_implemented("`this` parameters", f.span);
            return None;
        }
        let Some(id) = &f.id else {
            self.not_implemented("anonymous function declarations", f.span);
            return None;
        };
        let Some(body) = &f.body else {
            self.not_implemented("function overload signatures", f.span);
            return None;
        };
        let params = self.params(&f.params)?;
        let ret = f
            .return_type
            .as_ref()
            .and_then(|t| self.type_expr(&t.type_annotation));
        let body = self.function_body(body);
        Some(FnDecl {
            name: self.ident(id.name.as_str(), id.span),
            params,
            ret,
            body,
            exported,
            span: self.span(f.span),
        })
    }

    fn params(&mut self, params: &o::FormalParameters<'_>) -> Option<Vec<Param>> {
        if let Some(rest) = &params.rest {
            self.not_implemented("rest parameters", rest.span);
            return None;
        }
        let mut out = Vec::new();
        for p in &params.items {
            if !p.decorators.is_empty() {
                self.unsupported(
                    codes::DECORATOR,
                    "decorators are not supported",
                    "call a wrapper function explicitly instead",
                    p.span,
                );
                return None;
            }
            if p.initializer.is_some() || p.optional {
                self.not_implemented("optional and default parameters", p.span);
                return None;
            }
            if p.accessibility.is_some() || p.readonly {
                self.not_implemented("parameter properties", p.span);
                return None;
            }
            let o::BindingPattern::BindingIdentifier(id) = &p.pattern else {
                self.not_implemented("destructuring parameters", p.span);
                return None;
            };
            if id.name.as_str() == "arguments" {
                self.arguments(id.span);
            }
            let ty = p
                .type_annotation
                .as_ref()
                .and_then(|t| self.type_expr(&t.type_annotation));
            out.push(Param {
                name: self.ident(id.name.as_str(), id.span),
                ty,
                span: self.span(p.span),
            });
        }
        Some(out)
    }

    fn function_body(&mut self, body: &o::FunctionBody<'_>) -> Block {
        let mut stmts = Vec::new();
        for s in &body.statements {
            self.stmt_into(s, &mut stmts);
        }
        Block {
            stmts,
            span: self.span(body.span),
        }
    }

    fn type_expr(&mut self, t: &o::TSType<'_>) -> Option<TypeExpr> {
        let keyword = |name: &str, s: oxc_span::Span| Some(TypeExpr::Named(self.ident(name, s)));
        match t {
            o::TSType::TSNumberKeyword(k) => keyword("number", k.span),
            o::TSType::TSBooleanKeyword(k) => keyword("boolean", k.span),
            o::TSType::TSStringKeyword(k) => keyword("string", k.span),
            o::TSType::TSVoidKeyword(k) => keyword("void", k.span),
            o::TSType::TSArrayType(a) => {
                let elem = self.type_expr(&a.element_type)?;
                Some(TypeExpr::Array(Box::new(elem), self.span(a.span)))
            }
            o::TSType::TSTypeReference(r) => {
                let name = match &r.type_name {
                    o::TSTypeName::IdentifierReference(id) => self.ident(id.name.as_str(), id.span),
                    other => {
                        self.not_implemented("qualified type names", other.span());
                        return None;
                    }
                };
                match &r.type_arguments {
                    None => Some(TypeExpr::Named(name)),
                    Some(args) => {
                        let mut out = Vec::new();
                        for a in &args.params {
                            out.push(self.type_expr(a)?);
                        }
                        Some(TypeExpr::Generic {
                            name,
                            args: out,
                            span: self.span(r.span),
                        })
                    }
                }
            }
            o::TSType::TSParenthesizedType(p) => self.type_expr(&p.type_annotation),
            other => {
                self.not_implemented("this kind of type", other.span());
                None
            }
        }
    }

    /// Lowers one statement. Declarations with several declarators expand
    /// to several statements, so the result is pushed into `out`.
    fn stmt_into(&mut self, stmt: &o::Statement<'_>, out: &mut Vec<Stmt>) {
        let span = self.span(stmt.span());
        let kind = match stmt {
            o::Statement::VariableDeclaration(d) => {
                self.var_decl(d, out);
                return;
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
            o::Statement::ForStatement(f) => {
                let init = match &f.init {
                    None => None,
                    Some(o::ForStatementInit::VariableDeclaration(d)) => {
                        let mut init_stmts = Vec::new();
                        self.var_decl(d, &mut init_stmts);
                        if init_stmts.len() > 1 {
                            self.not_implemented("several declarations in a `for` header", d.span);
                            return;
                        }
                        match init_stmts.pop() {
                            Some(s) => Some(Box::new(s)),
                            None => return,
                        }
                    }
                    Some(init) => {
                        let e = init.to_expression();
                        match self.expr(e) {
                            Some(e) => Some(Box::new(Stmt {
                                span: e.span,
                                kind: StmtKind::Expr(e),
                            })),
                            None => return,
                        }
                    }
                };
                let cond = match &f.test {
                    Some(t) => match self.expr(t) {
                        Some(e) => Some(e),
                        None => return,
                    },
                    None => None,
                };
                let update = match &f.update {
                    Some(t) => match self.expr(t) {
                        Some(e) => Some(e),
                        None => return,
                    },
                    None => None,
                };
                let Some(body) = self.stmt_boxed(&f.body) else {
                    return;
                };
                StmtKind::For {
                    init,
                    cond,
                    update,
                    body,
                }
            }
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
                    stmts,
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
            o::Statement::FunctionDeclaration(f) => {
                self.not_implemented("nested function declarations", f.span);
                return;
            }
            o::Statement::ClassDeclaration(c) => {
                if !c.decorators.is_empty() {
                    self.unsupported(
                        codes::DECORATOR,
                        "decorators are not supported",
                        "call a wrapper function explicitly instead",
                        c.decorators[0].span,
                    );
                } else {
                    self.not_implemented("classes", c.span);
                }
                return;
            }
            o::Statement::SwitchStatement(s) => {
                self.not_implemented("`switch` statements", s.span);
                return;
            }
            o::Statement::ThrowStatement(s) => {
                self.not_implemented("`throw`", s.span);
                return;
            }
            o::Statement::TryStatement(s) => {
                self.not_implemented("`try` statements", s.span);
                return;
            }
            o::Statement::ForOfStatement(s) => {
                if s.r#await {
                    self.not_implemented("`for await` loops", s.span);
                    return;
                }
                let o::ForStatementLeft::VariableDeclaration(d) = &s.left else {
                    self.not_implemented("`for...of` without a declaration", s.span);
                    return;
                };
                let kind = match d.kind {
                    o::VariableDeclarationKind::Let => LetKind::Let,
                    o::VariableDeclarationKind::Const => LetKind::Const,
                    _ => {
                        self.not_implemented("this `for...of` declaration", d.span);
                        return;
                    }
                };
                let [decl] = d.declarations.as_slice() else {
                    self.not_implemented("several declarations in `for...of`", d.span);
                    return;
                };
                let o::BindingPattern::BindingIdentifier(id) = &decl.id else {
                    self.not_implemented("destructuring in `for...of`", decl.span);
                    return;
                };
                if decl.type_annotation.is_some() {
                    self.not_implemented("a type annotation in `for...of`", decl.span);
                    return;
                }
                let (Some(iterable), Some(body)) = (self.expr(&s.right), self.stmt_boxed(&s.body))
                else {
                    return;
                };
                StmtKind::ForOf {
                    kind,
                    name: self.ident(id.name.as_str(), id.span),
                    iterable,
                    body,
                }
            }
            o::Statement::ForInStatement(s) => {
                self.not_implemented("`for...in` loops", s.span);
                return;
            }
            other => {
                self.not_implemented("this statement", other.span());
                return;
            }
        };
        out.push(Stmt { kind, span });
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
                kind: StmtKind::Block(Block { stmts: out, span }),
                span,
            },
        }))
    }

    fn var_decl(&mut self, d: &o::VariableDeclaration<'_>, out: &mut Vec<Stmt>) {
        let kind = match d.kind {
            o::VariableDeclarationKind::Let => LetKind::Let,
            o::VariableDeclarationKind::Const => LetKind::Const,
            o::VariableDeclarationKind::Var => {
                self.not_implemented("`var` declarations", d.span);
                return;
            }
            _ => {
                self.not_implemented("`using` declarations", d.span);
                return;
            }
        };
        for decl in &d.declarations {
            let o::BindingPattern::BindingIdentifier(id) = &decl.id else {
                self.not_implemented("destructuring declarations", decl.span);
                continue;
            };
            if id.name.as_str() == "arguments" {
                self.arguments(id.span);
            }
            let ty = decl
                .type_annotation
                .as_ref()
                .and_then(|t| self.type_expr(&t.type_annotation));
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

    fn arguments(&mut self, s: oxc_span::Span) {
        self.unsupported(
            codes::ARGUMENTS,
            "`arguments` is not supported",
            "use a rest parameter such as `...args: number[]`",
            s,
        );
    }

    fn boxed(&mut self, e: &o::Expression<'_>) -> Option<Box<Expr>> {
        self.expr(e).map(Box::new)
    }

    fn expr(&mut self, e: &o::Expression<'_>) -> Option<Expr> {
        let span = self.span(e.span());
        let kind = match e {
            o::Expression::NumericLiteral(n) => {
                let raw = n.raw.as_ref().map(|r| r.as_str()).unwrap_or("");
                let is_int =
                    n.value.fract() == 0.0 && n.value.is_finite() && !raw.contains(['.', 'e', 'E'])
                        || raw.starts_with("0x")
                        || raw.starts_with("0X")
                        || raw.starts_with("0b")
                        || raw.starts_with("0B")
                        || raw.starts_with("0o")
                        || raw.starts_with("0O");
                ExprKind::Number {
                    value: n.value,
                    is_int,
                }
            }
            o::Expression::BooleanLiteral(b) => ExprKind::Bool(b.value),
            o::Expression::StringLiteral(s) => match s.value.as_str() {
                Some(v) => ExprKind::Str(v.to_string()),
                None => {
                    self.not_implemented("strings with lone surrogates", s.span);
                    return None;
                }
            },
            o::Expression::TemplateLiteral(t) => {
                let mut quasis = Vec::new();
                for q in &t.quasis {
                    match q.value.cooked.and_then(|c| c.as_str()) {
                        Some(v) => quasis.push(v.to_string()),
                        None => {
                            self.not_implemented("this template string", q.span);
                            return None;
                        }
                    }
                }
                let mut exprs = Vec::new();
                for x in &t.expressions {
                    exprs.push(self.expr(x)?);
                }
                ExprKind::Template { quasis, exprs }
            }
            o::Expression::Identifier(id) => {
                if id.name.as_str() == "arguments" {
                    self.arguments(id.span);
                    return None;
                }
                ExprKind::Ident(self.ident(id.name.as_str(), id.span))
            }
            o::Expression::ParenthesizedExpression(p) => return self.expr(&p.expression),
            o::Expression::UnaryExpression(u) => {
                let op = match u.operator {
                    o::UnaryOperator::UnaryNegation => UnaryOp::Neg,
                    o::UnaryOperator::UnaryPlus => UnaryOp::Plus,
                    o::UnaryOperator::LogicalNot => UnaryOp::Not,
                    o::UnaryOperator::BitwiseNot => UnaryOp::BitNot,
                    o::UnaryOperator::Typeof => {
                        self.not_implemented("`typeof`", u.span);
                        return None;
                    }
                    o::UnaryOperator::Void => {
                        self.not_implemented("`void` expressions", u.span);
                        return None;
                    }
                    o::UnaryOperator::Delete => {
                        self.not_implemented("`delete`", u.span);
                        return None;
                    }
                };
                ExprKind::Unary {
                    op,
                    expr: self.boxed(&u.argument)?,
                }
            }
            o::Expression::BinaryExpression(b) => {
                let op = match b.operator {
                    o::BinaryOperator::Addition => BinaryOp::Add,
                    o::BinaryOperator::Subtraction => BinaryOp::Sub,
                    o::BinaryOperator::Multiplication => BinaryOp::Mul,
                    o::BinaryOperator::Division => BinaryOp::Div,
                    o::BinaryOperator::Remainder => BinaryOp::Rem,
                    o::BinaryOperator::Exponential => BinaryOp::Exp,
                    o::BinaryOperator::ShiftLeft => BinaryOp::Shl,
                    o::BinaryOperator::ShiftRight => BinaryOp::Shr,
                    o::BinaryOperator::ShiftRightZeroFill => BinaryOp::UShr,
                    o::BinaryOperator::BitwiseAnd => BinaryOp::BitAnd,
                    o::BinaryOperator::BitwiseOR => BinaryOp::BitOr,
                    o::BinaryOperator::BitwiseXOR => BinaryOp::BitXor,
                    o::BinaryOperator::Equality | o::BinaryOperator::StrictEquality => BinaryOp::Eq,
                    o::BinaryOperator::Inequality | o::BinaryOperator::StrictInequality => {
                        BinaryOp::Ne
                    }
                    o::BinaryOperator::LessThan => BinaryOp::Lt,
                    o::BinaryOperator::LessEqualThan => BinaryOp::Le,
                    o::BinaryOperator::GreaterThan => BinaryOp::Gt,
                    o::BinaryOperator::GreaterEqualThan => BinaryOp::Ge,
                    o::BinaryOperator::In => {
                        self.not_implemented("the `in` operator", b.span);
                        return None;
                    }
                    o::BinaryOperator::Instanceof => {
                        self.not_implemented("`instanceof`", b.span);
                        return None;
                    }
                };
                ExprKind::Binary {
                    op,
                    lhs: self.boxed(&b.left)?,
                    rhs: self.boxed(&b.right)?,
                }
            }
            o::Expression::LogicalExpression(l) => {
                let op = match l.operator {
                    o::LogicalOperator::And => LogicalOp::And,
                    o::LogicalOperator::Or => LogicalOp::Or,
                    o::LogicalOperator::Coalesce => {
                        self.not_implemented("the `??` operator", l.span);
                        return None;
                    }
                };
                ExprKind::Logical {
                    op,
                    lhs: self.boxed(&l.left)?,
                    rhs: self.boxed(&l.right)?,
                }
            }
            o::Expression::ConditionalExpression(c) => ExprKind::Cond {
                cond: self.boxed(&c.test)?,
                then: self.boxed(&c.consequent)?,
                else_: self.boxed(&c.alternate)?,
            },
            o::Expression::AssignmentExpression(a) => {
                let op = match a.operator {
                    o::AssignmentOperator::Assign => None,
                    o::AssignmentOperator::Addition => Some(BinaryOp::Add),
                    o::AssignmentOperator::Subtraction => Some(BinaryOp::Sub),
                    o::AssignmentOperator::Multiplication => Some(BinaryOp::Mul),
                    o::AssignmentOperator::Division => Some(BinaryOp::Div),
                    o::AssignmentOperator::Remainder => Some(BinaryOp::Rem),
                    o::AssignmentOperator::Exponential => Some(BinaryOp::Exp),
                    o::AssignmentOperator::ShiftLeft => Some(BinaryOp::Shl),
                    o::AssignmentOperator::ShiftRight => Some(BinaryOp::Shr),
                    o::AssignmentOperator::ShiftRightZeroFill => Some(BinaryOp::UShr),
                    o::AssignmentOperator::BitwiseOR => Some(BinaryOp::BitOr),
                    o::AssignmentOperator::BitwiseXOR => Some(BinaryOp::BitXor),
                    o::AssignmentOperator::BitwiseAnd => Some(BinaryOp::BitAnd),
                    _ => {
                        self.not_implemented("logical assignment operators", a.span);
                        return None;
                    }
                };
                let target = match &a.left {
                    o::AssignmentTarget::AssignmentTargetIdentifier(id) => Expr {
                        kind: ExprKind::Ident(self.ident(id.name.as_str(), id.span)),
                        span: self.span(id.span),
                    },
                    o::AssignmentTarget::StaticMemberExpression(m) => {
                        self.member_assignment(m);
                        return None;
                    }
                    o::AssignmentTarget::ComputedMemberExpression(m) => self.computed_member(m)?,
                    other => {
                        self.not_implemented("this assignment target", other.span());
                        return None;
                    }
                };
                ExprKind::Assign {
                    op,
                    target: Box::new(target),
                    value: self.boxed(&a.right)?,
                }
            }
            o::Expression::UpdateExpression(u) => {
                let target = match &u.argument {
                    o::SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => Expr {
                        kind: ExprKind::Ident(self.ident(id.name.as_str(), id.span)),
                        span: self.span(id.span),
                    },
                    o::SimpleAssignmentTarget::ComputedMemberExpression(m) => {
                        self.computed_member(m)?
                    }
                    other => {
                        self.not_implemented("this update target", other.span());
                        return None;
                    }
                };
                ExprKind::Update {
                    op: match u.operator {
                        o::UpdateOperator::Increment => UpdateOp::Inc,
                        o::UpdateOperator::Decrement => UpdateOp::Dec,
                    },
                    prefix: u.prefix,
                    target: Box::new(target),
                }
            }
            o::Expression::CallExpression(c) => {
                if let o::Expression::Identifier(id) = &c.callee {
                    if id.name.as_str() == "eval" {
                        self.unsupported(
                            codes::EVAL,
                            "`eval` is not supported",
                            "write the code as a normal function; to load scripts at run time, \
                             let the Rust host call `vm.load_file`",
                            c.span,
                        );
                        return None;
                    }
                }
                if let o::Expression::StaticMemberExpression(m) = &c.callee {
                    if self.check_reflection_call(m) {
                        return None;
                    }
                }
                if c.optional {
                    self.not_implemented("optional calls", c.span);
                    return None;
                }
                if c.type_arguments.is_some() {
                    self.not_implemented("explicit type arguments", c.span);
                    return None;
                }
                let callee = self.boxed(&c.callee)?;
                let mut args = Vec::new();
                for a in &c.arguments {
                    match a {
                        o::Argument::SpreadElement(s) => {
                            self.not_implemented("spread arguments", s.span);
                            return None;
                        }
                        other => args.push(self.expr(other.to_expression())?),
                    }
                }
                ExprKind::Call { callee, args }
            }
            o::Expression::NewExpression(n) => {
                if let o::Expression::Identifier(id) = &n.callee {
                    match id.name.as_str() {
                        "Function" => {
                            self.unsupported(
                                codes::NEW_FUNCTION,
                                "`new Function` is not supported",
                                "write the code as a normal function; to load scripts at run \
                                 time, let the Rust host call `vm.load_file`",
                                n.span,
                            );
                            return None;
                        }
                        "Proxy" => {
                            self.unsupported(
                                codes::REFLECTION,
                                "`Proxy` is not supported",
                                "use getters/setters or an explicit wrapper class",
                                n.span,
                            );
                            return None;
                        }
                        _ => {}
                    }
                }
                self.not_implemented("`new` expressions", n.span);
                return None;
            }
            o::Expression::StaticMemberExpression(m) => {
                if m.property.name.as_str() == "__proto__" {
                    self.prototype(m.span);
                    return None;
                }
                if let o::Expression::Identifier(id) = &m.object {
                    if id.name.as_str() == "Reflect" {
                        self.reflect(m.span);
                        return None;
                    }
                }
                if m.optional {
                    self.not_implemented("optional chaining", m.span);
                    return None;
                }
                ExprKind::Member {
                    object: self.boxed(&m.object)?,
                    property: self.ident(m.property.name.as_str(), m.property.span),
                }
            }
            o::Expression::ComputedMemberExpression(m) => return self.computed_member(m),
            o::Expression::ArrowFunctionExpression(a) => {
                self.not_implemented("arrow functions", a.span);
                return None;
            }
            o::Expression::FunctionExpression(f) => {
                self.not_implemented("function expressions", f.span);
                return None;
            }
            o::Expression::ClassExpression(c) => {
                self.not_implemented("classes", c.span);
                return None;
            }
            o::Expression::NullLiteral(n) => {
                self.not_implemented("`null`", n.span);
                return None;
            }
            o::Expression::ArrayExpression(a) => {
                let mut items = Vec::new();
                for el in &a.elements {
                    match el {
                        o::ArrayExpressionElement::SpreadElement(s) => {
                            self.not_implemented("spread in array literals", s.span);
                            return None;
                        }
                        o::ArrayExpressionElement::Elision(e) => {
                            self.not_implemented("holes in array literals", e.span);
                            return None;
                        }
                        other => items.push(self.expr(other.to_expression())?),
                    }
                }
                ExprKind::Array(items)
            }
            o::Expression::ObjectExpression(a) => {
                self.not_implemented("object literals", a.span);
                return None;
            }
            o::Expression::BigIntLiteral(b) => {
                self.not_implemented("`bigint`", b.span);
                return None;
            }
            o::Expression::RegExpLiteral(r) => {
                self.not_implemented("regular expressions", r.span);
                return None;
            }
            other => {
                self.not_implemented("this expression", other.span());
                return None;
            }
        };
        Some(Expr { kind, span })
    }

    fn computed_member(&mut self, m: &o::ComputedMemberExpression<'_>) -> Option<Expr> {
        if m.optional {
            self.not_implemented("optional chaining", m.span);
            return None;
        }
        Some(Expr {
            kind: ExprKind::Index {
                object: self.boxed(&m.object)?,
                index: self.boxed(&m.expression)?,
            },
            span: self.span(m.span),
        })
    }

    fn member_assignment(&mut self, m: &o::StaticMemberExpression<'_>) {
        let modifies_prototype = m.property.name.as_str() == "__proto__"
            || matches!(&m.object, o::Expression::StaticMemberExpression(inner)
                if inner.property.name.as_str() == "prototype");
        if modifies_prototype {
            self.prototype(m.span);
        } else {
            self.not_implemented("property assignment", m.span);
        }
    }

    /// Reports calls such as `Object.setPrototypeOf`. Returns true when a
    /// diagnostic was emitted.
    fn check_reflection_call(&mut self, m: &o::StaticMemberExpression<'_>) -> bool {
        let o::Expression::Identifier(obj) = &m.object else {
            return false;
        };
        match (obj.name.as_str(), m.property.name.as_str()) {
            ("Object", "setPrototypeOf") => self.prototype(m.span),
            ("Object", "defineProperty") | ("Object", "defineProperties") => self.unsupported(
                codes::REFLECTION,
                "`Object.defineProperty` is not supported",
                "declare the property in the class, or use a getter/setter",
                m.span,
            ),
            _ => return false,
        }
        true
    }

    fn prototype(&mut self, s: oxc_span::Span) {
        self.unsupported(
            codes::PROTOTYPE,
            "modifying a prototype at run time is not supported",
            "use inheritance or composition, or declare the behavior as a field of function type",
            s,
        );
    }

    fn reflect(&mut self, s: oxc_span::Span) {
        self.unsupported(
            codes::REFLECTION,
            "`Reflect` is not supported",
            "access the members directly",
            s,
        );
    }
}
