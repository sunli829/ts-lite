//! The compilation pipeline: source → AST → typed HIR → MIR → bytecode.

mod hosts;
mod loader;
mod optimize;
mod perf;
mod prelude;
mod project;
mod timings;

use tsl_diagnostics::{Diagnostic, Diagnostics, FileId, SourceMap};
use tsl_hir::{HostSig, Ty};

pub use self::{
    hosts::{builtin_hosts, host_declarations, math_host},
    loader::Link,
    perf::{apply_allows, perf_report},
    prelude::prelude_sources,
    project::{FileModules, Input, Inputs, Project, Transforms},
};
use self::{loader::parse_with_prelude, timings::Timings};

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

/// A program after the type checker.
struct Checked {
    hir: tsl_hir::Program,
    links: Vec<Link>,
    /// What the parser and the checker report, errors too, without what the
    /// source allows.
    diags: Diagnostics,
}

/// Parses and type-checks a file of a project; fails when it does not parse.
fn front(
    sources: &mut SourceMap,
    file: FileId,
    hosts: &[HostSig],
    project: &Project,
    t: &mut Timings,
) -> Result<Checked, Diagnostics> {
    let (module, links, mut diags) = parse_with_prelude(sources, file, project);
    t.lap("parse");
    t.files(sources);
    if diags.has_errors() {
        return Err(diags);
    }
    let (hir, type_diags) = tsl_types::check(&module, hosts);
    t.lap("check");
    diags.extend(type_diags);
    apply_allows(sources, &mut diags);
    Ok(Checked { hir, links, diags })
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
    let Checked { links, diags, .. } = front(sources, file, hosts, project, &mut Timings::new())?;
    if diags.has_errors() {
        return Err(diags);
    }
    let mut files = vec![file];
    for link in &links {
        let id = sources.find(&link.to);
        if let Some(id) = id.filter(|id| !link.registered && !files.contains(id)) {
            files.push(id);
        }
    }
    Ok(Modules {
        files,
        links,
        warnings: diags,
    })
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
    // The built-in host functions, unless the caller gives them.
    let mut all = hosts.to_vec();
    for b in builtin_hosts() {
        if !(all.iter()).any(|h| h.module == b.module && h.name == b.name) {
            all.push(b);
        }
    }
    let mut diags = match front(sources, file, &all, project, &mut Timings::new()) {
        Ok(checked) => checked.diags,
        Err(diags) => return diags,
    };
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

/// Compiles a file of a project (see [`Project`]) to bytecode.
pub fn compile_project(
    sources: &mut SourceMap,
    file: FileId,
    hosts: &[HostSig],
    project: &Project,
) -> Result<Compiled, Diagnostics> {
    let mut t = Timings::new();
    let Checked { hir, mut diags, .. } = front(sources, file, hosts, project, &mut t)?;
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
    optimize::optimize(&mut mir, &mut roots, &mut t);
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
