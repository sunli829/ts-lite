//! `this` in the methods of object literals (C5b).
//!
//! `{ n: 1, inc() { this.n++; } }`: a method that uses `this` refers to
//! the object it was created in. The checker declares a hidden variable
//! holding the object (boxed, assigned once the object exists), and the
//! methods' bodies refer to it instead of `this` (see
//! `Checker::object_literal`). This differs from JavaScript only when a
//! method is called with another receiver (`other.m = o.m; other.m()`),
//! which cannot be expressed with fixed object layouts anyway.

use tsl_syntax::ast;

/// Replaces `this` in a method body by the identifier `name`, not looking
/// into nested functions (other than arrow functions) and classes; returns
/// whether there was one.
pub(crate) fn replace_this(stmts: &mut [ast::Stmt], name: &str) -> bool {
    let mut found = false;
    for s in stmts {
        stmt(s, name, &mut found);
    }
    found
}

fn stmt(s: &mut ast::Stmt, name: &str, found: &mut bool) {
    use ast::StmtKind as S;
    match &mut s.kind {
        S::Let { init, .. } => {
            if let Some(e) = init {
                expr(e, name, found);
            }
        }
        S::LetPattern { init, pattern, .. } => {
            expr(init, name, found);
            pattern_defaults(pattern, name, found);
        }
        S::Using { init, .. } => expr(init, name, found),
        S::Expr(e) | S::Throw(e) => expr(e, name, found),
        S::Return(e) => {
            if let Some(e) = e {
                expr(e, name, found);
            }
        }
        S::If { cond, then, else_ } => {
            expr(cond, name, found);
            stmt(then, name, found);
            if let Some(e) = else_ {
                stmt(e, name, found);
            }
        }
        S::While { cond, body } | S::DoWhile { body, cond } => {
            expr(cond, name, found);
            stmt(body, name, found);
        }
        S::For {
            init,
            cond,
            update,
            body,
        } => {
            if let Some(i) = init {
                stmt(i, name, found);
            }
            for e in cond.iter_mut().chain(update.iter_mut()) {
                expr(e, name, found);
            }
            stmt(body, name, found);
        }
        S::ForOf { iterable, body, .. } => {
            expr(iterable, name, found);
            stmt(body, name, found);
        }
        S::ForIn { object, body, .. } => {
            expr(object, name, found);
            stmt(body, name, found);
        }
        S::Block(b) => {
            for s in &mut b.stmts {
                stmt(s, name, found);
            }
        }
        S::Labeled { body, .. } => stmt(body, name, found),
        S::Switch { disc, cases } => {
            expr(disc, name, found);
            for c in cases {
                if let Some(t) = &mut c.test {
                    expr(t, name, found);
                }
                for s in &mut c.body {
                    stmt(s, name, found);
                }
            }
        }
        S::Try {
            body,
            catch,
            finally,
        } => {
            for s in &mut body.stmts {
                stmt(s, name, found);
            }
            if let Some(c) = catch {
                for s in &mut c.body.stmts {
                    stmt(s, name, found);
                }
            }
            if let Some(f) = finally {
                for s in &mut f.stmts {
                    stmt(s, name, found);
                }
            }
        }
        // Their own `this`.
        S::Function(_) | S::LocalClass { .. } | S::LocalGenericFn { .. } | S::LocalType { .. } => {}
        S::Break(_) | S::Continue(_) | S::Empty => {}
    }
}

fn pattern_defaults(p: &mut ast::Pattern, name: &str, found: &mut bool) {
    match p {
        ast::Pattern::Target(t) => expr(t, name, found),
        ast::Pattern::Array { elems, rest, .. } => {
            for el in elems.iter_mut().flatten() {
                if let Some(d) = &mut el.default {
                    expr(d, name, found);
                }
                pattern_defaults(&mut el.pattern, name, found);
            }
            if let Some(r) = rest {
                pattern_defaults(r, name, found);
            }
        }
        ast::Pattern::Object { props, rest, .. } => {
            for (_, el) in props {
                if let Some(d) = &mut el.default {
                    expr(d, name, found);
                }
                pattern_defaults(&mut el.pattern, name, found);
            }
            if let Some(r) = rest {
                pattern_defaults(r, name, found);
            }
        }
    }
}

fn expr(e: &mut ast::Expr, name: &str, found: &mut bool) {
    match &mut e.kind {
        ast::ExprKind::This => {
            *found = true;
            e.kind = ast::ExprKind::Ident(ast::Ident {
                name: name.to_string(),
                span: e.span,
            });
            return;
        }
        // Arrow functions use the enclosing `this`; other functions have
        // their own.
        ast::ExprKind::Lambda(l) => {
            if l.is_arrow {
                match &mut l.body {
                    ast::LambdaBody::Expr(x) => expr(x, name, found),
                    ast::LambdaBody::Block(b) => {
                        for s in &mut b.stmts {
                            stmt(s, name, found);
                        }
                    }
                }
            }
            return;
        }
        ast::ExprKind::AssignPattern { pattern, .. } => pattern_defaults(pattern, name, found),
        _ => {}
    }
    for c in children_mut(e) {
        expr(c, name, found);
    }
}

/// The direct subexpressions of `e` (not looking into functions).
fn children_mut(e: &mut ast::Expr) -> Vec<&mut ast::Expr> {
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
        | E::ConstAssert(x)
        | E::Jsx(x, _)
        | E::Unary { expr: x, .. }
        | E::Update { target: x, .. }
        | E::Member { object: x, .. }
        | E::InstanceOf { expr: x, .. } => vec![x],
        E::Yield { arg, .. } => arg.iter_mut().map(|x| &mut **x).collect(),
        E::Binary { lhs, rhs, .. } | E::Logical { lhs, rhs, .. } => vec![lhs, rhs],
        E::Assign { target, value, .. } => vec![target, value],
        E::Call { callee, args, .. } | E::NewExpr { callee, args, .. } => {
            std::iter::once(&mut **callee).chain(args).collect()
        }
        E::InstanceOfExpr { expr, rhs } => vec![expr, rhs],
        E::Cond { cond, then, else_ } => vec![cond, then, else_],
        E::Index { object, index, .. } => vec![object, index],
        E::Object(props) => props.iter_mut().map(|(_, v)| v).collect(),
        E::ObjectComputed(entries) => entries
            .iter_mut()
            .flat_map(|en| match en {
                ast::ObjEntry::Named(_, v) | ast::ObjEntry::Spread(v) => vec![v],
                ast::ObjEntry::Computed(k, v) => vec![k, v],
            })
            .collect(),
        E::Mapped { source, value, .. } => vec![&mut **source, &mut **value],
        E::New { args, .. } => args.iter_mut().collect(),
        _ => Vec::new(),
    }
}
