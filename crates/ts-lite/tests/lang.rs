//! Language snapshot tests.
//!
//! * `tests/run/**/*.ts`: the program is run with a `print(s: string)` host
//!   function; its output (plus an `uncaught ...` line for a runtime error)
//!   must equal `*.out`. Every program runs in six modes (interpreter, native
//!   code, and mixed frames, with incremental GC and `gc_stress`); all must
//!   print the same.
//! * `tests/check/**/*.ts`: the program must fail to compile; the rendered
//!   diagnostics must equal `*.err`.
//! * Any subdirectory named `modules/` holds helper modules imported by cases
//!   in its parent directory and is not executed as standalone test cases.
//!
//! Set `TSL_BLESS=1` to write the current results as the expected ones.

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
        } else if path.extension().is_some_and(|e| e == "ts") {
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
        vm.add_source(&format!("modules/{}", file_name(&p)), &text);
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().to_string()
}

fn run_case(path: &Path) -> String {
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
            VmConfig {
                jit,
                gc_stress,
                jit_lazy,
                jit_select,
                gc: ts_lite::GcConfig {
                    gc_percent: 25,
                    min_heap: 16 << 10,
                    incremental: true,
                    memory_limit: 0,
                    verify: false,
                },
                ..VmConfig::default()
            },
        );
        match &first {
            None => first = Some(out),
            Some(expected) if *expected != out => {
                return format!(
                    "{expected}
--- differs in mode `{name}`:
{out}"
                );
            }
            Some(_) => {}
        }
    }
    first.unwrap()
}

fn run_with(path: &Path, config: VmConfig) -> String {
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
        o.push_str(if err {
            "console.error: "
        } else {
            "console.log: "
        });
        o.push_str(s);
        o.push('\n');
    });
    let name = file_name(path);
    add_modules(&mut vm, path);
    // The module, then the event loop (timers).
    match vm.load(&name, &source).and_then(|()| vm.block_on_idle()) {
        Ok(()) => {}
        Err(Error::Compile { rendered, .. }) => {
            panic!("{name} failed to compile:\n{rendered}")
        }
        Err(e) => out.borrow_mut().push_str(&format!("uncaught {e}\n")),
    }
    let s = out.borrow().clone();
    s
}

fn check_case(path: &Path) -> String {
    let source = fs::read_to_string(path).expect("read test");
    let name = file_name(path);
    let mut vm = Vm::new();
    vm.register_fn("print", &[Type::Str], Type::Void, |_, _| Ok(0))
        .unwrap();
    add_modules(&mut vm, path);
    match vm.load(&name, &source) {
        Err(Error::Compile { rendered, .. }) => rendered,
        Ok(()) => panic!("{name} compiled, but a check test must fail to compile"),
        Err(e) => panic!("{name}: unexpected error {e}"),
    }
}

fn compare(kind: &str, ext: &str, f: fn(&Path) -> String) {
    let bless = std::env::var_os("TSL_BLESS").is_some();
    let mut failures = Vec::new();
    for case in cases(kind) {
        let actual = f(&case).replace("\r\n", "\n");
        let expected_path = case.with_extension(ext);
        if bless {
            fs::write(&expected_path, &actual).expect("write expectation");
            continue;
        }
        let expected = fs::read_to_string(&expected_path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        if actual != expected {
            failures.push(format!(
                "--- {}\n--- expected:\n{expected}\n--- actual:\n{actual}",
                case.display()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn run_programs() {
    compare("run", "out", run_case);
}

#[test]
fn check_diagnostics() {
    compare("check", "err", check_case);
}
