//! A project's `tsconfig.json` (`--tsconfig`): the module
//! settings tsc resolves imports with. Read are `extends` (a relative
//! path), `compilerOptions.baseUrl`, `paths`, `jsxImportSource` and
//! `skipLibCheck`, and `files`. The file may
//! have comments and trailing commas, as tsc allows.

use std::path::{Path, PathBuf};

use crate::config::{parse_json, JsonVal};

/// Reads the `tsconfig.json` at `path` and those it extends.
pub fn load(path: &str) -> Result<ts_lite::Project, String> {
    let mut settings = Settings::default();
    read(Path::new(path), &mut settings, 0)?;
    Ok(ts_lite::Project {
        paths: settings.paths.unwrap_or_default(),
        global_files: settings.files.unwrap_or_default(),
        jsx_import_source: settings.jsx_import_source,
        skip_lib_check: settings.skip_lib_check.unwrap_or(false),
        ..Default::default()
    })
}

/// The settings found so far; those of a file override those it extends.
#[derive(Default)]
struct Settings {
    paths: Option<Vec<(String, Vec<String>)>>,
    files: Option<Vec<String>>,
    jsx_import_source: Option<String>,
    skip_lib_check: Option<bool>,
}

fn read(path: &Path, out: &mut Settings, depth: usize) -> Result<(), String> {
    if depth > 16 {
        return Err(format!("`{}`: `extends` goes too deep", path.display()));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
    let JsonVal::Obj(root) = parse_json(&text).map_err(|e| format!("`{}`: {e}", path.display()))?
    else {
        return Err(format!("`{}`: not a JSON object", path.display()));
    };
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let options = match root.get("compilerOptions") {
        Some(JsonVal::Obj(o)) => Some(o),
        _ => None,
    };
    if out.files.is_none() {
        if let Some(JsonVal::Arr(xs)) = root.get("files") {
            out.files = Some(strings(xs).map(|f| join(&dir, f)).collect());
        }
    }
    if out.paths.is_none() {
        if let Some(JsonVal::Obj(paths)) = options.and_then(|o| o.get("paths")) {
            // Relative to `baseUrl` if set, else to this file's directory.
            let base = match options.and_then(|o| o.get("baseUrl")) {
                Some(JsonVal::Str(b)) => PathBuf::from(join(&dir, b)),
                _ => dir.clone(),
            };
            out.paths = Some(
                paths
                    .iter()
                    .map(|(pattern, targets)| {
                        let targets = match targets {
                            JsonVal::Arr(xs) => strings(xs).map(|t| join(&base, t)).collect(),
                            _ => Vec::new(),
                        };
                        (pattern.clone(), targets)
                    })
                    .collect(),
            );
        }
    }
    if out.jsx_import_source.is_none() {
        if let Some(JsonVal::Str(s)) = options.and_then(|o| o.get("jsxImportSource")) {
            out.jsx_import_source = Some(s.clone());
        }
    }
    if out.skip_lib_check.is_none() {
        if let Some(JsonVal::Bool(b)) = options.and_then(|o| o.get("skipLibCheck")) {
            out.skip_lib_check = Some(*b);
        }
    }
    if let Some(JsonVal::Str(parent)) = root.get("extends") {
        let mut p = dir.join(parent);
        if p.extension().is_none() {
            p.set_extension("json");
        }
        read(&p, out, depth + 1)?;
    }
    Ok(())
}

fn strings(xs: &[JsonVal]) -> impl Iterator<Item = &str> {
    xs.iter().filter_map(|x| match x {
        JsonVal::Str(s) => Some(s.as_str()),
        _ => None,
    })
}

/// `rel` relative to `dir`, normalized (`./`, `../`) with `/` separators.
fn join(dir: &Path, rel: &str) -> String {
    let joined = dir.join(rel).to_string_lossy().replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for p in joined.split('/') {
        match p {
            "." => {}
            ".." if parts.last().is_some_and(|l| *l != ".." && !l.is_empty()) => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}
