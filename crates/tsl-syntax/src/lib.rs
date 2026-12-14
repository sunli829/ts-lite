//! Parsing for ts-lite.
//!
//! [`parse`] runs the oxc parser and lowers its AST into the ts-lite
//! [`ast`], reporting syntax errors and unsupported features as
//! diagnostics.

pub mod ast;
mod lower;

use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_span::SourceType;
use tsl_diagnostics::{codes, Diagnostic, Diagnostics, FileId, Span};

/// Parses one TypeScript module.
///
/// Returns the module (possibly partial) together with all diagnostics.
/// Callers must check [`Diagnostics::has_errors`] before using the result.
/// Parses a module imported by another one: its declarations are placed in
/// the namespace `ns` (e.g. `#m1`).
pub fn parse_in(file: FileId, text: &str, ns: &str) -> (ast::Module, Diagnostics) {
    let allocator = Allocator::default();
    // Regular expression literals are validated (C6b).
    let options = oxc_parser::ParseOptions {
        parse_regular_expression: true,
        ..Default::default()
    };
    let ret = Parser::new(&allocator, text, SourceType::ts())
        .with_options(options)
        .parse();
    let mut diags = Diagnostics::new();
    for err in ret.diagnostics.into_vec() {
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
    if diags.has_errors() {
        return (
            ast::Module {
                file,
                items: Vec::new(),
                namespaces: Vec::new(),
                stmt_ns: Vec::new(),
                ns_exports: Vec::new(),
                default_exports: Vec::new(),
                prelude_files: Vec::new(),
                virtual_modules: Vec::new(),
            },
            diags,
        );
    }
    let mut lowerer = lower::Lowerer::new(file);
    lowerer.enter_module_ns(ns);
    let module = lowerer.module(&ret.program);
    diags.extend(lowerer.diags);
    (module, diags)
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
    let mut diags = Diagnostics::new();
    for err in ret.diagnostics.into_vec() {
        let mut d = Diagnostic::error(codes::SYNTAX, err.message.to_string());
        if let Some(label) = err.labels.first() {
            let start = label.offset();
            d = d.with_span(Span::new(file, start, start + label.len()));
        }
        diags.push(d);
    }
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
