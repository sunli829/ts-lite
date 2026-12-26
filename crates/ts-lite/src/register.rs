//! What scripts can import and call: host functions and modules, and modules
//! of TypeScript.

use tsl_hir::{HostKind, HostSig};

use crate::{
    declarations::{declarations, HostDecl},
    std_core, Error, HostCx, HostFn, HostModule, Raw, Result, RuntimeError, Type, Vm,
};

impl Vm {
    /// Registers a Rust function that TypeScript code can call by `name`.
    /// Must be called before [`Vm::load`].
    pub fn register_fn(
        &mut self,
        name: &str,
        params: &[Type],
        ret: Type,
        f: impl Fn(&mut HostCx<'_>, &[Raw]) -> Result<Raw, RuntimeError> + 'static,
    ) -> Result<()> {
        if self.machine.is_some() {
            return Err(Error::State(
                "host functions must be registered before loading a module".into(),
            ));
        }
        let sig = HostSig {
            module: None,
            kind: HostKind::Function,
            name: name.to_string(),
            params: params.to_vec(),
            ret,
            allowed_importers: None,
            prim: None,
        };
        self.add_host(sig, Box::new(f), (Vec::new(), None));
        Ok(())
    }

    /// Whether a Rust host module with `name` is already registered.
    pub fn has_module(&self, name: &str) -> bool {
        self.modules.iter().any(|m| m == name)
    }

    /// Whether a virtual TypeScript module with `name` is already registered.
    pub fn has_ts_module(&self, name: &str) -> bool {
        self.sources.find(name).is_some()
    }

    /// Registers a virtual TypeScript module (such as `"buffer"` or
    /// `"fs"`) that scripts can import by bare specifier. Unimported modules
    /// are never parsed or compiled.
    pub fn register_ts_module(
        &mut self,
        name: impl Into<String>,
        source: impl Into<String>,
    ) -> Result<()> {
        if self.machine.is_some() {
            return Err(Error::State(
                "TypeScript modules must be registered before loading a module".into(),
            ));
        }
        let name = name.into();
        if self.has_ts_module(&name) {
            return Err(Error::State(format!(
                "TypeScript module `{name}` is already registered"
            )));
        }
        self.sources.add(name, source);
        Ok(())
    }

    /// Returns whether `name` is a pure-computation standard library module
    /// built directly into `ts-lite` (such as `"buffer"`, `"stream"`, `"url"`).
    pub fn is_builtin_std_module(name: &str) -> bool {
        std_core::is_core_module(name)
    }

    /// Lists all registered virtual TypeScript modules (`(name, source)`),
    /// including built-in standard library modules and extension TS wrappers.
    pub fn ts_modules(&self) -> Vec<(&str, &str)> {
        (self.sources.iter())
            .map(|(_, f)| (f.name.as_str(), f.text.as_str()))
            .collect()
    }

    /// Registers a module of host functions that TypeScript code can import.
    pub fn register_module(&mut self, module: HostModule) -> Result<()> {
        if self.machine.is_some() {
            return Err(Error::State(
                "host modules must be registered before loading a module".into(),
            ));
        }
        if self.modules.contains(&module.name) {
            return Err(Error::State(format!(
                "host module `{}` is already registered",
                module.name
            )));
        }
        self.modules.push(module.name.clone());
        let allowed = module.allowed_importers;
        let sig = |kind, name, params, ret| HostSig {
            module: Some(module.name.clone()),
            kind,
            name,
            params,
            ret,
            allowed_importers: allowed.clone(),
            prim: None,
        };
        for c in module.classes {
            // The class entry is never called.
            let class = self.host_sigs.len() as u32;
            self.add_host(
                sig(HostKind::Class, c.name, Vec::new(), c.ty),
                Box::new(|_, _| Err(RuntimeError::host("a host class is not a function"))),
                (Vec::new(), None),
            );
            let ctor = (c.ctor.into_iter()).map(|f| (HostKind::Constructor(class), f));
            let methods = (c.methods.into_iter()).map(|f| (HostKind::Method(class), f));
            for (kind, f) in ctor.chain(methods) {
                let sig = sig(kind, f.name, f.params, f.ret);
                self.add_host(sig, f.f, (f.param_names, f.doc));
            }
        }
        for f in module.funcs {
            let kind = if f.is_async {
                HostKind::AsyncFunction
            } else {
                HostKind::Function
            };
            let sig = sig(kind, f.name, f.params, f.ret);
            self.add_host(sig, f.f, (f.param_names, f.doc));
        }
        Ok(())
    }

    /// Adds a host function, and the names of its parameters and its
    /// documentation.
    fn add_host(&mut self, sig: HostSig, f: HostFn, docs: (Vec<String>, Option<String>)) {
        self.host_sigs.push(sig);
        self.host_fns.push(f);
        self.host_docs.push(docs);
    }

    /// TypeScript declarations of the registered host functions (a
    /// `.d.ts` file), for checking scripts outside the host with
    /// `tsl check --decl`.
    pub fn host_declarations(&self) -> String {
        let decls: Vec<HostDecl<'_>> = self
            .host_sigs
            .iter()
            .zip(&self.host_docs)
            .map(|(sig, (names, doc))| HostDecl {
                sig,
                param_names: names,
                doc: doc.as_deref(),
            })
            .collect();
        declarations(&decls, self.builtin_host_count)
    }

    /// Makes a TS file available to `import` without reading it from disk:
    /// `import { f } from "./util"` in a module named `main.ts` finds the
    /// source added as `util.ts` (paths are resolved relative to the
    /// importing module's name; files not added are read from disk).
    ///
    /// Like [`Vm::register_ts_module`], it fails after a module was loaded
    /// or when a source with that name was already added.
    pub fn add_source(&mut self, name: &str, source: &str) -> Result<()> {
        self.register_ts_module(name, source)
    }
}
