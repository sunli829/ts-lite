//! What an extension registers: [`HostModule`]s in an [`Extension`].

use super::{
    class::{ClassDef, HostClass},
    values::{HostCx, HostError},
    PollGuard, Raw,
};

pub(super) type RawFn = Box<dyn Fn(&mut HostCx<'_>, &[Raw]) -> Result<Raw, HostError>>;

pub(super) struct FnDef {
    pub(super) name: String,
    pub(super) params: Vec<String>,
    pub(super) ret: String,
    pub(super) param_names: Vec<String>,
    pub(super) doc: String,
    pub(super) is_async: bool,
    pub(super) f: RawFn,
}

impl FnDef {
    pub(crate) fn new(name: &str, params: Vec<String>, ret: String, f: RawFn) -> Self {
        Self {
            name: name.to_string(),
            params,
            ret,
            param_names: Vec::new(),
            doc: String::new(),
            is_async: false,
            f,
        }
    }
}

/// A native host module: functions and host classes that TypeScript code
/// imports.
pub struct HostModule {
    pub(super) name: String,
    pub(super) funcs: Vec<FnDef>,
    pub(super) classes: Vec<ClassDef>,
    pub(super) poll_guard: Option<PollGuard>,
}

impl HostModule {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            funcs: Vec::new(),
            classes: Vec::new(),
            poll_guard: None,
        }
    }

    /// Adds a host class exported by this module.
    pub fn class<T: 'static>(mut self, class: HostClass<T>) -> Self {
        self.classes.push(class.def);
        self
    }

    /// The module's import name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Sets a poll guard wrapped around `Future::poll` for all `async #[ts_fn]`
    /// functions in this module (for example entering a Tokio runtime handle).
    pub fn with_poll_guard(mut self, guard: PollGuard) -> Self {
        self.poll_guard = Some(guard);
        self
    }

    /// Adds a synchronous function working on raw values (used by the macros).
    pub fn raw_func(
        mut self,
        name: &str,
        params: &[String],
        ret: String,
        f: impl Fn(&mut HostCx<'_>, &[Raw]) -> Result<Raw, HostError> + 'static,
    ) -> Self {
        let def = FnDef::new(name, params.to_vec(), ret, Box::new(f));
        self.funcs.push(def);
        self
    }

    /// Adds an asynchronous function working on raw values (used by the
    /// macros).
    pub fn raw_async_func(
        mut self,
        name: &str,
        params: &[String],
        ret: String,
        f: impl Fn(&mut HostCx<'_>, &[Raw]) -> Result<Raw, HostError> + 'static,
    ) -> Self {
        self.funcs.push(FnDef {
            is_async: true,
            ..FnDef::new(name, params.to_vec(), ret, Box::new(f))
        });
        self
    }

    pub fn with_param_names(mut self, names: &[&str]) -> Self {
        if let Some(f) = self.funcs.last_mut() {
            f.param_names = names.iter().map(|n| n.to_string()).collect();
        }
        self
    }

    pub fn with_doc(mut self, doc: &str) -> Self {
        if let Some(f) = self.funcs.last_mut() {
            f.doc = doc.to_string();
        }
        self
    }
}

/// A ts-lite extension bundling zero or more Rust [`HostModule`]s, zero or
/// more embedded TypeScript wrapper modules, and optional required module
/// names.
///
/// Extensions can be composed with [`Extension::with`], linked statically via
/// [`define_extension!`] + `Vm::register_extension`, or compiled as a `cdylib`
/// via [`export_extension!`] + `Vm::load_native` / `Vm::load_native_dir`.
pub struct Extension {
    pub(super) name: String,
    /// `(module, is_private)` — private by default so only this extension's
    /// embedded TypeScript modules can import it.
    pub(super) modules: Vec<(HostModule, bool)>,
    pub(super) ts_modules: Vec<(String, String)>,
    pub(super) requires: Vec<String>,
}

impl Extension {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            modules: Vec::new(),
            ts_modules: Vec::new(),
            requires: Vec::new(),
        }
    }

    /// Adds a **private** Rust host module (default): only TypeScript modules
    /// bundled in this same extension may `import` it. Ignored if a host module
    /// with the same name is already present.
    pub fn host_module(mut self, module: HostModule) -> Self {
        if !self.modules.iter().any(|(m, _)| m.name == module.name) {
            self.modules.push((module, true));
        }
        self
    }

    /// Adds a **public** Rust host module that user TypeScript code may import
    /// directly without going through a TypeScript wrapper module.
    pub fn public_host_module(mut self, module: HostModule) -> Self {
        if !self.modules.iter().any(|(m, _)| m.name == module.name) {
            self.modules.push((module, false));
        }
        self
    }

    /// Adds an embedded TypeScript virtual module (ignored if one with the
    /// same name is already present).
    pub fn ts_module(mut self, name: impl Into<String>, source: impl Into<String>) -> Self {
        let name = name.into();
        if !self.ts_modules.iter().any(|(n, _)| *n == name) {
            self.ts_modules.push((name, source.into()));
        }
        self
    }

    /// Adds multiple embedded TypeScript virtual modules.
    pub fn ts_modules<const N: usize>(mut self, mods: [(&str, &str); N]) -> Self {
        for (name, source) in mods {
            self = self.ts_module(name, source);
        }
        self
    }

    /// Declares a host or virtual TS module name that must be registered on
    /// the VM before scripts run (e.g. `"buffer"`).
    pub fn requires(mut self, module_name: impl Into<String>) -> Self {
        let name = module_name.into();
        if !self.requires.contains(&name) {
            self.requires.push(name);
        }
        self
    }

    /// Declares multiple required host or virtual TS module names.
    pub fn requires_all<const N: usize>(mut self, names: [&str; N]) -> Self {
        for name in names {
            self = self.requires(name);
        }
        self
    }

    /// Includes all host modules, embedded TypeScript modules, and requirements
    /// from another extension, deduplicating by name.
    pub fn with(mut self, other: Extension) -> Self {
        for (m, is_private) in other.modules {
            if is_private {
                self = self.host_module(m);
            } else {
                self = self.public_host_module(m);
            }
        }
        for (name, source) in other.ts_modules {
            self = self.ts_module(name, source);
        }
        for req in other.requires {
            self = self.requires(req);
        }
        self
    }
}
