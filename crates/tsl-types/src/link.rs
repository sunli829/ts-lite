//! Imports and exports.

use tsl_diagnostics::codes;
use tsl_hir as hir;
use tsl_hir::{GlobalId, HostFnId, HostSig, Ty};
use tsl_syntax::ast;

use super::{namespace, Binding, Checker, FuncSource, GlobalInfo, PRELUDE_IMPORTER};

impl<'a> Checker<'a> {
    /// Binds the names imported from a host module.
    pub(super) fn declare_import(&mut self, d: &ast::ImportDecl) {
        if d.module_ns.is_some() {
            self.ts_imports.push(d.clone());
            return;
        }
        if d.source.starts_with("./") || d.source.starts_with("../") {
            self.error(
                codes::UNKNOWN_MODULE,
                format!("cannot find module `{}`", d.source),
                d.source_span,
            );
            return;
        }
        let in_module = |h: &HostSig| {
            h.module.as_deref() == Some(d.source.as_str())
                && matches!(
                    h.kind,
                    hir::HostKind::Function | hir::HostKind::AsyncFunction | hir::HostKind::Class
                )
        };
        let Some(first_host) = self.hosts.iter().find(|h| in_module(h)) else {
            self.error(
                codes::UNKNOWN_MODULE,
                format!("cannot find module `{}`", d.source),
                d.source_span,
            );
            self.fail_imports(d);
            return;
        };
        // The prelude imports like an extension's wrapper module, as the
        // importer `<prelude>`; the names it imports are visible to prelude
        // code only. (Extension wrapper modules count as prelude files for
        // diagnostics but have their own namespace.)
        let from_prelude = d.ns.is_empty() && self.in_prelude(d.source_span);
        if let Some(allowed) = &first_host.allowed_importers {
            let importer = from_prelude.then_some(PRELUDE_IMPORTER).or_else(|| {
                self.module
                    .virtual_modules
                    .iter()
                    .find(|(ns, _)| ns == &d.ns)
                    .map(|(_, name)| name.as_str())
            });
            if !importer.is_some_and(|m| allowed.iter().any(|a| a == m)) {
                self.error(
                    codes::PRIVATE_MODULE,
                    format!(
                        "module `{}` is private and can only be imported by its owning extension",
                        d.source
                    ),
                    d.source_span,
                );
                return;
            }
        }
        let ns = if from_prelude {
            namespace::PRELUDE_NS
        } else {
            d.ns.as_str()
        };
        let qualify = |local: &ast::Ident| ast::Ident {
            name: if ns.is_empty() {
                local.name.clone()
            } else {
                format!("{ns}.{}", local.name)
            },
            span: local.span,
        };
        if let Some(ns_local) = &d.namespace {
            let idx = self.host_ns_id(&d.source);
            let q = qualify(ns_local);
            self.imported_locals.insert(q.name.clone());
            self.declare_module_name(&q, Binding::HostNamespace(idx));
        }
        if let Some(def_local) = &d.default {
            let found = self
                .hosts
                .iter()
                .position(|h| in_module(h) && h.name == "default");
            let binding = match found {
                Some(i) => {
                    let id = HostFnId(i as u32);
                    if self.hosts[i].kind == hir::HostKind::Class {
                        Binding::HostClass(id)
                    } else {
                        Binding::Host(id)
                    }
                }
                None => Binding::HostNamespace(self.host_ns_id(&d.source)),
            };
            let q = qualify(def_local);
            self.imported_locals.insert(q.name.clone());
            self.declare_module_name(&q, binding);
        }
        for n in &d.names {
            // A function whose types the prelude declares.
            let declared = self.module.items.iter().position(|it| {
                matches!(it, ast::Item::Function(f) if f.native.as_ref().is_some_and(|(m, x)| {
                    *m == d.source && *x == n.imported.name
                }))
            });
            if let Some(item) = declared.filter(|_| from_prelude) {
                let q = qualify(&n.local);
                self.imported_locals.insert(q.name.clone());
                self.native_imports.push((q, item));
                continue;
            }
            let found = self
                .hosts
                .iter()
                .position(|h| in_module(h) && h.name == n.imported.name);
            match found {
                Some(i) => {
                    let id = HostFnId(i as u32);
                    let binding = if self.hosts[i].kind == hir::HostKind::Class {
                        Binding::HostClass(id)
                    } else {
                        Binding::Host(id)
                    };
                    let q = qualify(&n.local);
                    self.imported_locals.insert(q.name.clone());
                    self.declare_module_name(&q, binding)
                }
                None => {
                    self.error(
                        codes::NO_EXPORT,
                        format!(
                            "module `{}` has no export named `{}`",
                            d.source, n.imported.name
                        ),
                        n.imported.span,
                    );
                    let q = qualify(&n.local);
                    self.fail_import(&q);
                }
            }
        }
    }

    /// Binds the names of import `d`, whose module was not found, as
    /// failed (see `fail_import`).
    fn fail_imports(&mut self, d: &ast::ImportDecl) {
        let qualify = |local: &ast::Ident| ast::Ident {
            name: if d.ns.is_empty() {
                local.name.clone()
            } else {
                format!("{}.{}", d.ns, local.name)
            },
            span: local.span,
        };
        let locals: Vec<ast::Ident> = d
            .namespace
            .iter()
            .chain(d.default.iter())
            .chain(d.names.iter().map(|n| &n.local))
            .map(qualify)
            .collect();
        for q in locals {
            self.fail_import(&q);
        }
    }

    /// A name whose import failed (and was reported): a constant of the
    /// error type, and the error type as a type, so that its uses report
    /// nothing more (TypeScript types it `any`).
    fn fail_import(&mut self, q: &ast::Ident) {
        let bare = q.name.rsplit('.').next().unwrap_or(&q.name).to_string();
        if !self.failed_imports.insert((q.span.file, bare)) {
            return;
        }
        if self.module_scope.contains_key(&q.name) {
            return;
        }
        let id = GlobalId(self.globals.len() as u32);
        self.globals.push(GlobalInfo {
            name: q.name.clone(),
            ty: Some(Ty::Error),
            span: q.span,
            maybe_unset: false,
        });
        self.imported_locals.insert(q.name.clone());
        self.declare_module_name(q, Binding::Global { id, mutable: false });
    }

    fn host_ns_id(&mut self, module: &str) -> usize {
        if let Some(i) = self.host_namespaces.iter().position(|m| m == module) {
            return i;
        }
        self.host_namespaces.push(module.to_string());
        self.host_namespaces.len() - 1
    }

    pub(crate) fn host_member_in(&self, module: &str, name: &str) -> Option<Binding> {
        let i = self.hosts.iter().position(|h| {
            h.module.as_deref() == Some(module)
                && h.name == name
                && matches!(
                    h.kind,
                    hir::HostKind::Function | hir::HostKind::AsyncFunction | hir::HostKind::Class
                )
        })?;
        let id = HostFnId(i as u32);
        Some(if self.hosts[i].kind == hir::HostKind::Class {
            Binding::HostClass(id)
        } else {
            Binding::Host(id)
        })
    }

    pub(super) fn declare_export(&mut self, d: &ast::ExportDecl) {
        if d.source.is_none() || d.module_ns.is_some() {
            self.ts_exports.push(d.clone());
            return;
        }
        let src = d.source.as_deref().unwrap_or("");
        if src.starts_with("./") || src.starts_with("../") {
            self.error(
                codes::UNKNOWN_MODULE,
                format!("cannot find module `{src}`"),
                d.source_span,
            );
            return;
        }
        let in_module = |h: &HostSig| {
            h.module.as_deref() == Some(src)
                && matches!(
                    h.kind,
                    hir::HostKind::Function | hir::HostKind::AsyncFunction | hir::HostKind::Class
                )
        };
        let Some(first_host) = self.hosts.iter().find(|h| in_module(h)) else {
            self.error(
                codes::UNKNOWN_MODULE,
                format!("cannot find module `{src}`"),
                d.source_span,
            );
            return;
        };
        if let Some(allowed) = &first_host.allowed_importers {
            let importer = self
                .module
                .virtual_modules
                .iter()
                .find(|(ns, _)| ns == &d.ns)
                .map(|(_, name)| name.as_str());
            if !importer.is_some_and(|m| allowed.iter().any(|a| a == m)) {
                self.error(
                    codes::PRIVATE_MODULE,
                    format!(
                        "module `{src}` is private and can only be imported by its owning extension"
                    ),
                    d.source_span,
                );
                return;
            }
        }
        if let Some(alias) = &d.all {
            if let Some(a) = alias {
                let idx = self.host_ns_id(src);
                self.module_exports
                    .entry((d.ns.clone(), a.name.clone()))
                    .or_insert(Binding::HostNamespace(idx));
                return;
            }
            for (i, h) in self.hosts.iter().enumerate() {
                if !in_module(h) {
                    continue;
                }
                let id = HostFnId(i as u32);
                let binding = if h.kind == hir::HostKind::Class {
                    Binding::HostClass(id)
                } else {
                    Binding::Host(id)
                };
                self.module_exports
                    .entry((d.ns.clone(), h.name.clone()))
                    .or_insert(binding);
            }
            return;
        }
        for n in &d.names {
            let found = self
                .hosts
                .iter()
                .position(|h| in_module(h) && h.name == n.local.name);
            match found {
                Some(i) => {
                    let id = HostFnId(i as u32);
                    let binding = if self.hosts[i].kind == hir::HostKind::Class {
                        Binding::HostClass(id)
                    } else {
                        Binding::Host(id)
                    };
                    self.module_exports
                        .insert((d.ns.clone(), n.exported.name.clone()), binding);
                }
                None => self.error(
                    codes::NO_EXPORT,
                    format!("module `{src}` has no export named `{}`", n.local.name),
                    n.local.span,
                ),
            }
        }
    }

    /// Looks up export `name` from module namespace `target`.
    pub(crate) fn resolve_export(&self, target: &str, name: &str) -> Option<Binding> {
        if self.type_lookup.get() {
            let key = if target.is_empty() {
                name.to_string()
            } else {
                format!("{target}.{name}")
            };
            if let Some(&b) = self.type_scope.get(&key) {
                return Some(b);
            }
        }
        if let Some(&b) = self
            .module_exports
            .get(&(target.to_string(), name.to_string()))
        {
            return Some(b);
        }
        if name == "default" {
            let local = self
                .module
                .default_exports
                .iter()
                .find(|(ns, _)| ns == target)
                .map(|(_, n)| n.as_str())?;
            return if target.is_empty() {
                self.module_scope.get(local).copied()
            } else {
                self.module_scope.get(&format!("{target}.{local}")).copied()
            };
        }
        let q = if target.is_empty() {
            name.to_string()
        } else {
            format!("{target}.{name}")
        };
        if self.imported_locals.contains(&q) {
            return None;
        }
        if let Some(&b) = self.module_scope.get(&q) {
            return Some(b);
        }
        // A member of the namespace merged with the `export =` value
        // (`namespace path { interface ParsedPath ... }`, `export = path`).
        let local = self
            .module
            .default_exports
            .iter()
            .find(|(ns, _)| ns == target)
            .map(|(_, n)| n.clone())?;
        let dq = if target.is_empty() {
            local
        } else {
            format!("{target}.{local}")
        };
        let i = self.module_scope.get(&dq).and_then(|&b| match b {
            Binding::Namespace(i) => Some(i),
            b => self.merged_ns(b),
        })?;
        let ns = self.module.namespaces[i].clone();
        if ns == target {
            return None;
        }
        self.resolve_export(&ns, name)
    }

    /// Links module exports, re-exports, and imports to a fixpoint (first
    /// for types, then for functions and variables); `last` reports missing
    /// names.
    pub(crate) fn link_modules(&mut self, last: bool) {
        // (Asked for on demand, many times: nothing to link when no name
        // was declared since.)
        let changed =
            self.module_scope.changed || self.module_exports.changed || self.type_scope.changed;
        let mut progress = changed;
        while progress {
            progress = self.link_exports_pass(false);
            progress |= self.link_imports_pass(false);
        }
        self.module_scope.changed = false;
        self.module_exports.changed = false;
        self.type_scope.changed = false;
        if last {
            self.link_exports_pass(true);
            self.link_imports_pass(true);
        }
    }

    fn link_exports_pass(&mut self, report: bool) -> bool {
        let mut progress = false;
        let module = self.module;
        for d in self.ts_exports.clone() {
            match (&d.source, &d.all) {
                // Local `export { a, b as c, d as default }`.
                (None, None) => {
                    for n in &d.names {
                        let key = (d.ns.clone(), n.exported.name.clone());
                        let q = if d.ns.is_empty() {
                            n.local.name.clone()
                        } else {
                            format!("{}.{}", d.ns, n.local.name)
                        };
                        if self.module_exports.contains_key(&key) {
                            let now = self.module_scope.get(&q).copied();
                            progress |= self.upgrade_export(&key, now);
                            continue;
                        }
                        match self.module_scope.get(&q).copied() {
                            Some(b) => {
                                self.module_exports.insert(key, b);
                                progress = true;
                            }
                            None if report => self.error(
                                codes::UNRESOLVED_NAME,
                                format!("cannot find `{}` to export", n.local.name),
                                n.local.span,
                            ),
                            None => {}
                        }
                    }
                }
                // `export * as ns from "./mod"`.
                (Some(_), Some(Some(alias))) => {
                    let target = d.module_ns.clone().expect("TS re-export");
                    let key = (d.ns.clone(), alias.name.clone());
                    if let std::collections::hash_map::Entry::Vacant(e) =
                        self.module_exports.entry(key)
                    {
                        let i = module
                            .namespaces
                            .iter()
                            .position(|n| *n == target)
                            .expect("module namespace");
                        e.insert(Binding::Namespace(i));
                        progress = true;
                    }
                }
                // `export * from "./mod"` (all named exports except `default`).
                (Some(_), Some(None)) => {
                    let target = d.module_ns.clone().expect("TS re-export");
                    let prefix = format!("{target}.");
                    let mut entries: Vec<(String, Binding)> = self
                        .module_exports
                        .iter()
                        .filter(|((ns, name), _)| ns == &target && name != "default")
                        .map(|((_, name), &b)| (name.clone(), b))
                        .collect();
                    for (q, &b) in self.module_scope.iter() {
                        if let Some(rest) = q.strip_prefix(&prefix) {
                            if !rest.contains('.')
                                && !rest.starts_with('#')
                                && !self.imported_locals.contains(q)
                            {
                                entries.push((rest.to_string(), b));
                            }
                        }
                    }
                    for (name, b) in entries {
                        let own_q = if d.ns.is_empty() {
                            name.clone()
                        } else {
                            format!("{}.{name}", d.ns)
                        };
                        if self.module_scope.contains_key(&own_q)
                            && !self.imported_locals.contains(&own_q)
                        {
                            continue;
                        }
                        let key = (d.ns.clone(), name);
                        if self.module_exports.contains_key(&key) {
                            // (A type the module has since declared a value
                            // of that name for: the value, with the type.)
                            progress |= self.upgrade_export(&key, Some(b));
                            continue;
                        }
                        self.module_exports.insert(key, b);
                        progress = true;
                    }
                }
                // `export { a, b as c, default as d } from "./mod"`.
                (Some(src), None) => {
                    let target = d.module_ns.clone().expect("TS re-export");
                    for n in &d.names {
                        let key = (d.ns.clone(), n.exported.name.clone());
                        if self.module_exports.contains_key(&key) {
                            let now = self.resolve_export(&target, &n.local.name);
                            progress |= self.upgrade_export(&key, now);
                            continue;
                        }
                        match self.resolve_export(&target, &n.local.name) {
                            Some(b) => {
                                self.module_exports.insert(key, b);
                                progress = true;
                            }
                            None if report => self.error(
                                codes::NO_EXPORT,
                                format!("module `{src}` has no export named `{}`", n.local.name),
                                n.local.span,
                            ),
                            None => {}
                        }
                    }
                }
                (None, Some(_)) => unreachable!("export * always has a source"),
            }
        }
        progress
    }

    /// The file declaring a module variable, function or class.
    fn binding_file(&self, b: Binding) -> Option<tsl_diagnostics::FileId> {
        let module = self.module;
        let item_file = |item: usize| {
            module
                .items
                .get(item)
                .and_then(namespace::item_name_span)
                .map(|s| s.file)
        };
        match b {
            Binding::Global { id, .. } => Some(self.globals[id.0 as usize].span.file),
            Binding::Func(f) => match self.funcs[f.0 as usize].source {
                FuncSource::Function(item) => item_file(item),
                _ => None,
            },
            Binding::Class(c) => item_file(self.classes[c].item),
            Binding::Alias(item) => item_file(item),
            _ => None,
        }
    }

    /// An export linked to a type whose name has since been given to a
    /// value too (`interface Buffer` and `var Buffer`): the value, with the
    /// type in `type_scope`. Whether it changed.
    fn upgrade_export(&mut self, key: &(String, String), now: Option<Binding>) -> bool {
        let (Some(old), Some(now)) = (self.module_exports.get(key).copied(), now) else {
            return false;
        };
        let type_only = matches!(old, Binding::Interface(_) | Binding::Alias(_));
        let value_only = matches!(
            now,
            Binding::Global { .. } | Binding::Func(_) | Binding::Host(_)
        );
        if !type_only || !value_only {
            return false;
        }
        let tk = if key.0.is_empty() {
            key.1.clone()
        } else {
            format!("{}.{}", key.0, key.1)
        };
        self.type_scope.entry(tk).or_insert(old);
        self.module_exports.insert(key.clone(), now);
        true
    }

    /// Declares the names imported from TS files (types after the first
    /// pass, then functions and variables); `report` reports what is missing.
    fn link_imports_pass(&mut self, report: bool) -> bool {
        let mut progress = false;
        let module = self.module;
        for d in self.ts_imports.clone() {
            let target = d.module_ns.clone().expect("TS import");
            let qualify = |local: &str| {
                if d.ns.is_empty() {
                    local.to_string()
                } else {
                    format!("{}.{local}", d.ns)
                }
            };
            let mut links: Vec<(ast::Ident, String)> = d
                .names
                .iter()
                .map(|n| (n.local.clone(), n.imported.name.clone()))
                .collect();
            if let Some(local) = &d.default {
                links.push((local.clone(), "default".to_string()));
            }
            if let Some(local) = &d.namespace {
                let qname = qualify(&local.name);
                let key = (d.ns.clone(), qname.clone());
                if self.linked_imports.insert(key) {
                    let i = module
                        .namespaces
                        .iter()
                        .position(|n| *n == target)
                        .expect("module namespace");
                    let name = ast::Ident {
                        name: qname.clone(),
                        span: local.span,
                    };
                    self.imported_locals.insert(qname);
                    self.declare_module_name(&name, Binding::Namespace(i));
                    progress = true;
                }
            }
            for (local, imported) in links {
                let qname = qualify(&local.name);
                let key = (d.ns.clone(), qname.clone());
                if self.linked_imports.contains(&key) {
                    // Linked to a type whose module has since declared a
                    // value of that name: the value, with the type.
                    let now = self.resolve_export(&target, &imported);
                    let mine = self.module_scope.get(&qname).copied();
                    if let (Some(v), Some(t)) = (now, mine) {
                        if matches!(t, Binding::Interface(_) | Binding::Alias(_))
                            && matches!(
                                v,
                                Binding::Global { .. } | Binding::Func(_) | Binding::Host(_)
                            )
                            && !self.type_scope.contains_key(&qname)
                        {
                            self.type_scope.insert(qname.clone(), t);
                            self.module_scope.insert(qname.clone(), v);
                            progress = true;
                        }
                    }
                    continue;
                }
                match self.resolve_export(&target, &imported) {
                    Some(b) => {
                        self.linked_imports.insert(key);
                        let name = ast::Ident {
                            name: qname.clone(),
                            span: local.span,
                        };
                        // (With the type of that name, if it is another.)
                        let ty_key = if target.is_empty() {
                            imported.clone()
                        } else {
                            format!("{target}.{imported}")
                        };
                        if let Some(&t) = self.type_scope.get(&ty_key) {
                            self.type_scope.insert(qname.clone(), t);
                        }
                        // An import hides a global of another file of that name
                        // (`import process from "process"` with a global
                        // `process`), as in a TypeScript module.
                        if let Some(old) = self.module_scope.get(&qname).copied() {
                            if self.binding_file(old).is_some_and(|f| f != local.span.file) {
                                self.module_scope.remove(&qname);
                            }
                        }
                        self.imported_locals.insert(qname);
                        self.declare_module_name(&name, b);
                        progress = true;
                    }
                    None if report => {
                        self.error(
                            codes::NO_EXPORT,
                            format!("module `{}` has no export named `{imported}`", d.source),
                            local.span,
                        );
                        let q = ast::Ident {
                            name: qname,
                            span: local.span,
                        };
                        self.fail_import(&q);
                    }
                    None => {}
                }
            }
        }
        progress
    }

    pub(super) fn declare_module_name(&mut self, name: &ast::Ident, binding: Binding) {
        // Declarations may shadow global host functions, but not imports.
        let shadows_host = matches!(
            self.module_scope.get(&name.name),
            Some(Binding::Host(h)) if self.hosts[h.0 as usize].module.is_none()
        );
        if self.merge_namespace(name, binding) {
            return;
        }
        let new_prelude = self.in_prelude(name.span);
        let top_level = !name.name.contains('.') && !name.name.starts_with('#');
        if self.module_scope.contains_key(&name.name) && !shadows_host && top_level {
            // User declarations shadow the prelude's: user code sees the
            // user's, prelude code (and the compiler) the prelude's.
            let key = format!("{}.{}", namespace::PRELUDE_NS, name.name);
            let old_prelude = self.prelude_names.contains(&name.name);
            if !self.module_scope.contains_key(&key) && old_prelude != new_prelude {
                if new_prelude {
                    self.module_scope.insert(key, binding);
                } else {
                    let old = self.module_scope.insert(name.name.clone(), binding);
                    self.module_scope.insert(key, old.expect("checked above"));
                    self.prelude_names.remove(&name.name);
                }
                return;
            }
        }
        // A type and a value of one name (as TypeScript allows): the type
        // goes to `type_scope`.
        let type_only = |b: &Binding| matches!(b, Binding::Interface(_) | Binding::Alias(_));
        let value_only = |b: &Binding| {
            matches!(
                b,
                Binding::Global { .. } | Binding::Func(_) | Binding::Host(_)
            )
        };
        if let Some(old) = self.module_scope.get(&name.name).copied() {
            if type_only(&old) && value_only(&binding) && !self.type_scope.contains_key(&name.name)
            {
                self.type_scope.insert(name.name.clone(), old);
                self.module_scope.insert(name.name.clone(), binding);
                return;
            }
            if value_only(&old) && type_only(&binding) && !self.type_scope.contains_key(&name.name)
            {
                self.type_scope.insert(name.name.clone(), binding);
                return;
            }
        }
        // A module's own declaration hides a global declaration file's (as
        // in a TypeScript module: `const URL = "..."`).
        if let Some(old) = self.module_scope.get(&name.name).copied() {
            let globals = &self.module.global_files;
            if !globals.contains(&name.span.file)
                && self.binding_file(old).is_some_and(|f| globals.contains(&f))
            {
                self.module_scope.insert(name.name.clone(), binding);
                return;
            }
            // (And the other way round: the global declaration comes later.)
            if globals.contains(&name.span.file)
                && (self.imported_locals.contains(&name.name)
                    || self
                        .binding_file(old)
                        .is_some_and(|f| !globals.contains(&f)))
            {
                return;
            }
        }
        if self.module_scope.contains_key(&name.name) && !shadows_host {
            self.error(
                codes::DUPLICATE,
                format!("`{}` is declared more than once", name.name),
                name.span,
            );
            return;
        }
        self.module_scope.insert(name.name.clone(), binding);
        if new_prelude && top_level {
            self.prelude_names.insert(name.name.clone());
        }
    }
}
