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

/// The built-in declarations compiled with every module (design doc 8.1).
pub const PRELUDE: &str = include_str!("../../../prelude/errors.ts");
const PRELUDE_NAME: &str = "<prelude>";

/// Parses `file` with the prelude's declarations in front.
fn parse_with_prelude(
    sources: &mut SourceMap,
    file: FileId,
) -> (tsl_syntax::ast::Module, Diagnostics) {
    let prelude = (0..)
        .map(FileId)
        .take_while(|id| (id.0 as usize) < sources.len())
        .find(|id| sources.file(*id).name == PRELUDE_NAME)
        .unwrap_or_else(|| sources.add(PRELUDE_NAME, PRELUDE));
    let (prelude_module, mut diags) = tsl_syntax::parse(prelude, &sources.file(prelude).text);
    let (mut module, user_diags) = tsl_syntax::parse(file, &sources.file(file).text);
    diags.extend(user_diags);
    let mut items = prelude_module.items;
    items.append(&mut module.items);
    module.items = items;
    (module, diags)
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

/// Parses and type checks a file without generating code.
pub fn check(sources: &mut SourceMap, file: FileId, hosts: &[HostSig]) -> Diagnostics {
    let (module, mut diags) = parse_with_prelude(sources, file);
    if diags.has_errors() {
        return diags;
    }
    let (_, type_diags) = tsl_types::check(&module, hosts);
    diags.extend(type_diags);
    diags
}

/// Compiles a file to bytecode.
pub fn compile(
    sources: &mut SourceMap,
    file: FileId,
    hosts: &[HostSig],
) -> Result<Compiled, Diagnostics> {
    let (module, mut diags) = parse_with_prelude(sources, file);
    if diags.has_errors() {
        return Err(diags);
    }
    let (hir, type_diags) = tsl_types::check(&module, hosts);
    diags.extend(type_diags);
    if diags.has_errors() {
        return Err(diags);
    }
    let mir = tsl_mir::lower_program(&hir);
    let bytecode = match tsl_bytecode::generate(&mir) {
        Ok(b) => b,
        Err(e) => {
            diags.push(Diagnostic::error("TSL9001", e.0));
            return Err(diags);
        }
    };
    let exports = hir
        .exports
        .iter()
        .map(|e| {
            let f = hir.func(e.func);
            ExportInfo {
                name: e.name.clone(),
                func: e.func.0,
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
