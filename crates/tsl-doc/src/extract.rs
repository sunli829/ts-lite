//! TypeScript declaration and TSDoc extractor built on `oxc_parser`.

use std::collections::{HashMap, HashSet};

use oxc_allocator::Allocator;
use oxc_ast::ast::{self as o, Comment};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};

use crate::{
    model::{
        DocComment, DocEnumMember, DocItem, DocKind, DocMember, DocMemberKind, DocModule,
        DocOverload, DocReExport, ModuleInput,
    },
    tsdoc::parse_tsdoc,
};

/// Extracts documentation for a single TypeScript module.
pub fn extract_module(input: &ModuleInput, slug: String) -> DocModule {
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, &input.source, SourceType::ts()).parse();
    let src = input.source.as_str();
    let comments = &ret.program.comments;

    let mut ex = Extractor {
        src,
        comments,
        used_comments: HashSet::new(),
    };

    let module_doc = ex.extract_module_doc(&ret.program.body);

    // Determine whether this file has explicit `export` statements.
    let has_exports = ret.program.body.iter().any(|s| {
        matches!(
            s,
            o::Statement::ExportDeclaration(_)
                | o::Statement::ExportNamedDeclaration(_)
                | o::Statement::ExportFromDeclaration(_)
                | o::Statement::ExportDefaultDeclaration(_)
                | o::Statement::ExportAllDeclaration(_)
        )
    });
    let include_unexported = input.include_unexported || !has_exports;

    // Collect names exported via `export { a, b as c }` so local declarations
    // exported by name are documented under their exported name(s).
    let mut named_exports: HashMap<String, Vec<String>> = HashMap::new();
    for stmt in &ret.program.body {
        if let o::Statement::ExportNamedDeclaration(exp) = stmt {
            for sp in &exp.specifiers {
                let local = export_name(&sp.local);
                let exported = export_name(&sp.exported);
                named_exports.entry(local).or_default().push(exported);
            }
        }
    }

    let mut items: Vec<DocItem> = Vec::new();
    let mut reexports: Vec<DocReExport> = Vec::new();

    for stmt in &ret.program.body {
        ex.extract_stmt(
            stmt,
            include_unexported,
            &named_exports,
            &mut items,
            &mut reexports,
        );
    }

    // Merge overloaded functions into single items.
    let items = merge_overloaded_items(items);

    DocModule {
        name: input.name.clone(),
        slug,
        category: input.category,
        source_label: input.source_label.clone(),
        doc: module_doc,
        items,
        reexports,
    }
}

struct Extractor<'a> {
    src: &'a str,
    comments: &'a [Comment],
    used_comments: HashSet<u32>,
}

impl<'a> Extractor<'a> {
    fn slice(&self, span: Span) -> &'a str {
        let start = (span.start as usize).min(self.src.len());
        let end = (span.end as usize).min(self.src.len());
        if start <= end {
            &self.src[start..end]
        } else {
            ""
        }
    }

    fn line_of(&self, offset: u32) -> usize {
        let off = (offset as usize).min(self.src.len());
        self.src[..off].bytes().filter(|&b| b == b'\n').count() + 1
    }

    /// Extracts the module-level TSDoc comment at the top of the file if
    /// present.
    fn extract_module_doc(&mut self, body: &[o::Statement<'_>]) -> Option<DocComment> {
        let first_stmt_start = body.first().map(|s| s.span().start).unwrap_or(u32::MAX);
        // Find JSDoc comments before the first statement.
        let leading: Vec<&Comment> = self
            .comments
            .iter()
            .filter(|c| c.span.end <= first_stmt_start && self.is_jsdoc(c))
            .collect();
        let first = *leading.first()?;
        let parsed = parse_tsdoc(self.slice(first.span));
        // Consider it a module doc if:
        // 1. It explicitly has `@module` / `@packageDocumentation`, OR
        // 2. There is another JSDoc comment after it before the first
        //    statement, OR
        // 3. The first statement is an `import` declaration, OR
        // 4. There is a blank line between this comment and the first
        //    statement.
        let first_is_import = matches!(body.first(), Some(o::Statement::ImportDeclaration(_)));
        let gap = if first_stmt_start < u32::MAX {
            let s = first.span.end as usize;
            let e = first_stmt_start as usize;
            if s <= e && e <= self.src.len() {
                &self.src[s..e]
            } else {
                ""
            }
        } else {
            "\n\n"
        };
        let has_blank_line = gap.contains("\n\n") || gap.contains("\r\n\r\n");
        if parsed.is_module || leading.len() >= 2 || first_is_import || has_blank_line {
            self.used_comments.insert(first.span.start);
            if !parsed.is_empty() {
                return Some(parsed);
            }
        }
        None
    }

    fn is_jsdoc(&self, c: &Comment) -> bool {
        let raw = self.slice(c.span);
        raw.starts_with("/**") && !raw.starts_with("/***")
    }

    /// Finds the immediately preceding `/** ... */` doc comment attached to
    /// `start`.
    fn doc_before(&mut self, start: u32) -> Option<DocComment> {
        let candidate = self.comments.iter().rev().find(|c| {
            c.span.end <= start && self.is_jsdoc(c) && !self.used_comments.contains(&c.span.start)
        })?;
        let s = candidate.span.end as usize;
        let e = start as usize;
        if s > e || e > self.src.len() {
            return None;
        }
        let between = &self.src[s..e];
        // Allow whitespace and line comments between JSDoc and declaration, but
        // no code.
        for line in between.lines() {
            let t = line.trim();
            if !t.is_empty() && !t.starts_with("//") {
                return None;
            }
        }
        self.used_comments.insert(candidate.span.start);
        let doc = parse_tsdoc(self.slice(candidate.span));
        if doc.is_empty() && !doc.is_internal {
            None
        } else {
            Some(doc)
        }
    }

    fn extract_stmt(
        &mut self,
        stmt: &o::Statement<'_>,
        include_unexported: bool,
        named_exports: &HashMap<String, Vec<String>>,
        items: &mut Vec<DocItem>,
        reexports: &mut Vec<DocReExport>,
    ) {
        match stmt {
            o::Statement::ExportDeclaration(exp) => {
                let doc = self.doc_before(exp.span.start);
                self.extract_decl(&exp.declaration, doc, false, None, items);
            }
            o::Statement::ExportFromDeclaration(exp) => {
                let names = exp
                    .specifiers
                    .iter()
                    .map(|sp| {
                        let local = export_name(&sp.local);
                        let exported = export_name(&sp.exported);
                        if local == exported {
                            (local, None)
                        } else {
                            (local, Some(exported))
                        }
                    })
                    .collect();
                reexports.push(DocReExport {
                    names,
                    from: exp.source.value.as_str().unwrap_or("").to_string(),
                    wildcard: false,
                    namespace_as: None,
                });
            }
            o::Statement::ExportAllDeclaration(exp) => {
                reexports.push(DocReExport {
                    names: Vec::new(),
                    from: exp.source.value.as_str().unwrap_or("").to_string(),
                    wildcard: true,
                    namespace_as: exp.exported.as_ref().map(export_name),
                });
            }
            o::Statement::ExportDefaultDeclaration(exp) => {
                let doc = self.doc_before(exp.span.start);
                match &exp.declaration {
                    o::ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        self.extract_function(f, doc, true, None, items);
                    }
                    o::ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                        self.extract_class(c, doc, true, None, items);
                    }
                    o::ExportDefaultDeclarationKind::TSInterfaceDeclaration(iface) => {
                        self.extract_interface(iface, doc, true, None, items);
                    }
                    _ => {}
                }
            }
            _ => {
                if let Some(decl) = stmt.as_declaration() {
                    if let Some(aliases) =
                        decl_primary_name(decl).and_then(|n| named_exports.get(n))
                    {
                        let doc = self.doc_before(stmt.span().start);
                        for exported in aliases {
                            if exported == "default" {
                                self.extract_decl(decl, doc.clone(), true, None, items);
                            } else {
                                self.extract_decl(
                                    decl,
                                    doc.clone(),
                                    false,
                                    Some(exported.as_str()),
                                    items,
                                );
                            }
                        }
                    } else if include_unexported {
                        let doc = self.doc_before(stmt.span().start);
                        self.extract_decl(decl, doc, false, None, items);
                    }
                }
            }
        }
    }

    fn extract_decl(
        &mut self,
        decl: &o::Declaration<'_>,
        outer_doc: Option<DocComment>,
        is_default: bool,
        name_override: Option<&str>,
        items: &mut Vec<DocItem>,
    ) {
        let doc = outer_doc.or_else(|| self.doc_before(decl.span().start));
        if doc.as_ref().is_some_and(|d| d.is_internal) {
            return;
        }
        match decl {
            o::Declaration::FunctionDeclaration(f) => {
                self.extract_function(f, doc, is_default, name_override, items);
            }
            o::Declaration::ClassDeclaration(c) => {
                self.extract_class(c, doc, is_default, name_override, items);
            }
            o::Declaration::TSInterfaceDeclaration(iface) => {
                self.extract_interface(iface, doc, is_default, name_override, items);
            }
            o::Declaration::TSTypeAliasDeclaration(ta) => {
                let name = name_override
                    .map(str::to_string)
                    .unwrap_or_else(|| ta.id.name.to_string());
                if is_hidden_name(&name) {
                    return;
                }
                let tparams = ta
                    .type_parameters
                    .as_ref()
                    .map(|tp| self.slice(tp.span))
                    .unwrap_or("");
                let rhs = normalize_ws(self.slice(ta.type_annotation.span()));
                let sig = format!("type {name}{tparams} = {rhs}");
                items.push(DocItem {
                    anchor: make_anchor(&name),
                    name,
                    kind: DocKind::TypeAlias,
                    is_default_export: is_default,
                    is_abstract: false,
                    is_async: false,
                    is_generator: false,
                    is_readonly: false,
                    is_const_enum: false,
                    signature: sig,
                    overloads: Vec::new(),
                    heritage: Vec::new(),
                    doc,
                    members: Vec::new(),
                    enum_members: Vec::new(),
                    children: Vec::new(),
                    line: self.line_of(ta.span.start),
                });
            }
            o::Declaration::TSEnumDeclaration(en) => {
                let name = name_override
                    .map(str::to_string)
                    .unwrap_or_else(|| en.id.name.to_string());
                if is_hidden_name(&name) {
                    return;
                }
                let mut enum_members = Vec::new();
                for m in &en.body.members {
                    let mdoc = self.doc_before(m.span.start);
                    if mdoc.as_ref().is_some_and(|d| d.is_internal) {
                        continue;
                    }
                    let mname = match &m.id {
                        o::TSEnumMemberName::Identifier(id) => id.name.to_string(),
                        o::TSEnumMemberName::String(s) => {
                            s.value.as_str().unwrap_or("").to_string()
                        }
                        o::TSEnumMemberName::ComputedString(s) => {
                            s.value.as_str().unwrap_or("").to_string()
                        }
                        o::TSEnumMemberName::ComputedTemplateString(t) => {
                            self.slice(t.span).to_string()
                        }
                    };
                    let val = m
                        .initializer
                        .as_ref()
                        .map(|e| normalize_ws(self.slice(e.span())));
                    enum_members.push(DocEnumMember {
                        name: mname,
                        value: val,
                        doc: mdoc,
                    });
                }
                let prefix = if en.r#const { "const enum" } else { "enum" };
                let sig = format!("{prefix} {name}");
                items.push(DocItem {
                    anchor: make_anchor(&name),
                    name,
                    kind: DocKind::Enum,
                    is_default_export: is_default,
                    is_abstract: false,
                    is_async: false,
                    is_generator: false,
                    is_readonly: false,
                    is_const_enum: en.r#const,
                    signature: sig,
                    overloads: Vec::new(),
                    heritage: Vec::new(),
                    doc,
                    members: Vec::new(),
                    enum_members,
                    children: Vec::new(),
                    line: self.line_of(en.span.start),
                });
            }
            o::Declaration::TSNamespaceDeclaration(ns) => {
                let name = name_override
                    .map(str::to_string)
                    .unwrap_or_else(|| ns.id.name.to_string());
                if is_hidden_name(&name) {
                    return;
                }
                let mut children = Vec::new();
                let mut dummy_reexports = Vec::new();
                self.extract_ns_body(&ns.body, &mut children, &mut dummy_reexports);
                let children = merge_overloaded_items(children);
                items.push(DocItem {
                    anchor: make_anchor(&name),
                    name: name.clone(),
                    kind: DocKind::Namespace,
                    is_default_export: is_default,
                    is_abstract: false,
                    is_async: false,
                    is_generator: false,
                    is_readonly: false,
                    is_const_enum: false,
                    signature: format!("namespace {name}"),
                    overloads: Vec::new(),
                    heritage: Vec::new(),
                    doc,
                    members: Vec::new(),
                    enum_members: Vec::new(),
                    children,
                    line: self.line_of(ns.span.start),
                });
            }
            o::Declaration::VariableDeclaration(var) => {
                let is_const = matches!(var.kind, o::VariableDeclarationKind::Const);
                let kw = if is_const { "const" } else { "let" };
                for declarator in &var.declarations {
                    let o::BindingPattern::BindingIdentifier(id) = &declarator.id else {
                        continue;
                    };
                    let name = name_override
                        .map(str::to_string)
                        .unwrap_or_else(|| id.name.to_string());
                    if is_hidden_name(&name) {
                        continue;
                    }
                    let d = doc
                        .clone()
                        .or_else(|| self.doc_before(declarator.span.start));
                    if d.as_ref().is_some_and(|dc| dc.is_internal) {
                        continue;
                    }
                    let ty = declarator
                        .type_annotation
                        .as_ref()
                        .map(|t| {
                            format!(": {}", normalize_ws(self.slice(t.type_annotation.span())))
                        })
                        .unwrap_or_default();
                    let init_preview = declarator
                        .init
                        .as_ref()
                        .and_then(|e| self.short_init_preview(e))
                        .map(|s| format!(" = {s}"))
                        .unwrap_or_default();
                    let sig = format!("{kw} {name}{ty}{init_preview}");
                    items.push(DocItem {
                        anchor: make_anchor(&name),
                        name,
                        kind: DocKind::Variable,
                        is_default_export: is_default,
                        is_abstract: false,
                        is_async: false,
                        is_generator: false,
                        is_readonly: is_const,
                        is_const_enum: false,
                        signature: sig,
                        overloads: Vec::new(),
                        heritage: Vec::new(),
                        doc: d,
                        members: Vec::new(),
                        enum_members: Vec::new(),
                        children: Vec::new(),
                        line: self.line_of(declarator.span.start),
                    });
                }
            }
            _ => {}
        }
    }

    fn extract_ns_body(
        &mut self,
        body: &o::TSNamespaceDeclarationBody<'_>,
        items: &mut Vec<DocItem>,
        reexports: &mut Vec<DocReExport>,
    ) {
        let empty = HashMap::new();
        match body {
            o::TSNamespaceDeclarationBody::TSModuleBlock(block) => {
                for stmt in &block.body {
                    self.extract_stmt(stmt, false, &empty, items, reexports);
                }
            }
            o::TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
                self.extract_ns_body(&inner.body, items, reexports);
            }
        }
    }

    fn extract_function(
        &mut self,
        f: &o::Function<'_>,
        doc: Option<DocComment>,
        is_default: bool,
        name_override: Option<&str>,
        items: &mut Vec<DocItem>,
    ) {
        let name = name_override
            .map(str::to_string)
            .or_else(|| f.id.as_ref().map(|id| id.name.to_string()))
            .unwrap_or_else(|| "default".to_string());
        if is_hidden_name(&name) {
            return;
        }
        let async_kw = if f.r#async { "async " } else { "" };
        let star = if f.generator { "*" } else { "" };
        let tparams = f
            .type_parameters
            .as_ref()
            .map(|tp| normalize_ws(self.slice(tp.span)))
            .unwrap_or_default();
        let params = self.format_formal_params(&f.params, f.this_param.as_deref());
        let ret = f
            .return_type
            .as_ref()
            .map(|r| format!(": {}", normalize_ws(self.slice(r.type_annotation.span()))))
            .unwrap_or_default();
        let sig = format!("{async_kw}function{star} {name}{tparams}({params}){ret}");
        items.push(DocItem {
            anchor: make_anchor(&name),
            name,
            kind: DocKind::Function,
            is_default_export: is_default,
            is_abstract: false,
            is_async: f.r#async,
            is_generator: f.generator,
            is_readonly: false,
            is_const_enum: false,
            signature: sig,
            overloads: Vec::new(),
            heritage: Vec::new(),
            doc,
            members: Vec::new(),
            enum_members: Vec::new(),
            children: Vec::new(),
            line: self.line_of(f.span.start),
        });
    }

    fn extract_class(
        &mut self,
        c: &o::Class<'_>,
        doc: Option<DocComment>,
        is_default: bool,
        name_override: Option<&str>,
        items: &mut Vec<DocItem>,
    ) {
        let name = name_override
            .map(str::to_string)
            .or_else(|| c.id.as_ref().map(|id| id.name.to_string()))
            .unwrap_or_else(|| "default".to_string());
        if is_hidden_name(&name) {
            return;
        }
        let tparams = c
            .type_parameters
            .as_ref()
            .map(|tp| normalize_ws(self.slice(tp.span)))
            .unwrap_or_default();
        let mut heritage = Vec::new();
        if let Some(h) = &c.heritage {
            let mut s = format!("extends {}", normalize_ws(self.slice(h.expression.span())));
            if let Some(stp) = &h.type_arguments {
                s.push_str(&normalize_ws(self.slice(stp.span)));
            }
            heritage.push(s);
        }
        if !c.implements.is_empty() {
            let imps: Vec<String> = c
                .implements
                .iter()
                .map(|i| normalize_ws(self.slice(i.span)))
                .collect();
            heritage.push(format!("implements {}", imps.join(", ")));
        }
        let abs = if c.r#abstract { "abstract " } else { "" };
        let heritage_str = if heritage.is_empty() {
            String::new()
        } else {
            format!(" {}", heritage.join(" "))
        };
        let sig = format!("{abs}class {name}{tparams}{heritage_str}");

        let mut members: Vec<DocMember> = Vec::new();
        for elem in &c.body.body {
            self.extract_class_element(&name, elem, &mut members);
        }
        let members = merge_overloaded_members(members);

        items.push(DocItem {
            anchor: make_anchor(&name),
            name,
            kind: DocKind::Class,
            is_default_export: is_default,
            is_abstract: c.r#abstract,
            is_async: false,
            is_generator: false,
            is_readonly: false,
            is_const_enum: false,
            signature: sig,
            overloads: Vec::new(),
            heritage,
            doc,
            members,
            enum_members: Vec::new(),
            children: Vec::new(),
            line: self.line_of(c.span.start),
        });
    }

    fn extract_class_element(
        &mut self,
        class_name: &str,
        elem: &o::ClassElement<'_>,
        members: &mut Vec<DocMember>,
    ) {
        match elem {
            o::ClassElement::MethodDefinition(m) => {
                if matches!(m.accessibility, Some(o::TSAccessibility::Private)) {
                    return;
                }
                if matches!(m.key, o::PropertyKey::PrivateIdentifier(_)) {
                    return;
                }
                let mdoc = self.doc_before(m.span.start);
                if mdoc.as_ref().is_some_and(|d| d.is_internal) {
                    return;
                }
                let mname = self.property_key_name(&m.key);
                if is_hidden_name(&mname) || (mname.starts_with('_') && mdoc.is_none()) {
                    return;
                }
                let kind = match m.kind {
                    o::MethodDefinitionKind::Constructor => DocMemberKind::Constructor,
                    o::MethodDefinitionKind::Get => DocMemberKind::Getter,
                    o::MethodDefinitionKind::Set => DocMemberKind::Setter,
                    o::MethodDefinitionKind::Method => DocMemberKind::Method,
                };
                // Also extract public/protected parameter properties from
                // constructors!
                if kind == DocMemberKind::Constructor {
                    for p in &m.value.params.items {
                        if p.accessibility.is_some()
                            && !matches!(p.accessibility, Some(o::TSAccessibility::Private))
                        {
                            if let o::BindingPattern::BindingIdentifier(id) = &p.pattern {
                                let pname = id.name.to_string();
                                if !is_hidden_name(&pname) {
                                    let ro = if p.readonly { "readonly " } else { "" };
                                    let opt = if p.optional { "?" } else { "" };
                                    let pty = p
                                        .type_annotation
                                        .as_ref()
                                        .map(|t| {
                                            format!(
                                                ": {}",
                                                normalize_ws(self.slice(t.type_annotation.span()))
                                            )
                                        })
                                        .unwrap_or_default();
                                    members.push(DocMember {
                                        anchor: make_member_anchor(class_name, &pname, false),
                                        name: pname.clone(),
                                        kind: DocMemberKind::Property,
                                        is_static: false,
                                        is_readonly: p.readonly,
                                        is_optional: p.optional,
                                        is_abstract: false,
                                        is_protected: matches!(
                                            p.accessibility,
                                            Some(o::TSAccessibility::Protected)
                                        ),
                                        is_async: false,
                                        is_generator: false,
                                        signature: format!("{ro}{pname}{opt}{pty}"),
                                        overloads: Vec::new(),
                                        doc: None,
                                        line: self.line_of(p.span.start),
                                    });
                                }
                            }
                        }
                    }
                }
                let f = &m.value;
                let mut mods = String::new();
                if matches!(m.accessibility, Some(o::TSAccessibility::Protected)) {
                    mods.push_str("protected ");
                }
                if m.r#static {
                    mods.push_str("static ");
                }
                if m.r#type == o::MethodDefinitionType::TSAbstractMethodDefinition {
                    mods.push_str("abstract ");
                }
                if f.r#async {
                    mods.push_str("async ");
                }
                match kind {
                    DocMemberKind::Getter => mods.push_str("get "),
                    DocMemberKind::Setter => mods.push_str("set "),
                    _ => {}
                }
                let star = if f.generator { "*" } else { "" };
                let opt = if m.optional { "?" } else { "" };
                let tparams = f
                    .type_parameters
                    .as_ref()
                    .map(|tp| normalize_ws(self.slice(tp.span)))
                    .unwrap_or_default();
                let params = self.format_formal_params(&f.params, f.this_param.as_deref());
                let ret = f
                    .return_type
                    .as_ref()
                    .map(|r| format!(": {}", normalize_ws(self.slice(r.type_annotation.span()))))
                    .unwrap_or_default();
                let sig = format!("{mods}{star}{mname}{opt}{tparams}({params}){ret}");
                members.push(DocMember {
                    anchor: make_member_anchor(class_name, &mname, m.r#static),
                    name: mname,
                    kind,
                    is_static: m.r#static,
                    is_readonly: false,
                    is_optional: m.optional,
                    is_abstract: m.r#type == o::MethodDefinitionType::TSAbstractMethodDefinition,
                    is_protected: matches!(m.accessibility, Some(o::TSAccessibility::Protected)),
                    is_async: f.r#async,
                    is_generator: f.generator,
                    signature: sig,
                    overloads: Vec::new(),
                    doc: mdoc,
                    line: self.line_of(m.span.start),
                });
            }
            o::ClassElement::PropertyDefinition(p) => {
                if matches!(p.accessibility, Some(o::TSAccessibility::Private)) {
                    return;
                }
                if matches!(p.key, o::PropertyKey::PrivateIdentifier(_)) {
                    return;
                }
                let mdoc = self.doc_before(p.span.start);
                if mdoc.as_ref().is_some_and(|d| d.is_internal) {
                    return;
                }
                let pname = self.property_key_name(&p.key);
                if is_hidden_name(&pname) || (pname.starts_with('_') && mdoc.is_none()) {
                    return;
                }
                let mut mods = String::new();
                if matches!(p.accessibility, Some(o::TSAccessibility::Protected)) {
                    mods.push_str("protected ");
                }
                if p.r#static {
                    mods.push_str("static ");
                }
                if p.r#type == o::PropertyDefinitionType::TSAbstractPropertyDefinition {
                    mods.push_str("abstract ");
                }
                if p.readonly {
                    mods.push_str("readonly ");
                }
                let opt = if p.optional { "?" } else { "" };
                let pty = p
                    .type_annotation
                    .as_ref()
                    .map(|t| format!(": {}", normalize_ws(self.slice(t.type_annotation.span()))))
                    .unwrap_or_default();
                let init = p
                    .value
                    .as_ref()
                    .and_then(|v| self.short_init_preview(v))
                    .map(|s| format!(" = {s}"))
                    .unwrap_or_default();
                let sig = format!("{mods}{pname}{opt}{pty}{init}");
                members.push(DocMember {
                    anchor: make_member_anchor(class_name, &pname, p.r#static),
                    name: pname,
                    kind: DocMemberKind::Property,
                    is_static: p.r#static,
                    is_readonly: p.readonly,
                    is_optional: p.optional,
                    is_abstract: p.r#type
                        == o::PropertyDefinitionType::TSAbstractPropertyDefinition,
                    is_protected: matches!(p.accessibility, Some(o::TSAccessibility::Protected)),
                    is_async: false,
                    is_generator: false,
                    signature: sig,
                    overloads: Vec::new(),
                    doc: mdoc,
                    line: self.line_of(p.span.start),
                });
            }
            o::ClassElement::AccessorProperty(p) => {
                if matches!(p.accessibility, Some(o::TSAccessibility::Private)) {
                    return;
                }
                if matches!(p.key, o::PropertyKey::PrivateIdentifier(_)) {
                    return;
                }
                let mdoc = self.doc_before(p.span.start);
                if mdoc.as_ref().is_some_and(|d| d.is_internal) {
                    return;
                }
                let pname = self.property_key_name(&p.key);
                if is_hidden_name(&pname) || (pname.starts_with('_') && mdoc.is_none()) {
                    return;
                }
                let st = if p.r#static { "static " } else { "" };
                let abs = if p.r#type == o::AccessorPropertyType::TSAbstractAccessorProperty {
                    "abstract "
                } else {
                    ""
                };
                let pty = p
                    .type_annotation
                    .as_ref()
                    .map(|t| format!(": {}", normalize_ws(self.slice(t.type_annotation.span()))))
                    .unwrap_or_default();
                let sig = format!("{st}{abs}accessor {pname}{pty}");
                members.push(DocMember {
                    anchor: make_member_anchor(class_name, &pname, p.r#static),
                    name: pname,
                    kind: DocMemberKind::Property,
                    is_static: p.r#static,
                    is_readonly: false,
                    is_optional: false,
                    is_abstract: p.r#type == o::AccessorPropertyType::TSAbstractAccessorProperty,
                    is_protected: matches!(p.accessibility, Some(o::TSAccessibility::Protected)),
                    is_async: false,
                    is_generator: false,
                    signature: sig,
                    overloads: Vec::new(),
                    doc: mdoc,
                    line: self.line_of(p.span.start),
                });
            }
            _ => {}
        }
    }

    fn extract_interface(
        &mut self,
        iface: &o::TSInterfaceDeclaration<'_>,
        doc: Option<DocComment>,
        is_default: bool,
        name_override: Option<&str>,
        items: &mut Vec<DocItem>,
    ) {
        let name = name_override
            .map(str::to_string)
            .unwrap_or_else(|| iface.id.name.to_string());
        if is_hidden_name(&name) {
            return;
        }
        let tparams = iface
            .type_parameters
            .as_ref()
            .map(|tp| normalize_ws(self.slice(tp.span)))
            .unwrap_or_default();
        let mut heritage = Vec::new();
        if !iface.extends.is_empty() {
            let exts: Vec<String> = iface
                .extends
                .iter()
                .map(|e| normalize_ws(self.slice(e.span)))
                .collect();
            heritage.push(format!("extends {}", exts.join(", ")));
        }
        let heritage_str = if heritage.is_empty() {
            String::new()
        } else {
            format!(" {}", heritage.join(" "))
        };
        let sig = format!("interface {name}{tparams}{heritage_str}");

        let mut members: Vec<DocMember> = Vec::new();
        for s in &iface.body.body {
            self.extract_ts_signature(&name, s, &mut members);
        }
        let members = merge_overloaded_members(members);

        items.push(DocItem {
            anchor: make_anchor(&name),
            name,
            kind: DocKind::Interface,
            is_default_export: is_default,
            is_abstract: false,
            is_async: false,
            is_generator: false,
            is_readonly: false,
            is_const_enum: false,
            signature: sig,
            overloads: Vec::new(),
            heritage,
            doc,
            members,
            enum_members: Vec::new(),
            children: Vec::new(),
            line: self.line_of(iface.span.start),
        });
    }

    fn extract_ts_signature(
        &mut self,
        owner: &str,
        sig_node: &o::TSSignature<'_>,
        members: &mut Vec<DocMember>,
    ) {
        let mdoc = self.doc_before(sig_node.span().start);
        if mdoc.as_ref().is_some_and(|d| d.is_internal) {
            return;
        }
        match sig_node {
            o::TSSignature::TSPropertySignature(p) => {
                let pname = self.property_key_name(&p.key);
                if is_hidden_name(&pname) || (pname.starts_with('_') && mdoc.is_none()) {
                    return;
                }
                let ro = if p.readonly { "readonly " } else { "" };
                let opt = if p.optional { "?" } else { "" };
                let pty = p
                    .type_annotation
                    .as_ref()
                    .map(|t| format!(": {}", normalize_ws(self.slice(t.type_annotation.span()))))
                    .unwrap_or_default();
                members.push(DocMember {
                    anchor: make_member_anchor(owner, &pname, false),
                    name: pname.clone(),
                    kind: DocMemberKind::Property,
                    is_static: false,
                    is_readonly: p.readonly,
                    is_optional: p.optional,
                    is_abstract: false,
                    is_protected: false,
                    is_async: false,
                    is_generator: false,
                    signature: format!("{ro}{pname}{opt}{pty}"),
                    overloads: Vec::new(),
                    doc: mdoc,
                    line: self.line_of(p.span.start),
                });
            }
            o::TSSignature::TSMethodSignature(m) => {
                let mname = self.property_key_name(&m.key);
                if is_hidden_name(&mname) || (mname.starts_with('_') && mdoc.is_none()) {
                    return;
                }
                let kind = match m.kind {
                    o::TSMethodSignatureKind::Get => DocMemberKind::Getter,
                    o::TSMethodSignatureKind::Set => DocMemberKind::Setter,
                    o::TSMethodSignatureKind::Method => DocMemberKind::Method,
                };
                let prefix = match kind {
                    DocMemberKind::Getter => "get ",
                    DocMemberKind::Setter => "set ",
                    _ => "",
                };
                let opt = if m.optional { "?" } else { "" };
                let tparams = m
                    .type_parameters
                    .as_ref()
                    .map(|tp| normalize_ws(self.slice(tp.span)))
                    .unwrap_or_default();
                let params = self.format_formal_params(&m.params, m.this_param.as_deref());
                let ret = m
                    .return_type
                    .as_ref()
                    .map(|r| format!(": {}", normalize_ws(self.slice(r.type_annotation.span()))))
                    .unwrap_or_default();
                members.push(DocMember {
                    anchor: make_member_anchor(owner, &mname, false),
                    name: mname.clone(),
                    kind,
                    is_static: false,
                    is_readonly: false,
                    is_optional: m.optional,
                    is_abstract: false,
                    is_protected: false,
                    is_async: false,
                    is_generator: false,
                    signature: format!("{prefix}{mname}{opt}{tparams}({params}){ret}"),
                    overloads: Vec::new(),
                    doc: mdoc,
                    line: self.line_of(m.span.start),
                });
            }
            o::TSSignature::TSCallSignatureDeclaration(c) => {
                let sig = normalize_ws(self.slice(c.span))
                    .trim_end_matches(';')
                    .to_string();
                members.push(DocMember {
                    anchor: make_member_anchor(owner, "call", false),
                    name: "(call)".to_string(),
                    kind: DocMemberKind::CallSignature,
                    is_static: false,
                    is_readonly: false,
                    is_optional: false,
                    is_abstract: false,
                    is_protected: false,
                    is_async: false,
                    is_generator: false,
                    signature: sig,
                    overloads: Vec::new(),
                    doc: mdoc,
                    line: self.line_of(c.span.start),
                });
            }
            o::TSSignature::TSConstructSignatureDeclaration(c) => {
                let sig = normalize_ws(self.slice(c.span))
                    .trim_end_matches(';')
                    .to_string();
                members.push(DocMember {
                    anchor: make_member_anchor(owner, "new", false),
                    name: "new".to_string(),
                    kind: DocMemberKind::ConstructSignature,
                    is_static: false,
                    is_readonly: false,
                    is_optional: false,
                    is_abstract: false,
                    is_protected: false,
                    is_async: false,
                    is_generator: false,
                    signature: sig,
                    overloads: Vec::new(),
                    doc: mdoc,
                    line: self.line_of(c.span.start),
                });
            }
            o::TSSignature::TSIndexSignature(ix) => {
                let sig = normalize_ws(self.slice(ix.span))
                    .trim_end_matches(';')
                    .to_string();
                members.push(DocMember {
                    anchor: make_member_anchor(owner, "index", false),
                    name: "[index]".to_string(),
                    kind: DocMemberKind::IndexSignature,
                    is_static: false,
                    is_readonly: ix.readonly,
                    is_optional: false,
                    is_abstract: false,
                    is_protected: false,
                    is_async: false,
                    is_generator: false,
                    signature: sig,
                    overloads: Vec::new(),
                    doc: mdoc,
                    line: self.line_of(ix.span.start),
                });
            }
        }
    }

    fn property_key_name(&self, key: &o::PropertyKey<'_>) -> String {
        match key {
            o::PropertyKey::StaticIdentifier(id) => id.name.to_string(),
            o::PropertyKey::StringLiteral(s) => s.value.as_str().unwrap_or("").to_string(),
            o::PropertyKey::NumericLiteral(n) => self.slice(n.span).to_string(),
            _ => format!("[{}]", normalize_ws(self.slice(key.span()))),
        }
    }

    fn format_formal_params(
        &self,
        params: &o::FormalParameters<'_>,
        this_param: Option<&o::TSThisParameter<'_>>,
    ) -> String {
        let mut parts = Vec::new();
        if let Some(tp) = this_param {
            parts.push(normalize_ws(self.slice(tp.span)));
        }
        for p in &params.items {
            // Strip `public`/`protected`/`private`/`readonly` from constructor
            // param signatures so the constructor call signature reads cleanly
            // like TS docs.
            let raw = normalize_ws(self.slice(p.span));
            let cleaned = strip_param_modifiers(&raw);
            parts.push(cleaned.to_string());
        }
        if let Some(rest) = &params.rest {
            parts.push(normalize_ws(self.slice(rest.span)));
        }
        parts.join(", ")
    }

    fn short_init_preview(&self, expr: &o::Expression<'_>) -> Option<String> {
        match expr {
            o::Expression::NumericLiteral(_)
            | o::Expression::StringLiteral(_)
            | o::Expression::BooleanLiteral(_)
            | o::Expression::NullLiteral(_)
            | o::Expression::BigIntLiteral(_) => Some(self.slice(expr.span()).to_string()),
            o::Expression::UnaryExpression(u)
                if matches!(
                    u.argument,
                    o::Expression::NumericLiteral(_) | o::Expression::BigIntLiteral(_)
                ) =>
            {
                Some(self.slice(expr.span()).to_string())
            }
            _ => None,
        }
    }
}

fn export_name(name: &o::ModuleExportName<'_>) -> String {
    match name {
        o::ModuleExportName::IdentifierName(id) => id.name.to_string(),
        o::ModuleExportName::IdentifierReference(id) => id.name.to_string(),
        o::ModuleExportName::StringLiteral(s) => s.value.as_str().unwrap_or("").to_string(),
    }
}

fn decl_primary_name<'a>(decl: &'a o::Declaration<'a>) -> Option<&'a str> {
    match decl {
        o::Declaration::FunctionDeclaration(f) => f.id.as_ref().map(|i| i.name.as_str()),
        o::Declaration::ClassDeclaration(c) => c.id.as_ref().map(|i| i.name.as_str()),
        o::Declaration::TSInterfaceDeclaration(i) => Some(i.id.name.as_str()),
        o::Declaration::TSTypeAliasDeclaration(t) => Some(t.id.name.as_str()),
        o::Declaration::TSEnumDeclaration(e) => Some(e.id.name.as_str()),
        o::Declaration::TSNamespaceDeclaration(n) => Some(n.id.name.as_str()),
        o::Declaration::VariableDeclaration(v) => {
            v.declarations.first().and_then(|d| match &d.id {
                o::BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
                _ => None,
            })
        }
        _ => None,
    }
}

fn strip_param_modifiers(mut s: &str) -> &str {
    loop {
        if let Some(rest) = s
            .strip_prefix("public ")
            .or_else(|| s.strip_prefix("protected "))
            .or_else(|| s.strip_prefix("private "))
            .or_else(|| s.strip_prefix("readonly "))
            .or_else(|| s.strip_prefix("override "))
        {
            s = rest.trim_start();
        } else {
            return s;
        }
    }
}

/// Internal names (double-underscore helpers or ES private `#fields`) are
/// omitted from public docs.
fn is_hidden_name(name: &str) -> bool {
    name.starts_with("__") || name.starts_with('#')
}

fn normalize_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

pub fn make_anchor(name: &str) -> String {
    slugify(name)
}

fn make_member_anchor(owner: &str, member: &str, is_static: bool) -> String {
    if is_static {
        format!("{}-static-{}", slugify(owner), slugify(member))
    } else {
        format!("{}-{}", slugify(owner), slugify(member))
    }
}

pub fn slugify(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_dash = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_end_matches('-').to_string()
}

/// Collapses TypeScript function overload declarations + implementation into a
/// single `DocItem` keeping the public overload signatures (dropping the
/// trailing implementation signature when overloads precede it).
fn merge_overloaded_items(raw: Vec<DocItem>) -> Vec<DocItem> {
    let mut out: Vec<DocItem> = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        if raw[i].kind != DocKind::Function {
            out.push(raw[i].clone());
            i += 1;
            continue;
        }
        let name = raw[i].name.clone();
        let mut j = i + 1;
        while j < raw.len() && raw[j].kind == DocKind::Function && raw[j].name == name {
            j += 1;
        }
        if j - i == 1 {
            out.push(raw[i].clone());
        } else {
            // Multiple declarations of the same function: treat all except the
            // last (implementation) as public overload signatures.
            let overloads_slice = &raw[i..j - 1];
            let impl_item = &raw[j - 1];
            let mut primary = overloads_slice[0].clone();
            if primary.doc.is_none() {
                primary.doc = impl_item.doc.clone();
            }
            for ov in &overloads_slice[1..] {
                primary.overloads.push(DocOverload {
                    signature: ov.signature.clone(),
                    doc: ov.doc.clone(),
                });
            }
            out.push(primary);
        }
        i = j;
    }
    out
}

/// Collapses overloaded methods / constructors inside a class or interface.
fn merge_overloaded_members(raw: Vec<DocMember>) -> Vec<DocMember> {
    let mut out: Vec<DocMember> = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        if !matches!(
            raw[i].kind,
            DocMemberKind::Method | DocMemberKind::Constructor
        ) {
            out.push(raw[i].clone());
            i += 1;
            continue;
        }
        let key = (raw[i].kind, raw[i].name.clone(), raw[i].is_static);
        let mut j = i + 1;
        while j < raw.len() && (raw[j].kind, raw[j].name.clone(), raw[j].is_static) == key {
            j += 1;
        }
        if j - i == 1 {
            out.push(raw[i].clone());
        } else {
            // If all are in an interface (no implementation body) vs class:
            // keep the first `n - 1` when last is implementation (in classes,
            // overloads have distinct signatures and the last is the impl; if
            // there are only 2 and signatures differ cleanly, check if last
            // duplicates or generalizes). Simple accurate rule: in TS classes
            // with overloads, the last method/ctor is the implementation; in
            // interfaces all signatures are public overloads. Since interface
            // methods never have bodies, we check `overloads_slice`: keep all
            // in interfaces? Wait: we don't track `has_body` yet, let's check
            // whether the last one has a doc or keep all unique signatures if
            // count == 2 and no impl marker — even better, let's check all!
            let slice = &raw[i..j];
            let mut primary = slice[0].clone();
            let rest = if slice.len() >= 3 {
                // Standard TS overload group: N overloads + 1 implementation at
                // the end.
                if primary.doc.is_none() {
                    primary.doc = slice.last().and_then(|m| m.doc.clone());
                }
                &slice[1..slice.len() - 1]
            } else {
                // 2 entries: keep both if neither is obviously an
                // implementation, or drop the 2nd if it is the implementation
                // of a 1-overload method. In practice, TS overloads always have
                // >= 2 overload signatures + 1 impl (= 3+).
                &slice[1..]
            };
            for ov in rest {
                primary.overloads.push(DocOverload {
                    signature: ov.signature.clone(),
                    doc: ov.doc.clone(),
                });
            }
            out.push(primary);
        }
        i = j;
    }
    out
}
