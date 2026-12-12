//! Differential fuzz testing across execution engines and GC modes.
//!
//! Deterministically generates diverse, type-valid TypeScript programs
//! exercising arithmetic, control flow, exceptions, classes & virtual
//! dispatch, interfaces, closures, escape analysis / SRA, arrays, strings,
//! unions, type predicates, and GC write barriers, and asserts identical
//! observable output across:
//! 1. Pure interpreter (`jit: false`)
//! 2. Eager JIT (`jit: true, jit_tier_calls: 0`)
//! 3. Tiered JIT (`jit: true, jit_tier_calls: 2`)
//! 4. JIT + `gc_stress` (`jit: true, gc_stress: true, min_heap: 4096`)

use std::sync::{Arc, Mutex};

use ts_lite::{GcConfig, Vm, VmConfig};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9e37_79b9_7f4a_7c15)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn range(&mut self, lo: i32, hi: i32) -> i32 {
        lo + (self.next() % (hi - lo + 1) as u64) as i32
    }

    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[(self.next() as usize) % xs.len()]
    }

    fn chance(&mut self, num: u64, den: u64) -> bool {
        (self.next() % den) < num
    }
}

fn gen_i32_expr(rng: &mut Rng, vars: &[&str], depth: usize) -> String {
    if depth == 0 || rng.chance(1, 3) {
        if !vars.is_empty() && rng.chance(2, 3) {
            return (*rng.pick(vars)).to_string();
        }
        return format!("i32({})", rng.range(-12, 12));
    }
    let a = gen_i32_expr(rng, vars, depth - 1);
    let b = gen_i32_expr(rng, vars, depth - 1);
    match rng.range(0, 6) {
        0 => format!("({a} + {b})"),
        1 => format!("({a} - {b})"),
        2 => format!("({a} * {b})"),
        3 => format!("({a} ^ {b})"),
        4 => format!("({a} & {b})"),
        5 => format!("({a} | {b})"),
        _ => format!("({a} / i32({}))", rng.range(1, 7)),
    }
}

fn generate_program(seed: u64) -> String {
    let mut rng = Rng::new(seed);
    let mut src = String::new();

    // Shared classes, interfaces, and predicates to exercise virtual dispatch,
    // devirtualization, escape analysis / SRA, unions, and GC write barriers.
    src.push_str(
        r#"
interface Calc {
  eval(k: i32): i32;
}
class BoxA implements Calc {
  a: i32;
  b: i32;
  tag: string;
  constructor(a: i32, b: i32, tag: string) {
    this.a = a;
    this.b = b;
    this.tag = tag;
  }
  eval(k: i32): i32 {
    return this.a * k + this.b;
  }
}
class BoxB implements Calc {
  v: i32;
  constructor(v: i32) {
    this.v = v;
  }
  eval(k: i32): i32 {
    return this.v - k;
  }
}
function isBoxA(x: BoxA | BoxB): x is BoxA {
  return "tag" in x;
}
function makeCalc(flag: boolean, x: i32): Calc {
  if (flag) return new BoxA(x, i32(3), "a");
  return new BoxB(x);
}
function recSum(n: i32, acc: i32): i32 {
  if (n <= 0) return acc;
  return recSum(n - i32(1), acc + n);
}
"#,
    );

    src.push_str("export function run(): string {\n");
    src.push_str("  let x: i32 = i32(1);\n");
    src.push_str("  let y: i32 = i32(2);\n");
    src.push_str("  let z: i32 = i32(3);\n");
    src.push_str("  const arr: i32[] = [i32(1), i32(2), i32(3)];\n");
    src.push_str("  const objs: (BoxA | BoxB)[] = [];\n");
    src.push_str("  let log = \"\";\n");

    let vars = ["x", "y", "z"];
    let n_stmts = rng.range(6, 12);
    for step in 0..n_stmts {
        match rng.range(0, 7) {
            0 => {
                // Arithmetic + local mutation
                let dst = *rng.pick(&vars);
                let rhs = gen_i32_expr(&mut rng, &vars, 2);
                src.push_str(&format!("  {dst} = {rhs};\n"));
            }
            1 => {
                // Bounded loop with non-escaping object + tuple (exercises SRA)
                let lim = rng.range(3, 12);
                let op = *rng.pick(&["+", "-", "^"]);
                src.push_str(&format!(
                    "  for (let i{step}: i32 = i32(0); i{step} < i32({lim}); i{step}++) {{\n"
                ));
                src.push_str(&format!("    const tmp = new BoxA(i{step}, x, \"t\");\n"));
                src.push_str("    const pair: [i32, i32] = [tmp.a, tmp.b];\n");
                src.push_str(&format!(
                    "    y = y {op} tmp.eval(i32(2)) + pair[0] + pair[1];\n"
                ));
                if rng.chance(1, 2) {
                    src.push_str(&format!("    if (i{step} === i32(2)) continue;\n"));
                }
                src.push_str("  }\n");
            }
            2 => {
                // Escaping objects into array + union narrowing via type
                // predicate & `in`
                let flag = if rng.chance(1, 2) { "true" } else { "false" };
                src.push_str(&format!(
                    "  const u{step}: BoxA | BoxB = {flag} ? new BoxA(x, y, \"u{step}\") : new BoxB(z);\n"
                ));
                src.push_str(&format!("  objs.push(u{step});\n"));
                src.push_str(&format!("  if (isBoxA(u{step})) {{\n"));
                src.push_str(&format!(
                    "    z = z + u{step}.eval(i32(3));\n    log += u{step}.tag;\n"
                ));
                src.push_str("  } else {\n");
                src.push_str(&format!("    z = z + u{step}.v;\n"));
                src.push_str("  }\n");
            }
            3 => {
                // Closure capturing mutable local + array higher-order function
                let mul = rng.range(1, 5);
                src.push_str(&format!("  let acc{step}: i32 = i32(0);\n"));
                src.push_str(&format!(
                    "  arr.forEach((v) => {{ acc{step} = acc{step} + v * i32({mul}) + x; }});\n"
                ));
                src.push_str(&format!("  x = x + acc{step};\n"));
                src.push_str(&format!("  arr.push(acc{step});\n"));
            }
            4 => {
                // Try / catch / finally with conditional throw
                let should_throw = if rng.chance(1, 2) { "true" } else { "false" };
                src.push_str("  try {\n");
                src.push_str(&format!(
                    "    const c{step} = makeCalc({should_throw}, x);\n"
                ));
                src.push_str(&format!("    y = y + c{step}.eval(i32(4));\n"));
                src.push_str(&format!(
                    "    if ({should_throw}) throw new Error(\"e{step}\");\n"
                ));
                src.push_str("    z = z + i32(11);\n");
                src.push_str("  } catch (e) {\n");
                src.push_str("    log += (e as Error).message;\n");
                src.push_str("    x = x ^ i32(7);\n");
                src.push_str("  } finally {\n");
                src.push_str("    z = z + i32(1);\n");
                src.push_str("  }\n");
            }
            5 => {
                // Bounded recursion + switch
                let depth = rng.range(2, 8);
                src.push_str(&format!("  const r{step} = recSum(i32({depth}), y);\n"));
                src.push_str(&format!("  switch (r{step} & i32(3)) {{\n"));
                src.push_str("    case i32(0): x = x + i32(5); break;\n");
                src.push_str("    case i32(1): y = y - i32(3); break;\n");
                src.push_str(&format!("    default: z = z + r{step}; break;\n"));
                src.push_str("  }\n");
            }
            6 => {
                // Generic arrow + optional tuple destructuring
                src.push_str(&format!(
                    "  const pick{step} = <T>(a: T, b: T): [T, T?] => [a, b];\n"
                ));
                src.push_str(&format!(
                    "  const [p{step}a, p{step}b = i32(0)] = pick{step}(x, y);\n"
                ));
                src.push_str(&format!("  x = p{step}a + p{step}b;\n"));
            }
            _ => {
                // Array mutation + pop/push + write barrier on `objs`
                src.push_str("  if (arr.length > 1) {\n");
                src.push_str("    const popped = arr.pop()!;\n");
                src.push_str("    arr[0] = arr[0] + popped;\n");
                src.push_str("  }\n");
                src.push_str("  if (objs.length > 0) {\n");
                src.push_str("    objs[0] = new BoxB(x + y);\n");
                src.push_str("  }\n");
            }
        }
    }

    src.push_str("  let objSum: i32 = i32(0);\n");
    src.push_str("  for (let i = 0; i < objs.length; i++) {\n");
    src.push_str("    const o = objs[i];\n");
    src.push_str("    objSum = objSum + (isBoxA(o) ? o.eval(i32(2)) : o.eval(i32(2)));\n");
    src.push_str("  }\n");
    src.push_str("  let arrSum: i32 = i32(0);\n");
    src.push_str("  for (const v of arr) arrSum = arrSum + v;\n");
    src.push_str("  console.log(x, y, z, objSum, arrSum, log);\n");
    src.push_str("  return `${x}:${y}:${z}:${objSum}:${arrSum}:${log}`;\n");
    src.push_str("}\n");
    src
}

fn run_mode(src: &str, cfg: VmConfig) -> (String, String) {
    let out = Arc::new(Mutex::new(Vec::<String>::new()));
    let out_cb = Arc::clone(&out);
    let mut vm = Vm::with_config(cfg);
    vm.set_console(move |_is_err, line| {
        out_cb.lock().unwrap().push(line.to_string());
    });
    vm.load("fuzz.ts", src)
        .unwrap_or_else(|e| panic!("failed to compile generated program:\n{src}\nerror: {e}"));
    let f = vm.get_func::<(), String>("run").unwrap();
    // Call 3 times so tiered JIT (jit_tier_calls = 2) transitions from interp
    // -> JIT mid-run!
    let r1 = f.call(&mut vm, ()).unwrap();
    let r2 = f.call(&mut vm, ()).unwrap();
    let r3 = f.call(&mut vm, ()).unwrap();
    assert_eq!(r1, r2, "non-deterministic result across calls:\n{src}");
    assert_eq!(r2, r3, "non-deterministic result across calls:\n{src}");
    let logs = out.lock().unwrap().join("\n");
    (r1, logs)
}

#[test]
fn fuzz_differential_interp_vs_jit_and_gc_stress() {
    type Mode = (&'static str, fn() -> VmConfig);
    let modes: [Mode; 4] = [
        ("interp", || VmConfig {
            jit: false,
            ..VmConfig::default()
        }),
        ("jit_eager", || VmConfig {
            jit: true,
            jit_tier_calls: 0,
            ..VmConfig::default()
        }),
        ("jit_tiered", || VmConfig {
            jit: true,
            jit_tier_calls: 2,
            ..VmConfig::default()
        }),
        ("jit_gc_stress", || VmConfig {
            jit: true,
            jit_tier_calls: 0,
            gc_stress: true,
            gc: GcConfig {
                gc_percent: 50,
                min_heap: 4096,
                incremental: true,
                memory_limit: 0,
                verify: false,
            },
            ..VmConfig::default()
        }),
    ];

    for seed in 1u64..=64 {
        let src = generate_program(seed);
        let expected = run_mode(&src, (modes[0].1)());
        for (name, make_cfg) in &modes[1..] {
            let actual = run_mode(&src, make_cfg());
            assert_eq!(
                actual, expected,
                "differential mismatch on seed {seed} in mode `{name}`!\n--- source ---\n{src}"
            );
        }
    }
}

#[test]
fn gc_incremental_vs_stw_vs_stress_heavy_mutation() {
    // Heavy mutation of large reference arrays + object graphs during
    // incremental chunked marking, comparing STW vs incremental vs gc_stress.
    let src = r#"
class Node {
  id: i32;
  child: Node | null;
  constructor(id: i32, child: Node | null) {
    this.id = id;
    this.child = child;
  }
}
export function run(): i32 {
  const big: (Node | null)[] = [];
  for (let i: i32 = i32(0); i < i32(8000); i++) {
    big.push(new Node(i, null));
  }
  // Mutate slots across the entire array while allocating garbage to stress
  // write barriers + chunked array scanning + dynamic pacer.
  for (let i: i32 = i32(0); i < i32(8000); i++) {
    const junk = new Node(i * i32(3), new Node(i, null));
    if ((i & i32(3)) === i32(0)) {
      big[i] = new Node(junk.id, big[i]);
    }
  }
  let sum: i32 = i32(0);
  for (let i: i32 = i32(0); i < i32(8000); i++) {
    const n = big[i];
    if (n !== null) {
      sum = sum + n.id;
      if (n.child !== null) {
        sum = sum + n.child.id;
      }
    }
  }
  return sum;
}
"#;
    let configs = [
        VmConfig {
            gc: GcConfig {
                incremental: false,
                min_heap: 32 << 10,
                ..GcConfig::default()
            },
            ..VmConfig::default()
        },
        VmConfig {
            gc: GcConfig {
                incremental: true,
                min_heap: 32 << 10,
                ..GcConfig::default()
            },
            ..VmConfig::default()
        },
        VmConfig {
            gc: GcConfig {
                incremental: true,
                min_heap: 32 << 10,
                memory_limit: 256 << 10,
                ..GcConfig::default()
            },
            ..VmConfig::default()
        },
    ];
    let mut results = Vec::new();
    for cfg in configs {
        let mut vm = Vm::with_config(cfg);
        vm.load("gc_heavy.ts", src).unwrap();
        let f = vm.get_func::<(), i32>("run").unwrap();
        results.push(f.call(&mut vm, ()).unwrap());
    }
    assert_eq!(results[0], results[1]);
    assert_eq!(results[1], results[2]);
}
