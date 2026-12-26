//! Modules, namespaces, imports and exports.

use oxc_ast::ast as o;
use oxc_span::GetSpan;
use tsl_diagnostics::{codes, Span};

use super::{
    class::local_class_captures,
    declarations::bodiless_fn_name,
    names::{export_name, is_module_ns},
    proto::{proto_alias, proto_assignment},
    Lowerer,
};
use crate::ast::*;

impl Lowerer {
    /// The local name of the hidden namespace import of `source` for an
    /// import type in the current module (see `import_types`).
    pub(super) fn import_alias(&mut self, source: &str, span: oxc_span::Span) -> String {
        let module_ns = if self.ns.starts_with("#m") {
            self.ns.split('.').next().unwrap_or_default().to_string()
        } else {
            String::new()
        };
        if let Some((_, _, alias, _)) = self
            .import_types
            .iter()
            .find(|(ns, s, _, _)| *ns == module_ns && s == source)
        {
            return alias.clone();
        }
        let alias = format!("#it{}x{}", self.file.0, self.import_types.len());
        let span = self.span(span);
        self.import_types
            .push((module_ns, source.to_string(), alias.clone(), span));
        alias
    }

    /// `import("m").A.B` as the dotted name of `A.B` through the hidden
    /// import of `m`.
    pub(super) fn import_type_name(&mut self, i: &o::TSImportType<'_>) -> Option<Ident> {
        fn qualified(q: &o::TSImportTypeQualifier<'_>) -> String {
            match q {
                o::TSImportTypeQualifier::Identifier(i) => i.name.to_string(),
                o::TSImportTypeQualifier::QualifiedName(q) => {
                    format!("{}.{}", qualified(&q.left), q.right.name)
                }
            }
        }
        let Some(source) = i.source.value.as_str() else {
            self.not_implemented("module names with lone surrogates", i.source.span);
            return None;
        };
        let Some(q) = &i.qualifier else {
            self.not_implemented("import types of a whole module", i.span);
            return None;
        };
        let alias = self.import_alias(source, i.span);
        Some(self.ident(&format!("{alias}.{}", qualified(q)), i.span))
    }

    /// The body of an ambient function: it throws, as the host does not
    /// provide it.
    pub(super) fn ambient_body(&self, name: &str, span: Span) -> Block {
        let msg = format!("`{name}` is declared but not provided by the host");
        let expr = |kind| Expr { kind, span };
        let error = ExprKind::New {
            class: Ident {
                name: "Error".into(),
                span,
            },
            type_args: Vec::new(),
            args: vec![expr(ExprKind::Str(msg))],
        };
        Block {
            stmts: vec![Stmt {
                kind: StmtKind::Throw(expr(error)),
                span,
            }]
            .into(),
            span,
        }
    }

    pub(crate) fn module(&mut self, program: &o::Program<'_>) -> Module {
        self.class_captures = local_class_captures(program);
        self.module_file = program.body.iter().any(|s| {
            matches!(
                s,
                o::Statement::ImportDeclaration(_)
                    | o::Statement::ExportDeclaration(_)
                    | o::Statement::ExportNamedDeclaration(_)
                    | o::Statement::ExportFromDeclaration(_)
                    | o::Statement::ExportAllDeclaration(_)
                    | o::Statement::ExportDefaultDeclaration(_)
                    | o::Statement::TSExportAssignment(_)
            )
        });
        let mut items = Vec::new();
        // Classes hoisted out of function declarations go first (the
        // functions may be called from anywhere); those of other statements
        // go just before the statement, so their statics are initialized
        // when it runs.
        let mut front = Vec::new();
        for stmt in &program.body {
            let start = items.len();
            self.top_level(stmt, &mut items);
            let hoisted = std::mem::take(&mut self.hoisted);
            if hoisted.is_empty() {
                continue;
            }
            let is_fn = match stmt {
                o::Statement::FunctionDeclaration(_) => true,
                o::Statement::ExportDeclaration(e) => {
                    matches!(e.declaration, o::Declaration::FunctionDeclaration(_))
                }
                o::Statement::ExportDefaultDeclaration(e) => {
                    matches!(
                        e.declaration,
                        o::ExportDefaultDeclarationKind::FunctionDeclaration(_)
                    )
                }
                _ => false,
            };
            if is_fn {
                front.extend(hoisted);
            } else {
                for (k, _) in &mut self.stmt_ns {
                    if *k >= start {
                        *k += hoisted.len();
                    }
                }
                items.splice(start..start, hoisted);
            }
        }
        for (k, _) in &mut self.stmt_ns {
            *k += front.len();
        }
        items.splice(0..0, front);
        self.flush_ambient_fns(None, &mut items);
        for (ns, source, alias, span) in std::mem::take(&mut self.import_types) {
            items.push(Item::Import(ImportDecl {
                source,
                source_span: span,
                names: Vec::new(),
                default: None,
                namespace: Some(Ident { name: alias, span }),
                ns,
                module_ns: None,
                span,
            }));
        }
        self.unimplemented_overloads();
        if self.ambient_file {
            self.merge_class_interfaces(&mut items);
        }
        self.link_proto_aliases(&mut items);
        let names = std::mem::take(&mut self.export_names);
        for item in &mut items {
            match item {
                Item::Function(f) if names.contains(&f.name.name) => f.exported = true,
                Item::Class(c) if names.contains(&c.name.name) => c.exported = true,
                Item::Enum(d) if names.contains(&d.name.name) => d.exported = true,
                _ => {}
            }
        }
        Module {
            file: self.file,
            items,
            namespaces: std::mem::take(&mut self.namespaces),
            stmt_ns: std::mem::take(&mut self.stmt_ns),
            ns_exports: std::mem::take(&mut self.ns_exports),
            default_exports: std::mem::take(&mut self.default_exports),
            prelude_files: Vec::new(),
            global_files: Vec::new(),
            virtual_modules: Vec::new(),
            ambient_modules: std::mem::take(&mut self.ambient_modules),
            augmentations: std::mem::take(&mut self.augmentations),
            narrowing_fns: Vec::new(),
        }
    }

    /// `declare module "name" { ... }` (other than `native:*`): an ambient
    /// module, lowered as a namespace of its own (see
    /// `Module::ambient_modules`).
    fn ambient_module(&mut self, m: &o::TSExternalModuleDeclaration<'_>, items: &mut Vec<Item>) {
        let Some(name) = m.id.value.as_str() else {
            self.not_implemented("module names with lone surrogates", m.id.span);
            return;
        };
        // (At the top level of an imported module file, a module
        // augmentation.)
        let module_top = self.ns.starts_with("#m") && !self.ns.contains('.') && self.module_file;
        if !self.ns.is_empty() && !module_top {
            self.not_implemented("ambient modules inside a namespace or module", m.span);
            return;
        }
        let Some(body) = &m.body else { return };
        let ns = format!(
            "#ma{}x{}",
            self.file.0,
            self.ambient_modules.len() + self.augmentations.len()
        );
        // In a module file, `declare module "x"` augments module `x` (its
        // interfaces merge with `x`'s, through a hidden import of `x` the
        // driver resolves); in a script, it declares `x`.
        if self.module_file {
            self.augmentations.push((name.to_string(), ns.clone()));
            let span = self.span(m.id.span);
            items.push(Item::Import(ImportDecl {
                source: name.to_string(),
                source_span: span,
                names: Vec::new(),
                default: None,
                namespace: None,
                ns: String::new(),
                module_ns: None,
                span,
            }));
        } else {
            self.ambient_modules.push((name.to_string(), ns.clone()));
        }
        self.namespaces.push(ns.clone());
        let saved = std::mem::replace(&mut self.ns, ns);
        self.declare_depth += 1;
        for s in &body.body {
            self.top_level(s, items);
        }
        self.flush_ambient_fns(None, items);
        self.declare_depth -= 1;
        self.ns = saved;
    }

    fn top_level(&mut self, stmt: &o::Statement<'_>, items: &mut Vec<Item>) {
        if !self.ambient_fns.is_empty() {
            self.flush_ambient_fns(bodiless_fn_name(stmt), items);
        }
        let start = items.len();
        self.top_level_inner(stmt, items);
        let nested = match stmt {
            o::Statement::TSNamespaceDeclaration(_) => true,
            o::Statement::ExportDeclaration(e) => {
                matches!(e.declaration, o::Declaration::TSNamespaceDeclaration(_))
            }
            _ => false,
        };
        // Declarations in ambient modules and namespaces are exported.
        let exported = matches!(stmt, o::Statement::ExportDeclaration(_)) || self.declare_depth > 0;
        if self.ns.is_empty() || nested {
            let inner = match stmt {
                o::Statement::ExportDeclaration(e) => match &e.declaration {
                    o::Declaration::TSNamespaceDeclaration(d) => Some(d),
                    _ => None,
                },
                o::Statement::TSNamespaceDeclaration(d) if exported => Some(d),
                _ => None,
            };
            if let Some(d) = inner {
                if !self.ns.is_empty() {
                    self.ns_exports.push(format!("{}.{}", self.ns, d.id.name));
                }
            }
            return;
        }
        // Inside a namespace: qualify the declared names.
        let ns = self.ns.clone();
        let q = |n: &mut Ident| n.name = format!("{ns}.{}", n.name);
        for (k, item) in items.iter_mut().enumerate().skip(start) {
            match item {
                Item::Function(f) => {
                    q(&mut f.name);
                    if exported {
                        self.ns_exports.push(f.name.name.clone());
                    }
                }
                Item::Class(c) => {
                    q(&mut c.name);
                    if exported {
                        self.ns_exports.push(c.name.name.clone());
                    }
                }
                Item::Interface(i) => q(&mut i.name),
                Item::TypeAlias { name, .. } => q(name),
                Item::Enum(d) => q(&mut d.name),
                Item::Stmt(s) => {
                    if let StmtKind::Let { name, .. } = &mut s.kind {
                        q(name);
                        if exported {
                            self.ns_exports.push(name.name.clone());
                        }
                    }
                    self.stmt_ns.push((k, ns.clone()));
                }
                // Imports and exports at the top level of an imported file.
                Item::Import(i) if is_module_ns(&ns) => {
                    i.ns = ns.clone();
                }
                Item::Import(i) => {
                    self.not_implemented_at("imports inside a namespace", i.span);
                }
                Item::Export(e) if is_module_ns(&ns) => {
                    e.ns = ns.clone();
                }
                Item::Export(e) => {
                    self.not_implemented_at("export lists inside a namespace", e.span);
                }
            }
        }
    }

    /// Places the module's declarations in namespace `ns` (for imported
    /// files).
    pub(crate) fn enter_module_ns(&mut self, ns: &str) {
        if !ns.is_empty() {
            self.ns = ns.to_string();
            self.namespaces.push(ns.to_string());
        }
    }

    /// `namespace A.B { ... }` / `declare namespace A.B { ... }`
    pub(super) fn namespace(&mut self, d: &o::TSNamespaceDeclaration<'_>, items: &mut Vec<Item>) {
        let saved = self.ns.clone();
        self.ns = if saved.is_empty() {
            d.id.name.to_string()
        } else {
            format!("{saved}.{}", d.id.name)
        };
        if !self.namespaces.contains(&self.ns) {
            self.namespaces.push(self.ns.clone());
        }
        // In `declare namespace`, declarations with values are ambient.
        if d.declare {
            self.declare_depth += 1;
        }
        match &d.body {
            o::TSNamespaceDeclarationBody::TSModuleBlock(b) => {
                for s in &b.body {
                    self.top_level(s, items);
                }
            }
            o::TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
                self.namespace(inner, items)
            }
        }
        self.flush_ambient_fns(None, items);
        if d.declare {
            self.declare_depth -= 1;
        }
        self.ns = saved;
    }

    fn top_level_inner(&mut self, stmt: &o::Statement<'_>, items: &mut Vec<Item>) {
        match stmt {
            o::Statement::TSNamespaceDeclaration(d) => self.namespace(d, items),
            o::Statement::TSExternalModuleDeclaration(m)
                if m.id
                    .value
                    .as_str()
                    .is_some_and(|n| n.starts_with("native:")) =>
            {
                self.native_module(m, items)
            }
            o::Statement::TSExternalModuleDeclaration(m) => self.ambient_module(m, items),
            o::Statement::VariableDeclaration(d) if self.class_binding(d).is_some() => {
                let (name, c) = self.class_binding(d).expect("class binding");
                if let Some(c) = self.class_named(c, false, Some(name)) {
                    items.push(Item::Class(c));
                }
            }
            o::Statement::VariableDeclaration(d) if self.has_generic_fn_binding(d) => {
                if let Some(f) = self.lower_generic_fn_binding(d, false) {
                    items.push(Item::Function(f));
                }
            }
            o::Statement::FunctionDeclaration(f) => {
                if let Some(f) = self.function(f, false) {
                    items.push(Item::Function(f));
                }
            }
            o::Statement::ExpressionStatement(e) if proto_alias(&e.expression).is_some() => {
                let (class, method, f) = proto_alias(&e.expression).expect("alias");
                let alias = (f.to_string(), class.to_string(), method.to_string(), e.span);
                self.proto_aliases.push(alias);
            }
            o::Statement::ExpressionStatement(e) if proto_assignment(&e.expression).is_some() => {
                if let Some(f) = self.proto_method(&e.expression) {
                    items.push(Item::Function(f));
                }
            }
            // `export { a, b as c }`
            o::Statement::ExportNamedDeclaration(e) => {
                let mut names = Vec::new();
                for s in &e.specifiers {
                    match (export_name(&s.local), export_name(&s.exported)) {
                        (Some(l), Some(x)) => {
                            if l == x {
                                self.export_names.push(l.clone());
                            }
                            names.push(ExportName {
                                local: self.ident(&l, s.local.span()),
                                exported: self.ident(&x, s.exported.span()),
                            });
                        }
                        _ => self.not_implemented("exporting this name", s.span),
                    }
                }
                if !names.is_empty() {
                    items.push(Item::Export(ExportDecl {
                        source: None,
                        source_span: self.span(e.span),
                        names,
                        all: None,
                        ns: String::new(),
                        module_ns: None,
                        span: self.span(e.span),
                    }));
                }
            }
            // `export { a, b as c } from "./mod"`
            o::Statement::ExportFromDeclaration(e) => {
                let Some(src) = e.source.value.as_str() else {
                    self.not_implemented("module names with lone surrogates", e.source.span);
                    return;
                };
                let mut names = Vec::new();
                for s in &e.specifiers {
                    match (export_name(&s.local), export_name(&s.exported)) {
                        (Some(l), Some(x)) => names.push(ExportName {
                            local: self.ident(&l, s.local.span()),
                            exported: self.ident(&x, s.exported.span()),
                        }),
                        _ => self.not_implemented("re-exporting this name", s.span),
                    }
                }
                items.push(Item::Export(ExportDecl {
                    source: Some(src.to_string()),
                    source_span: self.span(e.source.span),
                    names,
                    all: None,
                    ns: String::new(),
                    module_ns: None,
                    span: self.span(e.span),
                }));
            }
            // `export * from "./mod"` / `export * as ns from "./mod"`
            o::Statement::ExportAllDeclaration(e) => {
                let Some(src) = e.source.value.as_str() else {
                    self.not_implemented("module names with lone surrogates", e.source.span);
                    return;
                };
                let alias = match &e.exported {
                    Some(n) => match export_name(n) {
                        Some(name) => Some(self.ident(&name, n.span())),
                        None => {
                            self.not_implemented("re-exporting this namespace name", n.span());
                            return;
                        }
                    },
                    None => None,
                };
                items.push(Item::Export(ExportDecl {
                    source: Some(src.to_string()),
                    source_span: self.span(e.source.span),
                    names: Vec::new(),
                    all: Some(alias),
                    ns: String::new(),
                    module_ns: None,
                    span: self.span(e.span),
                }));
            }
            o::Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                o::ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    let (name, override_name) = match &f.id {
                        Some(id) => (id.name.to_string(), None),
                        None => ("#default".to_string(), Some(self.ident("#default", f.span))),
                    };
                    self.default_exports.push((self.ns.clone(), name));
                    if let Some(f) = self.function_named(f, true, override_name) {
                        items.push(Item::Function(f));
                    }
                }
                o::ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                    let (name, override_name) = match &c.id {
                        Some(id) => (id.name.to_string(), None),
                        None => ("#default".to_string(), Some(self.ident("#default", c.span))),
                    };
                    self.default_exports.push((self.ns.clone(), name));
                    if let Some(c) = self.class_named(c, true, override_name) {
                        items.push(Item::Class(c));
                    }
                }
                o::ExportDefaultDeclarationKind::TSInterfaceDeclaration(d) => {
                    self.default_exports
                        .push((self.ns.clone(), d.id.name.to_string()));
                    if let Some(i) = self.interface(d) {
                        items.push(i);
                    }
                }
                // `export default name;`
                o::ExportDefaultDeclarationKind::Identifier(i) => {
                    self.export_names.push(i.name.to_string());
                    self.default_exports
                        .push((self.ns.clone(), i.name.to_string()));
                }
                other => match other.as_expression() {
                    Some(expr) => {
                        if let Some(init) = self.expr(expr) {
                            self.default_exports
                                .push((self.ns.clone(), "#default".to_string()));
                            items.push(Item::Stmt(Stmt {
                                kind: StmtKind::Let {
                                    kind: LetKind::Const,
                                    name: self.ident("#default", e.span),
                                    ty: None,
                                    init: Some(init),
                                },
                                span: self.span(e.span),
                            }));
                        }
                    }
                    None => self.not_implemented("`export default` of this declaration", e.span),
                },
            },
            o::Statement::ClassDeclaration(c) => {
                if let Some(c) = self.class(c, false) {
                    items.push(Item::Class(c));
                }
            }
            o::Statement::ExportDeclaration(e) => match &e.declaration {
                o::Declaration::FunctionDeclaration(f) => {
                    if let Some(f) = self.function(f, true) {
                        items.push(Item::Function(f));
                    }
                }
                o::Declaration::ClassDeclaration(c) => {
                    if let Some(c) = self.class(c, true) {
                        items.push(Item::Class(c));
                    }
                }
                o::Declaration::TSInterfaceDeclaration(d) => {
                    if let Some(i) = self.interface(d) {
                        items.push(i);
                    }
                }
                o::Declaration::TSTypeAliasDeclaration(d) => {
                    if let Some(a) = self.type_alias(d) {
                        items.push(a);
                    }
                }
                o::Declaration::TSEnumDeclaration(d) => {
                    if let Some(d) = self.enum_decl(d, true) {
                        items.push(Item::Enum(d));
                    }
                }
                o::Declaration::TSNamespaceDeclaration(d) => self.namespace(d, items),
                // Exported variables are ordinary module variables (only
                // functions and classes are visible to the host).
                o::Declaration::VariableDeclaration(d) if self.has_generic_fn_binding(d) => {
                    if let Some(f) = self.lower_generic_fn_binding(d, true) {
                        items.push(Item::Function(f));
                    }
                }
                o::Declaration::VariableDeclaration(d) => {
                    let mut out = Vec::new();
                    self.var_decl(d, &mut out);
                    items.extend(out.into_iter().map(Item::Stmt));
                }
                other => self.not_implemented("exporting this declaration", other.span()),
            },
            o::Statement::ImportDeclaration(i) => {
                if let Some(d) = self.import(i) {
                    items.push(Item::Import(d));
                }
            }
            o::Statement::TSInterfaceDeclaration(d) => {
                if let Some(i) = self.interface(d) {
                    items.push(i);
                }
            }
            o::Statement::TSTypeAliasDeclaration(d) => {
                if let Some(a) = self.type_alias(d) {
                    items.push(a);
                }
            }
            o::Statement::TSEnumDeclaration(d) => {
                if let Some(d) = self.enum_decl(d, false) {
                    items.push(Item::Enum(d));
                }
            }
            // `export = name;` in an ambient module: its default export.
            o::Statement::TSExportAssignment(e) if self.declare_depth > 0 => match &e.expression {
                o::Expression::Identifier(i) => self
                    .default_exports
                    .push((self.ns.clone(), i.name.to_string())),
                other => self.not_implemented("`export =` of this expression", other.span()),
            },
            _ => {
                let mut out = Vec::new();
                self.stmt_into(stmt, &mut out);
                items.extend(out.into_iter().map(Item::Stmt));
            }
        }
    }

    /// `declare module "native:m" { export function f(...): T; }`: the
    /// types of a native module's functions (see `FnDecl::native`).
    fn native_module(&mut self, m: &o::TSExternalModuleDeclaration<'_>, items: &mut Vec<Item>) {
        let Some(module) = m.id.value.as_str().filter(|n| n.starts_with("native:")) else {
            self.not_implemented("ambient modules other than `native:*`", m.span);
            return;
        };
        let Some(body) = &m.body else { return };
        for s in &body.body {
            let f = match s {
                o::Statement::ExportDeclaration(e) => match &e.declaration {
                    o::Declaration::FunctionDeclaration(f) if f.body.is_none() => f,
                    _ => {
                        self.not_implemented("a declaration other than a function", s.span());
                        continue;
                    }
                },
                _ => {
                    self.not_implemented("a declaration other than an exported function", s.span());
                    continue;
                }
            };
            let Some(id) = &f.id else { continue };
            let Some(type_params) = self.type_params(f.type_parameters.as_deref()) else {
                continue;
            };
            let Some(params) = self.params(&f.params) else {
                continue;
            };
            let Some(ret) = f
                .return_type
                .as_ref()
                .and_then(|t| self.type_expr(&t.type_annotation))
            else {
                self.unsupported(
                    codes::IMPLICIT_ANY,
                    "a native function needs a return type",
                    "write the return type, e.g. `: void`",
                    f.span,
                );
                continue;
            };
            let span = self.span(f.span);
            items.push(Item::Function(FnDecl {
                name: Ident {
                    name: format!("{module}#{}", id.name),
                    span: self.span(id.span),
                },
                type_params,
                params,
                ret: Some(ret),
                overloads: Vec::new(),
                body: Block {
                    stmts: Vec::new().into(),
                    span,
                },
                exported: false,
                generator: false,
                is_async: false,
                rest_unrollable: false,
                native: Some((module.to_string(), id.name.to_string())),
                proto: None,
                span,
            }));
        }
    }

    fn import(&mut self, i: &o::ImportDeclaration<'_>) -> Option<ImportDecl> {
        if i.phase.is_some() || i.with_clause.is_some() {
            self.not_implemented("import phases and attributes", i.span);
            return None;
        }
        // `import "./x"` only runs the module.
        let specifiers = i.specifiers.iter().flatten();
        let mut names = Vec::new();
        let mut default = None;
        let mut namespace = None;
        for s in specifiers {
            match s {
                o::ImportDeclarationSpecifier::ImportSpecifier(s) => {
                    names.push(ImportName {
                        imported: self.ident(&s.imported.name(), s.imported.span()),
                        local: self.ident(&s.local.name, s.local.span),
                    });
                }
                o::ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                    default = Some(self.ident(&s.local.name, s.local.span));
                }
                o::ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                    namespace = Some(self.ident(&s.local.name, s.local.span));
                }
            }
        }
        let Some(source) = i.source.value.as_str() else {
            self.not_implemented("module names with lone surrogates", i.source.span);
            return None;
        };
        Some(ImportDecl {
            source: source.to_string(),
            source_span: self.span(i.source.span),
            names,
            default,
            namespace,
            ns: String::new(),
            module_ns: None,
            span: self.span(i.span),
        })
    }
}
