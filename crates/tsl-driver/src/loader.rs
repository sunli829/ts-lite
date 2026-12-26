//! Finds and parses the modules of a program: the files it imports, the
//! modules the embedder registered, global declaration files and the prelude.

use tsl_diagnostics::{Diagnostic, Diagnostics, FileId, SourceMap};
use tsl_syntax::ast::{Item, Module};

use crate::{
    prelude::PRELUDES,
    project::{Input, Inputs, Project},
};

/// Parses `file` with the prelude's declarations in front.
pub(crate) fn parse_with_prelude(
    sources: &mut SourceMap,
    file: FileId,
    project: &Project,
) -> (Module, Vec<Link>, Diagnostics) {
    let mut diags = Diagnostics::new();
    let root = sources.file(file).name.clone();
    let jsx = project.jsx_import_source.as_deref();
    let (mut module, user_diags) = tsl_syntax::parse_file_with(
        file,
        &root,
        &sources.file(file).text,
        "",
        jsx,
        &project.transforms.0,
    );
    diags.extend(user_diags);
    // Imported TS files, dependencies first.
    let mut loader = Loader {
        loaded: Vec::new(),
        modules: Vec::new(),
        files: vec![file],
        virtual_files: Vec::new(),
        virtual_modules: Vec::new(),

        ambient: module.ambient_modules.clone(),
        project,
        links: Vec::new(),
    };
    // The global files first: their ambient modules may be imported.
    let mut globals = loader.load_globals(sources, &project.global_files, &mut diags);
    loader.resolve_imports(sources, &mut module, &root, &mut diags);
    for m in &mut globals {
        let path = sources.file(m.file).name.clone();
        loader.resolve_imports(sources, m, &path, &mut diags);
    }

    let mut prelude_files = Vec::new();
    let mut prelude_mods = Vec::new();
    for part in PRELUDES {
        let texts = loader.files.iter().map(|f| sources.file(*f).text.as_str());
        if !part.used_by(texts) {
            continue;
        }
        let id = (sources.find(part.name)).unwrap_or_else(|| sources.add(part.name, part.text));
        let (m, more) = tsl_syntax::parse(id, &sources.file(id).text);
        diags.extend(more);
        prelude_files.push(id);
        prelude_mods.push(m);
    }

    let mut mods = prelude_mods.into_iter();
    let mut merged = mods.next().expect("the prelude");
    merged.prelude_files = prelude_files;
    merged.prelude_files.extend(loader.virtual_files);
    merged.virtual_modules = loader.virtual_modules;
    merged.global_files = globals.iter().map(|m| m.file).collect();
    for m in mods.chain(loader.modules).chain(globals).chain([module]) {
        let offset = merged.items.len();
        merged
            .stmt_ns
            .extend(m.stmt_ns.into_iter().map(|(k, ns)| (k + offset, ns)));
        merged.items.extend(m.items);
        merged.namespaces.extend(m.namespaces);
        merged.ns_exports.extend(m.ns_exports);
        merged.default_exports.extend(m.default_exports);
        merged.narrowing_fns.extend(m.narrowing_fns);
    }
    merged.file = file;
    (merged, loader.links, diags)
}

/// What an import (or `export ... from`) names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The importing module, by its name in the [`SourceMap`].
    pub from: String,
    /// The specifier as written.
    pub specifier: String,
    /// The module it names, the same way.
    pub to: String,
    /// It is one the embedder registered, by the specifier.
    pub registered: bool,
}

/// Loads the TS files imported (transitively) by a module.
struct Loader<'p> {
    project: &'p Project,
    /// Resolved paths and the namespaces their declarations are in.
    loaded: Vec<(String, String)>,
    /// Parsed modules in dependency order.
    modules: Vec<Module>,
    /// The files of the program (the root first).
    files: Vec<FileId>,
    /// Virtual standard-library modules loaded via bare specifiers (treated as
    /// prelude files for diagnostic mapping).
    virtual_files: Vec<FileId>,
    /// `(internal_ns, logical_name)` for each loaded virtual TypeScript module.
    virtual_modules: Vec<(String, String)>,
    /// The ambient modules declared by the program (see
    /// `Module::ambient_modules`).
    ambient: Vec<(String, String)>,
    /// The imports resolved so far.
    links: Vec<Link>,
}

impl Loader<'_> {
    fn resolve_imports(
        &mut self,
        sources: &mut SourceMap,
        module: &mut Module,
        path: &str,
        diags: &mut Diagnostics,
    ) {
        self.resolve_import_items(sources, module, path, diags);
        // Module augmentations: their interfaces become the augmented
        // module's (merged with its declarations of those names).
        for (spec, aug_ns) in module.augmentations.clone() {
            let target = module.items.iter().find_map(|i| match i {
                Item::Import(d) if d.source == spec => d.module_ns.clone(),
                _ => None,
            });
            let Some(target) = target else { continue };
            let prefix = format!("{aug_ns}.");
            for item in &mut module.items {
                if let Item::Interface(d) = item {
                    // (`#mK.` first in an imported module.)
                    let rest = d.name.name.split_once(&prefix).map(|(_, r)| r.to_string());
                    if let Some(rest) = rest {
                        if !rest.contains('.') {
                            d.name.name = if target.is_empty() {
                                rest
                            } else {
                                format!("{target}.{rest}")
                            };
                        }
                    }
                }
            }
        }
    }

    fn resolve_import_items(
        &mut self,
        sources: &mut SourceMap,
        module: &mut Module,
        path: &str,
        diags: &mut Diagnostics,
    ) {
        for item in &mut module.items {
            let (source, module_ns) = match item {
                Item::Import(d) => (d.source.as_str(), &mut d.module_ns),
                Item::Export(d) => match d.source.as_deref() {
                    Some(s) => (s, &mut d.module_ns),
                    None => continue,
                },
                _ => continue,
            };
            let relative = source.starts_with("./")
                || source.starts_with("../")
                || source == "."
                || source == "..";
            let file_target = if relative {
                Some(existing_module(
                    &resolve_path(path, source),
                    &self.project.inputs,
                ))
            } else if source.starts_with("host:") || source.starts_with("native:") {
                continue;
            } else if let Some(ns) = self.ambient_module(source, false) {
                // Declared modules come before files, as in tsc.
                *module_ns = Some(ns);
                continue;
            } else {
                self.mapped(source).map(Some)
            };
            // Wildcard ambient modules (`declare module "*.png"`) come after.
            if !matches!(file_target, Some(Some(_))) {
                if let Some(ns) = self.ambient_module(source, true) {
                    *module_ns = Some(ns);
                    continue;
                }
            }
            let (target, is_virtual) = if let Some(found) = file_target {
                (found.unwrap_or_else(|| resolve_path(path, source)), false)
            } else {
                if sources.find(source).is_none() {
                    continue;
                }
                (source.to_owned(), true)
            };
            self.links.push(Link {
                from: path.to_owned(),
                specifier: source.to_owned(),
                to: target.clone(),
                registered: is_virtual,
            });
            if let Some((_, ns)) = self.loaded.iter().find(|(p, _)| *p == target) {
                *module_ns = Some(ns.clone());
                continue;
            }
            let existing = sources.find(&target);
            let given = match (&existing, &self.project.file_modules.0) {
                (None, Some(f)) => f(&target),
                _ => None,
            };
            let file = match existing {
                Some(f) => f,
                None => match given.map_or_else(|| std::fs::read_to_string(&target), Ok) {
                    Ok(text) => {
                        self.project
                            .inputs
                            .add(|| Input::Read(target.clone(), text.clone()));
                        sources.add(target.clone(), text)
                    }
                    // Reported by the checker ("cannot find module").
                    Err(_) => continue,
                },
            };
            self.files.push(file);
            let ns = format!("#m{}", self.loaded.len() + 1);
            if is_virtual {
                self.virtual_files.push(file);
                self.virtual_modules.push((ns.clone(), target.clone()));
            }
            self.loaded.push((target.clone(), ns.clone()));
            *module_ns = Some(ns.clone());
            let mut text = sources.file(file).text.clone();
            // A JSON file is a module whose default export is its value
            // (tsc's `resolveJsonModule`).
            if target.ends_with(".json") {
                text = format!(
                    "export default {};
",
                    text.trim_end()
                );
            }
            let (mut m, more) = tsl_syntax::parse_file_with(
                file,
                &target,
                &text,
                &ns,
                self.project.jsx_import_source.as_deref(),
                &self.project.transforms.0,
            );
            self.ambient.extend(m.ambient_modules.iter().cloned());
            diags.extend(more);
            self.resolve_imports(sources, &mut m, &target, diags);
            self.modules.push(m);
        }
    }
}

impl Loader<'_> {
    /// The file a bare module name maps to by the project's `paths`, if
    /// one exists: an exact pattern first, else the longest prefix.
    fn mapped(&self, spec: &str) -> Option<String> {
        let mut matches: Vec<(usize, &str, &Vec<String>)> = Vec::new();
        for (pattern, targets) in &self.project.paths {
            match pattern.split_once('*') {
                None if pattern == spec => matches.push((usize::MAX, "", targets)),
                None => {}
                Some((pre, suf)) => {
                    if let Some(sub) = spec.strip_prefix(pre).and_then(|r| r.strip_suffix(suf)) {
                        matches.push((pre.len(), sub, targets));
                    }
                }
            }
        }
        matches.sort_by_key(|a| std::cmp::Reverse(a.0));
        matches.into_iter().find_map(|(_, sub, targets)| {
            targets
                .iter()
                .find_map(|t| existing_module(&t.replacen('*', sub, 1), &self.project.inputs))
        })
    }

    /// Parses the global declaration files (and those they reference) and
    /// records their ambient modules; their declarations are in the global
    /// scope, as the root module's. Their imports are resolved later, when
    /// all ambient modules are known.
    fn load_globals(
        &mut self,
        sources: &mut SourceMap,
        files: &[String],
        diags: &mut Diagnostics,
    ) -> Vec<Module> {
        let mut queue: Vec<String> = files.iter().map(|f| f.replace('\\', "/")).collect();
        let mut seen: Vec<String> = Vec::new();
        let mut out = Vec::new();
        while let Some(path) = queue.pop() {
            if seen.contains(&path) {
                continue;
            }
            seen.push(path.clone());
            // (A module the embedder registered, `Vm::register_ts_module`,
            // by its name: its text.)
            let registered = sources.find(&path);
            let text = match registered
                .map(|f| Ok(sources.file(f).text.clone()))
                .unwrap_or_else(|| std::fs::read_to_string(&path))
            {
                Ok(t) => t,
                Err(e) => {
                    diags.push(Diagnostic::error(
                        tsl_diagnostics::codes::UNKNOWN_MODULE,
                        format!("cannot read the declaration file `{path}`: {e}"),
                    ));
                    continue;
                }
            };
            for r in references(&text) {
                queue.push(resolve_file(&path, &r));
            }
            let id = match registered {
                Some(id) => id,
                None => {
                    self.project
                        .inputs
                        .add(|| Input::Read(path.clone(), text.clone()));
                    sources.add(path.clone(), text)
                }
            };
            self.files.push(id);
            let text = sources.file(id).text.clone();
            let (m, more) = tsl_syntax::parse_file(
                id,
                &path,
                &text,
                "",
                self.project.jsx_import_source.as_deref(),
            );
            diags.extend(more);
            self.ambient.extend(m.ambient_modules.iter().cloned());
            out.push(m);
        }
        out
    }

    /// The namespace of the ambient module declared for `spec`: one of that
    /// exact name, or (with `wildcard`) the pattern with the longest prefix
    /// that matches.
    fn ambient_module(&self, spec: &str, wildcard: bool) -> Option<String> {
        if !wildcard {
            return self
                .ambient
                .iter()
                .find(|(n, _)| n == spec)
                .map(|(_, ns)| ns.clone());
        }
        self.ambient
            .iter()
            .filter_map(|(n, ns)| {
                let (pre, suf) = n.split_once('*')?;
                let fits = spec.len() >= pre.len() + suf.len()
                    && spec.starts_with(pre)
                    && spec.ends_with(suf);
                fits.then_some((pre.len(), ns))
            })
            .max_by_key(|(len, _)| *len)
            .map(|(_, ns)| ns.clone())
    }
}

/// The paths in a file's `/// <reference path="..." />` directives.
fn references(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim_start)
        .take_while(|l| l.is_empty() || l.starts_with("//"))
        .filter_map(|l| {
            let rest = l
                .strip_prefix("///")?
                .trim_start()
                .strip_prefix("<reference")?;
            let at = rest.find("path=")? + 5;
            let quote = rest[at..].chars().next()?;
            let body = &rest[at + 1..];
            Some(body[..body.find(quote)?].to_string())
        })
        .collect()
}

/// The path of the file `spec` (relative, as written) next to `from`.
fn resolve_file(from: &str, spec: &str) -> String {
    let from = from.replace('\\', "/");
    let dir = from.rfind('/').map_or("", |i| &from[..=i]);
    let joined = format!("{dir}{spec}");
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

/// The module file `path` names, as tsc looks for it: itself (a TS or JSON
/// file), or with the extension `.ts` (as [`resolve_path`] adds) replaced
/// by `.tsx` or `.d.ts`, or the `index` file of the directory of that name.
fn existing_module(path: &str, inputs: &Inputs) -> Option<String> {
    let is_file = |p: &str| inputs.is_file(p);
    // Other files (assets) are modules only by ambient declarations.
    if [".ts", ".tsx", ".mts", ".cts", ".json"]
        .iter()
        .any(|e| path.ends_with(e))
        && is_file(path)
    {
        return Some(path.to_string());
    }
    let stem = path.strip_suffix(".ts").unwrap_or(path);
    [
        ".ts",
        ".tsx",
        ".d.ts",
        "/index.ts",
        "/index.tsx",
        "/index.d.ts",
    ]
    .iter()
    .map(|ext| format!("{stem}{ext}"))
    .find(|p| is_file(p))
}

/// The path of `spec` (`./x`, `../y/z`) imported from the file `from`,
/// normalized, with `.ts` added when it has no extension.
fn resolve_path(from: &str, spec: &str) -> String {
    let from = from.replace('\\', "/");
    let dir = match from.rfind('/') {
        Some(i) => &from[..i],
        None => "",
    };
    let mut parts: Vec<&str> = dir
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    let absolute = from.starts_with('/');
    for p in spec.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|l| *l != "..") {
                    parts.pop();
                } else {
                    parts.push("..");
                }
            }
            p => parts.push(p),
        }
    }
    let mut out = parts.join("/");
    if absolute {
        out.insert(0, '/');
    }
    let last = out.rsplit('/').next().unwrap_or("");
    if !last.contains('.') || last.ends_with(".js") {
        if let Some(stem) = out.strip_suffix(".js") {
            out = stem.to_string();
        }
        out.push_str(".ts");
    }
    out
}
