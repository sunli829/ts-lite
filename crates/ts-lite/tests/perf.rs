//! Performance warnings for the dynamic layer (design doc 1.2.4).

use ts_lite::{Error, Vm, VmConfig};

const SOURCE: &str = r#"
function load(): any {
  return { name: "x", n: 1 };
}
function work(o: any): number {
  let s = 0;
  for (let i = 0; i < 3; i++) {
    s = s + o.n;
  }
  return s;
}
const d: Record<string, i32> = {};
d["a"] = 1;
const v = d["a"];
export function total(): number {
  return work(load()) + (v ?? 0);
}
"#;

fn codes(vm: &Vm) -> Vec<&'static str> {
    vm.warnings().iter().map(|d| d.code).collect()
}

#[test]
fn dynamic_uses_are_reported() {
    let mut vm = Vm::new();
    vm.load("perf.ts", SOURCE).unwrap();
    assert_eq!(
        codes(&vm),
        ["TSL-P2004", "TSL-P2006", "TSL-P2003", "TSL-P2001"]
    );
    let in_loop = vm
        .warnings()
        .iter()
        .find(|d| d.code == "TSL-P2001")
        .unwrap();
    assert!(in_loop.notes.iter().any(|n| n.contains("inside a loop")));
    // P1 notes (dictionaries) are not shown by the VM.
    assert!(vm.warnings().iter().all(|d| !d.code.starts_with("TSL-P1")));
}

#[test]
fn typed_code_has_no_warnings() {
    let mut vm = Vm::new();
    vm.load(
        "typed.ts",
        "interface P { n: number }\nconst p: P = { n: 1 };\nconst m: number = p.n + 1;\n",
    )
    .unwrap();
    assert!(vm.warnings().is_empty(), "{:?}", codes(&vm));
}

#[test]
fn allow_comments() {
    let source = SOURCE.replace(
        "    s = s + o.n;",
        "    // @tsl-allow TSL-P2001 TSL-P2003\n    s = s + o.n;",
    );
    let mut vm = Vm::new();
    vm.load("perf.ts", &source).unwrap();
    assert_eq!(codes(&vm), ["TSL-P2004", "TSL-P2006"]);

    let source = format!("// @tsl-allow-file TSL-P2004 TSL-P2006\n{source}");
    let mut vm = Vm::new();
    vm.load("perf.ts", &source).unwrap();
    assert!(vm.warnings().is_empty(), "{:?}", codes(&vm));
}

#[test]
fn deny_dynamic() {
    let mut vm = Vm::with_config(VmConfig {
        deny_dynamic: true,
        ..VmConfig::default()
    });
    match vm.load("perf.ts", SOURCE) {
        Err(Error::Compile { diagnostics, .. }) => {
            assert_eq!(
                diagnostics
                    .iter()
                    .filter(|d| d.severity == ts_lite::Severity::Error)
                    .count(),
                4
            );
        }
        other => panic!("expected a compile error, got {:?}", other.err()),
    }

    // Dictionaries (P1) and typed code are still accepted.
    let mut vm = Vm::with_config(VmConfig {
        deny_dynamic: true,
        ..VmConfig::default()
    });
    vm.load(
        "dict.ts",
        "const d: Record<string, i32> = {};\nd[\"a\"] = 1;\nconst v = d[\"a\"];\n",
    )
    .unwrap();
}
