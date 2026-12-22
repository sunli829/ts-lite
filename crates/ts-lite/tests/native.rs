//! Tests of statically and dynamically linked native extensions (`tsl-abi`):
//! builds the `tsl-native-example` crate as a `cdylib` and tests both
//! `Vm::register_extension` (static) and `Vm::load_native` (dynamic), including
//! sync/async host functions, embedded TS wrapper modules, per-VM data, and
//! `Vm::set_args`.

use ts_lite::{Error, ErrorKind, Vm, VmConfig};

#[cfg(feature = "native-dylib")]
fn example_module() -> &'static std::path::PathBuf {
    use std::{path::PathBuf, process::Command, sync::OnceLock};
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let target = workspace.join("target").join("native-tests");
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let status = Command::new(cargo)
            .args(["build", "-q", "-p", "tsl-native-example", "--target-dir"])
            .arg(&target)
            .current_dir(&workspace)
            .status()
            .expect("run cargo");
        assert!(status.success(), "building the example module failed");
        target.join("debug").join(format!(
            "{}tsl_native_example{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        ))
    })
}

const SRC: &str = r#"
import {
  Accumulator,
  doubleAccumulator,
  droppedAccumulators,
  shout,
  mean,
  brighten,
  safeDiv,
  firstLen,
  sumBy,
  boom,
} from "native:example";
import { Greeter, brightenCopy, asyncFail, vmArgs, bumpCounter } from "ext:example";

export function run(): string {
  const px: number[] = [1, 250];
  brighten(px, 10);
  const px2 = brightenCopy([2, 252], 5);
  let err = "";
  try {
    safeDiv(1, 0);
  } catch (e) {
    if (e instanceof RangeError) {
      err = e.message;
    }
  }
  const n = firstLen(["abc", "de"]);
  const none = firstLen([]);
  const g = new Greeter("hello");
  const args = vmArgs();
  const c1 = bumpCounter();
  const c2 = bumpCounter();
  return shout("hi") + " " + mean([1, 2, 6]) + " " + px[0] + "," + px[1] + " " +
    px2[0] + "," + px2[1] + " " +
    safeDiv(7, 2) + " " + err + " " + (n ?? -1) + " " + (none ?? -1) + " " +
    sumBy([1, 2, 3], (x: number): number => x * x) + " " +
    g.greet("world") + " " + args.join("/") + " " + c1 + "," + c2;
}

export function testHostClass(): string {
  const beforeDrop = droppedAccumulators();
  let bad = "";
  try {
    new Accumulator(-1);
  } catch (e) {
    if (e instanceof RangeError) {
      bad = e.message;
    }
  }
  const a = new Accumulator(10);
  const b = new Accumulator(5);
  a.add(3);
  a.merge(b);
  const doubled = doubleAccumulator(a);
  // Allocate temporary host objects so gc_stress finalizes them via `drop_host_box`.
  for (let i: number = 0; i < 20; i++) {
    const tmp = new Accumulator(i);
    tmp.add(1);
  }
  const afterDrop = droppedAccumulators();
  const dropped = afterDrop > beforeDrop;
  return a.format("sum") + " " + doubled + " " + b.value() + " " + bad + " " + dropped;
}

let asyncOut = "";
async function runAsync(): Promise<void> {
  const g = new Greeter("async");
  const a = await g.greetAsync("tsl", 5);
  let rejected = "";
  try {
    await asyncFail("bad-async");
  } catch (e) {
    rejected = e instanceof Error ? e.message : String(e);
  }
  asyncOut = a + "|" + rejected;
}
runAsync();

export function asyncResult(): string { return asyncOut; }

export function callbackThrows(): string {
  try {
    sumBy([1], (x: number): number => { throw new TypeError("bad " + x); });
    return "no error";
  } catch (e) {
    return e.name + ": " + e.message;
  }
}

export function panics(): number { return boom(); }
"#;

fn run_extension_suite(register: impl Fn(&mut Vm) -> ts_lite::Result<String>) {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            gc_stress: true,
            ..VmConfig::default()
        });
        vm.set_args(vec!["tsl".into(), "demo.ts".into()]);
        assert_eq!(register(&mut vm).unwrap(), "native:example");
        // Idempotent second registration must succeed cleanly.
        assert_eq!(register(&mut vm).unwrap(), "native:example");
        vm.load("native.ts", SRC).unwrap();
        vm.block_on_idle().unwrap();

        let run = vm.get_func::<(), String>("run").unwrap();
        assert_eq!(
            run.call(&mut vm, ()).unwrap(),
            "HI! 3 11,255 7,255 3 division by zero 3 -1 14 hello: WORLD! tsl/demo.ts 1,2"
        );
        let test_class = vm.get_func::<(), String>("testHostClass").unwrap();
        assert_eq!(
            test_class.call(&mut vm, ()).unwrap(),
            "sum=36 36 5 initial must be non-negative true"
        );
        let async_result = vm.get_func::<(), String>("asyncResult").unwrap();
        let out = async_result.call(&mut vm, ()).unwrap();
        assert!(
            out.starts_with("async: TSL!|") && out.contains("bad-async"),
            "unexpected async output: {out}"
        );

        let callback = vm.get_func::<(), String>("callbackThrows").unwrap();
        assert_eq!(callback.call(&mut vm, ()).unwrap(), "TypeError: bad 1");
        let panics = vm.get_func::<(), i32>("panics").unwrap();
        match panics.call(&mut vm, ()) {
            Err(Error::Runtime(e)) => {
                assert_eq!(e.kind, ErrorKind::HostError);
                assert!(e.message.contains("native panic"), "{e}");
            }
            other => panic!("expected an error, got {other:?}"),
        }
    }
}

#[test]
fn static_extension_works_with_sync_async_ts_and_per_vm_data() {
    run_extension_suite(|vm| vm.register_extension(tsl_native_example::entry));
}

#[cfg(feature = "native-dylib")]
#[test]
fn dynamic_extension_works_with_sync_async_ts_and_per_vm_data() {
    let path = example_module();
    run_extension_suite(|vm| vm.load_native(path));
}

#[test]
fn native_modules_have_declarations() {
    let mut vm = Vm::new();
    vm.register_extension(tsl_native_example::entry).unwrap();
    let dts = vm.host_declarations();
    assert!(
        dts.contains(
            "  /**\n   * Upper-cases `s`.\n   */\n  export function shout(s: string): string;"
        ),
        "{dts}"
    );
    assert!(
        dts.contains("export function sumBy(xs: number[], f: (a0: number) => number): number;"),
        "{dts}"
    );
    assert!(
        dts.contains("export function asyncShout(s: string, delayMs: number): Promise<string>;"),
        "{dts}"
    );
    assert!(dts.contains("export class Accumulator {"), "{dts}");
    assert!(dts.contains("constructor(initial: number);"), "{dts}");
    assert!(dts.contains("merge(other: Accumulator): number;"), "{dts}");
    assert!(
        dts.contains("export function doubleAccumulator(acc: Accumulator): number;"),
        "{dts}"
    );
}

#[cfg(feature = "native-dylib")]
#[test]
fn dynamic_extension_dir_loads_extensions_and_ignores_unrelated_files() {
    let dll = example_module();
    let dir = std::env::temp_dir().join(format!("tsl-native-dir-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(dll, dir.join(dll.file_name().unwrap())).unwrap();
    // Non-DLL files and subdirectories must be ignored cleanly.
    std::fs::write(dir.join("README.txt"), "not a plugin").unwrap();
    std::fs::create_dir_all(dir.join("nested")).unwrap();

    run_extension_suite(|vm| {
        let loaded = vm.load_native_dir(&dir)?;
        assert_eq!(loaded, vec!["native:example".to_string()]);
        Ok(loaded.into_iter().next().unwrap())
    });

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "native-dylib")]
#[test]
fn loading_errors_are_reported() {
    let mut vm = Vm::new();
    match vm.load_native("no-such-module.dll") {
        Err(Error::Native(_)) => {}
        other => panic!("expected a loading error, got {other:?}"),
    }
    vm.load("x.ts", "const x = 1;").unwrap();
    assert!(matches!(
        vm.load_native(example_module()),
        Err(Error::State(_))
    ));
    assert!(matches!(
        vm.register_extension(tsl_native_example::entry),
        Err(Error::State(_))
    ));
}
