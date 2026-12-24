//! nsh's JSX compiler as a ts-lite [`SyntaxTransform`]: lowers JSX to calls
//! of nsh's renderer (`nsh:rt`). A port of `nsh-bundler/src/jsx.rs` from
//! the oxc AST to the ts-lite AST (an experiment kept in ts-lite for now;
//! it belongs to nsh). The generated code is TypeScript, checked with the
//! app's own.
//!
//! **Tags** are PascalCase and name bindings by the usual scoping: every
//! tag is imported or local, except `<If when else>` and `<Each of key>`,
//! globals no binding of their name shadows. A tag naming one of the
//! [`PRIMITIVES`] imported from its module compiles to what it is: a host
//! element made in place, the renderer's list, control flow. Every other
//! tag is a component call. Lowercase tags are errors naming the import to
//! write. Props keep their camelCase names.
//!
//! **Host elements** become one function that makes the element, its props
//! and its host children, and returns it. Static values are set once
//! (`prop`, `append`); values that change are functions the renderer
//! follows (`bindProp`, `insert`). An expression changes when it calls
//! something or reads a member (outside nested functions), as in Solid.
//! Event handlers are set once when they are a function or a name, else
//! followed. Consecutive dynamic children share one `insert`, placed
//! before the next static child.
//!
//! **Static subtrees** (views and texts whose props are literals and whose
//! children are such elements or text) are packed into one literal
//! description, `[tag, props, ...children]`, declared once at the top of
//! the module (`template`, identical ones shared); each place that renders
//! one makes an instance (`clone`).
//!
//! **Components** are called (untracked) with a props object: static props
//! are values, the others getters (`get title() { return … }`), children
//! the `children` getter; spreads keep getters (`merge(Comp, ...parts)`,
//! which calls the component, so its props type gives the literal parts'
//! callbacks their parameter types). A spread whose value changes
//! (`{...props()}`) is passed as a function.
//!
//! The code is generated as text with holes, parsed
//! ([`tsl_syntax::parse_expr`]), given the JSX element's span, and the
//! app's own expressions are moved into the holes (keeping their spans).
//!
//! Differences from the oxc version: the ts-lite AST does not tell
//! `a=<E />` from `a={<E />}`, nor a child `<E />` from `{<E />}`; both
//! compile as the former. `import.meta.url` is left to ts-lite.

use std::{cell::Cell, collections::HashMap};

use tsl_diagnostics::{Diagnostic, Diagnostics, FileId, Span};
use tsl_syntax::{
    ast::*,
    visit::{self, VisitMut},
    SyntaxTransform,
};

/// The code of the compiler's errors.
pub const CODE: &str = "NSH1000";

/// What the tag of a primitive compiles to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Compiled {
    /// The host element of this core tag, made in place.
    Host(&'static str),
    /// The renderer's list (`nsh:rt`'s `list`).
    List,
    /// A call of the export, a native component rendering the host element
    /// of this core tag with more to it.
    Component(&'static str),
}

/// nsh's primitives, by their home (module, export), and what their tags
/// compile to.
pub const PRIMITIVES: &[(&str, &str, Compiled)] = &[
    ("nsh", "View", Compiled::Host("view")),
    ("nsh", "Text", Compiled::Host("text")),
    ("nsh", "Scroll", Compiled::Host("scroll")),
    ("nsh", "Overlay", Compiled::Host("overlay")),
    ("nsh", "Shader", Compiled::Host("shader")),
    ("nsh", "ShaderEffect", Compiled::Host("shadereffect")),
    (
        "nsh",
        "ShaderTransition",
        Compiled::Host("shadertransition"),
    ),
    ("nsh", "ScreenEffect", Compiled::Host("screeneffect")),
    (
        "nsh",
        "ScreenTransition",
        Compiled::Host("screentransition"),
    ),
    ("nsh", "Image", Compiled::Host("image")),
    ("nsh", "WebView", Compiled::Host("webview")),
    ("nsh", "Video", Compiled::Host("video")),
    ("nsh", "List", Compiled::List),
    ("nsh", "Canvas", Compiled::Component("canvas")),
    ("nsh/base", "Input", Compiled::Host("input")),
    ("nsh/base", "Dialog", Compiled::Component("modal")),
    (
        "nsh/mobile",
        "InputAccessoryView",
        Compiled::Component("inputaccessory"),
    ),
];

/// The control flow tags, global unless a binding of the name shadows them.
const GLOBALS: &[&str] = &["If", "Each"];

/// The renderer's functions compiled code calls (imported as `_$<name>`).
pub const HELPERS: &[&str] = &[
    "list",
    "element",
    "text",
    "append",
    "insert",
    "prop",
    "bindProp",
    "spread",
    "component",
    "bare",
    "cond",
    "condWith",
    "each",
    "merge",
    "metaUrl",
    "ref",
    "template",
    "clone",
];

/// Prefix of generated names; apps do not use it.
const HOLE: &str = "__nsh_h";

/// The transform: register it in `Project::transforms`.
#[derive(Debug, Default, Clone)]
pub struct NshJsx {
    /// The UI sets' components (export, module), for hints.
    pub components: Vec<(String, String)>,
    /// The module of the renderer's functions (`nsh:rt` when empty).
    pub runtime: String,
    /// The module whose `JSX` namespace types the outermost JSX
    /// expressions as `JSX.Element` (as TypeScript types them); when empty,
    /// they keep the type of what they compile to.
    pub jsx_types: String,
}

impl SyntaxTransform for NshJsx {
    fn transform(&self, path: &str, _text: &str, module: &mut Module) -> Diagnostics {
        if !path.ends_with(".tsx") {
            return Diagnostics::new();
        }
        let file = module.file;
        let ns = module.module_ns().map(str::to_string);
        let mut c = Compiler {
            file,
            ns: ns.clone(),
            scopes: Vec::new(),
            diags: Diagnostics::new(),
            used: [false; HELPERS.len()],
            vars: Cell::new(0),
            components: &self.components,
            primitives: imported_primitives(module),
            templates: Vec::new(),
            template_ids: HashMap::new(),
            host_props: None,
            jsx_type: !self.jsx_types.is_empty(),
            jsx_typed: false,
            narrowing: Vec::new(),
        };
        c.visit_module(module);
        module.narrowing_fns.append(&mut c.narrowing);
        let mut diags = std::mem::take(&mut c.diags);
        if diags.has_errors() {
            return diags;
        }
        let imports: Vec<String> = HELPERS
            .iter()
            .zip(c.used)
            .filter(|(_, used)| *used)
            .map(|(name, _)| format!("{name} as _${name}"))
            .collect();
        if imports.is_empty() && !c.jsx_typed {
            return diags;
        }
        let runtime = if self.runtime.is_empty() {
            "nsh:rt"
        } else {
            &self.runtime
        };
        let mut text = if imports.is_empty() {
            String::new()
        } else {
            format!(
                "import {{ {} }} from {};\n",
                imports.join(", "),
                quote(runtime)
            )
        };
        if c.jsx_typed {
            text.push_str(&format!(
                "import type {{ JSX as {HOLE}JSX }} from {};\n",
                quote(&self.jsx_types)
            ));
        }
        // Literals only: declared before the module's own code runs.
        for (i, desc) in c.templates.iter().enumerate() {
            text.push_str(&format!("const {HOLE}t{i} = _$template({desc});\n"));
        }
        let (mut prologue, more) = tsl_syntax::parse_in(file, &text, ns.as_deref().unwrap_or(""));
        if more.has_errors() {
            diags.push(
                Diagnostic::error(
                    CODE,
                    format!("nsh compiler: generated invalid code: {text}"),
                )
                .with_span(Span::new(file, 0, 0)),
            );
            return diags;
        }
        let at = Span::new(file, 0, 0);
        for item in &mut prologue.items {
            match item {
                Item::Import(i) => {
                    i.span = at;
                    i.source_span = at;
                    for n in &mut i.names {
                        n.imported.span = at;
                        n.local.span = at;
                    }
                }
                Item::Stmt(s) => {
                    s.span = at;
                    if let StmtKind::Let { name, init, .. } = &mut s.kind {
                        name.span = at;
                        if let Some(e) = init {
                            tsl_syntax::set_spans(e, at);
                        }
                    }
                }
                _ => {}
            }
        }
        module.prepend(prologue);
        diags
    }
}

/// The primitives `module` imports: local name -> what its tag compiles to.
fn imported_primitives(module: &Module) -> HashMap<String, Compiled> {
    let mut out = HashMap::new();
    for item in &module.items {
        let Item::Import(i) = item else {
            continue;
        };
        for n in &i.names {
            if let Some(&(.., compiled)) = PRIMITIVES
                .iter()
                .find(|(m, e, _)| *m == i.source && *e == n.imported.name)
            {
                out.insert(n.local.name.clone(), compiled);
            }
        }
    }
    out
}

fn helper(name: &str) -> usize {
    HELPERS.iter().position(|h| *h == name).expect("a helper")
}

/// `web-view` -> `WebView`: a lowercase tag as the PascalCase name it
/// likely meant.
fn pascal(tag: &str) -> String {
    tag.split(['-', '_'])
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map_or_else(String::new, |c| {
                c.to_ascii_uppercase().to_string() + chars.as_str()
            })
        })
        .collect()
}

/// The edit distance of `a` and `b`, ignoring case.
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().map(|c| c.to_ascii_lowercase()).collect();
    let b: Vec<char> = b.chars().map(|c| c.to_ascii_lowercase()).collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (prev + usize::from(ca != cb))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            prev = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

/// A string literal.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// An object key: bare when it is an identifier, quoted otherwise.
fn key(name: &str) -> String {
    let ident = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if ident {
        name.to_owned()
    } else {
        quote(name)
    }
}

/// JSX text as React and Solid render it (Babel's algorithm): ASCII spaces
/// and tabs trimmed around line breaks except at the text's ends, lines of
/// only ASCII spaces/tabs dropped, the rest joined with a space; entities
/// decoded. Non-ASCII whitespace is preserved. One line keeps its spaces.
pub fn clean_text(raw: &str) -> Option<String> {
    let lines: Vec<&str> = raw.split(['\n', '\r']).collect();
    let last_non_empty = lines
        .iter()
        .rposition(|l| l.contains(|c| c != ' ' && c != '\t'))
        .unwrap_or(0);
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        let line = line.replace('\t', " ");
        let mut t: &str = &line;
        if i != 0 {
            t = t.trim_start_matches(' ');
        }
        if i != lines.len() - 1 {
            t = t.trim_end_matches(' ');
        }
        if t.is_empty() {
            continue;
        }
        out.push_str(t);
        if i != last_non_empty {
            out.push(' ');
        }
    }
    (!out.is_empty()).then(|| decode_entities(&out))
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // Search the bytes: byte 12 may fall inside a character.
        let Some(end) = rest.bytes().take(12).position(|b| b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Whether cleaned JSX text is only spacing.
fn is_spacing(text: &str) -> bool {
    text.bytes().all(|b| matches!(b, b' ' | b'\t'))
}

/// How many values `children` give.
fn child_count(children: &[JsxChild]) -> usize {
    children
        .iter()
        .filter(|c| match c {
            JsxChild::Text { raw, .. } => clean_text(raw).is_some(),
            JsxChild::Expr(_) | JsxChild::Spread(_) => true,
        })
        .count()
}

/// `e` without TypeScript's assertions (`el!`, `el as T`), which leave
/// what it names (a ref's target) as it is.
fn without_wrappers(e: Expr) -> Expr {
    match e.kind {
        ExprKind::NonNull(x) => without_wrappers(*x),
        ExprKind::As { expr, .. } | ExprKind::Satisfies { expr, .. } => without_wrappers(*expr),
        kind => Expr { kind, ..e },
    }
}

fn is_jsx_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// The part of `span` (`raw`'s) without the JSX whitespace around it.
fn trimmed_span(span: Span, raw: &str) -> Span {
    if (span.end - span.start) as usize != raw.len() {
        return span;
    }
    let trimmed_start = raw.trim_start_matches(is_jsx_whitespace);
    if trimmed_start.is_empty() {
        return span;
    }
    let lead = (raw.len() - trimmed_start.len()) as u32;
    let trimmed = trimmed_start.trim_end_matches(is_jsx_whitespace);
    Span::new(
        span.file,
        span.start + lead,
        span.start + lead + trimmed.len() as u32,
    )
}

/// Whether an expression's value may change: it calls something or reads a
/// member, outside nested functions.
fn is_dynamic(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Call { .. }
        | ExprKind::New { .. }
        | ExprKind::NewExpr { .. }
        | ExprKind::Member { .. }
        | ExprKind::Index { .. }
        | ExprKind::Chain(_)
        | ExprKind::JsxElement(_)
        | ExprKind::Jsx(..) => true,
        ExprKind::Lambda(_) | ExprKind::ClassExpr { .. } => false,
        _ => {
            let mut e = e.clone();
            let mut f = Find(false);
            visit::walk_expr(&mut f, &mut e);
            f.0
        }
    }
}

struct Find(bool);

impl VisitMut for Find {
    fn visit_expr(&mut self, e: &mut Expr) {
        if !self.0 && is_dynamic(e) {
            self.0 = true;
        }
    }
}

fn is_function(e: &Expr) -> bool {
    matches!(e.kind, ExprKind::Lambda(_))
}

/// `onPress`, `onChange`: an event handler prop.
fn is_event(name: &str) -> bool {
    name.len() > 2 && name.starts_with("on") && name.as_bytes()[2].is_ascii_uppercase()
}

/// Whether a template may hold prop `name`.
fn packable(name: &str) -> bool {
    !is_event(name)
        && !name.starts_with('$')
        && !matches!(
            name,
            "ref"
                | "children"
                | "component"
                | "componentSlot"
                | "ios"
                | "android"
                | "macos"
                | "windows"
                | "desktop"
                | "web"
                | "tooltip"
                | "dragPreview"
                | "canDrop"
                | "selectionMenu"
                | "panActivation"
        )
}

fn number(value: f64) -> String {
    format!("{value}")
}

/// The literal of constant expression `e` (literals, arrays and plain
/// objects of them), written afresh. `None` for anything else.
fn constant(e: &Expr) -> Option<String> {
    Some(match &e.kind {
        ExprKind::Str(s) => quote(s),
        ExprKind::Number { value, .. } if value.is_finite() => number(*value),
        ExprKind::Bool(b) => b.to_string(),
        ExprKind::Null => "null".to_owned(),
        ExprKind::Template { quasis, exprs } if exprs.is_empty() => {
            quote(quasis.first().map_or("", String::as_str))
        }
        ExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } => match &expr.kind {
            ExprKind::Number { value, .. } if value.is_finite() => number(-value),
            _ => return None,
        },
        ExprKind::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(constant(item)?);
            }
            format!("[{}]", out.join(", "))
        }
        ExprKind::Object(props) => {
            let mut entries = Vec::with_capacity(props.len());
            for (k, v) in props {
                let name = k.name.as_str();
                if name == "__proto__"
                    || name == "..."
                    || name.starts_with("get#")
                    || name.starts_with("set#")
                {
                    return None;
                }
                entries.push(format!("{}: {}", key(name), constant(v)?));
            }
            format!("{{ {} }}", entries.join(", "))
        }
        _ => return None,
    })
}

/// What a tag names.
enum Tag {
    /// A host element, made in place (the core's tag).
    Host(&'static str),
    /// The renderer's list.
    List,
    /// A component the tag itself names.
    Named,
    If,
    Each,
}

/// The holes of one generated snippet.
struct Gen {
    holes: Vec<Expr>,
}

impl Gen {
    fn hole(&mut self, e: Expr) -> String {
        self.holes.push(e);
        format!("{HOLE}{}", self.holes.len() - 1)
    }
}

/// How a child's value is written.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Read once (in a getter, which is read again): expressions as they
    /// are.
    Getter,
    /// Kept: expressions that change become functions.
    Value,
}

/// The names a scope declares: whether code may assign each.
type Scope = HashMap<String, bool>;

struct Compiler<'s> {
    file: FileId,
    /// The namespace of the module's declarations (an imported file's).
    ns: Option<String>,
    /// The scopes, the module's first.
    scopes: Vec<Scope>,
    diags: Diagnostics,
    used: [bool; HELPERS.len()],
    vars: Cell<usize>,
    components: &'s [(String, String)],
    primitives: HashMap<String, Compiled>,
    templates: Vec<String>,
    template_ids: HashMap<String, usize>,
    /// The props type of the host element whose attributes are compiled
    /// (`Parameters<typeof View>[0]`): their values are checked against
    /// it, which gives them their contextual types, as TSX does.
    host_props: Option<String>,
    /// Whether the outermost JSX expressions are typed `JSX.Element`
    /// ([`NshJsx::jsx_types`]), and whether one was.
    jsx_type: bool,
    jsx_typed: bool,
    /// The spans of the code made for elements: its getters and render
    /// functions stand for the source's expressions, so they keep the
    /// narrowing around them (`Module::narrowing_fns`).
    narrowing: Vec<Span>,
}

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
fn declared(stmts: &[Stmt]) -> Scope {
    let mut scope = Scope::new();
    for s in stmts {
        match &s.kind {
            StmtKind::Let { kind, name, .. } => {
                scope.insert(name.name.clone(), *kind != LetKind::Const);
            }
            StmtKind::LetPattern { kind, pattern, .. } => {
                let mut names = Vec::new();
                pattern_names(pattern, &mut names);
                for n in names {
                    scope.insert(n, *kind != LetKind::Const);
                }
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

fn params_scope(params: &[Param]) -> Scope {
    let mut scope = Scope::new();
    for p in params {
        scope.insert(p.name.name.clone(), true);
        if let Some(pat) = &p.pattern {
            let mut names = Vec::new();
            pattern_names(pat, &mut names);
            for n in names {
                scope.insert(n, true);
            }
        }
    }
    scope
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
                    for (n, a) in declared(std::slice::from_ref(s)) {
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
        self.scopes.push(top);
        visit::walk_module(self, m);
        self.scopes.pop();
    }

    fn visit_fn(&mut self, f: &mut FnDecl) {
        self.scopes.push(params_scope(&f.params));
        visit::walk_fn(self, f);
        self.scopes.pop();
    }

    fn visit_lambda(&mut self, l: &mut Lambda) {
        let mut scope = params_scope(&l.params);
        if let Some(n) = &l.name {
            scope.insert(n.name.clone(), true);
        }
        self.scopes.push(scope);
        visit::walk_lambda(self, l);
        self.scopes.pop();
    }

    fn visit_class(&mut self, c: &mut ClassDecl) {
        for f in &mut c.fields {
            if let Some(init) = &mut f.init {
                self.visit_expr(init);
            }
        }
        if let Some(ctor) = &mut c.ctor {
            let params: Vec<Param> = ctor.params.iter().map(|p| p.param.clone()).collect();
            self.scopes.push(params_scope(&params));
            for p in &mut ctor.params {
                self.visit_param(&mut p.param);
            }
            self.visit_block(&mut ctor.body);
            self.scopes.pop();
        }
        for m in &mut c.methods {
            for d in &mut m.decorators {
                self.visit_expr(d);
            }
            self.scopes.push(params_scope(&m.params));
            for p in &mut m.params {
                self.visit_param(p);
            }
            if let Some(body) = &mut m.body {
                self.visit_block(body);
            }
            self.scopes.pop();
        }
        for (_, b) in &mut c.static_blocks {
            self.visit_block(b);
        }
    }

    fn visit_block(&mut self, b: &mut Block) {
        self.scopes.push(declared(&b.stmts));
        visit::walk_block(self, b);
        self.scopes.pop();
    }

    fn visit_stmt(&mut self, s: &mut Stmt) {
        match &mut s.kind {
            StmtKind::For { init, .. } => {
                let scope = init
                    .as_deref()
                    .map(|i| declared(std::slice::from_ref(i)))
                    .unwrap_or_default();
                self.scopes.push(scope);
                visit::walk_stmt(self, s);
                self.scopes.pop();
            }
            StmtKind::ForIn { kind, name, .. } | StmtKind::ForOf { kind, name, .. } => {
                let mut scope = Scope::new();
                scope.insert(name.name.clone(), *kind != LetKind::Const);
                self.scopes.push(scope);
                visit::walk_stmt(self, s);
                self.scopes.pop();
            }
            StmtKind::Switch { cases, .. } => {
                let stmts: Vec<Stmt> = cases.iter().flat_map(|c| c.body.clone()).collect();
                self.scopes.push(declared(&stmts));
                visit::walk_stmt(self, s);
                self.scopes.pop();
            }
            StmtKind::Try {
                body,
                catch,
                finally,
            } => {
                self.visit_block(body);
                if let Some(c) = catch {
                    let mut scope = Scope::new();
                    if let Some((p, _)) = &c.param {
                        scope.insert(p.name.clone(), true);
                    }
                    self.scopes.push(scope);
                    self.visit_block(&mut c.body);
                    self.scopes.pop();
                }
                if let Some(f) = finally {
                    self.visit_block(f);
                }
            }
            _ => visit::walk_stmt(self, s),
        }
    }

    fn visit_expr(&mut self, e: &mut Expr) {
        if !matches!(e.kind, ExprKind::JsxElement(_)) {
            visit::walk_expr(self, e);
            return;
        }
        let span = e.span;
        let ExprKind::JsxElement(el) = std::mem::replace(&mut e.kind, ExprKind::Null) else {
            unreachable!()
        };
        let mut g = Gen { holes: Vec::new() };
        let mut text = self.element(*el, &mut g);
        if self.jsx_type {
            self.jsx_typed = true;
            text = format!("(({text}) as {HOLE}JSX.Element)");
        }
        *e = self.parse(&text, g.holes, span);
    }
}

impl Compiler<'_> {
    fn error(&mut self, message: impl Into<String>, span: Span) {
        self.diags
            .push(Diagnostic::error(CODE, message.into()).with_span(span));
    }

    fn use_helper(&mut self, name: &str) -> String {
        self.used[helper(name)] = true;
        format!("_${name}")
    }

    fn var(&self) -> String {
        let n = self.vars.get();
        self.vars.set(n + 1);
        format!("{HOLE}v{n}")
    }

    /// Whether `name` names a binding here that code may assign: not a
    /// `const`, an import or an undeclared global.
    fn assignable(&self, name: &str) -> bool {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(name).copied())
            .unwrap_or(false)
    }

    /// The binding `name` names here, if any: (whether it is the module's
    /// own top-level binding).
    fn binding(&self, name: &str) -> Option<bool> {
        let i = self.scopes.iter().rposition(|s| s.contains_key(name))?;
        Some(i == 0)
    }

    /// What tag `name` names (reporting what is wrong with it).
    fn tag(&mut self, name: &JsxName) -> Option<Tag> {
        match name {
            JsxName::Ident(id) if tsl_syntax::jsx::is_intrinsic(&id.name) => {
                let hint = self.hint(&id.name);
                self.error(
                    format!(
                        "lowercase tag <{}>: tags are PascalCase components{hint}",
                        id.name
                    ),
                    id.span,
                );
                None
            }
            JsxName::Ident(id) => {
                let name = id.name.as_str();
                match self.binding(name) {
                    Some(true) => Some(match self.primitives.get(name) {
                        Some(Compiled::Host(core)) => Tag::Host(core),
                        Some(Compiled::List) => Tag::List,
                        Some(Compiled::Component(_)) | None => Tag::Named,
                    }),
                    Some(false) => Some(Tag::Named),
                    None => match name {
                        "If" => Some(Tag::If),
                        "Each" => Some(Tag::Each),
                        _ => {
                            let hint = match self.module_of(name) {
                                Some(module) => {
                                    format!(": add `import {{ {name} }} from \"{module}\"`")
                                }
                                None => String::new(),
                            };
                            self.error(format!("<{name}> names nothing in scope{hint}"), id.span);
                            None
                        }
                    },
                }
            }
            JsxName::Member(_) => Some(Tag::Named),
            JsxName::Namespaced(n) => {
                self.error("namespaced tags are not supported", n.span);
                None
            }
            JsxName::This(s) => {
                self.error("`this` is not a component", *s);
                None
            }
        }
    }

    /// The expression naming the component of tag `name`.
    fn callee(&mut self, tag: &Tag, name: JsxName, g: &mut Gen) -> String {
        match (tag, name) {
            (Tag::List, _) => self.use_helper("list"),
            (_, JsxName::Ident(i)) => g.hole(Expr {
                span: i.span,
                kind: ExprKind::Ident(i),
            }),
            (_, JsxName::Member(e)) => g.hole(*e),
            _ => "undefined".to_owned(),
        }
    }

    /// What a lowercase `tag` likely meant.
    fn hint(&self, tag: &str) -> String {
        let wanted = pascal(tag);
        let mut names: Vec<&str> = GLOBALS.to_vec();
        for s in self.scopes.iter().rev() {
            names.extend(
                s.keys()
                    .map(String::as_str)
                    .filter(|n| n.starts_with(|c: char| c.is_ascii_uppercase())),
            );
        }
        names.extend(PRIMITIVES.iter().map(|(_, export, _)| *export));
        names.extend(self.components.iter().map(|(export, _)| export.as_str()));
        let best = names
            .iter()
            .find(|n| n.eq_ignore_ascii_case(&wanted))
            .or_else(|| names.iter().find(|n| n.starts_with(wanted.as_str())))
            .or_else(|| {
                names
                    .iter()
                    .map(|n| (distance(n, &wanted), n))
                    .filter(|(d, n)| *d <= 2.max(n.len() / 4))
                    .min_by_key(|(d, _)| *d)
                    .map(|(_, n)| n)
            });
        match best {
            Some(name) => format!(": write <{name}>{}", self.import_hint(name)),
            None => ": write the component's name (`<View>`, imported from \"nsh\")".to_owned(),
        }
    }

    fn import_hint(&self, name: &str) -> String {
        if self.binding(name).is_some() {
            return String::new();
        }
        if GLOBALS.contains(&name) {
            return " (a global: no import)".to_owned();
        }
        match self.module_of(name) {
            Some(module) => format!(" and `import {{ {name} }} from \"{module}\"`"),
            None => String::new(),
        }
    }

    fn module_of(&self, name: &str) -> Option<&str> {
        PRIMITIVES
            .iter()
            .find(|(_, export, _)| *export == name)
            .map(|(module, ..)| *module)
            .or_else(|| {
                self.components
                    .iter()
                    .find(|(export, _)| export == name)
                    .map(|(_, module)| module.as_str())
            })
    }

    /// Parses generated code, gives it `span` and moves the holes in.
    fn parse(&mut self, text: &str, holes: Vec<Expr>, span: Span) -> Expr {
        match tsl_syntax::parse_expr(self.file, text) {
            Ok(mut e) => {
                tsl_syntax::set_spans(&mut e, span);
                if self.narrowing.last() != Some(&span) {
                    self.narrowing.push(span);
                }
                let mut splice = Splice {
                    holes: holes.into_iter().map(Some).collect(),
                };
                splice.visit_expr(&mut e);
                e
            }
            Err(errors) => {
                let detail = errors
                    .iter()
                    .next()
                    .map(|d| d.message.clone())
                    .unwrap_or_default();
                self.error(
                    format!("nsh compiler: generated invalid code ({detail}): {text}"),
                    span,
                );
                Expr {
                    kind: ExprKind::Null,
                    span,
                }
            }
        }
    }

    /// An element (or fragment) as an expression.
    fn element(&mut self, el: JsxElement, g: &mut Gen) -> String {
        let Some(name) = &el.name else {
            return self.fragment(el.children, g);
        };
        match self.tag(name) {
            Some(Tag::Host(core)) => {
                if let Some(instance) = self.static_template(&el) {
                    return instance;
                }
                let mut body = String::new();
                let v = self.host(el, core, g, &mut body);
                format!("(() => {{ {body}return {v}; }})()")
            }
            Some(tag @ (Tag::Named | Tag::List)) => self.component(el, &tag, g),
            Some(Tag::If) => self.if_(el, g),
            Some(Tag::Each) => self.each(el, g),
            None => "undefined".to_owned(),
        }
    }

    /// An instance of `el`'s template when it is a static subtree worth one.
    fn static_template(&mut self, el: &JsxElement) -> Option<String> {
        let (desc, weight) = self.static_desc(el, 0)?;
        if weight < 2 {
            return None;
        }
        let next = self.templates.len();
        let index = *self.template_ids.entry(desc.clone()).or_insert(next);
        if index == next {
            self.templates.push(desc);
        }
        self.use_helper("template");
        let clone = self.use_helper("clone");
        Some(format!("{clone}({HOLE}t{index})"))
    }

    /// `el`'s description when it is a static subtree, `[tag, props,
    /// ...children]`, and its weight; `None` otherwise.
    fn static_desc(&self, el: &JsxElement, depth: u32) -> Option<(String, usize)> {
        if depth > 64 {
            return None;
        }
        let core = self.static_host(el.name.as_ref()?)?;
        let mut weight = 1;
        let mut props = Vec::new();
        let mut names: Vec<&str> = Vec::new();
        for attr in &el.attrs {
            let JsxAttr::Named { name, value, .. } = attr else {
                return None;
            };
            let name = name.name.as_str();
            if name.contains(':') || !packable(name) || names.contains(&name) {
                return None;
            }
            names.push(name);
            let value = match value {
                None => "true".to_owned(),
                Some(e) => constant(e)?,
            };
            props.push(format!("{}: {value}", key(name)));
            weight += 1;
        }
        let mut desc = format!("[{}, ", quote(core));
        if props.is_empty() {
            desc.push_str("null");
        } else {
            desc.push_str(&format!("{{ {} }}", props.join(", ")));
        }
        let shows_text = core == "text";
        for child in &el.children {
            match child {
                JsxChild::Text { raw, .. } => match clean_text(raw) {
                    None => {}
                    Some(text) if !shows_text && is_spacing(&text) => {}
                    Some(text) if shows_text => {
                        desc.push_str(", ");
                        desc.push_str(&quote(&text));
                        weight += 1;
                    }
                    Some(_) => return None,
                },
                JsxChild::Expr(Expr {
                    kind: ExprKind::JsxElement(child),
                    ..
                }) => {
                    let (child, w) = self.static_desc(child, depth + 1)?;
                    desc.push_str(", ");
                    desc.push_str(&child);
                    weight += w;
                }
                _ => return None,
            }
        }
        desc.push(']');
        Some((desc, weight))
    }

    /// The core tag of a primitive a template packs (a view or a text).
    fn static_host(&self, name: &JsxName) -> Option<&'static str> {
        let JsxName::Ident(i) = name else {
            return None;
        };
        if self.binding(&i.name) != Some(true) {
            return None;
        }
        match self.primitives.get(&i.name) {
            Some(Compiled::Host(core @ ("view" | "text"))) => Some(core),
            _ => None,
        }
    }

    /// A fragment: the array of its children.
    fn fragment(&mut self, children: Vec<JsxChild>, g: &mut Gen) -> String {
        let values = self.children(children, g, Mode::Value);
        format!("[{}]", values.join(", "))
    }

    /// An attribute's or child's expression, its own JSX compiled first.
    fn expression(&mut self, mut e: Expr) -> Expr {
        self.visit_expr(&mut e);
        e
    }

    /// A host element: its statements go to `body`; returns its variable.
    fn host(&mut self, el: JsxElement, core: &str, g: &mut Gen, body: &mut String) -> String {
        let v = self.var();
        let outer = self.host_props.take();
        self.host_props = match &el.name {
            Some(JsxName::Ident(i)) => Some(format!("Parameters<typeof {}>[0]", i.name)),
            _ => None,
        };
        let element = self.use_helper("element");
        body.push_str(&format!("const {v} = {element}({});", quote(core)));
        let has_children = el.children.iter().any(|c| match c {
            JsxChild::Text { raw, .. } => clean_text(raw).is_some(),
            _ => true,
        });
        let names: Vec<Option<String>> = el
            .attrs
            .iter()
            .map(|a| match a {
                JsxAttr::Named { name, .. } if !name.name.contains(':') => Some(name.name.clone()),
                _ => None,
            })
            .collect();
        for (i, attr) in el.attrs.into_iter().enumerate() {
            match attr {
                JsxAttr::Named { name, value, .. } => {
                    let Some(name) = self.attr_name(&name) else {
                        continue;
                    };
                    if name == "children" && has_children {
                        continue;
                    }
                    match value {
                        None => body.push_str(&self.prop(&v, &name, "true")),
                        Some(Expr {
                            kind: ExprKind::JsxElement(child),
                            ..
                        }) => {
                            let value = self.element(*child, g);
                            body.push_str(&self.prop(&v, &name, &value));
                        }
                        Some(e) => {
                            let e = self.expression(e);
                            self.host_attr(&v, &name, e, g, body);
                        }
                    }
                }
                JsxAttr::Spread(e) => {
                    let e = self.expression(e);
                    let spread = self.use_helper("spread");
                    let source = spread_source(e, g);
                    // A later attribute wins (JSX): the spread leaves its
                    // name out.
                    let mut later: Vec<&str> = names[i + 1..]
                        .iter()
                        .flatten()
                        .map(String::as_str)
                        .collect();
                    later.sort_unstable();
                    later.dedup();
                    if later.is_empty() {
                        body.push_str(&format!("{spread}({v}, {source});"));
                    } else {
                        let skip = later
                            .iter()
                            .map(|n| format!("{}: 1", quote(n)))
                            .collect::<Vec<_>>()
                            .join(", ");
                        body.push_str(&format!("{spread}({v}, {source}, {{ {skip} }});"));
                    }
                }
            }
        }
        self.host_props = outer;
        let shows_text = core == "text";
        if !shows_text {
            self.check_unshown_text(core, &el.children);
        }
        self.host_children(&v, el.children, shows_text, g, body);
        v
    }

    /// Text written in a host element other than `<Text>` is never shown:
    /// an error saying where it goes.
    fn check_unshown_text(&mut self, core: &str, children: &[JsxChild]) {
        let element = PRIMITIVES
            .iter()
            .find(|(.., c)| matches!(c, Compiled::Host(t) if *t == core))
            .map_or(core, |(_, name, _)| name);
        for child in children {
            let (text, span) = match child {
                JsxChild::Text { raw, span } => match clean_text(raw) {
                    Some(text) if !is_spacing(&text) => (text, trimmed_span(*span, raw)),
                    _ => continue,
                },
                JsxChild::Expr(e) => match &e.kind {
                    ExprKind::Str(s) => (s.clone(), e.span),
                    ExprKind::Number { value, .. } => (number(*value), e.span),
                    ExprKind::Template { quasis, exprs } if exprs.is_empty() => {
                        (quasis.concat(), e.span)
                    }
                    _ => continue,
                },
                JsxChild::Spread(_) => continue,
            };
            let text = text.trim_matches(is_jsx_whitespace);
            let shown: String = text.chars().take(24).collect();
            let more = if shown.len() < text.len() { "…" } else { "" };
            self.error(
                format!(
                    "text in <{element}> is not shown: text shows in a <Text> (`<Text>{shown}{more}</Text>`)"
                ),
                span,
            );
        }
    }

    fn attr_name(&mut self, name: &Ident) -> Option<String> {
        if name.name.contains(':') {
            self.error("namespaced props are not supported", name.span);
            return None;
        }
        Some(name.name.clone())
    }

    fn prop(&mut self, v: &str, name: &str, value: &str) -> String {
        let prop = self.use_helper("prop");
        format!("{prop}({v}, {}, {value});", quote(name))
    }

    /// The statement giving `node` to `ref={e}`; other expressions come
    /// back, to be a prop.
    #[allow(clippy::result_large_err)]
    fn ref_target(&mut self, e: Expr, node: &str, g: &mut Gen) -> Result<String, Expr> {
        let e = without_wrappers(e);
        match e.kind {
            ExprKind::Ident(id) => {
                let ref_ = self.use_helper("ref");
                let name = id.name;
                Ok(if self.assignable(&name) {
                    format!("{ref_}({name}, {node}) || ({name} = {node});")
                } else {
                    format!("{ref_}({name}, {node}, {});", quote(&name))
                })
            }
            ExprKind::Member {
                object,
                property,
                optional: false,
            } => {
                let key = quote(&property.name);
                let object = g.hole(*object);
                Ok(self.ref_field(&object, &key, node))
            }
            ExprKind::Index {
                object,
                index,
                optional: false,
            } => {
                let object = g.hole(*object);
                let key = g.hole(*index);
                Ok(self.ref_field(&object, &key, node))
            }
            kind => Err(Expr { kind, ..e }),
        }
    }

    fn ref_field(&mut self, object: &str, key: &str, node: &str) -> String {
        let ref_ = self.use_helper("ref");
        format!(
            "(({HOLE}o: any, {HOLE}k: any) => {ref_}({HOLE}o[{HOLE}k], {node}) || ({HOLE}o[{HOLE}k] = {node}))({object}, {key});"
        )
    }

    fn host_attr(&mut self, v: &str, name: &str, e: Expr, g: &mut Gen, body: &mut String) {
        if name == "ref" {
            match self.ref_target(e, v, g) {
                Ok(statement) => body.push_str(&statement),
                Err(e) => {
                    // (A function: checked against the props' `ref`, which
                    // gives its parameter the node's type.)
                    let mut hole = g.hole(e);
                    if let Some(props) = &self.host_props {
                        hole = format!("({hole} satisfies {props}[\"ref\"])");
                    }
                    body.push_str(&self.prop(v, name, &hole));
                }
            }
            return;
        }
        let dynamic = if is_event(name) {
            !is_function(&e) && !matches!(e.kind, ExprKind::Ident(_))
        } else {
            is_dynamic(&e)
        };
        let mut hole = g.hole(e);
        if let Some(props) = &self.host_props {
            hole = format!("({hole} satisfies {props}[{}])", quote(name));
        }
        if dynamic {
            let bind = self.use_helper("bindProp");
            body.push_str(&format!("{bind}({v}, {}, () => {hole});", quote(name)));
        } else {
            body.push_str(&self.prop(v, name, &hole));
        }
    }

    /// A host element's children: static ones made and appended in order,
    /// runs of dynamic ones inserted before the next static one.
    fn host_children(
        &mut self,
        v: &str,
        children: Vec<JsxChild>,
        shows_text: bool,
        g: &mut Gen,
        body: &mut String,
    ) {
        enum Item {
            Static(String),
            Dynamic(String),
        }
        let mut items = Vec::new();
        for child in children {
            match child {
                JsxChild::Text { raw, .. } => {
                    if let Some(text) = clean_text(&raw) {
                        if shows_text || !is_spacing(&text) {
                            let tv = self.var();
                            let make = self.use_helper("text");
                            body.push_str(&format!("const {tv} = {make}({});", quote(&text)));
                            items.push(Item::Static(tv));
                        }
                    }
                }
                JsxChild::Expr(Expr {
                    kind: ExprKind::JsxElement(el),
                    ..
                }) => {
                    let el = *el;
                    let Some(name) = &el.name else {
                        items.push(Item::Dynamic(self.fragment(el.children, g)));
                        continue;
                    };
                    match self.tag(name) {
                        Some(Tag::Host(core)) => {
                            let cv = match self.static_template(&el) {
                                Some(instance) => {
                                    let cv = self.var();
                                    body.push_str(&format!("const {cv} = {instance};"));
                                    cv
                                }
                                None => self.host(el, core, g, body),
                            };
                            items.push(Item::Static(cv));
                        }
                        Some(tag @ (Tag::Named | Tag::List)) => {
                            items.push(Item::Dynamic(self.component(el, &tag, g)));
                        }
                        Some(Tag::If) => items.push(Item::Dynamic(self.if_(el, g))),
                        Some(Tag::Each) => items.push(Item::Dynamic(self.each(el, g))),
                        None => {}
                    }
                }
                JsxChild::Expr(e) => {
                    let e = self.expression(e);
                    items.push(Item::Dynamic(self.value(e, g, Mode::Value)));
                }
                JsxChild::Spread(e) => {
                    self.error("spread children are not supported", e.span);
                }
            }
        }
        let append = items
            .iter()
            .any(|i| matches!(i, Item::Static(_)))
            .then(|| self.use_helper("append"));
        for item in &items {
            if let (Item::Static(cv), Some(append)) = (item, &append) {
                body.push_str(&format!("{append}({v}, {cv});"));
            }
        }
        let mut run: Vec<&str> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            if let Item::Dynamic(value) = item {
                run.push(value);
                let next_static = items[i + 1..].iter().find_map(|n| match n {
                    Item::Static(cv) => Some(cv.as_str()),
                    Item::Dynamic(_) => None,
                });
                let run_ends = !matches!(items.get(i + 1), Some(Item::Dynamic(_)));
                if run_ends {
                    let value = match run.as_slice() {
                        [one] => (*one).to_owned(),
                        many => format!("[{}]", many.join(", ")),
                    };
                    let insert = self.use_helper("insert");
                    match next_static {
                        Some(marker) => {
                            body.push_str(&format!("{insert}({v}, {value}, {marker});"))
                        }
                        None => body.push_str(&format!("{insert}({v}, {value});")),
                    }
                    run.clear();
                }
            }
        }
    }

    /// An expression as a child value: a function when it changes and the
    /// value is kept (`Mode::Value`).
    fn value(&mut self, e: Expr, g: &mut Gen, mode: Mode) -> String {
        let dynamic = mode == Mode::Value && is_dynamic(&e) && !is_function(&e);
        let hole = g.hole(e);
        if dynamic {
            format!("() => {hole}")
        } else {
            hole
        }
    }

    /// Children as values (text, elements, expressions), in order.
    fn children(&mut self, children: Vec<JsxChild>, g: &mut Gen, mode: Mode) -> Vec<String> {
        let mut values = Vec::new();
        for child in children {
            match child {
                JsxChild::Text { raw, .. } => {
                    if let Some(text) = clean_text(&raw) {
                        values.push(quote(&text));
                    }
                }
                JsxChild::Expr(Expr {
                    kind: ExprKind::JsxElement(el),
                    ..
                }) => values.push(self.element(*el, g)),
                JsxChild::Expr(e) => {
                    let e = self.expression(e);
                    values.push(self.value(e, g, mode));
                }
                JsxChild::Spread(e) => self.error("spread children are not supported", e.span),
            }
        }
        values
    }

    /// A component call with its props object.
    fn component(&mut self, mut el: JsxElement, tag: &Tag, g: &mut Gen) -> String {
        let name = el.name.take().expect("an element");
        let callee = self.callee(tag, name, g);
        let mut parts: Vec<String> = Vec::new();
        let mut props: Vec<String> = Vec::new();
        // A spread that is a function: even alone, it goes through `merge`.
        let mut function_source = false;
        for attr in el.attrs {
            match attr {
                JsxAttr::Named { name, value, .. } => {
                    let Some(name) = self.attr_name(&name) else {
                        continue;
                    };
                    let k = key(&name);
                    match value {
                        None => props.push(format!("{k}: true")),
                        Some(Expr {
                            kind: ExprKind::JsxElement(child),
                            ..
                        }) => {
                            let value = self.element(*child, g);
                            props.push(format!("get {k}() {{ return {value}; }}"));
                        }
                        Some(e) => {
                            let mut e = self.expression(e);
                            // The ref takes what the component gives.
                            if name == "ref" {
                                match self.ref_target(e, &format!("{HOLE}r"), g) {
                                    Ok(statement) => {
                                        props.push(format!("ref({HOLE}r) {{ {statement} }}"));
                                        continue;
                                    }
                                    Err(other) => e = other,
                                }
                            }
                            let dynamic = is_dynamic(&e);
                            let hole = g.hole(e);
                            props.push(if dynamic {
                                format!("get {k}() {{ return {hole}; }}")
                            } else {
                                format!("{k}: {hole}")
                            });
                        }
                    }
                }
                JsxAttr::Spread(e) => {
                    let e = self.expression(e);
                    if !props.is_empty() {
                        parts.push(format!("{{ {} }}", props.join(", ")));
                        props.clear();
                    }
                    function_source |= is_dynamic(&e);
                    parts.push(spread_source(e, g));
                }
            }
        }
        // A lone child is read through the getter alone; among siblings an
        // expression that changes is a function of its own.
        let mode = if child_count(&el.children) > 1 {
            Mode::Value
        } else {
            Mode::Getter
        };
        let values = self.children(el.children, g, mode);
        if !values.is_empty() {
            let value = match values.as_slice() {
                [one] => one.clone(),
                many => format!("[{}]", many.join(", ")),
            };
            props.push(format!("get children() {{ return {value}; }}"));
        }
        // No props: the component as it is (it may take no parameter).
        if props.is_empty() && parts.is_empty() {
            let bare = self.use_helper("bare");
            return format!("{bare}({callee})");
        }
        if !props.is_empty() {
            parts.push(format!("{{ {} }}", props.join(", ")));
        }
        // The component called directly (in a function the helper runs
        // untracked), so a generic one's type arguments are inferred from
        // the props; with spreads, by `merge`, which takes the component
        // first (its props type is then the literal parts').
        let component = self.use_helper("component");
        if parts.len() == 1 && !function_source {
            let props = parts.pop().expect("one");
            return format!("{component}(() => {callee}({props}))");
        }
        let merge = self.use_helper("merge");
        format!("{component}(() => {merge}({callee}, {}))", parts.join(", "))
    }

    /// The attributes of a control flow element, by name.
    fn flow_attrs(
        &mut self,
        el_name: &str,
        attrs: Vec<JsxAttr>,
        allowed: &[&str],
        g: &mut Gen,
    ) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for attr in attrs {
            match attr {
                JsxAttr::Named { name, value, span } => {
                    let Some(name) = self.attr_name(&name) else {
                        continue;
                    };
                    if !allowed.contains(&name.as_str()) {
                        self.error(
                            format!(
                                "<{el_name}> takes {}, not `{name}`",
                                allowed
                                    .iter()
                                    .map(|a| format!("`{a}`"))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                            span,
                        );
                        continue;
                    }
                    let value = match value {
                        None => "true".to_owned(),
                        Some(Expr {
                            kind: ExprKind::JsxElement(child),
                            ..
                        }) => self.element(*child, g),
                        Some(e) => {
                            // `<If>`'s `else` is a branch, kept as a child
                            // expression is.
                            let e = self.expression(e);
                            if name == "else" {
                                self.value(e, g, Mode::Value)
                            } else {
                                g.hole(e)
                            }
                        }
                    };
                    out.push((name, value));
                }
                JsxAttr::Spread(e) => {
                    self.error(format!("<{el_name}> takes no spread props"), e.span);
                }
            }
        }
        out
    }

    /// `<If when={c} else={…}>…</If>`.
    fn if_(&mut self, el: JsxElement, g: &mut Gen) -> String {
        let span = el.span;
        let attrs = self.flow_attrs("If", el.attrs, &["when", "else"], g);
        let get = |name: &str| {
            attrs
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
        };
        let Some(when) = get("when") else {
            self.error("<If> needs `when`", span);
            return "undefined".to_owned();
        };
        // `{(user) => …}`: the child is called with an accessor of `when`'s
        // value, which keeps the branch's last truthy value (`condWith<T>`:
        // the accessor is typed `() => NonNullable<T>` from `when`).
        if lone_function_child(&el.children) {
            let mut render = String::new();
            for child in el.children {
                if let JsxChild::Expr(e) = child {
                    let e = self.expression(e);
                    render = g.hole(e);
                }
            }
            let cond_with = self.use_helper("condWith");
            return match get("else") {
                Some(otherwise) => {
                    format!("{cond_with}(() => {when}, {render}, () => {otherwise})")
                }
                None => format!("{cond_with}(() => {when}, {render})"),
            };
        }
        let cond = self.use_helper("cond");
        let values = self.children(el.children, g, Mode::Value);
        let then = match values.as_slice() {
            [] => "undefined".to_owned(),
            [one] => one.clone(),
            many => format!("[{}]", many.join(", ")),
        };
        match get("else") {
            Some(otherwise) => format!("{cond}(() => {when}, () => {then}, () => {otherwise})"),
            None => format!("{cond}(() => {when}, () => {then})"),
        }
    }

    /// `<Each of={items} key={(item) => item.id}>{(item, index) => …}</Each>`.
    fn each(&mut self, el: JsxElement, g: &mut Gen) -> String {
        let span = el.span;
        let attrs = self.flow_attrs("Each", el.attrs, &["of", "key"], g);
        let get = |name: &str| {
            attrs
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
        };
        let Some(of) = get("of") else {
            self.error("<Each> needs `of`", span);
            return "undefined".to_owned();
        };
        const ONE_CHILD: &str =
            "<Each> takes one child: a function rendering an item, `{(item, index) => …}`";
        let mut render = None;
        for child in el.children {
            match child {
                blank if is_blank_child(&blank) => {}
                JsxChild::Expr(e)
                    if render.is_none() && !matches!(e.kind, ExprKind::JsxElement(_)) =>
                {
                    let e = self.expression(e);
                    render = Some(g.hole(e));
                }
                other => {
                    let at = match &other {
                        JsxChild::Text { span, .. } => *span,
                        JsxChild::Expr(e) | JsxChild::Spread(e) => e.span,
                    };
                    self.error(ONE_CHILD, at);
                    return "undefined".to_owned();
                }
            }
        }
        let Some(render) = render else {
            self.error(ONE_CHILD, span);
            return "undefined".to_owned();
        };
        let each = self.use_helper("each");
        match get("key") {
            Some(key) => format!("{each}(() => {of}, {render}, {key})"),
            None => format!("{each}(() => {of}, {render})"),
        }
    }
}

/// What a spread (`{...e}`) passes to `merge` or `spread`: `e`, or
/// `() => e` when it may change.
fn spread_source(e: Expr, g: &mut Gen) -> String {
    let dynamic = is_dynamic(&e);
    let hole = g.hole(e);
    if dynamic {
        format!("() => {hole}")
    } else {
        hole
    }
}

/// Whether `children` are one function written in place, whitespace aside.
fn lone_function_child(children: &[JsxChild]) -> bool {
    let mut meaningful = children.iter().filter(|c| !is_blank_child(c));
    match (meaningful.next(), meaningful.next()) {
        (Some(JsxChild::Expr(e)), None) => is_function(e),
        _ => false,
    }
}

/// Whitespace text: a child that renders nothing.
fn is_blank_child(child: &JsxChild) -> bool {
    matches!(child, JsxChild::Text { raw, .. } if clean_text(raw).is_none())
}

/// Moves the holes into generated code.
struct Splice {
    holes: Vec<Option<Expr>>,
}

impl VisitMut for Splice {
    fn visit_expr(&mut self, e: &mut Expr) {
        if let ExprKind::Ident(id) = &e.kind {
            if let Some(hole) = id
                .name
                .strip_prefix(HOLE)
                .and_then(|n| n.parse::<usize>().ok())
                .and_then(|i| self.holes.get_mut(i))
                .and_then(Option::take)
            {
                *e = hole;
                return;
            }
        }
        visit::walk_expr(self, e);
    }
}
