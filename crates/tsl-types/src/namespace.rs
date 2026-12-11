//! Namespaces (M7.6).
//!
//! The syntax layer flattens `namespace N { ... }` into module items named
//! `N.x`. Names are looked up from the innermost enclosing namespace
//! outwards (`self.ns` is the namespace of the code being checked), and a
//! member access whose object names a namespace (`N.x`, `A.B.f(...)`) is
//! rewritten into the qualified name before checking.

use tsl_syntax::ast;

use crate::{Binding, Checker, FnCtx, FuncId, FuncSource};

/// The namespace of a qualified declaration name (`"A.B"` for `"A.B.f"`
/// or `"A.B.Box<A.T>"`).
pub(crate) fn ns_of(name: &str) -> String {
    let base = name.split('<').next().unwrap_or(name);
    base.rsplit_once('.')
        .map(|(ns, _)| ns.to_string())
        .unwrap_or_default()
}

/// The namespace of a declaration item (not for statements).
pub(crate) fn item_ns_of(item: &ast::Item) -> String {
    match item {
        ast::Item::Function(f) => ns_of(&f.name.name),
        ast::Item::Class(c) => ns_of(&c.name.name),
        ast::Item::Interface(i) => ns_of(&i.name.name),
        ast::Item::TypeAlias { name, .. } => ns_of(&name.name),
        ast::Item::Enum(d) => ns_of(&d.name.name),
        ast::Item::Stmt(_) | ast::Item::Import(_) | ast::Item::Export(_) => String::new(),
    }
}

impl Checker<'_> {
    /// Looks `name` up in the module scope, from the current namespace
    /// outwards.
    pub(crate) fn module_get(&self, name: &str) -> Option<Binding> {
        if let Some((_, b)) = self.local_types.iter().rev().find(|(n, _)| n == name) {
            return Some(*b);
        }
        let mut ns = self.ns.as_str();
        while !ns.is_empty() {
            if let Some(b) = self.module_scope.get(&format!("{ns}.{name}")) {
                return Some(*b);
            }
            ns = ns.rsplit_once('.').map(|(p, _)| p).unwrap_or("");
        }
        if let Some(rest) = name.strip_prefix("#host#") {
            if let Some((idx_str, member)) = rest.split_once('.') {
                if !member.contains('.') {
                    if let Ok(i) = idx_str.parse::<usize>() {
                        return self.host_member_in(&self.host_namespaces[i], member);
                    }
                }
            }
            return None;
        }
        if let Some((head, tail)) = name.split_once('.') {
            // `#mK.prop` from outside `#mK` (produced by `ns_rewrite`)
            // resolves against module exports first (aliases, re-exports,
            // `default`).
            if !tail.contains('.') && self.ns != head {
                if let Some(b) = self.resolve_export(head, tail) {
                    return Some(b);
                }
            }
            if let Some(b) = self.module_scope.get(name) {
                return Some(*b);
            }
            // Resolve through namespace aliases (`M.Type`, `B.sub.Type`,
            // `new M.Vec()`, or host module namespace `fs.Stats`).
            match self.module_get(head) {
                Some(Binding::Namespace(i)) => {
                    let mut cur = self.module.namespaces[i].clone();
                    let mut parts = tail.split('.').peekable();
                    while let Some(seg) = parts.next() {
                        let b = self.resolve_export(&cur, seg)?;
                        if parts.peek().is_none() {
                            return Some(b);
                        }
                        match b {
                            Binding::Namespace(j) => cur = self.module.namespaces[j].clone(),
                            Binding::HostNamespace(j) => {
                                let rest: Vec<&str> = parts.collect();
                                if rest.len() == 1 {
                                    return self.host_member_in(&self.host_namespaces[j], rest[0]);
                                }
                                return None;
                            }
                            _ => return None,
                        }
                    }
                }
                Some(Binding::HostNamespace(i)) if !tail.contains('.') => {
                    return self.host_member_in(&self.host_namespaces[i], tail);
                }
                _ => {}
            }
            return None;
        }
        self.module_scope.get(name).copied()
    }

    /// Runs `f` with `ns` as the current namespace.
    pub(crate) fn with_ns<R>(&mut self, ns: String, f: impl FnOnce(&mut Self) -> R) -> R {
        let saved = std::mem::replace(&mut self.ns, ns);
        let r = f(self);
        self.ns = saved;
        r
    }

    /// The namespace a function was declared in.
    pub(crate) fn func_ns(&self, id: FuncId) -> String {
        match self.funcs[id.0 as usize].source {
            FuncSource::Function(i) => match &self.module.items[i] {
                ast::Item::Function(f) => ns_of(&f.name.name),
                _ => String::new(),
            },
            FuncSource::Method { class, .. } | FuncSource::Ctor { class } => {
                ns_of(&self.classes[class].name)
            }
            FuncSource::Defaults { target, .. } => self.func_ns(target),
            FuncSource::Abstract => self.ns.clone(),
        }
    }

    /// The namespace of the module item `index`.
    pub(crate) fn item_ns(&self, index: usize) -> String {
        let module = self.module;
        match &module.items[index] {
            ast::Item::Function(f) => ns_of(&f.name.name),
            ast::Item::Class(c) => ns_of(&c.name.name),
            ast::Item::Interface(i) => ns_of(&i.name.name),
            ast::Item::TypeAlias { name, .. } => ns_of(&name.name),
            ast::Item::Enum(d) => ns_of(&d.name.name),
            ast::Item::Stmt(_) => module
                .stmt_ns
                .iter()
                .find(|(k, _)| *k == index)
                .map(|(_, ns)| ns.clone())
                .unwrap_or_default(),
            ast::Item::Import(_) | ast::Item::Export(_) => String::new(),
        }
    }

    /// The qualified name of the namespace `e` refers to, if any.
    fn ns_path(&mut self, ctx: &mut FnCtx, e: &ast::Expr) -> Option<String> {
        match &e.kind {
            ast::ExprKind::Ident(id) => match self.lookup(ctx, &id.name)? {
                Binding::Namespace(i) => Some(self.module.namespaces[i].clone()),
                Binding::HostNamespace(i) => Some(format!("#host#{i}")),
                _ => None,
            },
            ast::ExprKind::Member {
                object,
                property,
                optional: false,
            } => {
                let outer = self.ns_path(ctx, object)?;
                match self.resolve_export(&outer, &property.name) {
                    Some(Binding::Namespace(i)) => Some(self.module.namespaces[i].clone()),
                    Some(Binding::HostNamespace(i)) => Some(format!("#host#{i}")),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// `N.x` (also as the callee of a call) with `N` a namespace: the same
    /// expression with `N.x` as a qualified name.
    pub(crate) fn ns_rewrite(&mut self, ctx: &mut FnCtx, e: &ast::Expr) -> Option<ast::Expr> {
        if self.module.namespaces.is_empty() && self.host_namespaces.is_empty() {
            return None;
        }
        let kind = match &e.kind {
            ast::ExprKind::Member {
                object,
                property,
                optional,
            } => match self.ns_path(ctx, object) {
                Some(ns) => ast::ExprKind::Ident(ast::Ident {
                    name: format!("{ns}.{}", property.name),
                    span: e.span,
                }),
                None => ast::ExprKind::Member {
                    object: Box::new(self.ns_rewrite(ctx, object)?),
                    property: property.clone(),
                    optional: *optional,
                },
            },
            ast::ExprKind::Call {
                optional,
                callee,
                type_args,
                args,
            } => ast::ExprKind::Call {
                optional: *optional,
                callee: Box::new(self.ns_rewrite(ctx, callee)?),
                type_args: type_args.clone(),
                args: args.clone(),
            },
            _ => return None,
        };
        Some(ast::Expr { kind, span: e.span })
    }
}
