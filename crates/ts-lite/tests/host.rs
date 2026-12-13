//! Tests of host modules: typed Rust functions imported by TypeScript.

use ts_lite::{Error, HostCx, HostError, HostModule, Vm, VmConfig};

/// Every test runs in each of these configurations.
fn configs() -> Vec<VmConfig> {
    let mut v = Vec::new();
    for jit in [false, true] {
        for gc_stress in [false, true] {
            v.push(VmConfig {
                jit,
                gc_stress,
                ..VmConfig::default()
            });
        }
    }
    v
}

fn types_module() -> HostModule {
    HostModule::new("host:types")
        .func("addF64", |a: f64, b: f64| a + b)
        .func("addF32", |a: f32, b: f32| a + b)
        .func("addI32", |a: i32, b: i32| a.wrapping_add(b))
        .func("addI64", |a: i64, b: i64| a + b)
        .func("incU8", |a: u8| a.wrapping_add(1))
        .func("not", |a: bool| !a)
        .func("shout", |s: String| s.to_uppercase() + "!")
        .func("half", |x: i32| if x % 2 == 0 { Some(x / 2) } else { None })
        .func("orZero", |x: Option<f64>| x.unwrap_or(0.0))
        .func("firstWord", |s: Option<String>| {
            s.and_then(|s| s.split_whitespace().next().map(str::to_string))
        })
        .func("sum", |xs: Vec<i32>| xs.iter().sum::<i32>())
        .func("range", |n: i32| {
            (0..n).map(|i| i as f64 * 0.5).collect::<Vec<f64>>()
        })
        .func("words", |s: String| {
            s.split(' ').map(str::to_string).collect::<Vec<String>>()
        })
        .func("flags", |n: i32| {
            (0..n).map(|i| i % 3 == 0).collect::<Vec<bool>>()
        })
        .func("maybe", |xs: Vec<Option<String>>| {
            xs.into_iter()
                .map(|x| x.map(|s| s.len() as i32).unwrap_or(-1))
                .collect::<Vec<i32>>()
        })
        .func("nothing", || {})
}

#[test]
fn values_of_every_mapped_type_cross_the_boundary() {
    let src = r#"
import {
  addF64, addF32, addI32, addI64, incU8, not, shout, half, orZero, firstWord,
  sum, range, words, flags, maybe, nothing,
} from "host:types";
export function run(): string {
  let out = "";
  out += addF64(0.5, 0.25) + " " + addF32(f32(1.5), f32(2)) + " ";
  out += addI32(i32(2147483647), 1) + " " + addI64(i64(1) << i64(40), i64(1)) + " ";
  out += incU8(u8(255)) + " " + not(false) + " " + shout("hi") + "\n";
  const h = half(10);
  const n = half(3);
  out += (h === null ? "null" : "" + h) + " " + (n === null ? "null" : "" + n) + " ";
  out += orZero(null) + " " + orZero(2.5) + " ";
  const w = firstWord("hello world");
  const e = firstWord(null);
  out += (w ?? "none") + " " + (e ?? "none") + "\n";
  out += sum([1, 2, 3, 4]) + " ";
  const r = range(4);
  out += r.length + ":" + r[3] + " ";
  const ws = words("a bb ccc");
  out += ws.length + ":" + ws[2] + " ";
  const fs = flags(4);
  out += fs[0] + "," + fs[1] + "," + fs[3] + " ";
  const m = maybe(["abc", null, ""]);
  out += m[0] + "," + m[1] + "," + m[2];
  nothing();
  return out;
}
"#;
    for config in configs() {
        let mut vm = Vm::with_config(config);
        vm.register_module(types_module()).unwrap();
        vm.load("types.ts", src).unwrap();
        let run = vm.get_func::<(), String>("run").unwrap();
        assert_eq!(
            run.call(&mut vm, ()).unwrap(),
            "0.75 3.5 -2147483648 1099511627777 0 true HI!\n\
             5 null 0 2.5 hello none\n\
             10 4:1.5 3:ccc true,false,true 3,-1,0",
            "{config:?}"
        );
    }
}

#[test]
fn host_errors_become_typescript_errors() {
    let module = || {
        HostModule::new("host:io")
            .func("parse", |s: String| -> Result<i32, HostError> {
                s.trim().parse::<i32>().map_err(HostError::from)
            })
            .func("check", |x: i32| -> Result<(), HostError> {
                if x < 0 {
                    Err(HostError::range_error(format!("{x} is negative")))
                } else {
                    Ok(())
                }
            })
            .func("boom", |_: i32| -> i32 { panic!("kaboom") })
    };
    let src = r#"
import { parse, check, boom } from "host:io";
export function safe(s: string): string {
  try {
    return "ok " + parse(s);
  } catch (e) {
    return e.name + ": " + e.message;
  }
}
export function range(x: i32): string {
  try {
    check(x);
    return "fine";
  } catch (e) {
    if (e instanceof RangeError) {
      return "range: " + e.message;
    }
    return "other";
  }
}
export function crash(): i32 { return boom(1) + 1; }
export function unchecked(s: string): i32 { return parse(s) * 2; }
"#;
    for config in configs() {
        let mut vm = Vm::with_config(config);
        vm.register_module(module()).unwrap();
        vm.load("io.ts", src).unwrap();
        let safe = vm.get_func::<(String,), String>("safe").unwrap();
        assert_eq!(safe.call(&mut vm, (" 42 ".into(),)).unwrap(), "ok 42");
        assert_eq!(
            safe.call(&mut vm, ("x".into(),)).unwrap(),
            "HostError: invalid digit found in string"
        );
        let range = vm.get_func::<(i32,), String>("range").unwrap();
        assert_eq!(range.call(&mut vm, (1,)).unwrap(), "fine");
        assert_eq!(range.call(&mut vm, (-3,)).unwrap(), "range: -3 is negative");
        let crash = vm.get_func::<(), i32>("crash").unwrap();
        match crash.call(&mut vm, ()) {
            Err(Error::Runtime(e)) => {
                assert!(e.message.contains("`boom` panicked: kaboom"), "{e}");
                assert_eq!(e.stack, ["crash (io.ts:21)"]);
            }
            other => panic!("expected an error, got {other:?}"),
        }
        let unchecked = vm.get_func::<(String,), i32>("unchecked").unwrap();
        assert_eq!(unchecked.call(&mut vm, ("21".into(),)).unwrap(), 42);
        assert!(unchecked.call(&mut vm, ("?".into(),)).is_err());
    }
}

struct Counter(i32);

#[test]
fn host_functions_reach_host_data() {
    let src = r#"
import { bump, label } from "host:state";
export function twice(): i32 { bump(1); return bump(10); }
export function show(): string { return label(); }
"#;
    for config in configs() {
        let mut vm = Vm::with_config(config);
        vm.register_module(
            HostModule::new("host:state")
                .func("bump", |cx: &mut HostCx, by: i32| {
                    let c = cx.data::<Counter>().expect("counter");
                    c.0 += by;
                    c.0
                })
                .func("label", |cx: &mut HostCx| {
                    cx.data::<String>().cloned().unwrap_or_default()
                }),
        )
        .unwrap();
        vm.set_data(Counter(100));
        vm.load("state.ts", src).unwrap();
        vm.set_data(String::from("counter"));
        let twice = vm.get_func::<(), i32>("twice").unwrap();
        assert_eq!(twice.call(&mut vm, ()).unwrap(), 111);
        assert_eq!(vm.data::<Counter>().unwrap().0, 111);
        let show = vm.get_func::<(), String>("show").unwrap();
        assert_eq!(show.call(&mut vm, ()).unwrap(), "counter");
    }
}

#[test]
fn imports_are_checked() {
    let compile = |src: &str| -> String {
        let mut vm = Vm::new();
        vm.register_module(HostModule::new("host:m").func("one", || 1i32))
            .unwrap();
        match vm.load("imports.ts", src) {
            Err(Error::Compile { rendered, .. }) => rendered,
            other => panic!("expected a compile error, got {other:?}"),
        }
    };
    let e = compile(r#"import { one } from "host:nope";"#);
    assert!(
        e.contains("TSL2020") && e.contains("cannot find module `host:nope`"),
        "{e}"
    );
    let e = compile(r#"import { two } from "host:m";"#);
    assert!(
        e.contains("TSL2021") && e.contains("has no export named `two`"),
        "{e}"
    );
    let e = compile(r#"import { one, one } from "host:m";"#);
    assert!(e.contains("TSL3003"), "{e}");
    // Module functions are only visible when imported.
    let e = compile("const x = one();");
    assert!(e.contains("TSL2003"), "{e}");
    let e = compile(r#"import { one as uno } from "host:m"; const x: string = uno();"#);
    assert!(e.contains("TSL2001"), "{e}");

    let mut vm = Vm::new();
    vm.register_module(HostModule::new("host:m")).unwrap();
    assert!(matches!(
        vm.register_module(HostModule::new("host:m")),
        Err(Error::State(_))
    ));
}

#[test]
fn imported_functions_are_values() {
    let src = r#"
import { add } from "host:ops";
function apply(f: (a: i32, b: i32) => i32): i32 { return f(20, 22); }
export function run(): i32 { return apply(add); }
"#;
    for config in configs() {
        let mut vm = Vm::with_config(config);
        vm.register_module(HostModule::new("host:ops").func("add", |a: i32, b: i32| a + b))
            .unwrap();
        vm.load("ops.ts", src).unwrap();
        let run = vm.get_func::<(), i32>("run").unwrap();
        assert_eq!(run.call(&mut vm, ()).unwrap(), 42);
    }
}

#[test]
fn host_namespace_and_default_imports() {
    struct Boxed(i32);
    let src = r#"
import * as ops from "host:ops";
import defOps from "host:ops";
export function run(): i32 {
    const b: ops.Boxed = new ops.Boxed(10);
    const c: defOps.Boxed = new defOps.Boxed(20);
    return ops.add(b.get(), c.get()) + defOps.add(5, 7);
}
"#;
    for config in configs() {
        let mut vm = Vm::with_config(config);
        vm.register_module(
            HostModule::new("host:ops")
                .func("add", |a: i32, b: i32| a + b)
                .class(
                    ts_lite::HostClass::<Boxed>::new("Boxed")
                        .constructor(|v: i32| Boxed(v))
                        .method("get", |b: &mut Boxed| b.0),
                ),
        )
        .unwrap();
        vm.load("ns_host.ts", src).unwrap();
        let run = vm.get_func::<(), i32>("run").unwrap();
        assert_eq!(run.call(&mut vm, ()).unwrap(), 42);
    }
}
