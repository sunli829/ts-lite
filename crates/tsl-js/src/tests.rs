use super::{emit, Jsx, Options, Program};

fn options() -> Options<'static> {
    Options {
        jsx: Jsx::Preserve,
        runtime: "rt",
        source_map: false,
        keep_types: false,
        specifier: None,
    }
}

/// The code of the first of `modules`, each importing the others by path
/// (`./b` for `b.ts`).
fn js_of(modules: &[(&str, &str)], options: &Options<'_>) -> String {
    let resolve = |_: &str, spec: &str| {
        let name = spec.trim_start_matches("./");
        modules
            .iter()
            .map(|m| m.0)
            .find(|p| p.split('.').next() == Some(name))
            .map(str::to_owned)
    };
    let program = Program::new(modules.iter().copied(), &resolve);
    match emit(&program, modules[0].0, modules[0].1, options) {
        Ok(out) => out.code,
        Err(e) => panic!("{e:?}"),
    }
}

fn js(source: &str) -> String {
    js_of(&[("a.ts", source)], &options())
}

#[test]
fn types_go_away() {
    assert_eq!(
        js("interface P { x: number }\nexport const f = (p: P): number => p.x as number;"),
        "export const f = (p) => p.x;\n"
    );
}

#[test]
fn mapped_expressions_call_the_runtime() {
    let out = js("const o = { a: 1 };\nconst m = { [P in keyof o as `on${Capitalize<P>}`]: o[P] };\nexport { m };");
    assert!(
        out.contains("$mapped$(o, (P) => o[P], (P) => `on${$capital$(P)}`)"),
        "{out}"
    );
    assert!(
        out.contains("import { capital as $capital$, mapped as $mapped$ } from \"rt\";"),
        "{out}"
    );
}

#[test]
fn a_promise_without_an_executor() {
    let out = js("export const p = new Promise<number>();\np.fulfill(1);");
    assert!(out.contains("const p = $promise$();"), "{out}");
    // (A `Promise` of the program's own is not one.)
    let own = js("class Promise {}\nexport const p = new Promise();");
    assert!(own.contains("new Promise()"), "{own}");
}

#[test]
fn accessors_and_reflect() {
    let out = js("import { fieldNames } from \"reflect\";\nexport class A { accessor x: number = 1; }\nfieldNames(new A());");
    assert!(out.contains("from \"rt\""), "{out}");
    assert!(out.contains("#x_accessor = 1;"), "{out}");
    assert!(out.contains("get x()"), "{out}");
}

#[test]
fn names_that_are_types_elsewhere_are_not_imported() {
    let b =
        "export interface T { x: number }\nexport const v = 1;\nexport declare enum E { A = 1, B }";
    let out = js_of(
        &[
            (
                "a.ts",
                "import { T, v, E } from \"./b\";\nexport { T, v };\nexport const t: T = { x: v + E.B };",
            ),
            ("b.ts", b),
        ],
        &options(),
    );
    assert!(out.contains("export { v };"), "{out}");
    assert!(out.contains("v + 2"), "{out}");
    assert!(!out.contains('T') && !out.contains('E'), "{out}");
}

#[test]
fn specifiers_are_replaced() {
    let place = |s: &str| (s == "./b").then(|| "./b.js".to_owned());
    let out = js_of(
        &[
            (
                "a.ts",
                "import { v } from \"./b\";\nexport * from \"./b\";\nexport const w = [v, () => import(\"./b\")];",
            ),
            ("b.ts", "export const v = 1;"),
        ],
        &Options {
            specifier: Some(&place),
            ..options()
        },
    );
    assert_eq!(out.matches("\"./b.js\"").count(), 3, "{out}");
}

#[test]
fn jsx_stays_or_calls_the_runtime() {
    let source = [(
        "a.tsx",
        "export const e = <View a={1 as number}>x</View>;\nfunction View(_: object) {}",
    )];
    let kept = js_of(&source, &options());
    assert!(kept.contains("<View a={1}>x</View>"), "{kept}");
    let called = js_of(
        &source,
        &Options {
            jsx: Jsx::Automatic("nsh".into()),
            ..options()
        },
    );
    assert!(called.contains("from \"nsh/jsx-runtime\""), "{called}");
}

#[test]
fn source_maps_lead_to_the_source() {
    let source = "type T = 1;\nconst o = { a: 1 };\nconst m = { [P in keyof o]: o[P] };\nexport const marker: object = m;";
    let program = Program::new([("a.ts", source)], &|_, _| None);
    let options = Options {
        source_map: true,
        ..options()
    };
    let out = emit(&program, "a.ts", source, &options).expect("emitted");
    let map = oxc_sourcemap::SourceMap::from_json_string(out.map.as_ref().expect("a map"))
        .expect("a source map");
    let place = |text: &str| -> (u32, u32) {
        let at = text.find("marker").expect("the name");
        let line = text[..at].matches('\n').count() as u32;
        let column = at - text[..at].rfind('\n').map_or(0, |i| i + 1);
        (line, column as u32)
    };
    let (line, column) = place(&out.code);
    let token = map
        .get_tokens()
        .find(|t| (t.get_dst_line(), t.get_dst_col()) == (line, column))
        .expect("a token at the name");
    assert_eq!((token.get_src_line(), token.get_src_col()), place(source));
}

#[test]
fn types_can_stay() {
    let mapped = "type T = 1;\nconst o = { a: 1 };\nexport const m: object = { [P in keyof o]: o[P] }, marker: T = 1;";
    let options = Options {
        source_map: true,
        keep_types: true,
        ..options()
    };
    let of = |text: &str| {
        let program = Program::new([("a.ts", text)], &|_, _| None);
        emit(&program, "a.ts", text, &options).expect("emitted")
    };
    let plain = of("export const a: number = 1;");
    assert!(!plain.changed && plain.map.is_none(), "{plain:?}");
    let out = of(mapped);
    assert!(
        out.changed && out.code.contains("m: object = $mapped$(o"),
        "{out:?}"
    );
    let map = oxc_sourcemap::SourceMap::from_json_string(out.map.as_ref().expect("a map"))
        .expect("a source map");
    let column = |text: &str| {
        text.lines()
            .nth(2)
            .expect("a line")
            .find("marker")
            .expect("the name") as u32
    };
    let token = map
        .get_tokens()
        .find(|t| (t.get_dst_line(), t.get_dst_col()) == (2, column(&out.code)))
        .expect("a token at the name");
    assert_eq!(
        (token.get_src_line(), token.get_src_col()),
        (2, column(mapped))
    );
}

#[test]
fn errors_say_where() {
    let program = Program::new([("a.ts", "")], &|_, _| None);
    let source = "const a = 1;\nconst b = = 2;";
    let errors = emit(&program, "a.ts", source, &options()).expect_err("an error");
    assert_eq!(errors[0].start, 23, "{errors:?}");
}

#[test]
fn hosts_have_what_they_declare() {
    let source = "import { f, T } from \"host\";\nexport const v: T = f();";
    let modules = [
        ("a.ts", source),
        (
            "host.d.ts",
            "export declare function f(): T;\nexport interface T { x: number }",
        ),
    ];
    let program = Program::with_hosts(modules, &|p| p == "host.d.ts", &|_, spec| {
        Some(format!("{spec}.d.ts"))
    });
    let out = emit(&program, "a.ts", source, &options()).expect("emitted");
    assert!(out.code.contains("import { f } from"), "{}", out.code);
}
