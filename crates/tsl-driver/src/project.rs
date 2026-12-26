//! What a compilation is given besides the source: the settings of a
//! project, the embedder's hooks and the record of what is read.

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
    pub(crate) fn add(&self, input: impl FnOnce() -> Input) {
        if let Some(list) = &self.0 {
            list.lock().expect("the inputs").push(input());
        }
    }

    pub(crate) fn is_file(&self, path: &str) -> bool {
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
