//! The edits of a source that make what only ts-lite has JavaScript.

use std::collections::{BTreeSet, HashSet};

use oxc_allocator::Allocator;
use oxc_ast::ast::{self, Expression, Statement};
use oxc_ast_visit::{walk, Visit};
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan, Span};
use oxc_syntax::{
    operator::{BinaryOperator, UnaryOperator},
    symbol::SymbolId,
};

use crate::{
    edits::Edits,
    names::{literal, quoted, text_of},
    source_type, Error, Options, Program,
};

pub(crate) fn rewrite(
    program: &Program,
    path: &str,
    text: &str,
    options: &Options<'_>,
) -> Result<Edits, Vec<Error>> {
    // Mapped expressions are made to parse, with every place as it was.
    let (parsable, mapped) = tsl_syntax::mapped_rewrites(path, text);
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, &parsable, source_type(path)).parse();
    if !parsed.diagnostics.is_empty() {
        return Err(crate::errors(parsed.diagnostics.into_vec()));
    }
    let ast = parsed.program;
    let scoping = SemanticBuilder::new().build(&ast).semantic.into_scoping();
    let mut r = Rewriter {
        program,
        path,
        text: &parsable,
        options,
        scoping: &scoping,
        mapped,
        edits: Edits::default(),
        errors: Vec::new(),
        used: BTreeSet::new(),
        accessors: HashSet::new(),
    };
    r.visit_program(&ast);
    let Rewriter {
        mut edits,
        errors,
        used,
        ..
    } = r;
    if !errors.is_empty() {
        return Err(errors);
    }
    if !used.is_empty() {
        // (At the end, so that no line moves: imports come first anyway.)
        let names: Vec<String> = used.iter().map(|n| format!("{n} as ${n}$")).collect();
        edits.insert(
            text.len() as u32,
            format!(
                "\nimport {{ {} }} from {};\n",
                names.join(", "),
                quoted(options.runtime)
            ),
        );
    }
    edits.sort();
    Ok(edits)
}

struct Rewriter<'p> {
    program: &'p Program,
    path: &'p str,
    text: &'p str,
    options: &'p Options<'p>,
    scoping: &'p Scoping,
    /// Where the `keyof`s of mapped expressions are.
    mapped: Vec<u32>,
    edits: Edits,
    errors: Vec<Error>,
    /// The runtime's functions called (as `$name$`).
    used: BTreeSet<&'static str>,
    /// The hidden fields made for `accessor` fields.
    accessors: HashSet<String>,
}

impl Rewriter<'_> {
    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.errors.push(Error {
            message: message.into(),
            start: span.start,
            end: span.end,
        });
    }

    /// The runtime's function `name`, as the output calls it.
    fn call(&mut self, name: &'static str) -> String {
        self.used.insert(name);
        format!("${name}$")
    }

    /// `source`, the module imported: `reflect` is the runtime's.
    fn module(&mut self, source: &ast::StringLiteral<'_>) {
        let name = text_of(source);
        let new = match name.as_str() {
            "reflect" => Some(self.options.runtime.to_owned()),
            name => self.options.specifier.and_then(|f| f(name)),
        };
        if let Some(new) = new {
            self.edits
                .replace(source.span.start, source.span.end, quoted(&new));
        }
    }

    /// The symbol identifier `id` refers to.
    fn symbol(&self, id: &ast::IdentifierReference<'_>) -> Option<SymbolId> {
        self.scoping
            .get_reference(id.reference_id.get()?)
            .symbol_id()
    }

    /// Whether `e` is the global `name`.
    fn is_global(&self, e: &Expression<'_>, name: &str) -> bool {
        matches!(e, Expression::Identifier(id)
            if id.name == name && self.symbol(id).is_none())
    }

    /// Whether `id` is a name of the module's top level.
    fn is_top_level(&self, id: &ast::IdentifierReference<'_>) -> bool {
        self.symbol(id)
            .is_some_and(|s| self.scoping.symbol_scope_id(s) == self.scoping.root_scope_id())
    }

    /// `{ [P in keyof o as N]: e }`, `p` its only property.
    fn mapped_expression(
        &mut self,
        object: &ast::ObjectExpression<'_>,
        p: &ast::ObjectProperty<'_>,
    ) -> bool {
        if self.mapped.is_empty() {
            return false;
        }
        let Some(key) = p.key.as_expression() else {
            return false;
        };
        let (key, name) = match key {
            Expression::TSAsExpression(a) => (&a.expression, Some(&a.type_annotation)),
            key => (key, None),
        };
        let Expression::BinaryExpression(b) = key else {
            return false;
        };
        let (Expression::Identifier(param), Expression::UnaryExpression(of)) = (&b.left, &b.right)
        else {
            return false;
        };
        if b.operator != BinaryOperator::In
            || of.operator != UnaryOperator::Void
            || !self.mapped.contains(&of.span.start)
        {
            return false;
        }
        let awaits = {
            let mut find = FindAwait(false);
            find.visit_expression(&p.value);
            find.0
        };
        let name = match name {
            None => String::new(),
            Some(ty) => match self.key_type(ty, &param.name) {
                Some(js) => format!(", ({}) => {js}", param.name),
                None => {
                    self.error(
                        ty.span(),
                        "this `as` type of a mapped expression has no JavaScript form",
                    );
                    return true;
                }
            },
        };
        let (open, close) = if awaits {
            let f = self.call("mappedAsync");
            (format!("(await {f}("), "))")
        } else {
            (format!("{}(", self.call("mapped")), ")")
        };
        let argument = of.argument.span();
        self.edits.replace(object.span.start, argument.start, open);
        let value = p.value.span();
        self.edits.replace(
            argument.end,
            value.start,
            format!(
                ", {}({}) => (",
                if awaits { "async " } else { "" },
                param.name
            ),
        );
        self.edits
            .replace(value.end, object.span.end, format!("){name}{close}"));
        self.visit_expression(&of.argument);
        self.visit_expression(&p.value);
        true
    }

    /// The JavaScript of the string type `ty` of a mapped expression's `as`,
    /// `param` being the key; `None` if there is none.
    fn key_type(&mut self, ty: &ast::TSType<'_>, param: &str) -> Option<String> {
        use ast::TSType as T;
        Some(match ty {
            T::TSParenthesizedType(p) => return self.key_type(&p.type_annotation, param),
            // (`K & string`.)
            T::TSIntersectionType(i) => {
                let mut all = i.types.iter();
                all.find_map(|t| self.key_type(t, param))?
            }
            T::TSLiteralType(l) => match &l.literal {
                ast::TSLiteral::StringLiteral(s) => literal(s),
                ast::TSLiteral::TemplateLiteral(t) => {
                    let mut out = String::from("`");
                    for (i, q) in t.quasis.iter().enumerate() {
                        out.push_str(&q.value.raw);
                        if t.expressions.get(i).is_some() {
                            return None;
                        }
                    }
                    out.push('`');
                    out
                }
                _ => return None,
            },
            T::TSTemplateLiteralType(t) => {
                let mut out = String::from("`");
                for (i, q) in t.quasis.iter().enumerate() {
                    out.push_str(&q.value.raw);
                    if let Some(ty) = t.types.get(i) {
                        out.push_str(&format!("${{{}}}", self.key_type(ty, param)?));
                    }
                }
                out.push('`');
                out
            }
            T::TSTypeReference(r) => {
                let ast::TSTypeName::IdentifierReference(id) = &r.type_name else {
                    return None;
                };
                let args = r.type_arguments.as_ref().map_or(&[][..], |a| &a.params);
                match (id.name.as_str(), args) {
                    (name, []) if name == param => param.to_owned(),
                    ("Uppercase", [t]) => format!("{}.toUpperCase()", self.key_type(t, param)?),
                    ("Lowercase", [t]) => format!("{}.toLowerCase()", self.key_type(t, param)?),
                    ("Capitalize", [t]) => {
                        format!("{}({})", self.call("capital"), self.key_type(t, param)?)
                    }
                    ("Uncapitalize", [t]) => {
                        format!("{}({})", self.call("uncapital"), self.key_type(t, param)?)
                    }
                    (name @ ("Exclude" | "Extract"), [t, names]) => {
                        let f = self.call(if name == "Exclude" { "without" } else { "only" });
                        let names = literals(names)?;
                        format!("{f}({}, [{}])", self.key_type(t, param)?, names.join(", "))
                    }
                    _ => return None,
                }
            }
            _ => return None,
        })
    }

    /// `accessor x = v`: a hidden field with a getter and a setter.
    fn accessor(&mut self, a: &ast::AccessorProperty<'_>) {
        use ast::PropertyKey as K;
        let (get, base) = match &a.key {
            K::StaticIdentifier(id) => (id.name.to_string(), id.name.to_string()),
            K::PrivateIdentifier(id) => (format!("#{}", id.name), id.name.to_string()),
            _ => {
                self.error(
                    a.key.span(),
                    "an `accessor` field needs a name to be emitted as JavaScript",
                );
                return;
            }
        };
        let mut hidden = format!("#{base}_accessor");
        while self.text.contains(&hidden) || !self.accessors.insert(hidden.clone()) {
            hidden.push('_');
        }
        let still = if a.r#static { "static " } else { "" };
        // Up to the value: `static accessor x: T = ` and what is before it.
        let end = a.value.as_ref().map_or(a.span.end, |v| v.span().start);
        let assign = if a.value.is_some() { " = " } else { ";" };
        self.edits
            .replace(a.span.start, end, format!("{still}{hidden}{assign}"));
        let rest = format!(
            "{still}get {get}() {{ return this.{hidden}; }} {still}set {get}(v) {{ this.{hidden} = v; }}"
        );
        match &a.value {
            Some(v) => {
                self.edits
                    .replace(v.span().end, a.span.end, format!("; {rest}"));
                self.visit_expression(v);
            }
            None => self.edits.insert(a.span.end, format!(" {rest}")),
        }
    }

    /// The exports of namespace body `block` that are not constants: a
    /// variable of the block, which the namespace's object reads and writes.
    fn namespace_exports(&mut self, name: &str, block: &ast::TSModuleBlock<'_>) {
        for s in &block.body {
            let Statement::ExportDeclaration(d) = s else {
                continue;
            };
            let ast::Declaration::VariableDeclaration(v) = &d.declaration else {
                continue;
            };
            let simple = v
                .declarations
                .iter()
                .all(|d| matches!(d.id, ast::BindingPattern::BindingIdentifier(_)));
            if v.declare || (v.kind == ast::VariableDeclarationKind::Const && simple) {
                continue;
            }
            self.edits.replace(d.span.start, v.span.start, "");
            let mut out = String::new();
            for id in v
                .declarations
                .iter()
                .flat_map(|d| d.id.get_binding_identifiers())
            {
                let n = &id.name;
                let set = if v.kind == ast::VariableDeclarationKind::Const {
                    String::new()
                } else {
                    format!(" set: ($v) => {{ {n} = $v; }},")
                };
                out.push_str(&format!(
                    " Object.defineProperty({name}, {}, {{ get: () => {n},{set} enumerable: true }});",
                    quoted(n)
                ));
            }
            self.edits.insert(d.span.end, out);
        }
    }
}

/// The string literals of the union type `ty`, as JavaScript.
fn literals(ty: &ast::TSType<'_>) -> Option<Vec<String>> {
    match ty {
        ast::TSType::TSLiteralType(l) => match &l.literal {
            ast::TSLiteral::StringLiteral(s) => Some(vec![literal(s)]),
            _ => None,
        },
        ast::TSType::TSUnionType(u) => {
            let all: Option<Vec<_>> = u.types.iter().map(literals).collect();
            Some(all?.concat())
        }
        ast::TSType::TSParenthesizedType(p) => literals(&p.type_annotation),
        _ => None,
    }
}

/// Whether an expression awaits (outside the functions in it).
struct FindAwait(bool);

impl<'a> Visit<'a> for FindAwait {
    fn visit_await_expression(&mut self, _: &ast::AwaitExpression<'a>) {
        self.0 = true;
    }
    fn visit_function(&mut self, _: &ast::Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _: &ast::ArrowFunctionExpression<'a>) {}
}

impl<'a> Visit<'a> for Rewriter<'_> {
    fn visit_object_expression(&mut self, it: &ast::ObjectExpression<'a>) {
        if let [ast::ObjectPropertyKind::ObjectProperty(p)] = &it.properties[..] {
            if self.mapped_expression(it, p) {
                return;
            }
        }
        walk::walk_object_expression(self, it);
    }

    fn visit_import_expression(&mut self, it: &ast::ImportExpression<'a>) {
        if let Expression::StringLiteral(s) = &it.source {
            self.module(s);
        }
        walk::walk_import_expression(self, it);
    }

    fn visit_new_expression(&mut self, it: &ast::NewExpression<'a>) {
        if it.arguments.is_empty() && self.is_global(&it.callee, "Promise") {
            let f = self.call("promise");
            self.edits
                .replace(it.span.start, it.span.end, format!("{f}()"));
            return;
        }
        walk::walk_new_expression(self, it);
    }

    fn visit_static_member_expression(&mut self, it: &ast::StaticMemberExpression<'a>) {
        if let Expression::Identifier(id) = &it.object {
            if self.is_top_level(id) {
                let value = self
                    .program
                    .enum_member(self.path, &id.name, &it.property.name);
                if let Some(value) = value {
                    self.edits.replace(it.span.start, it.span.end, value);
                    return;
                }
            }
        }
        walk::walk_static_member_expression(self, it);
    }

    fn visit_accessor_property(&mut self, it: &ast::AccessorProperty<'a>) {
        if it.r#type == ast::AccessorPropertyType::AccessorProperty {
            self.accessor(it);
        }
    }

    fn visit_ts_namespace_declaration(&mut self, it: &ast::TSNamespaceDeclaration<'a>) {
        if it.declare {
            return;
        }
        if let ast::TSNamespaceDeclarationBody::TSModuleBlock(b) = &it.body {
            self.namespace_exports(&it.id.name, b);
        }
        walk::walk_ts_namespace_declaration(self, it);
    }

    fn visit_import_declaration(&mut self, it: &ast::ImportDeclaration<'a>) {
        self.module(&it.source);
        if it.import_kind.is_type() {
            return;
        }
        for s in it.specifiers.iter().flatten() {
            use ast::ImportDeclarationSpecifier as S;
            let (local, span) = match s {
                S::ImportSpecifier(s) if !s.import_kind.is_type() => (&s.local.name, s.span),
                S::ImportDefaultSpecifier(s) => (&s.local.name, s.span),
                _ => continue,
            };
            let Some((from, Some(name))) = self.program.target(self.path, local) else {
                continue;
            };
            if self.program.is_value(from, name) {
                continue;
            }
            // A type (an unused import goes away by itself, but a value of
            // the same name may be meant to be the host's).
            match s {
                S::ImportSpecifier(_) => self.edits.insert(span.start, "type "),
                _ if it.specifiers.as_ref().is_some_and(|s| s.len() == 1) => {
                    self.edits.insert(span.start, "type ");
                }
                _ => {}
            }
        }
    }

    fn visit_export_named_declaration(&mut self, it: &ast::ExportNamedDeclaration<'a>) {
        if it.export_kind.is_type() {
            return;
        }
        for s in &it.specifiers {
            if !s.export_kind.is_type() && !self.program.is_local_value(self.path, &s.local.name())
            {
                self.edits.insert(s.span.start, "type ");
            }
        }
    }

    fn visit_export_from_declaration(&mut self, it: &ast::ExportFromDeclaration<'a>) {
        if it.export_kind.is_type() {
            return;
        }
        self.module(&it.source);
        for s in &it.specifiers {
            if !s.export_kind.is_type()
                && !self
                    .program
                    .is_reexport_value(self.path, &s.exported.name())
            {
                self.edits.insert(s.span.start, "type ");
            }
        }
    }

    fn visit_export_all_declaration(&mut self, it: &ast::ExportAllDeclaration<'a>) {
        self.module(&it.source);
        if it.exported.is_none()
            && !it.export_kind.is_type()
            && self
                .program
                .star_is_declarations(self.path, &text_of(&it.source))
        {
            // (`export` is six characters.)
            self.edits.insert(it.span.start + 6, " type");
        }
    }

    fn visit_export_default_declaration(&mut self, it: &ast::ExportDefaultDeclaration<'a>) {
        if let ast::ExportDefaultDeclarationKind::Identifier(id) = &it.declaration {
            if !self.program.is_local_value(self.path, &id.name) {
                self.edits.replace(it.span.start, it.span.end, "export {};");
                return;
            }
        }
        walk::walk_export_default_declaration(self, it);
    }

    // Types have nothing to rewrite.
    fn visit_ts_type(&mut self, _: &ast::TSType<'a>) {}
}
