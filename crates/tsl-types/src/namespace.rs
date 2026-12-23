//! Namespaces (M7.6).
//!
//! The syntax layer flattens `namespace N { ... }` into module items named
//! `N.x`. Names are looked up from the innermost enclosing namespace
//! outwards (`self.ns` is the namespace of the code being checked), and a
//! member access whose object names a namespace (`N.x`, `A.B.f(...)`) is
//! rewritten into the qualified name before checking.

use tsl_diagnostics::{codes, Span};
use tsl_hir as hir;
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

/// The lookup namespace of top-level prelude code.
///
/// Prelude declarations keep their plain names (`Map`, `isNaN`, ...), so a
/// user declaration of the same name shadows them for user code: the
/// prelude's binding then moves to `#prelude.<name>`. Prelude code is
/// checked with this namespace, so its own references still find the
/// prelude's declarations first (see `declare_module_name`).
pub(crate) const PRELUDE_NS: &str = "#prelude";

use tsl_syntax::ast::PRELUDE_REF;

/// An identifier for the prelude's top-level declaration `name`, for code
/// the compiler synthesizes (user code may shadow `name`).
pub(crate) fn prelude_ident(name: &str, span: tsl_diagnostics::Span) -> ast::Ident {
    ast::Ident::prelude(name, span)
}

/// The lookup namespace of prelude code in namespace `ns`: [`PRELUDE_NS`]
/// at the top level, `#prelude:N` in namespace `N`. Lookups from it try
/// `N.x` first, then the prelude's shadowed `#prelude.x`, then `x` (never a
/// user declaration). Extension wrapper modules (`#mK`, also prelude files
/// for diagnostics) keep their own namespace.
fn prelude_scoped(ns: String) -> String {
    if ns.is_empty() {
        PRELUDE_NS.to_string()
    } else if ns.starts_with('#') {
        ns
    } else {
        format!("#prelude:{ns}")
    }
}

/// The name span of a declaration item.
fn item_name_span(item: &ast::Item) -> Option<tsl_diagnostics::Span> {
    match item {
        ast::Item::Function(f) => Some(f.name.span),
        ast::Item::Class(c) => Some(c.name.span),
        ast::Item::Interface(i) => Some(i.name.span),
        ast::Item::TypeAlias { name, .. } => Some(name.span),
        ast::Item::Enum(d) => Some(d.name.span),
        ast::Item::Stmt(s) => Some(s.span),
        ast::Item::Import(_) | ast::Item::Export(_) => None,
    }
}

impl Checker<'_> {
    /// Looks `name` up in the module scope, from the current namespace
    /// outwards.
    /// What module `target` re-exports as `name` (`export { name } from`,
    /// `export * from`), followed through further re-exports: for names
    /// looked up before the re-exports are linked (types referring to
    /// them, `typeof import("m").f`).
    fn reexported(&self, target: &str, name: &str, depth: u32) -> Option<Binding> {
        if depth == 0 {
            return None;
        }
        for d in &self.ts_exports {
            if d.ns != target {
                continue;
            }
            let Some(src) = &d.module_ns else { continue };
            let local = match &d.all {
                None => match d.names.iter().find(|n| n.exported.name == name) {
                    Some(n) => n.local.name.as_str(),
                    None => continue,
                },
                Some(None) => name,
                Some(Some(_)) => continue,
            };
            let found = self
                .resolve_export(src, local)
                .or_else(|| self.reexported(src, local, depth - 1));
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// A module-level name: in `type_scope` first when looking up a type
    /// (`type_get`).
    fn scope_get(&self, key: &str) -> Option<&Binding> {
        if self.type_lookup.get() {
            if let Some(b) = self.type_scope.get(key) {
                return Some(b);
            }
        }
        self.module_scope.get(key)
    }

    /// `name` as a type: as [`Self::module_get`], but a type that shares its
    /// name with a value (`interface Buffer` and `var Buffer`) is found.
    pub(crate) fn type_get(&self, name: &str) -> Option<Binding> {
        self.type_lookup.set(true);
        let b = self.module_get(name);
        self.type_lookup.set(false);
        b
    }

    pub(crate) fn module_get(&self, name: &str) -> Option<Binding> {
        // The compiler's own references to the prelude (`prelude_ident`).
        if let Some(rest) = name.strip_prefix(PRELUDE_REF) {
            // Only a prelude declaration (never a user one of that name).
            return self
                .module_scope
                .get(&format!("{PRELUDE_NS}.{rest}"))
                .or_else(|| {
                    self.prelude_names
                        .contains(rest)
                        .then(|| self.module_scope.get(rest))
                        .flatten()
                })
                .copied();
        }
        if let Some((_, b)) = self.local_types.iter().rev().find(|(n, _)| n == name) {
            return Some(*b);
        }
        let (prelude, mut ns) = self.split_ns();
        while !ns.is_empty() {
            if let Some(b) = self.scope_get(&format!("{ns}.{name}")) {
                return Some(*b);
            }
            ns = ns.rsplit_once('.').map(|(p, _)| p).unwrap_or("");
        }
        if prelude {
            if let Some(b) = self.scope_get(&format!("{PRELUDE_NS}.{name}")) {
                return Some(*b);
            }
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
            if let Some(b) = self.scope_get(name) {
                return Some(*b);
            }
            // Resolve through namespace aliases (`M.Type`, `B.sub.Type`,
            // `new M.Vec()`, or host module namespace `fs.Stats`).
            let head_ns = self.module_get(head).and_then(|b| match b {
                Binding::Namespace(i) => Some(Binding::Namespace(i)),
                b => self.merged_ns(b).map(Binding::Namespace),
            });
            match head_ns.or_else(|| self.module_get(head)) {
                Some(Binding::Namespace(i)) => {
                    let mut cur = self.module.namespaces[i].clone();
                    let mut parts = tail.split('.').peekable();
                    while let Some(seg) = parts.next() {
                        let b = self
                            .resolve_export(&cur, seg)
                            .or_else(|| self.reexported(&cur, seg, 8))?;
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
        let b = self.scope_get(name).copied();
        // Prelude code never sees user declarations (only its own and the
        // host's globals), so built-in names it relies on stay built in.
        if prelude && !self.prelude_names.contains(name) && !matches!(b, Some(Binding::Host(_))) {
            return None;
        }
        b
    }

    /// Whether `span` lies in a prelude source file.
    pub(crate) fn in_prelude(&self, span: tsl_diagnostics::Span) -> bool {
        self.module.prelude_files.contains(&span.file)
    }

    /// Whether the code being checked is prelude code, and its namespace
    /// proper (see [`prelude_scoped`]).
    fn split_ns(&self) -> (bool, &str) {
        if self.ns == PRELUDE_NS {
            (true, "")
        } else if let Some(ns) = self.ns.strip_prefix("#prelude:") {
            (true, ns)
        } else {
            (false, self.ns.as_str())
        }
    }

    /// The lookup namespace of a declaration named `name` at `span`
    /// (prelude declarations are marked, see [`prelude_scoped`]).
    pub(crate) fn decl_ns(&self, name: &str, span: Option<tsl_diagnostics::Span>) -> String {
        self.scoped_ns(ns_of(name), span)
    }

    /// `ns`, marked as prelude code if `span` is in the prelude.
    fn scoped_ns(&self, ns: String, span: Option<tsl_diagnostics::Span>) -> String {
        if span.is_some_and(|s| self.in_prelude(s)) {
            prelude_scoped(ns)
        } else {
            ns
        }
    }

    /// Looks a top-level prelude declaration up by name, even when user code
    /// shadows it (for the compiler's own references to the prelude).
    pub(crate) fn prelude_get(&self, name: &str) -> Option<Binding> {
        self.module_scope
            .get(&format!("{PRELUDE_NS}.{name}"))
            .or_else(|| self.module_scope.get(name))
            .copied()
    }

    /// The binding of a top-level declaration by its own name identifier.
    pub(crate) fn decl_binding(&self, name: &ast::Ident) -> Option<Binding> {
        if self.in_prelude(name.span) {
            self.prelude_get(&name.name)
        } else {
            self.module_scope.get(&name.name).copied()
        }
    }

    /// The lookup namespace of class `idx`'s code.
    pub(crate) fn class_ns(&self, idx: usize) -> String {
        let item = self.classes[idx].item;
        self.decl_ns(
            &self.classes[idx].name,
            self.module.items.get(item).and_then(item_name_span),
        )
    }

    /// The lookup namespace of interface `idx`'s code.
    pub(crate) fn iface_ns(&self, idx: usize) -> String {
        if let Some(ns) = self.anon_iface_ns.get(&idx) {
            return ns.clone();
        }
        let root = self.ifaces[idx].template.unwrap_or(idx);
        let ns = ns_of(&self.ifaces[idx].name);
        if self.prelude_ifaces.contains(&root) {
            prelude_scoped(ns)
        } else {
            ns
        }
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
                ast::Item::Function(_) => self.item_ns(i),
                _ => String::new(),
            },
            FuncSource::Method { class, .. } | FuncSource::Ctor { class } => self.class_ns(class),
            FuncSource::Defaults { target, .. } => self.func_ns(target),
            FuncSource::Abstract => self.ns.clone(),
        }
    }

    /// The namespace of the module item `index`.
    pub(crate) fn item_ns(&self, index: usize) -> String {
        let module = self.module;
        let item = &module.items[index];
        let span = item_name_span(item);
        match item {
            ast::Item::Function(f) => self.decl_ns(&f.name.name, span),
            ast::Item::Class(c) => self.decl_ns(&c.name.name, span),
            ast::Item::Interface(i) => self.decl_ns(&i.name.name, span),
            ast::Item::TypeAlias { name, .. } => self.decl_ns(&name.name, span),
            ast::Item::Enum(d) => self.decl_ns(&d.name.name, span),
            ast::Item::Stmt(_) => {
                let ns = module
                    .stmt_ns
                    .iter()
                    .find(|(k, _)| *k == index)
                    .map(|(_, ns)| ns.clone())
                    .unwrap_or_default();
                self.scoped_ns(ns, span)
            }
            ast::Item::Import(_) | ast::Item::Export(_) => String::new(),
        }
    }

    /// Namespace `i` used as a value (`const m = N`): an object of the
    /// values it exports, `{ f: N.f, x: N.x, Inner: N.Inner }` (functions,
    /// variables, classes and nested namespaces; a new object each time).
    pub(crate) fn namespace_value(
        &mut self,
        ctx: &mut FnCtx,
        i: usize,
        expected: Option<tsl_hir::Ty>,
        span: Span,
    ) -> hir::Expr {
        let ns = self.module.namespaces[i].clone();
        // As in TypeScript (TS2708), a namespace with only types is no value.
        if !self.ns_instantiated(&ns) {
            self.error(
                codes::UNRESOLVED_NAME,
                format!("namespace `{ns}` has only types and cannot be used as a value"),
                span,
            );
            return crate::expr::error_expr(span);
        }
        let prefix = format!("{ns}.");
        let members: Vec<String> = self
            .module
            .ns_exports
            .iter()
            .filter_map(|q| q.strip_prefix(&prefix))
            .filter(|m| !m.contains('.'))
            .map(str::to_string)
            .collect();
        // Against an expected object type, only the members it has (a
        // namespace is not a fresh object literal: no excess properties).
        let wanted: Option<Vec<String>> =
            expected
                .and_then(|t| self.members_of(t.non_null()))
                .map(|ms| {
                    ms.fields
                        .iter()
                        .map(|f| f.0.clone())
                        .chain(ms.methods.iter().map(|m| m.0.clone()))
                        .collect()
                });
        let mut props = Vec::new();
        for m in members {
            if wanted.as_ref().is_some_and(|w| !w.contains(&m)) {
                continue;
            }
            let q = format!("{prefix}{m}");
            // Enums are not values (see `ident`).
            if matches!(self.module_get(&q), Some(Binding::Enum(_)) | None) {
                continue;
            }
            let ident = |name: String| ast::Ident { name, span };
            props.push((
                ident(m),
                ast::Expr {
                    kind: ast::ExprKind::Ident(ident(q)),
                    span,
                },
            ));
        }
        let obj = ast::Expr {
            kind: ast::ExprKind::Object(props),
            span,
        };
        self.check_expr(ctx, &obj, expected)
    }

    /// Module namespace `ns` (`import * as m`, `import("./m")`) used as a
    /// value: an object of the values the module gives (its top-level
    /// variables, functions and classes, its export aliases and default),
    /// only those an expected object type has.
    pub(crate) fn module_namespace_value(
        &mut self,
        ctx: &mut FnCtx,
        ns: &str,
        expected: Option<tsl_hir::Ty>,
        span: Span,
    ) -> hir::Expr {
        let prefix = format!("{ns}.");
        let mut members: Vec<String> = self
            .module_scope
            .keys()
            .filter_map(|k| k.strip_prefix(&prefix))
            .filter(|m| !m.contains('.') && !m.starts_with('#'))
            .map(str::to_string)
            .collect();
        for (t, n) in self.module_exports.keys() {
            if t == ns && !members.contains(n) {
                members.push(n.clone());
            }
        }
        if self.module.default_exports.iter().any(|(t, _)| t == ns)
            && !members.iter().any(|m| m == "default")
        {
            members.push("default".into());
        }
        members.sort();
        let wanted: Option<Vec<String>> =
            expected
                .and_then(|t| self.members_of(t.non_null()))
                .map(|ms| {
                    ms.fields
                        .iter()
                        .map(|f| f.0.clone())
                        .chain(ms.methods.iter().map(|m| m.0.clone()))
                        .collect()
                });
        let mut props = Vec::new();
        for m in members {
            if wanted.as_ref().is_some_and(|w| !w.contains(&m)) {
                continue;
            }
            let q = format!("{prefix}{m}");
            // Values only (generic functions and enums are none).
            let value = match self.module_get(&q) {
                Some(Binding::Global { .. } | Binding::Class(_) | Binding::Host(_)) => true,
                Some(Binding::Func(f)) => self.funcs[f.0 as usize].type_params.is_empty(),
                _ => false,
            };
            if !value {
                continue;
            }
            let ident = |name: String| ast::Ident { name, span };
            // (Not those with errors, reported where they are declared: the
            // others still read from the namespace.)
            let read = ast::Expr {
                kind: ast::ExprKind::Ident(ident(q.clone())),
                span,
            };
            let (x, d) = self.speculate(|c| c.check_expr(ctx, &read, None));
            let here = d
                .iter()
                .any(|e| e.severity == tsl_diagnostics::Severity::Error && e.span == Some(span));
            if here || x.ty == tsl_hir::Ty::Error {
                continue;
            }
            props.push((
                ident(m),
                ast::Expr {
                    kind: ast::ExprKind::Ident(ident(q)),
                    span,
                },
            ));
        }
        let obj = ast::Expr {
            kind: ast::ExprKind::Object(props),
            span,
        };
        self.check_expr(ctx, &obj, expected)
    }

    /// Whether namespace `ns` (or a nested one) declares any value.
    fn ns_instantiated(&self, ns: &str) -> bool {
        let module = self.module;
        let inside = |n: &str| n == ns || n.starts_with(&format!("{ns}."));
        module
            .items
            .iter()
            .enumerate()
            .any(|(index, item)| match item {
                ast::Item::Function(_) | ast::Item::Class(_) | ast::Item::Enum(_) => {
                    inside(&self.item_decl_ns(item))
                }
                ast::Item::Stmt(_) => module.stmt_ns.iter().any(|(k, n)| *k == index && inside(n)),
                _ => false,
            })
    }

    /// The namespace merged with function, class or enum `b`, if any.
    pub(crate) fn merged_ns(&self, b: Binding) -> Option<usize> {
        self.ns_merges
            .iter()
            .find(|(m, _)| *m == b)
            .map(|(_, i)| *i)
    }

    /// Declaration merging: binds `name` to a function, class or enum and
    /// the namespace of the same name together. Returns whether `binding`
    /// was merged (and so declared).
    pub(crate) fn merge_namespace(&mut self, name: &ast::Ident, binding: Binding) -> bool {
        let Some(Binding::Namespace(i)) = self.module_scope.get(&name.name).copied() else {
            return false;
        };
        // Only the namespace declared with this very name (not a module
        // namespace import `import * as f from ...`).
        // A variable merges with a namespace that declares only types (as
        // in TypeScript, where such a namespace is no value).
        let type_only_with_var = matches!(binding, Binding::Global { .. })
            && self.first_ns_value_span(&name.name).is_none();
        if self.module.namespaces[i] != name.name
            || !(type_only_with_var
                || matches!(
                    binding,
                    Binding::Func(_) | Binding::Class(_) | Binding::Enum(_)
                ))
        {
            return false;
        }
        // As in TypeScript, a namespace with values must come after the
        // function or class it is merged with (TS2434).
        if !matches!(binding, Binding::Enum(_)) {
            if let Some(first) = self.first_ns_value_span(&name.name) {
                if first.file == name.span.file && first.start < name.span.start {
                    self.error(
                        codes::DUPLICATE,
                        format!("a namespace merged with `{}` must come after it", name.name),
                        first,
                    );
                }
            }
        }
        self.module_scope.insert(name.name.clone(), binding);
        self.ns_merges.push((binding, i));
        // Imports and re-exports linked before the function was declared
        // refer to the namespace alone.
        let ns = Binding::Namespace(i);
        for b in self
            .module_scope
            .values_mut()
            .chain(self.module_exports.values_mut())
        {
            if *b == ns {
                *b = binding;
            }
        }
        true
    }

    /// A namespace merged with a class or enum may not declare a member
    /// with the name of a static member / enum member (TS2300).
    pub(crate) fn check_ns_merge_clashes(&mut self) {
        let mut clashes = Vec::new();
        for &(b, i) in &self.ns_merges {
            let ns = &self.module.namespaces[i];
            let names: Vec<ast::Ident> = match b {
                Binding::Class(c) => {
                    let d = self.class_decl(c);
                    d.fields
                        .iter()
                        .filter(|f| f.is_static)
                        .map(|f| f.name.clone())
                        .chain(
                            d.methods
                                .iter()
                                .filter(|m| m.is_static)
                                .map(|m| m.name.clone()),
                        )
                        .collect()
                }
                Binding::Enum(e) => {
                    let name = &self.enums[e].name;
                    let module = self.module;
                    module
                        .items
                        .iter()
                        .find_map(|item| match item {
                            ast::Item::Enum(d) if d.name.name == *name => {
                                Some(d.members.iter().map(|(m, _)| m.clone()).collect())
                            }
                            _ => None,
                        })
                        .unwrap_or_default()
                }
                _ => Vec::new(),
            };
            for m in names {
                if self.module_scope.contains_key(&format!("{ns}.{}", m.name)) {
                    clashes.push(m);
                }
            }
        }
        for m in clashes {
            self.error(
                codes::DUPLICATE,
                format!("`{}` is declared more than once", m.name),
                m.span,
            );
        }
    }

    /// The span of the first declaration in namespace `ns` (or a nested
    /// one).
    pub(crate) fn first_ns_member_span(&self, ns: &str) -> Option<tsl_diagnostics::Span> {
        let module = self.module;
        let inside = |n: &str| n == ns || n.starts_with(&format!("{ns}."));
        module
            .items
            .iter()
            .enumerate()
            .filter(|(index, item)| match item {
                ast::Item::Stmt(_) => module.stmt_ns.iter().any(|(k, n)| k == index && inside(n)),
                ast::Item::Import(_) | ast::Item::Export(_) => false,
                _ => item_name_span(item).is_some() && inside(&self.item_decl_ns(item)),
            })
            .filter_map(|(_, item)| item_name_span(item))
            .min_by_key(|s| (s.file, s.start))
    }

    /// The namespace part of a declaration item's name.
    fn item_decl_ns(&self, item: &ast::Item) -> String {
        match item {
            ast::Item::Function(f) => ns_of(&f.name.name),
            ast::Item::Class(c) => ns_of(&c.name.name),
            ast::Item::Interface(i) => ns_of(&i.name.name),
            ast::Item::TypeAlias { name, .. } => ns_of(&name.name),
            ast::Item::Enum(d) => ns_of(&d.name.name),
            _ => String::new(),
        }
    }

    /// The span of the first value declared directly in namespace `ns`.
    fn first_ns_value_span(&self, ns: &str) -> Option<tsl_diagnostics::Span> {
        let module = self.module;
        module
            .items
            .iter()
            .enumerate()
            .filter(|(index, item)| match item {
                ast::Item::Function(f) => ns_of(&f.name.name) == ns,
                ast::Item::Class(c) => ns_of(&c.name.name) == ns,
                ast::Item::Enum(d) => ns_of(&d.name.name) == ns,
                ast::Item::Stmt(_) => module.stmt_ns.iter().any(|(k, n)| k == index && n == ns),
                _ => false,
            })
            .filter_map(|(_, item)| item_name_span(item))
            .min_by_key(|s| s.start)
    }

    /// The qualified name of the namespace `e` refers to, if any; `true`
    /// when `e` names a function, class or enum merged with it.
    fn ns_path_merged(&mut self, ctx: &mut FnCtx, e: &ast::Expr) -> Option<(String, bool)> {
        if let ast::ExprKind::Ident(id) = &e.kind {
            let b = self.lookup(ctx, &id.name)?;
            if let Some(i) = self.merged_ns(b) {
                return Some((self.module.namespaces[i].clone(), true));
            }
        }
        self.ns_path(ctx, e).map(|ns| (ns, false))
    }

    /// The qualified name of the namespace `e` refers to, if any.
    fn ns_path(&mut self, ctx: &mut FnCtx, e: &ast::Expr) -> Option<String> {
        match &e.kind {
            ast::ExprKind::Ident(id) => match self.lookup(ctx, &id.name)? {
                Binding::Namespace(i) => Some(self.module.namespaces[i].clone()),
                Binding::HostNamespace(i) => Some(format!("#host#{i}")),
                b => self.merged_ns(b).map(|i| self.module.namespaces[i].clone()),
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
            } => match self.ns_path_merged(ctx, object).filter(|(ns, merged)| {
                // `f.x` on a merged function / class / enum is a namespace
                // member only if the namespace has `x` (else e.g. a static
                // member or an enum member); on a function, any `x` but the
                // function object's own properties (reported as missing
                // from the namespace).
                !*merged
                    || self.resolve_export(ns, &property.name).is_some()
                    || (matches!(self.module_get(ns), Some(Binding::Func(_)))
                        && !matches!(
                            property.name.as_str(),
                            "name" | "length" | "call" | "apply" | "bind" | "toString"
                        ))
            }) {
                Some((ns, _)) => ast::ExprKind::Ident(ast::Ident {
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

/// [`item_name_span`], for other modules of the crate.
pub(crate) fn item_name_span_pub(item: &ast::Item) -> Option<tsl_diagnostics::Span> {
    item_name_span(item)
}
