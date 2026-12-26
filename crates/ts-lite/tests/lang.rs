//! Language snapshot tests.
//!
//! * `tests/run/**/*.ts` (and `.tsx`): the program is run with a `print(s:
//!   string)` host function; its output (plus an `uncaught ...` line for a
//!   runtime error) must equal `*.out`. Every program runs in six modes
//!   (interpreter, native code, and mixed frames, with incremental GC and
//!   `gc_stress`); all must print the same.
//! * `tests/check/**/*.ts` (and `.tsx`): the program must fail to compile; the
//!   rendered diagnostics must equal `*.err`.
//! * `tests/compat/**/*.ts`: plain TypeScript run as it is; what it prints with
//!   `console.log` (plus `uncaught Name: message` for an uncaught error) must
//!   equal `*.out`, which `tests/compat/bless.mjs` writes from the official
//!   compiler and Node.js (never from ts-lite: `TSL_BLESS` does not write
//!   them).
//! * Any subdirectory named `modules/` holds helper modules imported by cases
//!   in its parent directory and is not executed as standalone test cases.
//!
//! Set `TSL_BLESS=1` to write the current results as the expected ones
//! (cases that fail outright, e.g. modes that disagree, are never written),
//! and `TSL_TEST_FILTER=<substring>` to run only the cases whose path
//! contains it. Cases run in parallel; every failure is reported.

use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
};

use ts_lite::{Error, Type, Vm, VmConfig};

fn tests_dir(kind: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests")
        .join(kind)
}

fn collect_cases(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .expect("tests directory")
        .map(|e| e.expect("dir entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "modules") {
                continue;
            }
            collect_cases(&path, out);
        } else if path.extension().is_some_and(|e| e == "ts" || e == "tsx") {
            out.push(path);
        }
    }
}

fn cases(kind: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_cases(&tests_dir(kind), &mut files);
    assert!(!files.is_empty(), "no test cases in tests/{kind}");
    files
}

/// Registers the files of `tests/<kind>/modules/` (imported by the cases)
/// as `modules/<file>`.
fn add_modules(vm: &mut Vm, case: &Path) {
    let dir = case.parent().expect("case directory").join("modules");
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for e in entries {
        let p = e.expect("dir entry").path();
        let text = fs::read_to_string(&p).expect("read module");
        vm.add_source(&format!("modules/{}", file_name(&p)), &text)
            .expect("add module");
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().to_string()
}

/// The output of a case, or why it failed regardless of the expectation.
type CaseResult = Result<String, String>;

fn run_case(path: &Path) -> CaseResult {
    run_modes(path, false)
}

/// Runs a case in every mode; `compat`: as a compatibility case.
fn run_modes(path: &Path, compat: bool) -> CaseResult {
    // The interpreter alone, then with native code, then with every other
    // function compiled (so that native and interpreted frames alternate);
    // some also with a collection after every allocation. All must print
    // the same.
    // Lazy and eager compilation alternate between the modes.
    type Select = Option<fn(u32, &str) -> bool>;
    let even: Select = Some(|i, _| i % 2 == 0);
    let odd: Select = Some(|i, _| i % 2 == 1);
    // The modes without `gc_stress` use a tiny heap, so that incremental
    // collections (with the write barrier) run all the time.
    let modes = [
        ("interpreter + incremental gc", false, false, true, None),
        ("interpreter + gc_stress", false, true, true, None),
        ("jit (lazy) + incremental gc", true, false, true, None),
        ("jit (eager) + gc_stress", true, true, false, None),
        ("mixed (even, lazy) + gc_stress", true, true, true, even),
        (
            "mixed (odd, eager) + incremental gc",
            true,
            false,
            false,
            odd,
        ),
    ];
    let mut first: Option<String> = None;
    for (name, jit, gc_stress, jit_lazy, jit_select) in modes {
        let out = run_with(
            path,
            compat,
            VmConfig {
                jit,
                gc_stress,
                jit_lazy,
                jit_select,
                // The lazy modes go over to native code in the middle of
                // loops: at once with `gc_stress`, else after some rounds.
                jit_loop_rounds: if gc_stress { 1 } else { 16 },
                gc: ts_lite::GcConfig {
                    gc_percent: 25,
                    min_heap: 16 << 10,
                    incremental: true,
                    memory_limit: 0,
                    verify: false,
                },
                ..VmConfig::default()
            },
        )?;
        match &first {
            None => first = Some(out),
            Some(expected) if *expected != out => {
                return Err(format!(
                    "the output differs in mode `{name}`:\n{}",
                    diff(expected, &out)
                ));
            }
            Some(_) => {}
        }
    }
    Ok(first.unwrap())
}

fn run_with(path: &Path, compat: bool, config: VmConfig) -> CaseResult {
    let source = fs::read_to_string(path).expect("read test");
    let out = Rc::new(RefCell::new(String::new()));
    let sink = out.clone();
    let mut vm = Vm::with_config(config);
    vm.register_fn("print", &[Type::Str], Type::Void, move |cx, args| {
        let mut o = sink.borrow_mut();
        o.push_str(&cx.str(args[0]));
        o.push('\n');
        Ok(0)
    })
    .unwrap();
    let sink = out.clone();
    vm.set_console(move |err, s| {
        let mut o = sink.borrow_mut();
        if !compat {
            o.push_str(if err {
                "console.error: "
            } else {
                "console.log: "
            });
        } else if err {
            // (Node writes `console.error` to the standard error.)
            return;
        }
        o.push_str(s);
        o.push('\n');
    });
    let name = file_name(path);
    add_modules(&mut vm, path);
    // The module, then the event loop (timers).
    match vm.load(&name, &source).and_then(|()| vm.block_on_idle()) {
        Ok(()) => {}
        Err(Error::Compile { rendered, .. }) => {
            return Err(format!("it failed to compile:\n{rendered}"));
        }
        Err(e) if compat => {
            // The error only, without the stack (as `bless.mjs` writes).
            let e = e.to_string();
            let first = e.lines().next().unwrap_or("");
            out.borrow_mut().push_str(&format!("uncaught {first}\n"));
        }
        Err(e) => out.borrow_mut().push_str(&format!("uncaught {e}\n")),
    }
    let s = out.borrow().clone();
    Ok(s)
}

fn check_case(path: &Path) -> CaseResult {
    let source = fs::read_to_string(path).expect("read test");
    let name = file_name(path);
    let mut vm = Vm::new();
    vm.register_fn("print", &[Type::Str], Type::Void, |_, _| Ok(0))
        .unwrap();
    add_modules(&mut vm, path);
    match vm.load(&name, &source) {
        Err(Error::Compile { rendered, .. }) => Ok(rendered),
        Ok(()) => Err("it compiled, but a check test must fail to compile".into()),
        Err(e) => Err(format!("unexpected error {e}")),
    }
}

/// The first line where `expected` and `actual` differ, with a few lines
/// of context, then both texts in full.
fn diff(expected: &str, actual: &str) -> String {
    let (e, a): (Vec<&str>, Vec<&str>) = (expected.lines().collect(), actual.lines().collect());
    let at = e
        .iter()
        .zip(&a)
        .position(|(x, y)| x != y)
        .unwrap_or(e.len().min(a.len()));
    let from = at.saturating_sub(2);
    let show = |lines: &[&str]| -> String {
        lines
            .iter()
            .enumerate()
            .skip(from)
            .take(at - from + 3)
            .map(|(i, l)| format!("{}{:>4} | {l}\n", if i == at { ">" } else { " " }, i + 1))
            .collect()
    };
    format!(
        "first difference at line {}:\n--- expected:\n{}--- actual:\n{}--- full expected:\n{expected}--- full actual:\n{actual}",
        at + 1,
        show(&e),
        show(&a)
    )
}

/// Stack size of the worker threads (native code recurses on the machine
/// stack; address space only).
const STACK_SIZE: usize = 256 << 20;

fn compare(kind: &str, ext: &str, f: fn(&Path) -> CaseResult) {
    let bless = std::env::var_os("TSL_BLESS").is_some() && kind != "compat";
    let filter = std::env::var("TSL_TEST_FILTER").ok();
    let cases: Vec<PathBuf> = cases(kind)
        .into_iter()
        .filter(|c| {
            filter
                .as_deref()
                .is_none_or(|f| c.to_string_lossy().contains(f))
        })
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failures = std::sync::Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .stack_size(STACK_SIZE)
                .spawn_scoped(scope, || loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(case) = cases.get(i) else {
                        return;
                    };
                    let result = std::panic::catch_unwind(|| f(case))
                        .unwrap_or_else(|_| Err("it panicked".into()));
                    if let Some(msg) = check_result(case, ext, bless, result) {
                        failures.lock().unwrap().push((i, msg));
                    }
                })
                .expect("start a test worker");
        }
    });
    let mut failures = failures.into_inner().unwrap();
    failures.sort();
    let report: Vec<String> = failures.into_iter().map(|(_, m)| m).collect();
    assert!(
        report.is_empty(),
        "{} of {} cases failed:\n{}",
        report.len(),
        cases.len(),
        report.join("\n")
    );
}

/// Compares (or with `bless`, writes) the result of `case`; the failure
/// message, if any.
fn check_result(case: &Path, ext: &str, bless: bool, result: CaseResult) -> Option<String> {
    let actual = match result {
        Ok(out) => out.replace("\r\n", "\n"),
        Err(why) => return Some(format!("=== {}: {why}", case.display())),
    };
    let expected_path = case.with_extension(ext);
    if bless {
        fs::write(&expected_path, &actual).expect("write expectation");
        return None;
    }
    let Ok(expected) = fs::read_to_string(&expected_path) else {
        return Some(format!(
            "=== {}: missing `{}` (run with TSL_BLESS=1 to create it)",
            case.display(),
            expected_path.display()
        ));
    };
    let expected = expected.replace("\r\n", "\n");
    (actual != expected).then(|| format!("=== {}: {}", case.display(), diff(&expected, &actual)))
}

#[test]
fn run_programs() {
    compare("run", "out", run_case);
}

#[test]
fn compat_programs() {
    compare("compat", "out", |p| run_modes(p, true));
}

#[test]
fn check_diagnostics() {
    compare("check", "err", check_case);
}
