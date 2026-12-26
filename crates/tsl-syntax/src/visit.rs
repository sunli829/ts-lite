//! A mutable visitor of the ts-lite AST: every expression of a module
//! (in functions, classes, statements, patterns, parameter defaults and
//! JSX), for transforms such as [`crate::SyntaxTransform`]s.
//!
//! Override `visit_*` to act on a node; call the matching `walk_*` in it to
//! go on into its children. Types are not visited.

use crate::ast::*;

/// Visits the nodes of a module mutably (see the module documentation).
pub trait VisitMut {
    fn visit_module(&mut self, m: &mut Module) {
        walk_module(self, m);
    }
    fn visit_item(&mut self, item: &mut Item) {
        walk_item(self, item);
    }
    fn visit_fn(&mut self, f: &mut FnDecl) {
        walk_fn(self, f);
    }
    fn visit_class(&mut self, c: &mut ClassDecl) {
        walk_class(self, c);
    }
    fn visit_ctor(&mut self, c: &mut CtorDecl) {
        walk_ctor(self, c);
    }
    /// (Its decorators are visited before: they are not in its scope.)
    fn visit_method(&mut self, m: &mut MethodDecl) {
        walk_method(self, m);
    }
    fn visit_param(&mut self, p: &mut Param) {
        walk_param(self, p);
    }
    fn visit_block(&mut self, b: &mut Block) {
        walk_block(self, b);
    }
    fn visit_stmt(&mut self, s: &mut Stmt) {
        walk_stmt(self, s);
    }
    fn visit_catch(&mut self, c: &mut CatchClause) {
        walk_catch(self, c);
    }
    fn visit_pattern(&mut self, p: &mut Pattern) {
        walk_pattern(self, p);
    }
    fn visit_expr(&mut self, e: &mut Expr) {
        walk_expr(self, e);
    }
    fn visit_lambda(&mut self, l: &mut Lambda) {
        walk_lambda(self, l);
    }
    fn visit_jsx(&mut self, el: &mut JsxElement) {
        walk_jsx(self, el);
    }
}

pub fn walk_module<V: VisitMut + ?Sized>(v: &mut V, m: &mut Module) {
    for item in &mut m.items {
        v.visit_item(item);
    }
}

pub fn walk_item<V: VisitMut + ?Sized>(v: &mut V, item: &mut Item) {
    match item {
        Item::Function(f) => v.visit_fn(f),
        Item::Class(c) => v.visit_class(c),
        Item::Stmt(s) => v.visit_stmt(s),
        Item::Enum(e) => {
            for (_, init) in &mut e.members {
                if let Some(init) = init {
                    v.visit_expr(init);
                }
            }
        }
        Item::Interface(_) | Item::TypeAlias { .. } | Item::Import(_) | Item::Export(_) => {}
    }
}

pub fn walk_fn<V: VisitMut + ?Sized>(v: &mut V, f: &mut FnDecl) {
    for p in &mut f.params {
        v.visit_param(p);
    }
    v.visit_block(&mut f.body);
}

pub fn walk_class<V: VisitMut + ?Sized>(v: &mut V, c: &mut ClassDecl) {
    for f in &mut c.fields {
        if let Some(init) = &mut f.init {
            v.visit_expr(init);
        }
    }
    if let Some(ctor) = &mut c.ctor {
        v.visit_ctor(ctor);
    }
    for m in &mut c.methods {
        for d in &mut m.decorators {
            v.visit_expr(d);
        }
        v.visit_method(m);
    }
    for (_, b) in &mut c.static_blocks {
        v.visit_block(b);
    }
}

pub fn walk_ctor<V: VisitMut + ?Sized>(v: &mut V, c: &mut CtorDecl) {
    for p in &mut c.params {
        v.visit_param(&mut p.param);
    }
    v.visit_block(&mut c.body);
}

pub fn walk_method<V: VisitMut + ?Sized>(v: &mut V, m: &mut MethodDecl) {
    for p in &mut m.params {
        v.visit_param(p);
    }
    if let Some(body) = &mut m.body {
        v.visit_block(body);
    }
}

pub fn walk_param<V: VisitMut + ?Sized>(v: &mut V, p: &mut Param) {
    if let Some(d) = &mut p.default {
        v.visit_expr(d);
    }
    if let Some(pat) = &mut p.pattern {
        v.visit_pattern(pat);
    }
}

pub fn walk_block<V: VisitMut + ?Sized>(v: &mut V, b: &mut Block) {
    for s in &mut b.stmts {
        v.visit_stmt(s);
    }
}

pub fn walk_stmt<V: VisitMut + ?Sized>(v: &mut V, s: &mut Stmt) {
    match &mut s.kind {
        StmtKind::Let { init, .. } => {
            if let Some(e) = init {
                v.visit_expr(e);
            }
        }
        StmtKind::Expr(e) | StmtKind::Throw(e) => v.visit_expr(e),
        StmtKind::Return(e) => {
            if let Some(e) = e {
                v.visit_expr(e);
            }
        }
        StmtKind::If { cond, then, else_ } => {
            v.visit_expr(cond);
            v.visit_stmt(then);
            if let Some(e) = else_ {
                v.visit_stmt(e);
            }
        }
        StmtKind::While { cond, body } | StmtKind::DoWhile { body, cond } => {
            v.visit_expr(cond);
            v.visit_stmt(body);
        }
        StmtKind::For {
            init,
            cond,
            update,
            body,
        } => {
            if let Some(i) = init {
                v.visit_stmt(i);
            }
            if let Some(c) = cond {
                v.visit_expr(c);
            }
            if let Some(u) = update {
                v.visit_expr(u);
            }
            v.visit_stmt(body);
        }
        StmtKind::Block(b) => v.visit_block(b),
        StmtKind::Labeled { body, .. } => v.visit_stmt(body),
        StmtKind::Function(f) => v.visit_fn(f),
        StmtKind::Try {
            body,
            catch,
            finally,
        } => {
            v.visit_block(body);
            if let Some(c) = catch {
                v.visit_catch(c);
            }
            if let Some(f) = finally {
                v.visit_block(f);
            }
        }
        StmtKind::LetPattern { pattern, init, .. } => {
            v.visit_pattern(pattern);
            v.visit_expr(init);
        }
        StmtKind::Using { init, .. } => v.visit_expr(init),
        StmtKind::Switch { disc, cases } => {
            v.visit_expr(disc);
            for c in cases {
                if let Some(t) = &mut c.test {
                    v.visit_expr(t);
                }
                for s in &mut c.body {
                    v.visit_stmt(s);
                }
            }
        }
        StmtKind::ForIn { object, body, .. } => {
            v.visit_expr(object);
            v.visit_stmt(body);
        }
        StmtKind::ForOf { iterable, body, .. } => {
            v.visit_expr(iterable);
            v.visit_stmt(body);
        }
        StmtKind::Break(_)
        | StmtKind::Continue(_)
        | StmtKind::LocalClass { .. }
        | StmtKind::LocalGenericFn { .. }
        | StmtKind::LocalType { .. }
        | StmtKind::Empty => {}
    }
}

pub fn walk_catch<V: VisitMut + ?Sized>(v: &mut V, c: &mut CatchClause) {
    v.visit_block(&mut c.body);
}

pub fn walk_pattern<V: VisitMut + ?Sized>(v: &mut V, p: &mut Pattern) {
    match p {
        Pattern::Target(e) => v.visit_expr(e),
        Pattern::Array { elems, rest, .. } => {
            for el in elems.iter_mut().flatten() {
                v.visit_pattern(&mut el.pattern);
                if let Some(d) = &mut el.default {
                    v.visit_expr(d);
                }
            }
            if let Some(r) = rest {
                v.visit_pattern(r);
            }
        }
        Pattern::Object { props, rest, .. } => {
            for (_, el) in props {
                v.visit_pattern(&mut el.pattern);
                if let Some(d) = &mut el.default {
                    v.visit_expr(d);
                }
            }
            if let Some(r) = rest {
                v.visit_pattern(r);
            }
        }
    }
}

pub fn walk_lambda<V: VisitMut + ?Sized>(v: &mut V, l: &mut Lambda) {
    for p in &mut l.params {
        v.visit_param(p);
    }
    match &mut l.body {
        LambdaBody::Expr(e) => v.visit_expr(e),
        LambdaBody::Block(b) => v.visit_block(b),
    }
}

pub fn walk_jsx<V: VisitMut + ?Sized>(v: &mut V, el: &mut JsxElement) {
    if let Some(JsxName::Member(e)) = &mut el.name {
        v.visit_expr(e);
    }
    for a in &mut el.attrs {
        match a {
            JsxAttr::Named { value, .. } => {
                if let Some(e) = value {
                    v.visit_expr(e);
                }
            }
            JsxAttr::Spread(e) => v.visit_expr(e),
        }
    }
    for c in &mut el.children {
        match c {
            JsxChild::Text { .. } => {}
            JsxChild::Expr(e) | JsxChild::Spread(e) => v.visit_expr(e),
        }
    }
}

pub fn walk_expr<V: VisitMut + ?Sized>(v: &mut V, e: &mut Expr) {
    match &mut e.kind {
        ExprKind::AssignPattern { pattern, value } => {
            v.visit_pattern(pattern);
            v.visit_expr(value);
        }
        ExprKind::Comma(es) | ExprKind::Array(es) => {
            for x in es {
                v.visit_expr(x);
            }
        }
        ExprKind::Template { exprs, .. } => {
            for x in exprs {
                v.visit_expr(x);
            }
        }
        ExprKind::Spread(x)
        | ExprKind::ConstAssert(x)
        | ExprKind::Await(x)
        | ExprKind::NonNull(x)
        | ExprKind::Chain(x) => v.visit_expr(x),
        ExprKind::Instantiation { expr, .. }
        | ExprKind::As { expr, .. }
        | ExprKind::Satisfies { expr, .. }
        | ExprKind::Unary { expr, .. }
        | ExprKind::InstanceOf { expr, .. } => v.visit_expr(expr),
        ExprKind::Jsx(x, _) => v.visit_expr(x),
        ExprKind::JsxElement(el) => v.visit_jsx(el),
        ExprKind::Yield { arg, .. } => {
            if let Some(a) = arg {
                v.visit_expr(a);
            }
        }
        ExprKind::Binary { lhs, rhs, .. } | ExprKind::Logical { lhs, rhs, .. } => {
            v.visit_expr(lhs);
            v.visit_expr(rhs);
        }
        ExprKind::Assign { target, value, .. } => {
            v.visit_expr(target);
            v.visit_expr(value);
        }
        ExprKind::Update { target, .. } => v.visit_expr(target),
        ExprKind::Call { callee, args, .. } | ExprKind::NewExpr { callee, args, .. } => {
            v.visit_expr(callee);
            for a in args {
                v.visit_expr(a);
            }
        }
        ExprKind::New { args, .. } => {
            for a in args {
                v.visit_expr(a);
            }
        }
        ExprKind::Cond { cond, then, else_ } => {
            v.visit_expr(cond);
            v.visit_expr(then);
            v.visit_expr(else_);
        }
        ExprKind::Member { object, .. } => v.visit_expr(object),
        ExprKind::Index { object, index, .. } => {
            v.visit_expr(object);
            v.visit_expr(index);
        }
        ExprKind::Object(props) => {
            for (_, x) in props {
                v.visit_expr(x);
            }
        }
        ExprKind::ObjectComputed(entries) => {
            for entry in entries {
                match entry {
                    ObjEntry::Named(_, x) | ObjEntry::Spread(x) => v.visit_expr(x),
                    ObjEntry::Computed(k, x) => {
                        v.visit_expr(k);
                        v.visit_expr(x);
                    }
                }
            }
        }
        ExprKind::Mapped { source, value, .. } => {
            v.visit_expr(source);
            v.visit_expr(value);
        }
        ExprKind::InstanceOfExpr { expr, rhs } => {
            v.visit_expr(expr);
            v.visit_expr(rhs);
        }
        ExprKind::Lambda(l) => v.visit_lambda(l),
        ExprKind::ClassExpr { .. }
        | ExprKind::BigInt(_)
        | ExprKind::Number { .. }
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::Ident(_)
        | ExprKind::Null
        | ExprKind::This
        | ExprKind::Super => {}
    }
}
