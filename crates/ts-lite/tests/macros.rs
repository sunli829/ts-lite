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

#[ts_module(name = "host:shapes")]
mod shapes {
    use ts_lite::{HostError, HostRef};

    pub struct Rect {
        w: f64,
        h: f64,
    }

    #[ts_class(name = "Rect")]
    impl Rect {
        /// A `w` by `h` rectangle.
        #[ts_constructor]
        pub fn new(w: f64, h: f64) -> Result<Self, HostError> {
            if w < 0.0 || h < 0.0 {
                return Err(HostError::range_error("negative size"));
            }
            Ok(Rect { w, h })
        }

        pub fn area(&self) -> f64 {
            self.w * self.h
        }

        /// Scales both sides.
        pub fn scale_by(&mut self, k: f64) {
            self.w *= k;
            self.h *= k;
        }

        pub fn describe(&self, label: &str) -> String {
            format!("{label}: {}x{}", self.w, self.h)
        }

        pub fn same_size(&self, other: HostRef<Rect>) -> bool {
            self.w == other.w && self.h == other.h
        }

        /// Not exported (not `pub`).
        #[allow(dead_code)]
        fn secret(&self) -> f64 {
            0.0
        }
    }

    #[ts_fn]
    pub fn unit() -> f64 {
        1.0
    }
}

#[test]
fn macro_classes_are_usable_from_typescript() {
    let src = r#"
import { Rect, unit } from "host:shapes";
export function run(): string {
  const r = new Rect(2, 3);
  const s = new Rect(unit() * 4, 6);
  r.scaleBy(2);
  let bad = "";
  try { new Rect(-1, 1); } catch (e) { bad = e.message; }
  return r.area() + " " + r.describe("r") + " " + r.sameSize(s) + " " + bad;
}
"#;
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            gc_stress: true,
            ..VmConfig::default()
        });
        vm.register_module(shapes::module()).unwrap();
        vm.load("shapes.ts", src).unwrap();
        let run = vm.get_func::<(), String>("run").unwrap();
        assert_eq!(
            run.call(&mut vm, ()).unwrap(),
            "24 r: 4x6 true negative size"
        );
    }
    let mut vm = Vm::new();
    vm.register_module(shapes::module()).unwrap();
    let dts = vm.host_declarations();
    assert!(
        dts.contains(
            r#"declare module "host:shapes" {
  export class Rect {
    /**
     * A `w` by `h` rectangle.
     */
    constructor(w: number, h: number);
    area(): number;
    /**
     * Scales both sides.
     */
    scaleBy(k: number): void;
    describe(label: string): string;
    sameSize(other: Rect): boolean;
  }
  export function unit(): number;
}"#
        ),
        "{dts}"
    );
}

#[ts_module(name = "host:pixels")]
mod pixels {
    /// Brightens every pixel by `by`, in place.
    #[ts_fn]
    pub fn brighten(pixels: &mut [u8], by: i32) {
        for p in pixels.iter_mut() {
            *p = (*p as i32 + by).clamp(0, 255) as u8;
        }
    }

    #[ts_fn]
    pub fn mean(xs: &[f64]) -> f64 {
        if xs.is_empty() {
            0.0
        } else {
            xs.iter().sum::<f64>() / xs.len() as f64
        }
    }

    #[ts_fn]
    pub fn count_true(flags: &[bool]) -> i32 {
        flags.iter().filter(|f| **f).count() as i32
    }
}

#[test]
fn array_arguments_are_borrowed() {
    let src = r#"
import { brighten, mean, countTrue } from "host:pixels";
export function run(): string {
  const px: u8[] = [u8(10), u8(250), u8(0)];
  brighten(px, 10);
  const empty: number[] = [];
  return px[0] + "," + px[1] + "," + px[2] + " " + mean([1, 2, 6]) + " " + mean(empty) +
    " " + countTrue([true, false, true, true]);
}
"#;
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            gc_stress: true,
            ..VmConfig::default()
        });
        vm.register_module(pixels::module()).unwrap();
        vm.load("pixels.ts", src).unwrap();
        let run = vm.get_func::<(), String>("run").unwrap();
        assert_eq!(run.call(&mut vm, ()).unwrap(), "20,255,10 3 0 3");
    }
}
