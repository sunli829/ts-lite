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
    // Item indices of the user module shift by the prelude's items.
    let offset = items.len();
    for (k, _) in &mut module.stmt_ns {
        *k += offset;
    }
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

/// Turns P2 performance warnings into errors (`--deny-dynamic`).
pub fn deny_dynamic(diags: &mut Diagnostics) {
    for d in diags.iter_mut() {
        if d.code.starts_with("TSL-P2") {
            d.severity = tsl_diagnostics::Severity::Error;
        }
    }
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

/// Parses and type checks a file without generating code.
pub fn check(sources: &mut SourceMap, file: FileId, hosts: &[HostSig]) -> Diagnostics {
    let (module, mut diags) = parse_with_prelude(sources, file);
    if diags.has_errors() {
        return diags;
    }
    let (_, type_diags) = tsl_types::check(&module, hosts);
    diags.extend(type_diags);
    apply_allows(sources, &mut diags);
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
    apply_allows(sources, &mut diags);
    if diags.has_errors() {
        return Err(diags);
    }
    let mut mir = tsl_mir::lower_program(&hir);
    tsl_mir::devirtualize_interfaces(&mut mir);
    tsl_mir::inline_small_functions(&mut mir);
    // The interpreter runs folded code; native code is generated from the
    // unfolded MIR, since Cranelift folds the same constants itself.
    let mut folded = mir.clone();
    tsl_mir::fold_constants(&mut folded);
    let bytecode = match tsl_bytecode::generate(&folded) {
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
