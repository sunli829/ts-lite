//! Project loading: tsconfig `paths` mapping, global declaration files and
//! `/// <reference path>` directives (design doc 11.16 stage 2).

use tsl_diagnostics::SourceMap;
use tsl_driver::Project;

/// A fresh directory with the given files; returns its path (with `/`).
fn tree(name: &str, files: &[(&str, &str)]) -> String {
    let dir = std::env::temp_dir().join(format!("tsl-project-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (path, text) in files {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir.to_string_lossy().replace('\\', "/")
}

fn check(dir: &str, main: &str, project: &Project) -> Vec<String> {
    let path = format!("{dir}/main.ts");
    let mut sources = SourceMap::new();
    let file = sources.add(path, main);
    let diags =
        tsl_driver::check_project(&mut sources, file, &tsl_driver::builtin_hosts(), project);
    diags.iter().map(|d| d.message.clone()).collect()
}

#[test]
fn paths_map_bare_modules() {
    let dir = tree(
        "paths",
        &[
            (
                "lib/core/index.ts",
                "export function one(): number { return 1; }",
            ),
            ("lib/extra.tsx", "export const two: number = 2;"),
        ],
    );
    let project = Project {
        paths: vec![
            ("core".into(), vec![format!("{dir}/lib/core")]),
            ("core/*".into(), vec![format!("{dir}/lib/*")]),
        ],
        global_files: vec![],
    };
    let main = r#"
import { one } from "core";
import { two } from "core/extra";
const n: number = one() + two;
"#;
    assert_eq!(check(&dir, main, &project), Vec::<String>::new());
    let errs = check(&dir, r#"import { one } from "nope";"#, &project);
    assert_eq!(errs.len(), 1, "{errs:?}");
}

#[test]
fn global_files_and_references() {
    let dir = tree(
        "globals",
        &[
            (
                "types/a.ts",
                "/// <reference path=\"./b.ts\" />\nfunction fromA(): number { return fromB() + 1; }",
            ),
            ("types/b.ts", "function fromB(): number { return 1; }"),
        ],
    );
    let project = Project {
        paths: vec![],
        global_files: vec![format!("{dir}/types/a.ts")],
    };
    let main = "const n: number = fromA() + fromB();";
    assert_eq!(check(&dir, main, &project), Vec::<String>::new());
    let missing = Project {
        paths: vec![],
        global_files: vec![format!("{dir}/types/missing.ts")],
    };
    assert_eq!(check(&dir, "const n = 1;", &missing).len(), 1);
}
