//! Tests of the `#[ts_module]` / `#[ts_fn]` macros and of declarations.

use ts_lite::{ts_module, Vm, VmConfig};

#[ts_module(name = "host:text")]
mod text {
    use ts_lite::{HostCx, HostError};

    /// Number of bytes of `s`.
    #[ts_fn]
    pub fn byte_len(s: &str) -> i32 {
        s.len() as i32
    }

    /// Repeats `s` `count` times.
    ///
    /// Fails for a negative count.
    #[ts_fn]
    pub fn repeat_text(s: &str, count: i32) -> Result<String, HostError> {
        if count < 0 {
            return Err(HostError::range_error("negative count"));
        }
        Ok(s.repeat(count as usize))
    }

    #[ts_fn(name = "join")]
    pub fn join_words(words: Vec<String>, sep: &str) -> String {
        words.join(sep)
    }

    #[ts_fn]
    pub fn first_or_null(xs: Vec<f64>) -> Option<f64> {
        xs.first().copied()
    }

    #[ts_fn]
    pub fn prefix(cx: &mut HostCx, s: &str) -> String {
        let p = cx.data::<String>().cloned().unwrap_or_default();
        p + s
    }

    #[ts_fn]
    pub fn log(_message: &str) {}

    /// Not exported to TypeScript.
    pub fn helper() -> i32 {
        7
    }
}

#[test]
fn macro_modules_are_callable_from_typescript() {
    let src = r#"
import { byteLen, repeatText, join, firstOrNull, prefix, log } from "host:text";
export function run(): string {
  log("hi");
  const f = firstOrNull([2.5, 1]);
  const e = firstOrNull([]);
  let bad = "";
  try {
    repeatText("x", -1);
  } catch (err) {
    if (err instanceof RangeError) {
      bad = err.message;
    }
  }
  return byteLen("héllo") + " " + repeatText("ab", 3) + " " + join(["a", "b", "c"], "-") +
    " " + (f ?? -1) + " " + (e ?? -1) + " " + prefix("x") + " " + bad;
}
"#;
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            gc_stress: true,
            ..VmConfig::default()
        });
        vm.register_module(text::module()).unwrap();
        vm.set_data(String::from(">"));
        vm.load("text.ts", src).unwrap();
        let run = vm.get_func::<(), String>("run").unwrap();
        assert_eq!(
            run.call(&mut vm, ()).unwrap(),
            "6 ababab a-b-c 2.5 -1 >x negative count"
        );
    }
    assert_eq!(text::helper(), 7);
}

#[test]
fn host_declarations_describe_registered_functions() {
    let mut vm = Vm::new();
    vm.register_fn(
        "print",
        &[ts_lite::Type::Str],
        ts_lite::Type::Void,
        |_, _| Ok(0),
    )
    .unwrap();
    vm.register_module(text::module()).unwrap();
    let dts = vm.host_declarations();
    let expected = r#"// Host functions of a ts-lite VM.
declare function print(arg0: string): void;

declare module "host:text" {
  /**
   * Number of bytes of `s`.
   */
  export function byteLen(s: string): i32;
  /**
   * Repeats `s` `count` times.
   *
   * Fails for a negative count.
   */
  export function repeatText(s: string, count: i32): string;
  export function join(words: string[], sep: string): string;
  export function firstOrNull(xs: number[]): number | null;
  export function prefix(s: string): string;
  export function log(message: string): void;
}
"#;
    assert_eq!(dts, expected);
}

#[test]
fn declarations_round_trip_through_the_checker() {
    // Declarations written by a VM let `tsl check` check scripts for it.
    let mut vm = Vm::new();
    vm.register_module(text::module()).unwrap();
    let dts = vm.host_declarations();
    let mut sources = ts_lite::SourceMap::new();
    let decl_file = sources.add("host.d.ts", dts);
    let (hosts, diags) = tsl_driver::host_declarations(&sources, decl_file);
    assert!(diags.is_empty(), "{}", sources.render_all(&diags));
    assert_eq!(hosts.len(), 6);
    let check = |sources: &mut ts_lite::SourceMap, src: &str| {
        let file = sources.add("use.ts", src);
        let diags = tsl_driver::check(sources, file, &hosts);
        sources.render_all(&diags)
    };
    let ok = check(
        &mut sources,
        r#"import { byteLen, join, firstOrNull } from "host:text";
const n: i32 = byteLen("abc") + join(["a"], ",").length;
const f: number | null = firstOrNull([1.5]);"#,
    );
    assert_eq!(ok, "");
    let bad = check(
        &mut sources,
        r#"import { byteLen } from "host:text"; const s: string = byteLen("x");"#,
    );
    assert!(bad.contains("TSL2001"), "{bad}");
}
