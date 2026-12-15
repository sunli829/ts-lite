use tsl_diagnostics::{codes, FileId};
use tsl_hir::{HostSig, Ty};

use super::*;

fn check_src(src: &str) -> (hir::Program, Diagnostics) {
    let (module, diags) = tsl_syntax::parse(FileId(0), src);
    assert!(!diags.has_errors(), "parse errors: {diags:?}");
    let hosts = [HostSig {
        module: None,
        kind: tsl_hir::HostKind::Function,
        name: "print".into(),
        params: vec![Ty::Str],
        ret: Ty::Void,
        allowed_importers: None,
        prim: None,
    }];
    check(&module, &hosts)
}

fn codes_of(src: &str) -> Vec<&'static str> {
    check_src(src).1.iter().map(|d| d.code).collect()
}

fn ok(src: &str) -> hir::Program {
    let (p, d) = check_src(src);
    assert!(d.is_empty(), "unexpected diagnostics: {d:#?}");
    p
}

#[test]
fn infers_return_types() {
    let p = ok("function f(a: number) { return a * 2; }\nfunction g() { return f(1) > 1; }");
    assert_eq!(p.funcs[0].ret, Ty::F64);
    assert_eq!(p.funcs[1].ret, Ty::Bool);
}

#[test]
fn literals_take_type_from_context() {
    let p = ok("function f(a: i32): i32 { return a + 1; }\nlet x: i64 = -5;\nlet y: u8 = 255;");
    assert_eq!(p.funcs[0].ret, Ty::I32);
    assert_eq!(p.globals[0].ty, Ty::I64);
    assert_eq!(p.globals[1].ty, Ty::U8);
}

#[test]
fn only_lossless_widening_is_implicit() {
    ok("function f(a: i32): number { return a; }");
    ok("function f(a: i32, b: number): number { return a + b; }");
    assert_eq!(
        codes_of("function f(a: number): i32 { return a; }"),
        vec![codes::TYPE_MISMATCH]
    );
    assert_eq!(
        codes_of("function f(a: i64, b: number) { return a + b; }"),
        vec![codes::BAD_OPERANDS]
    );
    ok("function f(a: number): i32 { return i32(a); }");
}

#[test]
fn literal_range_is_checked() {
    assert_eq!(codes_of("let x: u8 = 256;"), vec![codes::LITERAL_RANGE]);
    assert_eq!(
        codes_of("let x: i32 = 2147483648;"),
        vec![codes::LITERAL_RANGE]
    );
    ok("let x: i32 = -2147483648;");
    assert_eq!(codes_of("let x: i32 = 1.5;"), vec![codes::TYPE_MISMATCH]);
}

#[test]
fn string_concatenation_formats_values() {
    ok("let s = 'n = ' + 1 + true;\nprint(s);\nprint(`x${1}y`);");
}

#[test]
fn reports_const_assignment_and_unknown_names() {
    assert_eq!(codes_of("const a = 1; a = 2;"), vec![codes::ASSIGN_CONST]);
    assert_eq!(codes_of("let a = b;"), vec![codes::UNRESOLVED_NAME]);
    assert_eq!(codes_of("let a: foo = 1;"), vec![codes::UNKNOWN_TYPE]);
}

#[test]
fn reports_missing_return_and_infers_recursion() {
    assert_eq!(
        codes_of("function f(a: number): number { if (a > 0) { return 1; } }"),
        vec![codes::MISSING_RETURN]
    );
    // Recursion infers the type from the other `return`s (C5a).
    ok("function f(a: number) { return a > 0 ? f(a - 1) : 0; }");
    assert_eq!(
        codes_of("function f(a: number) { return f(a - 1); }"),
        vec![codes::NEEDS_RETURN_TYPE]
    );
    ok("function f(a: number): number { while (true) { return a; } }");
}

#[test]
fn reports_bad_calls() {
    assert_eq!(
        codes_of("print(1, 2);"),
        vec![codes::ARG_COUNT, codes::TYPE_MISMATCH]
    );
    assert_eq!(codes_of("function f(a) { }"), vec![codes::IMPLICIT_ANY]);
}

#[test]
fn checks_loops_and_labels() {
    ok(
        "outer: for (let i = 0; i < 3; i++) { for (let j = 0; j < 3; j++) { if (j == 1) { \
        continue outer; } if (i == 2) { break outer; } } }",
    );
    assert_eq!(codes_of("break;"), vec![codes::BAD_JUMP]);
    assert_eq!(codes_of("a: { continue a; }"), vec![codes::BAD_JUMP]);
}

#[test]
fn rejects_use_before_declaration_at_top_level() {
    assert_eq!(
        codes_of("let a = b; let b = 1;"),
        vec![codes::UNINITIALIZED]
    );
}

#[test]
fn reports_infinite_generic_instantiation_recursion() {
    // Polymorphic recursive generic function constructing infinitely growing
    // type arguments.
    assert!(codes_of(
        "function f<T>(x: T, n: i32): i32 { if (n <= 0) { return 0; } return f([x], n - 1); }\n\
         f<i32>(1, 3);"
    )
    .contains(&codes::GENERIC_RECURSION));

    // Divergent generic class method signature.
    assert!(codes_of(
        "class Box<T> { wrap(): Box<Box<T>> { return new Box<Box<T>>(); } }\n\
         let b = new Box<i32>();"
    )
    .contains(&codes::GENERIC_RECURSION));

    // Divergent generic interface.
    assert!(codes_of(
        "interface Rec<T> { next(): Rec<T[]>; }\n\
         function g(r: Rec<i32>): void {}"
    )
    .contains(&codes::GENERIC_RECURSION));

    // Direct circular & divergent generic type aliases.
    assert!(
        codes_of("type Loop<T> = Loop<T>;\nlet x: Loop<i32>;").contains(&codes::GENERIC_RECURSION)
    );
    assert!(codes_of("type Grow<T> = Grow<T[]>;\nlet x: Grow<i32>;")
        .contains(&codes::GENERIC_RECURSION));

    // Divergent generic method on a class.
    assert!(codes_of(
        "class C { m<T>(x: T, n: i32): i32 { if (n <= 0) { return 0; } return this.m([x], n - 1); } }\n\
         new C().m<i32>(1, 3);"
    )
    .contains(&codes::GENERIC_RECURSION));

    // Finite self-referential generic classes and non-diverging recursive
    // functions still work.
    ok(
        "class Node<T> { value: T; next: Node<T> | null; constructor(v: T) { this.value = v; this.next = null; } }\n\
         let head = new Node<i32>(1);\n\
         function count<T>(x: T, n: i32): i32 { if (n <= 0) { return 0; } return count(x, n - 1); }\n\
         count<i32>(1, 5);",
    );
}

/// The number of null checks (`NonNull`) in function `name`.
fn null_checks(p: &hir::Program, name: &str) -> usize {
    let f = p
        .funcs
        .iter()
        .find(|f| f.name == name || f.name.ends_with(&format!(".{name}")))
        .unwrap_or_else(|| panic!("no function {name}"));
    let mut body = f.body.clone();
    let mut n = 0;
    for s in &mut body {
        crate::hirwalk::visit_stmt_mut(s, &mut |e| {
            if matches!(e.kind, hir::ExprKind::NonNull(_)) {
                n += 1;
            }
        });
    }
    n
}

#[test]
fn narrowed_field_reads_are_checked_only_after_effects() {
    let p = ok("class P {
  name: string | null = null;
  clear(): void { this.name = null; }
  fast(): i32 {
    if (this.name !== null) { return this.name.length + this.name.length; }
    return 0;
  }
  slow(): i32 {
    if (this.name !== null) { this.clear(); return this.name.length; }
    return 0;
  }
  looped(): i32 {
    let n: i32 = 0;
    if (this.name !== null) {
      for (let i: i32 = 0; i < 2; i++) { n += this.name.length; }
    }
    return n;
  }
}
let g: string | null = null;
function useG(): i32 {
  if (g !== null) { return g.length; }
  return 0;
}
function useGAfterCall(): i32 {
  if (g !== null) { useG(); return g.length; }
  return 0;
}");
    assert_eq!(null_checks(&p, "fast"), 0);
    assert_eq!(null_checks(&p, "slow"), 1);
    assert_eq!(null_checks(&p, "looped"), 1);
    assert_eq!(null_checks(&p, "useG"), 0);
    assert_eq!(null_checks(&p, "useGAfterCall"), 1);
}
