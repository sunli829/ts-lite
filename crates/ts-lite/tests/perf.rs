//! Performance warnings (design doc 1.2.4). v1 has no dynamic layer, so typed
//! code produces none.

use ts_lite::Vm;

#[test]
fn typed_code_has_no_warnings() {
    let mut vm = Vm::new();
    vm.load(
        "typed.ts",
        "interface P { n: number }\nconst p: P = { n: 1 };\nconst m: number = p.n + 1;\nconst d: Record<string, number> = {};\nd[\"a\"] = 1;\n",
    )
    .unwrap();
    let codes: Vec<&str> = vm.warnings().iter().map(|d| d.code).collect();
    assert!(codes.is_empty(), "{codes:?}");
}
