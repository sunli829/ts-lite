//! Parsing for ts-lite.
//!
//! [`parse`] runs the oxc parser and lowers its AST into the ts-lite
//! [`ast`], reporting syntax errors and unsupported features as
//! diagnostics.

pub mod ast;
pub mod expando;
pub mod jsx;
mod lower;
pub mod visit;

pub use lower::jsx_text;
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_span::SourceType;
use tsl_diagnostics::{codes, Diagnostic, Diagnostics, FileId, Span};
use visit::VisitMut;

/// Parses a module imported by another one: its declarations are placed in
/// the namespace `ns` (e.g. `#m1`).
pub fn parse_in(file: FileId, text: &str, ns: &str) -> (ast::Module, Diagnostics) {
    parse_file(file, "", text, ns, None)
}

/// Parses the file at `path` like [`parse_in`]; a declaration file
/// (`.d.ts`) has only ambient declarations, and a `.tsx` file has JSX,
/// whose element type comes from `jsx_import_source` (tsconfig
/// `jsxImportSource`) if given.
pub fn parse_file(
    file: FileId,
    path: &str,
    text: &str,
    ns: &str,
    jsx_import_source: Option<&str>,
) -> (ast::Module, Diagnostics) {
    parse_file_with(file, path, text, ns, jsx_import_source, &[])
}

/// A transform of the embedder (registered with the driver's `Project`),
/// run on each source file's AST after it is parsed, before the default
/// JSX transform ([`jsx::desugar`]) compiles the JSX elements it leaves —
/// as nsh compiles JSX to calls of its renderer. It may build nodes with
/// [`parse_expr`] / [`parse_in`] and [`set_spans`]; [`visit::VisitMut`]
/// walks a module.
pub trait SyntaxTransform: Send + Sync {
    /// Transforms `module`, parsed from the file at `path` whose text is
    /// `text`; returns the diagnostics (errors stop the compilation).
    fn transform(&self, path: &str, text: &str, module: &mut ast::Module) -> Diagnostics;
}

/// Parses like [`parse_file`], then runs `transforms` on the module (see
/// [`SyntaxTransform`]).
pub fn parse_file_with(
    file: FileId,
    path: &str,
    text: &str,
    ns: &str,
    jsx_import_source: Option<&str>,
    transforms: &[std::sync::Arc<dyn SyntaxTransform>],
) -> (ast::Module, Diagnostics) {
    let (mut module, mut diags) = parse_only(file, path, text, ns, jsx_import_source);
    if diags.has_errors() {
        return (module, diags);
    }
    for t in transforms {
        diags.extend(t.transform(path, text, &mut module));
        if diags.has_errors() {
            return (module, diags);
        }
    }
    if path.ends_with(".tsx") {
        diags.extend(jsx::desugar(&mut module));
    }
    expando::rewrite(&mut module);
    (module, diags)
}

/// Parses `text` as one expression (TSX syntax, JSX left as written) of
/// `file`, for a [`SyntaxTransform`] building nodes: its spans are offsets
/// in `text` (shifted by one), to be replaced with [`set_spans`].
pub fn parse_expr(file: FileId, text: &str) -> Result<ast::Expr, Diagnostics> {
    let (m, diags) = parse_only(file, "#snippet.tsx", &format!("({text});"), "", None);
    if diags.has_errors() {
        return Err(diags);
    }
    match m.items.into_iter().next() {
        Some(ast::Item::Stmt(ast::Stmt {
            kind: ast::StmtKind::Expr(e),
            ..
        })) => Ok(e),
        _ => {
            let mut d = Diagnostics::new();
            d.push(Diagnostic::error(
                codes::SYNTAX,
                format!("not an expression: {text}"),
            ));
            Err(d)
        }
    }
}

/// Gives every node of `e` (expressions, statements, names, functions)
/// the span `span`: for nodes a [`SyntaxTransform`] made, whose errors
/// then point at the code they were made for.
pub fn set_spans(e: &mut ast::Expr, span: Span) {
    SetSpans(span).visit_expr(e);
}

struct SetSpans(Span);

impl visit::VisitMut for SetSpans {
    fn visit_expr(&mut self, e: &mut ast::Expr) {
        e.span = self.0;
        match &mut e.kind {
            ast::ExprKind::Ident(i)
            | ast::ExprKind::Member { property: i, .. }
            | ast::ExprKind::InstanceOf { class: i, .. } => i.span = self.0,
            ast::ExprKind::Object(props) => {
                for (k, _) in props {
                    k.span = self.0;
                }
            }
            ast::ExprKind::ObjectComputed(entries) => {
                for entry in entries {
                    if let ast::ObjEntry::Named(k, _) = entry {
                        k.span = self.0;
                    }
                }
            }
            ast::ExprKind::JsxElement(el) => {
                el.span = self.0;
                el.type_args.iter_mut().for_each(|t| type_spans(t, self.0));
                type_spans(&mut el.elem_ty, self.0);
            }
            ast::ExprKind::As { ty, .. }
            | ast::ExprKind::Satisfies { ty, .. }
            | ast::ExprKind::Jsx(_, ty) => type_spans(ty, self.0),
            ast::ExprKind::Instantiation { type_args, .. }
            | ast::ExprKind::Call { type_args, .. }
            | ast::ExprKind::NewExpr { type_args, .. } => {
                type_args.iter_mut().for_each(|t| type_spans(t, self.0))
            }
            ast::ExprKind::New {
                class, type_args, ..
            } => {
                class.span = self.0;
                type_args.iter_mut().for_each(|t| type_spans(t, self.0));
            }
            ast::ExprKind::Mapped { param, as_name, .. } => {
                param.span = self.0;
                if let Some(t) = as_name {
                    type_spans(t, self.0);
                }
            }
            _ => {}
        }
        visit::walk_expr(self, e);
    }
    fn visit_lambda(&mut self, l: &mut ast::Lambda) {
        l.span = self.0;
        if let Some(n) = &mut l.name {
            n.span = self.0;
        }
        if let Some(t) = &mut l.ret {
            type_spans(t, self.0);
        }
        visit::walk_lambda(self, l);
    }
    fn visit_param(&mut self, p: &mut ast::Param) {
        p.span = self.0;
        p.name.span = self.0;
        if let Some(t) = &mut p.ty {
            type_spans(t, self.0);
        }
        visit::walk_param(self, p);
    }
    fn visit_block(&mut self, b: &mut ast::Block) {
        b.span = self.0;
        visit::walk_block(self, b);
    }
    fn visit_stmt(&mut self, s: &mut ast::Stmt) {
        s.span = self.0;
        match &mut s.kind {
            ast::StmtKind::Let { name, ty, .. } | ast::StmtKind::Using { name, ty, .. } => {
                name.span = self.0;
                if let Some(t) = ty {
                    type_spans(t, self.0);
                }
            }
            ast::StmtKind::LetPattern { ty: Some(t), .. } => type_spans(t, self.0),
            _ => {}
        }
        visit::walk_stmt(self, s);
    }
}

/// Gives a type expression and everything in it `span` (see [`set_spans`]).
fn type_spans(t: &mut ast::TypeExpr, span: Span) {
    use ast::TypeExpr as T;
    let all = |ts: &mut Vec<ast::TypeExpr>| ts.iter_mut().for_each(|t| type_spans(t, span));
    let params = |ps: &mut Vec<ast::TypeParam>| {
        for p in ps {
            p.name.span = span;
            for t in p.constraint.iter_mut().chain(p.default.iter_mut()) {
                type_spans(t, span);
            }
        }
    };
    let sig_params = |ps: &mut Vec<ast::Param>| {
        for p in ps {
            p.span = span;
            p.name.span = span;
            if let Some(t) = &mut p.ty {
                type_spans(t, span);
            }
        }
    };
    match t {
        T::Named(id) | T::TypeOf(id) => id.span = span,
        T::Array(e, s) | T::ReadonlyArray(e, s) | T::KeyOf(e, s) => {
            *s = span;
            type_spans(e, span);
        }
        T::Generic {
            name,
            args,
            span: s,
        }
        | T::TypeOfGeneric {
            name,
            args,
            span: s,
        } => {
            name.span = span;
            *s = span;
            all(args);
        }
        T::Object(members, s) => {
            *s = span;
            for m in members {
                match m {
                    ast::MemberSig::Property { name, ty, .. } => {
                        name.span = span;
                        type_spans(ty, span);
                    }
                    ast::MemberSig::Method {
                        name,
                        type_params,
                        params: ps,
                        ret,
                    } => {
                        name.span = span;
                        params(type_params);
                        sig_params(ps);
                        type_spans(ret, span);
                    }
                    ast::MemberSig::Ctor {
                        params: ps,
                        ret,
                        span: s,
                    } => {
                        *s = span;
                        sig_params(ps);
                        type_spans(ret, span);
                    }
                }
            }
        }
        T::Union(ts, s) | T::Intersection(ts, s) => {
            *s = span;
            all(ts);
        }
        T::Func {
            type_params,
            params: ps,
            ret,
            span: s,
            ..
        } => {
            *s = span;
            params(type_params);
            all(ps);
            type_spans(ret, span);
        }
        T::Ctor {
            params: ps,
            ret,
            span: s,
            ..
        } => {
            *s = span;
            all(ps);
            type_spans(ret, span);
        }
        T::Literal(_, s) | T::Internal(_, s) => *s = span,
        T::Tuple(elems, s) => {
            *s = span;
            for e in elems {
                match e {
                    ast::TupleElem::Required(t)
                    | ast::TupleElem::Optional(t)
                    | ast::TupleElem::Rest(t) => type_spans(t, span),
                }
            }
        }
        T::Index {
            object,
            index,
            span: s,
        } => {
            *s = span;
            type_spans(object, span);
            type_spans(index, span);
        }
        T::Conditional {
            check,
            extends,
            then,
            else_,
            span: s,
        } => {
            *s = span;
            for t in [check, extends, then, else_] {
                type_spans(t, span);
            }
        }
        T::Mapped {
            param,
            keys,
            as_name,
            value,
            span: s,
            ..
        } => {
            *s = span;
            param.span = span;
            type_spans(keys, span);
            if let Some(t) = as_name {
                type_spans(t, span);
            }
            type_spans(value, span);
        }
        T::TemplateLiteral { types, span: s, .. } => {
            *s = span;
            all(types);
        }
        T::Infer {
            name,
            constraint,
            span: s,
        } => {
            *s = span;
            name.span = span;
            if let Some(t) = constraint {
                type_spans(t, span);
            }
        }
        T::Predicate(p) => {
            p.span = span;
            p.param.span = span;
            if let Some(t) = &mut p.ty {
                type_spans(t, span);
            }
        }
    }
}

/// Parses and lowers a file, its JSX left as written.
fn parse_only(
    file: FileId,
    path: &str,
    text: &str,
    ns: &str,
    jsx_import_source: Option<&str>,
) -> (ast::Module, Diagnostics) {
    let allocator = Allocator::default();
    let options = parse_options();
    let (src, mapped_keyof) = mapped_rewrites(text);
    let text = src.as_str();
    let source_type = if path.ends_with(".d.ts") {
        SourceType::d_ts()
    } else if path.ends_with(".tsx") {
        SourceType::tsx()
    } else {
        SourceType::ts()
    };
    let ret = Parser::new(&allocator, text, source_type)
        .with_options(options)
        .parse();
    let mut diags = syntax_errors(file, ret.diagnostics.into_vec());
    if diags.has_errors() {
        return (ast::Module::empty(file), diags);
    }
    let mut lowerer = lower::Lowerer::new(file);
    lowerer.ambient_file = path.ends_with(".d.ts");
    lowerer.module_url = module_url(path);
    lowerer.jsx_import_source = jsx_import_source.map(str::to_string);
    lowerer.mapped_keyof = mapped_keyof;
    lowerer.enter_module_ns(ns);
    let module = lowerer.module(&ret.program);
    diags.extend(lowerer.diags);
    (module, diags)
}

/// The `file:` URL of a module's path (`import.meta.url`).
fn module_url(path: &str) -> String {
    let p = path.replace('\\', "/");
    if p.starts_with('/') {
        format!("file://{p}")
    } else if p.as_bytes().get(1) == Some(&b':') {
        format!("file:///{p}")
    } else {
        p
    }
}

/// oxc's syntax errors as diagnostics of `file`.
fn syntax_errors(file: FileId, errors: Vec<oxc_diagnostics::OxcDiagnostic>) -> Diagnostics {
    let mut diags = Diagnostics::new();
    for err in errors {
        let mut d = Diagnostic::error(codes::SYNTAX, err.message.to_string());
        if let Some(label) = err.labels.first() {
            let start = label.offset();
            d = d.with_span(Span::new(file, start, start + label.len()));
        }
        if let Some(help) = &err.help {
            d = d.with_help(help.to_string());
        }
        diags.push(d);
    }
    diags
}

fn parse_options() -> oxc_parser::ParseOptions {
    oxc_parser::ParseOptions {
        // Regular expression literals are validated (C6b).
        parse_regular_expression: true,
        ..Default::default()
    }
}

/// The offset of the first syntax error oxc reports for `src`.
fn first_error(src: &str, options: oxc_parser::ParseOptions) -> Option<u32> {
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, src, SourceType::ts())
        .with_options(options)
        .parse();
    ret.diagnostics
        .iter()
        .map(|e| e.labels.first().map_or(0, |l| l.offset()))
        .min()
}

/// Value-level mapped expressions `{ [P in keyof x]: e }` are not
/// JavaScript, so oxc rejects them. Each `keyof` that causes a syntax
/// error right after `[P in` is replaced by `void ` (same length, so spans
/// stay put), which parses as `P in void x`; the lowerer turns that back
/// into a mapped expression by the recorded offsets. A rewrite is kept only
/// if it moves the first error forward, so mapped types and unrelated
/// errors are untouched.
pub fn mapped_rewrites(text: &str) -> (String, Vec<u32>) {
    let options = parse_options();
    let mut src = text.to_string();
    let mut offsets = Vec::new();
    if !text.contains("keyof") {
        return (src, offsets);
    }
    let mut err = first_error(&src, options);
    while let Some(off) = err {
        let Some(kp) = keyof_before(&src, off as usize, &offsets) else {
            break;
        };
        let mut next = src.clone();
        next.replace_range(kp..kp + 5, "void ");
        let next_err = first_error(&next, options);
        if next_err.is_some_and(|e| e <= off) {
            break;
        }
        src = next;
        offsets.push(kp as u32);
        err = next_err;
    }
    (src, offsets)
}

/// The last `keyof` before `limit` that follows `[ident in`.
fn keyof_before(src: &str, limit: usize, done: &[u32]) -> Option<usize> {
    let b = src.as_bytes();
    let mut best = None;
    let mut from = 0;
    while let Some(i) = src[from..].find("keyof") {
        let kp = from + i;
        from = kp + 5;
        if kp >= limit {
            break;
        }
        if done.contains(&(kp as u32))
            || b.get(kp + 5)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
        {
            continue;
        }
        // Walk back over `in`, the parameter name and `[`.
        let mut j = kp;
        let skip_ws = |j: &mut usize| {
            while *j > 0 && b[*j - 1].is_ascii_whitespace() {
                *j -= 1;
            }
        };
        skip_ws(&mut j);
        if j < 2 || &b[j - 2..j] != b"in" {
            continue;
        }
        j -= 2;
        let name_end = j;
        skip_ws(&mut j);
        if j == name_end {
            continue;
        }
        let e = j;
        while j > 0 && (b[j - 1].is_ascii_alphanumeric() || b[j - 1] == b'_' || b[j - 1] == b'$') {
            j -= 1;
        }
        if j == e {
            continue;
        }
        skip_ws(&mut j);
        if j == 0 || b[j - 1] != b'[' {
            continue;
        }
        best = Some(kp);
    }
    best
}

/// Parses one TypeScript module.
///
/// Returns the module (possibly partial) together with all diagnostics.
/// Callers must check [`Diagnostics::has_errors`] before using the result.
pub fn parse(file: FileId, text: &str) -> (ast::Module, Diagnostics) {
    parse_in(file, text, "")
}

/// Parses a declaration file: global `declare function`s and
/// `declare module "name" { export function ... }` blocks.
pub fn parse_declarations(file: FileId, text: &str) -> (Vec<ast::Declared>, Diagnostics) {
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, text, SourceType::d_ts()).parse();
    let mut diags = syntax_errors(file, ret.diagnostics.into_vec());
    if diags.has_errors() {
        return (Vec::new(), diags);
    }
    let mut lowerer = lower::Lowerer::new(file);
    let decls = lowerer.declarations(&ret.program);
    diags.extend(lowerer.diags);
    (decls, diags)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes_of(src: &str) -> Vec<&'static str> {
        let (_, diags) = parse(FileId(0), src);
        diags.iter().map(|d| d.code).collect()
    }

    #[test]
    fn parses_function_and_statements() {
        let (m, diags) = parse(
            FileId(0),
            "export function fib(n: number): number { if (n < 2) { return n; } return fib(n - 1) \
             + fib(n - 2); }\nlet x = fib(10);",
        );
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(m.items.len(), 2);
        let ast::Item::Function(f) = &m.items[0] else {
            panic!("expected function")
        };
        assert!(f.exported);
        assert_eq!(f.name.name, "fib");
        assert_eq!(f.params.len(), 1);
    }

    #[test]
    fn integer_literals_are_marked() {
        let (m, _) = parse(
            FileId(0),
            "let a = 3; let b = 3.0; let c = 1e3; let d = 0xff;",
        );
        let ints: Vec<bool> = m
            .items
            .iter()
            .map(|i| match i {
                ast::Item::Stmt(ast::Stmt {
                    kind:
                        ast::StmtKind::Let {
                            init:
                                Some(ast::Expr {
                                    kind: ast::ExprKind::Number { is_int, .. },
                                    ..
                                }),
                            ..
                        },
                    ..
                }) => *is_int,
                _ => panic!("unexpected item"),
            })
            .collect();
        assert_eq!(ints, vec![true, false, false, true]);
    }

    #[test]
    fn reports_syntax_errors() {
        assert_eq!(codes_of("let = ;"), vec![codes::SYNTAX]);
    }

    #[test]
    fn rejects_unsupported_features() {
        assert_eq!(codes_of("eval('1');"), vec![codes::EVAL]);
        assert_eq!(
            codes_of("let f = new Function('return 1');"),
            vec![codes::NEW_FUNCTION]
        );
        assert_eq!(
            codes_of("function f(a: number) { return arguments; }"),
            vec![codes::ARGUMENTS]
        );
        assert_eq!(codes_of("A.prototype.m = 1;"), vec![codes::PROTOTYPE]);
        assert_eq!(
            codes_of("Object.setPrototypeOf(a, b);"),
            vec![codes::PROTOTYPE]
        );
        assert_eq!(
            codes_of("let p = new Proxy(a, b);"),
            vec![codes::REFLECTION]
        );
        assert_eq!(
            codes_of("let k = Reflect.ownKeys;"),
            vec![codes::REFLECTION]
        );
        assert_eq!(codes_of("@dec class A {}"), vec![codes::DECORATOR]);
    }

    #[test]
    fn reports_not_implemented_features() {
        assert!(codes_of("const f = <T>(x: T): T => x;").is_empty());
        assert!(codes_of("type F = <T>(x: T) => T;").is_empty());
        assert_eq!(
            codes_of("class C { [k: string]: number; }"),
            vec![codes::NOT_IMPLEMENTED]
        );
    }
}
