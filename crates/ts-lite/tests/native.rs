//! Tests of dynamically linked native modules: builds the
//! `tsl-native-example` cdylib and loads it.

#![cfg(feature = "native-dylib")]

use std::{path::PathBuf, process::Command, sync::OnceLock};

use ts_lite::{Error, ErrorKind, Vm, VmConfig};

/// Builds the example module (in its own target directory, so that this
/// does not wait for the `cargo test` that runs it) and returns its path.
fn example_module() -> &'static PathBuf {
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
import { shout, mean, brighten, safeDiv, firstLen, sumBy, boom } from "native:example";
export function run(): string {
  const px: u8[] = [u8(1), u8(250)];
  brighten(px, 10);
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
  return shout("hi") + " " + mean([1, 2, 6]) + " " + px[0] + "," + px[1] + " " +
    safeDiv(7, 2) + " " + err + " " + (n ?? -1) + " " + (none ?? -1) + " " +
    sumBy([1, 2, 3], (x: i32): i32 => x * x);
}
export function callbackThrows(): string {
  try {
    sumBy([1], (x: i32): i32 => { throw new TypeError("bad " + x); });
    return "no error";
  } catch (e) {
    return e.name + ": " + e.message;
  }
}
export function panics(): i32 { return boom(); }
"#;

#[test]
fn native_modules_are_loaded_and_called() {
    let path = example_module();
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            gc_stress: true,
            ..VmConfig::default()
        });
        assert_eq!(vm.load_native(path).unwrap(), "native:example");
        vm.load("native.ts", SRC).unwrap();
        let run = vm.get_func::<(), String>("run").unwrap();
        assert_eq!(
            run.call(&mut vm, ()).unwrap(),
            "HI! 3 11,255 3 division by zero 3 -1 14"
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
fn native_modules_have_declarations() {
    let mut vm = Vm::new();
    vm.load_native(example_module()).unwrap();
    let dts = vm.host_declarations();
    assert!(
        dts.contains(
            "  /**\n   * Upper-cases `s`.\n   */\n  export function shout(s: string): string;"
        ),
        "{dts}"
    );
    assert!(
        dts.contains("export function sumBy(xs: i32[], f: (a0: i32) => i32): i32;"),
        "{dts}"
    );
}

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
}
