//! Tests for precompiled `.tslc` binary modules (`CompiledModule`,
//! `Vm::compile`, `Vm::load_compiled`, `Vm::load_bytes`).

use ts_lite::{CompiledModule, Error, Type, Vm, VmConfig};

const COMPLEX_SRC: &str = r#"
import { Buffer } from "buffer";
import { URL } from "url";

interface Item {
  name: string;
  count: number;
}

class Boxed<T> {
  constructor(public value: T) {}
}

let asyncSum: number = 0;

async function computeAsync(n: number): Promise<number> {
  return n * 3 + 1;
}

async function initAsync(): Promise<void> {
  asyncSum = await computeAsync(10);
}
initAsync();

export function processItems(json: string, prefix: string): string[] {
  const items = JSON.parse<Item[]>(json);
  const out: string[] = [];
  const re = /^([a-z]+)-(\d+)$/;
  for (let i: number = 0; i < items.length; i++) {
    const it = items[i];
    const b = new Boxed<number>(it.count * 2);
    const m = re.exec(it.name);
    const tag = m !== null ? `${m[1]}#${m[2]}` : it.name;
    out.push(`${prefix}:${tag}=${b.value}`);
  }
  return out;
}

export function urlAndBuffer(raw: string): string {
  const u = new URL(raw);
  const hex = Buffer.from(u.pathname, "utf8").toString("hex");
  return `${u.hostname}|${hex}`;
}

export function getAsyncSum(): number {
  return asyncSum;
}

export function maybeDouble(x: OptionOrNull): number | null {
  if (x === null) return null;
  return x * 2;
}
type OptionOrNull = number | null;
"#;

#[test]
fn compiled_module_roundtrip_jit_and_interpreter() {
    let mut compiler = Vm::new();
    let compiled = compiler.compile("complex.ts", COMPLEX_SRC).unwrap();
    assert!(compiled.has_mir());
    let bytes = compiled.to_bytes().unwrap();
    assert!(CompiledModule::is_tslc(&bytes));

    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        vm.load_bytes(&bytes).unwrap();
        vm.block_on_idle().unwrap();

        let process = vm
            .get_func::<(String, String), Vec<String>>("processItems")
            .unwrap();
        let res = process
            .call(
                &mut vm,
                (
                    r#"[{"name":"cpu-4","count":3},{"name":"mem","count":5}]"#.into(),
                    "ok".into(),
                ),
            )
            .unwrap();
        assert_eq!(res, vec!["ok:cpu#4=6", "ok:mem=10"]);

        let ub = vm.get_func::<(String,), String>("urlAndBuffer").unwrap();
        assert_eq!(
            ub.call(&mut vm, ("https://example.org/hi".into(),))
                .unwrap(),
            "example.org|2f6869"
        );

        let async_sum = vm.get_func::<(), i32>("getAsyncSum").unwrap();
        assert_eq!(async_sum.call(&mut vm, ()).unwrap(), 31);

        let maybe = vm
            .get_func::<(Option<i32>,), Option<i32>>("maybeDouble")
            .unwrap();
        assert_eq!(maybe.call(&mut vm, (Some(21),)).unwrap(), Some(42));
        assert_eq!(maybe.call(&mut vm, (None,)).unwrap(), None);
    }
}

#[test]
fn stripped_mir_binary_is_smaller_and_runs_in_interpreter() {
    let mut compiler = Vm::new();
    let mut compiled = compiler.compile("complex.ts", COMPLEX_SRC).unwrap();
    let full_bytes = compiled.to_bytes().unwrap();
    compiled.strip_mir();
    assert!(!compiled.has_mir());
    let slim_bytes = compiled.to_bytes().unwrap();
    assert!(
        slim_bytes.len() < full_bytes.len(),
        "stripped ({}) should be smaller than full ({})",
        slim_bytes.len(),
        full_bytes.len()
    );

    // Loading a MIR-stripped binary on a JIT-enabled VM gracefully runs
    // interpreted.
    let mut vm = Vm::with_config(VmConfig {
        jit: true,
        ..VmConfig::default()
    });
    vm.load_bytes(&slim_bytes).unwrap();
    vm.block_on_idle().unwrap();
    let async_sum = vm.get_func::<(), i32>("getAsyncSum").unwrap();
    assert_eq!(async_sum.call(&mut vm, ()).unwrap(), 31);
}

#[test]
fn invalid_or_mismatched_tslc_binaries_are_rejected() {
    assert!(!CompiledModule::is_tslc(b"not-a-binary"));
    assert!(matches!(
        CompiledModule::from_bytes(b"not-a-binary"),
        Err(Error::Binary(_))
    ));

    let mut compiler = Vm::new();
    let compiled = compiler
        .compile("tiny.ts", "export function f(): number { return 7; }")
        .unwrap();
    let mut bytes = compiled.to_bytes().unwrap();

    // Truncated stream fails cleanly.
    assert!(matches!(
        CompiledModule::from_bytes(&bytes[..bytes.len() - 3]),
        Err(Error::Binary(_))
    ));

    // Trailing garbage fails cleanly.
    let mut with_extra = bytes.clone();
    with_extra.push(0x42);
    assert!(matches!(
        CompiledModule::from_bytes(&with_extra),
        Err(Error::Binary(_))
    ));

    // Wrong format version fails cleanly.
    let mut bad_ver = bytes.clone();
    bad_ver[4..8].copy_from_slice(&99u32.to_le_bytes());
    assert!(matches!(
        CompiledModule::from_bytes(&bad_ver),
        Err(Error::Binary(_))
    ));

    // Unknown header flag (bit 0, formerly `compressed-ptrs`) fails on load.
    let mut bad_flags = bytes.clone();
    let flags = u32::from_le_bytes(bad_flags[8..12].try_into().unwrap()) ^ 1;
    bad_flags[8..12].copy_from_slice(&flags.to_le_bytes());
    let mut vm = Vm::new();
    assert!(matches!(vm.load_bytes(&bad_flags), Err(Error::Binary(_))));

    // Different host function table fails on load.
    let mut vm_extra_host = Vm::new();
    vm_extra_host
        .register_fn("extraHost", &[], Type::I32, |_, _| Ok(1))
        .unwrap();
    assert!(matches!(
        vm_extra_host.load_bytes(&bytes),
        Err(Error::Binary(_))
    ));

    // Valid binary loads cleanly on a matching VM.
    bytes.shrink_to_fit();
    let mut vm_ok = Vm::new();
    vm_ok.load_bytes(&bytes).unwrap();
    let f = vm_ok.get_func::<(), i32>("f").unwrap();
    assert_eq!(f.call(&mut vm_ok, ()).unwrap(), 7);
}

/// The passes of a large program run on several threads: what they compile
/// is what one thread does.
#[test]
fn threads_do_not_change_the_program() {
    let mut source = String::from("let total = 0;\n");
    for i in 0..1500 {
        source.push_str(&format!(
            "function add{i}(a: number, b?: number): number {{\n  \
               let s = a;\n  \
               for (let i = 0; i < 3; i++) s += i * (b ?? {i});\n  \
               return s;\n}}\n\
             function twice{i}(xs: number[]): number {{\n  \
               return add{i}(xs[0] ?? 1) + add{i}(xs.length, 2);\n}}\n\
             total += twice{i}([{i}, 2]);\n"
        ));
    }
    let compile = || Vm::new().compile("big.ts", &source).unwrap();
    let threads = compile().to_bytes().unwrap();
    let alone = tsl_mir::par::alone(compile).to_bytes().unwrap();
    assert!(threads == alone);
}

/// The types of exports come back: a recursive alias, a host class (this
/// VM's own), a plain one.
#[test]
fn exported_types_come_back() {
    struct Counter(f64);
    let vm = || {
        let mut vm = Vm::new();
        vm.register_module(
            ts_lite::HostModule::new("host:c").class(
                ts_lite::HostClass::<Counter>::new("Counter")
                    .constructor(|n: f64| Counter(n))
                    .method("get", |c: &mut Counter| c.0),
            ),
        )
        .unwrap();
        vm
    };
    let source = r#"
import { Counter } from "host:c";
type Tree = string | Tree[];
export function depth(t: Tree): number {
  return typeof t === "string" ? 0 : 1 + Math.max(0, ...t.map(depth));
}
export function make(n: number): Counter { return new Counter(n); }
export function run(name: string | null): number { return make(depth([["a"], "b"])).get(); }
"#;
    let bytes = vm().compile("t.ts", source).unwrap().to_bytes().unwrap();
    let mut b = vm();
    b.load_bytes(&bytes).unwrap();
    let run = b.get_func::<(Option<String>,), f64>("run").unwrap();
    assert_eq!(run.call(&mut b, (None,)).unwrap(), 2.0);
    assert!(b
        .get_func::<(f64,), ts_lite::HostRef<Counter>>("make")
        .is_ok());
}
