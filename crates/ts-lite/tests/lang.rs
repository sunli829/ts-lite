//! Language snapshot tests.
//!
//! * `tests/run/*.ts`: the program is run with a `print(s: string)` host
//!   function; its output (plus an `uncaught ...` line for a runtime error)
//!   must equal `*.out`. Every program runs twice, the second time with
//!   `gc_stress` (a collection after every allocation); both runs must print
//!   the same.
//! * `tests/check/*.ts`: the program must fail to compile; the rendered
//!   diagnostics must equal `*.err`.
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

fn cases(kind: &str) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(tests_dir(kind))
        .expect("tests directory")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "ts"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no test cases in tests/{kind}");
    files
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().to_string()
}

fn run_case(path: &Path) -> String {
    let normal = run_with(path, VmConfig::default());
    let stressed = run_with(
        path,
        VmConfig {
            gc_stress: true,
            ..VmConfig::default()
        },
    );
    if normal != stressed {
        return format!("{normal}\n--- differs under gc_stress:\n{stressed}");
    }
    normal
}

fn run_with(path: &Path, config: VmConfig) -> String {
    let source = fs::read_to_string(path).expect("read test");
    let out = Rc::new(RefCell::new(String::new()));
    let sink = out.clone();
    let mut vm = Vm::with_config(config);
    vm.register_fn("print", &[Type::Str], Type::Void, move |cx, args| {
        let mut o = sink.borrow_mut();
        o.push_str(cx.str(args[0]));
        o.push('\n');
        Ok(0)
    })
    .unwrap();
    let name = file_name(path);
    match vm.load(&name, &source) {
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
