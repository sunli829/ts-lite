//! Programs as JavaScript modules (`Vm::compile_js`).

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use tsl_diagnostics::{codes, Diagnostic, Diagnostics, FileId, Span};
use tsl_js::Program;

use crate::{render_errors_first, Error, Result, Vm};

pub use tsl_js::{Jsx, RUNTIME as JS_RUNTIME};

/// How [`Vm::compile_js`] emits a program.
#[derive(Clone, Debug)]
pub struct JsOptions {
    pub jsx: Jsx,
    /// The specifier modules import the runtime ([`JS_RUNTIME`]) by, those
    /// that need it.
    pub runtime: String,
    /// Whether to make source maps.
    pub source_maps: bool,
    /// Whether the modules are to be files an engine loads as they are:
    /// imports name [`JsModule::file`]s (and `runtime` is one, next to the
    /// others: see [`JsProgram::write`]). Otherwise they stay as written,
    /// for a bundler.
    pub files: bool,
    /// Whether the modules are still TypeScript, for a bundler that takes
    /// the types out itself: only what TypeScript does not have is
    /// rewritten ([`JsModule::changed`]), every line where it was.
    pub keep_types: bool,
}

impl Default for JsOptions {
    fn default() -> Self {
        Self {
            jsx: Jsx::default(),
            runtime: "ts-lite/runtime".into(),
            source_maps: true,
            files: false,
            keep_types: false,
        }
    }
}

/// A program as JavaScript: its own modules, the root first. Modules that
/// are not files of the program (the embedder's, imported by name) stay
/// imports: the engine's host has to provide them.
#[derive(Debug)]
pub struct JsProgram {
    pub modules: Vec<JsModule>,
    runtime: String,
}

impl JsProgram {
    /// Writes the modules (compiled with [`JsOptions::files`]), their
    /// source maps and the runtime to directory `dir`; returns the root's
    /// file.
    pub fn write(&self, dir: &Path) -> std::io::Result<PathBuf> {
        let write = |file: &str, text: &str| {
            let path = dir.join(file);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, text)
        };
        for m in &self.modules {
            match &m.map {
                Some(map) => {
                    let name = m.file.rsplit('/').next().unwrap_or(&m.file);
                    let code = format!("{}\n//# sourceMappingURL={name}.map\n", m.code.trim_end());
                    write(&m.file, &code)?;
                    write(&format!("{}.map", m.file), map)?;
                }
                None => write(&m.file, &m.code)?,
            }
        }
        write(&self.runtime, JS_RUNTIME)?;
        Ok(dir.join(&self.modules[0].file))
    }
}

/// The length of the directory (with its `/`) all of `paths` are in.
fn common_directory(paths: &[&str]) -> usize {
    let first = paths[0].replace('\\', "/");
    let mut len = first.rfind('/').map_or(0, |i| i + 1);
    for p in &paths[1..] {
        let p = p.replace('\\', "/");
        while !p.starts_with(&first[..len]) {
            len = first[..len - 1].rfind('/').map_or(0, |i| i + 1);
        }
    }
    len
}

/// The specifier of file `to` in file `from`, both relative to one
/// directory.
fn relative(from: &str, to: &str) -> String {
    let from: Vec<&str> = from.split('/').collect();
    let to: Vec<&str> = to.split('/').collect();
    let dirs = |p: &[&str]| p.len() - 1;
    let same = (0..dirs(&from).min(dirs(&to)))
        .take_while(|&i| from[i] == to[i])
        .count();
    let up = dirs(&from) - same;
    let start = if up == 0 {
        "./".to_owned()
    } else {
        "../".repeat(up)
    };
    start + &to[same..].join("/")
}

#[derive(Debug)]
pub struct JsModule {
    /// The source file (the name given to [`Vm::compile_js`], or the
    /// resolved path of an imported one).
    pub path: String,
    /// Where it goes as a file: relative to the modules' common directory,
    /// `.js` for `.ts` (see [`JsOptions::files`]).
    pub file: String,
    pub code: String,
    /// Whether `code` is not the source as it is (`false` only with
    /// [`JsOptions::keep_types`]).
    pub changed: bool,
    /// The source map (JSON).
    pub map: Option<String>,
    /// The imports of other modules of the program: specifier and path.
    pub imports: Vec<(String, String)>,
}

impl Vm {
    /// Type-checks the program as [`Vm::compile`] does and gives its
    /// modules as JavaScript, for a JavaScript engine to run. Nothing is
    /// loaded into this VM.
    ///
    /// The JavaScript is the source without its types: values are the
    /// engine's own, and what ts-lite checks at run time (a conversion of
    /// `any` to a type) is not checked, as in TypeScript.
    pub fn compile_js(
        &mut self,
        name: &str,
        source: &str,
        options: &JsOptions,
    ) -> Result<JsProgram> {
        self.validate_extension_requires()?;
        let file = self.sources.add(name, source);
        let checked =
            tsl_driver::check_modules(&mut self.sources, file, &self.host_sigs, &self.project);
        // (What is slow in ts-lite's own VM is not in the engine's.)
        let mut modules = checked.map_err(|mut d| {
            d.retain(|d| !d.is_perf());
            self.compile_error(d)
        })?;
        modules.warnings.retain(|d| !d.is_perf());
        self.warnings = modules.warnings;
        let links: HashMap<(&str, &str), &str> = modules
            .links
            .iter()
            .map(|l| ((l.from.as_str(), l.specifier.as_str()), l.to.as_str()))
            .collect();
        // (Every module's names: what is only a type may come from any.)
        let sources = &self.sources;
        let all = (0..sources.len()).map(|i| {
            let f = sources.file(FileId(i as u32));
            (f.name.as_str(), f.text.as_str())
        });
        // (The embedder's modules hold what they declare.)
        let host = |path: &str| !modules.files.iter().any(|f| sources.file(*f).name == path);
        let program = Program::with_hosts(all, &host, &|from, spec| {
            links.get(&(from, spec)).map(|to| (*to).to_owned())
        });
        let mut out = Vec::new();
        let mut diags = Diagnostics::new();
        let own: Vec<&str> = modules
            .files
            .iter()
            .map(|f| sources.file(*f).name.as_str())
            .collect();
        let root = common_directory(&own);
        let output = |path: &str| {
            let path = path.replace('\\', "/");
            let path = path[root..].to_owned();
            match path.rsplit_once('.') {
                Some((stem, "ts" | "tsx" | "mts" | "cts")) => format!("{stem}.js"),
                _ => format!("{path}.js"),
            }
        };
        for &id in &modules.files {
            let f = sources.file(id);
            if f.name.ends_with(".d.ts") {
                continue;
            }
            let specifier = |spec: &str| {
                let to = links.get(&(f.name.as_str(), spec))?;
                (options.files && own.contains(to)).then(|| relative(&output(&f.name), &output(to)))
            };
            let runtime = match options.files {
                true => relative(&output(&f.name), &options.runtime),
                false => options.runtime.clone(),
            };
            let emitted = tsl_js::emit(
                &program,
                &f.name,
                &f.text,
                &tsl_js::Options {
                    jsx: options.jsx.clone(),
                    runtime: &runtime,
                    source_map: options.source_maps,
                    keep_types: options.keep_types,
                    specifier: Some(&specifier),
                },
            );
            match emitted {
                Ok(js) => out.push(JsModule {
                    path: f.name.clone(),
                    file: output(&f.name),
                    code: js.code,
                    changed: js.changed,
                    map: js.map,
                    imports: modules
                        .links
                        .iter()
                        .filter(|l| l.from == f.name && own.contains(&l.to.as_str()))
                        .map(|l| (l.specifier.clone(), l.to.clone()))
                        .collect(),
                }),
                Err(errors) => {
                    for e in errors {
                        diags.push(
                            Diagnostic::error(codes::NO_JAVASCRIPT, e.message)
                                .with_span(Span::new(id, e.start, e.end)),
                        );
                    }
                }
            }
        }
        if diags.has_errors() {
            return Err(self.compile_error(diags));
        }
        Ok(JsProgram {
            modules: out,
            runtime: options.runtime.clone(),
        })
    }

    fn compile_error(&self, diagnostics: Diagnostics) -> Error {
        Error::Compile {
            rendered: render_errors_first(&self.sources, &diagnostics),
            diagnostics,
        }
    }
}
