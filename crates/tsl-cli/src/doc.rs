//! Implementation of the `tsl doc` subcommand.

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

use ts_lite::Vm;
use tsl_doc::{generate_docs, write_html_site, DocConfig, ModuleCategory, ModuleInput, Theme};

use crate::{args::Settings, read_text, CommandResult, Failure};

pub(crate) const DOC_USAGE: &str = "\
usage: tsl doc [options] [file.ts | dir]...

Generate static HTML API documentation from TypeScript source files and TSDoc comments.
By default, includes all enabled standard library and built-in global APIs.

options:
  -o, --out <dir>       Output directory (default: docs-html)
  --title <title>       Documentation site title
  --theme <name>        Default color theme: auto, light, dark, tokyo-night, solarized, forest
  --no-std, --no-stdlib Exclude standard library and built-in prelude globals
  --no-prelude          Exclude built-in prelude globals only
  --exclude <pattern>   Exclude modules or file paths matching substring (repeatable)
  --custom-css <file>   Append custom CSS to the generated stylesheet
  --ext <module>        Include TS modules from a native extension
  --ext-dir <dir>       Include TS modules from extensions in a directory
  -h, --help            Show this help message";

pub(crate) fn run_doc(args: &[String]) -> CommandResult {
    let mut out_dir = PathBuf::from("docs-html");
    let mut title: Option<String> = None;
    let mut theme = Theme::Auto;
    let mut include_std = true;
    let mut include_prelude = true;
    let mut excludes: Vec<String> = Vec::new();
    let mut custom_css: Option<String> = None;
    let mut exts: Vec<String> = Vec::new();
    let mut ext_dirs: Vec<String> = Vec::new();
    let mut inputs: Vec<String> = Vec::new();

    let usage = |message: String| Failure::Usage(Some(message), DOC_USAGE);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || {
            let value = args.next().cloned();
            value.ok_or_else(|| usage(format!("option `{arg}` needs a value")))
        };
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{DOC_USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            "--no-std" | "--no-stdlib" => {
                include_std = false;
                include_prelude = false;
            }
            "--no-prelude" => include_prelude = false,
            "-o" | "--out" => out_dir = PathBuf::from(value()?),
            "--title" => title = Some(value()?),
            "--theme" => {
                let name = value()?;
                theme = Theme::parse(&name).ok_or_else(|| {
                    Failure::Setup(format!(
                        "unknown theme `{name}` (expected: auto, light, dark, tokyo-night, solarized, forest)"
                    ))
                })?;
            }
            "--exclude" => excludes.push(value()?.to_ascii_lowercase()),
            "--custom-css" => custom_css = Some(read_text(value()?)?),
            "--ext" => exts.push(value()?),
            "--ext-dir" => ext_dirs.push(value()?),
            other if other.starts_with('-') => {
                return Err(usage(format!("unknown option `{other}`")));
            }
            _ => inputs.push(arg.clone()),
        }
    }

    let is_excluded = |name: &str, label: Option<&str>| -> bool {
        if excludes.is_empty() {
            return false;
        }
        let n = name.to_ascii_lowercase();
        let l = label.map(str::to_ascii_lowercase);
        excludes
            .iter()
            .any(|pat| n.contains(pat) || l.as_deref().is_some_and(|s| s.contains(pat)))
    };

    let mut modules: Vec<ModuleInput> = Vec::new();

    // 1. User project files / directories
    for raw in &inputs {
        let path = Path::new(raw);
        if !path.exists() {
            return Err(Failure::Setup(format!("path `{raw}` does not exist")));
        }
        let mut files = Vec::new();
        collect_ts_files(path, &mut files)
            .map_err(|e| Failure::Other(format!("cannot scan `{raw}`: {e}")))?;
        files.sort();
        let base_dir = if path.is_dir() {
            Some(path)
        } else {
            path.parent()
        };
        for file in files {
            let rel = base_dir
                .and_then(|b| file.strip_prefix(b).ok())
                .unwrap_or(&file);
            let display_rel = rel.to_string_lossy().replace('\\', "/");
            let mod_name = display_rel
                .strip_suffix(".ts")
                .unwrap_or(&display_rel)
                .to_string();
            let full_label = file.to_string_lossy().replace('\\', "/");
            if is_excluded(&mod_name, Some(&full_label)) {
                continue;
            }
            let source = read_text(&file)?;
            modules.push(ModuleInput {
                name: mod_name,
                category: ModuleCategory::Project,
                source,
                source_label: Some(display_rel),
                include_unexported: false,
            });
        }
    }

    // 2. Standard library & loaded extensions' TS modules (never Rust host
    //    modules)
    if include_std || !exts.is_empty() || !ext_dirs.is_empty() {
        let settings = Settings {
            enable_std: include_std,
            exts,
            ext_dirs,
            ..Settings::default()
        };
        let vm = settings.vm(false, Vec::new())?;
        for (name, src) in vm.ts_modules() {
            if !include_std && ts_lite::Vm::is_builtin_std_module(name) {
                continue;
            }
            if is_excluded(name, None) {
                continue;
            }
            modules.push(ModuleInput {
                name: name.to_string(),
                category: ModuleCategory::Stdlib,
                source: src.to_string(),
                source_label: Some(name.to_string()),
                include_unexported: false,
            });
        }
    }

    // 3. Built-in prelude globals (merged into one pinned top-level `Globals`
    //    module)
    if include_prelude && !is_excluded("globals", Some("Globals")) {
        for (short, src) in Vm::prelude_sources() {
            if is_excluded(short, None) {
                continue;
            }
            modules.push(ModuleInput {
                name: short.to_string(),
                category: ModuleCategory::Globals,
                source: src.to_string(),
                source_label: Some(format!("prelude/{short}.ts")),
                include_unexported: true,
            });
        }
    }

    let site_title = title.unwrap_or_else(|| {
        if inputs.len() == 1 {
            let p = Path::new(&inputs[0]);
            p.file_stem()
                .or_else(|| p.file_name())
                .map(|s| format!("{} API", s.to_string_lossy()))
                .unwrap_or_else(|| "ts-lite API Documentation".to_string())
        } else {
            "ts-lite API Documentation".to_string()
        }
    });

    let site = generate_docs(
        DocConfig {
            title: site_title,
            description: None,
            default_theme: theme,
            custom_css,
        },
        &modules,
    );

    let total_symbols: usize = site.modules.iter().map(|m| m.items.len()).sum();
    write_html_site(&site, &out_dir).map_err(|e| {
        Failure::Other(format!(
            "failed to write documentation to `{}`: {e}",
            out_dir.display()
        ))
    })?;

    println!(
        "Generated documentation for {} module(s) ({} symbol(s)) -> {} (theme: {})",
        site.modules.len(),
        total_symbols,
        out_dir.join("index.html").display(),
        theme.as_str()
    );
    Ok(ExitCode::SUCCESS)
}

fn collect_ts_files(path: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if path.is_file() {
        if path.extension().and_then(|e| e.to_str()) == Some("ts") {
            out.push(path.to_path_buf());
        }
        return Ok(());
    }
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let p = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if p.is_dir() {
            if matches!(
                name_str.as_ref(),
                "node_modules" | "target" | ".git" | ".worktree" | "dist" | "docs-html"
            ) || name_str.starts_with('.')
            {
                continue;
            }
            collect_ts_files(&p, out)?;
        } else if p.extension().and_then(|e| e.to_str()) == Some("ts")
            && !name_str.ends_with(".d.ts")
        {
            out.push(p);
        }
    }
    Ok(())
}
