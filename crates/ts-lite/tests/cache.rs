//! `Vm::load_cached`: a compiled module kept on disk, used until something
//! it was compiled from changes.

use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use ts_lite::{FileModules, HostModule, Input, Inputs, Project, Vm};

struct Run {
    app: &'static str,
    options: &'static str,
    module: &'static str,
    host: bool,
}

const FIRST: Run = Run {
    app: r#"import { a } from "./a"; import { m } from "m"; import t from "./t.txt";
export function run(): string { return a() + m() + t; }"#,
    options: "",
    module: "export function m(): string { return \"m\"; }",
    host: false,
};

/// Loads the app of directory `dir`; whether from the cache, and its result.
fn load(dir: &Path, r: &Run) -> (bool, String) {
    let mut vm = Vm::new();
    vm.set_project(Project {
        file_modules: FileModules(Some(Arc::new(|path: &str| {
            let text = std::fs::read_to_string(path).ok()?;
            path.ends_with(".txt")
                .then(|| format!("export default {text:?};"))
        }))),
        ..Default::default()
    });
    vm.register_ts_module("m", r.module).unwrap();
    if r.host {
        vm.register_module(HostModule::new("host:x").func("x", || 1.0))
            .unwrap();
    }
    let app = dir.join("app.ts").to_string_lossy().replace('\\', "/");
    let hit = vm
        .load_cached(&app, r.app, &dir.join("cache"), r.options)
        .unwrap();
    let run = vm.get_func::<(), String>("run").unwrap();
    (hit, run.call(&mut vm, ()).unwrap())
}

#[test]
fn used_until_something_changes() {
    let dir = std::env::temp_dir().join(format!("tsl-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("a")).unwrap();
    let put = |file: &str, text: &str| std::fs::write(dir.join(file), text).unwrap();
    // (`./a` is `a/index.ts` until there is an `a.ts`.)
    put(
        "a/index.ts",
        "export function a(): string { return \"1\"; }",
    );
    put("t.txt", "t");
    let of = |hit: bool, text: &str| (hit, text.to_owned());
    assert_eq!(load(&dir, &FIRST), of(false, "1mt"));
    assert_eq!(load(&dir, &FIRST), of(true, "1mt"));
    // An imported file.
    put(
        "a/index.ts",
        "export function a(): string { return \"2\"; }",
    );
    assert_eq!(load(&dir, &FIRST), of(false, "2mt"));
    assert_eq!(load(&dir, &FIRST), of(true, "2mt"));
    // A file found before it.
    put("a.ts", "export function a(): string { return \"3\"; }");
    assert_eq!(load(&dir, &FIRST), of(false, "3mt"));
    assert_eq!(load(&dir, &FIRST), of(true, "3mt"));
    // A file module.
    put("t.txt", "u");
    assert_eq!(load(&dir, &FIRST), of(false, "3mu"));
    assert_eq!(load(&dir, &FIRST), of(true, "3mu"));
    // A registered module, the host functions, the source, the options.
    let module = Run {
        module: "export function m(): string { return \"n\"; }",
        ..FIRST
    };
    assert_eq!(load(&dir, &module), of(false, "3nu"));
    assert_eq!(load(&dir, &module), of(true, "3nu"));
    let host = Run {
        host: true,
        ..module
    };
    assert_eq!(load(&dir, &host), of(false, "3nu"));
    let source = Run {
        app: "export function run(): string { return \"app\"; }",
        ..FIRST
    };
    assert_eq!(load(&dir, &source), of(false, "app"));
    assert_eq!(load(&dir, &source), of(true, "app"));
    let options = Run {
        options: "o",
        ..source
    };
    assert_eq!(load(&dir, &options), of(false, "app"));
    assert_eq!(load(&dir, &source), of(true, "app"));
    // A damaged file is compiled anew.
    for e in std::fs::read_dir(dir.join("cache")).unwrap() {
        let path = e.unwrap().path();
        let mut bytes = std::fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        std::fs::write(&path, bytes).unwrap();
    }
    assert_eq!(load(&dir, &source), of(false, "app"));
    assert_eq!(load(&dir, &source), of(true, "app"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The embedder's own list of what a compilation read is filled too.
#[test]
fn fills_the_embedders_inputs() {
    let dir = std::env::temp_dir().join(format!("tsl-cache-inputs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let a = "export const a = 1;";
    std::fs::write(dir.join("a.ts"), a).unwrap();
    let app = dir.join("app.ts").to_string_lossy().replace('\\', "/");
    let list = Arc::new(Mutex::new(Vec::new()));
    let mut vm = Vm::new();
    vm.set_project(Project {
        inputs: Inputs(Some(list.clone())),
        ..Default::default()
    });
    let source = "import { a } from \"./a\"; export function run(): number { return a; }";
    let hit = vm.load_cached(&app, source, &dir.join("cache"), "");
    assert!(!hit.unwrap());
    let read = list.lock().unwrap();
    let is_a = |i: &Input| matches!(i, Input::Read(p, t) if p.ends_with("a.ts") && t == a);
    assert!(read.iter().any(is_a), "{read:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A module compiled while it could import a host module is not used once
/// it may not.
#[test]
fn checks_who_may_import_a_host_module() {
    let dir = std::env::temp_dir().join(format!("tsl-cache-private-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let load = |importers: Option<&str>| {
        let mut module = HostModule::new("host:x").func("x", || 1.0);
        if let Some(name) = importers {
            module = module.private_to([name]);
        }
        let mut vm = Vm::new();
        vm.register_module(module).unwrap();
        let source = "import { x } from \"host:x\"; export function run(): number { return x(); }";
        vm.load_cached("app.ts", source, &dir, "")
    };
    assert!(!load(None).unwrap());
    assert!(load(None).unwrap());
    assert!(load(Some("other")).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}
