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

/// Stores new objects into old ones in every way the write barrier must
/// see (fields, arrays, boxes of captured variables, dictionaries,
/// interface fields, `any` objects) while garbage keeps the collector
/// busy.
const MUTATE: &str = r#"
class Node {
  constructor(public value: i32, public next: Node | null) {}
}
interface Slot {
  node: Node | null;
}
class Holder implements Slot {
  node: Node | null = null;
  items: Node[] = [];
  byName: Record<string, Node> = {};
}
export function run(): i32 {
  const holders: Holder[] = [];
  for (let i: i32 = 0; i < 64; i++) holders.push(new Holder());
  let kept: Node | null = null;
  const keep = (n: Node): void => {
    kept = n;
  };
  const dyn: any = { last: null };
  for (let round: i32 = 0; round < 3000; round++) {
    const h = holders[round % 64];
    const prev = h.node;
    h.node = new Node(round, prev === null ? null : prev.next);
    h.items.push(new Node(round, null));
    if (h.items.length > 12) h.items = [new Node(-round, null)];
    h.byName["k" + (round % 5)] = new Node(round * 2, null);
    const s: Slot = holders[(round * 7) % 64];
    s.node = new Node(round + 1, s.node);
    keep(new Node(round, kept));
    dyn.last = new Node(round, null);
    let garbage = "";
    for (let k: i32 = 0; k < 8; k++) garbage += k;
  }
  let sum: i32 = 0;
  for (const h of holders) {
    let n = h.node;
    let steps: i32 = 0;
    while (n !== null) {
      if (steps >= 50) break;
      sum = (sum + n!.value) | 0;
      n = n!.next;
      steps++;
    }
    for (const it of h.items) sum = (sum + it.value) | 0;
    for (const k in h.byName) sum = (sum + h.byName[k]!.value) | 0;
  }
  let p = kept;
  while (p !== null) {
    sum = (sum + p.value) | 0;
    p = p.next;
  }
  return sum + (dyn.last as Node).value;
}
"#;

#[test]
fn incremental_marking_keeps_mutated_objects() {
    let run = |jit: bool, incremental: bool| -> (i32, u64) {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            gc: ts_lite::GcConfig {
                gc_percent: 25,
                min_heap: 32 << 10,
                incremental,
                memory_limit: 0,
            },
            ..VmConfig::default()
        });
        vm.load("mutate.ts", MUTATE).unwrap();
        let f = vm.get_func::<(), i32>("run").unwrap();
        let r = f.call(&mut vm, ()).unwrap();
        (r, vm.gc_stats().incremental_collections)
    };
    let (expected, _) = run(false, false);
    for jit in [false, true] {
        if jit && !cfg!(feature = "jit") {
            continue;
        }
        let (r, cycles) = run(jit, true);
        assert_eq!(r, expected, "jit: {jit}");
        assert!(cycles > 5, "incremental cycles ran: {cycles}");
    }
}

#[test]
fn pauses_are_recorded_and_memory_limit_collects_earlier() {
    let src = r#"
class Node {
  constructor(public next: Node | null, public v: i32) {}
}
let sink: Node | null = null;
export function run(): i32 {
  let keep: Node | null = null;
  for (let i: i32 = 0; i < 300000; i++) {
    sink = new Node(null, i);
    if (i % 4 === 0) keep = new Node(keep, i);
  }
  sink = null;
  let k: i32 = 0;
  while (keep !== null) {
    k++;
    keep = keep.next;
  }
  return k;
}
"#;
    let run = |memory_limit: usize| {
        let mut vm = Vm::with_config(VmConfig {
            gc: ts_lite::GcConfig {
                gc_percent: 100,
                min_heap: 4 << 20,
                incremental: true,
                memory_limit,
            },
            ..VmConfig::default()
        });
        vm.load("limit.ts", src).unwrap();
        let f = vm.get_func::<(), i32>("run").unwrap();
        assert_eq!(f.call(&mut vm, ()).unwrap(), 75000);
        vm.gc_stats()
    };
    let free = run(0);
    let limited = run(1 << 20);
    assert!(free.pauses > 0);
    assert_eq!(free.pause_buckets.iter().sum::<u64>(), free.pauses);
    assert!(free.pause_max_ns >= free.pause_total_ns / free.pauses);
    assert!(
        limited.collections > free.collections,
        "{} vs {}",
        limited.collections,
        free.collections
    );
}

#[test]
fn binary_tree_footprint_reflects_pointer_size() {
    let src = r#"
class Node {
    left: Node | null;
    right: Node | null;
    constructor(l: Node | null, r: Node | null) {
        this.left = l;
        this.right = r;
    }
}
function make(d: i32): Node {
    if (d <= 0) return new Node(null, null);
    return new Node(make(d - 1), make(d - 1));
}
function check(n: Node | null): i32 {
    if (n === null) return 0;
    return 1 + check(n.left) + check(n.right);
}
let root: Node | null = make(12);
export function count(): i32 {
    return check(root);
}
"#;
    let mut vm = Vm::new();
    vm.load("tree_size.ts", src).unwrap();
    let count = vm.get_func::<(), i32>("count").unwrap();
    assert_eq!(count.call(&mut vm, ()).unwrap(), 8191);
    let live = vm.gc_stats().bytes_in_use;
    if cfg!(feature = "compressed-ptrs") {
        // 8191 nodes * 16 B = 131_056 B (+ runtime single-char strings).
        assert!(
            live < 170_000,
            "expected compressed-ptrs tree live bytes < 170_000, got {live}"
        );
    } else {
        // 8191 nodes * 32 B = 262_112 B (+ runtime single-char strings).
        assert!(
            live >= 262_112,
            "expected uncompressed tree live bytes >= 262_112, got {live}"
        );
    }
}

#[test]
fn escape_analysis_eliminates_non_escaping_allocations() {
    let src = r#"
interface Area {
    area(): number;
}
class Rect implements Area {
    w: number;
    h: number;
    constructor(w: number, h: number) {
        this.w = w;
        this.h = h;
    }
    area(): number {
        return this.w * this.h;
    }
}
class Circle implements Area {
    r: number;
    constructor(r: number) {
        this.r = r;
    }
    area(): number {
        return this.r * this.r * 3;
    }
}
function makeRect(w: number, h: number): Area {
    return new Rect(w, h);
}
export function work(n: i32): number {
    let sum = 0;
    for (let i: i32 = 0; i < n; i++) {
        const p = new Rect(i, i + 1);
        const pair: [number, number] = [p.w, p.h];
        const nested = { a: new Rect(pair[0], 2), b: pair[1] };
        const shape = makeRect(nested.a.w, nested.b);
        sum += shape.area() + nested.a.h;
    }
    return sum;
}
export function keepCircle(): number {
    return new Circle(2).area();
}
"#;
    let mut vm = Vm::with_config(VmConfig {
        gc: ts_lite::GcConfig {
            gc_percent: 100,
            min_heap: 64 << 10,
            incremental: true,
            memory_limit: 0,
        },
        ..VmConfig::default()
    });
    vm.load("sra.ts", src).unwrap();
    let f = vm.get_func::<(i32,), f64>("work").unwrap();
    let before = vm.gc_stats();
    let res = f.call(&mut vm, (200_000,)).unwrap();
    let after = vm.gc_stats();
    assert!(res > 0.0);
    // 200,000 iterations * 4 objects/iter would be > 25 MB if not
    // scalar-replaced.
    assert_eq!(
        after.collections, before.collections,
        "non-escaping loop should trigger zero GC collections"
    );
    assert!(
        after.bytes_in_use <= before.bytes_in_use + 4096,
        "bytes_in_use grew from {} to {}",
        before.bytes_in_use,
        after.bytes_in_use
    );
}
