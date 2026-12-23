//! Lowering from the oxc AST to the ts-lite AST.
//!
//! This is where syntax that ts-lite rejects is reported: features that are
//! unsupported by design get `TSL1xxx` codes, features that are planned but
//! not implemented yet get [`codes::NOT_IMPLEMENTED`].

use std::collections::{HashMap, HashSet};

use oxc_ast::ast as o;
use oxc_span::GetSpan;
use tsl_diagnostics::{codes, Diagnostic, Diagnostics, FileId, Span};

use crate::ast::*;

pub(crate) struct Lowerer {
    file: FileId,
    pub(crate) diags: Diagnostics,
    /// Names listed in `export { ... }`.
    export_names: Vec<String>,
    /// The qualified name of the namespace being lowered (empty outside).
    ns: String,
    namespaces: Vec<String>,
    stmt_ns: Vec<(usize, String)>,
    ns_exports: Vec<String>,
    /// Classes declared inside functions and blocks, hoisted to module
    /// items in a namespace of their own per function body.
    hoisted: Vec<Item>,
    local_ns: Option<String>,
    local_count: usize,
    default_exports: Vec<(String, String)>,
    /// Overload signatures waiting for their implementation, by name.
    overloads: Vec<(String, OverloadSig)>,
    /// Lowering the body of a prototype method (`FnDecl::proto`): `this`
    /// (also in arrow functions inside) reads its parameter `this`.
    this_param: bool,
    /// `X.prototype.m = f;` at the top level: `f`, `X`, `m` and the span.
    proto_aliases: Vec<(String, String, String, oxc_span::Span)>,
    /// Offsets of the `void` that stands for `keyof` in a value-level
    /// mapped expression (see `mapped_rewrites`).
    pub(crate) mapped_keyof: Vec<u32>,
    /// The variables of enclosing functions each local class uses, by the
    /// class's start offset (see `local_class_captures`).
    class_captures: std::collections::HashMap<u32, Vec<String>>,
    /// Lowering a declaration file (`.d.ts`): every declaration is ambient.
    pub(crate) ambient_file: bool,
    /// The module's `file:` URL (`import.meta.url`).
    pub(crate) module_url: String,
    /// Depth of `declare namespace` / `declare module` blocks being lowered.
    declare_depth: u32,
    /// Lowering the members of an ambient class.
    ambient_class: bool,
    /// Signatures of ambient functions (`declare function f(): T;`) waiting
    /// for the end of their overload group: the name, whether exported, and
    /// the signature (see `flush_ambient_fns`).
    ambient_fns: Vec<(Ident, bool, OverloadSig)>,
    /// See `Module::ambient_modules`.
    ambient_modules: Vec<(String, String)>,
    /// See `Module::augmentations`.
    augmentations: Vec<(String, String)>,
    /// Import types (`import("m").T`) are references through a hidden
    /// namespace import of the module: the module namespace importing,
    /// the specifier, the alias and the span of the first use.
    import_types: Vec<(String, String, String, Span)>,
    /// The type `this` denotes in the class or interface being lowered:
    /// the class or interface itself (`this` types are not polymorphic).
    this_type: Option<TypeExpr>,
    /// tsconfig `jsxImportSource`: JSX element types come from its
    /// `jsx-runtime` module (see `jsx_element_type`).
    pub(crate) jsx_import_source: Option<String>,
    /// The file has top-level imports or exports (it is a module, not a
    /// script).
    module_file: bool,
}

/// The type `Name<T, U>` of a class or interface declared with type
/// parameters `T, U`.
fn self_type(name: &Ident, type_params: &[TypeParam]) -> TypeExpr {
    if type_params.is_empty() {
        return TypeExpr::Named(name.clone());
    }
    TypeExpr::Generic {
        name: name.clone(),
        args: type_params
            .iter()
            .map(|p| TypeExpr::Named(p.name.clone()))
            .collect(),
        span: name.span,
    }
}

/// `a.b.c` (identifiers only) as the dotted name `"a.b.c"`.
fn dotted(e: &o::Expression<'_>) -> Option<String> {
    match e {
        o::Expression::Identifier(i) => Some(i.name.to_string()),
        o::Expression::StaticMemberExpression(m) if !m.optional => {
            Some(format!("{}.{}", dotted(&m.object)?, m.property.name))
        }
        _ => None,
    }
}

/// `X.prototype.m = function (this: T, ...) { ... }` with identifiers `X`
/// and `m` (the checker accepts it only in the prelude; other prototype
/// assignments are rejected as modifying a prototype).
fn proto_assignment<'e, 'a>(
    e: &'e o::Expression<'a>,
) -> Option<(&'e str, &'e str, &'e o::Function<'a>)> {
    let o::Expression::AssignmentExpression(a) = e.without_parentheses() else {
        return None;
    };
    if a.operator != o::AssignmentOperator::Assign {
        return None;
    }
    let (class, method) = proto_target(&a.left)?;
    let o::Expression::FunctionExpression(f) = a.right.without_parentheses() else {
        return None;
    };
    f.this_param.as_ref()?.type_annotation.as_ref()?;
    Some((class, method, f))
}

/// The member name of a well-known symbol (`Symbol.iterator` is
/// `@@iterator`, ...).
fn well_known_symbol(m: &o::StaticMemberExpression<'_>) -> Option<&'static str> {
    if !matches!(&m.object, o::Expression::Identifier(i) if i.name == "Symbol") {
        return None;
    }
    Some(match m.property.name.as_str() {
        "iterator" => "@@iterator",
        "asyncIterator" => "@@asyncIterator",
        "dispose" => "@@dispose",
        "asyncDispose" => "@@asyncDispose",
        "toStringTag" => "@@toStringTag",
        "toPrimitive" => "@@toPrimitive",
        _ => return None,
    })
}

/// `X.prototype.m` or `X.prototype[Symbol.iterator]` (method `@@iterator`,
/// any well-known symbol) with identifier `X`: `X` and the method name.
fn proto_target<'e>(target: &'e o::AssignmentTarget<'_>) -> Option<(&'e str, &'e str)> {
    let (object, method, optional) = match target {
        o::AssignmentTarget::StaticMemberExpression(m) => {
            (&m.object, m.property.name.as_str(), m.optional)
        }
        o::AssignmentTarget::ComputedMemberExpression(m) => match &m.expression {
            o::Expression::StaticMemberExpression(k) => {
                (&m.object, well_known_symbol(k)?, m.optional)
            }
            _ => return None,
        },
        _ => return None,
    };
    let o::Expression::StaticMemberExpression(proto) = object else {
        return None;
    };
    let o::Expression::Identifier(class) = &proto.object else {
        return None;
    };
    if proto.property.name != "prototype" || optional || proto.optional {
        return None;
    }
    Some((class.name.as_str(), method))
}

/// `X.prototype.m = f` with identifiers `X`, `m` and `f`.
fn proto_alias<'e>(e: &'e o::Expression<'_>) -> Option<(&'e str, &'e str, &'e str)> {
    let o::Expression::AssignmentExpression(a) = e.without_parentheses() else {
        return None;
    };
    if a.operator != o::AssignmentOperator::Assign {
        return None;
    }
    let (class, method) = proto_target(&a.left)?;
    let o::Expression::Identifier(f) = a.right.without_parentheses() else {
        return None;
    };
    Some((class, method, f.name.as_str()))
}

/// The name of the function a statement declares without a body (an
/// overload or ambient signature), if it does.
fn bodiless_fn_name<'s>(stmt: &'s o::Statement<'_>) -> Option<&'s str> {
    let f = match stmt {
        o::Statement::FunctionDeclaration(f) => f,
        o::Statement::ExportDeclaration(e) => match &e.declaration {
            o::Declaration::FunctionDeclaration(f) => f,
            _ => return None,
        },
        _ => return None,
    };
    match f.body {
        None => f.id.as_ref().map(|i| i.name.as_str()),
        Some(_) => None,
    }
}

/// JSX text as a string child, cleaned up as tsc and Babel do: tabs are
/// spaces, lines are trimmed (but for the start of the first and the end of
/// the last), blank lines are dropped and the others joined by a space;
/// entities are decoded. `None` when nothing is left.
fn jsx_text(raw: &str) -> Option<String> {
    let lines: Vec<&str> = raw
        .split("\r\n")
        .flat_map(|l| l.split(['\n', '\r']))
        .collect();
    let last_non_empty = lines.iter().rposition(|l| !l.trim().is_empty())?;
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        let mut t = line.replace('\t', " ");
        if i != 0 {
            t = t.trim_start_matches(' ').to_string();
        }
        if i != lines.len() - 1 {
            t = t.trim_end_matches(' ').to_string();
        }
        if t.is_empty() {
            continue;
        }
        out.push_str(&t);
        if i != last_non_empty {
            out.push(' ');
        }
    }
    if out.is_empty() {
        return None;
    }
    Some(decode_entities(&out))
}

/// `&amp;`, `&lt;`, `&#123;`, `&#x7b;` ... in JSX text.
fn decode_entities(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let decoded = after.find(';').filter(|&j| j <= 10).and_then(|j| {
            let name = &after[..j];
            let c = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                _ => {
                    let n = if let Some(h) = name.strip_prefix("#x").or(name.strip_prefix("#X")) {
                        u32::from_str_radix(h, 16).ok()
                    } else {
                        name.strip_prefix('#').and_then(|d| d.parse().ok())
                    };
                    n.and_then(char::from_u32)
                }
            }?;
            Some((c, j))
        });
        match decoded {
            Some((c, j)) => {
                out.push(c);
                rest = &after[j + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Whether `ns` is the namespace of a whole module (an imported file or an
/// ambient module), whose imports and exports are allowed.
fn is_module_ns(ns: &str) -> bool {
    ns.starts_with("#m") && !ns.contains('.')
}

/// Whether `f` has a `this` parameter (lowered to `#this`).
fn has_this(f: &FnDecl) -> bool {
    f.params.first().is_some_and(|p| p.name.name == "#this")
}

fn dotted_type(n: &o::TSTypeName<'_>) -> Option<String> {
    match n {
        o::TSTypeName::IdentifierReference(i) => Some(i.name.to_string()),
        o::TSTypeName::QualifiedName(q) => {
            Some(format!("{}.{}", dotted_type(&q.left)?, q.right.name))
        }
        o::TSTypeName::ThisExpression(_) => None,
    }
}

fn export_name(n: &o::ModuleExportName<'_>) -> Option<String> {
    match n {
        o::ModuleExportName::IdentifierName(i) => Some(i.name.to_string()),
        o::ModuleExportName::IdentifierReference(i) => Some(i.name.to_string()),
        o::ModuleExportName::StringLiteral(s) => s.value.as_str().map(str::to_string),
    }
}

impl Lowerer {
    pub(crate) fn new(file: FileId) -> Self {
        Self {
            file,
            diags: Diagnostics::new(),
            export_names: Vec::new(),
            ns: String::new(),
            namespaces: Vec::new(),
            stmt_ns: Vec::new(),
            ns_exports: Vec::new(),
            hoisted: Vec::new(),
            local_ns: None,
            local_count: 0,
            default_exports: Vec::new(),
            overloads: Vec::new(),
            this_param: false,
            proto_aliases: Vec::new(),
            mapped_keyof: Vec::new(),
            class_captures: std::collections::HashMap::new(),
            ambient_file: false,
            module_url: String::new(),
            declare_depth: 0,
            ambient_class: false,
            ambient_fns: Vec::new(),
            ambient_modules: Vec::new(),
            augmentations: Vec::new(),
            import_types: Vec::new(),
            this_type: None,
            jsx_import_source: None,
            module_file: false,
        }
    }

    /// The local name of the hidden namespace import of `source` for an
    /// import type in the current module (see `import_types`).
    fn import_alias(&mut self, source: &str, span: oxc_span::Span) -> String {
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
    fn import_type_name(&mut self, i: &o::TSImportType<'_>) -> Option<Ident> {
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

    /// Whether a declaration (with the `declare` modifier or not) is ambient:
    /// it has no implementation in the program, the host provides it.
    fn is_ambient(&self, declare: bool) -> bool {
        declare || self.ambient_file || self.declare_depth > 0
    }

    /// The body of an ambient function: it throws, as the host does not
    /// provide it.
    fn ambient_body(&self, name: &str, span: Span) -> Block {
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
            }],
            span,
        }
    }

    /// A declared class and an interface of the same name (`declare class
    /// C {}` with `interface C extends Base {}`): the interface's members,
    /// with those of its bases declared in this file, become members of
    /// the class (fields, and methods not provided by the host), as
    /// TypeScript merges the declarations; the interface is hidden.
    fn merge_class_interfaces(&mut self, items: &mut [Item]) {
        let ifaces: HashMap<String, usize> = items
            .iter()
            .enumerate()
            .filter_map(|(k, it)| match it {
                Item::Interface(i) => Some((i.name.name.clone(), k)),
                _ => None,
            })
            .collect();
        let classes: Vec<(usize, usize)> = items
            .iter()
            .enumerate()
            .filter_map(|(k, it)| match it {
                Item::Class(c) => ifaces.get(&c.name.name).map(|&i| (k, i)),
                _ => None,
            })
            .collect();
        for (ck, ik) in classes {
            let mut sigs = Vec::new();
            let mut seen = HashSet::new();
            collect_iface_sigs(items, &ifaces, ik, &mut seen, &mut sigs);
            let Item::Class(c) = &mut items[ck] else {
                unreachable!()
            };
            let has = |c: &ClassDecl, n: &str| {
                c.fields.iter().any(|f| f.name.name == n && !f.is_static)
                    || c.methods.iter().any(|m| m.name.name == n && !m.is_static)
            };
            let mut methods: Vec<(Ident, Vec<OverloadSig>)> = Vec::new();
            for sig in sigs {
                match sig {
                    MemberSig::Property {
                        name,
                        ty,
                        readonly,
                        optional,
                    } if name.name != CALL_MEMBER && !has(c, &name.name) => {
                        let span = name.span;
                        c.fields.push(FieldDecl {
                            name,
                            ty: Some(ty),
                            init: None,
                            is_static: false,
                            readonly,
                            optional,
                            definite: true,
                            access: Access::Public,
                            span,
                        });
                    }
                    MemberSig::Method {
                        name,
                        type_params,
                        params,
                        ret,
                    } if !has(c, &name.name) => {
                        let span = name.span;
                        let sig = OverloadSig {
                            type_params,
                            params,
                            ret,
                            span,
                        };
                        match methods.iter_mut().find(|m| m.0.name == name.name) {
                            Some(m) => m.1.push(sig),
                            None => methods.push((name, vec![sig])),
                        }
                    }
                    _ => {}
                }
            }
            for (name, mut sigs) in methods {
                let span = name.span;
                let body = Some(self.ambient_body(&name.name, span));
                let (type_params, params, ret, overloads) = if sigs.len() == 1 {
                    let s = sigs.pop().expect("one signature");
                    (s.type_params, s.params, Some(s.ret), Vec::new())
                } else {
                    let (params, ret) = Self::ambient_overload_impl(span);
                    (Vec::new(), params, Some(ret), sigs)
                };
                c.methods.push(MethodDecl {
                    name,
                    type_params,
                    params,
                    ret,
                    overloads,
                    body,
                    is_static: false,
                    access: Access::Public,
                    generator: false,
                    is_async: false,
                    decorators: Vec::new(),
                    span,
                });
            }
            if let Item::Interface(i) = &mut items[ik] {
                i.name.name = format!("#merged#{}", i.name.name.replace('.', "#"));
                i.extends.clear();
                i.members.clear();
            }
        }
    }

    /// The parameters and return type of the implementation of ambient
    /// overloads: `(...args: unknown[]): never`.
    fn ambient_overload_impl(span: Span) -> (Vec<Param>, TypeExpr) {
        let named = |n: &str| {
            TypeExpr::Named(Ident {
                name: n.into(),
                span,
            })
        };
        let args = Param {
            name: Ident {
                name: "args".into(),
                span,
            },
            ty: Some(TypeExpr::Array(Box::new(named("unknown")), span)),
            optional: false,
            default: None,
            rest: true,
            pattern: None,
            span,
        };
        (vec![args], named("never"))
    }

    /// Emits the ambient functions whose signatures were collected (all of
    /// them, or all but the group named `keep`, which continues), each with
    /// a throwing body, named in the current namespace.
    fn flush_ambient_fns(&mut self, keep: Option<&str>, items: &mut Vec<Item>) {
        let pending = std::mem::take(&mut self.ambient_fns);
        let (kept, done): (Vec<_>, Vec<_>) = pending
            .into_iter()
            .partition(|(n, _, _)| Some(n.name.as_str()) == keep);
        self.ambient_fns = kept;
        let mut groups: Vec<(Ident, bool, Vec<OverloadSig>)> = Vec::new();
        for (name, exported, sig) in done {
            let exported = exported || self.declare_depth > 0;
            match groups.iter_mut().find(|g| g.0.name == name.name) {
                Some(g) => g.2.push(sig),
                None => groups.push((name, exported, vec![sig])),
            }
        }
        for (mut name, exported, mut sigs) in groups {
            let span = sigs[0].span;
            let body = self.ambient_body(&name.name, span);
            if !self.ns.is_empty() {
                name.name = format!("{}.{}", self.ns, name.name);
                if exported {
                    self.ns_exports.push(name.name.clone());
                }
            }
            let (type_params, params, ret, overloads) = if sigs.len() == 1 {
                let s = sigs.pop().expect("one signature");
                (s.type_params, s.params, s.ret, Vec::new())
            } else {
                let (params, ret) = Self::ambient_overload_impl(span);
                (Vec::new(), params, ret, sigs)
            };
            items.push(Item::Function(FnDecl {
                name,
                type_params,
                params,
                ret: Some(ret),
                overloads,
                body,
                exported,
                generator: false,
                is_async: false,
                rest_unrollable: false,
                native: None,
                proto: None,
                span,
            }));
        }
    }

    /// Reports overload signatures without an implementation.
    fn unimplemented_overloads(&mut self) {
        for (name, sig) in std::mem::take(&mut self.overloads) {
            self.diags.push(
                Diagnostic::error(
                    codes::NOT_IMPLEMENTED,
                    format!("the overload signature of `{name}` has no implementation"),
                )
                .with_span(sig.span)
                .with_help("write the function with a body right after its overload signatures"),
            );
        }
    }

    fn span(&self, s: oxc_span::Span) -> Span {
        Span::new(self.file, s.start, s.end)
    }

    fn not_implemented_at(&mut self, what: &str, span: Span) {
        self.diags.push(
            Diagnostic::error(
                codes::NOT_IMPLEMENTED,
                format!("{what} is not implemented yet"),
            )
            .with_span(span),
        );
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
    fn namespace(&mut self, d: &o::TSNamespaceDeclaration<'_>, items: &mut Vec<Item>) {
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

    /// Marks the functions assigned to prototypes (`X.prototype.m = f;`) as
    /// methods (`FnDecl::proto`); functions with a `this` parameter must be.
    fn link_proto_aliases(&mut self, items: &mut [Item]) {
        for (name, class, method, span) in std::mem::take(&mut self.proto_aliases) {
            let f = items.iter_mut().find_map(|it| match it {
                Item::Function(f) if f.name.name == name && has_this(f) && f.proto.is_none() => {
                    Some(f)
                }
                _ => None,
            });
            match f {
                Some(f) => {
                    f.name.name = format!("{class}#prototype#{method}");
                    f.proto = Some((class, method));
                }
                None => self.prototype(span),
            }
        }
        for it in items.iter() {
            if let Item::Function(f) = it {
                if has_this(f) && f.proto.is_none() {
                    self.diags.push(
                        Diagnostic::error(
                            codes::NOT_IMPLEMENTED,
                            "a function with a `this` parameter must be a prototype method"
                                .to_string(),
                        )
                        .with_span(f.name.span),
                    );
                }
            }
        }
    }

    /// The parameter `this: T` of `f`, as the parameter `#this` (see
    /// `FnDecl::proto`).
    fn this_param(&mut self, f: &o::Function<'_>) -> Option<Option<Param>> {
        let Some(this) = &f.this_param else {
            return Some(None);
        };
        // `this: void`: the function does not use `this`.
        if this
            .type_annotation
            .as_ref()
            .is_some_and(|t| matches!(t.type_annotation, o::TSType::TSVoidKeyword(_)))
        {
            return Some(None);
        }
        let Some(ty) = &this.type_annotation else {
            self.unsupported(
                codes::IMPLICIT_ANY,
                "the `this` parameter needs a type",
                "write its type, e.g. `this: string`",
                this.span,
            );
            return None;
        };
        Some(Some(Param {
            name: self.ident("#this", this.span),
            ty: Some(self.type_expr(&ty.type_annotation)?),
            default: None,
            optional: false,
            rest: false,
            pattern: None,
            span: self.span(this.span),
        }))
    }

    /// `X.prototype.m = function (this: T, ...) { ... };`: a method of the
    /// built-in type `X` denotes (see `FnDecl::proto`).
    fn proto_method(&mut self, e: &o::Expression<'_>) -> Option<FnDecl> {
        let (class, method, f) = proto_assignment(e)?;
        let Some(body) = &f.body else { return None };
        let type_params = self.type_params(f.type_parameters.as_deref())?;
        let mut params = vec![self.this_param(f)??];
        params.extend(self.params(&f.params)?);
        let ret = match &f.return_type {
            Some(t) => Some(self.type_expr(&t.type_annotation)?),
            None => None,
        };
        let rest_unrollable = params
            .last()
            .is_some_and(|p| p.rest && p.pattern.is_none() && rest_unrollable(&p.name.name, body));
        let body = self.body_with_this(body, true);
        Some(FnDecl {
            // Not a dotted name (that would be a namespace member).
            name: self.ident(&format!("{class}#prototype#{method}"), e.span()),
            type_params,
            params,
            ret,
            overloads: Vec::new(),
            body,
            exported: false,
            generator: f.generator,
            is_async: f.r#async,
            rest_unrollable,
            native: None,
            proto: Some((class.to_string(), method.to_string())),
            span: self.span(f.span),
        })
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
                    stmts: Vec::new(),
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

    /// The functions declared in a declaration file.
    pub fn declarations(&mut self, program: &o::Program<'_>) -> Vec<Declared> {
        let mut out = Vec::new();
        for stmt in &program.body {
            match stmt {
                o::Statement::FunctionDeclaration(f) => self.declared_fn(f, None, &mut out),
                o::Statement::ClassDeclaration(c) => self.declared_class(c, None, &mut out),
                o::Statement::TSExternalModuleDeclaration(m) => {
                    let Some(name) = m.id.value.as_str() else {
                        self.not_implemented("module names with lone surrogates", m.id.span);
                        continue;
                    };
                    let Some(body) = &m.body else { continue };
                    for s in &body.body {
                        match s {
                            o::Statement::FunctionDeclaration(f) => {
                                self.declared_fn(f, Some(name), &mut out)
                            }
                            o::Statement::ClassDeclaration(c) => {
                                self.declared_class(c, Some(name), &mut out)
                            }
                            o::Statement::ExportDeclaration(e) => match &e.declaration {
                                o::Declaration::FunctionDeclaration(f) => {
                                    self.declared_fn(f, Some(name), &mut out)
                                }
                                o::Declaration::ClassDeclaration(c) => {
                                    self.declared_class(c, Some(name), &mut out)
                                }
                                other => self.not_implemented(
                                    "a declaration other than a function",
                                    other.span(),
                                ),
                            },
                            other => self.not_implemented(
                                "a declaration other than a function",
                                other.span(),
                            ),
                        }
                    }
                }
                other => self.not_implemented("a declaration other than a function", other.span()),
            }
        }
        out
    }

    fn declared_fn(&mut self, f: &o::Function<'_>, module: Option<&str>, out: &mut Vec<Declared>) {
        let Some(id) = &f.id else { return };
        let name = self.ident(&id.name, id.span);
        if let Some(d) = self.declared_sig(f, name, module) {
            out.push(Declared::Fn(d));
        }
    }

    fn declared_class(&mut self, c: &o::Class<'_>, module: Option<&str>, out: &mut Vec<Declared>) {
        let Some(id) = &c.id else { return };
        if c.type_parameters.is_some() || c.heritage.is_some() {
            self.not_implemented("generic or derived host classes", c.span);
            return;
        }
        let mut ctor = None;
        let mut methods = Vec::new();
        for element in &c.body.body {
            let o::ClassElement::MethodDefinition(m) = element else {
                self.not_implemented("class members other than methods", element.span());
                continue;
            };
            if m.r#static {
                self.not_implemented("static members of host classes", m.span);
                continue;
            }
            match m.kind {
                o::MethodDefinitionKind::Constructor => ctor = self.params(&m.value.params),
                o::MethodDefinitionKind::Method => {
                    let Some(key) = m
                        .key
                        .static_name()
                        .and_then(|k| k.as_str().map(str::to_string))
                    else {
                        self.not_implemented("computed method names", m.span);
                        continue;
                    };
                    let name = self.ident(&key, m.key.span());
                    if let Some(d) = self.declared_sig(&m.value, name, None) {
                        methods.push(d);
                    }
                }
                _ => self.not_implemented("getters and setters", m.span),
            }
        }
        out.push(Declared::Class(DeclaredClass {
            module: module.map(str::to_string),
            name: self.ident(&id.name, id.span),
            ctor,
            methods,
            span: self.span(c.span),
        }));
    }

    fn declared_sig(
        &mut self,
        f: &o::Function<'_>,
        name: Ident,
        module: Option<&str>,
    ) -> Option<DeclaredFn> {
        if f.type_parameters.is_some() {
            self.not_implemented("generic host functions", f.span);
            return None;
        }
        let params = self.params(&f.params)?;
        let Some(ret) = f.return_type.as_ref() else {
            self.diags.push(
                Diagnostic::error(
                    codes::NEEDS_RETURN_TYPE,
                    "a declared function needs a return type",
                )
                .with_span(self.span(f.span)),
            );
            return None;
        };
        let ret = self.type_expr(&ret.type_annotation)?;
        Some(DeclaredFn {
            module: module.map(str::to_string),
            name,
            params,
            ret,
            span: self.span(f.span),
        })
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

    fn function(&mut self, f: &o::Function<'_>, exported: bool) -> Option<FnDecl> {
        self.function_named(f, exported, None)
    }

    fn function_named(
        &mut self,
        f: &o::Function<'_>,
        exported: bool,
        override_name: Option<Ident>,
    ) -> Option<FnDecl> {
        let type_params = self.type_params(f.type_parameters.as_deref())?;
        let name = match (&f.id, override_name) {
            (Some(id), _) => self.ident(id.name.as_str(), id.span),
            (None, Some(name)) => name,
            (None, None) => {
                self.not_implemented("anonymous function declarations", f.span);
                return None;
            }
        };
        let Some(body) = &f.body else {
            // An overload signature: kept for the implementation that
            // follows (or, if ambient, for `flush_ambient_fns`).
            let ambient = self.is_ambient(f.declare);
            if (f.r#async || f.generator) && !ambient {
                self.not_implemented("`async` or generator overload signatures", f.span);
                return None;
            }
            let mut params = self.params(&f.params)?;
            if let Some(this) = self.this_param(f)? {
                params.insert(0, this);
            }
            if let Some(p) = params.iter().find(|p| p.default.is_some()) {
                self.not_implemented(
                    "default parameters in overload signatures",
                    p.span.into_oxc(),
                );
                return None;
            }
            let Some(ret) = &f.return_type else {
                self.unsupported(
                    codes::IMPLICIT_ANY,
                    "an overload signature needs a return type",
                    "write the return type, e.g. `: void`",
                    f.span,
                );
                return None;
            };
            let ret = self.type_expr(&ret.type_annotation)?;
            let sig = OverloadSig {
                type_params,
                params,
                ret,
                span: self.span(f.span),
            };
            if ambient {
                self.ambient_fns.push((name, exported, sig));
            } else {
                self.overloads.push((name.name, sig));
            }
            return None;
        };
        let overloads: Vec<OverloadSig> = {
            let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.overloads)
                .into_iter()
                .partition(|(n, _)| *n == name.name);
            self.overloads = rest;
            mine.into_iter().map(|(_, s)| s).collect()
        };
        if !overloads.is_empty() && f.generator {
            self.not_implemented("overloads of generator functions", f.span);
            return None;
        }
        let mut params = self.params(&f.params)?;
        let this = self.this_param(f)?;
        let has_this = this.is_some();
        if let Some(this) = this {
            params.insert(0, this);
        }
        let ret = f
            .return_type
            .as_ref()
            .and_then(|t| self.type_expr(&t.type_annotation));
        let ret = self.resumable_ret(ret, f.generator, f.r#async, f.span)?;
        let rest_unrollable = !f.generator
            && !f.r#async
            && params.last().is_some_and(|p| {
                p.rest && p.pattern.is_none() && rest_unrollable(&p.name.name, body)
            });
        let body = self.body_with_this(body, has_this);
        Some(FnDecl {
            name,
            type_params,
            params,
            ret,
            overloads,
            body,
            exported,
            generator: f.generator,
            is_async: f.r#async,
            rest_unrollable,
            native: None,
            proto: None,
            span: self.span(f.span),
        })
    }

    /// The return type of a generator (`Generator<T, TReturn, TNext>`, also
    /// written `Iterable<T>`, `Iterator<T>` or `IterableIterator<T>`), async
    /// generator (`AsyncGenerator<T, TReturn, TNext>`, etc.), or async
    /// function (`Promise<T>`).
    fn resumable_ret(
        &mut self,
        ret: Option<TypeExpr>,
        generator: bool,
        is_async: bool,
        span: oxc_span::Span,
    ) -> Option<Option<TypeExpr>> {
        let mut ret = ret;
        if generator && is_async {
            ret = match ret {
                Some(TypeExpr::Generic { name, args, span })
                    if matches!(
                        name.name.as_str(),
                        "AsyncGenerator"
                            | "AsyncIterable"
                            | "AsyncIterator"
                            | "AsyncIterableIterator"
                    ) && !args.is_empty()
                        && args.len() <= 3 =>
                {
                    Some(TypeExpr::Generic {
                        name: Ident::prelude("AsyncGenerator", name.span),
                        args,
                        span,
                    })
                }
                _ => {
                    self.unsupported(
                        codes::IMPLICIT_ANY,
                        "an `async` generator function needs a return type annotation",
                        "write the type of the values it yields, e.g. `: AsyncGenerator<number>`",
                        span,
                    );
                    return None;
                }
            };
            return Some(ret);
        }
        if generator {
            // `Generator<T>`, `Iterable<T>`, `Iterator<T>` or
            // `IterableIterator<T>`: all are `Generator<T, ...>`.
            ret = match ret {
                Some(TypeExpr::Generic { name, args, span })
                    if matches!(
                        name.name.as_str(),
                        "Generator" | "Iterable" | "Iterator" | "IterableIterator"
                    ) && !args.is_empty()
                        && args.len() <= 3 =>
                {
                    Some(TypeExpr::Generic {
                        name: Ident::prelude("Generator", name.span),
                        args,
                        span,
                    })
                }
                _ => {
                    self.unsupported(
                        codes::IMPLICIT_ANY,
                        "a generator function needs a return type annotation",
                        "write the type of the values it yields, e.g. `: Generator<number>`",
                        span,
                    );
                    return None;
                }
            };
            return Some(ret);
        }
        // Without a return type, an async function's result type is
        // inferred (`Promise<T>`, see the checker).
        if is_async
            && ret.is_some()
            && !matches!(&ret, Some(TypeExpr::Generic { name, args, .. })
                if name.name == "Promise" && args.len() == 1)
        {
            self.unsupported(
                codes::IMPLICIT_ANY,
                "an `async` function needs a return type annotation",
                "write the type of its result, e.g. `: Promise<number>` or `: Promise<void>`",
                span,
            );
            return None;
        }
        Some(ret)
    }

    fn params(&mut self, params: &o::FormalParameters<'_>) -> Option<Vec<Param>> {
        let with_props = self.params_with_properties(params, false)?;
        Some(with_props.into_iter().map(|p| p.param).collect())
    }

    /// Parameters, optionally allowing parameter properties
    /// (`public x: number` in constructors).
    fn params_with_properties(
        &mut self,
        params: &o::FormalParameters<'_>,
        allow_properties: bool,
    ) -> Option<Vec<CtorParam>> {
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
            let default = match &p.initializer {
                Some(e) => Some(self.expr(e)?),
                None => None,
            };
            let property = if p.accessibility.is_some() || p.readonly {
                if !allow_properties {
                    self.not_implemented("parameter properties outside constructors", p.span);
                    return None;
                }
                Some((access(p.accessibility), p.readonly))
            } else {
                None
            };
            let (name, pattern) = match &p.pattern {
                o::BindingPattern::BindingIdentifier(id) => {
                    if id.name.as_str() == "arguments" {
                        self.arguments(id.span);
                    }
                    (self.ident(id.name.as_str(), id.span), None)
                }
                other => {
                    if property.is_some() {
                        self.not_implemented("destructuring parameter properties", p.span);
                        return None;
                    }
                    let pattern = self.binding_pattern(other)?;
                    (
                        self.ident(&format!("#param{}", out.len()), p.span),
                        Some(pattern),
                    )
                }
            };
            let ty = p
                .type_annotation
                .as_ref()
                .and_then(|t| self.type_expr(&t.type_annotation));
            out.push(CtorParam {
                param: Param {
                    name,
                    ty,
                    optional: p.optional,
                    default,
                    rest: false,
                    pattern,
                    span: self.span(p.span),
                },
                property,
            });
        }
        if let Some(rest) = &params.rest {
            let (name, pattern) = match &rest.rest.argument {
                o::BindingPattern::BindingIdentifier(id) => {
                    if id.name.as_str() == "arguments" {
                        self.arguments(id.span);
                    }
                    (self.ident(id.name.as_str(), id.span), None)
                }
                other => {
                    let pattern = self.binding_pattern(other)?;
                    (
                        self.ident(&format!("#rest{}", out.len()), rest.span),
                        Some(pattern),
                    )
                }
            };
            let ty = rest
                .type_annotation
                .as_ref()
                .and_then(|t| self.type_expr(&t.type_annotation));
            out.push(CtorParam {
                param: Param {
                    name,
                    ty,
                    optional: false,
                    default: None,
                    rest: true,
                    pattern,
                    span: self.span(rest.span),
                },
                property: None,
            });
        }
        Some(out)
    }

    /// Type parameters of a declaration (an empty list for none).
    fn type_params(
        &mut self,
        decl: Option<&o::TSTypeParameterDeclaration<'_>>,
    ) -> Option<Vec<TypeParam>> {
        let Some(decl) = decl else {
            return Some(Vec::new());
        };
        let mut out = Vec::new();
        for p in &decl.params {
            // `in`, `out`, `in out` variance annotations and `const` type
            // parameters are accepted (generics are monomorphized).
            let constraint = match &p.constraint {
                Some(c) => Some(self.type_expr(c)?),
                None => None,
            };
            let default = match &p.default {
                Some(d) => Some(self.type_expr(d)?),
                None => None,
            };
            out.push(TypeParam {
                name: self.ident(p.name.name.as_str(), p.name.span),
                constraint,
                default,
            });
        }
        Some(out)
    }

    fn type_args(
        &mut self,
        args: Option<&o::TSTypeParameterInstantiation<'_>>,
    ) -> Option<Vec<TypeExpr>> {
        let Some(args) = args else {
            return Some(Vec::new());
        };
        let mut out = Vec::new();
        for a in &args.params {
            out.push(self.type_expr(a)?);
        }
        Some(out)
    }

    /// An interface; one with only an index signature (`interface D {
    /// [k: string]: T }`) is the type alias `type D = Record<string, T>`.
    fn interface(&mut self, d: &o::TSInterfaceDeclaration<'_>) -> Option<Item> {
        let type_params = self.type_params(d.type_parameters.as_deref())?;
        if let ([o::TSSignature::TSIndexSignature(sig)], true) =
            (d.body.body.as_slice(), d.extends.is_empty())
        {
            let key = self.type_expr(&sig.parameter.type_annotation.type_annotation)?;
            let value = self.type_expr(&sig.type_annotation.type_annotation)?;
            let span = self.span(d.span);
            return Some(Item::TypeAlias {
                name: self.ident(d.id.name.as_str(), d.id.span),
                type_params,
                ty: TypeExpr::Generic {
                    name: Ident::prelude("Record", span),
                    args: vec![key, value],
                    span,
                },
                span,
            });
        }
        // An interface of only a call signature is a function type.
        if let ([o::TSSignature::TSCallSignatureDeclaration(c)], true) =
            (d.body.body.as_slice(), d.extends.is_empty())
        {
            let ty = self.call_signature(c)?;
            return Some(Item::TypeAlias {
                name: self.ident(d.id.name.as_str(), d.id.span),
                type_params,
                ty,
                span: self.span(d.span),
            });
        }
        let mut extends = Vec::new();
        for h in &d.extends {
            match &h.type_name {
                o::TSTypeName::IdentifierReference(r) => {
                    let args = self.type_args(h.type_arguments.as_deref())?;
                    extends.push((self.ident(r.name.as_str(), r.span), args))
                }
                _ => {
                    self.not_implemented("this `extends` clause", h.span);
                    return None;
                }
            }
        }
        let name = self.ident(d.id.name.as_str(), d.id.span);
        let outer = self.this_type.replace(self_type(&name, &type_params));
        let members = self.member_sigs(&d.body.body);
        self.this_type = outer;
        let members = members?;
        // (A string index signature with other members, in a declaration.)
        let index = if self.is_ambient(false) {
            d.body.body.iter().find_map(|s| match s {
                o::TSSignature::TSIndexSignature(sig)
                    if matches!(
                        sig.parameter.type_annotation.type_annotation,
                        o::TSType::TSStringKeyword(_)
                    ) =>
                {
                    self.type_expr(&sig.type_annotation.type_annotation)
                }
                _ => None,
            })
        } else {
            None
        };
        Some(Item::Interface(InterfaceDecl {
            name,
            type_params,
            extends,
            members,
            index,
            span: self.span(d.span),
        }))
    }

    fn enum_decl(&mut self, d: &o::TSEnumDeclaration<'_>, exported: bool) -> Option<EnumDecl> {
        let mut members = Vec::new();
        let mut ok = true;
        for m in &d.body.members {
            let name = match &m.id {
                o::TSEnumMemberName::Identifier(i) => self.ident(i.name.as_str(), i.span),
                o::TSEnumMemberName::String(s) | o::TSEnumMemberName::ComputedString(s) => {
                    self.ident(s.value.as_str().unwrap_or_default(), s.span)
                }
                o::TSEnumMemberName::ComputedTemplateString(t) => {
                    self.not_implemented("template literal enum member names", t.span);
                    ok = false;
                    continue;
                }
            };
            let init = match &m.initializer {
                Some(e) => match self.expr(e) {
                    Some(e) => Some(e),
                    None => {
                        ok = false;
                        continue;
                    }
                },
                None => None,
            };
            members.push((name, init));
        }
        ok.then(|| EnumDecl {
            name: self.ident(d.id.name.as_str(), d.id.span),
            members,
            exported,
            span: self.span(d.span),
        })
    }

    fn type_alias(&mut self, d: &o::TSTypeAliasDeclaration<'_>) -> Option<Item> {
        let type_params = self.type_params(d.type_parameters.as_deref())?;
        let ty = self.type_expr(&d.type_annotation)?;
        Some(Item::TypeAlias {
            name: self.ident(d.id.name.as_str(), d.id.span),
            type_params,
            ty,
            span: self.span(d.span),
        })
    }

    fn member_sigs(&mut self, sigs: &[o::TSSignature<'_>]) -> Option<Vec<MemberSig>> {
        let mut out = Vec::new();
        for sig in sigs {
            match sig {
                o::TSSignature::TSPropertySignature(p) => {
                    let name = self.property_key(&p.key)?;
                    let Some(t) = &p.type_annotation else {
                        self.unsupported(
                            codes::IMPLICIT_ANY,
                            "a property needs a type annotation",
                            "implicit `any` is not supported; write the type",
                            p.span,
                        );
                        return None;
                    };
                    let ty = self.type_expr(&t.type_annotation)?;
                    // `f: <T>(x: T) => T` inside an interface or object type is
                    // lowered to a generic method signature so monomorphized
                    // interface dispatch handles it natively.
                    if !p.optional {
                        if let TypeExpr::Func {
                            type_params,
                            params,
                            rest,
                            ret,
                            span: fspan,
                        } = &ty
                        {
                            if !type_params.is_empty() {
                                let m_params: Vec<Param> = params
                                    .iter()
                                    .enumerate()
                                    .map(|(i, pt)| Param {
                                        name: Ident {
                                            name: format!("p{i}"),
                                            span: pt.span(),
                                        },
                                        ty: Some(pt.clone()),
                                        optional: false,
                                        default: None,
                                        rest: *rest && i + 1 == params.len(),
                                        pattern: None,
                                        span: pt.span(),
                                    })
                                    .collect();
                                out.push(MemberSig::Method {
                                    name,
                                    type_params: type_params.clone(),
                                    params: m_params,
                                    ret: (**ret).clone(),
                                });
                                let _ = fspan;
                                continue;
                            }
                        }
                    }
                    out.push(MemberSig::Property {
                        name,
                        ty,
                        readonly: p.readonly,
                        optional: p.optional,
                    });
                }
                // `get x(): T` / `set x(v: T)` describe a property; it is
                // read-only unless there is a setter.
                o::TSSignature::TSMethodSignature(m)
                    if m.kind != o::TSMethodSignatureKind::Method =>
                {
                    let name = self.property_key(&m.key)?;
                    let getter = m.kind == o::TSMethodSignatureKind::Get;
                    let ty = if getter {
                        m.return_type.as_ref().map(|t| &t.type_annotation)
                    } else {
                        m.params
                            .items
                            .first()
                            .and_then(|p| p.type_annotation.as_ref())
                            .map(|t| &t.type_annotation)
                    };
                    let Some(ty) = ty else {
                        self.unsupported(
                            codes::IMPLICIT_ANY,
                            "an accessor signature needs a type annotation",
                            "implicit `any` is not supported; write the type",
                            m.span,
                        );
                        return None;
                    };
                    let ty = self.type_expr(ty)?;
                    let existing = out.iter_mut().find_map(|s| match s {
                        MemberSig::Property {
                            name: n, readonly, ..
                        } if n.name == name.name => Some(readonly),
                        _ => None,
                    });
                    match existing {
                        Some(readonly) => {
                            if !getter {
                                *readonly = false;
                            }
                        }
                        None => out.push(MemberSig::Property {
                            name,
                            ty,
                            readonly: getter,
                            optional: false,
                        }),
                    }
                }
                o::TSSignature::TSMethodSignature(m) => {
                    let name = self.property_key(&m.key)?;
                    let params = self.params(&m.params)?;
                    let Some(ret) = &m.return_type else {
                        self.unsupported(
                            codes::IMPLICIT_ANY,
                            "a method signature needs a return type",
                            "write the return type, e.g. `: void`",
                            m.span,
                        );
                        return None;
                    };
                    let ret = self.type_expr(&ret.type_annotation)?;
                    let type_params = self.type_params(m.type_parameters.as_deref())?;
                    if m.optional {
                        // `f?<T>(x?: T, ...r: U[]): R`: an optional
                        // property of type `<T>(x?: T, ...r: U[]) => R`
                        // (optional parameters as in function types).
                        let rest = params.last().is_some_and(|p| p.rest);
                        let mut types = Vec::new();
                        for p in params {
                            let Some(t) = p.ty else {
                                self.unsupported(
                                    codes::IMPLICIT_ANY,
                                    "a parameter of a method signature needs a type annotation",
                                    "write the type",
                                    p.span.into_oxc(),
                                );
                                return None;
                            };
                            if p.optional || p.default.is_some() {
                                let span = t.span();
                                let undefined = TypeExpr::Named(Ident {
                                    name: "undefined".into(),
                                    span,
                                });
                                types.push(TypeExpr::Union(vec![t, undefined], span));
                            } else {
                                types.push(t);
                            }
                        }
                        out.push(MemberSig::Property {
                            name,
                            ty: TypeExpr::Func {
                                type_params,
                                params: types,
                                rest,
                                ret: Box::new(ret),
                                span: self.span(m.span),
                            },
                            readonly: false,
                            optional: true,
                        });
                        continue;
                    }
                    out.push(MemberSig::Method {
                        name,
                        type_params,
                        params,
                        ret,
                    });
                }
                o::TSSignature::TSConstructSignatureDeclaration(c) => {
                    if c.type_parameters.is_some() {
                        self.not_implemented("generic construct signatures", c.span);
                        return None;
                    }
                    let params = self.params(&c.params)?;
                    let Some(ret) = &c.return_type else {
                        self.unsupported(
                            codes::IMPLICIT_ANY,
                            "a construct signature needs a return type",
                            "write the return type, e.g. `: MyClass`",
                            c.span,
                        );
                        return None;
                    };
                    let ret = self.type_expr(&ret.type_annotation)?;
                    out.push(MemberSig::Ctor {
                        params,
                        ret,
                        span: self.span(c.span),
                    });
                }
                // In declarations the host provides values of: left out
                // (the type then accepts fewer values, never more).
                o::TSSignature::TSIndexSignature(_) if self.is_ambient(false) => {}
                o::TSSignature::TSIndexSignature(sig) => {
                    self.not_implemented("index signatures together with other members", sig.span);
                    return None;
                }
                o::TSSignature::TSCallSignatureDeclaration(c) => {
                    // With other members: a function with properties, whose
                    // function is the hidden property `#call`. (Several: an
                    // overloaded function type.)
                    if out.iter().any(
                        |m| matches!(m, MemberSig::Property { name, .. } if name.name == CALL_MEMBER),
                    ) {
                        self.not_implemented("several call signatures", c.span);
                        return None;
                    }
                    let ty = self.call_signature(c)?;
                    out.push(MemberSig::Property {
                        name: self.ident(CALL_MEMBER, c.span),
                        ty,
                        readonly: true,
                        optional: false,
                    });
                }
            }
        }
        Some(out)
    }

    /// Returns the property key name when it is statically known without
    /// emitting diagnostics; `None` for computed expressions.
    fn static_property_key(&self, key: &o::PropertyKey<'_>) -> Option<Ident> {
        match key {
            o::PropertyKey::StaticIdentifier(id) => Some(self.ident(id.name.as_str(), id.span)),
            o::PropertyKey::PrivateIdentifier(id) => {
                Some(self.ident(&format!("#{}", id.name.as_str()), id.span))
            }
            o::PropertyKey::StaticMemberExpression(m) if well_known_symbol(m).is_some() => {
                Some(self.ident(well_known_symbol(m)?, m.span))
            }
            o::PropertyKey::StaticStringLiteral(s) | o::PropertyKey::StringLiteral(s) => {
                s.value.as_str().map(|v| self.ident(v, s.span))
            }
            o::PropertyKey::StaticNumericLiteral(n) | o::PropertyKey::NumericLiteral(n)
                if n.value.fract() == 0.0 && n.value.abs() < 1e21 =>
            {
                Some(self.ident(&format!("{}", n.value as i64), n.span))
            }
            _ => None,
        }
    }

    fn property_key(&mut self, key: &o::PropertyKey<'_>) -> Option<Ident> {
        match key {
            o::PropertyKey::StaticIdentifier(id) => Some(self.ident(id.name.as_str(), id.span)),
            o::PropertyKey::PrivateIdentifier(id) => {
                Some(self.ident(&format!("#{}", id.name.as_str()), id.span))
            }
            // Well-known symbol member names: `[Symbol.iterator]`,
            // `[Symbol.asyncIterator]`, `[Symbol.dispose]`,
            // `[Symbol.asyncDispose]`, `[Symbol.toStringTag]`.
            o::PropertyKey::StaticMemberExpression(m) if well_known_symbol(m).is_some() => {
                Some(self.ident(well_known_symbol(m)?, m.span))
            }
            // `"a-b": v`, `["a"]: v`
            o::PropertyKey::StaticStringLiteral(s) | o::PropertyKey::StringLiteral(s) => {
                match s.value.as_str() {
                    Some(v) => Some(self.ident(v, s.span)),
                    None => {
                        self.not_implemented("member names with lone surrogates", s.span);
                        None
                    }
                }
            }
            // `1: v`: the canonical string form of the number.
            o::PropertyKey::StaticNumericLiteral(n) | o::PropertyKey::NumericLiteral(n)
                if n.value.fract() == 0.0 && n.value.abs() < 1e21 =>
            {
                Some(self.ident(&format!("{}", n.value as i64), n.span))
            }
            other => {
                self.not_implemented("computed or literal member names", other.span());
                None
            }
        }
    }

    fn class(&mut self, c: &o::Class<'_>, exported: bool) -> Option<ClassDecl> {
        self.class_named(c, exported, None)
    }

    /// `const name = class { ... }` (a single declarator), as the class.
    fn class_binding<'b>(
        &self,
        d: &'b o::VariableDeclaration<'b>,
    ) -> Option<(Ident, &'b o::Class<'b>)> {
        let [decl] = d.declarations.as_slice() else {
            return None;
        };
        let (o::BindingPattern::BindingIdentifier(id), Some(o::Expression::ClassExpression(c))) =
            (&decl.id, &decl.init)
        else {
            return None;
        };
        (d.kind == o::VariableDeclarationKind::Const && decl.type_annotation.is_none())
            .then(|| (self.ident(id.name.as_str(), id.span), &**c))
    }

    /// `const name = <T>(...) => ...` or `const name = function<T>(...) { ...
    /// }`.
    fn has_generic_fn_binding(&self, d: &o::VariableDeclaration<'_>) -> bool {
        if self.ambient_generic_fn_type(d).is_some() {
            return true;
        }
        let [decl] = d.declarations.as_slice() else {
            return false;
        };
        if d.kind != o::VariableDeclarationKind::Const || decl.type_annotation.is_some() {
            return false;
        }
        if !matches!(decl.id, o::BindingPattern::BindingIdentifier(_)) {
            return false;
        }
        match decl.init.as_ref().map(|e| e.without_parentheses()) {
            Some(o::Expression::ArrowFunctionExpression(a)) => a.type_parameters.is_some(),
            Some(o::Expression::FunctionExpression(f)) => {
                f.type_parameters.is_some() && f.this_param.is_none()
            }
            _ => false,
        }
    }

    /// An ambient `const name: <T>(...) => R` (`declare const Plot: <T =
    /// any>(props: PlotProps<T>) => JSX.Element`): the name and its generic
    /// function type, declared as the ambient function `name<T>(...): R`.
    fn ambient_generic_fn_type<'b>(
        &self,
        d: &'b o::VariableDeclaration<'b>,
    ) -> Option<(&'b o::BindingIdentifier<'b>, &'b o::TSFunctionType<'b>)> {
        let [decl] = d.declarations.as_slice() else {
            return None;
        };
        if d.kind != o::VariableDeclarationKind::Const
            || decl.init.is_some()
            || !self.is_ambient(d.declare)
        {
            return None;
        }
        let o::BindingPattern::BindingIdentifier(id) = &decl.id else {
            return None;
        };
        let mut t = &decl.type_annotation.as_ref()?.type_annotation;
        while let o::TSType::TSParenthesizedType(p) = t {
            t = &p.type_annotation;
        }
        match t {
            o::TSType::TSFunctionType(f)
                if f.type_parameters.is_some() && f.this_param.is_none() =>
            {
                Some((id, f))
            }
            _ => None,
        }
    }

    fn lower_generic_fn_binding(
        &mut self,
        d: &o::VariableDeclaration<'_>,
        exported: bool,
    ) -> Option<FnDecl> {
        if let Some((id, f)) = self.ambient_generic_fn_type(d) {
            let name = self.ident(id.name.as_str(), id.span);
            let type_params = self.type_params(f.type_parameters.as_deref())?;
            let params = self.params(&f.params)?;
            let ret = self.type_expr(&f.return_type.type_annotation)?;
            let sig = OverloadSig {
                type_params,
                params,
                ret,
                span: self.span(f.span),
            };
            self.ambient_fns.push((name, exported, sig));
            return None;
        }
        let [decl] = d.declarations.as_slice() else {
            return None;
        };
        let o::BindingPattern::BindingIdentifier(id) = &decl.id else {
            return None;
        };
        let name = self.ident(id.name.as_str(), id.span);
        match decl.init.as_ref()?.without_parentheses() {
            o::Expression::ArrowFunctionExpression(a) => {
                self.lower_generic_arrow(name, a, exported)
            }
            o::Expression::FunctionExpression(f) => self.lower_generic_fn_expr(name, f, exported),
            _ => None,
        }
    }

    fn lower_generic_arrow(
        &mut self,
        name: Ident,
        a: &o::ArrowFunctionExpression<'_>,
        exported: bool,
    ) -> Option<FnDecl> {
        let type_params = self.type_params(a.type_parameters.as_deref())?;
        let params = self.params(&a.params)?;
        let ret = match &a.return_type {
            Some(t) => Some(self.type_expr(&t.type_annotation)?),
            None => None,
        };
        let ret = self.resumable_ret(ret, false, a.r#async, a.span)?;
        let body = match &a.body {
            o::ArrowFunctionBody::FunctionBody(b) => self.function_body(b),
            other => {
                let expr = self.expr(other.to_expression())?;
                let es = expr.span;
                Block {
                    stmts: vec![Stmt {
                        kind: StmtKind::Return(Some(expr)),
                        span: es,
                    }],
                    span: es,
                }
            }
        };
        Some(FnDecl {
            name,
            type_params,
            params,
            ret,
            overloads: Vec::new(),
            body,
            exported,
            generator: false,
            is_async: a.r#async,
            rest_unrollable: false,
            native: None,
            proto: None,
            span: self.span(a.span),
        })
    }

    fn lower_generic_fn_expr(
        &mut self,
        name: Ident,
        f: &o::Function<'_>,
        exported: bool,
    ) -> Option<FnDecl> {
        let type_params = self.type_params(f.type_parameters.as_deref())?;
        let params = self.params(&f.params)?;
        let ret = match &f.return_type {
            Some(t) => Some(self.type_expr(&t.type_annotation)?),
            None => None,
        };
        let ret = self.resumable_ret(ret, f.generator, f.r#async, f.span)?;
        let Some(body) = &f.body else {
            self.not_implemented("function expressions without a body", f.span);
            return None;
        };
        Some(FnDecl {
            name,
            type_params,
            params,
            ret,
            overloads: Vec::new(),
            body: self.function_body(body),
            exported,
            generator: f.generator,
            is_async: f.r#async,
            rest_unrollable: false,
            native: None,
            proto: None,
            span: self.span(f.span),
        })
    }

    /// Hoists a local generic function / generic arrow function into
    /// `self.hoisted` and returns a `LocalGenericFn` statement binding it.
    fn local_generic_fn(&mut self, mut decl: FnDecl) -> StmtKind {
        self.local_count += 1;
        let name = decl.name.clone();
        let qualified = if self.ns.is_empty() {
            format!("#gfn#{}#{}", self.local_count, name.name)
        } else {
            format!("{}.#gfn#{}#{}", self.ns, self.local_count, name.name)
        };
        decl.name.name = qualified.clone();
        decl.exported = false;
        self.hoisted.push(Item::Function(decl));
        StmtKind::LocalGenericFn { name, qualified }
    }

    /// Hoists a type alias declared inside a function or block into
    /// `self.hoisted` and returns a `LocalType` statement binding it.
    fn local_type(&mut self, item: Item) -> StmtKind {
        let Item::TypeAlias {
            name,
            type_params,
            ty,
            span,
        } = item
        else {
            unreachable!("a type alias")
        };
        self.local_count += 1;
        let qualified = if self.ns.is_empty() {
            format!("#type#{}#{}", self.local_count, name.name)
        } else {
            format!("{}.#type#{}#{}", self.ns, self.local_count, name.name)
        };
        self.hoisted.push(Item::TypeAlias {
            name: Ident {
                name: qualified.clone(),
                span: name.span,
            },
            type_params,
            ty,
            span,
        });
        StmtKind::LocalType { name, qualified }
    }

    /// A class declared inside a function or block: hoisted to a module
    /// item in this function body's own namespace.
    fn local_class(&mut self, c: &o::Class<'_>, name: Option<Ident>) -> Option<StmtKind> {
        let ns = match &self.local_ns {
            Some(ns) => ns.clone(),
            None => {
                self.local_count += 1;
                let ns = if self.ns.is_empty() {
                    format!("#local{}", self.local_count)
                } else {
                    format!("{}.#local{}", self.ns, self.local_count)
                };
                self.local_ns = Some(ns.clone());
                ns
            }
        };
        let mut decl = self.class_named(c, false, name)?;
        let name = decl.name.clone();
        let qualified = format!("{ns}.{}", name.name);
        decl.name.name = qualified.clone();
        let (uses, assigns) = free_names(c);
        decl.captures = self
            .class_captures
            .get(&c.span.start)
            .cloned()
            .unwrap_or_default();
        self.hoisted.push(Item::Class(decl));
        Some(StmtKind::LocalClass {
            name,
            qualified,
            uses,
            assigns,
        })
    }

    fn class_named(
        &mut self,
        c: &o::Class<'_>,
        exported: bool,
        name: Option<Ident>,
    ) -> Option<ClassDecl> {
        if let Some(d) = c.decorators.first() {
            self.unsupported(
                codes::DECORATOR,
                "decorators are not supported",
                "call a wrapper function explicitly instead",
                d.span,
            );
            return None;
        }
        let type_params = self.type_params(c.type_parameters.as_deref())?;
        let name = match (name, &c.id) {
            (Some(n), _) => n,
            (None, Some(id)) => self.ident(id.name.as_str(), id.span),
            (None, None) => {
                self.not_implemented("anonymous classes", c.span);
                return None;
            }
        };
        let extends = match &c.heritage {
            None => None,
            Some(h) => {
                let args = self.type_args(h.type_arguments.as_deref())?;
                match &h.expression {
                    o::Expression::Identifier(b) => {
                        Some((self.ident(b.name.as_str(), b.span), args))
                    }
                    other => {
                        self.not_implemented("this base class expression", other.span());
                        return None;
                    }
                }
            }
        };
        let mut implements = Vec::new();
        for i in &c.implements {
            match &i.expression {
                o::TSTypeName::IdentifierReference(r) => {
                    let args = self.type_args(i.type_arguments.as_deref())?;
                    implements.push((self.ident(r.name.as_str(), r.span), args))
                }
                _ => {
                    self.not_implemented("this `implements` clause", i.span);
                    return None;
                }
            }
        }
        let mut cb = ClassMembers::default();
        let mut ok = true;
        let ambient = self.is_ambient(c.declare);
        let outer_ambient = std::mem::replace(&mut self.ambient_class, ambient);
        let outer_this = self.this_type.replace(self_type(&name, &type_params));
        for el in &c.body.body {
            match el {
                o::ClassElement::PropertyDefinition(p) => {
                    ok &= self.class_property(p, &mut cb);
                }
                o::ClassElement::MethodDefinition(m) => {
                    ok &= self.class_method(m, &mut cb);
                }
                o::ClassElement::StaticBlock(b) => {
                    let mut stmts = Vec::new();
                    for s in &b.body {
                        self.stmt_into(s, &mut stmts);
                    }
                    let block = Block {
                        stmts,
                        span: self.span(b.span),
                    };
                    cb.static_blocks.push((cb.fields.len(), block));
                }
                // `accessor x = v` behaves like a plain field.
                o::ClassElement::AccessorProperty(a) => {
                    ok &= self.class_accessor_property(a, &mut cb);
                }
                o::ClassElement::TSIndexSignature(s) => {
                    self.not_implemented("index signatures", s.span);
                    ok = false;
                }
            }
        }
        self.ambient_class = outer_ambient;
        self.this_type = outer_this;
        if ambient {
            self.ambient_members(&name.name, &mut cb);
        }
        for sig in cb.ctor_overloads {
            self.diags.push(
                Diagnostic::error(
                    codes::TYPE_MISMATCH,
                    "the constructor overload signature has no implementation",
                )
                .with_span(sig.span)
                .with_help("write the constructor with a body right after its overload signatures"),
            );
            ok = false;
        }
        for (mname, _, sig) in cb.method_overloads {
            self.diags.push(
                Diagnostic::error(
                    codes::TYPE_MISMATCH,
                    format!("the overload signature of `{mname}` has no implementation"),
                )
                .with_span(sig.span)
                .with_help("write the method with a body right after its overload signatures"),
            );
            ok = false;
        }
        if !ok {
            return None;
        }
        Some(ClassDecl {
            name,
            type_params,
            extends,
            implements,
            is_abstract: c.r#abstract,
            fields: cb.fields,
            methods: cb.methods,
            ctor: cb.ctor,
            static_blocks: cb.static_blocks,
            exported,
            captures: Vec::new(),
            span: self.span(c.span),
        })
    }

    /// Gives the constructor and methods of an ambient class, declared by
    /// signatures only, throwing bodies (overloaded ones an implementation
    /// `(...args: unknown[]): never`).
    fn ambient_members(&mut self, class: &str, cb: &mut ClassMembers) {
        let ctor_sigs = std::mem::take(&mut cb.ctor_overloads);
        if let (None, Some(first)) = (&cb.ctor, ctor_sigs.first()) {
            let span = first.span;
            let body = self.ambient_body(&format!("new {class}"), span);
            let (params, overloads) = if ctor_sigs.len() == 1 {
                (
                    ctor_sigs.into_iter().next().expect("one").params,
                    Vec::new(),
                )
            } else {
                (Self::ambient_overload_impl(span).0, ctor_sigs)
            };
            cb.ctor = Some(CtorDecl {
                params: params
                    .into_iter()
                    .map(|param| CtorParam {
                        param,
                        property: None,
                    })
                    .collect(),
                overloads,
                body,
                access: Access::Public,
                span,
            });
        }
        let mut groups: Vec<(String, bool, Vec<OverloadSig>)> = Vec::new();
        for (name, is_static, sig) in std::mem::take(&mut cb.method_overloads) {
            match groups.iter_mut().find(|g| g.0 == name && g.1 == is_static) {
                Some(g) => g.2.push(sig),
                None => groups.push((name, is_static, vec![sig])),
            }
        }
        for (name, is_static, mut sigs) in groups {
            let span = sigs[0].span;
            let shown = name.replace('#', " ");
            let body = self.ambient_body(&format!("{class}.{shown}"), span);
            let (type_params, params, ret, overloads) = if sigs.len() == 1 {
                let s = sigs.pop().expect("one signature");
                (s.type_params, s.params, s.ret, Vec::new())
            } else {
                let (params, ret) = Self::ambient_overload_impl(span);
                (Vec::new(), params, ret, sigs)
            };
            cb.methods.push(MethodDecl {
                name: Ident { name, span },
                type_params,
                params,
                ret: Some(ret),
                overloads,
                body: Some(body),
                is_static,
                access: Access::Public,
                generator: false,
                is_async: false,
                span,
                decorators: Vec::new(),
            });
        }
    }

    /// Lowers a property definition of a class body into `cb`.
    /// Returns false after reporting an error.
    fn class_property(&mut self, p: &o::PropertyDefinition<'_>, cb: &mut ClassMembers) -> bool {
        if let Some(d) = p.decorators.first() {
            self.unsupported(
                codes::DECORATOR,
                "decorators are not supported",
                "call a wrapper function explicitly instead",
                d.span,
            );
            return false;
        }
        if p.r#type == o::PropertyDefinitionType::TSAbstractPropertyDefinition {
            let Some(name) = self.property_key(&p.key) else {
                return false;
            };
            let ty = p
                .type_annotation
                .as_ref()
                .and_then(|t| self.type_expr(&t.type_annotation));
            let span = self.span(p.span);
            let acc = access(p.accessibility);
            // Desugar `abstract [readonly] x: T` into abstract
            // `get#x(): T` (and `set#x(v: T): void` if mutable).
            cb.methods.push(MethodDecl {
                name: Ident {
                    name: format!("get#{}", name.name),
                    span: name.span,
                },
                type_params: Vec::new(),
                params: Vec::new(),
                ret: ty.clone(),
                overloads: Vec::new(),
                body: None,
                is_static: p.r#static,
                access: acc,
                generator: false,
                is_async: false,
                span,
                decorators: Vec::new(),
            });
            if !p.readonly {
                cb.methods.push(MethodDecl {
                    name: Ident {
                        name: format!("set#{}", name.name),
                        span: name.span,
                    },
                    type_params: Vec::new(),
                    params: vec![Param {
                        name: Ident {
                            name: "#v".into(),
                            span: name.span,
                        },
                        ty,
                        optional: false,
                        default: None,
                        rest: false,
                        pattern: None,
                        span,
                    }],
                    ret: Some(TypeExpr::Named(Ident {
                        name: "void".into(),
                        span,
                    })),
                    overloads: Vec::new(),
                    body: None,
                    is_static: p.r#static,
                    access: acc,
                    generator: false,
                    is_async: false,
                    span,
                    decorators: Vec::new(),
                });
            }
            return true;
        }
        if p.declare && p.value.is_some() {
            self.not_implemented("declared fields with an initializer", p.span);
            return false;
        }
        // `#private;` in a declaration file only says the class has private
        // fields (tsc emits it): nothing to declare.
        if self.ambient_class
            && p.type_annotation.is_none()
            && matches!(&p.key, o::PropertyKey::PrivateIdentifier(id) if id.name == "private")
        {
            return true;
        }
        let definite = p.definite || p.declare || self.ambient_class;
        let Some(name) = self.property_key(&p.key) else {
            return false;
        };
        let ty = p
            .type_annotation
            .as_ref()
            .and_then(|t| self.type_expr(&t.type_annotation));
        // A static field of a declared class: a static getter (and setter)
        // that the host provides (it throws otherwise), as a static field
        // would need a value when the class is initialized.
        if self.ambient_class && p.r#static && p.value.is_none() {
            let span = self.span(p.span);
            let acc = access(p.accessibility);
            let getter = format!("get#{}", name.name);
            cb.methods.push(MethodDecl {
                name: Ident {
                    name: getter.clone(),
                    span: name.span,
                },
                type_params: Vec::new(),
                params: Vec::new(),
                ret: ty.clone(),
                overloads: Vec::new(),
                body: Some(self.ambient_body(&name.name, span)),
                is_static: true,
                access: acc,
                generator: false,
                is_async: false,
                span,
                decorators: Vec::new(),
            });
            if !p.readonly {
                cb.methods.push(MethodDecl {
                    name: Ident {
                        name: format!("set#{}", name.name),
                        span: name.span,
                    },
                    type_params: Vec::new(),
                    params: vec![Param {
                        name: Ident {
                            name: "#v".into(),
                            span: name.span,
                        },
                        ty,
                        optional: false,
                        default: None,
                        rest: false,
                        pattern: None,
                        span,
                    }],
                    ret: Some(TypeExpr::Named(Ident {
                        name: "void".into(),
                        span,
                    })),
                    overloads: Vec::new(),
                    body: Some(self.ambient_body(&name.name, span)),
                    is_static: true,
                    access: acc,
                    generator: false,
                    is_async: false,
                    span,
                    decorators: Vec::new(),
                });
            }
            return true;
        }
        let init = match &p.value {
            Some(v) => match self.expr(v) {
                Some(e) => Some(e),
                None => {
                    return false;
                }
            },
            None => None,
        };
        cb.fields.push(FieldDecl {
            name,
            ty,
            init,
            is_static: p.r#static,
            readonly: p.readonly,
            optional: p.optional,
            definite,
            access: access(p.accessibility),
            span: self.span(p.span),
        });
        true
    }

    /// Lowers a method, accessor or constructor definition of a class body into
    /// `cb`. Returns false after reporting an error.
    fn class_method(&mut self, m: &o::MethodDefinition<'_>, cb: &mut ClassMembers) -> bool {
        let mut ok = true;
        // Decorators of plain methods are kept for the checker
        // (the prelude's `@operator`); others are not supported.
        if let Some(d) = m.decorators.first() {
            if m.kind != o::MethodDefinitionKind::Method {
                self.unsupported(
                    codes::DECORATOR,
                    "decorators are not supported",
                    "call a wrapper function explicitly instead",
                    d.span,
                );
                return false;
            }
        }
        let mut decorators = Vec::new();
        for d in &m.decorators {
            match self.expr(&d.expression) {
                Some(e) => decorators.push(e),
                None => ok = false,
            }
        }
        let f = &m.value;
        match m.kind {
            o::MethodDefinitionKind::Constructor => {
                let Some(params) = self.params_with_properties(&f.params, true) else {
                    return false;
                };
                let Some(body) = &f.body else {
                    if let Some(p) = params.iter().find(|p| p.param.default.is_some()) {
                        self.not_implemented(
                            "default parameters in overload signatures",
                            p.param.span.into_oxc(),
                        );
                        return false;
                    }
                    let plain_params: Vec<Param> = params.into_iter().map(|p| p.param).collect();
                    let span = self.span(m.span);
                    cb.ctor_overloads.push(OverloadSig {
                        type_params: Vec::new(),
                        params: plain_params,
                        ret: TypeExpr::Named(Ident {
                            name: "void".into(),
                            span,
                        }),
                        span,
                    });
                    return ok;
                };
                let overloads = std::mem::take(&mut cb.ctor_overloads);
                let body = self.function_body(body);
                cb.ctor = Some(CtorDecl {
                    params,
                    overloads,
                    body,
                    access: access(m.accessibility),
                    span: self.span(m.span),
                });
            }
            kind => {
                let Some(mut name) = self.property_key(&m.key) else {
                    return false;
                };
                // Accessors are methods named `get#x` / `set#x`.
                match kind {
                    o::MethodDefinitionKind::Get => name.name = format!("get#{}", name.name),
                    o::MethodDefinitionKind::Set => name.name = format!("set#{}", name.name),
                    _ => {}
                }
                let Some(params) = self.params(&f.params) else {
                    return false;
                };
                let ret = f
                    .return_type
                    .as_ref()
                    .and_then(|t| self.type_expr(&t.type_annotation));
                let Some(ret) = self.resumable_ret(ret, f.generator, f.r#async, m.span) else {
                    return false;
                };
                let Some(type_params) = self.type_params(f.type_parameters.as_deref()) else {
                    return false;
                };
                let is_abstract = m.r#type == o::MethodDefinitionType::TSAbstractMethodDefinition;
                if f.body.is_none() && !is_abstract {
                    // Method overload signature (or, in an ambient class,
                    // any member signature: see `ambient_members`).
                    let ambient = self.ambient_class;
                    let ret = match ret {
                        None if ambient && kind == o::MethodDefinitionKind::Set => {
                            Some(TypeExpr::Named(Ident {
                                name: "void".into(),
                                span: self.span(m.span),
                            }))
                        }
                        ret => ret,
                    };
                    if !ambient
                        && (kind != o::MethodDefinitionKind::Method || f.r#async || f.generator)
                    {
                        self.not_implemented(
                            "accessor, `async` or generator overload signatures",
                            m.span,
                        );
                        return false;
                    }
                    if let Some(p) = params.iter().find(|p| p.default.is_some()) {
                        self.not_implemented(
                            "default parameters in overload signatures",
                            p.span.into_oxc(),
                        );
                        return false;
                    }
                    let Some(ret) = ret else {
                        self.unsupported(
                            codes::IMPLICIT_ANY,
                            "an overload signature needs a return type",
                            "write the return type, e.g. `: void`",
                            m.span,
                        );
                        return false;
                    };
                    cb.method_overloads.push((
                        name.name,
                        m.r#static,
                        OverloadSig {
                            type_params,
                            params,
                            ret,
                            span: self.span(m.span),
                        },
                    ));
                    return ok;
                }
                let overloads: Vec<OverloadSig> = {
                    let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut cb.method_overloads)
                        .into_iter()
                        .partition(|(n, st, _)| *n == name.name && *st == m.r#static);
                    cb.method_overloads = rest;
                    mine.into_iter().map(|(_, _, s)| s).collect()
                };
                if !overloads.is_empty() && f.generator {
                    self.not_implemented("overloads of generator methods", m.span);
                    return false;
                }
                let body = match (&f.body, is_abstract) {
                    (Some(b), false) => Some(self.function_body(b)),
                    (None, true) => None,
                    _ => {
                        self.not_implemented("abstract method with body", m.span);
                        return false;
                    }
                };
                cb.methods.push(MethodDecl {
                    name,
                    type_params,
                    params,
                    ret,
                    overloads,
                    body,
                    is_static: m.r#static,
                    access: access(m.accessibility),
                    generator: f.generator,
                    is_async: f.r#async,
                    decorators,
                    span: self.span(m.span),
                });
            }
        }
        ok
    }

    /// Lowers an `accessor` property of a class body into `cb` (as a plain
    /// field). Returns false after reporting an error.
    fn class_accessor_property(
        &mut self,
        a: &o::AccessorProperty<'_>,
        cb: &mut ClassMembers,
    ) -> bool {
        if let Some(d) = a.decorators.first() {
            self.unsupported(
                codes::DECORATOR,
                "decorators are not supported",
                "call a wrapper function explicitly instead",
                d.span,
            );
            return false;
        }
        if a.r#type == o::AccessorPropertyType::TSAbstractAccessorProperty {
            let Some(name) = self.property_key(&a.key) else {
                return false;
            };
            let ty = a
                .type_annotation
                .as_ref()
                .and_then(|t| self.type_expr(&t.type_annotation));
            let span = self.span(a.span);
            let acc = access(a.accessibility);
            cb.methods.push(MethodDecl {
                name: Ident {
                    name: format!("get#{}", name.name),
                    span: name.span,
                },
                type_params: Vec::new(),
                params: Vec::new(),
                ret: ty.clone(),
                overloads: Vec::new(),
                body: None,
                is_static: a.r#static,
                access: acc,
                generator: false,
                is_async: false,
                span,
                decorators: Vec::new(),
            });
            cb.methods.push(MethodDecl {
                name: Ident {
                    name: format!("set#{}", name.name),
                    span: name.span,
                },
                type_params: Vec::new(),
                params: vec![Param {
                    name: Ident {
                        name: "#v".into(),
                        span: name.span,
                    },
                    ty,
                    optional: false,
                    default: None,
                    rest: false,
                    pattern: None,
                    span,
                }],
                ret: Some(TypeExpr::Named(Ident {
                    name: "void".into(),
                    span,
                })),
                overloads: Vec::new(),
                body: None,
                is_static: a.r#static,
                access: acc,
                generator: false,
                is_async: false,
                span,
                decorators: Vec::new(),
            });
            return true;
        }
        let Some(name) = self.property_key(&a.key) else {
            return false;
        };
        let ty = a
            .type_annotation
            .as_ref()
            .and_then(|t| self.type_expr(&t.type_annotation));
        let init = match &a.value {
            Some(v) => match self.expr(v) {
                Some(e) => Some(e),
                None => {
                    return false;
                }
            },
            None => None,
        };
        cb.fields.push(FieldDecl {
            name,
            ty,
            init,
            is_static: a.r#static,
            readonly: false,
            optional: false,
            definite: a.definite,
            access: access(a.accessibility),
            span: self.span(a.span),
        });
        true
    }

    /// The body of a function with its own `this` (not an arrow function).
    fn function_body(&mut self, body: &o::FunctionBody<'_>) -> Block {
        self.body_with_this(body, false)
    }

    /// The body of an arrow function (the `this` of the enclosing code).
    fn arrow_body(&mut self, body: &o::FunctionBody<'_>) -> Block {
        self.body_with_this(body, self.this_param)
    }

    fn body_with_this(&mut self, body: &o::FunctionBody<'_>, this_param: bool) -> Block {
        let mut stmts = Vec::new();
        let saved = self.local_ns.take();
        let saved_this = std::mem::replace(&mut self.this_param, this_param);
        for s in &body.statements {
            self.stmt_into(s, &mut stmts);
        }
        self.this_param = saved_this;
        self.local_ns = saved;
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
            o::TSType::TSNeverKeyword(k) => keyword("never", k.span),
            o::TSType::TSNullKeyword(k) => keyword("null", k.span),
            o::TSType::TSAnyKeyword(k) => keyword("any", k.span),
            o::TSType::TSUnknownKeyword(k) => keyword("unknown", k.span),
            o::TSType::TSObjectKeyword(k) => keyword("object", k.span),
            o::TSType::TSBigIntKeyword(k) => keyword("bigint", k.span),
            o::TSType::TSSymbolKeyword(k) => keyword("symbol", k.span),
            o::TSType::TSUndefinedKeyword(k) => keyword("undefined", k.span),
            o::TSType::TSArrayType(a) => {
                let elem = self.type_expr(&a.element_type)?;
                Some(TypeExpr::Array(Box::new(elem), self.span(a.span)))
            }
            o::TSType::TSTypeReference(r) => self.type_reference(r),
            o::TSType::TSParenthesizedType(p) => self.type_expr(&p.type_annotation),
            o::TSType::TSLiteralType(l) => self.literal_type(l),
            // Template literal types preserve quasis & interpolated types so
            // mapped-type key remapping / `Pick` / `Omit` can compute literal
            // keys.
            o::TSType::TSTemplateLiteralType(t) => self.template_literal_type(t),
            o::TSType::TSTupleType(t) => self.tuple_type(t),
            o::TSType::TSIntersectionType(i) => {
                let mut members = Vec::new();
                for t in &i.types {
                    members.push(self.type_expr(t)?);
                }
                Some(TypeExpr::Intersection(members, self.span(i.span)))
            }
            o::TSType::TSTypeOperatorType(op) => match op.operator {
                o::TSTypeOperatorOperator::Keyof => Some(TypeExpr::KeyOf(
                    Box::new(self.type_expr(&op.type_annotation)?),
                    self.span(op.span),
                )),
                // `readonly T[]`; `readonly [A, B]` is the tuple.
                o::TSTypeOperatorOperator::Readonly => match self.type_expr(&op.type_annotation)? {
                    TypeExpr::Array(e, _) => Some(TypeExpr::ReadonlyArray(e, self.span(op.span))),
                    t => Some(t),
                },
                // `unique symbol` is `symbol`.
                o::TSTypeOperatorOperator::Unique => self.type_expr(&op.type_annotation),
            },
            o::TSType::TSTypeQuery(q) => self.type_query(q),
            o::TSType::TSIndexedAccessType(i) => Some(TypeExpr::Index {
                object: Box::new(self.type_expr(&i.object_type)?),
                index: Box::new(self.type_expr(&i.index_type)?),
                span: self.span(i.span),
            }),
            o::TSType::TSConditionalType(c) => Some(TypeExpr::Conditional {
                check: Box::new(self.type_expr(&c.check_type)?),
                extends: Box::new(self.type_expr(&c.extends_type)?),
                then: Box::new(self.type_expr(&c.true_type)?),
                else_: Box::new(self.type_expr(&c.false_type)?),
                span: self.span(c.span),
            }),
            o::TSType::TSInferType(inf) => self.infer_type(inf),
            o::TSType::TSTypePredicate(p) => self.type_predicate(p),
            o::TSType::TSMappedType(m) => self.mapped_type(m),
            o::TSType::TSUnionType(u) => {
                let mut members = Vec::new();
                for t in &u.types {
                    members.push(self.type_expr(t)?);
                }
                Some(TypeExpr::Union(members, self.span(u.span)))
            }
            o::TSType::TSConstructorType(c) => self.ctor_type(c),
            o::TSType::TSFunctionType(f) => self.function_type(f),
            o::TSType::TSTypeLiteral(l) => self.type_literal(l),
            // `this` in a class or interface: the type itself (see
            // `this_type`).
            o::TSType::TSThisType(t) => match &self.this_type {
                Some(ty) => Some(ty.clone()),
                None => {
                    self.not_implemented("`this` types outside classes and interfaces", t.span);
                    None
                }
            },
            o::TSType::TSImportType(i) => {
                let name = self.import_type_name(i)?;
                let args = self.type_args(i.type_arguments.as_deref())?;
                if args.is_empty() {
                    Some(TypeExpr::Named(name))
                } else {
                    Some(TypeExpr::Generic {
                        name,
                        args,
                        span: self.span(i.span),
                    })
                }
            }
            other => {
                self.not_implemented("this kind of type", other.span());
                None
            }
        }
    }

    /// Lowers a type reference `N` / `N<A>`.
    fn type_reference(&mut self, r: &o::TSTypeReference<'_>) -> Option<TypeExpr> {
        let name = match dotted_type(&r.type_name) {
            Some(n) => self.ident(&n, r.type_name.span()),
            None => {
                self.not_implemented("this type name", r.type_name.span());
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

    /// Lowers a literal type.
    fn literal_type(&mut self, l: &o::TSLiteralType<'_>) -> Option<TypeExpr> {
        let span = self.span(l.span);
        let lit = match &l.literal {
            o::TSLiteral::BooleanLiteral(b) => LitType::Bool(b.value),
            o::TSLiteral::NumericLiteral(n) => LitType::Num(n.value),
            o::TSLiteral::StringLiteral(s) => {
                LitType::Str(s.value.as_str().unwrap_or_default().to_string())
            }
            o::TSLiteral::TemplateLiteral(t) => {
                let s = t
                    .quasis
                    .first()
                    .map(|q| {
                        q.value
                            .cooked
                            .as_ref()
                            .and_then(|c| c.as_str())
                            .unwrap_or(q.value.raw.as_str())
                            .to_string()
                    })
                    .unwrap_or_default();
                LitType::Str(s)
            }
            o::TSLiteral::UnaryExpression(u) => match &u.argument {
                o::Expression::NumericLiteral(n)
                    if u.operator == o::UnaryOperator::UnaryNegation =>
                {
                    LitType::Num(-n.value)
                }
                _ => {
                    self.not_implemented("this literal type", u.span);
                    return None;
                }
            },
            // Literal types are erased: `1n` is `bigint`.
            o::TSLiteral::BigIntLiteral(b) => {
                return Some(TypeExpr::Named(self.ident("bigint", b.span)))
            }
        };
        Some(TypeExpr::Literal(lit, span))
    }

    /// Lowers a template literal type.
    fn template_literal_type(&mut self, t: &o::TSTemplateLiteralType<'_>) -> Option<TypeExpr> {
        let quasis = t
            .quasis
            .iter()
            .map(|q| {
                q.value
                    .cooked
                    .as_ref()
                    .and_then(|c| c.as_str())
                    .unwrap_or(q.value.raw.as_str())
                    .to_string()
            })
            .collect();
        let mut types = Vec::new();
        for ty in &t.types {
            types.push(self.type_expr(ty)?);
        }
        Some(TypeExpr::TemplateLiteral {
            quasis,
            types,
            span: self.span(t.span),
        })
    }

    /// Lowers a tuple type (optional elements must come last).
    fn tuple_type(&mut self, t: &o::TSTupleType<'_>) -> Option<TypeExpr> {
        let mut elems = Vec::new();
        let mut seen_optional = false;
        for el in &t.element_types {
            let elem = match el {
                o::TSTupleElement::TSOptionalType(x) => {
                    seen_optional = true;
                    TupleElem::Optional(self.type_expr(&x.type_annotation)?)
                }
                o::TSTupleElement::TSRestType(x) => match &x.type_annotation {
                    // `...name: T[]`
                    o::TSType::TSNamedTupleMember(m) => match m.element_type.as_ts_type() {
                        Some(t) => TupleElem::Rest(self.type_expr(t)?),
                        None => {
                            self.not_implemented("this tuple element", m.span);
                            return None;
                        }
                    },
                    t => TupleElem::Rest(self.type_expr(t)?),
                },
                o::TSTupleElement::TSNamedTupleMember(m) => {
                    if m.optional {
                        seen_optional = true;
                        match m.element_type.as_ts_type() {
                            Some(t) => TupleElem::Optional(self.type_expr(t)?),
                            None => {
                                self.not_implemented("this tuple element", m.span);
                                return None;
                            }
                        }
                    } else if let o::TSTupleElement::TSRestType(r) = &m.element_type {
                        TupleElem::Rest(self.type_expr(&r.type_annotation)?)
                    } else {
                        if seen_optional {
                            self.diags.push(
                                Diagnostic::error(
                                    codes::SYNTAX,
                                    "a required tuple element cannot follow an optional element",
                                )
                                .with_span(self.span(m.span)),
                            );
                            return None;
                        }
                        match m.element_type.as_ts_type() {
                            Some(t) => TupleElem::Required(self.type_expr(t)?),
                            None => {
                                self.not_implemented("this tuple element", m.span);
                                return None;
                            }
                        }
                    }
                }
                other => {
                    if seen_optional {
                        self.diags.push(
                            Diagnostic::error(
                                codes::SYNTAX,
                                "a required tuple element cannot follow an optional element",
                            )
                            .with_span(self.span(other.span())),
                        );
                        return None;
                    }
                    TupleElem::Required(self.type_expr(other.as_ts_type()?)?)
                }
            };
            elems.push(elem);
        }
        Some(TypeExpr::Tuple(elems, self.span(t.span)))
    }

    /// Lowers `typeof x` / `typeof f<A>` in a type.
    fn type_query(&mut self, q: &o::TSTypeQuery<'_>) -> Option<TypeExpr> {
        let name = match &q.expr_name {
            o::TSTypeQueryExprName::TSImportType(i) => Some(self.import_type_name(i)?.name),
            other => other.as_ts_type_name().and_then(dotted_type),
        };
        match name {
            Some(n) => {
                let args = self.type_args(q.type_arguments.as_deref())?;
                if args.is_empty() {
                    Some(TypeExpr::TypeOf(self.ident(&n, q.span)))
                } else {
                    Some(TypeExpr::TypeOfGeneric {
                        name: self.ident(&n, q.span),
                        args,
                        span: self.span(q.span),
                    })
                }
            }
            None => {
                self.not_implemented("this `typeof` type", q.span);
                None
            }
        }
    }

    /// Lowers `infer T [extends C]`.
    fn infer_type(&mut self, inf: &o::TSInferType<'_>) -> Option<TypeExpr> {
        let name = self.ident(
            inf.type_parameter.name.name.as_str(),
            inf.type_parameter.name.span,
        );
        let constraint = match &inf.type_parameter.constraint {
            Some(c) => Some(Box::new(self.type_expr(c)?)),
            None => None,
        };
        Some(TypeExpr::Infer {
            name,
            constraint,
            span: self.span(inf.span),
        })
    }

    /// Lowers a type predicate `x is T` / `asserts x is T`.
    fn type_predicate(&mut self, p: &o::TSTypePredicate<'_>) -> Option<TypeExpr> {
        let param = match &p.parameter_name {
            o::TSTypePredicateName::Identifier(id) => self.ident(id.name.as_str(), id.span),
            o::TSTypePredicateName::This(t) => self.ident("this", t.span),
        };
        let ty = match &p.type_annotation {
            Some(ann) => Some(self.type_expr(&ann.type_annotation)?),
            None => None,
        };
        Some(TypeExpr::Predicate(Box::new(TypePredicate {
            param,
            ty,
            asserts: p.asserts,
            span: self.span(p.span),
        })))
    }

    /// Lowers a mapped type `{ [P in K as N]?: V }`.
    fn mapped_type(&mut self, m: &o::TSMappedType<'_>) -> Option<TypeExpr> {
        let as_name = match &m.name_type {
            Some(n) => Some(Box::new(self.type_expr(n)?)),
            None => None,
        };
        let Some(value) = &m.type_annotation else {
            self.not_implemented("mapped types without a value type", m.span);
            return None;
        };
        let optional = match m.optional {
            None => None,
            Some(o::TSMappedTypeModifierOperator::Minus) => Some(false),
            Some(_) => Some(true),
        };
        Some(TypeExpr::Mapped {
            param: self.ident(m.key.name.as_str(), m.key.span),
            keys: Box::new(self.type_expr(&m.constraint)?),
            as_name,
            value: Box::new(self.type_expr(value)?),
            optional,
            span: self.span(m.span),
        })
    }

    /// Lowers a constructor type `new (a: A) => R`.
    fn ctor_type(&mut self, c: &o::TSConstructorType<'_>) -> Option<TypeExpr> {
        if c.type_parameters.is_some() {
            self.not_implemented("generic constructor types", c.span);
            return None;
        }
        let params = self.params(&c.params)?;
        let rest = params.last().is_some_and(|p| p.rest);
        let mut tys = Vec::new();
        for p in params {
            match p.ty {
                Some(t) if p.optional => {
                    let span = t.span();
                    tys.push(TypeExpr::Union(
                        vec![
                            t,
                            TypeExpr::Named(Ident {
                                name: "undefined".into(),
                                span,
                            }),
                        ],
                        span,
                    ))
                }
                Some(t) => tys.push(t),
                None => {
                    self.unsupported(
                        codes::IMPLICIT_ANY,
                        "a parameter of a constructor type needs a type annotation",
                        "write the type",
                        p.span.into_oxc(),
                    );
                    return None;
                }
            }
        }
        let ret = self.type_expr(&c.return_type.type_annotation)?;
        Some(TypeExpr::Ctor {
            params: tys,
            rest,
            ret: Box::new(ret),
            is_abstract: c.r#abstract,
            span: self.span(c.span),
        })
    }

    /// Lowers a function type `<T>(a: A) => R`.
    fn function_type(&mut self, f: &o::TSFunctionType<'_>) -> Option<TypeExpr> {
        self.signature_type(
            f.type_parameters.as_deref(),
            &f.params,
            &f.return_type.type_annotation,
            f.span,
        )
    }

    /// A call signature `(x: T): R` (an interface or object type of only
    /// that) as the function type `(x: T) => R`.
    fn call_signature(&mut self, c: &o::TSCallSignatureDeclaration<'_>) -> Option<TypeExpr> {
        let Some(ret) = &c.return_type else {
            self.unsupported(
                codes::IMPLICIT_ANY,
                "a call signature needs a return type",
                "write the return type, e.g. `: void`",
                c.span,
            );
            return None;
        };
        self.signature_type(
            c.type_parameters.as_deref(),
            &c.params,
            &ret.type_annotation,
            c.span,
        )
    }

    fn signature_type(
        &mut self,
        type_params: Option<&o::TSTypeParameterDeclaration<'_>>,
        params: &o::FormalParameters<'_>,
        ret: &o::TSType<'_>,
        span: oxc_span::Span,
    ) -> Option<TypeExpr> {
        let type_params = self.type_params(type_params)?;
        // `this: Foo` is compile-time-only and erased from runtime
        // params.
        let params = self.params(params)?;
        let rest = params.last().is_some_and(|p| p.rest);
        let mut tys = Vec::new();
        for p in params {
            match p.ty {
                Some(t) if p.optional => {
                    let span = t.span();
                    tys.push(TypeExpr::Union(
                        vec![
                            t,
                            TypeExpr::Named(Ident {
                                name: "undefined".into(),
                                span,
                            }),
                        ],
                        span,
                    ))
                }
                Some(t) => tys.push(t),
                None => {
                    self.unsupported(
                        codes::IMPLICIT_ANY,
                        "a parameter of a function type needs a type annotation",
                        "write the type",
                        p.span.into_oxc(),
                    );
                    return None;
                }
            }
        }
        let ret = self.type_expr(ret)?;
        Some(TypeExpr::Func {
            type_params,
            params: tys,
            rest,
            ret: Box::new(ret),
            span: self.span(span),
        })
    }

    /// Lowers an object type literal (an index signature alone is a `Record`).
    fn type_literal(&mut self, l: &o::TSTypeLiteral<'_>) -> Option<TypeExpr> {
        // `{ [k: string]: T }` is `Record<string, T>`.
        if let [o::TSSignature::TSIndexSignature(sig)] = l.members.as_slice() {
            let key = self.type_expr(&sig.parameter.type_annotation.type_annotation)?;
            let value = self.type_expr(&sig.type_annotation.type_annotation)?;
            let span = self.span(l.span);
            return Some(TypeExpr::Generic {
                name: Ident::prelude("Record", span),
                args: vec![key, value],
                span,
            });
        }
        // `{ (x: T): R }` is `(x: T) => R`.
        if let [o::TSSignature::TSCallSignatureDeclaration(c)] = l.members.as_slice() {
            return self.call_signature(c);
        }
        let members = self.member_sigs(&l.members)?;
        Some(TypeExpr::Object(members, self.span(l.span)))
    }

    /// Lowers one statement. Declarations with several declarators expand
    /// to several statements, so the result is pushed into `out`.
    fn stmt_into(&mut self, stmt: &o::Statement<'_>, out: &mut Vec<Stmt>) {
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
                            stmts: init_stmts,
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
                                stmts: vec![u_stmt, *body],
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
                                        stmts: vec![first, *body],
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
                            stmts: vec![first, *body],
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
                            stmts: vec![first, *body],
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
            stmts,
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
                kind: StmtKind::Block(Block { stmts: out, span }),
                span,
            },
        }))
    }

    fn var_decl(&mut self, d: &o::VariableDeclaration<'_>, out: &mut Vec<Stmt>) {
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

    /// A binding pattern (declarations, parameters, `for...of`, `catch`).
    fn binding_pattern(&mut self, p: &o::BindingPattern<'_>) -> Option<Pattern> {
        Some(match p {
            o::BindingPattern::BindingIdentifier(id) => {
                if id.name.as_str() == "arguments" {
                    self.arguments(id.span);
                }
                Pattern::Target(Expr {
                    kind: ExprKind::Ident(self.ident(id.name.as_str(), id.span)),
                    span: self.span(id.span),
                })
            }
            o::BindingPattern::ArrayPattern(a) => {
                let mut elems = Vec::new();
                for e in &a.elements {
                    elems.push(match e.as_binding_pattern() {
                        Some(e) => Some(self.binding_elem(e)?),
                        None => None,
                    });
                }
                let rest = match &a.rest {
                    Some(r) => Some(Box::new(self.binding_pattern(&r.argument)?)),
                    None => None,
                };
                Pattern::Array {
                    elems,
                    rest,
                    span: self.span(a.span),
                }
            }
            o::BindingPattern::ObjectPattern(o) => {
                let mut props = Vec::new();
                for p in &o.properties {
                    let key = self.property_key(&p.key)?;
                    props.push((key, self.binding_elem(&p.value)?));
                }
                let rest = match &o.rest {
                    Some(r) => Some(Box::new(self.binding_pattern(&r.argument)?)),
                    None => None,
                };
                Pattern::Object {
                    props,
                    rest,
                    span: self.span(o.span),
                }
            }
            o::BindingPattern::AssignmentPattern(a) => {
                self.not_implemented("a default value here", a.span);
                return None;
            }
        })
    }

    fn binding_elem(&mut self, p: &o::BindingPattern<'_>) -> Option<PatElem> {
        match p {
            o::BindingPattern::AssignmentPattern(a) => Some(PatElem {
                pattern: self.binding_pattern(&a.left)?,
                default: Some(self.expr(&a.right)?),
            }),
            other => Some(PatElem {
                pattern: self.binding_pattern(other)?,
                default: None,
            }),
        }
    }

    /// An assignment target: an assignable expression or a pattern.
    fn assign_target(&mut self, t: &o::AssignmentTarget<'_>) -> Option<Pattern> {
        Some(match t {
            o::AssignmentTarget::AssignmentTargetIdentifier(id) => Pattern::Target(Expr {
                kind: ExprKind::Ident(self.ident(id.name.as_str(), id.span)),
                span: self.span(id.span),
            }),
            o::AssignmentTarget::StaticMemberExpression(m) => {
                Pattern::Target(self.member_target(m)?)
            }
            o::AssignmentTarget::PrivateFieldExpression(m) => {
                Pattern::Target(self.private_member(m)?)
            }
            o::AssignmentTarget::ComputedMemberExpression(m) => {
                Pattern::Target(self.computed_member(m)?)
            }
            o::AssignmentTarget::ArrayAssignmentTarget(a) => {
                let mut elems = Vec::new();
                for e in &a.elements {
                    elems.push(match e.as_assignment_target_maybe_default() {
                        Some(e) => Some(self.assign_elem(e)?),
                        None => None,
                    });
                }
                let rest = match &a.rest {
                    Some(r) => Some(Box::new(self.assign_target(&r.target)?)),
                    None => None,
                };
                Pattern::Array {
                    elems,
                    rest,
                    span: self.span(a.span),
                }
            }
            o::AssignmentTarget::ObjectAssignmentTarget(o) => {
                let mut props = Vec::new();
                for p in &o.properties {
                    match p {
                        o::AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(i) => {
                            let key = self.ident(i.binding.name.as_str(), i.binding.span);
                            let default = match &i.init {
                                Some(e) => Some(self.expr(e)?),
                                None => None,
                            };
                            let target = Expr {
                                kind: ExprKind::Ident(key.clone()),
                                span: key.span,
                            };
                            props.push((
                                key,
                                PatElem {
                                    pattern: Pattern::Target(target),
                                    default,
                                },
                            ));
                        }
                        o::AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => {
                            let key = self.property_key(&p.name)?;
                            props.push((key, self.assign_elem(&p.binding)?));
                        }
                    }
                }
                let rest = match &o.rest {
                    Some(r) => Some(Box::new(self.assign_target(&r.target)?)),
                    None => None,
                };
                Pattern::Object {
                    props,
                    rest,
                    span: self.span(o.span),
                }
            }
            other => {
                self.not_implemented("this assignment target", other.span());
                return None;
            }
        })
    }

    fn assign_elem(&mut self, e: &o::AssignmentTargetMaybeDefault<'_>) -> Option<PatElem> {
        match e {
            o::AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => Some(PatElem {
                pattern: self.assign_target(&d.binding)?,
                default: Some(self.expr(&d.init)?),
            }),
            other => match other.as_assignment_target() {
                Some(t) => Some(PatElem {
                    pattern: self.assign_target(t)?,
                    default: None,
                }),
                None => {
                    self.not_implemented("this assignment target", other.span());
                    None
                }
            },
        }
    }

    /// `const { [k]: v, a, ...rest } = init` (computed keys, a dictionary
    /// as the source): `v` and `a` read from it and `rest` a copy without
    /// the keys, as plain declarations.
    fn computed_key_pattern(
        &mut self,
        kind: LetKind,
        op: &o::ObjectPattern<'_>,
        init: &o::Expression<'_>,
        out: &mut Vec<Stmt>,
    ) {
        let span = self.span(op.span);
        let ex = |kind| Expr { kind, span };
        let name_of = |p: &o::BindingPattern<'_>| match p {
            o::BindingPattern::BindingIdentifier(id) => Some(id.name.to_string()),
            _ => None,
        };
        let Some(init) = self.expr(init) else {
            return;
        };
        let decl = |name: String, init: Expr| Stmt {
            kind: StmtKind::Let {
                kind,
                name: Ident { name, span },
                ty: None,
                init: Some(init),
            },
            span,
        };
        self.local_count += 1;
        let src = format!("#pick{}x{}", self.file.0, self.local_count);
        let mut stmts = vec![Stmt {
            kind: StmtKind::Let {
                kind: LetKind::Const,
                name: Ident {
                    name: src.clone(),
                    span,
                },
                ty: None,
                init: Some(init),
            },
            span,
        }];
        let src_ref = || Expr {
            kind: ExprKind::Ident(Ident {
                name: src.clone(),
                span,
            }),
            span,
        };
        let mut keys = Vec::new();
        for p in &op.properties {
            let Some(name) = name_of(&p.value) else {
                self.not_implemented("computed member names with this pattern", p.span);
                return;
            };
            let key = if self.static_property_key(&p.key).is_none() {
                {
                    let Some(k) = p.key.as_expression().and_then(|e| self.expr(e)) else {
                        return;
                    };
                    self.local_count += 1;
                    let kname = format!("#key{}x{}", self.file.0, self.local_count);
                    stmts.push(Stmt {
                        kind: StmtKind::Let {
                            kind: LetKind::Const,
                            name: Ident {
                                name: kname.clone(),
                                span,
                            },
                            ty: None,
                            init: Some(k),
                        },
                        span,
                    });
                    let key = ex(ExprKind::Ident(Ident { name: kname, span }));
                    keys.push(key.clone());
                    stmts.push(decl(
                        name,
                        ex(ExprKind::Index {
                            object: Box::new(src_ref()),
                            index: Box::new(key),
                            optional: false,
                        }),
                    ));
                    continue;
                }
            } else {
                let Some(k) = self.property_key(&p.key) else {
                    return;
                };
                k
            };
            keys.push(ex(ExprKind::Str(key.name.clone())));
            stmts.push(decl(
                name,
                ex(ExprKind::Member {
                    object: Box::new(src_ref()),
                    property: key,
                    optional: false,
                }),
            ));
        }
        if let Some(r) = &op.rest {
            let Some(rest) = name_of(&r.argument) else {
                self.not_implemented("this rest pattern", r.span);
                return;
            };
            // A copy, then the keys deleted.
            stmts.push(decl(
                rest.clone(),
                ex(ExprKind::Object(vec![(
                    Ident {
                        name: "...".into(),
                        span,
                    },
                    src_ref(),
                )])),
            ));
            for k in keys {
                stmts.push(Stmt {
                    kind: StmtKind::Expr(ex(ExprKind::Unary {
                        op: UnaryOp::Delete,
                        expr: Box::new(ex(ExprKind::Index {
                            object: Box::new(ex(ExprKind::Ident(Ident {
                                name: rest.clone(),
                                span,
                            }))),
                            index: Box::new(k),
                            optional: false,
                        })),
                    })),
                    span,
                });
            }
        }
        out.extend(stmts);
    }

    /// `const <pattern> = name;`
    fn destructure_stmt(&mut self, kind: LetKind, pattern: Pattern, name: &Ident) -> Stmt {
        Stmt {
            kind: StmtKind::LetPattern {
                kind,
                pattern,
                ty: None,
                init: Expr {
                    kind: ExprKind::Ident(name.clone()),
                    span: name.span,
                },
            },
            span: name.span,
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
            o::Expression::TemplateLiteral(t) => self.lower_template(t)?,
            // ``tag<T>`a${x}b` `` calls `tag<T>(new
            // TemplateStringsArray(cooked, raw), x)`.
            o::Expression::TaggedTemplateExpression(t) => self.lower_tagged_template(t)?,
            o::Expression::Identifier(id) => {
                if id.name.as_str() == "arguments" {
                    self.arguments(id.span);
                    return None;
                }
                ExprKind::Ident(self.ident(id.name.as_str(), id.span))
            }
            o::Expression::ParenthesizedExpression(p) => return self.expr(&p.expression),
            o::Expression::UnaryExpression(u) => self.lower_unary(u)?,
            o::Expression::BinaryExpression(b) => {
                return self.lower_binary(b, span);
            }
            o::Expression::LogicalExpression(l) => {
                let op = match l.operator {
                    o::LogicalOperator::And => LogicalOp::And,
                    o::LogicalOperator::Or => LogicalOp::Or,
                    o::LogicalOperator::Coalesce => LogicalOp::Coalesce,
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
                return self.lower_assign(a, span);
            }
            o::Expression::UpdateExpression(u) => self.lower_update(u)?,
            o::Expression::CallExpression(c) => self.call_expr(c)?,
            o::Expression::NewExpression(n) => self.lower_new(n)?,
            o::Expression::ThisExpression(t) if self.this_param => {
                ExprKind::Ident(self.ident("#this", t.span))
            }
            o::Expression::ThisExpression(_) => ExprKind::This,
            o::Expression::Super(_) => ExprKind::Super,
            o::Expression::PrivateFieldExpression(m) => return self.private_member(m),
            o::Expression::StaticMemberExpression(m) => self.static_member(m)?,
            o::Expression::ComputedMemberExpression(m) => return self.computed_member(m),
            o::Expression::ArrowFunctionExpression(a) => self.lower_arrow(a, span)?,
            o::Expression::FunctionExpression(f) => self.lower_function_expr(f, span)?,
            o::Expression::ClassExpression(c) => self.lower_class_expr(c)?,
            o::Expression::NullLiteral(_) => ExprKind::Null,
            // `import.meta`: the module's `{ url }`.
            o::Expression::ImportMeta(_) => ExprKind::Object(vec![(
                Ident {
                    name: "url".into(),
                    span,
                },
                Expr {
                    kind: ExprKind::Str(self.module_url.clone()),
                    span,
                },
            )]),
            // `import("./m")`: a promise of the module's namespace object, the
            // module loaded with the program (a hidden namespace import).
            o::Expression::ImportExpression(i)
                if i.options.is_none()
                    && i.phase.is_none()
                    && matches!(&i.source, o::Expression::StringLiteral(s) if s.value.as_str().is_some()) =>
            {
                let o::Expression::StringLiteral(src) = &i.source else {
                    unreachable!("a string")
                };
                let source = src.value.as_str().unwrap_or_default().to_string();
                let alias = self.import_alias(&source, src.span);
                let ident = |name: &str| Ident {
                    name: name.to_string(),
                    span,
                };
                ExprKind::Call {
                    optional: false,
                    callee: Box::new(Expr {
                        kind: ExprKind::Member {
                            object: Box::new(Expr {
                                kind: ExprKind::Ident(ident("Promise")),
                                span,
                            }),
                            property: ident("resolve"),
                            optional: false,
                        },
                        span,
                    }),
                    type_args: Vec::new(),
                    args: vec![Expr {
                        kind: ExprKind::Ident(ident(&alias)),
                        span,
                    }],
                }
            }
            o::Expression::TSNonNullExpression(n) => ExprKind::NonNull(self.boxed(&n.expression)?),
            // `x as const` preserves tuple shape on array literals.
            o::Expression::TSAsExpression(a)
                if matches!(&a.type_annotation, o::TSType::TSTypeReference(r)
                    if matches!(&r.type_name, o::TSTypeName::IdentifierReference(i) if i.name == "const")) =>
            {
                ExprKind::ConstAssert(self.boxed(&a.expression)?)
            }
            o::Expression::TSAsExpression(a) => ExprKind::As {
                expr: self.boxed(&a.expression)?,
                ty: self.type_expr(&a.type_annotation)?,
            },
            o::Expression::TSTypeAssertion(a) => ExprKind::As {
                expr: self.boxed(&a.expression)?,
                ty: self.type_expr(&a.type_annotation)?,
            },
            o::Expression::TSSatisfiesExpression(a) => ExprKind::Satisfies {
                expr: self.boxed(&a.expression)?,
                ty: self.type_expr(&a.type_annotation)?,
            },
            o::Expression::ChainExpression(c) => self.lower_chain(c, span)?,
            o::Expression::ArrayExpression(a) => self.lower_array(a)?,
            o::Expression::ObjectExpression(a) if self.mapped_key(a).is_some() => {
                self.lower_mapped_object(a)?
            }
            o::Expression::ObjectExpression(a) => {
                let has_computed = a.properties.iter().any(|p| match p {
                    o::ObjectPropertyKind::ObjectProperty(p) => {
                        self.static_property_key(&p.key).is_none()
                    }
                    _ => false,
                });
                if has_computed {
                    self.lower_object_computed(a)?
                } else {
                    self.lower_object_plain(a)?
                }
            }
            o::Expression::BigIntLiteral(b) => ExprKind::BigInt(b.value.to_string()),
            // `/p/f` is `new RegExp("p", "f")` (a new object each time, as in
            // JavaScript; the compiled expression is shared, C6b).
            o::Expression::RegExpLiteral(r) => {
                let str_expr = |text: String| Expr {
                    kind: ExprKind::Str(text),
                    span: self.span(r.span),
                };
                ExprKind::New {
                    class: Ident::prelude("RegExp", self.span(r.span)),
                    type_args: Vec::new(),
                    args: vec![
                        str_expr(r.regex.pattern.text.to_string()),
                        str_expr(r.regex.flags.to_string()),
                    ],
                }
            }
            o::Expression::AwaitExpression(a) => ExprKind::Await(self.boxed(&a.argument)?),
            o::Expression::YieldExpression(y) => ExprKind::Yield {
                arg: match &y.argument {
                    Some(a) => Some(self.boxed(a)?),
                    None => None,
                },
                delegate: y.delegate,
            },
            o::Expression::SequenceExpression(q) => {
                let mut items = Vec::new();
                for e in &q.expressions {
                    items.push(self.expr(e)?);
                }
                ExprKind::Comma(items)
            }
            o::Expression::TSInstantiationExpression(i) => ExprKind::Instantiation {
                expr: self.boxed(&i.expression)?,
                type_args: self.type_args(Some(&i.type_arguments))?,
            },
            o::Expression::JSXElement(el) => return self.jsx_element(el),
            o::Expression::JSXFragment(f) => return self.jsx_fragment(f),
            other => {
                self.not_implemented("this expression", other.span());
                return None;
            }
        };
        Some(Expr { kind, span })
    }

    /// The type of JSX elements: `JSX.Element` of the JSX import source's
    /// `jsx-runtime` module (tsconfig `jsxImportSource`), else the global
    /// `JSX` namespace's.
    fn jsx_element_type(&mut self, span: oxc_span::Span) -> TypeExpr {
        let name = match self.jsx_import_source.clone() {
            Some(source) => {
                let alias = self.import_alias(&format!("{source}/jsx-runtime"), span);
                format!("{alias}.JSX.Element")
            }
            None => "JSX.Element".to_string(),
        };
        TypeExpr::Named(self.ident(&name, span))
    }

    /// `<C a={x} {...p}>children</C>`: a call of the component with its
    /// props, `C({ a: x, ...p, children })`, of type `JSX.Element` (tsc's
    /// rules for function components; one child is the `children` value,
    /// several an array of them).
    fn jsx_element(&mut self, el: &o::JSXElement<'_>) -> Option<Expr> {
        let span = self.span(el.span);
        let open = &el.opening_element;
        if open.type_arguments.is_some() {
            self.not_implemented("type arguments of JSX elements", open.span);
            return None;
        }
        let callee = self.jsx_tag(&open.name)?;
        let mut entries: Vec<ObjEntry> = Vec::new();
        let mut spread = false;
        for attr in &open.attributes {
            match attr {
                o::JSXAttributeItem::Attribute(a) => {
                    let name = match &a.name {
                        o::JSXAttributeName::Identifier(i) => self.ident(&i.name, i.span),
                        o::JSXAttributeName::NamespacedName(n) => {
                            self.ident(&format!("{}:{}", n.namespace.name, n.name.name), n.span)
                        }
                    };
                    let value = match &a.value {
                        // `<C disabled />`
                        None => Expr {
                            kind: ExprKind::Bool(true),
                            span: self.span(a.span),
                        },
                        Some(o::JSXAttributeValue::StringLiteral(s)) => Expr {
                            kind: ExprKind::Str(s.value.as_str().unwrap_or_default().to_string()),
                            span: self.span(s.span),
                        },
                        Some(o::JSXAttributeValue::ExpressionContainer(c)) => match &c.expression {
                            o::JSXExpression::EmptyExpression(e) => {
                                self.unsupported(
                                    codes::SYNTAX,
                                    "a JSX attribute value cannot be empty",
                                    "write an expression between the braces",
                                    e.span,
                                );
                                return None;
                            }
                            other => self.expr(other.as_expression()?)?,
                        },
                        Some(o::JSXAttributeValue::Element(e)) => self.jsx_element(e)?,
                        Some(o::JSXAttributeValue::Fragment(f)) => self.jsx_fragment(f)?,
                    };
                    entries.push(ObjEntry::Named(name, value));
                }
                o::JSXAttributeItem::SpreadAttribute(s) => {
                    spread = true;
                    entries.push(ObjEntry::Spread(self.expr(&s.argument)?));
                }
            }
        }
        if let Some(children) = self.jsx_children(&el.children, span)? {
            entries.push(ObjEntry::Named(self.ident("children", el.span), children));
        }
        // (Spreads as in object literals, `...` entries.)
        let _ = spread;
        let props = ExprKind::Object(
            entries
                .into_iter()
                .map(|e| match e {
                    ObjEntry::Named(n, v) => (n, v),
                    ObjEntry::Spread(v) => (
                        Ident {
                            name: "...".into(),
                            span: v.span,
                        },
                        v,
                    ),
                    ObjEntry::Computed(..) => unreachable!("no computed keys in JSX"),
                })
                .collect(),
        );
        let call = Expr {
            kind: ExprKind::Call {
                optional: false,
                callee: Box::new(callee),
                type_args: Vec::new(),
                args: vec![Expr { kind: props, span }],
            },
            span,
        };
        let ty = self.jsx_element_type(el.span);
        Some(Expr {
            kind: ExprKind::Jsx(Box::new(call), ty),
            span,
        })
    }

    /// `<>children</>`: the children (an array of them), as a `JSX.Element`.
    fn jsx_fragment(&mut self, f: &o::JSXFragment<'_>) -> Option<Expr> {
        let span = self.span(f.span);
        let items = self.jsx_child_list(&f.children)?;
        let ty = self.jsx_element_type(f.span);
        Some(Expr {
            kind: ExprKind::Jsx(
                Box::new(Expr {
                    kind: ExprKind::Array(items),
                    span,
                }),
                ty,
            ),
            span,
        })
    }

    /// The `children` prop: none, the one child, or an array of them.
    fn jsx_children(&mut self, children: &[o::JSXChild<'_>], span: Span) -> Option<Option<Expr>> {
        let mut items = self.jsx_child_list(children)?;
        Some(match items.len() {
            0 => None,
            1 => items.pop(),
            _ => Some(Expr {
                kind: ExprKind::Array(items),
                span,
            }),
        })
    }

    /// The children of an element or fragment, with JSX text cleaned up as
    /// in tsc (lines trimmed, blank lines and empty texts dropped).
    fn jsx_child_list(&mut self, children: &[o::JSXChild<'_>]) -> Option<Vec<Expr>> {
        let mut items = Vec::new();
        for c in children {
            match c {
                o::JSXChild::Text(t) => {
                    if let Some(text) = jsx_text(&t.value) {
                        items.push(Expr {
                            kind: ExprKind::Str(text),
                            span: self.span(t.span),
                        });
                    }
                }
                o::JSXChild::Element(e) => items.push(self.jsx_element(e)?),
                o::JSXChild::Fragment(f) => items.push(self.jsx_fragment(f)?),
                o::JSXChild::ExpressionContainer(c) => match &c.expression {
                    o::JSXExpression::EmptyExpression(_) => {}
                    other => items.push(self.expr(other.as_expression()?)?),
                },
                o::JSXChild::Spread(s) => {
                    self.not_implemented("spread JSX children", s.span);
                    return None;
                }
            }
        }
        Some(items)
    }

    /// The component a JSX tag names: `C`, `ns.C`, `this.C`.
    fn jsx_tag(&mut self, name: &o::JSXElementName<'_>) -> Option<Expr> {
        let span = self.span(name.span());
        let kind = match name {
            o::JSXElementName::IdentifierReference(i) => {
                ExprKind::Ident(self.ident(&i.name, i.span))
            }
            o::JSXElementName::MemberExpression(m) => return self.jsx_member(m),
            o::JSXElementName::ThisExpression(_) => ExprKind::This,
            // Lower-case tags are intrinsic elements (`JSX.IntrinsicElements`).
            o::JSXElementName::Identifier(i) => {
                self.not_implemented("intrinsic JSX elements (lower-case tags)", i.span);
                return None;
            }
            o::JSXElementName::NamespacedName(n) => {
                self.not_implemented("namespaced JSX tags", n.span);
                return None;
            }
        };
        Some(Expr { kind, span })
    }

    fn jsx_member(&mut self, m: &o::JSXMemberExpression<'_>) -> Option<Expr> {
        let object = match &m.object {
            o::JSXMemberExpressionObject::IdentifierReference(i) => Expr {
                kind: ExprKind::Ident(self.ident(&i.name, i.span)),
                span: self.span(i.span),
            },
            o::JSXMemberExpressionObject::MemberExpression(inner) => self.jsx_member(inner)?,
            o::JSXMemberExpressionObject::ThisExpression(t) => Expr {
                kind: ExprKind::This,
                span: self.span(t.span),
            },
        };
        Some(Expr {
            kind: ExprKind::Member {
                object: Box::new(object),
                property: self.ident(&m.property.name, m.property.span),
                optional: false,
            },
            span: self.span(m.span),
        })
    }

    /// Lowers a template literal.
    fn lower_template(&mut self, t: &o::TemplateLiteral<'_>) -> Option<ExprKind> {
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
        Some(ExprKind::Template { quasis, exprs })
    }

    /// Lowers a tagged template to a call with a `TemplateStringsArray`.
    fn lower_tagged_template(&mut self, t: &o::TaggedTemplateExpression<'_>) -> Option<ExprKind> {
        let type_args = self.type_args(t.type_arguments.as_deref())?;
        let mut exprs = Vec::new();
        for x in &t.quasi.expressions {
            exprs.push(self.expr(x)?);
        }
        let mut cooked = Vec::new();
        let mut raw = Vec::new();
        for q in &t.quasi.quasis {
            let r = q
                .value
                .raw
                .as_str()
                .replace("\r\n", "\n")
                .replace('\r', "\n");
            let c = q
                .value
                .cooked
                .and_then(|c| c.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| r.clone());
            cooked.push(Expr {
                kind: ExprKind::Str(c),
                span: self.span(q.span),
            });
            raw.push(Expr {
                kind: ExprKind::Str(r),
                span: self.span(q.span),
            });
        }
        let qspan = self.span(t.quasi.span);
        let tsa = Expr {
            kind: ExprKind::New {
                class: Ident::prelude("TemplateStringsArray", qspan),
                type_args: Vec::new(),
                args: vec![
                    Expr {
                        kind: ExprKind::Array(cooked),
                        span: qspan,
                    },
                    Expr {
                        kind: ExprKind::Array(raw),
                        span: qspan,
                    },
                ],
            },
            span: qspan,
        };
        let mut args = vec![tsa];
        args.extend(exprs);
        Some(ExprKind::Call {
            optional: false,
            callee: self.boxed(&t.tag)?,
            type_args,
            args,
        })
    }

    /// Lowers a unary expression.
    fn lower_unary(&mut self, u: &o::UnaryExpression<'_>) -> Option<ExprKind> {
        let op = match u.operator {
            o::UnaryOperator::UnaryNegation => UnaryOp::Neg,
            o::UnaryOperator::UnaryPlus => UnaryOp::Plus,
            o::UnaryOperator::LogicalNot => UnaryOp::Not,
            o::UnaryOperator::BitwiseNot => UnaryOp::BitNot,
            o::UnaryOperator::Typeof => UnaryOp::TypeOf,
            o::UnaryOperator::Void => UnaryOp::Void,
            o::UnaryOperator::Delete => UnaryOp::Delete,
        };
        Some(ExprKind::Unary {
            op,
            expr: self.boxed(&u.argument)?,
        })
    }

    /// Lowers a binary expression (`instanceof` included).
    fn lower_binary(&mut self, b: &o::BinaryExpression<'_>, span: Span) -> Option<Expr> {
        let kind = {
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
                o::BinaryOperator::StrictEquality => BinaryOp::Eq,
                o::BinaryOperator::StrictInequality => BinaryOp::Ne,
                o::BinaryOperator::Equality => BinaryOp::LooseEq,
                o::BinaryOperator::Inequality => BinaryOp::LooseNe,
                o::BinaryOperator::LessThan => BinaryOp::Lt,
                o::BinaryOperator::LessEqualThan => BinaryOp::Le,
                o::BinaryOperator::GreaterThan => BinaryOp::Gt,
                o::BinaryOperator::GreaterEqualThan => BinaryOp::Ge,
                o::BinaryOperator::In => BinaryOp::In,
                o::BinaryOperator::Instanceof => {
                    let expr = self.boxed(&b.left)?;
                    if let Some(class) = dotted(&b.right) {
                        return Some(Expr {
                            kind: ExprKind::InstanceOf {
                                expr,
                                class: self.ident(&class, b.right.span()),
                            },
                            span,
                        });
                    }
                    return Some(Expr {
                        kind: ExprKind::InstanceOfExpr {
                            expr,
                            rhs: self.boxed(&b.right)?,
                        },
                        span,
                    });
                }
            };
            ExprKind::Binary {
                op,
                lhs: self.boxed(&b.left)?,
                rhs: self.boxed(&b.right)?,
            }
        };
        Some(Expr { kind, span })
    }

    /// Lowers an assignment: plain, compound, logical or to a pattern.
    fn lower_assign(&mut self, a: &o::AssignmentExpression<'_>, span: Span) -> Option<Expr> {
        let kind = {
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
                o::AssignmentOperator::LogicalAnd
                | o::AssignmentOperator::LogicalOr
                | o::AssignmentOperator::LogicalNullish => None,
            };
            let logical = match a.operator {
                o::AssignmentOperator::LogicalAnd => Some(LogicalOp::And),
                o::AssignmentOperator::LogicalOr => Some(LogicalOp::Or),
                o::AssignmentOperator::LogicalNullish => Some(LogicalOp::Coalesce),
                _ => None,
            };
            let target = match self.assign_target(&a.left)? {
                Pattern::Target(t) => t,
                pattern => {
                    if op.is_some() {
                        self.not_implemented("compound assignment to a pattern", a.span);
                        return None;
                    }
                    return Some(Expr {
                        kind: ExprKind::AssignPattern {
                            pattern: Box::new(pattern),
                            value: self.boxed(&a.right)?,
                        },
                        span,
                    });
                }
            };
            if let Some(logical) = logical {
                // `a ||= b` is `a = a || b` (the target is evaluated
                // again).
                let value = Expr {
                    kind: ExprKind::Logical {
                        op: logical,
                        lhs: Box::new(target.clone()),
                        rhs: self.boxed(&a.right)?,
                    },
                    span,
                };
                return Some(Expr {
                    kind: ExprKind::Assign {
                        op: None,
                        target: Box::new(target),
                        value: Box::new(value),
                    },
                    span,
                });
            }
            ExprKind::Assign {
                op,
                target: Box::new(target),
                value: self.boxed(&a.right)?,
            }
        };
        Some(Expr { kind, span })
    }

    /// Lowers `++x` / `x--`.
    fn lower_update(&mut self, u: &o::UpdateExpression<'_>) -> Option<ExprKind> {
        let target = match &u.argument {
            o::SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => Expr {
                kind: ExprKind::Ident(self.ident(id.name.as_str(), id.span)),
                span: self.span(id.span),
            },
            o::SimpleAssignmentTarget::ComputedMemberExpression(m) => self.computed_member(m)?,
            o::SimpleAssignmentTarget::StaticMemberExpression(m) => self.member_target(m)?,
            o::SimpleAssignmentTarget::PrivateFieldExpression(m) => self.private_member(m)?,
            other => {
                self.not_implemented("this update target", other.span());
                return None;
            }
        };
        Some(ExprKind::Update {
            op: match u.operator {
                o::UpdateOperator::Increment => UpdateOp::Inc,
                o::UpdateOperator::Decrement => UpdateOp::Dec,
            },
            prefix: u.prefix,
            target: Box::new(target),
        })
    }

    /// Lowers `new C(args)`.
    fn lower_new(&mut self, n: &o::NewExpression<'_>) -> Option<ExprKind> {
        if let o::Expression::Identifier(id) = &n.callee {
            match id.name.as_str() {
                "Function" => {
                    self.unsupported(
                        codes::NEW_FUNCTION,
                        "`new Function` is not supported",
                        "write the code as a normal function; to load scripts at run \
                                 time, let the Rust host call `vm.load`",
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
        let type_args = self.type_args(n.type_arguments.as_deref())?;
        let mut args = Vec::new();
        for a in &n.arguments {
            match a {
                o::Argument::SpreadElement(s) => args.push(Expr {
                    kind: ExprKind::Spread(self.boxed(&s.argument)?),
                    span: self.span(s.span),
                }),
                other => args.push(self.expr(other.to_expression())?),
            }
        }
        Some(if let Some(class) = dotted(&n.callee) {
            ExprKind::New {
                class: self.ident(&class, n.callee.span()),
                type_args,
                args,
            }
        } else {
            ExprKind::NewExpr {
                callee: self.boxed(&n.callee)?,
                type_args,
                args,
            }
        })
    }

    /// Lowers an arrow function.
    fn lower_arrow(&mut self, a: &o::ArrowFunctionExpression<'_>, span: Span) -> Option<ExprKind> {
        if a.type_parameters.is_some() {
            self.not_implemented("generic arrow functions", a.span);
            return None;
        }
        let ret = match &a.return_type {
            Some(t) => Some(self.type_expr(&t.type_annotation)?),
            None => None,
        };
        if a.r#async {
            self.resumable_ret(ret.clone(), false, true, a.span)?;
        }
        let params = self.params(&a.params)?;
        let body = match &a.body {
            o::ArrowFunctionBody::FunctionBody(b) => LambdaBody::Block(self.arrow_body(b)),
            other => LambdaBody::Expr(Box::new(self.expr(other.to_expression())?)),
        };
        Some(ExprKind::Lambda(Box::new(Lambda {
            name: None,
            params,
            ret,
            body,
            is_arrow: true,
            is_async: a.r#async,
            is_generator: false,
            span,
        })))
    }

    /// Lowers a function expression.
    fn lower_function_expr(&mut self, f: &o::Function<'_>, span: Span) -> Option<ExprKind> {
        if f.type_parameters.is_some() {
            self.not_implemented("generic function expressions", f.span);
            return None;
        }
        let params = self.params(&f.params)?;
        let mut ret = match &f.return_type {
            Some(t) => Some(self.type_expr(&t.type_annotation)?),
            None => None,
        };
        let Some(body) = &f.body else {
            self.not_implemented("function expressions without a body", f.span);
            return None;
        };
        if (f.r#async || f.generator) && ret.is_some() {
            ret = self.resumable_ret(ret, f.generator, f.r#async, f.span)?;
        }
        Some(ExprKind::Lambda(Box::new(Lambda {
            name: f
                .id
                .as_ref()
                .map(|id| self.ident(id.name.as_str(), id.span)),
            params,
            ret,
            body: LambdaBody::Block(self.function_body(body)),
            is_arrow: false,
            is_async: f.r#async,
            is_generator: f.generator,
            span,
        })))
    }

    /// Lowers a class expression (hoisted as a local class).
    fn lower_class_expr(&mut self, c: &o::Class<'_>) -> Option<ExprKind> {
        self.local_count += 1;
        let synth_name = match &c.id {
            Some(id) => self.ident(id.name.as_str(), id.span),
            None => self.ident(&format!("#class{}", self.local_count), c.span),
        };
        let StmtKind::LocalClass {
            qualified,
            uses,
            assigns,
            ..
        } = self.local_class(c, Some(synth_name))?
        else {
            unreachable!()
        };
        Some(ExprKind::ClassExpr {
            qualified,
            uses,
            assigns,
        })
    }

    /// Lowers an optional chain `a?.b`.
    fn lower_chain(&mut self, c: &o::ChainExpression<'_>, span: Span) -> Option<ExprKind> {
        let inner = match &c.expression {
            o::ChainElement::CallExpression(call) => Expr {
                kind: self.call_expr(call)?,
                span,
            },
            o::ChainElement::TSNonNullExpression(n) => Expr {
                kind: ExprKind::NonNull(self.boxed(&n.expression)?),
                span,
            },
            o::ChainElement::StaticMemberExpression(m) => Expr {
                kind: self.static_member(m)?,
                span,
            },
            o::ChainElement::ComputedMemberExpression(m) => self.computed_member(m)?,
            o::ChainElement::PrivateFieldExpression(m) => self.private_member(m)?,
        };
        Some(ExprKind::Chain(Box::new(inner)))
    }

    /// Lowers an array literal.
    fn lower_array(&mut self, a: &o::ArrayExpression<'_>) -> Option<ExprKind> {
        let mut items = Vec::new();
        for el in &a.elements {
            match el {
                o::ArrayExpressionElement::SpreadElement(s) => items.push(Expr {
                    kind: ExprKind::Spread(self.boxed(&s.argument)?),
                    span: self.span(s.span),
                }),
                o::ArrayExpressionElement::Elision(e) => {
                    self.not_implemented("holes in array literals", e.span);
                    return None;
                }
                other => items.push(self.expr(other.to_expression())?),
            }
        }
        Some(ExprKind::Array(items))
    }

    /// Lowers a value-level mapped object `{ [P in keyof x]: e }`.
    fn lower_mapped_object(&mut self, a: &o::ObjectExpression<'_>) -> Option<ExprKind> {
        let (p, param, source, as_name) = self.mapped_key(a)?;
        let param = self.ident(&param.name, param.span);
        let source = Box::new(self.expr(source)?);
        let as_name = match as_name {
            Some(t) => Some(self.type_expr(t)?),
            None => None,
        };
        let value = Box::new(self.expr(&p.value)?);
        Some(ExprKind::Mapped {
            param,
            source,
            as_name,
            value,
        })
    }

    /// Lowers an object literal with computed keys.
    fn lower_object_computed(&mut self, a: &o::ObjectExpression<'_>) -> Option<ExprKind> {
        let mut entries = Vec::new();
        for p in &a.properties {
            match p {
                o::ObjectPropertyKind::ObjectProperty(p) => {
                    let value = self.expr(&p.value)?;
                    if self.static_property_key(&p.key).is_none() {
                        let Some(ke) = p.key.as_expression() else {
                            self.not_implemented("this computed property key", p.key.span());
                            return None;
                        };
                        entries.push(ObjEntry::Computed(self.expr(ke)?, value));
                    } else {
                        let name = self.property_key(&p.key)?;
                        entries.push(ObjEntry::Named(name, value));
                    }
                }
                o::ObjectPropertyKind::MethodProperty(m) => {
                    let f = &m.value;
                    if f.type_parameters.is_some() {
                        self.not_implemented("generic methods in object literals", m.span);
                        return None;
                    }
                    let mut name = self.property_key(&m.key)?;
                    match m.kind {
                        o::ObjectMethodKind::Get => name.name = format!("get#{}", name.name),
                        o::ObjectMethodKind::Set => name.name = format!("set#{}", name.name),
                        o::ObjectMethodKind::Method => {}
                    }
                    let params = self.params(&f.params)?;
                    let mut ret = match &f.return_type {
                        Some(t) => Some(self.type_expr(&t.type_annotation)?),
                        None => None,
                    };
                    if (f.r#async || f.generator) && ret.is_some() {
                        ret = self.resumable_ret(ret, f.generator, f.r#async, m.span)?;
                    }
                    let body = LambdaBody::Block(self.function_body(f.body.as_ref()?));
                    let lambda = Expr {
                        kind: ExprKind::Lambda(Box::new(Lambda {
                            name: None,
                            params,
                            ret,
                            body,
                            is_arrow: false,
                            is_async: f.r#async,
                            is_generator: f.generator,
                            span: self.span(m.span),
                        })),
                        span: self.span(m.span),
                    };
                    entries.push(ObjEntry::Named(name, lambda));
                }
                o::ObjectPropertyKind::SpreadProperty(s) => {
                    entries.push(ObjEntry::Spread(self.expr(&s.argument)?));
                }
            }
        }
        Some(ExprKind::ObjectComputed(entries))
    }

    /// Lowers an object literal with static keys.
    fn lower_object_plain(&mut self, a: &o::ObjectExpression<'_>) -> Option<ExprKind> {
        let mut props = Vec::new();
        for p in &a.properties {
            match p {
                o::ObjectPropertyKind::ObjectProperty(p) => {
                    let name = self.property_key(&p.key)?;
                    let value = self.expr(&p.value)?;
                    props.push((name, value));
                }
                // `m(x) { ... }`: a property holding a function.
                o::ObjectPropertyKind::MethodProperty(m) => {
                    let f = &m.value;
                    if f.type_parameters.is_some() {
                        self.not_implemented("generic methods in object literals", m.span);
                        return None;
                    }
                    // Accessors are recorded as `get#x` / `set#x`.
                    let mut name = self.property_key(&m.key)?;
                    match m.kind {
                        o::ObjectMethodKind::Get => name.name = format!("get#{}", name.name),
                        o::ObjectMethodKind::Set => name.name = format!("set#{}", name.name),
                        o::ObjectMethodKind::Method => {}
                    }
                    let params = self.params(&f.params)?;
                    let mut ret = match &f.return_type {
                        Some(t) => Some(self.type_expr(&t.type_annotation)?),
                        None => None,
                    };
                    if (f.r#async || f.generator) && ret.is_some() {
                        ret = self.resumable_ret(ret, f.generator, f.r#async, m.span)?;
                    }
                    let body = LambdaBody::Block(self.function_body(f.body.as_ref()?));
                    let lambda = Expr {
                        kind: ExprKind::Lambda(Box::new(Lambda {
                            name: None,
                            params,
                            ret,
                            body,
                            is_arrow: false,
                            is_async: f.r#async,
                            is_generator: f.generator,
                            span: self.span(m.span),
                        })),
                        span: self.span(m.span),
                    };
                    props.push((name, lambda));
                }
                // `...value`: recorded under the name `...`.
                o::ObjectPropertyKind::SpreadProperty(s) => {
                    let value = self.expr(&s.argument)?;
                    props.push((self.ident("...", s.span), value));
                }
            }
        }
        Some(ExprKind::Object(props))
    }

    fn call_expr(&mut self, c: &o::CallExpression<'_>) -> Option<ExprKind> {
        if let o::Expression::Identifier(id) = &c.callee {
            if id.name.as_str() == "eval" {
                self.unsupported(
                    codes::EVAL,
                    "`eval` is not supported",
                    "write the code as a normal function; to load scripts at run time, \
                         let the Rust host call `vm.load`",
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
        let type_args = self.type_args(c.type_arguments.as_deref())?;
        let callee = match c.callee.without_parentheses() {
            o::Expression::ArrowFunctionExpression(a) if a.type_parameters.is_some() => {
                self.local_count += 1;
                let q = format!("#gfn#{}", self.local_count);
                let id = self.ident(&q, a.span);
                let decl = self.lower_generic_arrow(id.clone(), a, false)?;
                self.hoisted.push(Item::Function(decl));
                Box::new(Expr {
                    kind: ExprKind::Ident(id),
                    span: self.span(a.span),
                })
            }
            o::Expression::FunctionExpression(f)
                if f.type_parameters.is_some() && f.this_param.is_none() =>
            {
                self.local_count += 1;
                let q = format!("#gfn#{}", self.local_count);
                let id = self.ident(&q, f.span);
                let decl = self.lower_generic_fn_expr(id.clone(), f, false)?;
                self.hoisted.push(Item::Function(decl));
                Box::new(Expr {
                    kind: ExprKind::Ident(id),
                    span: self.span(f.span),
                })
            }
            _ => self.boxed(&c.callee)?,
        };
        let mut args = Vec::new();
        for a in &c.arguments {
            match a {
                o::Argument::SpreadElement(s) => args.push(Expr {
                    kind: ExprKind::Spread(self.boxed(&s.argument)?),
                    span: self.span(s.span),
                }),
                other => args.push(self.expr(other.to_expression())?),
            }
        }
        Some(ExprKind::Call {
            optional: c.optional,
            callee,
            type_args,
            args,
        })
    }

    fn static_member(&mut self, m: &o::StaticMemberExpression<'_>) -> Option<ExprKind> {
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
        Some(ExprKind::Member {
            object: self.boxed(&m.object)?,
            property: self.ident(m.property.name.as_str(), m.property.span),
            optional: m.optional,
        })
    }

    /// The parts of `{ [P in keyof x as N]: e }`: the property, `P`, `x`
    /// and `N` (see `mapped_rewrites`).
    #[allow(clippy::type_complexity)]
    fn mapped_key<'a, 'b>(
        &self,
        a: &'b o::ObjectExpression<'a>,
    ) -> Option<(
        &'b o::ObjectProperty<'a>,
        &'b o::IdentifierReference<'a>,
        &'b o::Expression<'a>,
        Option<&'b o::TSType<'a>>,
    )> {
        if self.mapped_keyof.is_empty() || a.properties.len() != 1 {
            return None;
        }
        let o::ObjectPropertyKind::ObjectProperty(p) = &a.properties[0] else {
            return None;
        };
        let key = p.key.as_expression()?;
        let (bin, as_name) = match key {
            o::Expression::TSAsExpression(t) => (&t.expression, Some(&t.type_annotation)),
            other => (other, None),
        };
        let o::Expression::BinaryExpression(b) = bin else {
            return None;
        };
        if b.operator != o::BinaryOperator::In {
            return None;
        }
        let o::Expression::Identifier(param) = &b.left else {
            return None;
        };
        let (right, as_name) = match (&b.right, as_name) {
            (o::Expression::TSAsExpression(t), None) => (&t.expression, Some(&t.type_annotation)),
            (r, n) => (r, n),
        };
        let o::Expression::UnaryExpression(u) = right else {
            return None;
        };
        if u.operator != o::UnaryOperator::Void || !self.mapped_keyof.contains(&u.span.start) {
            return None;
        }
        Some((p, param, &u.argument, as_name))
    }

    fn computed_member(&mut self, m: &o::ComputedMemberExpression<'_>) -> Option<Expr> {
        // `o[Symbol.dispose]`, `o[Symbol.asyncDispose]`, `o[Symbol.iterator]`,
        // `o[Symbol.asyncIterator]`, `o[Symbol.toStringTag]`.
        if let o::Expression::StaticMemberExpression(sym) = &m.expression {
            if let Some(name) = well_known_symbol(sym) {
                return Some(Expr {
                    kind: ExprKind::Member {
                        object: self.boxed(&m.object)?,
                        property: self.ident(name, sym.span),
                        optional: m.optional,
                    },
                    span: self.span(m.span),
                });
            }
        }
        // `o["name"]` is `o.name` (also for names that are not identifiers).
        if let o::Expression::StringLiteral(s) = &m.expression {
            if let Some(name) = s.value.as_str() {
                return Some(Expr {
                    kind: ExprKind::Member {
                        object: self.boxed(&m.object)?,
                        property: self.ident(name, s.span),
                        optional: m.optional,
                    },
                    span: self.span(m.span),
                });
            }
        }
        Some(Expr {
            kind: ExprKind::Index {
                object: self.boxed(&m.object)?,
                index: self.boxed(&m.expression)?,
                optional: m.optional,
            },
            span: self.span(m.span),
        })
    }

    /// `obj.name` used as an assignment target.
    fn member_target(&mut self, m: &o::StaticMemberExpression<'_>) -> Option<Expr> {
        let modifies_prototype = m.property.name.as_str() == "__proto__"
            || matches!(&m.object, o::Expression::StaticMemberExpression(inner)
                if inner.property.name.as_str() == "prototype");
        if modifies_prototype {
            self.prototype(m.span);
            return None;
        }
        if m.optional {
            self.not_implemented("optional chaining", m.span);
            return None;
        }
        Some(Expr {
            kind: ExprKind::Member {
                object: self.boxed(&m.object)?,
                property: self.ident(m.property.name.as_str(), m.property.span),
                optional: false,
            },
            span: self.span(m.span),
        })
    }

    /// `obj.#name` (including optional chaining `obj?.#name`).
    fn private_member(&mut self, m: &o::PrivateFieldExpression<'_>) -> Option<Expr> {
        Some(Expr {
            kind: ExprKind::Member {
                object: self.boxed(&m.object)?,
                property: self.ident(&format!("#{}", m.field.name.as_str()), m.field.span),
                optional: m.optional,
            },
            span: self.span(m.span),
        })
    }

    /// Reports calls such as `Object.setPrototypeOf`. Returns true when a
    /// diagnostic was emitted.
    fn check_reflection_call(&mut self, m: &o::StaticMemberExpression<'_>) -> bool {
        let o::Expression::Identifier(obj) = &m.object else {
            return false;
        };
        match (obj.name.as_str(), m.property.name.as_str()) {
            ("Object", "setPrototypeOf") => self.prototype(m.span),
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

fn access(a: Option<o::TSAccessibility>) -> Access {
    match a {
        Some(o::TSAccessibility::Private) => Access::Private,
        Some(o::TSAccessibility::Protected) => Access::Protected,
        _ => Access::Public,
    }
}

trait IntoOxcSpan {
    fn into_oxc(self) -> oxc_span::Span;
}

impl IntoOxcSpan for Span {
    fn into_oxc(self) -> oxc_span::Span {
        oxc_span::Span::new(self.start, self.end)
    }
}

/// Whether the rest parameter `name` is used in `body` only as `for (... of
/// name)` (at least once) and `name.length`, at the top function level (not
/// in a nested function), and is never assigned or shadowed (see
/// [`FnDecl::rest_unrollable`]).
fn rest_unrollable(name: &str, body: &o::FunctionBody<'_>) -> bool {
    use oxc_ast_visit::Visit;
    struct Uses<'n> {
        name: &'n str,
        refs: usize,
        ok: usize,
        loops: usize,
        bad: bool,
        depth: usize,
    }
    impl<'a> Visit<'a> for Uses<'_> {
        fn visit_identifier_reference(&mut self, it: &o::IdentifierReference<'a>) {
            if it.name == self.name {
                self.refs += 1;
                if self.depth > 0 {
                    self.bad = true;
                }
            }
        }
        fn visit_binding_identifier(&mut self, it: &o::BindingIdentifier<'a>) {
            if it.name == self.name {
                self.bad = true;
            }
        }
        fn visit_simple_assignment_target(&mut self, it: &o::SimpleAssignmentTarget<'a>) {
            if let o::SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = it {
                if id.name == self.name {
                    self.bad = true;
                }
            }
            oxc_ast_visit::walk::walk_simple_assignment_target(self, it);
        }
        fn visit_for_of_statement(&mut self, it: &o::ForOfStatement<'a>) {
            if let o::Expression::Identifier(id) = &it.right {
                if id.name == self.name {
                    if it.r#await {
                        self.bad = true;
                    }
                    self.ok += 1;
                    self.loops += 1;
                }
            }
            oxc_ast_visit::walk::walk_for_of_statement(self, it);
        }
        fn visit_static_member_expression(&mut self, it: &o::StaticMemberExpression<'a>) {
            if let o::Expression::Identifier(id) = &it.object {
                if id.name == self.name && it.property.name == "length" {
                    self.ok += 1;
                }
            }
            oxc_ast_visit::walk::walk_static_member_expression(self, it);
        }
        // Nested functions and arrow functions (the top body is walked
        // directly).
        fn visit_function_body(&mut self, it: &o::FunctionBody<'a>) {
            self.depth += 1;
            oxc_ast_visit::walk::walk_function_body(self, it);
            self.depth -= 1;
        }
        fn visit_class(&mut self, it: &o::Class<'a>) {
            self.depth += 1;
            oxc_ast_visit::walk::walk_class(self, it);
            self.depth -= 1;
        }
    }
    let mut u = Uses {
        name,
        refs: 0,
        ok: 0,
        loops: 0,
        bad: false,
        depth: 0,
    };
    oxc_ast_visit::walk::walk_function_body(&mut u, body);
    !u.bad && u.loops > 0 && u.refs == u.ok
}

/// For each class declared inside a function (or a block), by its start
/// offset: the names it uses that are variables of an enclosing function or
/// block (not of the module), which it captures (`ClassDecl::captures`).
/// Scopes are approximated by function: a name declared anywhere in an
/// enclosing function counts (the checker binds only those visible at the
/// class declaration).
fn local_class_captures(program: &o::Program<'_>) -> std::collections::HashMap<u32, Vec<String>> {
    use std::collections::{HashMap, HashSet};

    use oxc_ast_visit::Visit;
    struct Scopes {
        /// Names declared in each enclosing function; the first entry holds
        /// those declared in blocks at the top level.
        stack: Vec<HashSet<String>>,
        /// Nesting depth of blocks at the top level.
        top_blocks: usize,
        out: HashMap<u32, Vec<String>>,
    }
    impl Scopes {
        fn in_function(&mut self, f: impl FnOnce(&mut Self)) {
            self.stack.push(HashSet::new());
            let saved = std::mem::replace(&mut self.top_blocks, 1);
            f(self);
            self.top_blocks = saved;
            self.stack.pop();
        }
    }
    impl<'a> Visit<'a> for Scopes {
        fn visit_binding_identifier(&mut self, it: &o::BindingIdentifier<'a>) {
            if self.top_blocks > 0 {
                self.stack
                    .last_mut()
                    .expect("scope")
                    .insert(it.name.to_string());
            }
        }
        fn visit_block_statement(&mut self, it: &o::BlockStatement<'a>) {
            self.top_blocks += 1;
            oxc_ast_visit::walk::walk_block_statement(self, it);
            self.top_blocks -= 1;
        }
        fn visit_function(&mut self, it: &o::Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
            if let Some(id) = &it.id {
                self.visit_binding_identifier(id);
            }
            self.in_function(|this| {
                this.visit_formal_parameters(&it.params);
                if let Some(body) = &it.body {
                    this.visit_function_body(body);
                }
            });
            let _ = flags;
        }
        fn visit_arrow_function_expression(&mut self, it: &o::ArrowFunctionExpression<'a>) {
            self.in_function(|this| {
                this.visit_formal_parameters(&it.params);
                this.visit_arrow_function_body(&it.body);
            });
        }
        fn visit_class(&mut self, it: &o::Class<'a>) {
            if let Some(id) = &it.id {
                self.visit_binding_identifier(id);
            }
            if self.top_blocks > 0 {
                let (uses, _) = free_names(it);
                let captures = uses
                    .into_iter()
                    .filter(|n| self.stack.iter().any(|s| s.contains(n)))
                    .collect();
                self.out.insert(it.span.start, captures);
            }
            // Its members are functions of their own.
            self.in_function(|this| {
                this.top_blocks = 0;
                oxc_ast_visit::walk::walk_class(this, it);
            });
        }
    }
    let mut s = Scopes {
        stack: vec![HashSet::new()],
        top_blocks: 0,
        out: HashMap::new(),
    };
    s.visit_program(program);
    s.out
}

/// The names a class refers to (and assigns to) and does not declare inside
/// itself.
fn free_names(c: &o::Class<'_>) -> (Vec<String>, Vec<String>) {
    use oxc_ast_visit::Visit;
    #[derive(Default)]
    struct Names {
        refs: Vec<String>,
        assigns: Vec<String>,
        bound: std::collections::HashSet<String>,
    }
    impl<'a> Visit<'a> for Names {
        fn visit_identifier_reference(&mut self, it: &o::IdentifierReference<'a>) {
            self.refs.push(it.name.to_string());
        }
        fn visit_simple_assignment_target(&mut self, it: &o::SimpleAssignmentTarget<'a>) {
            if let o::SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = it {
                self.assigns.push(id.name.to_string());
            }
            oxc_ast_visit::walk::walk_simple_assignment_target(self, it);
        }
        fn visit_binding_identifier(&mut self, it: &o::BindingIdentifier<'a>) {
            self.bound.insert(it.name.to_string());
        }
    }
    let mut n = Names::default();
    n.visit_class(c);
    let mut uses: Vec<String> = n
        .refs
        .into_iter()
        .filter(|r| !n.bound.contains(r))
        .collect();
    uses.sort();
    uses.dedup();
    let mut assigns: Vec<String> = n
        .assigns
        .into_iter()
        .filter(|r| !n.bound.contains(r))
        .collect();
    assigns.sort();
    assigns.dedup();
    (uses, assigns)
}

/// The members of a class body, collected by `Lowerer::class_named`.
#[derive(Default)]
struct ClassMembers {
    fields: Vec<FieldDecl>,
    methods: Vec<MethodDecl>,
    /// Method overload signatures waiting for their implementation: name,
    /// whether static, and the signature.
    method_overloads: Vec<(String, bool, OverloadSig)>,
    /// Constructor overload signatures waiting for the implementation.
    ctor_overloads: Vec<OverloadSig>,
    ctor: Option<CtorDecl>,
    /// `static { ... }` blocks with the number of fields declared before each.
    static_blocks: Vec<(usize, Block)>,
}

/// The members of interface item `k` and of its bases declared in `items`
/// (non-generic references only), the interface's own first.
fn collect_iface_sigs(
    items: &[Item],
    ifaces: &HashMap<String, usize>,
    k: usize,
    seen: &mut HashSet<usize>,
    out: &mut Vec<MemberSig>,
) {
    if !seen.insert(k) {
        return;
    }
    let Item::Interface(i) = &items[k] else {
        return;
    };
    out.extend(i.members.iter().cloned());
    let prefix = i.name.name.rsplit_once('.').map(|(p, _)| p);
    for (base, args) in &i.extends {
        if !args.is_empty() {
            continue;
        }
        let qualified = prefix.map(|p| format!("{p}.{}", base.name));
        let found = qualified
            .and_then(|q| ifaces.get(&q))
            .or_else(|| ifaces.get(&base.name));
        if let Some(&b) = found {
            collect_iface_sigs(items, ifaces, b, seen, out);
        }
    }
}
