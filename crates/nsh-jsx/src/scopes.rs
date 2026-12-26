//! The names in scope while the module is visited.

use std::collections::HashMap;

use tsl_syntax::{ast::*, visit, visit::VisitMut};

use super::Compiler;

/// The names a scope declares: whether code may assign each.
pub(super) type Scope = HashMap<String, bool>;

fn pattern_names(p: &Pattern, out: &mut Vec<String>) {
    match p {
        Pattern::Target(e) => {
            if let ExprKind::Ident(i) = &e.kind {
                out.push(i.name.clone());
            }
        }
        Pattern::Array { elems, rest, .. } => {
            for el in elems.iter().flatten() {
                pattern_names(&el.pattern, out);
            }
            if let Some(r) = rest {
                pattern_names(r, out);
            }
        }
        Pattern::Object { props, rest, .. } => {
            for (_, el) in props {
                pattern_names(&el.pattern, out);
            }
            if let Some(r) = rest {
                pattern_names(r, out);
            }
        }
    }
}

/// The names `stmts` declare (not in nested blocks).
fn declared<'a>(stmts: impl IntoIterator<Item = &'a Stmt>) -> Scope {
    let mut scope = Scope::new();
    for s in stmts {
        match &s.kind {
            StmtKind::Let { kind, name, .. } => {
                scope.insert(name.name.clone(), *kind != LetKind::Const);
            }
            StmtKind::LetPattern { kind, pattern, .. } => {
                let mut names = Vec::new();
                pattern_names(pattern, &mut names);
                scope.extend(names.into_iter().map(|n| (n, *kind != LetKind::Const)));
            }
            StmtKind::Using { name, .. } => {
                scope.insert(name.name.clone(), false);
            }
            StmtKind::Function(f) => {
                scope.insert(f.name.name.clone(), true);
            }
            StmtKind::LocalClass { name, .. } | StmtKind::LocalGenericFn { name, .. } => {
                scope.insert(name.name.clone(), true);
            }
            _ => {}
        }
    }
    scope
}

fn params_scope<'a>(params: impl IntoIterator<Item = &'a Param>) -> Scope {
    let mut names = Vec::new();
    for p in params {
        names.push(p.name.name.clone());
        if let Some(pattern) = &p.pattern {
            pattern_names(pattern, &mut names);
        }
    }
    names.into_iter().map(|n| (n, true)).collect()
}

impl VisitMut for Compiler<'_> {
    fn visit_module(&mut self, m: &mut Module) {
        let mut top = Scope::new();
        let mut add = |this: &Self, name: &str, assignable: bool| {
            let n = match &this.ns {
                Some(ns) => name
                    .strip_prefix(ns.as_str())
                    .and_then(|r| r.strip_prefix('.'))
                    .unwrap_or(name),
                None => name,
            };
            if !n.contains('.') {
                top.insert(n.to_string(), assignable);
            }
        };
        for item in &m.items {
            match item {
                Item::Function(f) => add(self, &f.name.name, true),
                Item::Class(c) => add(self, &c.name.name, true),
                Item::Enum(e) => add(self, &e.name.name, true),
                Item::Stmt(s) => {
                    for (n, a) in declared([s]) {
                        add(self, &n, a);
                    }
                }
                Item::Import(i) => {
                    for n in i
                        .default
                        .iter()
                        .chain(&i.namespace)
                        .chain(i.names.iter().map(|n| &n.local))
                    {
                        add(self, &n.name, false);
                    }
                }
                _ => {}
            }
        }
        self.within(top, |c| visit::walk_module(c, m));
    }

    fn visit_fn(&mut self, f: &mut FnDecl) {
        self.within(params_scope(&f.params), |c| visit::walk_fn(c, f));
    }

    fn visit_lambda(&mut self, l: &mut Lambda) {
        let mut scope = params_scope(&l.params);
        if let Some(n) = &l.name {
            scope.insert(n.name.clone(), true);
        }
        self.within(scope, |c| visit::walk_lambda(c, l));
    }

    fn visit_ctor(&mut self, ctor: &mut CtorDecl) {
        let scope = params_scope(ctor.params.iter().map(|p| &p.param));
        self.within(scope, |c| visit::walk_ctor(c, ctor));
    }

    fn visit_method(&mut self, m: &mut MethodDecl) {
        self.within(params_scope(&m.params), |c| visit::walk_method(c, m));
    }

    fn visit_block(&mut self, b: &mut Block) {
        self.within(declared(&b.stmts), |c| visit::walk_block(c, b));
    }

    fn visit_catch(&mut self, clause: &mut CatchClause) {
        let param = clause.param.iter().map(|(p, _)| (p.name.clone(), true));
        self.within(param.collect(), |c| visit::walk_catch(c, clause));
    }

    fn visit_stmt(&mut self, s: &mut Stmt) {
        let scope = match &s.kind {
            StmtKind::For { init, .. } => declared(init.as_deref()),
            StmtKind::ForIn { kind, name, .. } | StmtKind::ForOf { kind, name, .. } => {
                Scope::from([(name.name.clone(), *kind != LetKind::Const)])
            }
            StmtKind::Switch { cases, .. } => declared(cases.iter().flat_map(|c| &c.body)),
            _ => return visit::walk_stmt(self, s),
        };
        self.within(scope, |c| visit::walk_stmt(c, s));
    }

    fn visit_expr(&mut self, e: &mut Expr) {
        if matches!(e.kind, ExprKind::JsxElement(_)) {
            self.outermost(e);
        } else {
            visit::walk_expr(self, e);
        }
    }
}

impl Compiler<'_> {
    /// Does `visit` with the names of `scope` declared.
    fn within(&mut self, scope: Scope, visit: impl FnOnce(&mut Self)) {
        self.scopes.push(scope);
        visit(self);
        self.scopes.pop();
    }

    /// Whether `name` names a binding here that code may assign: not a
    /// `const`, an import or an undeclared global.
    pub(super) fn assignable(&self, name: &str) -> bool {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(name).copied())
            .unwrap_or(false)
    }

    /// The binding `name` names here, if any: (whether it is the module's
    /// own top-level binding).
    pub(super) fn binding(&self, name: &str) -> Option<bool> {
        let i = self.scopes.iter().rposition(|s| s.contains_key(name))?;
        Some(i == 0)
    }
}
