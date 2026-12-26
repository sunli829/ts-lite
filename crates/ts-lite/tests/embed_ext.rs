//! Integration tests for embedding & ecosystem features:
//! - `ExecMode` (`Auto` / `Interpreter` / `Jit`) & `jit_available()`
//! - `SendVm` & `Arc<CompiledModule>` multi-threaded sharing
//! - `#[derive(TsValue)]` struct round-tripping (including nested structs &
//!   `#[ts(rename)]`)
//! - `generate_rust_bindings` (`tsl bindgen`)

use std::sync::Arc;

use ts_lite::{
    generate_rust_bindings, jit_available, ExecMode, SendVm, TsValue, Type, Vm, VmConfig,
};

#[derive(Debug, Clone, PartialEq, TsValue)]
struct Inner {
    tag_name: String,
    score: i32,
}

#[derive(Debug, Clone, PartialEq, TsValue)]
struct Payload {
    x_pos: f64,
    #[ts(rename = "label_text")]
    label: String,
    active: bool,
    nums: Vec<i32>,
    opt: Option<String>,
    nested: Inner,
}

#[test]
fn derive_ts_value_round_trips_structs() {
    let src = r#"
import { getField } from "reflect";
function str(v: unknown): string {
  return typeof v === "string" ? v : "";
}
function num(v: unknown): number {
  return typeof v === "number" ? v : 0;
}
export function transform(p: Record<string, unknown>): Record<string, unknown> {
  const inner = p["nested"];
  const score: number = (num(getField(inner, "score"))) + 5;
  const nested: Record<string, unknown> = {
    tagName: str(getField(inner, "tagName")) + "_ok",
    score,
  };
  const nums: number[] = [10, 20, 30];
  return {
    xPos: num(p["xPos"]) * 2.0,
    label_text: str(p["label_text"]) + "!",
    active: p["active"] !== true,
    nums,
    opt: null,
    nested,
  };
}
"#;
    for mode in [ExecMode::Interpreter, ExecMode::Auto] {
        let mut vm = Vm::with_config(VmConfig {
            exec_mode: mode,
            ..VmConfig::default()
        });
        vm.load("struct.ts", src).unwrap();
        let f = vm.get_func::<(Payload,), Payload>("transform").unwrap();
        let input = Payload {
            x_pos: 3.5,
            label: "hi".into(),
            active: true,
            nums: vec![1, 2],
            opt: Some("present".into()),
            nested: Inner {
                tag_name: "node".into(),
                score: 7,
            },
        };
        let out = f.call(&mut vm, (input,)).unwrap();
        assert_eq!(
            out,
            Payload {
                x_pos: 7.0,
                label: "hi!".into(),
                active: false,
                nums: vec![10, 20, 30],
                opt: None,
                nested: Inner {
                    tag_name: "node_ok".into(),
                    score: 12,
                },
            }
        );
    }
}

#[test]
fn exec_mode_controls_jit_and_errors_without_mir() {
    let src = "export function sum(n: number): number { let s: number = 0; for (let i: number = 0; i < n; i++) s += i; return s; }";

    // Interpreter mode compiles zero native functions.
    let mut interp_vm = Vm::with_config(VmConfig {
        exec_mode: ExecMode::Interpreter,
        ..VmConfig::default()
    });
    interp_vm.load("sum.ts", src).unwrap();
    let f = interp_vm.get_func::<(i32,), i32>("sum").unwrap();
    assert_eq!(f.call(&mut interp_vm, (10,)).unwrap(), 45);
    assert_eq!(interp_vm.native_functions(), 0);

    // Stripped MIR module succeeds in Auto/Interpreter, fails in ExecMode::Jit.
    let mut compiler_vm = Vm::new();
    let mut compiled = compiler_vm.compile("sum.ts", src).unwrap();
    compiled.strip_mir();

    let mut auto_vm = Vm::with_config(VmConfig {
        exec_mode: ExecMode::Auto,
        ..VmConfig::default()
    });
    auto_vm.load_compiled(&compiled).unwrap();
    let f2 = auto_vm.get_func::<(i32,), i32>("sum").unwrap();
    assert_eq!(f2.call(&mut auto_vm, (10,)).unwrap(), 45);

    if jit_available() {
        let mut jit_vm = Vm::with_config(VmConfig {
            exec_mode: ExecMode::Jit,
            ..VmConfig::default()
        });
        assert!(jit_vm.load_compiled(&compiled).is_err());
    }
}

#[test]
fn send_vm_and_shared_compiled_module_across_threads() {
    let src = r#"
export function compute(x: number): number {
  let acc: number = 0;
  for (let i: number = 0; i < x; i++) {
    acc += hostAdd(i, 1);
  }
  return acc;
}
"#;
    let mut compiler = SendVm::new();
    compiler
        .register_fn("hostAdd", &[Type::I32, Type::I32], Type::I32, |_, args| {
            let a = args[0] as u32 as i32;
            let b = args[1] as u32 as i32;
            Ok(a.wrapping_add(b) as u32 as u64)
        })
        .unwrap();
    let shared = Arc::new(compiler.compile("pool.ts", src).unwrap());

    // Spawn 4 worker threads, each loading the shared `Arc<CompiledModule>`
    // into its own `SendVm`, then moving the live `SendVm` back to the main
    // thread.
    let handles: Vec<_> = (1..=4i32)
        .map(|tid| {
            let module = Arc::clone(&shared);
            std::thread::spawn(move || {
                let mut vm = SendVm::new();
                vm.register_fn("hostAdd", &[Type::I32, Type::I32], Type::I32, |_, args| {
                    let a = args[0] as u32 as i32;
                    let b = args[1] as u32 as i32;
                    Ok(a.wrapping_add(b) as u32 as u64)
                })
                .unwrap();
                vm.load_shared(&module).unwrap();
                let f = vm.get_func::<(i32,), i32>("compute").unwrap();
                let res = vm.call(f, (tid * 10,)).unwrap();
                (vm, f, res)
            })
        })
        .collect();

    for (idx, h) in handles.into_iter().enumerate() {
        let tid = (idx + 1) as i32;
        let n = tid * 10;
        let expected = n * (n + 1) / 2;
        let (mut vm, f, res) = h.join().unwrap();
        assert_eq!(res, expected);
        // Live VM moved back across thread boundary still works cleanly.
        assert_eq!(vm.call(f, (5,)).unwrap(), 15);
    }
}

#[test]
fn bindgen_generates_typed_rust_wrapper() {
    let src = r#"
export function addNums(a: number, b: number): number { return a + b; }
export function greetUser(name: string, items: number[]): string { return name + ":" + items.length; }
export function maybeTag(ok: boolean): string | null { return ok ? "yes" : null; }
export function noop(): void {}
"#;
    let mut vm = Vm::new();
    let compiled = vm.compile("calc.ts", src).unwrap();
    let rs = generate_rust_bindings("CalcModule", &compiled);
    assert!(rs.contains("pub struct CalcModule"));
    assert!(rs.contains("add_nums: ts_lite::TypedFunc<(f64, f64), f64>"));
    assert!(rs.contains("greet_user: ts_lite::TypedFunc<(String, Vec<f64>), String>"));
    assert!(rs.contains("maybe_tag: ts_lite::TypedFunc<(bool,), Option<String>>"));
    assert!(rs.contains("noop: ts_lite::TypedFunc<(), ()>"));
    assert!(rs.contains("pub fn bind(vm: &ts_lite::Vm) -> ts_lite::Result<Self>"));
    assert!(rs.contains("pub fn add_nums(&self, vm: &mut ts_lite::Vm, arg0: f64, arg1: f64) -> ts_lite::Result<f64>"));
}

#[test]
fn bindgen_names_and_types_that_bind() {
    let src = r#"
export function final(): void {}
export function bind(): void {}
export function getAll(): void {}
export function get_all(): void {}
export function maybe(x: number | undefined): void {}
export function never(x: number | null | undefined): void {}
"#;
    let compiled = Vm::new().compile("names.ts", src).unwrap();
    let rs = generate_rust_bindings("Names", &compiled);
    assert!(rs.contains("r#final: ts_lite::TypedFunc<(), ()>"), "{rs}");
    assert!(rs.contains("bind_: ts_lite::TypedFunc<(), ()>"), "{rs}");
    assert!(rs.contains("// Skipped export `get_all`"), "{rs}");
    // (`Option<f64>` is `number | null`.)
    assert!(rs.contains("// Skipped export `maybe`"), "{rs}");
    assert!(rs.contains("// Skipped export `never`"), "{rs}");
}
