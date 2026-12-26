//! Tests of resource limits: fuel, interrupts and the heap limit.

use std::time::Duration;

use ts_lite::{Error, ErrorKind, HostCx, HostError, HostModule, TsFunc, Vm, VmConfig};

fn configs(base: VmConfig) -> Vec<VmConfig> {
    vec![
        VmConfig { jit: false, ..base },
        VmConfig { jit: true, ..base },
        VmConfig {
            jit: true,
            jit_select: Some(|i, _| i % 2 == 0),
            ..base
        },
    ]
}

const SRC: &str = r#"
import { each } from "host:iter";
export function forever(): number {
  let i: number = 0;
  try {
    while (true) {
      i++;
    }
  } catch (e) {
    return -1;
  } finally {
    i = -2;
  }
  return i;
}
function down(n: number): number { return n == 0 ? 0 : 1 + down(n - 1); }
export function work(): number { let t: number = 0; for (let i: number = 0; i < 1000; i++) { t += down(10); } return t; }
export function hog(): number {
  const keep: string[] = [];
  while (true) {
    keep.push("block " + keep.length + " ........................................");
  }
  return keep.length;
}
export function viaHost(): string {
  try {
    each([1, 2], (x: number): void => { while (true) {} });
  } catch (e) {
    return "caught";
  }
  return "done";
}
"#;

fn iter_module() -> HostModule {
    HostModule::new("host:iter").func(
        "each",
        |cx: &mut HostCx, xs: Vec<i32>, f: TsFunc<(i32,), ()>| -> Result<(), HostError> {
            for x in xs {
                f.call(cx, (x,))?;
            }
            Ok(())
        },
    )
}

fn load(config: VmConfig) -> Vm {
    let mut vm = Vm::with_config(config);
    vm.register_module(iter_module()).unwrap();
    vm.load("limits.ts", SRC).unwrap();
    vm
}

fn expect_interrupt(r: ts_lite::Result<impl std::fmt::Debug>, message: &str) {
    match r {
        Err(Error::Runtime(e)) => {
            assert_eq!(e.kind, ErrorKind::Interrupted, "{e}");
            assert!(e.message.contains(message), "{e}");
        }
        other => panic!("expected an interrupt, got {other:?}"),
    }
}

#[test]
fn fuel_stops_endless_loops_and_cannot_be_caught() {
    for config in configs(VmConfig {
        fuel: Some(200_000),
        ..VmConfig::default()
    }) {
        let mut vm = load(config);
        let forever = vm.get_func::<(), i32>("forever").unwrap();
        expect_interrupt(forever.call(&mut vm, ()), "out of fuel");
        assert_eq!(vm.fuel(), Some(0));
        // More fuel lets other code run.
        vm.set_fuel(1_000_000);
        let work = vm.get_func::<(), i32>("work").unwrap();
        assert_eq!(work.call(&mut vm, ()).unwrap(), 10_000);
        let left = vm.fuel().unwrap();
        assert!(left < 1_000_000 - 10_000, "{left}");
        // Interrupts pass through host functions and their callbacks.
        let via = vm.get_func::<(), String>("viaHost").unwrap();
        expect_interrupt(via.call(&mut vm, ()), "out of fuel");
    }
}

#[test]
fn interrupt_handles_stop_execution_from_other_threads() {
    for config in configs(VmConfig {
        interruptible: true,
        ..VmConfig::default()
    }) {
        let mut vm = load(config);
        let handle = vm.interrupt_handle();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            handle.interrupt();
        });
        let forever = vm.get_func::<(), i32>("forever").unwrap();
        expect_interrupt(forever.call(&mut vm, ()), "interrupted");
        t.join().unwrap();
        // The VM keeps working.
        let work = vm.get_func::<(), i32>("work").unwrap();
        assert_eq!(work.call(&mut vm, ()).unwrap(), 10_000);
    }
}

#[test]
fn the_heap_limit_stops_runaway_allocation() {
    for config in configs(VmConfig {
        max_heap: Some(4 << 20),
        ..VmConfig::default()
    }) {
        let mut vm = load(config);
        let hog = vm.get_func::<(), i32>("hog").unwrap();
        expect_interrupt(hog.call(&mut vm, ()), "heap limit");
        // Once the garbage is collected, other code runs.
        let work = vm.get_func::<(), i32>("work").unwrap();
        assert_eq!(work.call(&mut vm, ()).unwrap(), 10_000);
    }
}
