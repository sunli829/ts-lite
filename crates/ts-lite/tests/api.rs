//! Tests of the embedding API.

use ts_lite::{Error, RuntimeError, Type, Vm};

const SRC: &str = r#"
export function add(a: number, b: number): number { return a + b; }
export function scale(x: number, k: number): number { return x * k; }
export function greet(name: string): string { return "hello, " + name; }
export function isBig(n: number): boolean { return n > 1000; }
export function nothing(): void {}
function hidden(): number { return 1; }
"#;

fn vm() -> Vm {
    let mut vm = Vm::new();
    vm.load("api.ts", SRC).unwrap();
    vm
}

#[test]
fn calls_exported_functions_with_typed_signatures() {
    let mut vm = vm();
    let add = vm.get_func::<(i32, i32), i32>("add").unwrap();
    assert_eq!(add.call(&mut vm, (40, 2)).unwrap(), 42);
    assert_eq!(add.call(&mut vm, (i32::MAX, 1)).unwrap(), i32::MIN);

    let scale = vm.get_func::<(f64, f32), f64>("scale").unwrap();
    assert_eq!(scale.call(&mut vm, (1.5, 2.0)).unwrap(), 3.0);

    let greet = vm.get_func::<(String,), String>("greet").unwrap();
    assert_eq!(greet.call(&mut vm, ("ts".into(),)).unwrap(), "hello, ts");

    let is_big = vm.get_func::<(i64,), bool>("isBig").unwrap();
    assert!(is_big.call(&mut vm, (5000,)).unwrap());
    assert!(!is_big.call(&mut vm, (5,)).unwrap());

    let nothing = vm.get_func::<(), ()>("nothing").unwrap();
    nothing.call(&mut vm, ()).unwrap();
}

#[test]
fn rejects_wrong_signatures_and_unknown_names() {
    let vm = vm();
    match vm.get_func::<(String, f64), f64>("add") {
        Err(Error::Signature(msg)) => {
            assert!(msg.contains("(number, number) => number"), "{msg}");
        }
        other => panic!("expected a signature error, got {:?}", other.err()),
    }
    assert!(matches!(
        vm.get_func::<(), i32>("hidden"),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn host_functions_receive_and_return_values() {
    let mut vm = Vm::new();
    vm.register_fn("twice", &[Type::Str], Type::Str, |cx, args| {
        let s = cx.str(args[0]).repeat(2);
        Ok(cx.alloc_str(s))
    })
    .unwrap();
    vm.register_fn("fail", &[], Type::Void, |_, _| {
        Err(RuntimeError::host("boom"))
    })
    .unwrap();
    vm.load(
        "host.ts",
        "export function run(): string { return twice(\"ab\"); }\nexport function bad(): void \
         { fail(); }",
    )
    .unwrap();
    let run = vm.get_func::<(), String>("run").unwrap();
    assert_eq!(run.call(&mut vm, ()).unwrap(), "abab");
    let bad = vm.get_func::<(), ()>("bad").unwrap();
    match bad.call(&mut vm, ()) {
        Err(Error::Runtime(e)) => {
            assert_eq!(e.message, "boom");
            assert_eq!(e.stack, vec!["bad (host.ts:2)".to_string()]);
        }
        other => panic!("expected a runtime error, got {other:?}"),
    }
}

#[test]
fn compile_errors_are_rendered() {
    let mut vm = Vm::new();
    match vm.load("bad.ts", "let x: number = \"a\";") {
        Err(Error::Compile { rendered, .. }) => {
            assert!(rendered.contains("error[TSL2001]"), "{rendered}");
            assert!(rendered.contains("bad.ts:1:17"), "{rendered}");
        }
        other => panic!("expected a compile error, got {:?}", other.err()),
    }
}

#[test]
fn deep_recursion_reports_range_error() {
    let mut vm = Vm::new();
    vm.load(
        "deep.ts",
        "export function down(n: number): number { return down(n + 1); }",
    )
    .unwrap();
    let down = vm.get_func::<(f64,), f64>("down").unwrap();
    match down.call(&mut vm, (0.0,)) {
        Err(Error::Runtime(e)) => assert!(e.message.contains("call stack"), "{e}"),
        other => panic!("expected stack overflow error, got {other:?}"),
    }
}

#[test]
fn deep_recursion_with_references_reports_range_error() {
    // Native frames keep references on the shadow stack; running out of it
    // is a stack overflow too.
    let mut vm = Vm::new();
    vm.load(
        "deep.ts",
        r#"
export function down(s: string, n: number): number {
  const a = s + "x";
  const b: string[] = [a, s];
  return down(b[1], n + 1);
}
export function twice(s: string): string { const t = s + s; return t; }
"#,
    )
    .unwrap();
    let down = vm.get_func::<(String, i32), i32>("down").unwrap();
    match down.call(&mut vm, ("".into(), 0)) {
        Err(Error::Runtime(e)) => assert!(e.message.contains("call stack"), "{e}"),
        other => panic!("expected stack overflow error, got {other:?}"),
    }
    // The shadow stack was unwound: the VM stays usable.
    let twice = vm.get_func::<(String,), String>("twice").unwrap();
    assert_eq!(twice.call(&mut vm, ("ab".into(),)).unwrap(), "abab");
}

#[test]
fn garbage_is_collected_and_memory_stays_bounded() {
    let mut vm = Vm::with_config(ts_lite::VmConfig {
        gc: ts_lite::GcConfig {
            gc_percent: 100,
            min_heap: 256 << 10,
            incremental: true,
            memory_limit: 0,
            verify: false,
        },
        ..ts_lite::VmConfig::default()
    });
    vm.load(
        "churn.ts",
        r#"
export function churn(n: number): number {
  let keep = "";
  let total: number = 0;
  for (let i: number = 0; i < n; i++) {
    const s = "value " + i + " " + i * 2;
    total += s.length;
    if (i % 10000 == 0) {
      keep += s[0];
    }
  }
  return total + keep.length;
}
"#,
    )
    .unwrap();
    let churn = vm.get_func::<(i32,), i32>("churn").unwrap();
    let total = churn.call(&mut vm, (200_000,)).unwrap();
    assert!(total > 200_000 * 10, "{total}");
    let stats = vm.gc_stats();
    assert!(stats.collections > 10, "{stats:?}");
    // About 1.2 million short strings were allocated; the heap holds only
    // a few hundred kilobytes.
    assert!(stats.arena_bytes <= 2 << 20, "{stats:?}");
}

#[test]
fn array_runtime_errors() {
    let mut vm = Vm::new();
    vm.load(
        "arr.ts",
        r#"
export function popEmpty(): string { const e: string[] = []; return e.pop()!; }
export function fractional(): number { const a = [1, 2]; return a[0.5]; }
export function negative(i: number): number { const a = [1, 2]; return a[i]; }
"#,
    )
    .unwrap();
    let pop = vm.get_func::<(), String>("popEmpty").unwrap();
    match pop.call(&mut vm, ()) {
        Err(Error::Runtime(e)) => assert_eq!(e.message, RuntimeError::nullish().message),
        other => panic!("{other:?}"),
    }
    let frac = vm.get_func::<(), f64>("fractional").unwrap();
    match frac.call(&mut vm, ()) {
        Err(Error::Runtime(e)) => {
            assert_eq!(e.message, "index 0.5 is not a valid integer index")
        }
        other => panic!("{other:?}"),
    }
    let neg = vm.get_func::<(i32,), f64>("negative").unwrap();
    match neg.call(&mut vm, (-1,)) {
        Err(Error::Runtime(e)) => {
            assert_eq!(
                e.message,
                "index -1 is out of range for an array of length 2"
            )
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(neg.call(&mut vm, (1,)).unwrap(), 2.0);
}

#[cfg(feature = "jit")]
#[test]
fn jit_compiles_functions_and_matches_the_interpreter() {
    let src = r#"
export function fib(n: number): number { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
export function hypot(x: number, y: number): number { return (x * x + y * y) ** 0.5; }
export function label(n: number): string { return "n=" + n; }
export function div(a: number, b: number): number {
  if (b === 0) throw new RangeError("division by zero");
  return a / b;
}
export function apply(n: number): number { const f = (x: number): number => x + n; return f(1); }
function safeDiv(a: number, b: number): number {
  try { return div(a, b); } catch (e) { return -1; }
}
export function viaInterp(a: number, b: number): number { return safeDiv(a, b) * 10; }
export function trace(): string {
  try { div(1, 0); } catch (e) { return e.stack; }
  return "";
}
"#;
    let run = |jit: bool| {
        let mut vm = Vm::with_config(ts_lite::VmConfig {
            jit,
            // Interpret two functions to test calls between native and
            // interpreted code; compile the others when loading.
            jit_select: Some(|_, name| name != "safeDiv" && name != "trace"),
            jit_lazy: false,
            ..ts_lite::VmConfig::default()
        });
        vm.load("jit.ts", src).unwrap();
        let fib = vm.get_func::<(i32,), i32>("fib").unwrap();
        let hypot = vm.get_func::<(f64, f64), f64>("hypot").unwrap();
        let label = vm.get_func::<(i32,), String>("label").unwrap();
        let div = vm.get_func::<(i32, i32), i32>("div").unwrap();
        let apply = vm.get_func::<(i32,), i32>("apply").unwrap();
        let via = vm.get_func::<(i32, i32), i32>("viaInterp").unwrap();
        let trace = vm.get_func::<(), String>("trace").unwrap();
        let out = (
            fib.call(&mut vm, (20,)).unwrap(),
            hypot.call(&mut vm, (3.0, 4.0)).unwrap(),
            label.call(&mut vm, (7,)).unwrap(),
            div.call(&mut vm, (i32::MIN, -1)).unwrap(),
            div.call(&mut vm, (1, 0)).unwrap_err().to_string(),
            apply.call(&mut vm, (41,)).unwrap(),
            (
                via.call(&mut vm, (7, 2)).unwrap(),
                via.call(&mut vm, (7, 0)).unwrap(),
            ),
            trace.call(&mut vm, ()).unwrap(),
        );
        let (native, interpreted) = vm.function_tiers();
        let native: Vec<String> = native.into_iter().map(String::from).collect();
        let interpreted: Vec<String> = interpreted.into_iter().map(String::from).collect();
        (out, native, interpreted)
    };
    let (interp, n0, _) = run(false);
    let (jit, n1, i1) = run(true);
    assert!(n0.is_empty());
    for f in [
        "fib",
        "hypot",
        "label",
        "div",
        "apply",
        "<lambda>",
        "viaInterp",
    ] {
        assert!(n1.iter().any(|n| n == f), "{f} is not compiled: {n1:?}");
    }
    assert_eq!(i1, ["safeDiv", "trace"]);
    assert_eq!(interp, jit);
    assert_eq!(jit.0, 6765);
    assert_eq!(jit.1, 5.0);
    assert_eq!(jit.2, "n=7");
    assert_eq!(jit.3, i32::MIN);
    assert_eq!(jit.5, 42);
    assert_eq!(jit.6, (35, -10));
    assert_eq!(
        jit.7,
        "RangeError: division by zero\n    at div (jit.ts:6)\n    at trace (jit.ts:15)"
    );
}

#[cfg(feature = "jit")]
#[test]
fn lazy_jit_compiles_functions_on_first_call() {
    let src = r#"
export function fib(n: number): number { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
export function twice(n: number): number { return double(n); }
function double(n: number): number {
  let r: number = 0;
  for (let i: number = 0; i < 2; i++) r += n;
  return r;
}
export function never(): number { return 0; }
export function small(n: number): number { return triple(n) + 1; }
function triple(n: number): number { return n * 3; }
"#;
    // Without tiering: every function is compiled on its first call.
    let mut vm = Vm::with_config(ts_lite::VmConfig {
        jit_tier_calls: 0,
        ..ts_lite::VmConfig::default()
    });
    vm.load("lazy.ts", src).unwrap();
    let native = |vm: &Vm| -> Vec<String> {
        let mut v: Vec<String> = vm
            .function_tiers()
            .0
            .into_iter()
            .map(String::from)
            .collect();
        v.sort();
        v
    };
    // Loading ran the module's top-level code only.
    assert_eq!(native(&vm), ["<module>"]);
    let fib = vm.get_func::<(i32,), i32>("fib").unwrap();
    assert_eq!(fib.call(&mut vm, (20,)).unwrap(), 6765);
    assert_eq!(native(&vm), ["<module>", "fib"]);
    // A function is compiled with the functions it calls directly.
    let twice = vm.get_func::<(i32,), i32>("twice").unwrap();
    assert_eq!(twice.call(&mut vm, (21,)).unwrap(), 42);
    assert_eq!(native(&vm), ["<module>", "double", "fib", "twice"]);
    // Small functions that cannot fail are inlined instead.
    let small = vm.get_func::<(i32,), i32>("small").unwrap();
    assert_eq!(small.call(&mut vm, (5,)).unwrap(), 16);
    assert_eq!(native(&vm), ["<module>", "double", "fib", "small", "twice"]);
}

#[cfg(feature = "jit")]
#[test]
fn tiered_jit_interprets_until_functions_are_called_often() {
    let src = r#"
export function add(a: number, b: number): number { return a + b + 1; }
export function sum(n: number): number {
  let s: number = 0;
  for (let i: number = 0; i < n; i++) s += i;
  return s;
}
const once: number = add(1, 2);
"#;
    let mut vm = Vm::with_config(ts_lite::VmConfig {
        jit_tier_calls: 3,
        ..ts_lite::VmConfig::default()
    });
    vm.load("tier.ts", src).unwrap();
    let native = |vm: &Vm| -> Vec<String> {
        let mut v: Vec<String> = vm
            .function_tiers()
            .0
            .into_iter()
            .map(String::from)
            .collect();
        v.sort();
        v
    };
    // The top-level code has no loop and ran once: interpreted.
    assert!(native(&vm).is_empty(), "{:?}", native(&vm));
    // A function with a loop is compiled on its first call.
    let sum = vm.get_func::<(i32,), i32>("sum").unwrap();
    assert_eq!(sum.call(&mut vm, (10,)).unwrap(), 45);
    assert_eq!(native(&vm), ["sum"]);
    // `add` is compiled on its fourth call (the top-level call was
    // inlined).
    let add = vm.get_func::<(i32, i32), i32>("add").unwrap();
    for _ in 0..3 {
        assert_eq!(add.call(&mut vm, (1, 2)).unwrap(), 4);
        assert_eq!(native(&vm), ["sum"]);
    }
    assert_eq!(add.call(&mut vm, (1, 2)).unwrap(), 4);
    assert_eq!(native(&vm), ["add", "sum"]);
}

#[test]
fn async_work_runs_when_microtasks_run() {
    let src = r#"
let result: number = 0;
async function work(n: number): Promise<void> {
  const v = await Promise.resolve(n);
  result = v * 2;
}
export function start(n: number): void { work(n); }
export function get(): number { return result; }
"#;
    let mut vm = Vm::new();
    vm.load("async.ts", src).unwrap();
    let start = vm.get_func::<(i32,), ()>("start").unwrap();
    let get = vm.get_func::<(), i32>("get").unwrap();
    start.call(&mut vm, (21,)).unwrap();
    // The function is suspended at `await` until the host runs the queue.
    assert_eq!(get.call(&mut vm, ()).unwrap(), 0);
    vm.run_microtasks().unwrap();
    assert_eq!(get.call(&mut vm, ()).unwrap(), 42);
}

#[test]
fn reexported_and_aliased_host_exports() {
    let mut vm = Vm::new();
    vm.add_source(
        "lib.ts",
        r#"
function add(a: number, b: number): number { return a + b; }
export { add as sum };
export function triple(x: number): number { return x * 3; }
"#,
    )
    .unwrap();
    vm.load(
        "main.ts",
        r#"
function inc(x: number): number { return x + 1; }
export { inc as bump };
export { sum as total } from "./lib";
export * from "./lib";
export default function (x: number): number { return x * 2; }
"#,
    )
    .unwrap();
    let bump = vm.get_func::<(i32,), i32>("bump").unwrap();
    let total = vm.get_func::<(i32, i32), i32>("total").unwrap();
    let triple = vm.get_func::<(i32,), i32>("triple").unwrap();
    let def = vm.get_func::<(i32,), i32>("default").unwrap();
    assert_eq!(bump.call(&mut vm, (4,)).unwrap(), 5);
    assert_eq!(total.call(&mut vm, (3, 7)).unwrap(), 10);
    assert_eq!(triple.call(&mut vm, (6,)).unwrap(), 18);
    assert_eq!(def.call(&mut vm, (9,)).unwrap(), 18);
}

#[test]
fn typed_funcs_belong_to_their_vm_and_module() {
    let mut a = vm();
    let mut b = vm();
    let add = a.get_func::<(i32, i32), i32>("add").unwrap();
    assert_eq!(add.call(&mut a, (1, 2)).unwrap(), 3);
    // Another VM, even with the same module, is rejected.
    assert!(matches!(add.call(&mut b, (1, 2)), Err(Error::State(_))));
}
