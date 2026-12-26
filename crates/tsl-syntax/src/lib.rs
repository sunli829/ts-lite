//! Parsing for ts-lite.
//!
//! [`parse`] runs the oxc parser and lowers its AST into the ts-lite
//! [`ast`], reporting syntax errors and unsupported features as
//! diagnostics.

pub mod ast;
pub mod expando;
pub mod jsx;
mod lower;
mod mapped;
mod spans;
pub mod visit;

pub use jsx::jsx_text;
pub use mapped::mapped_rewrites;
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_span::SourceType;
pub use spans::set_spans;
use tsl_diagnostics::{codes, Diagnostic, Diagnostics, FileId, Span};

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

/// The syntax of the file at `path`, by its extension.
pub fn source_type(path: &str) -> SourceType {
    if path.ends_with(".d.ts") {
        SourceType::d_ts()
    } else if path.ends_with(".tsx") {
        SourceType::tsx()
    } else {
        SourceType::ts()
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
    let (src, mapped_keyof) = mapped_rewrites(path, text);
    let text = src.as_str();
    let ret = Parser::new(&allocator, text, source_type(path))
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
