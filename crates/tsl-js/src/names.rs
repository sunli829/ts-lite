//! What the names modules export are: values, or types alone, which the
//! output has no trace of.

use std::collections::{HashMap, HashSet};

use oxc_allocator::Allocator;
use oxc_ast::ast::{self, Declaration, Statement};
use oxc_parser::Parser;

/// The modules of a program, by path.
#[derive(Debug, Default)]
pub struct Program {
    modules: HashMap<String, Module>,
}

#[derive(Debug, Default)]
struct Module {
    /// A declaration file: its values are the host's.
    declarations: bool,
    /// Names declared or imported at the top level that are values, and
    /// those that are types.
    values: HashSet<String>,
    types: HashSet<String>,
    /// Exported names and what they are called inside.
    exports: HashMap<String, String>,
    /// Imported names and re-exported ones (`export { a } from`): the
    /// module and the name there (`None`: the module as a whole).
    imports: HashMap<String, (String, Option<String>)>,
    reexports: HashMap<String, (String, Option<String>)>,
    /// `export * from`: the specifier and the module.
    stars: Vec<(String, String)>,
    /// The values of the members of ambient enums.
    enums: HashMap<String, HashMap<String, String>>,
}

impl Program {
    /// Reads the names of `modules` (path, source); `resolve` gives the
    /// path of the module that specifier `.1` in module `.0` names, if it
    /// is one of them.
    pub fn new<'a>(
        modules: impl IntoIterator<Item = (&'a str, &'a str)>,
        resolve: &dyn Fn(&str, &str) -> Option<String>,
    ) -> Self {
        Self::with_hosts(modules, &|_| false, resolve)
    }

    /// [`Program::new`] of which the modules `host` tells by path are there
    /// when the output runs, with all they declare: the embedder's.
    pub fn with_hosts<'a>(
        modules: impl IntoIterator<Item = (&'a str, &'a str)>,
        host: &dyn Fn(&str) -> bool,
        resolve: &dyn Fn(&str, &str) -> Option<String>,
    ) -> Self {
        let mut out = Self::default();
        for (path, text) in modules {
            let names = if path.ends_with(".json") {
                Module::default()
            } else {
                read(path, text, host(path), &|spec| resolve(path, spec))
            };
            out.modules.insert(path.to_owned(), names);
        }
        out
    }

    /// Whether `export * from "spec"` in module `path` is of a declaration
    /// file.
    pub(crate) fn star_is_declarations(&self, path: &str, spec: &str) -> bool {
        let stars = self.modules.get(path).map(|m| &m.stars);
        stars
            .into_iter()
            .flatten()
            .any(|(s, from)| s == spec && self.modules.get(from).is_some_and(|m| m.declarations))
    }

    /// Whether what module `path` exports as `name` from another (`export {
    /// name } from`) is a value.
    pub(crate) fn is_reexport_value(&self, path: &str, name: &str) -> bool {
        match self.modules.get(path).and_then(|m| m.reexports.get(name)) {
            Some((from, Some(name))) => self.is_value(from, name),
            _ => true,
        }
    }

    /// The module `spec` names in module `path`, through its imports.
    pub(crate) fn target(&self, path: &str, local: &str) -> Option<(&str, Option<&str>)> {
        let (m, n) = self.modules.get(path)?.imports.get(local)?;
        Some((m, n.as_deref()))
    }

    /// Whether what module `path` exports as `name` is there when the
    /// output runs: not a type, nor a declaration of the host's. (Unknown
    /// names are.)
    pub(crate) fn is_value(&self, path: &str, name: &str) -> bool {
        self.export(path, name, &mut HashSet::new()).unwrap_or(true)
    }

    /// Whether `local`, a top-level name of module `path`, is a value.
    pub(crate) fn is_local_value(&self, path: &str, local: &str) -> bool {
        self.local(path, local, &mut HashSet::new()).unwrap_or(true)
    }

    fn local(&self, path: &str, local: &str, seen: &mut HashSet<(String, String)>) -> Option<bool> {
        let m = self.modules.get(path)?;
        if m.values.contains(local) {
            return Some(!m.declarations);
        }
        if m.types.contains(local) {
            return Some(false);
        }
        let (from, name) = m.imports.get(local)?;
        match name {
            Some(name) => self.export(from, name, seen),
            None => Some(true),
        }
    }

    fn export(&self, path: &str, name: &str, seen: &mut HashSet<(String, String)>) -> Option<bool> {
        if !seen.insert((path.to_owned(), name.to_owned())) {
            return None;
        }
        let m = self.modules.get(path)?;
        if let Some(local) = m.exports.get(name) {
            return self.local(path, local, seen);
        }
        match m.reexports.get(name) {
            Some((from, Some(name))) => return self.export(from, name, seen),
            Some((_, None)) => return Some(true),
            None => {}
        }
        // (A type through one `export *` and a value through another: the
        // value.)
        let found: Vec<bool> = m
            .stars
            .iter()
            .filter_map(|(_, from)| self.export(from, name, seen))
            .collect();
        (!found.is_empty()).then(|| found.contains(&true))
    }

    /// The value (JavaScript) of member `member` of the ambient enum the
    /// top-level name `local` of module `path` is, if it is one.
    pub(crate) fn enum_member(&self, path: &str, local: &str, member: &str) -> Option<&str> {
        let mut at = (path, local);
        for _ in 0..32 {
            let m = self.modules.get(at.0)?;
            if let Some(members) = m.enums.get(at.1) {
                return members.get(member).map(String::as_str);
            }
            let (from, name) = m.imports.get(at.1).or_else(|| m.reexports.get(at.1))?;
            let name = name.as_deref()?;
            let there = self.modules.get(from)?;
            at = (from, there.exports.get(name).map_or(name, String::as_str));
        }
        None
    }
}

/// The names of module `path`; with `host`, all it declares is there.
fn read(path: &str, text: &str, host: bool, resolve: &dyn Fn(&str) -> Option<String>) -> Module {
    let mut m = Module {
        // (What a host's module declares is a value, `declare` or not.)
        declarations: host || path.ends_with(".d.ts"),
        ..Module::default()
    };
    let allocator = Allocator::default();
    // (Its errors are reported when it is emitted.)
    let program = Parser::new(&allocator, text, crate::source_type(path))
        .parse()
        .program;
    for s in &program.body {
        match s {
            Statement::ImportDeclaration(d) => {
                let Some(from) = resolve(&text_of(&d.source)) else {
                    continue;
                };
                for s in d.specifiers.iter().flatten() {
                    use ast::ImportDeclarationSpecifier as S;
                    let (local, name, ty) = match s {
                        S::ImportSpecifier(s) => (
                            &s.local.name,
                            Some(s.imported.name().to_string()),
                            s.import_kind.is_type(),
                        ),
                        S::ImportDefaultSpecifier(s) => {
                            (&s.local.name, Some("default".to_owned()), false)
                        }
                        S::ImportNamespaceSpecifier(s) => (&s.local.name, None, false),
                    };
                    if ty || d.import_kind.is_type() {
                        m.types.insert(local.to_string());
                    } else {
                        m.imports.insert(local.to_string(), (from.clone(), name));
                    }
                }
            }
            Statement::ExportNamedDeclaration(d) => {
                for s in &d.specifiers {
                    let local = s.local.name().to_string();
                    let exported = s.exported.name().to_string();
                    if d.export_kind.is_type() || s.export_kind.is_type() {
                        export_type(&mut m, &local, exported);
                    } else {
                        m.exports.insert(exported, local);
                    }
                }
            }
            Statement::ExportFromDeclaration(d) => {
                let from = resolve(&text_of(&d.source));
                for s in &d.specifiers {
                    let local = s.local.name().to_string();
                    let exported = s.exported.name().to_string();
                    if d.export_kind.is_type() || s.export_kind.is_type() {
                        export_type(&mut m, &local, exported);
                    } else if let Some(from) = &from {
                        m.reexports.insert(exported, (from.clone(), Some(local)));
                    }
                }
            }
            Statement::ExportDeclaration(d) => {
                for name in declare(&mut m, &d.declaration) {
                    m.exports.insert(name.clone(), name);
                }
            }
            Statement::ExportAllDeclaration(d) => {
                let Some(from) = resolve(&text_of(&d.source)) else {
                    continue;
                };
                match &d.exported {
                    Some(name) => {
                        m.reexports.insert(name.name().to_string(), (from, None));
                    }
                    None if !d.export_kind.is_type() => {
                        m.stars.push((text_of(&d.source), from));
                    }
                    None => {}
                }
            }
            Statement::ExportDefaultDeclaration(d) => {
                use ast::ExportDefaultDeclarationKind as K;
                let local = match &d.declaration {
                    K::Identifier(id) => id.name.to_string(),
                    K::TSInterfaceDeclaration(_) => {
                        m.types.insert("type default".to_owned());
                        "type default".to_owned()
                    }
                    _ => {
                        m.values.insert("value default".to_owned());
                        "value default".to_owned()
                    }
                };
                m.exports.insert("default".to_owned(), local);
            }
            s => {
                if let Some(decl) = s.as_declaration() {
                    declare(&mut m, decl);
                }
            }
        }
    }
    m.declarations &= !host;
    m
}

/// `export type { local as exported }`.
fn export_type(m: &mut Module, local: &str, exported: String) {
    let name = format!("type {local}");
    m.types.insert(name.clone());
    m.exports.insert(exported, name);
}

/// The value of string literal `s`.
pub(crate) fn text_of(s: &ast::StringLiteral<'_>) -> String {
    s.value.display().to_string()
}

/// String literal `s` as written.
pub(crate) fn literal(s: &ast::StringLiteral<'_>) -> String {
    match &s.raw {
        Some(raw) => raw.to_string(),
        None => quoted(&text_of(s)),
    }
}

/// Adds the names `decl` declares to `m`; returns them.
fn declare(m: &mut Module, decl: &Declaration<'_>) -> Vec<String> {
    use Declaration as D;
    let host = decl.declare();
    let value = |names: Vec<String>, m: &mut Module| {
        let set = if host && !m.declarations {
            &mut m.types
        } else {
            &mut m.values
        };
        set.extend(names.iter().cloned());
        names
    };
    let id = |id: &ast::BindingIdentifier<'_>| id.name.to_string();
    match decl {
        D::VariableDeclaration(d) => {
            let names = d
                .declarations
                .iter()
                .flat_map(|d| d.id.get_binding_identifiers())
                .map(id)
                .collect();
            value(names, m)
        }
        D::FunctionDeclaration(f) => value(f.id.iter().map(id).collect(), m),
        D::ClassDeclaration(c) => value(c.id.iter().map(id).collect(), m),
        D::TSEnumDeclaration(e) => {
            if host || m.declarations {
                m.enums.insert(e.id.name.to_string(), enum_values(e));
            }
            value(vec![id(&e.id)], m)
        }
        D::TSNamespaceDeclaration(n) if instantiated(n) => value(vec![id(&n.id)], m),
        D::TSNamespaceDeclaration(n) => {
            m.types.insert(id(&n.id));
            vec![id(&n.id)]
        }
        D::TSInterfaceDeclaration(d) => {
            m.types.insert(id(&d.id));
            vec![id(&d.id)]
        }
        D::TSTypeAliasDeclaration(d) => {
            m.types.insert(id(&d.id));
            vec![id(&d.id)]
        }
        D::TSImportEqualsDeclaration(d) => value(vec![id(&d.id)], m),
        _ => Vec::new(),
    }
}

/// Whether namespace `n` holds values (else the output has none of it).
fn instantiated(n: &ast::TSNamespaceDeclaration<'_>) -> bool {
    use ast::TSNamespaceDeclarationBody as B;
    match &n.body {
        B::TSModuleBlock(b) => b.body.iter().any(|s| {
            let decl = match s {
                Statement::ExportDeclaration(d) => Some(&d.declaration),
                s => s.as_declaration(),
            };
            match decl {
                Some(
                    Declaration::TSInterfaceDeclaration(_) | Declaration::TSTypeAliasDeclaration(_),
                ) => false,
                Some(Declaration::TSNamespaceDeclaration(n)) => instantiated(n),
                _ => true,
            }
        }),
        B::TSNamespaceDeclaration(n) => instantiated(n),
    }
}

fn member_name(m: &ast::TSEnumMember<'_>) -> String {
    m.id.static_name().display().to_string()
}

/// The members of enum `e` whose values its declaration says.
fn enum_values(e: &ast::TSEnumDeclaration<'_>) -> HashMap<String, String> {
    fn number(e: &ast::Expression<'_>) -> Option<f64> {
        match e {
            ast::Expression::NumericLiteral(n) => Some(n.value),
            ast::Expression::UnaryExpression(u)
                if u.operator == oxc_syntax::operator::UnaryOperator::UnaryNegation =>
            {
                number(&u.argument).map(|n| -n)
            }
            _ => None,
        }
    }
    let mut out = HashMap::new();
    let mut next = Some(0.0);
    for member in &e.body.members {
        let value = match &member.initializer {
            None => next,
            Some(ast::Expression::StringLiteral(s)) => {
                out.insert(member_name(member), literal(s));
                next = None;
                continue;
            }
            Some(e) => number(e),
        };
        if let Some(n) = value {
            let text = if n < 0.0 {
                format!("({n})")
            } else {
                n.to_string()
            };
            out.insert(member_name(member), text);
        }
        next = value.map(|n| n + 1.0);
    }
    out
}

/// `s` as a JavaScript string literal.
pub(crate) fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if c < ' ' || matches!(c, '\u{2028}' | '\u{2029}') => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
