//! Garbage collection with natively compiled code.

use ts_lite::{Vm, VmConfig};

#[cfg(feature = "jit")]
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
                verify: false,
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
                verify: false,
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
        // 8191 nodes * 24 B = 196_584 B (+ runtime single-char strings).
        assert!(
            live >= 196_584,
            "expected uncompressed tree live bytes >= 196_584, got {live}"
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
            verify: false,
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

#[test]
fn weak_ref_map_and_set_reclaim_dead_targets() {
    let src = r#"
class Tag {
  constructor(public id: i32, public refBack: Tag | null = null) {}
}

let kept: Tag | null = new Tag(1);
let ephemeral: Tag | null = new Tag(2);
const wrKept = new WeakRef(kept);
const wrEph = new WeakRef(ephemeral);

const wm = new WeakMap<Tag, i32>();
wm.set(kept, 100);
wm.set(ephemeral, 200);

// Ephemeron cycle: value holds a strong reference back to the weak key.
const wmCycle = new WeakMap<Tag, Tag>();
let cycKey: Tag | null = new Tag(3);
function makeCycle(): WeakRef<Tag> {
  const cycVal = new Tag(30, cycKey);
  wmCycle.set(cycKey!, cycVal);
  return new WeakRef(cycVal);
}
const wrCycVal = makeCycle();

const ws = new WeakSet<Tag>();
ws.add(kept);
ws.add(ephemeral);

export function beforeGc(): string {
  const k = wrKept.deref();
  const e = wrEph.deref();
  const cv = wrCycVal.deref();
  return [
    k !== undefined ? "" + k.id : "gone",
    e !== undefined ? "" + e.id : "gone",
    cv !== undefined ? "" + cv.id : "gone",
    "" + wm.get(kept!),
    "" + wm.get(ephemeral!),
    "" + ws.has(kept!),
    "" + ws.has(ephemeral!),
  ].join(",");
}

export function dropTemps(): void {
  ephemeral = null;
  cycKey = null;
}

export function afterGc(): string {
  const k = wrKept.deref();
  const e = wrEph.deref();
  const cv = wrCycVal.deref();
  const hasKept = ws.has(kept!);
  ws.delete(kept!);
  const hasAfterDel = ws.has(kept!);
  return [
    k !== undefined ? "" + k.id : "gone",
    e !== undefined ? "" + e.id : "gone",
    cv !== undefined ? "" + cv.id : "gone",
    "" + wm.get(kept!),
    "" + hasKept,
    "" + hasAfterDel,
  ].join(",");
}

export function badWeakRef(): string {
  try {
    new WeakRef(42);
    return "no-error";
  } catch (e) {
    return e.name;
  }
}
"#;
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        vm.load("weak.ts", src).unwrap();
        let before = vm.get_func::<(), String>("beforeGc").unwrap();
        let drop_temps = vm.get_func::<(), ()>("dropTemps").unwrap();
        let after = vm.get_func::<(), String>("afterGc").unwrap();
        let bad = vm.get_func::<(), String>("badWeakRef").unwrap();

        assert_eq!(
            before.call(&mut vm, ()).unwrap(),
            "1,2,30,100,200,true,true"
        );
        assert_eq!(bad.call(&mut vm, ()).unwrap(), "TypeError");

        drop_temps.call(&mut vm, ()).unwrap();
        vm.collect_gc();
        assert_eq!(
            after.call(&mut vm, ()).unwrap(),
            "1,gone,gone,100,true,false"
        );
    }
}

#[test]
fn gc_verify_and_heap_dump() {
    let src = r#"
class Widget {
  constructor(public id: i32, public child: Widget | null = null) {}
}

let root: Widget[] = [];
export function run(): i32 {
  for (let i: i32 = 0; i < 400; i++) {
    root.push(new Widget(i, new Widget(i + 1000)));
  }
  // Mutate old containers with young objects to exercise generational write barriers.
  for (let round: i32 = 0; round < 40; round++) {
    for (let i: i32 = 0; i < 200; i++) {
      root[i].child = new Widget(round * 1000 + i);
    }
    let tmp: Widget[] = [];
    for (let j: i32 = 0; j < 300; j++) {
      tmp.push(new Widget(j));
    }
  }
  return root.length;
}
"#;
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            gc: ts_lite::GcConfig {
                gc_percent: 50,
                min_heap: 16 << 10,
                incremental: true,
                memory_limit: 0,
                verify: true,
            },
            ..VmConfig::default()
        });
        vm.load("verify.ts", src).unwrap();
        let run = vm.get_func::<(), i32>("run").unwrap();
        assert_eq!(run.call(&mut vm, ()).unwrap(), 400);

        vm.collect_gc();
        let dump = vm.heap_dump();
        let widgets = dump.iter().find(|e| e.name == "Widget");
        assert!(
            widgets.is_some_and(|w| w.count == 800 && w.bytes >= 800 * 16),
            "expected 800 live Widget instances in heap dump, got {dump:?}"
        );
    }
}

#[test]
fn dynamic_value_localization_eliminates_loop_boxing() {
    let src = r#"
export function sumAny(n: i32): number {
  let acc: any = 0;
  for (let i: i32 = 0; i < n; i++) {
    acc = acc + 1.5;
  }
  return acc as number;
}

export function unionLoop(n: i32): number {
  let x: number | string = 1;
  for (let i: i32 = 0; i < n; i++) {
    if (typeof x === "number") {
      x = x + 2;
    }
  }
  return typeof x === "number" ? x : -1;
}
"#;
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            gc: ts_lite::GcConfig {
                gc_percent: 100,
                min_heap: 64 << 10,
                incremental: true,
                memory_limit: 0,
                verify: false,
            },
            ..VmConfig::default()
        });
        vm.load("localize.ts", src).unwrap();
        let sum_any = vm.get_func::<(i32,), f64>("sumAny").unwrap();
        let union_loop = vm.get_func::<(i32,), f64>("unionLoop").unwrap();

        let before = vm.gc_stats();
        assert_eq!(sum_any.call(&mut vm, (100_000,)).unwrap(), 150_000.0);
        assert_eq!(union_loop.call(&mut vm, (100_000,)).unwrap(), 200_001.0);
        let after = vm.gc_stats();
        assert_eq!(
            after.collections, before.collections,
            "localized any/union loops should allocate zero boxed primitives (jit={jit})"
        );
        assert!(
            after.bytes_in_use <= before.bytes_in_use + 4096,
            "bytes_in_use grew from {} to {} (jit={jit})",
            before.bytes_in_use,
            after.bytes_in_use
        );
    }
}

#[test]
fn int_range_loop_narrowing_preserves_semantics() {
    let src = r#"
export function sumArray(n: i32): number {
  const arr: number[] = [];
  for (let i = 0; i < n; i++) {
    arr.push(i * 2 + 1);
  }
  let total = 0;
  for (let i = 0; i < arr.length; i++) {
    total += arr[i];
  }
  return total;
}

export function reverseAndBreak(): string {
  const arr: number[] = [10, 20, 30, 40, 50];
  let rev = 0;
  for (let i = arr.length - 1; i >= 0; i--) {
    rev = rev * 100 + arr[i];
  }
  let stopAt = 0;
  for (let i = 0; i < arr.length; i++) {
    if (arr[i] === 30) {
      stopAt = i;
      break;
    }
  }
  // Large bound exceeding i32::MAX must remain f64 and not overflow.
  let bigCount = 0;
  for (let i = 2_147_483_640; i < 2_147_483_660; i += 5) {
    bigCount += i;
  }
  return `${rev}|${stopAt}|${bigCount}`;
}
"#;
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        vm.load("int_range.ts", src).unwrap();
        let sum_arr = vm.get_func::<(i32,), f64>("sumArray").unwrap();
        let rev_break = vm.get_func::<(), String>("reverseAndBreak").unwrap();
        // Sum of first 1000 odd numbers = 1000^2 = 1_000_000
        assert_eq!(sum_arr.call(&mut vm, (1000,)).unwrap(), 1_000_000.0);
        // 2147483640 + 2147483645 + 2147483650 + 2147483655 = 8589934590
        assert_eq!(
            rev_break.call(&mut vm, ()).unwrap(),
            "5040302010|2|8589934590"
        );
    }
}
