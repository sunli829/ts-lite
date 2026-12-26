//! Registering extensions: the modules their descriptions name.

use tsl_abi::{
    fn_flags, module_flags, TslClassDesc, TslCx, TslError, TslExtensionDesc, TslFnDesc,
    TslModuleDesc, TslRaw, TslStr, TSL_OK,
};
use tsl_hir::HostSig;

use super::{
    api::{take_error, AbiCx, HOST_API},
    slice,
};
use crate::{
    class::HostClassDef, host::HostFnDef, Error, HostCx, HostFn, HostModule, Result, SourceMap, Vm,
};

/// Wraps a `TslFnDesc` as a VM [`HostFn`] closure expecting `expected_args`
/// raw arguments.
fn wrap_abi_fn(f: &TslFnDesc, expected_args: usize) -> HostFn {
    let data = f.data;
    let call = f.call;
    Box::new(move |cx: &mut HostCx<'_>, args: &[TslRaw]| {
        debug_assert_eq!(args.len(), expected_args);
        let mut ret = 0;
        let mut error = TslError {
            kind: 0,
            message: TslStr::EMPTY,
            free: None,
        };
        let mut abi_cx = AbiCx::Host(cx);
        // SAFETY: the function was described by the extension; the arguments
        // match its declared parameters.
        let status = unsafe {
            call(
                data,
                &HOST_API,
                &mut abi_cx as *mut AbiCx<'_, '_> as *mut TslCx,
                args.as_ptr(),
                &mut ret,
                &mut error,
            )
        };
        if status == TSL_OK {
            return Ok(ret);
        }
        Err(unsafe { take_error(error) })
    })
}

/// Opens the library at `path` and asks it for its description; the error of
/// the inner result is why it is not an extension.
///
/// The library stays loaded until the process exits (design doc 6.8): what is
/// registered of it, if only a part, points into it.
///
/// # Safety
///
/// This runs the library's initializers and entry point: it must be trusted.
#[cfg(feature = "native-dylib")]
unsafe fn open_extension(
    path: &std::path::Path,
) -> Result<std::result::Result<*const TslExtensionDesc, libloading::Error>> {
    let lib = unsafe { libloading::Library::new(path) }
        .map_err(|e| Error::Native(format!("`{}`: {e}", path.display())))?;
    // SAFETY: the symbol has the ABI's entry type.
    let entry = unsafe { lib.get::<tsl_abi::EntryFn>(b"tsl_native_module_v1\0") }.map(|e| *e);
    Ok(entry.map(|entry| {
        std::mem::forget(lib);
        // SAFETY: the entry point takes the function table.
        unsafe { entry(&HOST_API) }
    }))
}

/// The functions of `desc`, a class: its constructor, if it has one, and its
/// methods.
///
/// # Safety
///
/// The description is an extension's: its pointers are valid until the
/// process exits.
unsafe fn members(desc: &TslClassDesc) -> (Option<&'static TslFnDesc>, &'static [TslFnDesc]) {
    unsafe { (desc.ctor.as_ref(), slice(desc.methods, desc.n_methods)) }
}

/// The declarations of the classes and functions of a module, for the
/// declaration-file parser to check, and how many signatures they have.
///
/// # Safety
///
/// As [`members`].
unsafe fn declarations(module: &TslModuleDesc) -> (String, usize) {
    unsafe fn params(f: &TslFnDesc) -> String {
        let params = unsafe { slice(f.params, f.n_params) };
        (params.iter().enumerate())
            .map(|(i, t)| format!("a{i}: {}", unsafe { t.as_str() }))
            .collect::<Vec<_>>()
            .join(", ")
    }
    unsafe {
        let mut text = format!("declare module {:?} {{\n", module.name.as_str());
        let mut count = 0;
        for c in slice(module.classes, module.n_classes) {
            let (ctor, methods) = members(c);
            count += 1 + usize::from(ctor.is_some()) + methods.len();
            text += &format!("  export class {} {{\n", c.name.as_str());
            if let Some(ctor) = ctor {
                text += &format!("    constructor({});\n", params(ctor));
            }
            for m in methods {
                let (name, ret) = (m.name.as_str(), m.ret.as_str());
                text += &format!("    {name}({}): {ret};\n", params(m));
            }
            text += "  }\n";
        }
        let funcs = slice(module.funcs, module.n_funcs);
        count += funcs.len();
        for f in funcs {
            let (name, ret) = (f.name.as_str(), f.ret.as_str());
            text += &format!("  export function {name}({}): {ret};\n", params(f));
        }
        text += "}\n";
        (text, count)
    }
}

/// The function `f` describes, of signature `sig`, which takes `this` more
/// raw arguments than `f` declares.
///
/// # Safety
///
/// As [`members`].
unsafe fn function(f: &TslFnDesc, sig: HostSig, more: usize) -> HostFnDef {
    let (names, doc) = unsafe { (slice(f.param_names, f.n_params), f.doc.as_str()) };
    let run = wrap_abi_fn(f, f.n_params as usize + more);
    HostFnDef {
        param_names: (names.iter())
            .map(|s| unsafe { s.as_str() }.to_string())
            .collect(),
        doc: (!doc.is_empty()).then(|| doc.to_string()),
        ..HostFnDef::new(&sig.name, sig.params, sig.ret, run)
    }
}

/// The module `desc` describes, whose signatures are `sigs`, in the order of
/// [`declarations`].
///
/// # Safety
///
/// As [`members`].
unsafe fn module(desc: &TslModuleDesc, sigs: Vec<HostSig>) -> HostModule {
    let mut sigs = sigs.into_iter();
    let mut next = || sigs.next().expect("a signature for each declaration");
    unsafe {
        let mut module = HostModule::new(desc.name.as_str());
        for c in slice(desc.classes, desc.n_classes) {
            let class = next();
            let (ctor, methods) = members(c);
            module = module.raw_class(HostClassDef {
                name: class.name,
                ty: class.ret,
                ctor: ctor.map(|f| {
                    let mut ctor = function(f, next(), 0);
                    ctor.name = "constructor".to_string();
                    ctor
                }),
                // (They get the object first.)
                methods: methods.iter().map(|f| function(f, next(), 1)).collect(),
            });
        }
        for f in slice(desc.funcs, desc.n_funcs) {
            let is_async = f.flags & fn_flags::ASYNC != 0;
            // (The callbacks that settle its promise come last.)
            let more = if is_async { 2 } else { 0 };
            module = module.raw_def(HostFnDef {
                is_async,
                ..function(f, next(), more)
            });
        }
        module
    }
}

impl Vm {
    /// Registers a statically linked extension (`tsl-native` / `tsl-abi`) and
    /// returns its name. Must be called before [`Vm::load`].
    ///
    /// Already-registered host modules and virtual TypeScript modules are
    /// skipped so composable extensions with shared dependencies can be
    /// registered in any order.
    pub fn register_extension(&mut self, entry: tsl_abi::EntryFn) -> Result<String> {
        if self.is_loaded() {
            return Err(Error::State(
                "native extensions must be registered before loading a module".into(),
            ));
        }
        // SAFETY: `entry` follows the `tsl-abi` contract.
        let desc = unsafe { entry(&HOST_API) };
        self.register_extension_ptr("<static extension>", desc)
    }

    /// Loads a dynamically linked extension (a `cdylib` built with
    /// `tsl-native`) and registers its host modules and embedded TypeScript
    /// modules; returns its name. Loading runs the library's code: only load
    /// trusted files. The library stays loaded until the process exits.
    #[cfg(feature = "native-dylib")]
    pub fn load_native(&mut self, path: impl AsRef<std::path::Path>) -> Result<String> {
        let path = path.as_ref();
        let origin = path.display().to_string();
        let fail = |what: String| Error::Native(format!("`{origin}`: {what}"));
        if self.is_loaded() {
            return Err(Error::State(
                "native modules must be loaded before loading a module".into(),
            ));
        }
        // SAFETY: the caller trusts the file.
        let desc = unsafe { open_extension(path) }?
            .map_err(|e| fail(format!("not a ts-lite native extension ({e})")))?;
        self.register_extension_ptr(&origin, desc)
    }

    /// Scans `dir` for dynamic native extensions matching the platform shared
    /// library suffix (`.dll` / `.so` / `.dylib`) in lexicographical order and
    /// loads all ts-lite extensions found.
    ///
    /// Shared libraries in `dir` that do not export `tsl_native_module_v1`
    /// (e.g. unrelated C dependency libraries) are skipped cleanly. Required
    /// modules declared via `Extension::requires` are validated after the whole
    /// directory has been loaded, so load order within `dir` does not matter.
    #[cfg(feature = "native-dylib")]
    pub fn load_native_dir(&mut self, dir: impl AsRef<std::path::Path>) -> Result<Vec<String>> {
        let dir = dir.as_ref();
        if self.is_loaded() {
            return Err(Error::State(
                "native modules must be loaded before loading a module".into(),
            ));
        }
        let entries = std::fs::read_dir(dir).map_err(|e| {
            Error::Native(format!(
                "cannot read extension directory `{}`: {e}",
                dir.display()
            ))
        })?;
        let mut paths = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| {
                Error::Native(format!(
                    "cannot read entry in extension directory `{}`: {e}",
                    dir.display()
                ))
            })?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if fname.ends_with(std::env::consts::DLL_SUFFIX) {
                paths.push(path);
            }
        }
        paths.sort();

        let mut loaded = Vec::new();
        for path in paths {
            let origin = path.display().to_string();
            // SAFETY: the caller explicitly opted into trusting this directory.
            // (Unrelated libraries, such as C dependencies, are skipped.)
            let Ok(desc) = unsafe { open_extension(&path) }? else {
                continue;
            };
            loaded.push(self.register_extension_ptr(&origin, desc)?);
        }
        self.validate_extension_requires()?;
        Ok(loaded)
    }

    /// Verifies that every module declared in `Extension::requires` is
    /// registered on this VM.
    pub(crate) fn validate_extension_requires(&self) -> Result<()> {
        for (ext, req) in &self.ext_requires {
            if !self.has_module(req) && !self.has_ts_module(req) {
                return Err(Error::Native(format!(
                    "extension `{ext}` requires module `{req}`, which is not registered"
                )));
            }
        }
        Ok(())
    }

    fn register_extension_ptr(
        &mut self,
        origin: &str,
        desc: *const TslExtensionDesc,
    ) -> Result<String> {
        let fail = |what: String| Error::Native(format!("`{origin}`: {what}"));
        // SAFETY: an extension description that lives until the process exits.
        let Some(desc) = (unsafe { desc.as_ref::<'static>() }) else {
            return Err(fail(
                "the extension was built for another ABI version".into(),
            ));
        };
        if desc.abi_version != tsl_abi::ABI_VERSION
            || (desc.size as usize) < std::mem::size_of::<TslExtensionDesc>()
        {
            return Err(fail(format!(
                "ABI version {} is not supported (expected {})",
                desc.abi_version,
                tsl_abi::ABI_VERSION
            )));
        }

        // SAFETY: its strings and slices live as long.
        let (name, modules, ts_modules, requires) = unsafe {
            (
                desc.name.as_str(),
                slice(desc.modules, desc.n_modules),
                (slice(desc.ts_modules, desc.n_ts_modules).iter())
                    .map(|m| (m.name.as_str(), m.source.as_str()))
                    .collect::<Vec<_>>(),
                (slice(desc.requires, desc.n_requires).iter())
                    .map(|r| r.as_str())
                    .collect::<Vec<_>>(),
            )
        };

        for desc in modules {
            // SAFETY: as above.
            let module_name = unsafe { desc.name.as_str() };
            if self.has_module(module_name) {
                continue;
            }
            // SAFETY: as above.
            let (text, count) = unsafe { declarations(desc) };
            let mut sources = SourceMap::new();
            let file = sources.add(origin.to_string(), text);
            let (sigs, diags) = tsl_driver::host_declarations(&sources, file);
            if diags.has_errors() || sigs.len() != count {
                return Err(fail(format!(
                    "invalid signatures in `{module_name}`:\n{}",
                    sources.render_all(&diags)
                )));
            }
            // SAFETY: as above.
            let mut module = unsafe { module(desc, sigs) };
            if desc.flags & module_flags::PRIVATE != 0 {
                module = module.private_to(ts_modules.iter().map(|m| m.0));
            }
            self.register_module(module)?;
        }
        for (name, source) in ts_modules {
            if !self.has_ts_module(name) {
                self.register_ts_module(name, source)?;
            }
        }
        for module in requires.into_iter().filter(|m| !m.is_empty()) {
            self.ext_requires
                .push((name.to_string(), module.to_string()));
        }
        Ok(name.to_string())
    }
}
