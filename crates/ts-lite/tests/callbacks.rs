//! Tests of TypeScript functions called by Rust: during host calls
//! (`TsFunc`) and later (`Root`).

use ts_lite::{HostCx, HostError, HostModule, Root, TsFunc, Vm, VmConfig};

fn configs() -> Vec<VmConfig> {
    vec![
        VmConfig {
            jit: false,
            ..VmConfig::default()
        },
        VmConfig::default(),
        VmConfig {
            gc_stress: true,
            ..VmConfig::default()
        },
        VmConfig {
            gc_stress: true,
            jit_select: Some(|i, _| i % 2 == 0),
            ..VmConfig::default()
        },
    ]
}

/// Callbacks registered by TypeScript code.
#[derive(Default)]
struct Handlers(Vec<Root<TsFunc<(String,), i32>>>);

fn iter_module() -> HostModule {
    HostModule::new("host:iter")
        .func(
            "forEach",
            |cx: &mut HostCx, xs: Vec<i32>, f: TsFunc<(i32,), ()>| -> Result<(), HostError> {
                for x in xs {
                    f.call(cx, (x,))?;
                }
                Ok(())
            },
        )
        .func(
            "map",
            |cx: &mut HostCx, xs: Vec<String>, f: TsFunc<(String,), String>| {
                xs.into_iter()
                    .map(|x| f.call(cx, (x,)))
                    .collect::<Result<Vec<String>, HostError>>()
            },
        )
        .func("onEvent", |cx: &mut HostCx, f: TsFunc<(String,), i32>| {
            let root = Root::new(cx, &f);
            cx.data::<Handlers>().expect("handlers").0.push(root);
        })
}

const SRC: &str = r#"
import { forEach, map, onEvent } from "host:iter";

class Oops extends Error {
  constructor(public code: number) {
    super("oops " + code);
  }
}

export function nested(): number {
  let total: number = 0;
  forEach([1, 2, 3], (x: number): void => {
    forEach([10, 20], (y: number): void => {
      total += x * y;
    });
  });
  return total;
}

export function shout(): string {
  const out = map(["a", "bc", "def"], (s: string): string => s + s.length + "!");
  return out[0] + out[1] + out[2];
}

export function failing(): string {
  try {
    forEach([1, 2, 3], (x: number): void => {
      if (x == 2) {
        throw new Oops(x);
      }
    });
    return "no error";
  } catch (e) {
    return e.message;
  }
}

let seen = "";
onEvent((name: string): number => {
  seen += name + ";";
  return name.length;
});
onEvent((name: string): number => {
  let s = "";
  for (let i: number = 0; i < 50; i++) {
    s += name;
  }
  return s.length;
});
export function log(): string { return seen; }
"#;

#[test]
fn host_functions_call_typescript_functions() {
    for config in configs() {
        let mut vm = Vm::with_config(config);
        vm.register_module(iter_module()).unwrap();
        vm.set_data(Handlers::default());
        vm.load("iter.ts", SRC).unwrap();
        let nested = vm.get_func::<(), i32>("nested").unwrap();
        assert_eq!(nested.call(&mut vm, ()).unwrap(), 180, "{config:?}");
        let shout = vm.get_func::<(), String>("shout").unwrap();
        assert_eq!(shout.call(&mut vm, ()).unwrap(), "a1!bc2!def3!");
        let failing = vm.get_func::<(), String>("failing").unwrap();
        assert_eq!(failing.call(&mut vm, ()).unwrap(), "oops 2");

        // The registered callbacks stay alive and callable from Rust.
        let handlers = std::mem::take(&mut vm.data::<Handlers>().unwrap().0);
        assert_eq!(handlers.len(), 2);
        for round in 0..3 {
            let name = format!("ev{round}");
            let results: Vec<i32> = handlers
                .iter()
                .map(|h| h.call(&mut vm, (name.clone(),)).unwrap())
                .collect();
            assert_eq!(results, [3, 150]);
        }
        let log = vm.get_func::<(), String>("log").unwrap();
        assert_eq!(log.call(&mut vm, ()).unwrap(), "ev0;ev1;ev2;");
        drop(handlers);
    }
}
