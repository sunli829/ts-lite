//! Garbage collection with natively compiled code.

use ts_lite::{Vm, VmConfig};

const SRC: &str = r#"
class Node {
  constructor(
    public next: Node | null,
    public value: f64,
  ) {}
}
function chain(n: i32): Node {
  let head = new Node(null, 0.0);
  for (let i: i32 = 1; i < n; i++) {
    head = new Node(head, f64(i));
  }
  return head;
}
function length(n: Node): i32 {
  let k: i32 = 0;
  let p: Node | null = n;
  while (p !== null) {
    k++;
    p = p.next;
  }
  return k;
}
export function run(): i32 {
  // Each chain is about 32 MiB; a dead chain must not stay reachable
  // through the root slot of its temporary.
  let total: i32 = length(chain(1000000));
  for (let i: i32 = 0; i < 4; i++) {
    total += length(chain(1000000));
  }
  return total;
}
"#;

#[cfg(feature = "jit")]
#[test]
fn dead_references_in_native_frames_are_not_roots() {
    let mut vm = Vm::with_config(VmConfig {
        jit: true,
        max_heap: Some(56 << 20),
        ..VmConfig::default()
    });
    vm.load("gc.ts", SRC).unwrap();
    let run = vm.get_func::<(), i32>("run").unwrap();
    assert_eq!(run.call(&mut vm, ()).unwrap(), 5_000_000);
    assert!(vm.gc_stats().collections > 0);
}
