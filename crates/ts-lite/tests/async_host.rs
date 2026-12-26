//! Async host functions and driving the VM's promises from Rust (M6.2).

use std::{
    cell::RefCell,
    future::Future,
    pin::Pin,
    rc::Rc,
    task::{Context, Poll},
};

use ts_lite::{HostError, HostModule, Vm};

/// Ready after being polled `n` times (waking itself each time).
struct Later<T> {
    n: u32,
    value: Option<T>,
}

impl<T: Unpin> Future for Later<T> {
    type Output = T;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        if self.n == 0 {
            return Poll::Ready(self.value.take().expect("polled after completion"));
        }
        self.n -= 1;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

fn later<T: Unpin>(n: u32, value: T) -> Later<T> {
    Later {
        n,
        value: Some(value),
    }
}

fn vm_with_host(log: Rc<RefCell<Vec<String>>>) -> Vm {
    let mut vm = Vm::new();
    let sink = log.clone();
    vm.register_module(
        HostModule::new("host:io")
            .async_func("slowDouble", |x: i32, polls: i32| {
                later(polls as u32, Ok::<i32, HostError>(x * 2))
            })
            .async_func("readText", |name: String| async move {
                if name == "missing" {
                    Err(HostError::msg(format!("no file {name}")))
                } else {
                    Ok(format!("contents of {name}"))
                }
            })
            .async_func("sleep", |polls: i32| later(polls as u32, ()))
            .func("log", move |s: String| sink.borrow_mut().push(s)),
    )
    .unwrap();
    vm
}

#[test]
fn async_host_functions_settle_promises() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut vm = vm_with_host(log.clone());
    vm.load(
        "io.ts",
        r#"
import { slowDouble, readText, sleep, log } from "host:io";
async function main(): Promise<void> {
  log("start");
  // Both calls run concurrently; the faster one finishes first.
  const a = slowDouble(10, 3);
  const b = slowDouble(1, 1);
  b.then((v: number): void => log("b first " + v));
  const x = await a;
  log("a " + x);
  log(await readText("notes.txt"));
  try {
    await readText("missing");
  } catch (e) {
    log("caught " + e.message);
  }
  await sleep(2);
  log("slept");
}
main().then((x: undefined): void => log("done"));
log("loaded");
"#,
    )
    .unwrap();
    // `load` ran the code up to the first host future.
    assert_eq!(*log.borrow(), ["start", "loaded"]);
    vm.block_on_idle().unwrap();
    assert_eq!(
        *log.borrow(),
        [
            "start",
            "loaded",
            "b first 2",
            "a 20",
            "contents of notes.txt",
            "caught no file missing",
            "slept",
            "done"
        ]
    );
}

#[test]
fn an_embedder_runs_the_timers() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut vm = vm_with_host(log.clone());
    let start = std::time::Instant::now();
    vm.load(
        "timers.ts",
        r#"
import { log } from "host:io";
let n = 0;
const id = setInterval((): void => {
  n++;
  log("tick " + n);
  if (n === 3) clearInterval(id);
}, 1000);
setTimeout((): void => log("once"), 1500);
const gone = setTimeout((): void => log("never"), 500);
clearTimeout(gone);
"#,
    )
    .unwrap();
    // No tokio runtime: the embedder asks when, then runs what is due.
    let first = vm.next_timer().expect("a timer");
    assert!(first >= start + std::time::Duration::from_millis(1000));
    vm.run_timers(start).unwrap();
    assert!(log.borrow().is_empty());
    let mut at = start;
    for _ in 0..5 {
        at += std::time::Duration::from_millis(1000);
        vm.run_timers(at).unwrap();
    }
    assert_eq!(*log.borrow(), ["tick 1", "once", "tick 2", "tick 3"]);
    assert_eq!(vm.next_timer(), None);
}

#[test]
fn run_until_idle_is_a_future() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut vm = vm_with_host(log.clone());
    vm.load(
        "io.ts",
        r#"
import { slowDouble, log } from "host:io";
async function go(): Promise<void> {
  log("got " + (await slowDouble(21, 2)));
}
go();
"#,
    )
    .unwrap();
    // Drive it with a hand-written executor loop over `poll_pending`.
    let waker = std::task::Waker::noop();
    let mut cx = Context::from_waker(waker);
    let mut fut = std::pin::pin!(vm.run_until_idle());
    let mut polls = 0;
    let result = loop {
        polls += 1;
        if let Poll::Ready(r) = fut.as_mut().poll(&mut cx) {
            break r;
        }
    };
    result.unwrap();
    assert!(polls >= 3, "the host future needed several polls");
    assert_eq!(*log.borrow(), ["got 42"]);
}

#[test]
fn declarations_show_promises() {
    let vm = vm_with_host(Rc::new(RefCell::new(Vec::new())));
    let decl = vm.host_declarations();
    assert!(
        decl.contains("export function slowDouble(arg0: number, arg1: number): Promise<number>;"),
        "{decl}"
    );
    assert!(
        decl.contains("export function sleep(arg0: number): Promise<void>;"),
        "{decl}"
    );
}
