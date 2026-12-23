//! Checks files of an nsh app with nsh's JSX compiler as the transform:
//! `cargo run -p nsh-jsx --example check -- <app dir> <file>...` (the app
//! dir holds `.nsh/tsconfig.json`; the files are relative to it). Prints
//! each file's errors.

use std::sync::Arc;

use nsh_jsx::NshJsx;
use ts_lite::{Project, Severity, Transforms, Vm};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let app = args[0].replace('\\', "/");
    let types = format!("{app}/.nsh/types");
    let rt = format!("{}/rt.d.ts", env!("CARGO_MANIFEST_DIR").replace('\\', "/"));
    let project = Project {
        paths: vec![
            ("nsh-rt".into(), vec![rt]),
            ("nsh".into(), vec![format!("{types}/nsh/index.d.ts")]),
            ("nsh/*".into(), vec![format!("{types}/nsh/*.d.ts")]),
            ("*".into(), vec![format!("{types}/*.d.ts")]),
        ],
        global_files: ["globals", "assets", "tokens", "translations"]
            .iter()
            .map(|f| format!("{types}/nsh/{f}.d.ts"))
            .collect(),
        jsx_import_source: Some("nsh".into()),
        skip_lib_check: true,
        transforms: Transforms(vec![Arc::new(NshJsx {
            runtime: "nsh-rt".into(),
            ..Default::default()
        })]),
        ..Default::default()
    };
    let mut failed = 0;
    for f in &args[1..] {
        let path = format!("{app}/{f}");
        let Ok(text) = std::fs::read_to_string(&path) else {
            println!("== {f}: cannot read");
            continue;
        };
        let mut vm = Vm::new();
        vm.set_project(project.clone());
        let r = vm.check(&path, &text, &[]).expect("checked");
        let mut errors = r.diagnostics.clone();
        errors.retain(|d| d.severity == Severity::Error);
        if errors.is_empty() {
            println!("== {f}: ok");
        } else {
            failed += 1;
            println!("== {f}: {} errors", errors.len());
            println!("{}", vm.render(&errors));
        }
    }
    println!("{failed} of {} files with errors", args.len() - 1);
}
