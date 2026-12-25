//! The compilation pipeline: source → AST → typed HIR → MIR → bytecode.

use tsl_diagnostics::{Diagnostic, Diagnostics, FileId, SourceMap};
use tsl_hir::{HostSig, Ty};

/// An exported function of a compiled module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportInfo {
    pub name: String,
    pub func: u32,
    pub params: Vec<Ty>,
    pub ret: Ty,
}

/// The result of compiling one module.
#[derive(Debug, Clone)]
pub struct Compiled {
    pub bytecode: tsl_bytecode::Program,
    /// The MIR the bytecode was generated from (input of the JIT).
    pub mir: tsl_mir::Program,
    pub exports: Vec<ExportInfo>,
    /// Warnings (compilation succeeded).
    pub warnings: Diagnostics,
}

/// A project's module settings (a `tsconfig.json`'s, see `tsl check
/// --tsconfig`): where bare module names resolve and which declaration
/// files are global.
#[derive(Debug, Clone, Default)]
pub struct Project {
    /// `compilerOptions.paths`: a pattern with at most one `*` and the
    /// files it maps to (paths with the same `*`), as tsc resolves them:
    /// an exact pattern first, else the one with the longest prefix.
    pub paths: Vec<(String, Vec<String>)>,
    /// Declaration files whose declarations are global (a `tsconfig.json`'s
    /// `files`), and those they name in `/// <reference path="..." />`.
    pub global_files: Vec<String>,
    /// `compilerOptions.jsxImportSource`: the module whose `jsx-runtime`
    /// gives the type of JSX elements (`JSX.Element`); without it, the
    /// global `JSX` namespace's.
    pub jsx_import_source: Option<String>,
    /// `compilerOptions.skipLibCheck`: errors in declaration files are not
    /// reported by `check_project` (their declarations are still used).
    pub skip_lib_check: bool,
    /// The embedder's transforms of each source file's AST (see
    /// [`tsl_syntax::SyntaxTransform`]), in order.
    pub transforms: Transforms,
    /// The embedder's modules for imported files that are not TypeScript
    /// (assets: `import icon from "./icon.svg"`), as a bundler gives them.
    pub file_modules: FileModules,
    /// Told what a compilation reads (see [`Inputs`]).
    pub inputs: Inputs,
}

/// What a compilation read from disk, for a cache of its result to tell
/// whether it is still right: recorded when there is a list.
#[derive(Clone, Debug, Default)]
pub struct Inputs(pub Option<std::sync::Arc<std::sync::Mutex<Vec<Input>>>>);

/// See [`Inputs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// A file of this path had this text (or [`Project::file_modules`] gave
    /// this for it).
    Read(String, String),
    /// There was no file of this path.
    Missing(String),
}

impl Inputs {
    fn add(&self, input: impl FnOnce() -> Input) {
        if let Some(list) = &self.0 {
            list.lock().expect("the inputs").push(input());
        }
    }

    fn is_file(&self, path: &str) -> bool {
        let found = std::path::Path::new(path).is_file();
        if !found {
            self.add(|| Input::Missing(path.to_owned()));
        }
        found
    }
}

/// The [`Project::file_modules`]: given an imported file's resolved path,
/// the TypeScript source of its module, or `None` to read the file as a
/// module.
#[derive(Clone, Default)]
#[allow(clippy::type_complexity)]
pub struct FileModules(pub Option<std::sync::Arc<dyn Fn(&str) -> Option<String> + Send + Sync>>);

impl std::fmt::Debug for FileModules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "FileModules(..)"
        } else {
            "FileModules(none)"
        })
    }
}

/// The [`Project::transforms`].
#[derive(Clone, Default)]
pub struct Transforms(pub Vec<std::sync::Arc<dyn tsl_syntax::SyntaxTransform>>);

impl std::fmt::Debug for Transforms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Transforms({})", self.0.len())
    }
}

/// Core prelude modules compiled with every program, in dependency order.
const CORE_PRELUDES: &[(&str, &str)] = &[
    ("<prelude:errors>", include_str!("../prelude/errors.ts")),
    ("<prelude:core>", include_str!("../prelude/core.ts")),
    ("<prelude:math>", include_str!("../prelude/math.ts")),
    ("<prelude:number>", include_str!("../prelude/number.ts")),
    ("<prelude:string>", include_str!("../prelude/string.ts")),
    ("<prelude:promise>", include_str!("../prelude/promise.ts")),
    (
        "<prelude:generator>",
        include_str!("../prelude/generator.ts"),
    ),
    ("<prelude:timers>", include_str!("../prelude/timers.ts")),
    ("<prelude:json>", include_str!("../prelude/json.ts")),
    ("<prelude:array>", include_str!("../prelude/array.ts")),
    (
        "<prelude:collections>",
        include_str!("../prelude/collections.ts"),
    ),
    ("<prelude:object>", include_str!("../prelude/object.ts")),
    ("<prelude:console>", include_str!("../prelude/console.ts")),
];

/// Optional prelude modules compiled only into programs that reference them.
const PRELUDE_BIGINT: &str = include_str!("../prelude/bigint.ts");
const PRELUDE_BIGINT_NAME: &str = "<prelude:bigint>";
const PRELUDE_SYMBOL: &str = include_str!("../prelude/symbol.ts");
const PRELUDE_SYMBOL_NAME: &str = "<prelude:symbol>";
const PRELUDE_DATE: &str = include_str!("../prelude/date.ts");
const PRELUDE_DATE_NAME: &str = "<prelude:date>";
const PRELUDE_REGEXP: &str = include_str!("../prelude/regexp.ts");
const PRELUDE_REGEXP_NAME: &str = "<prelude:regexp>";
const PRELUDE_ARRAYBUFFER: &str = include_str!("../prelude/arraybuffer.ts");
const PRELUDE_ARRAYBUFFER_NAME: &str = "<prelude:arraybuffer>";

/// All built-in prelude TypeScript sources (`(logical_name, source)`), for API
/// documentation generation (`tsl doc`).
pub fn prelude_sources() -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    for &(name, text) in CORE_PRELUDES {
        let short = name
            .strip_prefix("<prelude:")
            .and_then(|s| s.strip_suffix('>'))
            .unwrap_or(name);
        out.push((short, text));
    }
    out.push(("bigint", PRELUDE_BIGINT));
    out.push(("symbol", PRELUDE_SYMBOL));
    out.push(("date", PRELUDE_DATE));
    out.push(("regexp", PRELUDE_REGEXP));
    out.push(("arraybuffer", PRELUDE_ARRAYBUFFER));
    out
}

/// Whether `text` mentions `RegExp` or may contain a regular expression
/// literal (a `/` that starts an operand: after `(`, `,`, `=`, `:`, `[`,
/// `!`, `&`, `|`, `?`, `{`, `}`, `;`, `return` or at the start).
fn uses_regexp(text: &str) -> bool {
    // String methods that may take a pattern or a replacement function.
    if ["RegExp", ".match(", ".matchAll(", ".search(", ".replace("]
        .iter()
        .any(|w| text.contains(w))
    {
        return true;
    }
    let b = text.as_bytes();
    for i in 0..b.len() {
        if b[i] != b'/' || matches!(b.get(i + 1), Some(b'/' | b'*')) {
            continue;
        }
        if i > 0 && matches!(b[i - 1], b'/' | b'*') {
            continue;
        }
        let mut j = i;
        while j > 0 && b[j - 1].is_ascii_whitespace() {
            j -= 1;
        }
        match j.checked_sub(1).map(|k| b[k]) {
            None => return true,
            Some(c) if b"(,=:[!&|?{};".contains(&c) => return true,
            _ if b[..j].ends_with(b"return") => return true,
            _ => {}
        }
    }
    false
}

/// A prelude part: whether a source uses it, its name and its text.
type OptionalPrelude = (fn(&str) -> bool, &'static str, &'static str);

fn uses_symbol(text: &str) -> bool {
    text.contains("Symbol(")
        || text.contains("Symbol.")
        || text.contains("symbol")
        || text.contains("Disposable")
        || text.contains("AsyncDisposable")
        || text.contains("using ")
}

/// Whether `text` mentions binary data: `ArrayBuffer`, `DataView` or a
/// typed array.
fn uses_binary(text: &str) -> bool {
    [
        "ArrayBuffer",
        "DataView",
        "Int8Array",
        "Uint8Array",
        "Uint8ClampedArray",
    ]
    .iter()
    .chain(&["Int16Array", "Uint16Array", "Int32Array", "Uint32Array"])
    .chain(&[
        "Float32Array",
        "Float64Array",
        "BigInt64Array",
        "BigUint64Array",
    ])
    .any(|w| text.contains(w))
}

/// Whether `text` mentions `bigint`, `BigInt` or a bigint literal (`12n`).
fn uses_bigint(text: &str) -> bool {
    if text.contains("bigint") || text.contains("BigInt") {
        return true;
    }
    let b = text.as_bytes();
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$';
    for i in 1..b.len() {
        if b[i] == b'n' && b[i - 1].is_ascii_hexdigit() && !b.get(i + 1).copied().is_some_and(ident)
        {
            // The digits must start a token (not be the end of a name).
            let mut j = i - 1;
            while j > 0 && (b[j - 1].is_ascii_hexdigit() || b[j - 1] == b'x' || b[j - 1] == b'_') {
                j -= 1;
            }
            if b[j].is_ascii_digit() && (j == 0 || !ident(b[j - 1])) {
                return true;
            }
        }
    }
    false
}

/// Parses `file` with the prelude's declarations in front.
fn parse_with_prelude(
    sources: &mut SourceMap,
    file: FileId,
    project: &Project,
) -> (tsl_syntax::ast::Module, Vec<Link>, Diagnostics) {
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
        paths: project.paths.clone(),
        ambient: module.ambient_modules.clone(),
        jsx_import_source: project.jsx_import_source.clone(),
        transforms: project.transforms.clone(),
        file_modules: project.file_modules.clone(),
        inputs: project.inputs.clone(),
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
    let mut load_prelude = |sources: &mut SourceMap, name: &'static str, text: &'static str| {
        let id = (0..sources.len())
            .map(|i| FileId(i as u32))
            .find(|id| sources.file(*id).name == name)
            .unwrap_or_else(|| sources.add(name, text));
        let (m, more) = tsl_syntax::parse(id, &sources.file(id).text);
        diags.extend(more);
        prelude_files.push(id);
        prelude_mods.push(m);
    };

    for &(name, text) in CORE_PRELUDES {
        load_prelude(sources, name, text);
    }
    let optional: [OptionalPrelude; 5] = [
        // Binary data uses `bigint` (`BigInt64Array`, `DataView.getBigInt64`).
        (
            |text| uses_bigint(text) || uses_binary(text),
            PRELUDE_BIGINT_NAME,
            PRELUDE_BIGINT,
        ),
        (uses_symbol, PRELUDE_SYMBOL_NAME, PRELUDE_SYMBOL),
        (
            |text| text.contains("Date"),
            PRELUDE_DATE_NAME,
            PRELUDE_DATE,
        ),
        (uses_regexp, PRELUDE_REGEXP_NAME, PRELUDE_REGEXP),
        (uses_binary, PRELUDE_ARRAYBUFFER_NAME, PRELUDE_ARRAYBUFFER),
    ];
    for (used, name, text) in optional {
        if loader.files.iter().any(|f| used(&sources.file(*f).text)) {
            load_prelude(sources, name, text);
        }
    }

    let mut mods = prelude_mods.into_iter();
    let mut merged = mods.next().expect("CORE_PRELUDES is non-empty");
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
}

/// The modules of a program checked with [`check_modules`].
#[derive(Debug, Clone)]
pub struct Modules {
    /// The program's own files, the root first, then those it imports.
    /// (Not the modules the embedder registered, imported by their names.)
    pub files: Vec<FileId>,
    /// The imports between all modules.
    pub links: Vec<Link>,
    pub warnings: Diagnostics,
}

/// Type-checks a file of a project as [`compile_project`] does and returns
/// the modules of the program, for a tool that compiles their sources by
/// itself (`tsl-js`).
pub fn check_modules(
    sources: &mut SourceMap,
    file: FileId,
    hosts: &[HostSig],
    project: &Project,
) -> Result<Modules, Diagnostics> {
    let (module, links, mut diags) = parse_with_prelude(sources, file, project);
    if diags.has_errors() {
        return Err(diags);
    }
    let (_, type_diags) = tsl_types::check(&module, hosts);
    diags.extend(type_diags);
    apply_allows(sources, &mut diags);
    if diags.has_errors() {
        return Err(diags);
    }
    let mut files = vec![file];
    for link in &links {
        let own = link.to != link.specifier;
        let id = (0..sources.len())
            .map(|i| FileId(i as u32))
            .find(|f| sources.file(*f).name == link.to);
        if let Some(id) = id.filter(|id| own && !files.contains(id)) {
            files.push(id);
        }
    }
    Ok(Modules {
        files,
        links,
        warnings: diags,
    })
}

/// Loads the TS files imported (transitively) by a module.
struct Loader {
    /// Resolved paths and the namespaces their declarations are in.
    loaded: Vec<(String, String)>,
    /// Parsed modules in dependency order.
    modules: Vec<tsl_syntax::ast::Module>,
    /// The files of the program (the root first).
    files: Vec<FileId>,
    /// Virtual standard-library modules loaded via bare specifiers (treated as
    /// prelude files for diagnostic mapping).
    virtual_files: Vec<FileId>,
    /// `(internal_ns, logical_name)` for each loaded virtual TypeScript module.
    virtual_modules: Vec<(String, String)>,
    /// The project's `paths` (see [`Project::paths`]).
    paths: Vec<(String, Vec<String>)>,
    /// The ambient modules declared by the program (see
    /// `Module::ambient_modules`).
    ambient: Vec<(String, String)>,
    /// See [`Project::jsx_import_source`].
    jsx_import_source: Option<String>,
    /// See [`Project::transforms`].
    transforms: Transforms,
    /// See [`Project::file_modules`].
    file_modules: FileModules,
    /// See [`Project::inputs`].
    inputs: Inputs,
    /// The imports resolved so far.
    links: Vec<Link>,
}

impl Loader {
    fn resolve_imports(
        &mut self,
        sources: &mut SourceMap,
        module: &mut tsl_syntax::ast::Module,
        path: &str,
        diags: &mut Diagnostics,
    ) {
        self.resolve_import_items(sources, module, path, diags);
        // Module augmentations: their interfaces become the augmented
        // module's (merged with its declarations of those names).
        for (spec, aug_ns) in module.augmentations.clone() {
            let target = module.items.iter().find_map(|i| match i {
                tsl_syntax::ast::Item::Import(d) if d.source == spec => d.module_ns.clone(),
                _ => None,
            });
            let Some(target) = target else { continue };
            let prefix = format!("{aug_ns}.");
            for item in &mut module.items {
                if let tsl_syntax::ast::Item::Interface(d) = item {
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
        module: &mut tsl_syntax::ast::Module,
        path: &str,
        diags: &mut Diagnostics,
    ) {
        for item in &mut module.items {
            let (source, module_ns) = match item {
                tsl_syntax::ast::Item::Import(d) => (d.source.as_str(), &mut d.module_ns),
                tsl_syntax::ast::Item::Export(d) => match d.source.as_deref() {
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
                Some(existing_module(&resolve_path(path, source), &self.inputs))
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
                let found = (0..sources.len())
                    .map(|i| FileId(i as u32))
                    .find(|f| sources.file(*f).name == source);
                match found {
                    Some(f) => (sources.file(f).name.clone(), true),
                    None => continue,
                }
            };
            self.links.push(Link {
                from: path.to_owned(),
                specifier: source.to_owned(),
                to: target.clone(),
            });
            if let Some((_, ns)) = self.loaded.iter().find(|(p, _)| *p == target) {
                *module_ns = Some(ns.clone());
                continue;
            }
            let existing = (0..sources.len())
                .map(|i| FileId(i as u32))
                .find(|f| sources.file(*f).name == target);
            let given = match (&existing, &self.file_modules.0) {
                (None, Some(f)) => f(&target),
                _ => None,
            };
            let file = match existing {
                Some(f) => f,
                None => match given.map_or_else(|| std::fs::read_to_string(&target), Ok) {
                    Ok(text) => {
                        self.inputs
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
                self.jsx_import_source.as_deref(),
                &self.transforms.0,
            );
            self.ambient.extend(m.ambient_modules.iter().cloned());
            diags.extend(more);
            self.resolve_imports(sources, &mut m, &target, diags);
            self.modules.push(m);
        }
    }
}

impl Loader {
    /// The file a bare module name maps to by the project's `paths`, if
    /// one exists: an exact pattern first, else the longest prefix.
    fn mapped(&self, spec: &str) -> Option<String> {
        let mut matches: Vec<(usize, &str, &Vec<String>)> = Vec::new();
        for (pattern, targets) in &self.paths {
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
                .find_map(|t| existing_module(&t.replacen('*', sub, 1), &self.inputs))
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
    ) -> Vec<tsl_syntax::ast::Module> {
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
            let registered = (0..sources.len())
                .map(|i| FileId(i as u32))
                .find(|f| sources.file(*f).name == path);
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
                    self.inputs.add(|| Input::Read(path.clone(), text.clone()));
                    sources.add(path.clone(), text)
                }
            };
            self.files.push(id);
            let text = sources.file(id).text.clone();
            let (m, more) =
                tsl_syntax::parse_file(id, &path, &text, "", self.jsx_import_source.as_deref());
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

/// Reads host function signatures from a declaration file.
pub fn host_declarations(sources: &SourceMap, file: FileId) -> (Vec<HostSig>, Diagnostics) {
    let (decls, mut diags) = tsl_syntax::parse_declarations(file, &sources.file(file).text);
    if diags.has_errors() {
        return (Vec::new(), diags);
    }
    let (sigs, more) = tsl_types::host_sigs(&decls);
    diags.extend(more);
    (sigs, diags)
}

/// Drops performance warnings allowed in the source: `// @tsl-allow CODE`
/// on the line before, or `// @tsl-allow-file CODE` anywhere in the file
/// (design doc 1.2.4).
pub fn apply_allows(sources: &SourceMap, diags: &mut Diagnostics) {
    diags.retain(|d| {
        if !d.is_perf() {
            return true;
        }
        let Some(span) = d.span else { return true };
        let file = sources.file(span.file);
        if file
            .text
            .lines()
            .any(|l| l.contains("@tsl-allow-file") && l.contains(d.code))
        {
            return false;
        }
        let (line, _) = file.line_col(span.start);
        !(line > 0 && {
            let prev = file.line_text(line - 1);
            prev.contains("@tsl-allow ") && prev.contains(d.code)
        })
    });
}

/// A summary of the performance warnings in `file`, grouped by the
/// top-level function or method they are in (`tsl check --perf-report`).
pub fn perf_report(sources: &SourceMap, file: FileId, diags: &Diagnostics) -> String {
    let (module, _) = tsl_syntax::parse(file, &sources.file(file).text);
    let mut scopes: Vec<(String, tsl_diagnostics::Span)> = Vec::new();
    for item in &module.items {
        match item {
            tsl_syntax::ast::Item::Function(f) => scopes.push((f.name.name.clone(), f.span)),
            tsl_syntax::ast::Item::Class(c) => {
                if let Some(ctor) = &c.ctor {
                    scopes.push((format!("{}.constructor", c.name.name), ctor.span));
                }
                for m in &c.methods {
                    scopes.push((format!("{}.{}", c.name.name, m.name.name), m.span));
                }
            }
            _ => {}
        }
    }
    // (scope, P1 count, P2 count, line), in order of appearance.
    let mut groups: Vec<(String, usize, usize, usize)> = Vec::new();
    for d in diags.iter() {
        let Some(span) = d.span.filter(|s| d.is_perf() && s.file == file) else {
            continue;
        };
        let scope = scopes
            .iter()
            .find(|(_, s)| s.start <= span.start && span.end <= s.end)
            .map_or("<top level>", |(n, _)| n.as_str());
        let at = scopes
            .iter()
            .find(|(n, _)| n == scope)
            .map_or(span.start, |(_, s)| s.start);
        let line = sources.file(file).line_col(at).0 + 1;
        let i = match groups.iter().position(|g| g.0 == scope) {
            Some(i) => i,
            None => {
                groups.push((scope.to_string(), 0, 0, line));
                groups.len() - 1
            }
        };
        if d.code.starts_with("TSL-P1") {
            groups[i].1 += 1;
        } else {
            groups[i].2 += 1;
        }
    }
    let mut out = String::from(
        "performance report:
",
    );
    if groups.is_empty() {
        out.push_str(
            "  no dynamic operations
",
        );
    }
    for (scope, p1, p2, line) in groups {
        out.push_str(&format!(
            "  {scope} (line {line}): {p2} P2, {p1} P1
"
        ));
    }
    out
}

/// Host functions every VM provides (implemented by the `ts-lite` crate,
/// registered first): the timers of `setTimeout` / `setInterval`
/// (`prelude/errors.ts`).
///
/// - `__timerStart(ms, id, f)`: calls `f(undefined)` after `ms` milliseconds
///   (from the host's event loop);
/// - `__timerCancel(id)`: cancels the timers started with `id`.
pub fn builtin_hosts() -> Vec<HostSig> {
    let f = |name: &str, params: Vec<Ty>| HostSig {
        module: None,
        kind: tsl_hir::HostKind::Function,
        name: name.into(),
        params,
        ret: Ty::Void,
        allowed_importers: None,
        prim: None,
    };
    let mut hosts = vec![
        f(
            "__timerStart",
            vec![Ty::F64, Ty::F64, Ty::func(vec![Ty::Undefined], Ty::Void)],
        ),
        f("__timerCancel", vec![Ty::F64]),
    ];
    // `native:math`: the `Math` functions as backend primitives, private
    // to the prelude (`prelude/math.ts`).
    hosts.extend(tsl_hir::MathOp::ALL.iter().map(|&op| {
        let (name, arity) = math_host(op);
        HostSig {
            module: Some("native:math".into()),
            kind: tsl_hir::HostKind::Function,
            name: name.into(),
            params: vec![Ty::F64; arity],
            ret: Ty::F64,
            allowed_importers: Some(vec![tsl_types::PRELUDE_IMPORTER.into()]),
            prim: Some(tsl_hir::Prim::Math(op)),
        }
    }));
    // `native:number`: `parseInt`, `parseFloat` and `performance.now`,
    // private to the prelude (`prelude/number.ts`).
    let number = |name: &str, params: Vec<Ty>, op: tsl_hir::Intrinsic| HostSig {
        module: Some("native:number".into()),
        kind: tsl_hir::HostKind::Function,
        name: name.into(),
        params,
        ret: Ty::F64,
        allowed_importers: Some(vec![tsl_types::PRELUDE_IMPORTER.into()]),
        prim: Some(tsl_hir::Prim::Intrinsic(op)),
    };
    hosts.extend([
        number(
            "parseInt",
            vec![Ty::Str, Ty::F64],
            tsl_hir::Intrinsic::ParseInt,
        ),
        number("parseFloat", vec![Ty::Str], tsl_hir::Intrinsic::ParseFloat),
        number("now", Vec::new(), tsl_hir::Intrinsic::PerfNow),
    ]);
    let number_text = |name: &str, op: tsl_hir::Intrinsic| HostSig {
        ret: Ty::Str,
        ..number(name, vec![Ty::F64, Ty::F64], op)
    };
    hosts.extend([
        number_text("toString", tsl_hir::Intrinsic::NumToString),
        number_text("toFixed", tsl_hir::Intrinsic::NumToFixed),
    ]);
    // `native:string`, `native:console`, `native:date` and `native:regexp`
    // (`prelude/string.ts`, ...), likewise.
    let prim_of = |module: &str, name: &str, params: Vec<Ty>, ret: Ty, p| HostSig {
        module: Some(module.into()),
        kind: tsl_hir::HostKind::Function,
        name: name.into(),
        params,
        ret,
        allowed_importers: Some(vec![tsl_types::PRELUDE_IMPORTER.into()]),
        prim: Some(p),
    };
    let prim = |module: &str, name: &str, params: Vec<Ty>, ret: Ty, op| {
        prim_of(module, name, params, ret, tsl_hir::Prim::Intrinsic(op))
    };
    use tsl_hir::{InstPrim, Intrinsic as I};
    // The methods of strings (`prelude/string.ts`): the receiver first.
    let (n, st) = (Ty::F64, Ty::Str);
    let string_ops: [(&str, &[Ty], Ty, I); 18] = [
        ("charAt", &[n], st, I::StrCharAt),
        ("codePointAt", &[n], n, I::StrCodePointAt),
        ("at", &[n], Ty::union([st, Ty::Undefined]), I::StrAt),
        ("indexOf", &[st, n], n, I::StrIndexOf),
        ("lastIndexOf", &[st, n], n, I::StrLastIndexOf),
        ("includes", &[st, n], Ty::Bool, I::StrIncludes),
        ("startsWith", &[st, n], Ty::Bool, I::StrStartsWith),
        ("endsWith", &[st, n], Ty::Bool, I::StrEndsWith),
        ("slice", &[n, n], st, I::StrSlice),
        ("substring", &[n, n], st, I::StrSubstring),
        ("toUpperCase", &[], st, I::StrUpper),
        ("toLowerCase", &[], st, I::StrLower),
        ("trim", &[], st, I::StrTrim),
        ("trimStart", &[], st, I::StrTrimStart),
        ("trimEnd", &[], st, I::StrTrimEnd),
        ("padStart", &[n, st], st, I::StrPadStart),
        ("padEnd", &[n, st], st, I::StrPadEnd),
        ("repeat", &[n], st, I::StrRepeat),
    ];
    hosts.extend(string_ops.into_iter().map(|(name, params, ret, op)| {
        let mut all = vec![st];
        all.extend_from_slice(params);
        prim("native:string", name, all, ret, op)
    }));
    hosts.push(prim_of(
        "native:string",
        "charCodeAt",
        vec![st, n],
        n,
        InstPrim::StrCodeUnit.into(),
    ));
    hosts.push(prim(
        "native:string",
        "compare",
        vec![st, st],
        n,
        I::StrCompare,
    ));
    hosts.extend([
        prim(
            "native:string",
            "fromCharCode",
            vec![Ty::F64],
            Ty::Str,
            I::StrFromCharCode,
        ),
        prim(
            "native:string",
            "fromCodePoint",
            vec![Ty::F64],
            Ty::Str,
            I::StrFromCodePoint,
        ),
        prim(
            "native:console",
            "log",
            vec![Ty::Str],
            Ty::Void,
            I::ConsoleLog,
        ),
        prim(
            "native:console",
            "error",
            vec![Ty::Str],
            Ty::Void,
            I::ConsoleError,
        ),
        prim(
            "native:console",
            "inspect",
            vec![Ty::Unknown],
            Ty::Str,
            I::Inspect,
        ),
        prim(
            "native:json",
            "stringify",
            vec![Ty::Unknown, Ty::Unknown, Ty::Unknown],
            Ty::Str,
            I::JsonStringify,
        ),
        prim(
            "native:json",
            "parse",
            vec![Ty::Str, Ty::I32],
            Ty::Unknown,
            I::JsonParse,
        ),
        // Type reflection: `typeOf<T>()` is the index of the description
        // of `T` in the program's type table (`hir::Prim::TypeOf`).
        HostSig {
            prim: Some(tsl_hir::Prim::TypeOf),
            ..prim(
                "native:reflect",
                "typeOf",
                Vec::new(),
                Ty::I32,
                I::JsonParse,
            )
        },
        // Operator overloading: `@operator("+")` on a method binds the
        // operator to it (`hir::Prim::Operator`; never called).
        HostSig {
            prim: Some(tsl_hir::Prim::Operator),
            ..prim(
                "native:operator",
                "operator",
                vec![Ty::Str],
                Ty::Void,
                I::JsonParse,
            )
        },
        prim("native:date", "now", Vec::new(), Ty::F64, I::DateNow),
        prim(
            "native:regexp",
            "compile",
            vec![Ty::Str, Ty::Str],
            Ty::F64,
            I::RegexCompile,
        ),
        prim(
            "native:regexp",
            "exec",
            vec![Ty::F64, Ty::Str, Ty::F64],
            Ty::array(Ty::F64),
            I::RegexExec,
        ),
        prim(
            "native:regexp",
            "execParts",
            vec![Ty::F64, Ty::Str, Ty::F64, Ty::Bool, Ty::array(Ty::I32)],
            Ty::union([Ty::array(Ty::union([Ty::Str, Ty::Undefined])), Ty::Null]),
            I::RegexExecParts,
        ),
        prim(
            "native:regexp",
            "names",
            vec![Ty::F64],
            Ty::array(Ty::Str),
            I::RegexNames,
        ),
        prim(
            "native:regexp",
            "replace",
            vec![Ty::F64, Ty::Str, Ty::Str, Ty::F64],
            Ty::Str,
            I::RegexReplace,
        ),
        prim("native:hash", "str", vec![Ty::Str], Ty::I32, I::HashStr),
        prim("native:hash", "num", vec![Ty::F64], Ty::I32, I::HashNum),
        prim(
            "native:hash",
            "value",
            vec![Ty::Unknown],
            Ty::I32,
            I::HashValue,
        ),
        prim("native:hash", "ref", vec![Ty::Unknown], Ty::I32, I::HashRef),
        // Typed by the prelude's `declare module` (generic).
        prim(
            "native:weak",
            "newRef",
            vec![Ty::Unknown],
            Ty::Unknown,
            I::WeakRefNew,
        ),
        prim(
            "native:weak",
            "deref",
            vec![Ty::Unknown],
            Ty::Unknown,
            I::WeakRefDeref,
        ),
        prim(
            "native:weak",
            "newEntry",
            vec![Ty::Unknown, Ty::Unknown],
            Ty::Unknown,
            I::EphemeronNew,
        ),
        prim(
            "native:weak",
            "entryKey",
            vec![Ty::Unknown],
            Ty::Unknown,
            I::EphemeronKey,
        ),
        prim(
            "native:weak",
            "entryValue",
            vec![Ty::Unknown],
            Ty::Unknown,
            I::EphemeronVal,
        ),
        prim(
            "native:weak",
            "setEntryValue",
            vec![Ty::Unknown, Ty::Unknown],
            Ty::Void,
            I::EphemeronSetVal,
        ),
        prim(
            "native:array",
            "reserve",
            vec![Ty::Unknown, Ty::F64],
            Ty::Void,
            I::ArrayReserve,
        ),
        prim(
            "native:regexp",
            "execArray",
            vec![Ty::Unknown, Ty::Unknown],
            Ty::Unknown,
            I::ArraySetExtra,
        ),
        prim(
            "native:regexp",
            "matchArray",
            vec![Ty::Unknown, Ty::Unknown],
            Ty::Unknown,
            I::ArraySetExtra,
        ),
        prim(
            "native:regexp",
            "indicesArray",
            vec![Ty::Unknown, Ty::Unknown],
            Ty::Unknown,
            I::ArraySetExtra,
        ),
    ]);
    // `native:object`: properties of objects' dynamic areas (design doc
    // 11.17), for `Object.defineProperty` and friends (`prelude/
    // object.ts`).
    hosts.extend([
        prim(
            "native:object",
            "define",
            vec![
                Ty::Unknown,
                Ty::Str,
                Ty::Unknown,
                Ty::Unknown,
                Ty::Unknown,
                Ty::I32,
            ],
            Ty::Void,
            I::AnyDefine,
        ),
        prim(
            "native:object",
            "deleteProperty",
            vec![Ty::Unknown, Ty::Str],
            Ty::Bool,
            I::AnyDelete,
        ),
        prim(
            "native:object",
            "ownKeys",
            vec![Ty::Unknown],
            Ty::array(Ty::Str),
            I::OwnKeys,
        ),
    ]);
    // `native:bytes`: typed loads and stores in a `u8[]` (`prelude/
    // arraybuffer.ts`), private to the prelude.
    let (u, b, i32_, f64_, i64_) = (Ty::Unknown, Ty::Bool, Ty::I32, Ty::F64, Ty::I64);
    let bytes_ops: [(&str, Vec<Ty>, Ty, I); 17] = [
        ("getInt8", vec![u, i32_, b], i32_, I::BytesGetI8),
        ("getUint8", vec![u, i32_, b], i32_, I::BytesGetU8),
        ("getInt16", vec![u, i32_, b], i32_, I::BytesGetI16),
        ("getUint16", vec![u, i32_, b], i32_, I::BytesGetU16),
        ("getInt32", vec![u, i32_, b], i32_, I::BytesGetI32),
        ("getUint32", vec![u, i32_, b], f64_, I::BytesGetU32),
        ("getFloat32", vec![u, i32_, b], f64_, I::BytesGetF32),
        ("getFloat64", vec![u, i32_, b], f64_, I::BytesGetF64),
        ("getInt64", vec![u, i32_, b], i64_, I::BytesGetI64),
        ("set8", vec![u, i32_, i32_, b], Ty::Void, I::BytesSet8),
        ("set16", vec![u, i32_, i32_, b], Ty::Void, I::BytesSet16),
        ("set32", vec![u, i32_, i32_, b], Ty::Void, I::BytesSet32),
        (
            "setFloat32",
            vec![u, i32_, f64_, b],
            Ty::Void,
            I::BytesSetF32,
        ),
        (
            "setFloat64",
            vec![u, i32_, f64_, b],
            Ty::Void,
            I::BytesSetF64,
        ),
        ("setInt64", vec![u, i32_, i64_, b], Ty::Void, I::BytesSetI64),
        ("elemIndex", vec![f64_, i32_], i32_, I::BytesElemIndex),
        ("elemSlot", vec![f64_, i32_], i32_, I::BytesElemSlot),
    ];
    hosts.extend(
        bytes_ops
            .into_iter()
            .map(|(name, params, ret, op)| prim("native:bytes", name, params, ret, op)),
    );
    // `reflect`: reflection on `unknown` values, public (design doc 8.4,
    // 11.14).
    let public = |name: &str, params: Vec<Ty>, ret: Ty, p: tsl_hir::Prim| HostSig {
        allowed_importers: None,
        ..prim_of("reflect", name, params, ret, p)
    };
    hosts.extend([
        public(
            "getField",
            vec![Ty::Unknown, Ty::Unknown],
            Ty::Unknown,
            InstPrim::ReflectGet.into(),
        ),
        public(
            "lengthOf",
            vec![Ty::Unknown],
            Ty::Unknown,
            InstPrim::ReflectLength.into(),
        ),
        public(
            "fieldNames",
            vec![Ty::Unknown],
            Ty::array(Ty::Str),
            I::AnyKeys.into(),
        ),
        public(
            "hasField",
            vec![Ty::Unknown, Ty::Str],
            Ty::Bool,
            I::AnyHas.into(),
        ),
        public(
            "deepEqual",
            vec![Ty::Unknown, Ty::Unknown, Ty::Bool],
            Ty::Bool,
            I::ReflectDeepEqual.into(),
        ),
        public("inspect", vec![Ty::Unknown], Ty::Str, I::Inspect.into()),
    ]);
    // `callMethod0` ... `callMethod4`: calls a method, named by a string,
    // of a value seen as `unknown`.
    hosts.extend((0..=4).map(|n| {
        let mut params = vec![Ty::Unknown, Ty::Str];
        params.extend(std::iter::repeat_n(Ty::Unknown, n));
        public(
            &format!("callMethod{n}"),
            params,
            Ty::Unknown,
            InstPrim::ReflectCall.into(),
        )
    }));
    // `call0` ... `call6`: calls a function seen as `unknown`.
    hosts.extend((0..=6).map(|n| {
        public(
            &format!("call{n}"),
            vec![Ty::Unknown; n + 1],
            Ty::Unknown,
            InstPrim::ReflectApply.into(),
        )
    }));
    hosts
}

/// The number of built-in host functions bound to intrinsic primitives at
/// the end of [`builtin_hosts`] after the `native:math` ones (the VM never
/// calls them: every call compiles to the primitive).
pub const INTRINSIC_PRIM_HOSTS: usize = 92;

/// The `native:math` name and operand count of `op` (`min`, `max` and
/// `hypot` take two operands there).
pub fn math_host(op: tsl_hir::MathOp) -> (&'static str, usize) {
    use tsl_hir::MathOp::*;
    match op {
        Sqrt => ("sqrt", 1),
        Floor => ("floor", 1),
        Ceil => ("ceil", 1),
        Trunc => ("trunc", 1),
        Abs => ("abs", 1),
        Round => ("round", 1),
        Sign => ("sign", 1),
        Min => ("min", 2),
        Max => ("max", 2),
        Sin => ("sin", 1),
        Cos => ("cos", 1),
        Tan => ("tan", 1),
        Asin => ("asin", 1),
        Acos => ("acos", 1),
        Atan => ("atan", 1),
        Atan2 => ("atan2", 2),
        Sinh => ("sinh", 1),
        Cosh => ("cosh", 1),
        Tanh => ("tanh", 1),
        Asinh => ("asinh", 1),
        Acosh => ("acosh", 1),
        Atanh => ("atanh", 1),
        Exp => ("exp", 1),
        Expm1 => ("expm1", 1),
        Log => ("log", 1),
        Log2 => ("log2", 1),
        Log10 => ("log10", 1),
        Log1p => ("log1p", 1),
        Pow => ("pow", 2),
        Cbrt => ("cbrt", 1),
        Hypot => ("hypot", 2),
        Fround => ("fround", 1),
        Random => ("random", 0),
    }
}

/// Parses and type checks a file without generating code.
pub fn check(sources: &mut SourceMap, file: FileId, hosts: &[HostSig]) -> Diagnostics {
    check_project(sources, file, hosts, &Project::default())
}

/// Type-checks a file of a project (see [`Project`]).
pub fn check_project(
    sources: &mut SourceMap,
    file: FileId,
    hosts: &[HostSig],
    project: &Project,
) -> Diagnostics {
    let (module, _, mut diags) = parse_with_prelude(sources, file, project);
    if diags.has_errors() {
        return diags;
    }
    // The built-in host functions, unless the caller gives them.
    let mut all = hosts.to_vec();
    for b in builtin_hosts() {
        if !all.iter().any(|h| h.module.is_none() && h.name == b.name) {
            all.push(b);
        }
    }
    let (_, type_diags) = tsl_types::check(&module, &all);
    diags.extend(type_diags);
    apply_allows(sources, &mut diags);
    if project.skip_lib_check {
        diags.retain(|d| {
            !d.span
                .is_some_and(|s| sources.file(s.file).name.ends_with(".d.ts"))
        });
    }
    diags
}

/// Compiles a file to bytecode.
pub fn compile(
    sources: &mut SourceMap,
    file: FileId,
    hosts: &[HostSig],
) -> Result<Compiled, Diagnostics> {
    compile_project(sources, file, hosts, &Project::default())
}

/// With `TSL_TIMINGS` set, how long each phase of a compilation took, on
/// stderr (`timing <phase>: <ms>`): for finding where a large program's
/// compilation spends its time.
struct Timings(Option<std::time::Instant>);

impl Timings {
    fn new() -> Self {
        Timings(std::env::var_os("TSL_TIMINGS").map(|_| std::time::Instant::now()))
    }

    /// Reports the phase `name` as ending now.
    fn lap(&mut self, name: &str) {
        if let Some(start) = &mut self.0 {
            let now = std::time::Instant::now();
            eprintln!(
                "timing {name}: {:.1} ms",
                (now - *start).as_secs_f64() * 1000.0
            );
            // (The parts of the phase, see `tsl_diagnostics::timing`.)
            tsl_diagnostics::timing::report("  ");
            *start = std::time::Instant::now();
        }
    }

    /// Prints how many functions `mir` has, by the kind of their names.
    fn functions(&mut self, mir: &tsl_mir::Program, when: &str) {
        if self.0.is_none() {
            return;
        }
        let mut kinds: std::collections::HashMap<String, (usize, usize)> = Default::default();
        for f in &mir.funcs {
            let kind = f
                .name
                .split(['<', '#', '$', '@'])
                .skip(1)
                .last()
                .map_or("(plain)".to_string(), |k| k.chars().take(24).collect());
            let insts: usize = f.blocks.iter().map(|b| b.insts.len()).sum();
            let e = kinds.entry(kind).or_default();
            e.0 += 1;
            e.1 += insts;
        }
        let mut kinds: Vec<_> = kinds.into_iter().collect();
        kinds.sort_by_key(|k| std::cmp::Reverse(k.1 .1));
        eprintln!(
            "timing {} functions {when}, by the end of their names:",
            mir.funcs.len()
        );
        for (k, (n, insts)) in kinds.iter().take(12) {
            eprintln!("timing   {n} ({insts} instructions) {k}");
        }
        // By declaration place: the copies and their instructions.
        let mut places: std::collections::HashMap<(u32, u32), (usize, usize)> = Default::default();
        for f in &mir.funcs {
            let e = places.entry((f.source.file, f.source.line)).or_default();
            e.0 += 1;
            e.1 += f.blocks.iter().map(|b| b.insts.len()).sum::<usize>();
        }
        let mut places: Vec<_> = places.into_iter().collect();
        places.sort_by_key(|p| std::cmp::Reverse(p.1 .1));
        eprintln!("timing   by place (file:line copies instructions):");
        for ((file, line), (n, insts)) in places.iter().take(25) {
            let name = mir
                .source_files
                .get(*file as usize)
                .map_or("?", |s| s.as_str());
            let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
            eprintln!("timing     {name}:{line} {n} {insts}");
        }
        // (`TSL_WHO_REFS=<file name>:<line>`: what refers to the functions
        // declared there.)
        if let Some(want) = std::env::var("TSL_WHO_REFS")
            .ok()
            .filter(|_| when == "lowered")
        {
            let at = |f: &tsl_mir::Function| {
                let name = mir
                    .source_files
                    .get(f.source.file as usize)
                    .map_or("?", |s| s.as_str());
                let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
                format!("{name}:{}", f.source.line)
            };
            let targets: std::collections::HashSet<u32> = (0..mir.funcs.len() as u32)
                .filter(|&i| at(&mir.funcs[i as usize]) == want)
                .collect();
            let mut shown = 0;
            for (i, f) in mir.funcs.iter().enumerate() {
                for b in &f.blocks {
                    for inst in &b.insts {
                        let (tsl_mir::Inst::Call { func, .. }
                        | tsl_mir::Inst::NewClosure { func, .. }) = inst
                        else {
                            continue;
                        };
                        if targets.contains(&func.0) && shown < 80 {
                            shown += 1;
                            eprintln!(
                                "timing   ref {} <- {i} {} ({})",
                                func.0,
                                f.name.chars().take(50).collect::<String>(),
                                at(f)
                            );
                        }
                    }
                }
            }
        }
        *self.0.as_mut().expect("on") = std::time::Instant::now();
    }
}

/// Compiles a file of a project (see [`Project`]) to bytecode.
pub fn compile_project(
    sources: &mut SourceMap,
    file: FileId,
    hosts: &[HostSig],
    project: &Project,
) -> Result<Compiled, Diagnostics> {
    let mut t = Timings::new();
    let (module, _, mut diags) = parse_with_prelude(sources, file, project);
    t.lap("parse");
    // (The files, for the places the timings name.)
    if t.0.is_some() {
        for i in 0..sources.len() {
            eprintln!("timing file {i}: {}", sources.file(FileId(i as u32)).name);
        }
    }
    if diags.has_errors() {
        return Err(diags);
    }
    let (hir, type_diags) = tsl_types::check(&module, hosts);
    t.lap("check");
    diags.extend(type_diags);
    apply_allows(sources, &mut diags);
    if diags.has_errors() {
        return Err(diags);
    }
    let mut mir = tsl_mir::lower_program_with_sources(&hir, Some(sources));
    t.lap("lower");
    let mut roots: Vec<tsl_mir::FuncId> = hir
        .exports
        .iter()
        .map(|e| tsl_mir::FuncId(e.func.0))
        .collect();
    let drop_unreachable = |mir: &mut tsl_mir::Program, roots: &mut [tsl_mir::FuncId]| {
        let dropped = tsl_mir::drop_unreachable_functions(mir, roots);
        if tsl_diagnostics::timing::enabled() {
            let left = mir.funcs.len();
            eprintln!("timing {dropped} unreachable functions dropped, {left} left");
        }
    };
    drop_unreachable(&mut mir, &mut roots);
    t.lap("drop_unreachable_functions");
    t.functions(&mir, "lowered");
    tsl_mir::insert_null_checks(&mut mir);
    t.lap("insert_null_checks");
    // (Before the others: they lose which fields code assigns.)
    tsl_mir::resolve_flows(&mut mir, &roots);
    t.lap("resolve_flows");
    tsl_mir::devirtualize_interfaces(&mut mir);
    t.lap("devirtualize_interfaces");
    tsl_mir::eliminate_bounds_checks_dataflow(&mut mir);
    t.lap("eliminate_bounds_checks_dataflow");
    tsl_mir::simplify_branches(&mut mir);
    t.lap("simplify_branches");
    tsl_mir::inline_small_functions(&mut mir);
    t.lap("inline_small_functions");
    if tsl_mir::devirtualize_interfaces(&mut mir) {
        tsl_mir::inline_small_functions(&mut mir);
    }
    t.lap("devirtualize_interfaces 2");
    tsl_mir::scalar_replace_aggregates(&mut mir);
    t.lap("scalar_replace_aggregates");
    tsl_mir::localize_dynamic_values(&mut mir);
    t.lap("localize_dynamic_values");
    tsl_mir::fold_constants(&mut mir);
    t.lap("fold_constants");
    tsl_mir::hoist_loop_invariants(&mut mir);
    t.lap("hoist_loop_invariants");
    // `i++` lowers to `t = i; u = t + 1; i = u`: copy propagation leaves
    // `i = i + 1`, the form the narrowing passes recognize.
    tsl_mir::propagate_copies(&mut mir);
    t.lap("propagate_copies");
    use tsl_diagnostics::timing::part;
    let narrowed = part("narrow_int_loops", || tsl_mir::narrow_int_loops(&mut mir));
    let (versioned, fallbacks) = part("version_int_loops", || tsl_mir::version_int_loops(&mut mir));
    let int_versions = part("version_int_params", || {
        tsl_mir::version_int_params(&mut mir, &fallbacks)
    });
    let changed = part("integer_arithmetic", || {
        tsl_mir::integer_arithmetic(&mut mir, &int_versions)
    });
    if changed || versioned || narrowed || !int_versions.is_empty() {
        part("fold_constants", || tsl_mir::fold_constants(&mut mir));
    }
    t.lap("integer passes");
    tsl_mir::eliminate_bounds_checks(&mut mir);
    t.lap("eliminate_bounds_checks");
    tsl_mir::propagate_copies(&mut mir);
    t.lap("propagate_copies 2");
    tsl_mir::insert_null_checks(&mut mir);
    t.lap("insert_null_checks 2");
    tsl_mir::merge_blocks(&mut mir);
    t.lap("merge_blocks");
    // (Those inlined everywhere.)
    drop_unreachable(&mut mir, &mut roots);
    t.lap("drop_unreachable_functions 2");
    t.functions(&mir, "optimized");
    tsl_mir::census::report(&mir);
    let bytecode = match tsl_bytecode::generate(&mir) {
        Ok(b) => b,
        Err(e) => {
            diags.push(Diagnostic::error("TSL9001", e.0));
            return Err(diags);
        }
    };
    t.lap("bytecode");
    let exports = hir
        .exports
        .iter()
        .zip(roots)
        .map(|(e, root)| {
            let f = hir.func(e.func);
            ExportInfo {
                name: e.name.clone(),
                func: root.0,
                params: f.param_types().collect(),
                ret: f.ret,
            }
        })
        .collect();
    Ok(Compiled {
        bytecode,
        mir,
        exports,
        warnings: diags,
    })
}
