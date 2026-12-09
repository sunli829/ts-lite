//! Tests of host classes: Rust values as TypeScript objects.

use std::{cell::Cell, rc::Rc};

use ts_lite::{Error, HostClass, HostError, HostModule, HostRef, Vm, VmConfig};

struct Account {
    owner: String,
    balance: i64,
    /// Counts drops.
    drops: Rc<Cell<u32>>,
}

impl Drop for Account {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
    }
}

struct Bank {
    total: i64,
}

fn bank_module(drops: Rc<Cell<u32>>) -> HostModule {
    let d = drops.clone();
    HostModule::new("host:bank")
        .class(
            HostClass::<Account>::new("Account")
                .constructor(
                    move |owner: String, start: i64| -> Result<Account, HostError> {
                        if start < 0 {
                            return Err(HostError::range_error("negative opening balance"));
                        }
                        Ok(Account {
                            owner,
                            balance: start,
                            drops: d.clone(),
                        })
                    },
                )
                .method("deposit", |a: &mut Account, amount: i64| {
                    a.balance += amount;
                    a.balance
                })
                .method("owner", |a: &mut Account| a.owner.clone())
                .method(
                    "withdraw",
                    |a: &mut Account, amount: i64| -> Result<(), HostError> {
                        if amount > a.balance {
                            return Err(HostError::msg("insufficient funds"));
                        }
                        a.balance -= amount;
                        Ok(())
                    },
                )
                .method("richer", |a: &mut Account, b: HostRef<Account>| {
                    a.balance > b.balance
                }),
        )
        .class(
            HostClass::<Bank>::new("Bank")
                .constructor(|| Bank { total: 0 })
                .method("add", |bank: &mut Bank, a: HostRef<Account>| {
                    bank.total += a.balance;
                    bank.total
                }),
        )
        .func("richest", |accounts: Vec<HostRef<Account>>| {
            accounts.into_iter().max_by_key(|a| a.balance)
        })
}

#[test]
fn host_objects_are_created_and_used_from_typescript() {
    let src = r#"
import { Account, Bank, richest } from "host:bank";
function open(name: string, start: i64): Account { return new Account(name, start); }
export function run(): string {
  const a = open("ann", i64(100));
  const b = new Account("bob", i64(50));
  a.deposit(i64(25));
  let out = a.owner() + " " + a.deposit(i64(0)) + " " + b.owner() + " " + a.richer(b);
  try {
    b.withdraw(i64(80));
  } catch (e) {
    out += " [" + e.message + "]";
  }
  try {
    new Account("eve", i64(-1));
  } catch (e) {
    if (e instanceof RangeError) {
      out += " [range: " + e.message + "]";
    }
  }
  const bank = new Bank();
  bank.add(a);
  out += " total " + bank.add(b);
  const all: Account[] = [b, a, new Account("cy", i64(1))];
  const top = richest(all);
  out += " top " + (top === null ? "none" : top.owner());
  const none = richest([]);
  out += " " + (none === null) + " " + (top === a) + " " + typeof a;
  return out;
}
export function garbage(n: i32): i32 {
  let k: i32 = 0;
  for (let i: i32 = 0; i < n; i++) {
    const t = new Account("tmp", i64(i));
    k += i32(t.deposit(i64(1)));
  }
  return k;
}
"#;
    for jit in [false, true] {
        let drops = Rc::new(Cell::new(0));
        let mut vm = Vm::with_config(VmConfig {
            jit,
            gc_stress: true,
            ..VmConfig::default()
        });
        vm.register_module(bank_module(drops.clone())).unwrap();
        vm.load("bank.ts", src).unwrap();
        let run = vm.get_func::<(), String>("run").unwrap();
        assert_eq!(
            run.call(&mut vm, ()).unwrap(),
            "ann 125 bob true [insufficient funds] [range: negative opening balance] \
             total 175 top ann true true object"
        );
        // Unreachable objects are dropped by the collector.
        let garbage = vm.get_func::<(i32,), i32>("garbage").unwrap();
        assert_eq!(garbage.call(&mut vm, (100,)).unwrap(), 5050);
        assert!(drops.get() >= 100, "dropped {}", drops.get());
        // The rest when the VM is dropped.
        drop(vm);
        assert_eq!(drops.get(), 103);
    }
}

#[test]
fn host_classes_are_checked() {
    let compile = |src: &str| -> String {
        let mut vm = Vm::new();
        vm.register_module(bank_module(Rc::new(Cell::new(0))))
            .unwrap();
        match vm.load("bank.ts", src) {
            Err(Error::Compile { rendered, .. }) => rendered,
            other => panic!("expected a compile error, got {other:?}"),
        }
    };
    let e = compile(
        r#"import { Account } from "host:bank"; const a = new Account("x", i64(1)); a.close();"#,
    );
    assert!(
        e.contains("TSL2010") && e.contains("has no method `close`"),
        "{e}"
    );
    let e = compile(r#"import { Account } from "host:bank"; const a = new Account(1, i64(1));"#);
    assert!(e.contains("TSL2001"), "{e}");
    let e = compile(r#"import { Account } from "host:bank"; const a: Account = "x";"#);
    assert!(e.contains("TSL2001"), "{e}");
    let e = compile(r#"import { Account } from "host:bank"; const a = Account("x", i64(1));"#);
    assert!(e.contains("TSL2005"), "{e}");
}

#[test]
fn host_classes_appear_in_declarations() {
    let mut vm = Vm::new();
    vm.register_module(bank_module(Rc::new(Cell::new(0))))
        .unwrap();
    let dts = vm.host_declarations();
    assert!(
        dts.contains(
            "  export class Account {\n    constructor(arg0: string, arg1: i64);\n    \
             deposit(arg0: i64): i64;\n"
        ),
        "{dts}"
    );
    assert!(
        dts.contains("  export function richest(arg0: Account[]): Account | null;"),
        "{dts}"
    );
}

#[test]
fn class_declarations_round_trip_through_the_checker() {
    let mut vm = Vm::new();
    vm.register_module(bank_module(Rc::new(Cell::new(0))))
        .unwrap();
    let mut sources = ts_lite::SourceMap::new();
    let decl = sources.add("bank.d.ts", vm.host_declarations());
    let (hosts, diags) = tsl_driver::host_declarations(&sources, decl);
    assert!(diags.is_empty(), "{}", sources.render_all(&diags));
    let check = |sources: &mut ts_lite::SourceMap, src: &str| {
        let file = sources.add("use.ts", src);
        let diags = tsl_driver::check(sources, file, &hosts);
        sources.render_all(&diags)
    };
    let ok = check(
        &mut sources,
        r#"import { Account, Bank, richest } from "host:bank";
const a = new Account("x", i64(1));
const b: Bank = new Bank();
const n: i64 = b.add(a) + a.deposit(i64(2));
const r: Account | null = richest([a]);
const s: string = a.owner();"#,
    );
    assert_eq!(ok, "");
    let bad = check(
        &mut sources,
        r#"import { Account } from "host:bank"; const a = new Account("x", i64(1)); a.fly();"#,
    );
    assert!(bad.contains("TSL2010"), "{bad}");
}
