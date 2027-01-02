//! The programs of `tests/run` and `tests/compat` as JavaScript, run by
//! Node.js: what they print must be what they print in nshs. Those that
//! differ are listed with the reason ([`DIFFERENT`]); see
//! `docs/platforms.md`.
//!
//! Skipped without `node`. `NSHS_TEST_FILTER=<substring>` runs the cases
//! whose path contains it.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
};

use nshs::{Error, JsOptions, Type, Vm};

/// A value is only as its type says when nshs checks it: conversions of
/// `any`, arrays written through a wider type, `JSON.parse<T>`.
const CHECKS: &str = "checked at run time in nshs";
/// An error's text, a stack trace or how `console.log` shows a value.
const TEXT: &str = "the engine's own text";
/// Something the host has to provide.
const HOST: &str = "declared but not there: another error";
/// `obj.method` read as a value has its `this` in nshs.
const BOUND: &str = "methods read as values are bound";
/// JSX is for a framework's compiler.
const JSX: &str = "JSX stays as it is";

const DIFFERENT: &[(&str, &str)] = &[
    ("run/async/any_as_promise.ts", CHECKS),
    ("run/async/generator_return_throw_and_enums.ts", HOST),
    ("run/async/promise_retype.ts", CHECKS),
    ("run/basics/symbols.ts", "an iterator is also iterable"),
    (
        "run/builtins/array_callback_bounds.ts",
        "arrays have no holes",
    ),
    (
        "run/builtins/array_errors.ts",
        "an index out of range throws",
    ),
    (
        "run/builtins/buffer_view.ts",
        "`Buffer.slice` copies, as in QuickJS's library",
    ),
    ("run/builtins/json.ts", TEXT),
    ("run/builtins/json_parse_typed.ts", CHECKS),
    ("run/builtins/newer_members.ts", TEXT),
    ("run/builtins/typed_arrays_inspect.ts", TEXT),
    ("run/classes/accessors.ts", BOUND),
    (
        "run/classes/dicts.ts",
        "`in` does not look at `Object`'s members",
    ),
    (
        "run/classes/fields_for_methods.ts",
        "fields that set methods of the base come first",
    ),
    ("run/classes/iface_method_values.ts", BOUND),
    (
        "run/classes/replace_methods.ts",
        "methods cannot be replaced at run time",
    ),
    (
        "run/functions/function_text.ts",
        "a function's text is its source",
    ),
    ("run/generics/cast_to_never.ts", CHECKS),
    ("run/imports/import_meta.ts", "the program is another"),
    ("run/jsx/elements.tsx", JSX),
    ("run/jsx/ref_assign.tsx", JSX),
    ("run/jsx/text.tsx", JSX),
    ("run/runtime/flow_checked.ts", CHECKS),
    ("run/runtime/inline_frames.ts", TEXT),
    ("run/runtime/replaced_array_method.ts", CHECKS),
    ("run/runtime/stack_texts.ts", TEXT),
    ("run/types/entries_of_other_types.ts", CHECKS),
    ("run/types/any_call_callback_param.ts", CHECKS),
    ("run/types/any_cast_generic_members.ts", CHECKS),
    ("run/types/any_ops.ts", CHECKS),
    ("run/types/any_to_function.ts", CHECKS),
    ("run/types/any_to_object.ts", CHECKS),
    ("run/types/any_to_object_tuple.ts", CHECKS),
    ("run/types/any_writes_checked.ts", CHECKS),
    ("run/types/array_covariance.ts", CHECKS),
    ("run/types/array_used_as_types.ts", CHECKS),
    ("run/types/as_downcast_checked.ts", CHECKS),
    ("run/types/as_function_downcast.ts", CHECKS),
    ("run/types/class_views_checked.ts", CHECKS),
    ("run/types/caught_error_properties.ts", CHECKS),
    (
        "run/types/closure_assigned_narrowing.ts",
        "a `null` read as a number is NaN",
    ),
    ("run/types/decl_file_types.ts", HOST),
    ("run/types/define_property.ts", CHECKS),
    ("run/types/implicit_open.ts", CHECKS),
    ("run/types/method_as_optional_function.ts", CHECKS),
    ("run/types/narrow_checked.ts", CHECKS),
    ("run/types/property_covariance_checked.ts", CHECKS),
    ("run/types/tag_writes.ts", CHECKS),
    ("run/types/this_types_and_ambient.ts", HOST),
    ("run/types/tuple_rest_checked.ts", CHECKS),
    ("run/types/tuple_rest_stored.ts", CHECKS),
    ("run/types/tuple_writes.ts", CHECKS),
    ("run/types/unknown_interface_fields_checked.ts", CHECKS),
];

/// What the test harness gives programs: `print`, and in `tests/run` a
/// `console` that says which stream it writes to.
const HARNESS: &str = r#"
import { writeSync } from "node:fs";
import { format } from "node:util";
globalThis.print = (s) => writeSync(1, String(s) + "\n");
if (process.argv[1].replaceAll("\\", "/").includes("/run/")) {
  for (const k of ["log", "info", "debug"]) console[k] = (...a) => print("console.log: " + format(...a));
  for (const k of ["error", "warn"]) console[k] = (...a) => print("console.error: " + format(...a));
}
process.on("uncaughtException", (e) => {
  writeSync(1, `uncaught ${e?.name}: ${e?.message}\n`);
  process.exit(0);
});
"#;

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).expect("tests directory") {
        let path = e.expect("dir entry").path();
        if path.is_dir() {
            if path.file_name().is_none_or(|n| n != "modules") {
                collect(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "ts" || e == "tsx")
            && path.with_extension("out").exists()
        {
            out.push(path);
        }
    }
}

/// `text` without the lines of stack traces (places in the output).
fn without_frames(text: &str) -> String {
    text.trim_end()
        .lines()
        .filter(|l| !l.trim_start().starts_with("at ") || !l.starts_with("  "))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `node --import` takes a module specifier, not a path: on Windows a bare
/// `C:\...` path reads as a URL with scheme `c:`, so pass a `file://` URL.
fn file_url(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    let path = path
        .replace('%', "%25")
        .replace(' ', "%20")
        .replace('#', "%23")
        .replace('?', "%3F");
    if path.starts_with('/') {
        format!("file://{path}")
    } else {
        format!("file:///{path}")
    }
}

fn run(case: &Path, harness: &Path, dir: &Path) -> Result<(), String> {
    let mut vm = Vm::new();
    vm.register_fn("print", &[Type::Str], Type::Void, |_, _| Ok(0))
        .expect("print");
    let options = JsOptions {
        runtime: "nshs-runtime.js".into(),
        files: true,
        ..JsOptions::default()
    };
    let source = fs::read_to_string(case).expect("read case");
    let path = case.to_string_lossy();
    let program = vm
        .compile_js(&path, &source, &options)
        .map_err(|e| match e {
            Error::Compile { rendered, .. } => rendered,
            e => e.to_string(),
        })?;
    let main = program.write(dir).expect("write the output");
    let out = Command::new("node")
        .args(["--expose-gc", "--import"])
        .arg(file_url(harness))
        .arg(main)
        .env("TZ", "UTC")
        .env("LC_ALL", "en_US.UTF-8")
        .output()
        .expect("run node");
    let want = fs::read_to_string(case.with_extension("out")).expect("read the expected output");
    let want = without_frames(&want.replace("\r\n", "\n"));
    let got = without_frames(&String::from_utf8_lossy(&out.stdout));
    if want == got {
        return Ok(());
    }
    let line = want
        .lines()
        .zip(got.lines())
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| want.lines().count().min(got.lines().count()));
    let at = |t: &str| t.lines().nth(line).unwrap_or("<end>").to_owned();
    Err(format!(
        "line {}: expected {:?}, got {:?}\n{}",
        line + 1,
        at(&want),
        at(&got),
        String::from_utf8_lossy(&out.stderr)
    ))
}

#[test]
fn programs_print_the_same_in_node() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: no `node`");
        return;
    }
    let root = fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests"))
        .expect("tests directory");
    let mut cases = Vec::new();
    collect(&root.join("run"), &mut cases);
    collect(&root.join("compat"), &mut cases);
    cases.sort();
    if let Ok(filter) = std::env::var("NSHS_TEST_FILTER") {
        cases.retain(|c| c.to_string_lossy().contains(&filter));
    }
    let out = std::env::temp_dir().join(format!("nshs-js-{}", std::process::id()));
    fs::create_dir_all(&out).expect("temporary directory");
    fs::write(out.join("package.json"), "{\"type\":\"module\"}").expect("write");
    let harness = out.join("harness.mjs");
    fs::write(&harness, HARNESS).expect("write");

    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..threads {
            std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn_scoped(s, || {
                    while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let name = case.strip_prefix(&root).expect("a test").to_string_lossy();
                        let name = name.replace('\\', "/");
                        let dir = out.join(Path::new(&name).with_extension(""));
                        let known = DIFFERENT.iter().find(|d| d.0 == name);
                        let failure = match (run(case, &harness, &dir), known) {
                            (Ok(()), None) | (Err(_), Some(_)) => continue,
                            (Ok(()), Some((_, why))) => {
                                format!("prints the same, but is listed as different ({why})")
                            }
                            (Err(e), None) => e,
                        };
                        failures
                            .lock()
                            .expect("failures")
                            .push(format!("{name}: {failure}"));
                    }
                })
                .expect("start a thread");
        }
    });
    let _ = fs::remove_dir_all(&out);
    let mut failures = failures.into_inner().expect("failures");
    failures.sort();
    assert!(
        failures.is_empty(),
        "{} of {} cases:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}
